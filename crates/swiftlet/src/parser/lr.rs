//! Table-driven LR parsing shared by the CLR and LALR backends, which only differ in how they
//! build the ACTION and GOTO tables.

use crate::error::{ParseError, SwiftletError};
use crate::lexer::{TokenMatch, TokenProbe};
use crate::{
    ParserConfig,
    ast::{ALIAS_SEPARATOR, Ast, drop_all},
    grammar::{Rule, RuleMeta},
    lexer::{Pattern, Symbol, TerminalDef, Token, Tokenizer},
    non_terms,
    parser::ParserBackend,
    parser::utils::{ROOT_RULE, seq_in_rule_alias},
    parser_frontends::GrammarRuntime,
    terms,
};
use indexmap::IndexSet;
use rustc_hash::{FxHashMap, FxHashSet};
use std::iter::Iterator;
use std::sync::Arc;

pub(crate) type SymbolMap = FxHashMap<Arc<Symbol>, Vec<(usize, Arc<Rule>)>>;
pub(crate) type Action = FxHashMap<(usize, Arc<Symbol>), IndexSet<ParseAction>>;
pub(crate) type GoTo = FxHashMap<(usize, Arc<Symbol>), usize>;

/// Describes a parser table action for an LR automaton (internal use only).
#[derive(Debug, Hash, PartialEq, Eq, Clone)]
pub(crate) enum ParseAction {
    Shift(usize),
    Reduce(usize),
    Accepted,
}

/// Returns special end-of-input terminal symbol.
pub(crate) fn get_last_symbol() -> Arc<Symbol> {
    terms!("$END")
}

/// Returns the terminal standing for input that no expected terminal matches.
fn unexpected_symbol() -> Arc<Symbol> {
    terms!("$UNEXPECTED")
}

#[inline]
/// Collects grammar rules and constructs a symbol-to-rule index map.
pub(crate) fn setup(
    parser_frontend: Arc<GrammarRuntime>,
    start: Arc<Symbol>,
) -> (Vec<Arc<Rule>>, SymbolMap) {
    let mut rules = parser_frontend.get_parser().get_all_expansion().to_vec();

    let mut mapped: SymbolMap = FxHashMap::default();

    for (index, rule) in rules.iter().enumerate() {
        mapped
            .entry(rule.origin.clone())
            .or_default()
            .push((index, rule.clone()));
    }

    let augmented_grammar = Arc::new(Rule::new(
        non_terms!(ROOT_RULE),
        vec![start],
        Arc::new(RuleMeta::default()),
        0,
    ));
    rules.push(augmented_grammar);
    (rules, mapped)
}

/// Computes the non-terminals that can match nothing.
pub(crate) fn nullable_set(rules: &[Arc<Rule>]) -> FxHashSet<Arc<Symbol>> {
    let mut nullable: FxHashSet<Arc<Symbol>> = FxHashSet::default();
    loop {
        let known = nullable.len();
        for rule in rules {
            if rule.expansion.iter().all(|sym| nullable.contains(sym)) {
                nullable.insert(rule.origin.clone());
            }
        }
        if nullable.len() == known {
            return nullable;
        }
    }
}

/// Runs an LR automaton described by ACTION and GOTO tables. State 0 is the initial state.
pub(crate) struct LrParser {
    parser_frontend: Arc<GrammarRuntime>,
    #[allow(dead_code)]
    parser_conf: Arc<ParserConfig>,
    rules: Vec<Arc<Rule>>,
    action: Action,
    goto: GoTo,
    /// Terminals expected per state, sorted by priority, then literals before
    /// patterns, then definition order.
    /// Precomputed at construction so `get_lookahead` never re-sorts at parse time.
    state_terminals: FxHashMap<usize, Vec<Arc<Symbol>>>,
}

