use crate::ast::Ast;
use crate::error::{LexerError, SwiftletError};
use crate::grammar::{Rule, RuleMeta};
use crate::lexer::{Symbol, TerminalDef, Token, TokenProbe, Tokenizer};
use crate::parser::ParserBackend;
use crate::parser::earley_chart::{Backpointer, Chart, DottedRules, Item, Step};
use crate::parser::lalr::LalrParser;
use crate::parser::lr::LrParser;
use crate::parser::utils::{ROOT_RULE, seq_in_rule_alias};
use crate::parser_frontends::{GrammarRules, GrammarRuntime};
use crate::{Ambiguity, ParserConfig, non_terms};
use rustc_hash::{FxHashMap, FxHashSet};
use std::collections::BTreeMap;
use std::rc::Rc;
use std::sync::Arc;

/// A token that matches at the current position, for an item that waits for it.
struct Candidate<'g> {
    symbol: &'g Arc<Symbol>,
    terminal: &'g TerminalDef,
    probe: TokenProbe,
    item: u32,
}

impl Candidate<'_> {
    fn token(&self, tokenizer: &Tokenizer) -> Arc<Token> {
        let probe = &self.probe;
        tokenizer.build_token(probe.start, probe.next_start, probe.line, self.symbol)
    }
}

/// One step of rebuilding the tree from backpointers.
///
/// Steps work on a stack of values: node sequences, or lists of them in explicit mode.
enum BuildTask<'g> {
    /// Push the sequence of an item.
    Item(u32),
    /// Push an empty sequence.
    Empty,
    /// Append a token to the top value.
    Token(Arc<Token>),
    /// Take the top two values: the children of an item so far, and those of the completed
    /// `rule`, which are added to them. `swapped` means that the children so far are on top.
    Attach { rule: &'g Rule, swapped: bool },
    /// Add the derivations in the top value to the value below (explicit mode).
    Merge,
    /// Mark an item as finished (explicit mode).
    Leave(u32),
}

/// Earley parser implementation used for general context-free grammars.
pub struct EarleyParser {
    parser_frontend: Arc<GrammarRuntime>,
    parser_config: Arc<ParserConfig>,
    /// The rules of the grammar and the augmented start rule (`$root -> <start>`).
    rules: DottedRules,
    /// Whether the grammar has rule priorities, `%left` or `%right`. Choosing by them needs every
    /// derivation, so grammars without them skip that work.
    has_preferences: bool,
    /// Finds the tree that `%left` and `%right` prefer in linear time, for most texts. It is only
    /// a shortcut: building every derivation to choose one takes cubic time.
    shortcut: Option<LrParser>,
}

impl EarleyParser {
    pub fn new(parser_frontend: Arc<GrammarRuntime>, parser_config: Arc<ParserConfig>) -> Self {
        let start_rule = Arc::new(Rule::new(
            Arc::new(Symbol::NonTerminal(ROOT_RULE.to_string())),
            vec![non_terms!(parser_config.start)],
            Arc::new(RuleMeta::default()),
            0,
        ));
        let grammar = parser_frontend.get_parser();
        // Rules that no one uses are included. They are never predicted.
        let rules = DottedRules::new(
            &start_rule,
            grammar.rules.values().flatten(),
            parser_frontend.get_lexer(),
        );
        let has_preferences = grammar.uses_precedence()
            || grammar
                .get_all_expansion()
                .iter()
                .any(|rule| rule.rule_option.declared_priority() > 0);
        let shortcut = Self::allows_shortcut(grammar, &parser_config).then(|| {
            LalrParser::table_parser(parser_frontend.clone(), parser_config.clone(), false)
        });
        Self {
            parser_frontend,
            parser_config,
            rules,
            has_preferences,
            shortcut,
        }
    }

    /// Returns whether the LR tables lead to the tree that this parser would choose.
    fn allows_shortcut(grammar: &GrammarRules, config: &ParserConfig) -> bool {
        grammar.uses_precedence()
            && matches!(config.ambiguity, Ambiguity::Resolve)
            // The debug output is about Earley items.
            && !config.debug
            // The two parsers write the root of a hidden start rule differently.
            && !config.start.starts_with('_')
            // Rule priorities are added up over the whole tree here.
            && grammar
                .get_all_expansion()
                .iter()
                .all(|rule| rule.rule_option.declared_priority() == 0)
    }