impl LrParser {
    /// Creates a parser from finished tables; `Reduce` actions index into `rules`.
    pub(crate) fn new(
        parser_frontend: Arc<GrammarRuntime>,
        parser_conf: Arc<ParserConfig>,
        rules: Vec<Arc<Rule>>,
        action: Action,
        goto: GoTo,
    ) -> Self {
        let state_terminals = state_terminals(&parser_frontend, &action);

        #[cfg(feature = "debug")]
        if parser_conf.debug {
            debug_tables(&action, &goto);
        }

        Self {
            parser_frontend,
            parser_conf,
            rules,
            action,
            goto,
            state_terminals,
        }
    }

    /// Picks the action to take, or `None` for a conflict: priorities only settle a choice between
    /// reductions, and only if they all differ.
    fn get_next_action<'a>(&self, actions: &'a IndexSet<ParseAction>) -> Option<&'a ParseAction> {
        if actions.len() == 1 {
            return actions.first();
        }
        let mut choices = Vec::with_capacity(actions.len());
        for action in actions {
            let rule = match action {
                ParseAction::Reduce(rule) => *rule,
                ParseAction::Accepted => 0,
                ParseAction::Shift(_) => return None,
            };
            choices.push((self.rules[rule].rule_option.priority(), action));
        }
        choices.sort_by_key(|(priority, _)| *priority);
        if choices.windows(2).any(|pair| pair[0].0 == pair[1].0) {
            return None;
        }
        choices.pop().map(|(_, action)| action)
    }

    /// Describes the conflict between `actions` when `terminal` comes next.
    fn conflict(&self, terminal: &Arc<Symbol>, actions: &IndexSet<ParseAction>) -> SwiftletError {
        let mut choices: Vec<String> = actions
            .iter()
            .map(|action| match action {
                ParseAction::Reduce(rule) => format!("reduce by {}", self.rule_text(*rule)),
                ParseAction::Shift(_) => "shift".to_string(),
                ParseAction::Accepted => "accept".to_string(),
            })
            .collect();
        choices.sort();
        let place = if *terminal == get_last_symbol() {
            "at the end of the text".to_string()
        } else {
            format!("before {}", self.symbol_text(terminal))
        };
        ParseError::Conflict {
            description: format!("{} {place}", choices.join(" or ")),
        }
        .into()
    }

    /// Writes a rule the way the grammar does. A generated rule is named by where it is used.
    fn rule_text(&self, index: usize) -> String {
        let rule = &self.rules[index];
        let expansion = self.expansion_text(&rule.expansion);
        let mut origin = &rule.origin;
        let mut is_whole_rule = true;
        while self.is_helper(origin) {
            let Some(user) = self
                .rules
                .iter()
                .find(|rule| rule.origin != *origin && rule.expansion.contains(origin))
            else {
                break;
            };
            is_whole_rule &= user.expansion.len() == 1 && !self.is_repetition(origin);
            origin = &user.origin;
        }
        let origin = self.symbol_text(origin);
        if is_whole_rule {
            format!("`{origin} -> {expansion}`")
        } else {
            format!("`{expansion}` in `{origin}`")
        }
    }

    fn expansion_text(&self, expansion: &[Arc<Symbol>]) -> String {
        if expansion.is_empty() {
            return "(nothing)".to_string();
        }
        let symbols: Vec<String> = expansion.iter().map(|sym| self.symbol_text(sym)).collect();
        symbols.join(" ")
    }

    /// Writes a symbol the way the grammar does, instead of by a generated name.
    fn symbol_text(&self, symbol: &Arc<Symbol>) -> String {
        /// Longer choices would bury the rest of the message.
        const MAX_CHOICES: usize = 4;

        if symbol.is_terminal() {
            let terminal = self.parser_frontend.get_lexer().get_terminal_def(symbol);
            return match terminal.map(Arc::as_ref) {
                Some(TerminalDef {
                    pattern: Pattern::PatternStr(text),
                    ..
                }) => format!("{text:?}"),
                Some(terminal) if symbol.as_str().starts_with("__PATTERN__") => {
                    format!("/{}/", terminal.value)
                }
                _ => symbol.as_str().to_string(),
            };
        }
        if !self.is_helper(symbol) {
            let name = symbol.as_str();
            return name
                .split(ALIAS_SEPARATOR)
                .next()
                .unwrap_or(name)
                .to_string();
        }
        let choices: Vec<&Arc<Rule>> = self
            .rules
            .iter()
            .filter(|rule| rule.origin == *symbol)
            .filter(|rule| rule.expansion.first().is_none_or(|first| first != symbol))
            .collect();
        let repeat = if self.is_repetition(symbol) { "+" } else { "" };
        match choices.as_slice() {
            [rule] if rule.len() == 1 => {
                format!("{}{repeat}", self.symbol_text(&rule.expansion[0]))
            }
            choices if choices.len() > MAX_CHOICES => format!("(…){repeat}"),
            choices => {
                let choices: Vec<String> = choices
                    .iter()
                    .map(|rule| self.expansion_text(&rule.expansion))
                    .collect();
                format!("({}){repeat}", choices.join(" | "))
            }
        }
    }

    fn is_helper(&self, symbol: &Arc<Symbol>) -> bool {
        self.rules
            .iter()
            .any(|rule| rule.origin == *symbol && rule.rule_option.is_helper())
    }

    /// Returns whether a helper stands for `x+`, which refers to itself.
    fn is_repetition(&self, symbol: &Arc<Symbol>) -> bool {
        self.rules.iter().any(|rule| {
            rule.origin == *symbol && rule.expansion.first().is_some_and(|sym| sym == symbol)
        })
    }

    #[inline]
    /// Executes reduce action and performs goto transition.
    fn reduce_action(
        &self,
        pos: usize,
        stack_states: &mut Vec<usize>,
        stack_symbols: &mut Vec<Ast>,
    ) -> Result<bool, SwiftletError> {
        let rule = self.rules.get(pos).unwrap();

        let count = rule.expansion.len();
        stack_states.truncate(stack_states.len() - count);
        let mut children = Vec::new();
        for ast in stack_symbols.drain(stack_symbols.len() - count..) {
            if ast.is_suppressed() {
                match ast {
                    // A repetition starts with everything it has matched so far. Copying that
                    // for every item would take quadratic time.
                    Ast::Tree(_, child) if children.is_empty() => children = child,
                    Ast::Tree(_, child) => children.extend(child),
                    Ast::Token(_) => continue,
                }
            } else {
                children.push(ast);
            }
        }

        if (rule.rule_option.is_expand() && children.len() == 1)
            || seq_in_rule_alias(rule, &children)
        {
            stack_symbols.push(children.pop().unwrap());
        } else {
            stack_symbols.push(Ast::Tree(rule.origin.get_value(), children));
        }

        if let Some(index) = stack_states.last()
            && let Some(goto_state) = self.goto.get(&(*index, rule.origin.clone()))
        {
            stack_states.push(*goto_state);
        } else {
            return Err(ParseError::Transition(rule.origin.as_str().to_string()).into());
        }
        Ok(true)
    }

    /// Scans for the next token in `state` by probing all terminals expected there,
    /// returning the highest-priority match. When nothing matches, returns the `$END` sentinel if
    /// the input is used up, and otherwise a sentinel that has no action and so fails the parse.
    ///
    /// Among matches of equal priority the longest wins; the order of the list breaks ties.
    /// A zero-width match is only used when no other terminal matches and the input cannot end.
    ///
    /// The terminal list is pre-sorted at construction time so no allocation occurs here.
    fn get_lookahead(
        &self,
        tokenizer: &mut Tokenizer,
        state: usize,
    ) -> Result<TokenMatch, SwiftletError> {
        // A state has no terminals when it only waits for a rule that can never be completed.
        let terminals = self
            .state_terminals
            .get(&state)
            .map(Vec::as_slice)
            .unwrap_or_default();

        #[cfg(feature = "debug")]
        if self.parser_conf.debug {
            println!();
            println!("state: {}", state);
            println!("terminal_def: ");
            for sym in terminals {
                if let Some(td) = tokenizer.get_terminal_def(sym) {
                    println!("\t{:?}", td);
                }
            }
        }

        // Only the winner becomes a token.
        let mut empty_match = None;
        let mut best: Option<(&Arc<Symbol>, TokenProbe)> = None;
        for sym in terminals {
            let priority = tokenizer
                .get_terminal_def(sym)
                .map_or(0, |terminal| terminal.priority);
            if best
                .as_ref()
                .is_some_and(|(_, found)| found.priority > priority)
            {
                break;
            }
            if let Some(probe) = tokenizer.peek_probe(sym) {
                if probe.is_empty() {
                    empty_match.get_or_insert((sym, probe));
                    continue;
                }
                if best
                    .as_ref()
                    .is_none_or(|(_, found)| probe.next_start > found.next_start)
                {
                    best = Some((sym, probe));
                }
            }
        }
        if let Some((sym, probe)) = best {
            let lookahead = tokenizer.token_match(sym, &probe);
            #[cfg(feature = "debug")]
            if self.parser_conf.debug {
                println!("lookahead: {:?}", lookahead);
            }
            tokenizer.commit_token_match(&lookahead);
            return Ok(lookahead);
        }

        let symbol = if tokenizer.at_end() {
            get_last_symbol()
        } else {
            unexpected_symbol()
        };
        let max_empty = self.parser_frontend.get_parser().max_empty_matches();
        if let Some((sym, probe)) = empty_match
            && tokenizer.empty_matches() < max_empty
            && !self.action.contains_key(&(state, symbol.clone()))
        {
            let lookahead = tokenizer.token_match(sym, &probe);
            tokenizer.commit_token_match(&lookahead);
            return Ok(lookahead);
        }

        Ok(sentinel(symbol))
    }
}