    // -- Tree reconstruction --------------------------------------------------------

    /// Returns the sequence of AST nodes for `rule.expansion[0..dot]` of an item,
    /// following the **first** backpointer (used in resolve / single-derivation mode).
    ///
    /// Works through an explicit task stack, so deeply nested input cannot overflow the
    /// call stack.
    fn build_sequence(&self, chart: &Chart, item: u32) -> Vec<Ast> {
        let mut tasks = vec![BuildTask::Item(item)];
        let mut values: Vec<Vec<Ast>> = Vec::new();

        while let Some(task) = tasks.pop() {
            match task {
                BuildTask::Item(item) => {
                    let backpointer = &chart.items[item].backpointer;
                    Self::expand(chart, backpointer, &mut tasks);
                }
                BuildTask::Empty => values.push(vec![]),
                BuildTask::Token(token) => {
                    if let Some(seq) = values.last_mut() {
                        seq.push(Ast::Token(token));
                    }
                }
                BuildTask::Attach { rule, swapped } => {
                    let second = values.pop().unwrap_or_default();
                    let first = values.pop().unwrap_or_default();
                    let (mut head, seq) = if swapped {
                        (second, first)
                    } else {
                        (first, second)
                    };
                    self.attach(&mut head, rule, seq);
                    values.push(head);
                }
                BuildTask::Merge | BuildTask::Leave(..) => {}
            }
        }
        values.pop().unwrap_or_default()
    }