impl ParserBackend for LrParser {
    /// Returns a reference to the parser frontend (no Arc clone).
    fn get_parser_frontend(&self) -> &Arc<GrammarRuntime> {
        &self.parser_frontend
    }

    /// Reports the first conflict that rule priorities do not settle.
    fn check(&self) -> Result<(), SwiftletError> {
        let conflict = self
            .action
            .iter()
            .filter(|(_, actions)| self.get_next_action(actions).is_none())
            .min_by_key(|((state, terminal), _)| (*state, terminal.as_str()));
        match conflict {
            Some(((_, terminal), actions)) => Err(self.conflict(terminal, actions)),
            None => Ok(()),
        }
    }

    /// Drives the shift/reduce loop to completion, returning the root [`Ast`] node.
    ///
    /// Processes tokens one at a time using the precomputed ACTION and GOTO tables.
    /// Returns an error if a shift-reduce conflict can't be resolved by priority, if a
    /// required GOTO entry is missing, or if the input does not conform to the grammar.
    ///
    /// The preferred token is used at every position. Only if the text does not parse that way
    /// are the other matching tokens tried.
    fn parse(&self, tokenizer: &mut Tokenizer) -> Result<Ast, SwiftletError> {
        let result = self.run(tokenizer, |tokenizer, state| {
            self.get_lookahead(tokenizer, state)
        });
        if matches!(
            result,
            Err(SwiftletError::Parse(ParseError::FailedToParse { .. }))
        ) && let Some(tokens) = self.find_tokens(tokenizer)
        {
            let mut tokens = tokens.into_iter();
            return self.run(tokenizer, |_, _| {
                Ok(tokens.next().unwrap_or_else(|| sentinel(get_last_symbol())))
            });
        }
        result
    }
}

/// Outcome of offering a terminal to a parser stack.
enum Advance {
    Accepted,
    /// The terminal was shifted, giving this stack.
    Shifted(usize),
    Failed,
}

/// Limits the search for another way to split a text into tokens, whose cost could otherwise
/// grow exponentially: this many steps, plus as many again per 100 bytes of text.
const TOKEN_SEARCH_STEPS: usize = 10_000;

/// How often rules may be reduced in a row, besides once per rule for every stack entry. Rules
/// that match nothing can otherwise be reduced forever if a priority hides their conflict.
const MAX_REDUCTIONS: usize = 10_000;

/// Creates a token that stands for the end of the input or for unexpected text.
fn sentinel(symbol: Arc<Symbol>) -> TokenMatch {
    TokenMatch {
        token: Arc::new(Token::new("", 0, 0, 0, symbol)),
        next_start: 0,
        next_line: 0,
    }
}

/// A parser stack stored as links to the stack below, so that stacks can share their entries
/// and be compared by index.
struct SharedStacks {
    /// `(stack below, state)`; the entry at 0 is the initial stack.
    entries: IndexSet<(usize, usize)>,
}

impl SharedStacks {
    fn new() -> Self {
        Self {
            entries: IndexSet::from_iter([(0, 0)]),
        }
    }