    /// Queues the tasks that rebuild one derivation. Tasks run last-in, first-out.
    fn expand<'g>(chart: &Chart<'g>, backpointer: &Backpointer, tasks: &mut Vec<BuildTask<'g>>) {
        match backpointer {
            Backpointer::Init => tasks.push(BuildTask::Empty),
            Backpointer::Scan { parent, token } => {
                // Precomputed flag avoids two starts_with calls per token.
                if !token.terminal_is_hidden {
                    tasks.push(BuildTask::Token(token.clone()));
                }
                tasks.push(BuildTask::Item(*parent));
            }
            Backpointer::Complete { parent, completer } => {
                tasks.push(BuildTask::Attach {
                    rule: chart.rule(*completer),
                    swapped: false,
                });
                tasks.push(BuildTask::Item(*completer));
                tasks.push(BuildTask::Item(*parent));
            }
            Backpointer::Leo { entry, completer } => {
                // Rebuild the skipped completions bottom-up: each level wraps the one below as
                // its trailing child.
                let start = tasks.len();
                let mut rule = chart.rule(*completer);
                tasks.push(BuildTask::Item(*completer));
                for item in chart.leo_chain(*entry) {
                    tasks.push(BuildTask::Item(item));
                    tasks.push(BuildTask::Attach {
                        rule,
                        swapped: true,
                    });
                    rule = chart.rule(item);
                }
                tasks[start..].reverse();
            }
        }
    }

    /// Adds what a completed `rule` with the children `seq` contributes to the `children` of the
    /// rule that uses it: a node, or only `seq` if the rule is hidden, expanded or aliased.
    fn attach(&self, children: &mut Vec<Ast>, rule: &Rule, seq: Vec<Ast>) {
        let is_inlined =
            rule.is_hidden || (seq.len() == 1 && rule.expand) || seq_in_rule_alias(rule, &seq);
        if !is_inlined {
            children.push(Ast::Tree(rule.origin.get_value(), seq));
        } else if children.is_empty() {
            *children = seq;
        } else {
            children.extend(seq);
        }
    }

    /// Counts how often each item below `root` is used by the derivations of other items.
    fn count_uses(chart: &Chart, root: u32) -> FxHashMap<u32, usize> {
        let mut uses = FxHashMap::from_iter([(root, 1)]);
        let mut pending = vec![root];
        while let Some(item) = pending.pop() {
            for backpointer in chart.derivations(item) {
                for part in Self::parts(backpointer).into_iter().flatten() {
                    let count = uses.entry(part).or_insert(0);
                    *count += 1;
                    if *count == 1 {
                        pending.push(part);
                    }
                }
            }
        }
        uses
    }

    /// Returns the items that a derivation is made of.
    fn parts(backpointer: &Backpointer) -> [Option<u32>; 2] {
        match backpointer {
            // Leo items only exist when a single derivation is kept.
            Backpointer::Init | Backpointer::Leo { .. } => [None, None],
            Backpointer::Scan { parent, .. } => [Some(*parent), None],
            Backpointer::Complete { parent, completer } => [Some(*parent), Some(*completer)],
        }
    }

    /// Like `build_sequence` but returns **every** derivation (for `Ambiguity::Explicit`).
    ///
    /// A cyclic grammar such as `start: start | "x"` has infinitely many derivations. A
    /// derivation that contains itself is left out, which keeps the result finite.
    ///
    /// The derivations of an item that is used more than once are built once and then shared.
    fn build_all_sequence(&self, chart: &Chart, item: u32) -> Vec<Vec<Ast>> {
        let mut tasks = vec![BuildTask::Item(item)];
        let mut values: Vec<Rc<Vec<Vec<Ast>>>> = Vec::new();
        let mut uses = Self::count_uses(chart, item);
        let mut finished: FxHashMap<u32, Rc<Vec<Vec<Ast>>>> = FxHashMap::default();
        // Items being built, with the value of `cycles` when they were started.
        let mut active: FxHashMap<u32, usize> = FxHashMap::default();
        // Number of derivations left out so far for containing themselves.
        let mut cycles = 0_usize;

        while let Some(task) = tasks.pop() {
            match task {
                BuildTask::Item(key) => {
                    let left = uses.get_mut(&key).map_or(0, |left| {
                        *left = left.saturating_sub(1);
                        *left
                    });
                    // Taking it out on the last use saves a copy.
                    let shared = if left == 0 {
                        finished.remove(&key)
                    } else {
                        finished.get(&key).cloned()
                    };
                    if let Some(shared) = shared {
                        values.push(shared);
                        continue;
                    }
                    values.push(Rc::default());
                    if active.contains_key(&key) {
                        cycles += 1;
                        continue;
                    }
                    active.insert(key, cycles);
                    tasks.push(BuildTask::Leave(key));
                    for backpointer in chart.derivations(key).rev() {
                        tasks.push(BuildTask::Merge);
                        Self::expand(chart, backpointer, &mut tasks);
                    }
                }
                BuildTask::Leave(key) => {
                    // If something was left out, the result depends on where the item is used.
                    if active.remove(&key) == Some(cycles)
                        && uses.get(&key).is_some_and(|left| *left > 0)
                        && let Some(value) = values.last()
                    {
                        finished.insert(key, value.clone());
                    }
                }
                BuildTask::Empty => values.push(Rc::new(vec![vec![]])),
                BuildTask::Merge => {
                    let derivations = values.pop().unwrap_or_default();
                    if let Some(all) = values.last_mut() {
                        if all.is_empty() {
                            *all = derivations;
                        } else {
                            Rc::make_mut(all).extend(Rc::unwrap_or_clone(derivations));
                        }
                    }
                }
                BuildTask::Token(token) => {
                    if let Some(all) = values.last_mut() {
                        for seq in Rc::make_mut(all) {
                            seq.push(Ast::Token(token.clone()));
                        }
                    }
                }
                BuildTask::Attach { rule, swapped } => {
                    let second = values.pop().unwrap_or_default();
                    let first = values.pop().unwrap_or_default();
                    let (heads, seqs) = if swapped {
                        (second, first)
                    } else {
                        (first, second)
                    };
                    let tails: Vec<Vec<Ast>> = Rc::unwrap_or_clone(seqs)
                        .into_iter()
                        .map(|seq| {
                            let mut tail = Vec::new();
                            self.attach(&mut tail, rule, seq);
                            tail
                        })
                        .collect();
                    let joined = if heads.len() == 1 && tails.len() == 1 {
                        let mut heads = Rc::unwrap_or_clone(heads);
                        heads[0].extend(tails.into_iter().flatten());
                        heads
                    } else {
                        let mut joined = Vec::with_capacity(heads.len() * tails.len());
                        for head in heads.iter() {
                            for tail in tails.iter() {
                                joined.push(head.iter().chain(tail).cloned().collect());
                            }
                        }
                        joined
                    };
                    values.push(Rc::new(joined));
                }
            }
        }
        Rc::unwrap_or_clone(values.pop().unwrap_or_default())
    }

    /// Turns the start rule's contribution into the root node.
    fn root(&self, mut seq: Vec<Ast>) -> Ast {
        if seq.len() == 1 {
            seq.remove(0)
        } else {
            Ast::Tree(self.parser_config.start.clone(), seq)
        }
    }
}