    fn state(&self, stack: usize) -> usize {
        self.entries[stack].1
    }

    fn push(&mut self, stack: usize, state: usize) -> usize {
        self.entries.insert_full((stack, state)).0
    }

    fn pop(&self, stack: usize, count: usize) -> usize {
        (0..count).fold(stack, |stack, _| self.entries[stack].0)
    }
}

/// A point the token search can continue from.
struct SearchState {
    stack: usize,
    start: usize,
    line: usize,
    /// How many tokens in a row matched nothing.
    empty: usize,
    /// Index of the last token shifted.
    last_token: Option<usize>,
}

impl LrParser {
    /// Searches for a sequence of tokens that parses, preferred tokens first.
    ///
    /// Only parser states are tracked; the caller builds the tree from the result.
    fn find_tokens(&self, tokenizer: &mut Tokenizer) -> Option<Vec<TokenMatch>> {
        let (end_start, end_line) = tokenizer.position();
        tokenizer.commit_position(0, 0);
        let found = self.search_tokens(tokenizer);
        tokenizer.commit_position(end_start, end_line);
        found
    }

    fn search_tokens(&self, tokenizer: &mut Tokenizer) -> Option<Vec<TokenMatch>> {
        let max_empty = self.parser_frontend.get_parser().max_empty_matches();
        let max_steps = TOKEN_SEARCH_STEPS * (1 + tokenizer.get_text().len() / 100);
        let mut stacks = SharedStacks::new();
        // Shifted tokens, each linked to the one before it.
        let mut tokens: Vec<(Option<usize>, TokenMatch)> = Vec::new();
        let mut visited: FxHashSet<(usize, usize)> = FxHashSet::from_iter([(0, 0)]);
        let mut pending = vec![SearchState {
            stack: 0,
            start: 0,
            line: 0,
            empty: 0,
            last_token: None,
        }];
        let mut steps = 0;

        while let Some(current) = pending.pop() {
            tokenizer.commit_position(current.start, current.line);
            let mut next = Vec::new();
            for lookahead in self.matching_tokens(tokenizer, stacks.state(current.stack)) {
                if steps > max_steps {
                    return None;
                }
                let is_empty = lookahead.token.start() == lookahead.token.end();
                let terminal = &lookahead.token.terminal;
                match self.advance(&mut stacks, current.stack, terminal, max_steps, &mut steps) {
                    Advance::Accepted => {
                        let mut found = Vec::new();
                        let mut link = current.last_token;
                        while let Some(index) = link {
                            let (previous, token) = &tokens[index];
                            found.push(token.clone());
                            link = *previous;
                        }
                        found.reverse();
                        return Some(found);
                    }
                    Advance::Shifted(stack) => {
                        let empty = if is_empty { current.empty + 1 } else { 0 };
                        if empty <= max_empty && visited.insert((stack, lookahead.next_start)) {
                            next.push(SearchState {
                                stack,
                                start: lookahead.next_start,
                                line: lookahead.next_line,
                                empty,
                                last_token: Some(tokens.len()),
                            });
                            tokens.push((current.last_token, lookahead));
                        }
                    }
                    Advance::Failed => {}
                }
            }
            // The last one pushed is tried first.
            pending.extend(next.into_iter().rev());
        }
        None
    }

    /// Returns every token that matches in `state`, in order of preference. The end of the input
    /// comes after tokens with text and before tokens without any.
    fn matching_tokens(&self, tokenizer: &Tokenizer, state: usize) -> Vec<TokenMatch> {
        let mut matches: Vec<(bool, isize, TokenMatch)> = Vec::new();
        for symbol in self.state_terminals.get(&state).into_iter().flatten() {
            if let Some(probe) = tokenizer.peek_probe(symbol) {
                let token = TokenMatch {
                    token: tokenizer.build_token(probe.start, probe.next_start, probe.line, symbol),
                    next_start: probe.next_start,
                    next_line: probe.next_line,
                };
                matches.push((probe.is_empty(), probe.priority, token));
            }
        }
        // Stable, so that equal matches keep the order of `state_terminals`.
        matches.sort_by(|a, b| {
            a.0.cmp(&b.0)
                .then(b.1.cmp(&a.1))
                .then(b.2.next_start.cmp(&a.2.next_start))
        });
        let first_empty = matches.partition_point(|(is_empty, ..)| !is_empty);
        let mut tokens: Vec<TokenMatch> = matches.into_iter().map(|(.., token)| token).collect();
        if tokenizer.at_end() {
            tokens.insert(first_empty, sentinel(get_last_symbol()));
        }
        tokens
    }

    /// Applies reductions until `terminal` is shifted, accepted or rejected, or `max_steps` is
    /// reached.
    fn advance(
        &self,
        stacks: &mut SharedStacks,
        mut stack: usize,
        terminal: &Arc<Symbol>,
        max_steps: usize,
        steps: &mut usize,
    ) -> Advance {
        while *steps <= max_steps {
            *steps += 1;
            let state = stacks.state(stack);
            let Some(action) = self
                .action
                .get(&(state, terminal.clone()))
                .and_then(|actions| self.get_next_action(actions))
            else {
                return Advance::Failed;
            };
            match action {
                ParseAction::Accepted => return Advance::Accepted,
                ParseAction::Shift(state) => return Advance::Shifted(stacks.push(stack, *state)),
                ParseAction::Reduce(rule) => {
                    let rule = &self.rules[*rule];
                    let below = stacks.pop(stack, rule.expansion.len());
                    let Some(state) = self.goto.get(&(stacks.state(below), rule.origin.clone()))
                    else {
                        return Advance::Failed;
                    };
                    stack = stacks.push(below, *state);
                }
            }
        }
        Advance::Failed
    }

    /// Runs the shift/reduce loop on the tokens that `next_token` returns for each state.
    fn run(
        &self,
        tokenizer: &mut Tokenizer,
        mut next_token: impl FnMut(&mut Tokenizer, usize) -> Result<TokenMatch, SwiftletError>,
    ) -> Result<Ast, SwiftletError> {
        let mut stack_states = vec![0usize];
        let mut stack_symbols = Vec::new();
        let mut lookahead = next_token(tokenizer, 0)?;
        let mut reductions = 0;
        let mut max_reductions = MAX_REDUCTIONS;

        loop {
            let state = *stack_states.last().unwrap();
            if reductions <= max_reductions
                && let Some(lr_table) = self.action.get(&(state, lookahead.token.terminal.clone()))
            {
                #[cfg(feature = "debug")]
                if self.parser_conf.debug {
                    println!("\nstate: {:?} | lookahead: {:?}", state, lookahead);
                    println!("lr_table: {:?}", lr_table);
                }
                // Check SR & RR conflict
                match self.get_next_action(lr_table) {
                    Some(action) => match action {
                        ParseAction::Accepted => break,
                        ParseAction::Shift(pos) => {
                            stack_states.push(*pos);
                            stack_symbols.push(Ast::Token(lookahead.token.clone()));
                            reductions = 0;
                            max_reductions = MAX_REDUCTIONS + stack_states.len() * self.rules.len();
                            lookahead = next_token(tokenizer, *pos)?;
                        }
                        ParseAction::Reduce(pos) => {
                            reductions += 1;
                            self.reduce_action(*pos, &mut stack_states, &mut stack_symbols)?;
                        }
                    },
                    None => return Err(self.conflict(&lookahead.token.terminal, lr_table)),
                }
            } else {
                let (line, column) = tokenizer.get_line_column();
                let location = tokenizer.get_start();
                let expected = self
                    .state_terminals
                    .get(&state)
                    .map(|sym| {
                        sym.iter()
                            .filter_map(|s| tokenizer.get_terminal_def(s))
                            .map(|td| td.value.clone())
                            .collect()
                    })
                    .unwrap_or_default();
                let text = tokenizer.get_text().to_string();
                let caret = tokenizer.caret();
                // The nodes built so far may be deeply nested.
                drop_all(std::mem::take(&mut stack_symbols));
                return Err(ParseError::FailedToParse {
                    location,
                    line,
                    column,
                    expected,
                    text,
                    caret,
                }
                .into());
            }
        }
        if let Some(ast) = stack_symbols.pop() {
            return Ok(ast);
        }
        let (line, column) = tokenizer.get_line_column();
        let location = tokenizer.get_start();
        let text = tokenizer.get_text().to_string();
        let caret = tokenizer.caret();
        Err(ParseError::FailedToParse {
            location,
            line,
            column,
            expected: vec![],
            text,
            caret,
        }
        .into())
    }
}