impl ParserBackend for EarleyParser {
    fn get_parser_frontend(&self) -> &Arc<GrammarRuntime> {
        &self.parser_frontend
    }

    /// Parses with the preferred token at every position, which is fast and usually right.
    ///
    /// If that fails although other tokens could have been chosen, the text is parsed again
    /// following all of them.
    fn parse(&self, token_iter: &mut Tokenizer) -> Result<Ast, SwiftletError> {
        if let Some(shortcut) = &self.shortcut {
            let mut tokenizer = self.parser_frontend.tokenizer(token_iter.get_text());
            if let Ok(ast) = shortcut.parse_preferred(&mut tokenizer) {
                return Ok(ast);
            }
        }
        let mut has_alternatives = false;
        let result = self.parse_preferred(token_iter, &mut has_alternatives);
        if result.is_err() && has_alternatives {
            return self.parse_all_tokens(token_iter);
        }
        result
    }
}

impl EarleyParser {
    /// Predicts and completes the items of the last column from `from` on, including those added
    /// on the way, and returns the matching tokens in order of preference.
    fn process_column<'g>(
        &'g self,
        chart: &mut Chart<'g>,
        from: u32,
        use_leo: bool,
        tokenizer: &Tokenizer,
        candidates: &mut Vec<Candidate<'g>>,
    ) {
        candidates.clear();
        let mut item = from;
        while item < chart.end() {
            match self.rules.step(chart.items[item].place) {
                Step::Complete => chart.complete(item, use_leo),
                Step::NonTerminal(symbol) => {
                    let entry = chart.entry(symbol);
                    chart.predict(entry);
                    chart.skip_empty(item, entry);
                }
                Step::Terminal(id) => {
                    // The token is built only if this candidate is used.
                    if let (symbol, Some(terminal)) = self.rules.terminal(id)
                        && let Some(probe) = tokenizer.probe(terminal)
                    {
                        candidates.push(Candidate {
                            symbol,
                            terminal,
                            probe,
                            item,
                        });
                    }
                }
            }
            item += 1;
        }

        // A token that consumes nothing is the last resort. A token that starts earlier comes
        // before one that is only reached by skipping ignored text.
        candidates.sort_by(|a, b| {
            a.probe
                .is_empty()
                .cmp(&b.probe.is_empty())
                .then_with(|| b.probe.priority.cmp(&a.probe.priority))
                .then_with(|| a.probe.start.cmp(&b.probe.start))
                .then_with(|| b.probe.next_start.cmp(&a.probe.next_start))
                .then_with(|| a.terminal.tie_break().cmp(&b.terminal.tie_break()))
        });
    }

    /// Runs the Earley algorithm, committing to the best token at each position.
    ///
    /// Sets `has_alternatives` if another token was possible somewhere, or if the text could have
    /// ended before a token that was used.
    fn parse_preferred(
        &self,
        tokenizer: &mut Tokenizer,
        has_alternatives: &mut bool,
    ) -> Result<Ast, SwiftletError> {
        let max_empty = self.parser_frontend.get_parser().max_empty_matches();
        let mut chart = Chart::new(&self.rules, self.keeps_one_derivation());
        let mut candidates = Vec::new();

        #[cfg(feature = "debug")]
        if self.parser_config.debug {
            println!("\nEarley Parser (deferred tree building)");
            println!("======================================");
        }

        // Each scanned token adds a column.
        for _index in 0_usize.. {
            let from = chart.column_start();
            self.process_column(&mut chart, from, true, tokenizer, &mut candidates);

            #[cfg(feature = "debug")]
            if self.parser_config.debug {
                println!("Index: {}", _index);
                for item in chart.column() {
                    println!("\tState: {}", self.rules.describe(chart.items[item].place));
                }
            }

            let Some(best) = candidates.first() else {
                break;
            };
            // Stop at the end rather than append empty tokens to a finished parse, and give up
            // on a terminal that keeps matching nothing.
            if best.probe.is_empty()
                && (tokenizer.empty_matches() >= max_empty
                    || (tokenizer.at_end() && self.accepted_item(&chart).is_some()))
            {
                break;
            }

            let used = candidates
                .iter()
                .take_while(|other| {
                    other.probe.priority == best.probe.priority
                        && other.probe.start == best.probe.start
                        && other.probe.next_start == best.probe.next_start
                        && other.terminal.is_in_rule == best.terminal.is_in_rule
                })
                .count();
            // The rest may be ignored text that starts like a token, such as `//` after `a` if `/`
            // could follow.
            *has_alternatives |= used < candidates.len()
                || (tokenizer.at_end() && self.accepted_item(&chart).is_some());

            chart.start_column();
            for candidate in &candidates[..used] {
                chart.insert(chart.scan(candidate.item, candidate.token(tokenizer)));
            }
            tokenizer.commit_position(best.probe.next_start, best.probe.next_line);
        }

        if tokenizer.at_end()
            && let Some(ast) = self.accept(&mut chart)
        {
            return Ok(ast);
        }
        self.unexpected(&chart, tokenizer)
    }

    /// Runs the Earley algorithm following every token that matches at each position.
    ///
    /// Columns stand for positions in the text, and are processed from left to right.
    fn parse_all_tokens(&self, tokenizer: &mut Tokenizer) -> Result<Ast, SwiftletError> {
        let mut chart = Chart::new(&self.rules, self.keeps_one_derivation());
        let mut candidates = Vec::new();
        // Positions that a token ends at -> their line and the items to start the column with.
        let mut pending: BTreeMap<usize, (usize, Vec<Item>)> = BTreeMap::new();
        let mut position = 0;
        tokenizer.commit_position(0, 0);

        loop {
            // A token that consumes nothing adds items to this same column.
            let mut processed = chart.column_start();
            while processed < chart.end() {
                let from = processed;
                // Leo transitions are left to `parse_preferred`.
                self.process_column(&mut chart, from, false, tokenizer, &mut candidates);
                processed = chart.end();
                for candidate in &candidates {
                    let probe = &candidate.probe;
                    let item = chart.scan(candidate.item, candidate.token(tokenizer));
                    if probe.next_start == position {
                        chart.insert(item);
                    } else {
                        let next = pending.entry(probe.next_start);
                        let (_, items) = next.or_insert((probe.next_line, Vec::new()));
                        items.push(item);
                    }
                }
            }

            if tokenizer.at_end()
                && let Some(ast) = self.accept(&mut chart)
            {
                return Ok(ast);
            }

            let Some((next, (line, items))) = pending.pop_first() else {
                return self.unexpected(&chart, tokenizer);
            };
            position = next;
            tokenizer.commit_position(position, line);
            chart.start_column();
            for item in items {
                chart.insert(item);
            }
        }
    }

    /// Returns whether one derivation per item is enough to build the result.
    fn keeps_one_derivation(&self) -> bool {
        matches!(self.parser_config.ambiguity, Ambiguity::Resolve) && !self.has_preferences
    }

    /// Returns the completed start item in the last column.
    fn accepted_item(&self, chart: &Chart) -> Option<u32> {
        // The start rule comes first and has a single symbol, so its end is at place 1.
        chart.column().find(|&item| chart.items[item].place == 1)
    }

    /// Builds the tree if the start rule is complete in the last column.
    fn accept(&self, chart: &mut Chart) -> Option<Ast> {
        let item = self.accepted_item(chart)?;
        match self.parser_config.ambiguity {
            Ambiguity::Resolve => {
                if self.has_preferences {
                    self.prefer_derivations(chart, item);
                }
                Some(self.root(self.build_sequence(chart, item)))
            }
            Ambiguity::Explicit => {
                let mut trees: Vec<Ast> = self
                    .build_all_sequence(chart, item)
                    .into_iter()
                    .map(|seq| self.root(seq))
                    .collect();
                match trees.len() {
                    0 => None,
                    1 => trees.pop(),
                    _ => Some(Ast::Tree("_ambiguity".to_string(), trees)),
                }
            }
        }
    }

    /// Moves the best derivation of every item below `root` to the front, where
    /// `build_sequence` looks for it.
    ///
    /// `%left` and `%right` decide first: see `compare_precedence`. Otherwise the best derivation
    /// has the highest sum of rule priorities, and on a tie the first one found stays.
    /// Derivations that contain themselves are skipped.
    fn prefer_derivations(&self, chart: &mut Chart, root: u32) {
        /// An item being evaluated: the derivation to look at next, and the best one so far.
        struct Frame {
            item: u32,
            next: usize,
            best: Option<(usize, usize)>,
        }
        let frame = |item| Frame {
            item,
            next: 0,
            best: None,
        };

        let uses_precedence = self.parser_frontend.get_parser().uses_precedence();
        // The priorities of each finished item, and how many were finished before it.
        let mut scores: FxHashMap<u32, (usize, usize)> = FxHashMap::default();
        let mut active: FxHashSet<u32> = FxHashSet::from_iter([root]);
        let mut stack = vec![frame(root)];

        while let Some(top) = stack.last_mut() {
            let item = top.item;
            let Some(backpointer) = chart.derivation(item, top.next) else {
                // Without a result the item only led back to one being evaluated. It gets no
                // score, so that it is tried again when reached some other way.
                if let Some((score, best)) = top.best {
                    chart.prefer(item, best);
                    let rank = scores.len();
                    scores.insert(item, (score, rank));
                }
                active.remove(&item);
                let failed = top.best.is_none();
                stack.pop();
                if failed && let Some(parent) = stack.last_mut() {
                    parent.next += 1;
                }
                continue;
            };

            let mut score = match backpointer {
                Backpointer::Complete { completer, .. } => {
                    chart.rule(*completer).rule_option.declared_priority()
                }
                _ => 0,
            };
            let mut missing = None;
            for part in Self::parts(backpointer).into_iter().flatten() {
                match scores.get(&part) {
                    Some((part_score, _)) => score = score.saturating_add(*part_score),
                    None => {
                        missing = Some(part);
                        break;
                    }
                }
            }
            match missing {
                Some(part) if active.insert(part) => stack.push(frame(part)),
                Some(_) => top.next += 1,
                None => {
                    let is_better = top.best.is_none_or(|(best_score, best)| {
                        uses_precedence
                            .then(|| {
                                let best = chart.derivation(item, best)?;
                                self.compare_precedence(chart, &scores, backpointer, best)
                            })
                            .flatten()
                            .unwrap_or(score > best_score)
                    });
                    if is_better {
                        top.best = Some((score, top.next));
                    }
                    top.next += 1;
                }
            }
        }
    }

    /// Returns whether `%left` and `%right` prefer the derivation `new` of an item to `best`, or
    /// `None` if they do not decide.
    ///
    /// An LR parser would build either tree with a series of shifts and reductions. At the first
    /// step where the two differ it is in the same state for both, so that is the conflict that
    /// it would have to settle. Deciding by that step gives the tree that CLR and LALR build.
    ///
    /// All items below both derivations must be in `finished`, with their best derivation first.
    fn compare_precedence<'c>(
        &self,
        chart: &'c Chart<'c>,
        finished: &FxHashMap<u32, (usize, usize)>,
        new: &'c Backpointer,
        best: &'c Backpointer,
    ) -> Option<bool> {
        /// A parser step that is still to come. Items stand for all steps that build them.
        #[derive(Clone, Copy)]
        enum Action<'c> {
            Item(u32),
            Shift(&'c Token),
            Reduce(&'c Rule),
        }
        /// Queues the steps of a derivation. Steps are taken from the end.
        fn push<'c>(
            chart: &'c Chart<'c>,
            backpointer: &'c Backpointer,
            steps: &mut Vec<Action<'c>>,
        ) {
            match backpointer {
                // Leo items only exist when a single derivation is kept.
                Backpointer::Init | Backpointer::Leo { .. } => {}
                Backpointer::Scan { parent, token } => {
                    steps.push(Action::Shift(token));
                    steps.push(Action::Item(*parent));
                }
                Backpointer::Complete { parent, completer } => {
                    steps.push(Action::Reduce(chart.rule(*completer)));
                    steps.push(Action::Item(*completer));
                    steps.push(Action::Item(*parent));
                }
            }
        }

        let grammar = self.parser_frontend.get_parser();
        let rank = |step: &Action| match step {
            Action::Item(item) => finished.get(item).map(|(_, rank)| *rank),
            _ => None,
        };
        let (mut left, mut right) = (Vec::new(), Vec::new());
        push(chart, new, &mut left);
        push(chart, best, &mut right);

        loop {
            let (new, best) = (*left.last()?, *right.last()?);
            // An item is finished after everything below it. Opening the later one first
            // therefore never misses an item that both have, which can be skipped as a whole.
            let (new_rank, best_rank) = (rank(&new), rank(&best));
            if new_rank.is_some() && new_rank == best_rank {
                left.pop();
                right.pop();
                continue;
            }
            let (steps, step) = if new_rank > best_rank {
                (&mut left, new)
            } else {
                (&mut right, best)
            };
            if let Action::Item(item) = step {
                steps.pop();
                push(chart, &chart.items[item].backpointer, steps);
                continue;
            }
            match (new, best) {
                (Action::Reduce(rule), Action::Shift(token)) => {
                    return grammar.prefers_reduce(rule, &token.terminal);
                }
                (Action::Shift(token), Action::Reduce(rule)) => {
                    return grammar
                        .prefers_reduce(rule, &token.terminal)
                        .map(|reduce| !reduce);
                }
                (Action::Shift(new), Action::Shift(best)) if new.terminal == best.terminal => {}
                (Action::Reduce(new), Action::Reduce(best)) if std::ptr::eq(new, best) => {}
                _ => return None,
            }
            left.pop();
            right.pop();
        }
    }

    /// Reports that no terminal expected in the last column matches at the current position.
    fn unexpected(&self, chart: &Chart, tokenizer: &Tokenizer) -> Result<Ast, SwiftletError> {
        let mut expected: Vec<u32> = Vec::new();
        for item in chart.column() {
            if let Step::Terminal(id) = self.rules.step(chart.items[item].place)
                && !expected.contains(&id)
            {
                expected.push(id);
            }
        }
        let (line, column) = tokenizer.get_line_column();
        Err(LexerError::Tokenization {
            location: tokenizer.get_start(),
            line,
            column,
            expected: expected
                .into_iter()
                .filter_map(|id| self.rules.terminal(id).1.as_ref())
                .map(|def| def.value.clone())
                .collect(),
            text: tokenizer.get_text().to_string(),
            caret: tokenizer.caret(),
        }
        .into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::grammar::Algorithm;
    use crate::load_grammar::load_grammar;
    use crate::parser::clr::ClrParser;

    fn normalize_grammar(grammar: &str) -> String {
        let mut normalized = grammar
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .collect::<Vec<_>>()
            .join("\n");
        normalized.push('\n');
        normalized
    }

    fn test_frontend(grammar: &str, _parser_opt: Arc<ParserConfig>) -> Arc<GrammarRuntime> {
        load_grammar(&normalize_grammar(grammar)).expect("failed to load grammar")
    }

    #[test]
    fn earley_parser_parses_and_explicit_ambiguity_returns_tree() {
        let grammar = r#"
        start: a
        a: "x" | "x"
        "#;
        let parser_opt = Arc::new(ParserConfig::default());
        let pf = test_frontend(grammar, parser_opt.clone());
        let earley = EarleyParser::new(pf.clone(), parser_opt);
        let mut tk = pf.tokenizer("x");
        assert!(earley.parse(&mut tk).is_ok());

        let explicit_opt = Arc::new(ParserConfig {
            algorithm: Algorithm::Earley,
            ambiguity: Ambiguity::Explicit,
            ..ParserConfig::default()
        });
        let explicit_pf = test_frontend(grammar, explicit_opt.clone());
        let explicit = EarleyParser::new(explicit_pf.clone(), explicit_opt);
        let mut tk = explicit_pf.tokenizer("x");
        let ast = explicit.parse(&mut tk).unwrap();
        assert_eq!(ast.tree_name(), Some("_ambiguity"));
    }

    #[test]
    fn earley_handles_contextual_terminals() {
        let grammar = r#"
        start: "select" NAME
        NAME: /[a-z]+/
        %import WS
        %ignore WS
        "#;

        let _opt = Arc::new(ParserConfig {
            ..ParserConfig::default()
        });
        let _pf = test_frontend(grammar, _opt.clone());
        let parser = EarleyParser::new(_pf.clone(), _opt);
        let mut tk = _pf.tokenizer("select users");
        assert!(parser.parse(&mut tk).is_ok());
    }

    #[test]
    fn earley_prefers_longer_same_priority_match_when_shorter_branch_cannot_finish() {
        let grammar = r#"
        start: AB C | A B
        AB: "ab"
        A: "a"
        B: "b"
        C: "c"
        "#;

        let parser_opt = Arc::new(ParserConfig::default());
        let pf = test_frontend(grammar, parser_opt.clone());
        let parser = EarleyParser::new(pf.clone(), parser_opt);
        let mut tk = pf.tokenizer("abc");
        assert!(parser.parse(&mut tk).is_ok());
    }

    /// Random operators (binary, prefix and postfix, some sharing a level) and random texts: Earley
    /// has to choose the tree that the LR tables lead to, with and without its shortcut.
    #[test]
    fn precedence_leads_to_the_same_tree_as_lr_tables() {
        let mut seed = 7u64;
        let mut random = |limit: usize| {
            seed = seed
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (seed >> 33) as usize % limit
        };
        let operators = ["+", "-", "*", "/", "^", "!", "~"];
        let mut compared = 0;
        for _ in 0..150 {
            let mut levels: Vec<Vec<&str>> = vec![Vec::new(); 1 + random(4)];
            // 0: binary, 1: prefix, 2: postfix, 3: ternary with a colon.
            let mut kinds = Vec::new();
            let mut alternatives = Vec::new();
            for operator in operators {
                let kind = [0, 0, 0, 1, 2, 3][random(6)];
                let level = random(levels.len());
                levels[level].push(operator);
                kinds.push(kind);
                alternatives.push(match kind {
                    0 => format!("e \"{operator}\" e"),
                    1 => format!("\"{operator}\" e"),
                    2 => format!("e \"{operator}\""),
                    _ => format!("e \"{operator}\" e \":\" e"),
                });
            }
            // The same operators written in other ways must not change the choice.
            if kinds[0] == 0 && kinds[1] == 0 && random(2) == 0 {
                let group = [
                    "e (\"+\" | \"-\") e",
                    "(e \"+\" | e \"-\") e",
                    "e (\"+\" e | \"-\" (e | \"(\" e \")\"))",
                ][random(3)];
                alternatives.splice(..2, [group.to_string()]);
            }
            let expand = ["", "?"][random(2)];
            let separator = [" | ".to_string(), format!("\n{expand}e: ")][random(2)].clone();
            let mut grammar = format!(
                "start: e\n{expand}e: {} | \"1\"\n",
                alternatives.join(&separator)
            );
            if kinds.contains(&3) {
                let level = random(levels.len());
                levels[level].push(":");
            }
            for level in levels.iter().filter(|level| !level.is_empty()) {
                let directive = ["%left", "%right"][random(2)];
                grammar += &format!("{directive} \"{}\"\n", level.join("\" \""));
            }
            let frontend = load_grammar(&grammar).unwrap();
            let config = Arc::new(ParserConfig::default());
            let earley = EarleyParser::new(frontend.clone(), config.clone());
            let mut forest = EarleyParser::new(frontend.clone(), config.clone());
            assert!(forest.shortcut.take().is_some());
            let clr = ClrParser::new(frontend.clone(), config.clone());
            let lalr = LalrParser::new(frontend.clone(), config);
            lalr.check()
                .unwrap_or_else(|err| panic!("{err}\n{grammar}"));

            for _ in 0..40 {
                let mut text = "1".to_string();
                for _ in 0..random(6) {
                    let index = random(operators.len());
                    let operator = operators[index];
                    let other = ["1", "1", "1+1"][random(3)];
                    let other = if kinds[0] == 0 { other } else { "1" };
                    text = match kinds[index] {
                        0 if random(2) == 0 => format!("{other}{operator}{text}"),
                        0 => format!("{text}{operator}{other}"),
                        1 => format!("{operator}{text}"),
                        2 => format!("{text}{operator}"),
                        _ => format!("{text}{operator}1:{other}"),
                    };
                }
                let parse = |parser: &dyn ParserBackend| {
                    let tree = parser.parse(&mut frontend.tokenizer(&text));
                    tree.ok().map(|tree| format!("{tree:?}"))
                };
                let expected = parse(&lalr);
                assert_eq!(parse(&clr), expected, "{text}\n{grammar}");
                // An LR parser may give up on a text after settling a conflict; Earley does not.
                if expected.is_some() {
                    assert_eq!(parse(&earley), expected, "{text}\n{grammar}");
                    assert_eq!(parse(&forest), expected, "{text}\n{grammar}");
                    compared += 1;
                }
            }
        }
        assert!(compared > 4000, "{compared}");
    }
}