/// Lists the terminals that have an action in each state, in matching order.
fn state_terminals(
    parser_frontend: &GrammarRuntime,
    action: &Action,
) -> FxHashMap<usize, Vec<Arc<Symbol>>> {
    let lexer = parser_frontend.get_lexer();
    let mut state_terminals: FxHashMap<usize, Vec<Arc<Symbol>>> = FxHashMap::default();
    for (state, symbol) in action.keys() {
        let terminals = state_terminals.entry(*state).or_default();
        if lexer.get_terminal_def(symbol).is_some() {
            terminals.push(symbol.clone());
        }
    }
    for terminals in state_terminals.values_mut() {
        terminals.sort_by(|a, b| {
            let da = lexer.get_terminal_def(a).unwrap();
            let db = lexer.get_terminal_def(b).unwrap();
            db.priority
                .cmp(&da.priority)
                .then(da.tie_break().cmp(&db.tie_break()))
        });
    }
    state_terminals
}

/// Prints the ACTION and GOTO tables for debug tracing.
#[cfg(feature = "debug")]
fn debug_tables(action: &Action, goto: &GoTo) {
    let action_table = "Action Table";
    println!("\n{}", action_table);
    println!("{}", "=".repeat(action_table.len()));

    let max_symbol_len = |symbols: &mut dyn Iterator<Item = &Arc<Symbol>>| {
        let mut max_len = 0;
        for symbol in symbols {
            max_len = max_len.max(symbol.get_value().len());
        }
        max_len
    };

    let mut _action = action
        .iter()
        .map(|((index, symbol), v)| (index, symbol.clone(), v.clone()))
        .collect::<Vec<_>>();
    _action.sort_unstable_by(|a, b| a.0.cmp(b.0));

    let _symbol_max_len = max_symbol_len(&mut _action.iter().map(|(_, symbol, _)| symbol));

    _action.iter().for_each(|(index, symbol, v)| {
        let _symbol_value = symbol.get_value();
        println!(
            "\t{} | {}{}-> {:?}",
            index,
            symbol.get_value(),
            " ".repeat(_symbol_max_len + 2 - _symbol_value.len()),
            v
        );
    });

    let goto_table = "Goto Table";
    println!("\n{}", goto_table);
    println!("{}", "-".repeat(goto_table.len()));

    let mut _goto = goto
        .iter()
        .map(|((index, symbol), next_index)| (index, symbol.clone(), next_index))
        .collect::<Vec<_>>();
    _goto.sort_unstable_by(|a, b| a.0.cmp(b.0));

    let _goto_max_len = max_symbol_len(&mut _goto.iter().map(|(_, symbol, _)| symbol));

    _goto.iter().for_each(|(index, symbol, next_index)| {
        let _symbol_value = symbol.get_value();
        println!(
            "\t{} | {}{}-> {}",
            index,
            _symbol_value,
            " ".repeat(_goto_max_len + 2 - _symbol_value.len()),
            next_index
        );
    });
}
