use crate::actions::{Actions, BuildError, Children, Lexeme, Tagged, run_on_tree};
use crate::ast::{Ast, NodeName, drop_all, without_alias_suffix};
use crate::error::{Details, LexerError, ParseError, SwiftletError};
use crate::grammar::{KeptStrings, Rule, RuleMeta, kept_terminals};
use crate::lexer::{Symbol, TerminalDef, Token, TokenProbe, Tokenizer};
use crate::parser::ParserBackend;
use crate::parser::earley_chart::{Backpointer, Chart, Choice, DottedRules, Item, Step, to_id};
use crate::parser::earley_steps::Steps;
use crate::parser::lalr::LalrParser;
use crate::parser::lr::{ActionBuilder, Builder, Failure, LrParser};
use crate::parser::lr_table::Expected;
use crate::parser::memory::{self, Memory, Sequence, Sequences};
use crate::parser::utils::{ROOT_RULE, seq_in_rule_alias};
use crate::parser_frontends::{GrammarRules, GrammarRuntime};
use crate::span::Span;
use crate::{Ambiguity, ParserConfig, non_terms};
use rustc_hash::{FxHashMap, FxHashSet};
use std::collections::BTreeMap;
use std::collections::hash_map::Entry;
use std::rc::Rc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, OnceLock};

/// A token that matches at the current position, for an item that waits for it.
struct Candidate<'g> {
    symbol: &'g Arc<Symbol>,
    terminal: &'g TerminalDef,
    probe: TokenProbe,
    item: u32,
}

impl Candidate<'_> {
    fn token(&self, tokenizer: &Tokenizer, config: &ParserConfig) -> Token {
        let probe = &self.probe;
        let is_dropped = config.drops(self.terminal);
        tokenizer.build_token(
            probe.start,
            probe.next_start,
            probe.line,
            self.symbol,
            is_dropped,
        )
    }
}

/// `EarleyParser::prefer_derivations` numbers items in the order in which it finishes them,
/// starting with 1. These mark items that can be evaluated, and those that cannot be used for now:
/// they are being evaluated, or have no result as long as others are.
const UNRANKED: u32 = 0;
const BLOCKED: u32 = u32::MAX;

/// One step of building the tree of a single derivation, from left to right.
enum BuildTask {
    /// Add the nodes of an item.
    Item(u32),
    /// Add a token of the chart.
    Token(u32),
    /// Start the children of the rule of this completed item.
    Open(u32),
    /// Turn the nodes added since the matching `Open` into what the rule of this completed item
    /// contributes.
    Close(u32),
    /// Add a node for a symbol of a `[...]` that the text left out.
    Missing,
}

/// If `EarleyParser::build_all_sequence` builds items more often than this on average, it starts
/// again and shares the derivations of items that are part of a cycle. For few visits, that takes
/// longer than it saves. The grammars in unit tests are too simple for that.
const REPEATED: usize = if cfg!(test) { 0 } else { 20 };

/// The items that lead back to themselves. Those that also lead to each other have the same value.
type Cycles = FxHashMap<u32, u32>;

/// An item that is part of a cycle, and the items being built that it leads back to.
type Place = (u32, Box<[u32]>);

/// One step of building every derivation, on a stack of values. Each value lists the possible node
/// sequences of an item.
enum BuildAllTask {
    /// Push the sequences of an item.
    Item(u32),
    /// Push the sequences of a completed rule, unless there is nothing to add them to.
    Completer(u32),
    /// Push one empty sequence.
    Empty,
    /// Append nodes for this many symbols of a `[...]` that the text left out to the top value.
    Missing(usize),
    /// Append a token to the top value. It is only a part of the text if it is left out of the tree.
    Token(Token),
    /// Take the top two values: the children of an item so far, and those of this completed item
    /// on top, which are added to them.
    Attach(u32),
    /// Add the derivations in the top value to the value below.
    Merge,
    /// Mark an item as finished.
    Leave(u32),
}

/// LR tables for a grammar with `%left` or `%right`.
struct Shortcut {
    tables: LrParser,
    /// All terminals, if the grammar has rule priorities. Those can favor a tree with other tokens,
    /// so the tables are only right if there are no others to choose from.
    all_terminals: Option<Expected>,
}

impl Shortcut {
    /// Parses with the tables. Fails if they may not lead to the right tree.
    fn run<B: Builder>(
        &self,
        tokenizer: &mut Tokenizer,
        builder: &mut B,
    ) -> Result<B::Node, B::Error> {
        match &self.all_terminals {
            Some(all) => self.tables.run_certain(tokenizer, builder, all),
            None => self.tables.run_preferred(tokenizer, builder),
        }
    }
}

/// What to find out about a text.
#[derive(Clone, Copy, Eq, PartialEq)]
enum Goal {
    Tree,
    /// Only whether there is a tree, and the error if there is none. The tree has no nodes then.
    /// This keeps one derivation of each item, so it takes less time and memory if there are many.
    Check,
}

/// What `EarleyParser::accept` found for a text that parses.
enum Accepted {
    /// The text was only checked.
    Checked,
    /// This item has a single derivation, or only one that counts.
    Derivation(u32),
    /// The text is ambiguous, and this has all its trees.
    Trees(Ast),
}

/// A finished parse. Nothing is built from a single derivation yet.
struct Parsed<'g> {
    chart: Chart<'g>,
    accepted: Accepted,
}

/// Builds what `EarleyParser::build` returns, from left to right and children first.
trait Output {
    type Node;
    type Error: From<SwiftletError>;

    /// About how many bytes a token and a rule take up.
    const TOKEN_BYTES: usize;
    const RULE_BYTES: usize;

    fn token(&mut self, token: &Token) -> Result<Self::Node, Self::Error>;

    /// Builds the node for the rule of the completed item `completer`.
    fn rule(
        &mut self,
        chart: &Chart,
        completer: u32,
        nodes: &mut Vec<Self::Node>,
        first: usize,
        span: Span,
    ) -> Result<Self::Node, Self::Error>;

    /// Builds the node for a symbol of a `[...]` that the text left out.
    fn missing(&mut self) -> Result<Self::Node, Self::Error>;

    /// Builds the root for a start rule that did not become a single node.
    fn root(
        &mut self,
        name: &str,
        nodes: Vec<Self::Node>,
        span: Span,
    ) -> Result<Self::Node, Self::Error>;

    /// Returns whether `children` is just the node of an alias of `rule`.
    fn is_alias(&self, chart: &Chart, rule: &Rule, children: &[Self::Node]) -> bool;

    /// Drops the nodes of a failed parse.
    fn discard(nodes: Vec<Self::Node>) {
        drop(nodes);
    }
}

/// Builds the tree.
struct TreeOutput;

impl Output for TreeOutput {
    type Node = Ast;
    type Error = SwiftletError;

    const TOKEN_BYTES: usize = memory::LEAF;
    const RULE_BYTES: usize = memory::TREE;

    fn token(&mut self, token: &Token) -> Result<Ast, SwiftletError> {
        Ok(Ast::Token(token.clone()))
    }

    fn rule(
        &mut self,
        chart: &Chart,
        completer: u32,
        nodes: &mut Vec<Ast>,
        first: usize,
        span: Span,
    ) -> Result<Ast, SwiftletError> {
        let children = nodes.drain(first..).collect();
        Ok(Ast::Tree(chart.name(completer).at(span), children))
    }

    fn missing(&mut self) -> Result<Ast, SwiftletError> {
        Ok(Ast::Missing)
    }

    fn root(&mut self, name: &str, nodes: Vec<Ast>, span: Span) -> Result<Ast, SwiftletError> {
        Ok(Ast::Tree(NodeName::from(name).at(span), nodes))
    }

    fn is_alias(&self, _: &Chart, rule: &Rule, children: &[Ast]) -> bool {
        seq_in_rule_alias(rule, children)
    }

    fn discard(nodes: Vec<Ast>) {
        // They may be deeply nested.
        drop_all(nodes);
    }
}

/// Runs the user's actions instead of building a tree.
struct ActionOutput<'t, 'a, A> {
    /// The text that is parsed. Tokens have a copy of their own.
    text: &'t str,
    actions: &'a mut A,
}

impl<'t, A: Actions<'t>> Output for ActionOutput<'t, '_, A> {
    /// Tagged with the completed item instead of the number of its rule.
    type Node = Tagged<A::Value>;
    type Error = A::Error;

    const TOKEN_BYTES: usize = size_of::<Tagged<A::Value>>();
    const RULE_BYTES: usize = size_of::<Tagged<A::Value>>();

    fn token(&mut self, token: &Token) -> Result<Self::Node, A::Error> {
        let lexeme = Lexeme::new(self.text, token.start(), token.end(), token.line());
        let value = self.actions.token(token.terminal(), lexeme)?;
        Ok(Tagged { value, rule: None })
    }

    fn rule(
        &mut self,
        chart: &Chart,
        completer: u32,
        nodes: &mut Vec<Self::Node>,
        first: usize,
        span: Span,
    ) -> Result<Self::Node, A::Error> {
        let name = without_alias_suffix(chart.name(completer));
        let children = Children::new(nodes.drain(first..), span);
        Ok(Tagged {
            value: self.actions.rule(name, children)?,
            rule: Some(completer),
        })
    }

    fn missing(&mut self) -> Result<Self::Node, A::Error> {
        let value = self.actions.missing()?;
        Ok(Tagged { value, rule: None })
    }

    fn root(
        &mut self,
        name: &str,
        mut nodes: Vec<Self::Node>,
        span: Span,
    ) -> Result<Self::Node, A::Error> {
        let children = Children::new(nodes.drain(..), span);
        let value = self.actions.rule(without_alias_suffix(name), children)?;
        Ok(Tagged { value, rule: None })
    }

    fn is_alias(&self, chart: &Chart, rule: &Rule, children: &[Self::Node]) -> bool {
        let [
            Tagged {
                rule: Some(item), ..
            },
        ] = children
        else {
            return false;
        };
        let is_name = |alias: &String| *chart.name(*item) == alias.as_str();
        let aliases = rule.rule_option.alias_rule();
        aliases.is_some_and(|aliases| aliases.iter().any(is_name))
    }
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
    /// Terminals whose tokens only stay in the tree below some rules. Empty if no rule has a `!`
    /// or if all tokens stay anyway.
    kept_terminals: FxHashSet<Arc<Symbol>>,
    /// Finds the tree that `%left` and `%right` prefer in linear time, for most texts. It is only
    /// a shortcut: building every derivation to choose one takes cubic time.
    shortcut: Option<Shortcut>,
    /// LR tables for a grammar that has no conflicts. Such a grammar is not ambiguous, so the
    /// tables lead to the same tree, only faster. `None` if it has conflicts.
    tables: OnceLock<Option<LrParser>>,
    /// Number of bytes parsed until `tables` was created.
    parsed: AtomicUsize,
}

/// What is known about the LR tables of a grammar before an Earley parser is created.
pub(crate) enum Prepared {
    Nothing,
    /// They have conflicts that make them useless.
    Conflicts,
    Tables(Box<LrParser>),
}

impl EarleyParser {
    pub fn new(parser_frontend: Arc<GrammarRuntime>, parser_config: Arc<ParserConfig>) -> Self {
        Self::with_prepared(parser_frontend, parser_config, Prepared::Nothing)
    }

    /// Creates a parser that does not have to create its LR tables. They must be those that
    /// `prepare` returns for a parser of the same grammar.
    pub(crate) fn with_prepared(
        parser_frontend: Arc<GrammarRuntime>,
        parser_config: Arc<ParserConfig>,
        prepared: Prepared,
    ) -> Self {
        let start_rule = Arc::new(Rule::new(
            Arc::new(Symbol::NonTerminal(ROOT_RULE.into())),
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
        let has_priorities = grammar
            .get_all_expansion()
            .iter()
            .any(|rule| rule.rule_option.declared_priority() > 0);
        let has_preferences = grammar.uses_precedence() || has_priorities;
        let mut tables = OnceLock::new();
        let mut shortcut_tables = None;
        match prepared {
            Prepared::Nothing => {}
            Prepared::Conflicts => tables = OnceLock::from(None),
            Prepared::Tables(known) if grammar.uses_precedence() => shortcut_tables = Some(*known),
            Prepared::Tables(known) => tables = OnceLock::from(Some(*known)),
        }
        let shortcut = Self::allows_shortcut(grammar, &parser_config).then(|| {
            let frontend = parser_frontend.clone();
            // `%left` and `%right` decide before rule priorities do. Conflicts that they do not
            // settle stay conflicts, so priorities never matter where the tables find a tree.
            let tables = shortcut_tables.unwrap_or_else(|| {
                LalrParser::table_parser(frontend, parser_config.clone(), false)
            });
            let expect_all = || tables.table().expect_all(parser_frontend.get_lexer());
            Shortcut {
                all_terminals: has_priorities.then(expect_all),
                tables,
            }
        });
        let mut kept_terminals = kept_terminals(grammar.rules.values().flatten());
        kept_terminals.retain(|terminal| {
            let def = parser_frontend.get_lexer().get_terminal_def(terminal);
            def.is_some_and(|def| parser_config.drops(def))
        });
        Self {
            parser_frontend,
            parser_config,
            rules,
            has_preferences,
            kept_terminals,
            shortcut,
            tables,
            parsed: AtomicUsize::new(0),
        }
    }

    /// Returns the LR tables if the grammar has no conflicts, and if it is worth creating them.
    ///
    /// Creating them takes some microseconds for a small grammar, but many milliseconds for
    /// hundreds of rules. So this waits until the texts were long enough for the tables to have
    /// saved about as much time.
    fn tables(&self, text: &str) -> Option<&LrParser> {
        if !self.allows_tables() {
            return None;
        }
        if let Some(tables) = self.tables.get() {
            return tables.as_ref();
        }
        let parsed = self.parsed.fetch_add(text.len(), Ordering::Relaxed);
        if parsed.saturating_add(text.len()) < self.table_cost() {
            return None;
        }
        self.create_tables()
    }

    /// Returns whether LR tables without conflicts can take the place of the chart.
    fn allows_tables(&self) -> bool {
        // Precedence settles conflicts, but the grammar is still ambiguous. The debug output is
        // about Earley items, and the two parsers write the root of a hidden start rule
        // differently.
        !self.parser_frontend.get_parser().uses_precedence()
            && !self.parser_config.debug
            && !self.parser_config.start.starts_with('_')
    }

    /// Returns the LR tables, which are created if that was not done yet, or `None` if they have
    /// conflicts.
    fn create_tables(&self) -> Option<&LrParser> {
        let create = || {
            let frontend = self.parser_frontend.clone();
            let config = self.parser_config.clone();
            let tables = LalrParser::table_parser(frontend, config, false);
            tables.is_free_of_conflicts().then_some(tables)
        };
        self.tables.get_or_init(create).as_ref()
    }

    /// Returns what a parser for the same grammar can be created with. `Ok` has the tables, if
    /// there are any without conflicts, and `Err` says that there is nothing to know about them.
    pub(crate) fn prepare(&self) -> Result<Option<&LrParser>, ()> {
        if let Some(shortcut) = &self.shortcut {
            let tables = &shortcut.tables;
            // With conflicts, they are still useful, but cannot be written.
            return if tables.is_free_of_conflicts() {
                Ok(Some(tables))
            } else {
                Err(())
            };
        }
        if self.allows_tables() {
            Ok(self.create_tables())
        } else {
            Err(())
        }
    }

    /// Estimates how many bytes of text take as much longer without LR tables as it takes to
    /// create them.
    ///
    /// Large grammars need more time for their tables, but also for each byte without them. So
    /// this only grows in proportion to the size of the grammar. Measured for 13 grammars with 36
    /// to 2435 places, it was 1 to 3 bytes for each place, but 5 to 6 for JSON, SQL and a few long
    /// rules. The fixed part keeps the loss small for such grammars if there is little text.
    fn table_cost(&self) -> usize {
        self.rules.len().saturating_mul(3).saturating_add(500)
    }

    /// Returns whether the LR tables lead to the tree that this parser would choose.
    fn allows_shortcut(grammar: &GrammarRules, config: &ParserConfig) -> bool {
        grammar.uses_precedence()
            && matches!(config.ambiguity, Ambiguity::Resolve)
            // The debug output is about Earley items.
            && !config.debug
            // The two parsers write the root of a hidden start rule differently.
            && !config.start.starts_with('_')
    }

    // -- Tree reconstruction --------------------------------------------------------

    /// Builds the result for the completed start item, following the only backpointer that each
    /// item has (used in resolve mode).
    ///
    /// Works through an explicit task stack, so deeply nested input cannot overflow the
    /// call stack. All nodes share one list, so rules that get no node of their own neither
    /// allocate nor move anything.
    fn build<O: Output>(
        &self,
        chart: &Chart,
        item: u32,
        output: &mut O,
    ) -> Result<O::Node, O::Error> {
        let memory = self.memory();
        memory.add(chart.bytes())?;
        let mut tasks = vec![BuildTask::Item(item)];
        let mut nodes: Vec<O::Node> = Vec::new();
        // Where the children of the open rules start in `nodes`, and the strings they keep.
        let mut open: Vec<(usize, &KeptStrings)> = Vec::new();
        // What the open rules matched so far, and before them what the whole text did.
        let mut spans = vec![Span::NONE];
        let extend = |spans: &mut Vec<Span>, part: Span| {
            if let Some(span) = spans.last_mut() {
                *span = span.join(part);
            }
        };

        while let Some(task) = tasks.pop() {
            // A token or a rule that gets a node, and how much memory that takes.
            let (node, bytes) = match task {
                BuildTask::Item(item) => {
                    // What is missing at the end of a rule comes before its `Close`, because the
                    // items that `leo_chain` returns are not at the end.
                    let missing = chart.missing(item);
                    if missing > 0 && !chart.is_complete(item) {
                        tasks.extend((0..missing).map(|_| BuildTask::Missing));
                    }
                    let close = |completer: u32| {
                        let missing = chart.missing_at_end(completer);
                        let missing = (0..missing).map(|_| BuildTask::Missing);
                        missing.chain([BuildTask::Close(completer)])
                    };
                    match chart.items[item].backpointer {
                        // `prefer_derivations` leaves only one derivation.
                        Backpointer::Init | Backpointer::Several(_) => {}
                        Backpointer::Scan { parent, token } => {
                            tasks.push(BuildTask::Token(token));
                            tasks.push(BuildTask::Item(parent));
                        }
                        Backpointer::Complete { parent, completer } => {
                            tasks.extend(close(completer).rev());
                            tasks.push(BuildTask::Item(completer));
                            tasks.push(BuildTask::Open(completer));
                            tasks.push(BuildTask::Item(parent));
                        }
                        Backpointer::Leo { entry, completer } => {
                            // Rebuild the skipped completions: each level of the chain has the one
                            // below as its last child. The topmost one belongs to `item` itself.
                            let start = tasks.len();
                            let mut below = completer;
                            for item in chart.leo_chain(entry) {
                                tasks.extend(close(below));
                                below = item;
                            }
                            tasks[start..].reverse();
                            tasks.push(BuildTask::Item(completer));
                            let mut below = completer;
                            for item in chart.leo_chain(entry) {
                                tasks.push(BuildTask::Open(below));
                                tasks.push(BuildTask::Item(item));
                                below = item;
                            }
                        }
                    }
                    continue;
                }
                BuildTask::Missing => (output.missing(), O::TOKEN_BYTES),
                BuildTask::Token(token) => {
                    let token = &chart.tokens[token];
                    extend(&mut spans, Span::new(token.start(), token.end()));
                    if !token.terminal_is_hidden {
                        (output.token(token), O::TOKEN_BYTES)
                    } else if open
                        .last()
                        .is_some_and(|(_, kept)| kept.keeps(&token.terminal))
                    {
                        let mut token = token.clone();
                        token.terminal_is_hidden = false;
                        (output.token(&token), O::TOKEN_BYTES)
                    } else {
                        continue;
                    }
                }
                BuildTask::Open(completer) => {
                    let meta = &chart.rule(completer).rule_option;
                    // A helper is part of the rule that uses it.
                    let kept = match open.last() {
                        Some((_, outer)) if meta.is_helper() => outer,
                        _ => meta.kept_strings(),
                    };
                    open.push((nodes.len(), kept));
                    spans.push(Span::NONE);
                    continue;
                }
                BuildTask::Close(completer) => {
                    let first = open.pop().map_or(0, |(first, _)| first);
                    let span = spans.pop().unwrap_or(Span::NONE);
                    extend(&mut spans, span);
                    let rule = chart.rule(completer);
                    let children = &nodes[first..];
                    if Self::is_plain(rule, children.len())
                        || output.is_alias(chart, rule, children)
                    {
                        continue;
                    }
                    let node = output.rule(chart, completer, &mut nodes, first, span);
                    (node, O::RULE_BYTES)
                }
            };
            let counted = node.and_then(|node| {
                nodes.push(node);
                Ok(memory.add(bytes)?)
            });
            if let Err(error) = counted {
                O::discard(nodes);
                return Err(error);
            }
        }
        if nodes.len() == 1
            && let Some(root) = nodes.pop()
        {
            return Ok(root);
        }
        let span = spans.pop().unwrap_or(Span::NONE);
        output.root(&self.parser_config.start, nodes, span)
    }

    /// Queues the tasks that rebuild one derivation of an item. Tasks run last-in, first-out.
    fn expand(&self, chart: &Chart, backpointer: &Backpointer, tasks: &mut Vec<BuildAllTask>) {
        match backpointer {
            // Leo items only exist if no item has several derivations, and this is about just one.
            Backpointer::Init | Backpointer::Leo { .. } | Backpointer::Several(_) => {
                tasks.push(BuildAllTask::Empty)
            }
            Backpointer::Scan { parent, token } => {
                tasks.push(BuildAllTask::Token(chart.tokens[*token].clone()));
                tasks.push(BuildAllTask::Item(*parent));
            }
            Backpointer::Complete { parent, completer } => {
                tasks.push(BuildAllTask::Attach(*completer));
                tasks.push(BuildAllTask::Completer(*completer));
                tasks.push(BuildAllTask::Item(*parent));
            }
        }
    }

    /// Returns whether `token` is part of the tree, or can be: that depends on the rule it ends up
    /// in, which is not known yet if it was found by a helper rule.
    fn may_stay(&self, token: &Token) -> bool {
        // Precomputed flag avoids two starts_with calls per token.
        !token.terminal_is_hidden || self.kept_terminals.contains(&token.terminal)
    }

    /// Returns whether a completed `rule` contributes just its `children` instead of a node,
    /// because it is hidden, expanded or aliased.
    fn is_inlined(rule: &Rule, children: &[Ast]) -> bool {
        Self::is_plain(rule, children.len()) || seq_in_rule_alias(rule, children)
    }

    /// Returns whether a completed `rule` gets no node, no matter what its children are.
    fn is_plain(rule: &Rule, children: usize) -> bool {
        rule.is_hidden || (rule.expand && children == 1)
    }

    /// Counts how often each item below `root` is used by the derivations of other items.
    ///
    /// Items that are part of `cycles` are built any number of times, so what they use counts as
    /// used without end.
    fn count_uses(chart: &Chart, root: u32, cycles: &Cycles) -> FxHashMap<u32, usize> {
        let mut uses: FxHashMap<u32, usize> = FxHashMap::from_iter([(root, 1)]);
        let mut pending = vec![root];
        while let Some(item) = pending.pop() {
            let times = if cycles.contains_key(&item) {
                usize::MAX
            } else {
                1
            };
            for backpointer in chart.derivations(item) {
                for part in Self::parts(backpointer).into_iter().flatten() {
                    let count = uses.entry(part).or_insert(0);
                    if *count == 0 {
                        pending.push(part);
                    }
                    *count = count.saturating_add(times);
                }
            }
        }
        uses
    }

    /// Finds the items below `root` that lead back to themselves, with Tarjan's algorithm.
    fn find_cycles(chart: &Chart, root: u32) -> Cycles {
        /// An item whose parts are being visited.
        struct Frame {
            item: u32,
            parts: Vec<u32>,
            /// The item's own number, and the lowest one of an open item that it leads to.
            number: usize,
            lowest: usize,
        }
        let mut cycles = Cycles::default();
        // The number of each visited item, or `usize::MAX` once its component is finished.
        let mut numbers: FxHashMap<u32, usize> = FxHashMap::default();
        let mut open: Vec<u32> = Vec::new();
        let mut stack: Vec<Frame> = Vec::new();
        let mut next = Some(root);
        loop {
            if let Some(item) = next.take() {
                let number = numbers.len();
                numbers.insert(item, number);
                open.push(item);
                let parts = chart.derivations(item).flat_map(Self::parts).flatten();
                stack.push(Frame {
                    item,
                    parts: parts.collect(),
                    number,
                    lowest: number,
                });
            }
            let Some(top) = stack.last_mut() else {
                return cycles;
            };
            if let Some(part) = top.parts.pop() {
                match numbers.get(&part) {
                    None => next = Some(part),
                    Some(&number) => {
                        if part == top.item {
                            cycles.insert(part, part);
                        }
                        top.lowest = top.lowest.min(number);
                    }
                }
                continue;
            }
            let (item, number, lowest) = (top.item, top.number, top.lowest);
            stack.pop();
            if let Some(user) = stack.last_mut() {
                user.lowest = user.lowest.min(lowest);
            }
            if lowest == number {
                let is_single = open.last() == Some(&item);
                while let Some(part) = open.pop() {
                    numbers.insert(part, usize::MAX);
                    if !is_single {
                        cycles.insert(part, item);
                    }
                    if part == item {
                        break;
                    }
                }
            }
        }
    }

    /// Returns the items of `path`, which are being built, that `item` leads back to. `None` if
    /// `item` is not part of a cycle.
    ///
    /// Those are the last ones: everything after the first one leads to `item` and is led to by
    /// it as well.
    fn context(cycles: &Cycles, path: &[u32], item: u32) -> Option<Box<[u32]>> {
        let component = cycles.get(&item)?;
        let is_related = |other: &&u32| cycles.get(*other) == Some(component);
        let mut context: Vec<u32> = path.iter().rev().take_while(is_related).copied().collect();
        context.sort_unstable();
        Some(context.into())
    }

    /// Returns the items that a derivation is made of.
    fn parts(backpointer: &Backpointer) -> [Option<u32>; 2] {
        match backpointer {
            // Leo items only exist if no item has several derivations, and this is about just one.
            Backpointer::Init | Backpointer::Leo { .. } | Backpointer::Several(_) => [None, None],
            Backpointer::Scan { parent, .. } => [Some(*parent), None],
            Backpointer::Complete { parent, completer } => [Some(*parent), Some(*completer)],
        }
    }

    /// Like `build` but returns the nodes of **every** derivation (for `Ambiguity::Explicit`).
    ///
    /// A cyclic grammar such as `start: start | "x"` has infinitely many derivations. A
    /// derivation that contains itself is left out, which keeps the result finite.
    ///
    /// The derivations of an item that is used more than once are built once and then shared. If
    /// the item is part of a cycle, which ones are left out depends on where it is used: on those
    /// items that are being built and that it leads back to. So its derivations are shared
    /// between places where these are the same. There can be exponentially many ways to get there.
    fn build_all_sequence(&self, chart: &Chart, item: u32) -> Result<Vec<Sequence>, SwiftletError> {
        let memory = self.memory();
        let mut tasks = vec![BuildAllTask::Item(item)];
        let mut values: Vec<Rc<Sequences>> = Vec::new();
        // Empty until items were built too often, see `REPEATED`.
        let mut cycles = Cycles::default();
        let mut uses = Self::count_uses(chart, item, &cycles);
        memory.add(chart.bytes() + uses.len() * 2 * size_of::<(u32, usize)>())?;
        let mut finished: FxHashMap<u32, Rc<Sequences>> = FxHashMap::default();
        // The derivations of items that are part of a cycle, by the items being built that they
        // lead back to. Most are needed just once, and keeping them would mean to copy them. So
        // this is `None` the first time, unless there are none.
        let mut dependent: FxHashMap<Place, Option<Rc<Sequences>>> = FxHashMap::default();
        // The items being built, from the outermost one on.
        let mut path: Vec<u32> = Vec::new();
        // The same items, with the value of `skipped` when they were started.
        let mut active: FxHashMap<u32, usize> = FxHashMap::default();
        // Number of derivations left out so far for containing themselves.
        let mut skipped = 0_usize;
        let mut visits = 0_usize;
        let none = || Rc::new(Sequences::none(&memory));
        // Buffer for the derivations of one item.
        let mut derivations = Vec::new();

        while let Some(task) = tasks.pop() {
            match task {
                BuildAllTask::Item(key) => {
                    let left = uses.get_mut(&key).map_or(0, |left| {
                        *left = left.saturating_sub(1);
                        *left
                    });
                    // Taking it out on the last use saves a copy.
                    let mut shared = if left == 0 {
                        finished.remove(&key)
                    } else {
                        finished.get(&key).cloned()
                    };
                    if shared.is_none() && active.contains_key(&key) {
                        skipped += 1;
                        if cycles.is_empty() && visits > REPEATED * uses.len() {
                            cycles = Self::find_cycles(chart, item);
                            memory.add(cycles.len() * 2 * size_of::<(u32, u32)>())?;
                            uses = Self::count_uses(chart, item, &cycles);
                            tasks = vec![BuildAllTask::Item(item)];
                            values.clear();
                            finished.clear();
                            path.clear();
                            active.clear();
                        } else {
                            values.push(none());
                        }
                        continue;
                    }
                    if shared.is_none()
                        && let Some(context) = Self::context(&cycles, &path, key)
                    {
                        shared = dependent.get(&(key, context)).cloned().flatten();
                    }
                    if let Some(shared) = shared {
                        values.push(shared);
                        continue;
                    }
                    values.push(none());
                    path.push(key);
                    active.insert(key, skipped);
                    visits += 1;
                    tasks.push(BuildAllTask::Leave(key));
                    derivations.extend(chart.derivations(key));
                    let missing = chart.missing(key);
                    for backpointer in derivations.drain(..).rev() {
                        tasks.push(BuildAllTask::Merge);
                        if missing > 0 {
                            tasks.push(BuildAllTask::Missing(missing));
                        }
                        self.expand(chart, backpointer, &mut tasks);
                    }
                }
                BuildAllTask::Completer(key) => {
                    if values.last().is_some_and(|heads| heads.len() == 0) {
                        values.push(none());
                    } else {
                        tasks.push(BuildAllTask::Item(key));
                    }
                }
                BuildAllTask::Leave(key) => {
                    path.pop();
                    let before = active.remove(&key);
                    let Some(value) = values.last() else {
                        continue;
                    };
                    if let Some(context) = Self::context(&cycles, &path, key) {
                        let bytes = size_of_val(&*context) + 2 * size_of::<(u32, [usize; 3])>();
                        match dependent.entry((key, context)) {
                            Entry::Occupied(mut known) => {
                                known.insert(Some(value.clone()));
                            }
                            Entry::Vacant(new) => {
                                memory.add(bytes)?;
                                new.insert((value.len() == 0).then(|| value.clone()));
                            }
                        }
                    } else if (before == Some(skipped) || !cycles.is_empty())
                        && uses.get(&key).is_some_and(|left| *left > 0)
                    {
                        // If something was left out, the result depends on where the item is used.
                        // With `cycles`, that is only so for the items handled above.
                        finished.insert(key, value.clone());
                    }
                }
                BuildAllTask::Empty => values.push(Rc::new(Sequences::empty(&memory)?)),
                BuildAllTask::Merge => {
                    let derivations = values.pop().unwrap_or_else(none);
                    let mut all = values.pop().unwrap_or_else(none);
                    if all.len() == 0 {
                        all = derivations;
                    } else {
                        let mut merged = Sequences::owned(all)?;
                        merged.merge(Sequences::owned(derivations)?);
                        all = Rc::new(merged);
                    }
                    values.push(all);
                }
                BuildAllTask::Missing(count) => {
                    let mut all = Sequences::owned(values.pop().unwrap_or_else(none))?;
                    for _ in 0..count {
                        all.push(&Ast::Missing)?;
                    }
                    values.push(Rc::new(all));
                }
                BuildAllTask::Token(token) => {
                    let mut all = Sequences::owned(values.pop().unwrap_or_else(none))?;
                    all.extend(Span::new(token.start(), token.end()));
                    if self.may_stay(&token) {
                        all.push(&Ast::Token(token))?;
                    }
                    values.push(Rc::new(all));
                }
                BuildAllTask::Attach(completer) => {
                    let rule = chart.rule(completer);
                    let mut tails = Sequences::owned(values.pop().unwrap_or_else(none))?;
                    let heads = values.pop().unwrap_or_else(none);
                    if !self.kept_terminals.is_empty() && !rule.rule_option.is_helper() {
                        tails.settle(rule.rule_option.kept_strings());
                    }
                    tails.wrap(chart.name(completer), |seq| Self::is_inlined(rule, seq))?;
                    values.push(Rc::new(Sequences::join(heads, tails)?));
                }
            }
        }
        let all = Sequences::owned(values.pop().unwrap_or_else(none))?.into_list();
        #[cfg(test)]
        if let Some(expected) = self.build_all_plainly(chart, item, &mut Vec::new(), &mut 5000) {
            assert_eq!(all, expected);
        }
        Ok(all)
    }

    /// Does the same as `build_all_sequence` without sharing anything. Returns `None` if that
    /// takes more than `left` steps.
    #[cfg(test)]
    fn build_all_plainly(
        &self,
        chart: &Chart,
        item: u32,
        path: &mut Vec<u32>,
        left: &mut usize,
    ) -> Option<Vec<Sequence>> {
        let mut all = Vec::new();
        if path.contains(&item) {
            return Some(all);
        }
        path.push(item);
        for backpointer in chart.derivations(item) {
            let [parent, completer] = Self::parts(backpointer);
            let mut heads = match parent {
                Some(parent) => self.build_all_plainly(chart, parent, path, left)?,
                None => vec![Sequence::default()],
            };
            if let Backpointer::Scan { token, .. } = backpointer {
                let token = &chart.tokens[*token];
                for head in &mut heads {
                    head.span = head.span.join(Span::new(token.start(), token.end()));
                    if self.may_stay(token) {
                        head.nodes.push(Ast::Token(token.clone()));
                    }
                }
            }
            let mut tails = vec![Sequence::default()];
            if let Some(completer) = completer {
                let rule = chart.rule(completer);
                tails = self.build_all_plainly(chart, completer, path, left)?;
                for tail in &mut tails {
                    if !rule.rule_option.is_helper() {
                        memory::settle(&mut tail.nodes, rule.rule_option.kept_strings());
                    }
                    if !Self::is_inlined(rule, &tail.nodes) {
                        tail.nodes = vec![Ast::Tree(
                            chart.name(completer).at(tail.span),
                            std::mem::take(&mut tail.nodes),
                        )];
                    }
                }
            }
            *left = left.checked_sub(1 + heads.len() * tails.len())?;
            for head in &heads {
                all.extend(tails.iter().map(|tail| head.followed_by(tail)));
            }
        }
        path.pop();
        for _ in 0..chart.missing(item) {
            all.iter_mut().for_each(|seq| seq.nodes.push(Ast::Missing));
        }
        Some(all)
    }

    /// Turns the start rule's contribution into the root node.
    fn root(&self, Sequence { mut nodes, span }: Sequence) -> Ast {
        if nodes.len() == 1 {
            nodes.remove(0)
        } else {
            let name = NodeName::from(self.parser_config.start.as_str());
            Ast::Tree(name.at(span), nodes)
        }
    }
}

impl ParserBackend for EarleyParser {
    /// Parses with the preferred token at every position, which is fast and usually right.
    ///
    /// If that fails although other tokens could have been chosen, the text is parsed again
    /// following all of them.
    fn parse(&self, token_iter: &mut Tokenizer) -> Result<Ast, SwiftletError> {
        if let Some(shortcut) = &self.shortcut {
            let mut tokenizer = self.parser_frontend.tokenizer(token_iter.get_text());
            if let Ok(ast) = shortcut.run(&mut tokenizer, &mut shortcut.tables.tree_builder()) {
                return Ok(ast);
            }
        }
        if let Some(tables) = self.tables(token_iter.get_text()) {
            let mut tokenizer = self.parser_frontend.tokenizer(token_iter.get_text());
            match tables.parse_unique(&mut tokenizer) {
                Ok(ast) => return Ok(ast),
                Err(SwiftletError::Parse(ParseError::FailedToParse { .. })) => {
                    let mut tokenizer = self.parser_frontend.tokenizer(token_iter.get_text());
                    match tables.find_failure(&mut tokenizer) {
                        Some(failure) if failure.has_alternatives => {
                            let parsed = self.parse_all_tokens(token_iter, Goal::Tree)?;
                            return self.tree(parsed);
                        }
                        Some(failure) => return Err(self.explain(&failure, &mut tokenizer)),
                        None => {}
                    }
                }
                Err(_) => {}
            }
        }
        self.tree(self.parse_for(Goal::Tree, token_iter)?)
    }
}

impl EarleyParser {
    /// Parses with the LR tables and runs `actions` instead of building a tree.
    ///
    /// Returns `None` if there are no tables that lead to the right tree, or if the text does not
    /// parse with them. Then it takes `parse_items_with` to tell what the result is.
    fn parse_with_tables<'t, A: Actions<'t>>(
        &self,
        text: &'t str,
        actions: &mut A,
    ) -> Option<Result<A::Value, A::Error>> {
        let mut builder = ActionBuilder { text, actions };
        let mut result = None;
        if let Some(shortcut) = &self.shortcut {
            let mut tokenizer = self.parser_frontend.tokenizer(text);
            result = Some(shortcut.run(&mut tokenizer, &mut builder));
        }
        if !matches!(result, Some(Ok(_) | Err(BuildError::Action(_))))
            && let Some(tables) = self.tables(text)
        {
            let mut tokenizer = self.parser_frontend.tokenizer(text);
            result = Some(tables.run_unique(&mut tokenizer, &mut builder));
        }
        match result? {
            Ok(root) => Some(Ok(root.value)),
            Err(BuildError::Action(error)) => Some(Err(error)),
            Err(BuildError::Parser(_)) => None,
        }
    }

    /// Parses without LR tables, and then runs `actions` on the derivation that was chosen.
    fn parse_items_with<'t, A: Actions<'t>>(
        &self,
        text: &'t str,
        actions: &mut A,
    ) -> Result<A::Value, A::Error> {
        let mut tokenizer = self.parser_frontend.tokenizer(text);
        let Parsed { chart, accepted } = self.parse_for(Goal::Tree, &mut tokenizer)?;
        match accepted {
            Accepted::Derivation(item) => {
                let mut output = ActionOutput { text, actions };
                let root = self.build(&chart, item, &mut output)?;
                Ok(root.value)
            }
            accepted => {
                let mut ast = self.tree(Parsed { chart, accepted })?;
                ast.strip_alias_suffixes();
                run_on_tree(ast, text, actions)
            }
        }
    }

    /// Parses `text` into the value that `actions` builds.
    pub(crate) fn parse_with<'t, A: Actions<'t>>(
        &self,
        text: &'t str,
        actions: &mut A,
    ) -> Result<A::Value, A::Error> {
        match self.parse_with_tables(text, actions) {
            Some(result) => result,
            None => self.parse_items_with(text, actions),
        }
    }

    /// Returns the tree of a finished parse.
    fn tree(&self, parsed: Parsed) -> Result<Ast, SwiftletError> {
        match parsed.accepted {
            Accepted::Checked => Ok(self.root(Sequence::default())),
            Accepted::Derivation(item) => self.build(&parsed.chart, item, &mut TreeOutput),
            Accepted::Trees(ast) => Ok(ast),
        }
    }

    fn parse_for(
        &self,
        goal: Goal,
        token_iter: &mut Tokenizer,
    ) -> Result<Parsed<'_>, SwiftletError> {
        let mut has_alternatives = false;
        let result = self.parse_preferred(token_iter, &mut has_alternatives, goal);
        // Following all tokens takes more memory still.
        let is_unexpected = matches!(result, Err(SwiftletError::Lexer(_)));
        if is_unexpected && has_alternatives {
            return self.parse_all_tokens(token_iter, goal);
        }
        result
    }

    /// Fails with the right error if the text has no tree, once `chart` has collected so many
    /// derivations that finding out first saves time. They only matter if there is a tree.
    ///
    /// Sets `is_checked` to do this just once.
    fn check_if_crowded(
        &self,
        chart: &Chart,
        is_checked: &mut bool,
        tokenizer: &Tokenizer,
    ) -> Result<(), SwiftletError> {
        if *is_checked || !chart.is_crowded() {
            return Ok(());
        }
        *is_checked = true;
        let mut tokenizer = tokenizer.clone();
        tokenizer.restart();
        self.parse_for(Goal::Check, &mut tokenizer).map(drop)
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
    ) -> Result<(), SwiftletError> {
        let memory = self.memory();
        let is_limited = self.parser_config.max_memory.is_some();
        candidates.clear();
        if from == chart.column_start() {
            tokenizer.look_ahead(|ahead| chart.look_ahead(ahead));
        }
        let mut item = from;
        while item < chart.end() {
            if is_limited {
                memory.check(chart.bytes())?;
            }
            let place = chart.items[item].place;
            if !chart.can_advance(item) {
                item += 1;
                continue;
            }
            match self.rules.step(place) {
                Step::Complete => chart.complete(item, use_leo, tokenizer),
                Step::NonTerminal(symbol) => {
                    let entry = chart.entry(symbol);
                    chart.predict(entry);
                    chart.skip_empty(item, entry);
                }
                Step::Terminal(id) => {
                    // The token is built only if this candidate is used.
                    if let (_, Some(terminal)) = self.rules.terminal(id)
                        && let Some(probe) = tokenizer.probe(terminal)
                    {
                        candidates.push(Candidate {
                            symbol: chart.terminal_name(id),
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
        Ok(())
    }

    /// Returns the error that `parse_preferred` ends with at `failure`.
    ///
    /// What can follow only depends on the symbols that the text so far was reduced to, so this
    /// needs a column for each of them instead of one for each token.
    fn explain(&self, failure: &Failure, tokenizer: &mut Tokenizer) -> SwiftletError {
        self.find_explanation(failure, tokenizer)
            .unwrap_or_else(|error| error)
    }

    fn find_explanation(
        &self,
        failure: &Failure,
        tokenizer: &mut Tokenizer,
    ) -> Result<SwiftletError, SwiftletError> {
        let mut chart = self.new_chart(Goal::Tree);
        let mut candidates = Vec::new();
        tokenizer.commit_position(0, 0);
        let ends = failure.symbols.iter().skip(1).map(|(_, start)| *start);
        for ((symbol, _), (end, line)) in failure.symbols.iter().zip(ends.chain([failure.end])) {
            let from = chart.column_start();
            self.process_column(&mut chart, from, true, tokenizer, &mut candidates)?;
            tokenizer.commit_position(end, line);
            tokenizer.look_ahead(|ahead| chart.start_column_after(symbol, ahead));
        }
        let from = chart.column_start();
        self.process_column(&mut chart, from, true, tokenizer, &mut candidates)?;
        if chart.skips_dead() {
            chart.restart_column_with_all_items();
            let from = chart.column_start();
            self.process_column(&mut chart, from, true, tokenizer, &mut candidates)?;
        }
        Ok(self.unexpected(&chart, tokenizer))
    }

    /// Runs the Earley algorithm, committing to the best token at each position.
    ///
    /// Sets `has_alternatives` if another token was possible somewhere, or if the text could have
    /// ended before a token that was used.
    fn parse_preferred(
        &self,
        tokenizer: &mut Tokenizer,
        has_alternatives: &mut bool,
        goal: Goal,
    ) -> Result<Parsed<'_>, SwiftletError> {
        let max_empty = self.parser_frontend.get_parser().max_empty_matches();
        let mut chart = self.new_chart(goal);
        // The debug output is about a single parse.
        let mut is_checked = goal == Goal::Check || self.parser_config.debug;
        let mut candidates = Vec::new();

        #[cfg(feature = "debug")]
        if self.parser_config.debug {
            println!("\nEarley Parser (deferred tree building)");
            println!("======================================");
        }

        // Each scanned token adds a column.
        for _index in 0_usize.. {
            let from = chart.column_start();
            self.process_column(&mut chart, from, true, tokenizer, &mut candidates)?;
            if chart.may_miss_derivations() {
                chart = self.new_chart(goal).without_leo();
                tokenizer.restart();
                continue;
            }
            self.check_if_crowded(&chart, &mut is_checked, tokenizer)?;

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
            let mut previous: Option<(&Arc<Symbol>, u32)> = None;
            for candidate in &candidates[..used] {
                // Items that wait for the same terminal share the token.
                let token = match previous {
                    Some((symbol, token)) if Arc::ptr_eq(symbol, candidate.symbol) => token,
                    _ => chart.add_token(candidate.token(tokenizer, &self.parser_config)),
                };
                previous = Some((candidate.symbol, token));
                chart.insert(chart.scan(candidate.item, token));
            }
            tokenizer.commit_position(best.probe.next_start, best.probe.next_line);
        }

        if tokenizer.at_end()
            && let Some(accepted) = self.accept(&mut chart, goal)?
        {
            return Ok(Parsed { chart, accepted });
        }
        if chart.skips_dead() {
            chart.restart_column_with_all_items();
            let from = chart.column_start();
            self.process_column(&mut chart, from, true, tokenizer, &mut candidates)?;
        }
        Err(self.unexpected(&chart, tokenizer))
    }

    /// Runs the Earley algorithm following every token that matches at each position.
    ///
    /// Columns stand for positions in the text, and are processed from left to right.
    fn parse_all_tokens(
        &self,
        tokenizer: &mut Tokenizer,
        goal: Goal,
    ) -> Result<Parsed<'_>, SwiftletError> {
        let mut chart = self.new_chart(goal);
        let mut is_checked = goal == Goal::Check || self.parser_config.debug;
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
                self.process_column(&mut chart, from, false, tokenizer, &mut candidates)?;
                processed = chart.end();
                for candidate in &candidates {
                    let probe = &candidate.probe;
                    let token = chart.add_token(candidate.token(tokenizer, &self.parser_config));
                    let item = chart.scan(candidate.item, token);
                    if probe.next_start == position {
                        chart.insert(item);
                    } else {
                        let next = pending.entry(probe.next_start);
                        let (_, items) = next.or_insert((probe.next_line, Vec::new()));
                        items.push(item);
                    }
                }
            }

            self.check_if_crowded(&chart, &mut is_checked, tokenizer)?;

            if tokenizer.at_end()
                && let Some(accepted) = self.accept(&mut chart, goal)?
            {
                return Ok(Parsed { chart, accepted });
            }

            let Some((next, (line, items))) = pending.pop_first() else {
                if chart.skips_dead() {
                    chart.restart_column_with_all_items();
                    continue;
                }
                return Err(self.unexpected(&chart, tokenizer));
            };
            position = next;
            tokenizer.commit_position(position, line);
            chart.start_column();
            for item in items {
                chart.insert(item);
            }
        }
    }

    fn new_chart(&self, goal: Goal) -> Chart<'_> {
        // The debug output lists all items.
        let skips_dead = !self.parser_config.debug;
        let keeps_one = goal == Goal::Check || self.keeps_one_derivation();
        Chart::new(&self.rules, keeps_one, skips_dead)
    }

    /// Starts counting the memory of one step of a parse.
    fn memory(&self) -> Memory {
        Memory::new(self.parser_config.max_memory)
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

    /// Finds out how the text parses if the start rule is complete in the last column.
    fn accept(&self, chart: &mut Chart, goal: Goal) -> Result<Option<Accepted>, SwiftletError> {
        let Some(item) = self.accepted_item(chart) else {
            return Ok(None);
        };
        if goal == Goal::Check {
            return Ok(Some(Accepted::Checked));
        }
        Ok(match self.parser_config.ambiguity {
            Ambiguity::Resolve => {
                if self.has_preferences && chart.has_choices() {
                    self.prefer_derivations(chart, item)?;
                }
                Some(Accepted::Derivation(item))
            }
            // There is only one tree, which takes no copying of nodes.
            Ambiguity::Explicit if !chart.has_choices() => Some(Accepted::Derivation(item)),
            Ambiguity::Explicit => {
                let mut trees: Vec<Ast> = self
                    .build_all_sequence(chart, item)?
                    .into_iter()
                    .map(|seq| self.root(seq))
                    .collect();
                match trees.len() {
                    0 => None,
                    1 => trees.pop().map(Accepted::Trees),
                    _ => {
                        let spans = trees.iter().filter_map(Ast::span);
                        let span = spans
                            .map(|span| Span::new(span.start, span.end))
                            .fold(Span::NONE, Span::join);
                        let name = NodeName::from("_ambiguity").at(span);
                        Some(Accepted::Trees(Ast::Tree(name, trees)))
                    }
                }
            }
        })
    }

    /// Reduces every item below `root` to its best derivation, which `build` then uses.
    ///
    /// `%left` and `%right` decide first. An LR parser would build either tree with a series of
    /// shifts and reductions. At the first step where the two differ it is in the same state for
    /// both, so that is the conflict that it would have to settle. Deciding by that step gives the
    /// tree that CLR and LALR build.
    ///
    /// Otherwise the best derivation has the highest sum of rule priorities, and on a tie the
    /// first one found stays. Derivations that contain themselves are skipped.
    ///
    /// So an item has no result if each of its derivations leads back to an item that is being
    /// evaluated. Trying it again only helps once one of those has a result. Until then it would
    /// fail in the same way, without finishing any other item, so skipping it changes nothing.
    /// Without that, the number of attempts can grow exponentially with the number of cycles.
    ///
    /// With it, an item can only be tried again after another one on a cycle with it got a result.
    /// Those start and end at the same positions in the text, so there is at most one for each
    /// place in the grammar.
    fn prefer_derivations(&self, chart: &mut Chart, root: u32) -> Result<(), SwiftletError> {
        /// An item being evaluated: the derivation to look at next, and the best one so far.
        struct Frame {
            item: u32,
            next: Option<Choice>,
            best: Option<(usize, Choice)>,
            /// How many items were in `failed` before this one.
            failed: u32,
        }
        let frame = |chart: &Chart, item, failed: &[u32]| Frame {
            item,
            failed: to_id(failed.len()),
            next: Some(chart.first_choice(item)),
            best: None,
        };

        let grammar = self.parser_frontend.get_parser();
        let mut steps = grammar
            .uses_precedence()
            .then(|| Steps::new(&self.rules, grammar));
        let memory = self.memory();
        memory.add(chart.bytes() + chart.items.len() * size_of::<u32>())?;

        let mut ranks = vec![UNRANKED; chart.items.len()];
        // The priorities of each finished item, by rank.
        let mut scores: Vec<usize> = Vec::new();
        // The blocked items that are no longer being evaluated, in the order in which they failed.
        let mut failed: Vec<u32> = Vec::new();
        ranks[root as usize] = BLOCKED;
        let mut stack = vec![frame(chart, root, &failed)];
        #[cfg(test)]
        let mut attempts = 1;

        while let Some(top) = stack.last_mut() {
            let item = top.item;
            let Some(choice) = top.next else {
                if let Some((mut score, best)) = top.best {
                    chart.prefer(item, best);
                    let Item {
                        place, backpointer, ..
                    } = chart.items[item];
                    let is_complete = self.rules.step(place) == Step::Complete;
                    if let Some(steps) = &mut steps {
                        steps.finish(&ranks, &backpointer, is_complete.then_some(place));
                    }
                    if is_complete {
                        let priority = chart.rule(item).rule_option.declared_priority();
                        score = score.saturating_add(priority);
                    }
                    scores.push(score);
                    ranks[item as usize] = to_id(scores.len());
                    // Those that failed since this item was started may have led back to it, or to
                    // another one that did.
                    for item in failed.drain(top.failed as usize..) {
                        ranks[item as usize] = UNRANKED;
                    }
                } else {
                    // It stays blocked. The item that needed it goes on with its next derivation.
                    failed.push(item);
                }
                stack.pop();
                continue;
            };

            let backpointer = chart.derivation(item, choice);
            let mut score = 0_usize;
            let mut missing = None;
            for part in Self::parts(backpointer).into_iter().flatten() {
                match ranks[part as usize] {
                    UNRANKED | BLOCKED => {
                        missing = Some(part);
                        break;
                    }
                    rank => score = score.saturating_add(scores[rank as usize - 1]),
                }
            }
            match missing {
                Some(part) if ranks[part as usize] == UNRANKED => {
                    ranks[part as usize] = BLOCKED;
                    stack.push(frame(chart, part, &failed));
                    #[cfg(test)]
                    {
                        attempts += 1;
                        assert!(attempts <= chart.items.len() * (self.rules.len() + 1));
                    }
                    memory.check(
                        steps.as_ref().map_or(0, Steps::bytes)
                            + scores.len() * 2 * size_of::<usize>()
                            + failed.len() * 2 * size_of::<u32>()
                            + stack.len() * 2 * size_of::<Frame>(),
                    )?;
                }
                Some(_) => top.next = chart.next_choice(choice),
                None => {
                    let is_better = top.best.is_none_or(|(best_score, best)| {
                        steps
                            .as_mut()
                            .and_then(|steps| {
                                let best = chart.derivation(item, best);
                                steps.prefers(chart, &ranks, backpointer, best)
                            })
                            .unwrap_or(score > best_score)
                    });
                    if is_better {
                        top.best = Some((score, choice));
                    }
                    top.next = chart.next_choice(choice);
                }
            }
        }
        Ok(())
    }

    /// Reports that no terminal expected in the last column matches at the current position.
    fn unexpected(&self, chart: &Chart, tokenizer: &Tokenizer) -> SwiftletError {
        let mut expected: Vec<u32> = Vec::new();
        for item in chart.column() {
            if let Step::Terminal(id) = self.rules.step(chart.items[item].place)
                && !expected.contains(&id)
            {
                expected.push(id);
            }
        }
        let expected: Vec<_> = expected
            .into_iter()
            .filter_map(|id| self.rules.terminal(id).1.as_ref())
            .collect();
        let (line, column) = tokenizer.get_line_column();
        LexerError::Tokenization {
            location: tokenizer.get_start(),
            line,
            column,
            expected: expected.iter().map(|def| def.value.clone()).collect(),
            details: Box::new(Details {
                expected_names: expected.iter().map(|def| def.display_name()).collect(),
                is_at_end: tokenizer.at_end(),
                reserved: tokenizer.reserved_word(expected.iter().copied()),
                indentation: None,
            }),
            text: tokenizer.get_text().to_string(),
            caret: tokenizer.caret(),
        }
        .into()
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

        let explicit_opt = Arc::new(
            ParserConfig::default()
                .algorithm(Algorithm::Earley)
                .ambiguity(Ambiguity::Explicit),
        );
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

        let _opt = Arc::new(ParserConfig::default());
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

    /// A grammar, the pieces that its texts consist of, and whether it gets LR tables.
    struct Case {
        grammar: &'static str,
        pieces: &'static [&'static str],
        has_tables: bool,
    }

    const CASES: &[Case] = &[
        // Left recursion, `?rule`, aliases and ignored text.
        Case {
            grammar: r#"
            start: sum
            ?sum: product | sum "+" product -> add
            ?product: atom | product "*" atom
            ?atom: N | "(" sum ")"
            N: /[0-9]+/
            %ignore " "
            "#,
            pieces: &["1", "+", "*", "(", ")", " "],
            has_tables: true,
        },
        // Repetitions, options and hidden rules.
        Case {
            grammar: r#"
            start: _item* tail?
            _item: "a" | "[" _item* "]" | pair
            pair: "b" ["c"]
            tail: "." "a"+
            "#,
            pieces: &["a", "b", "c", "[", "]", "."],
            has_tables: true,
        },
        // Right recursion, which uses Leo items, and an empty rule.
        Case {
            grammar: r#"
            start: list
            list: "a" list | "b" _more | end
            _more: list
            end: "c"?
            "#,
            pieces: &["a", "b", "c", "d"],
            has_tables: true,
        },
        // Keywords, names and comments that start like an operator.
        Case {
            grammar: r#"
            start: stmt+
            stmt: "if" NAME ";" | NAME ("/" NAME)? ";"
            NAME: /[a-z]+/
            %ignore /\/\/[^\n]*/
            %ignore /[ \n]+/
            "#,
            pieces: &["if", "x", "/", ";", " ", "\n"],
            has_tables: true,
        },
        // Two terminals match the same text, and either can be right, so the tables have to give up.
        Case {
            grammar: r#"
            start: (a | b) (";" (a | b))*
            a: A "."?
            b: B "!"?
            A: /[a-z]+/
            B: /[a-y]+/
            "#,
            pieces: &["a", "z", ".", "!", ";"],
            has_tables: true,
        },
        // The preferred token is a dead end, so all tokens have to be tried.
        Case {
            grammar: r#"
            start: A "b" "c"? | "a" "d"
            A: /a+b?/
            "#,
            pieces: &["a", "b", "c", "d"],
            has_tables: true,
        },
        // A terminal that can match nothing.
        Case {
            grammar: r#"
            start: "a" OPT "b" OPT
            OPT: /x*/
            "#,
            pieces: &["a", "b", "x", "y"],
            has_tables: true,
        },
        // Characters of several bytes.
        Case {
            grammar: r#"
            start: ("é" | "è" W | W "€")+
            W: /ü+/
            "#,
            pieces: &["é", "è", "ü", "€", "a"],
            has_tables: true,
        },
        // LR(1), but not LALR(1).
        Case {
            grammar: r#"
            start: "a" e "c" | "a" f "d" | "b" f "c" | "b" e "d"
            e: "e"
            f: "e"
            "#,
            pieces: &["a", "b", "c", "d", "e"],
            has_tables: false,
        },
        // Ambiguous grammars.
        Case {
            grammar: r#"
            start: e
            e: e "+" e | "1" | "(" e ")"
            "#,
            pieces: &["1", "+", "(", ")"],
            has_tables: false,
        },
        Case {
            grammar: r#"
            start: a "y"?
            a: "x" | "x"
            "#,
            pieces: &["x", "y"],
            has_tables: false,
        },
        Case {
            grammar: r#"
            start: (a | b)+
            a.2: "x"
            b.1: "x" "y"?
            "#,
            pieces: &["x", "y", "z"],
            has_tables: false,
        },
        Case {
            grammar: r#"
            start: e
            e: e "+" e | e "^" e | "1"
            %left "+"
            %right "^"
            "#,
            pieces: &["1", "+", "^", "2"],
            has_tables: false,
        },
    ];

    /// Returns every text of at most `length` pieces.
    fn texts(pieces: &[&str], length: u32) -> Vec<String> {
        let mut texts = vec![String::new()];
        let mut from = 0;
        for _ in 0..length {
            let end = texts.len();
            for index in from..end {
                for piece in pieces {
                    texts.push(format!("{}{piece}", texts[index]));
                }
            }
            from = end;
        }
        texts
    }

    fn earley(frontend: &Arc<GrammarRuntime>, ambiguity: &Ambiguity, debug: bool) -> EarleyParser {
        let config = ParserConfig::default()
            .ambiguity(ambiguity.clone())
            .debug(debug);
        EarleyParser::new(frontend.clone(), Arc::new(config))
    }

    /// Returns a parser that neither uses tables nor leaves out items.
    fn plain(frontend: &Arc<GrammarRuntime>, ambiguity: &Ambiguity) -> EarleyParser {
        let parser = earley(frontend, ambiguity, true);
        assert!(!parser.new_chart(Goal::Tree).skips_dead());
        assert!(parser.shortcut.is_none());
        assert!(parser.tables(&"x".repeat(100_000)).is_none());
        parser
    }

    /// Returns a parser that leaves out items, but never uses tables.
    fn without_tables(frontend: &Arc<GrammarRuntime>, ambiguity: &Ambiguity) -> EarleyParser {
        let parser = earley(frontend, ambiguity, false);
        assert!(parser.new_chart(Goal::Tree).skips_dead());
        assert!(parser.tables.set(None).is_ok());
        parser
    }

    /// Returns a parser that uses tables from the first text on, if the grammar allows it.
    fn with_tables(frontend: &Arc<GrammarRuntime>, ambiguity: &Ambiguity) -> EarleyParser {
        let parser = earley(frontend, ambiguity, false);
        parser.parsed.store(usize::MAX, Ordering::Relaxed);
        parser.tables("");
        parser
    }

    fn describe(ast: &Ast) -> String {
        let spans: Vec<_> = ast.iter_all().map(Ast::span).collect();
        format!("{ast:?} {spans:?}")
    }

    /// Describes all of the tree, including all positions, or the error message.
    fn outcome(parser: &EarleyParser, text: &str) -> String {
        match parser.parse(&mut parser.parser_frontend.tokenizer(text)) {
            Ok(ast) => describe(&ast),
            Err(err) => format!("error: {err}"),
        }
    }

    /// Compares `parser` to a plain one for all short texts of a grammar.
    fn assert_same_outcomes(
        create: fn(&Arc<GrammarRuntime>, &Ambiguity) -> EarleyParser,
        check: fn(&Case, &EarleyParser),
    ) {
        for case in CASES {
            let frontend = test_frontend(case.grammar, Arc::new(ParserConfig::default()));
            for ambiguity in [Ambiguity::Resolve, Ambiguity::Explicit] {
                let plain = plain(&frontend, &ambiguity);
                let parser = create(&frontend, &ambiguity);
                check(case, &parser);
                let mut accepted = 0;
                for text in texts(case.pieces, 5) {
                    let expected = outcome(&plain, &text);
                    accepted += u32::from(!expected.starts_with("error"));
                    assert_eq!(
                        outcome(&parser, &text),
                        expected,
                        "{text:?} {ambiguity:?}\n{}",
                        case.grammar
                    );
                }
                assert!(accepted > 0, "no text matches\n{}", case.grammar);
            }
        }
    }

    #[test]
    fn leaving_out_items_changes_no_result() {
        assert_same_outcomes(without_tables, |_, _| {});
    }

    /// Only long texts have lists of waiting items that are split into runs.
    #[test]
    fn skipping_known_items_changes_no_result() {
        const PARTS: [&str; 10] = [
            "e", "e", "e", "x", "\"+\"", "\"*\"", "\"a\"", "\"a\"", "x?", "\"+\"?",
        ];
        let mut state = 0x2545_f491_4f6c_dd1d_u64;
        let mut random = move |limit: usize| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            (state >> 33) as usize % limit
        };
        let mut accepted = 0;
        for _ in 0..150 {
            let mut rule = |name: &str, first: &str| {
                let choices = (0..1 + random(4)).map(|_| {
                    let symbols = (0..1 + random(4)).map(|_| PARTS[random(PARTS.len())]);
                    symbols.collect::<Vec<_>>().join(" ")
                });
                format!(
                    "{name}: {first} | {}\n",
                    choices.collect::<Vec<_>>().join(" | ")
                )
            };
            let grammar = format!(
                "start: e\n{}{}",
                rule("e", "e \"+\" e | \"a\""),
                rule("x", "e \"*\" e")
            );
            let frontend = load_grammar(&grammar).unwrap();
            let plain = plain(&frontend, &Ambiguity::Resolve);
            let parser = without_tables(&frontend, &Ambiguity::Resolve);
            for length in [30, 60] {
                let mut text = "a".to_string();
                for _ in 0..length {
                    text += ["+a", "+a", "*a", "a"][random(4)];
                }
                let expected = outcome(&plain, &text);
                accepted += u32::from(!expected.starts_with("error"));
                assert_eq!(outcome(&parser, &text), expected, "{text:?}\n{grammar}");
            }
        }
        assert!(accepted > 50, "{accepted}");
    }

    #[test]
    fn rule_priorities_choose_the_tree_with_the_highest_sum() {
        fn sum(tree: &Ast) -> usize {
            let Ast::Tree(name, children) = tree else {
                return 0;
            };
            let own = match name.as_str() {
                "one" => 1,
                "two" => 5,
                "three" => 6,
                _ => 0,
            };
            own + children.iter().map(sum).sum::<usize>()
        }
        let grammar = r#"
            start: part+
            part: one | two | three
            one.1: "a"
            two.5: "a" "a" | "a" "b"
            three.6: "a" "a" "a" | "b" "a" "a"
        "#;
        let frontend = load_grammar(&normalize_grammar(grammar)).unwrap();
        let best = without_tables(&frontend, &Ambiguity::Resolve);
        let all = without_tables(&frontend, &Ambiguity::Explicit);
        let mut ambiguous = 0;
        for text in texts(&["a", "b"], 9) {
            let parse = |parser: &EarleyParser| parser.parse(&mut frontend.tokenizer(&text));
            let Ok(tree) = parse(&best) else {
                assert!(parse(&all).is_err(), "{text:?}");
                continue;
            };
            let trees = match parse(&all).unwrap() {
                Ast::Tree(name, trees) if name.as_str() == "_ambiguity" => trees,
                tree => vec![tree],
            };
            ambiguous += u32::from(trees.len() > 1);
            assert!(trees.contains(&tree), "{text:?}");
            assert_eq!(Some(sum(&tree)), trees.iter().map(sum).max(), "{text:?}");
        }
        assert!(ambiguous > 50, "{ambiguous}");
    }

    /// Here, an item that cannot be part of a tree is the first one to predict a rule that others
    /// need as well. Leaving out just that item would change which tree is found first.
    #[test]
    fn leaving_out_items_keeps_the_order() {
        let grammar = r#"
            start: v start _y | x x | w | _y "b"* _y
            v: "a" v | x _y | start v WORD
            w: "a"? | x "b" "a" | "a"? w | "b"
            ?x: "a"? start "ab" | v "b" HIGH | "ab"
            _y: "b" | _y | "b"* | WORD v
            WORD: /[a-c]+/
            HIGH.2: /c[ab]/
        "#;
        let frontend = load_grammar(&normalize_grammar(grammar)).unwrap();
        for ambiguity in [Ambiguity::Resolve, Ambiguity::Explicit] {
            let plain = plain(&frontend, &ambiguity);
            let parser = without_tables(&frontend, &ambiguity);
            assert_eq!(outcome(&parser, "bab"), outcome(&plain, "bab"));
        }
    }

    /// Completing all open lists after each element would take hundreds of megabytes.
    #[test]
    fn right_recursive_lists_take_linear_space() {
        let grammars = [
            // Priorities need every derivation.
            r#"
            start: list
            list: "a" "," list | "a" | last
            last.2: "a"
            "#,
            // Several items wait for the rest of the list.
            r#"
            start: list
            list: "a" "," list | "a" "," list ";" | "a" | last
            last: "a"
            "#,
            // The rest of the list is not at the end of the rule.
            r#"
            start: list
            list: "a" "," list end | "a" | last
            last: "a"
            end: ";"?
            "#,
        ];
        for grammar in grammars {
            let frontend = load_grammar(&normalize_grammar(grammar)).unwrap();
            let parse = |config: ParserConfig, length: usize| {
                let parser = EarleyParser::new(frontend.clone(), Arc::new(config));
                assert!(parser.tables.set(None).is_ok());
                outcome(&parser, &vec!["a"; length].join(","))
            };
            let limited = ParserConfig::default().max_memory(Some(10_000_000));
            let tree = parse(limited, 3000);
            assert!(!tree.starts_with("error"), "{tree}\n{grammar}");

            let debug = ParserConfig::default().debug(true);
            let tree = parse(ParserConfig::default(), 30);
            assert_eq!(tree, parse(debug, 30), "{grammar}");
        }
    }

    /// A comma can follow these lists, so all that are open may end after each element.
    #[test]
    fn lists_before_their_separator_take_linear_space() {
        for (rule, end) in [
            (r#""[" list "," "]""#, ",]"),
            (r#""<" list "," value ">""#, "]"),
        ] {
            let grammar = format!(
                "start: value\nvalue.2: \"a\" | \"[\" list \"]\" | {rule}\nlist: value \",\" list | value\n"
            );
            let frontend = load_grammar(&grammar).unwrap();
            for ambiguity in [Ambiguity::Resolve, Ambiguity::Explicit] {
                let text = |length: usize| format!("[{}{end}", vec!["a"; length].join(","));
                let config = ParserConfig::default()
                    .ambiguity(ambiguity.clone())
                    .max_memory(Some(10_000_000));
                let limited = EarleyParser::new(frontend.clone(), Arc::new(config));
                assert!(limited.tables.set(None).is_ok());
                let tree = outcome(&limited, &text(3000));
                assert!(!tree.starts_with("error"), "{tree}\n{grammar}");

                let plain = plain(&frontend, &ambiguity);
                assert_eq!(outcome(&limited, &text(30)), outcome(&plain, &text(30)));
            }
        }
    }

    /// Leo transitions are not enough here, since every text has several trees.
    #[test]
    fn ambiguous_lists_before_their_separator_take_linear_space() {
        let list = r#"
            start: value
            value: "a" | "[" list "]" | "[" list "," "]"
            list: value "," list | value | value "!" | value mark
            mark.2: "!"
            %import WS
            %ignore WS
        "#;
        let frontend = load_grammar(&normalize_grammar(list)).unwrap();
        for ambiguity in [Ambiguity::Resolve, Ambiguity::Explicit] {
            let config = ParserConfig::default()
                .ambiguity(ambiguity.clone())
                .max_memory(Some(20_000_000));
            let limited = EarleyParser::new(frontend.clone(), Arc::new(config));
            assert!(limited.tables.set(None).is_ok());
            let plain = plain(&frontend, &ambiguity);
            for (start, end) in [
                ("[", "!]"),
                ("[", "! , ]"),
                ("[[a!],", "]"),
                ("[[a!,],", ",]"),
            ] {
                let text = |length: usize| format!("{start}{}{end}", vec!["a"; length].join(" , "));
                let tree = outcome(&limited, &text(3000));
                assert!(!tree.starts_with("error"), "{tree}");
                assert_eq!(outcome(&limited, &text(20)), outcome(&plain, &text(20)));
            }
        }
    }

    /// The parser skips levels of the list until it finds a second tree, wherever that is.
    #[test]
    fn a_late_second_tree_is_found() {
        let grammar = r#"
            start: list
            list: item "," list | item
            ?item: "a" | "b" | one | empty "c"
            one.2: "b" | "c"
            empty: "x"?
        "#;
        let frontend = load_grammar(&normalize_grammar(grammar)).unwrap();
        for text in [
            "a,a,a,b",
            "b,a,a,a",
            "a,a,b,a,a,c",
            "c",
            "a,a,a,a",
            "a,b,b,",
            "a,a,c,,a",
        ] {
            for ambiguity in [Ambiguity::Resolve, Ambiguity::Explicit] {
                let parser = without_tables(&frontend, &ambiguity);
                let tree = outcome(&parser, text);
                assert_eq!(tree, outcome(&plain(&frontend, &ambiguity), text), "{text}");
                let has_several = text.contains(['b', 'c']) && !tree.starts_with("error");
                let is_explicit = matches!(ambiguity, Ambiguity::Explicit);
                assert_eq!(
                    tree.contains("_ambiguity"),
                    has_several && is_explicit,
                    "{text}"
                );
            }
        }
    }

    /// In tests, `Steps::prefers` compares every result to that of a plain search. So this only
    /// has to get there in many ways: with empty rules, cycles, and rules that share a beginning.
    #[test]
    fn precedence_and_priorities_work_with_random_grammars() {
        const PARTS: [&str; 14] = [
            "e", "e", "e", "x", "y", "_z", "\"+\"", "\"*\"", "\"a\"", "\"b\"", "\"+\"?", "y?",
            "e*", "W",
        ];
        let mut state = 0x1234_5678_9abc_def1_u64;
        let mut random = move |limit: usize| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            (state >> 33) as usize % limit
        };
        let (mut accepted, mut changed) = (0, 0);
        for _ in 0..6000 {
            let mut grammar = "start: e\ne: \"a\" | e \"+\" e | e \"*\" e\n".to_string();
            for name in ["e", "x", "y", "_z"] {
                let choices: Vec<String> = (0..1 + random(3))
                    .map(|_| {
                        let length = usize::from(random(6) > 0) * (1 + random(4));
                        let symbols = (0..length).map(|_| PARTS[random(PARTS.len())]);
                        symbols.collect::<Vec<_>>().join(" ")
                    })
                    .collect();
                let priority = ["", "", ".1", ".3"][random(4)];
                let priority = if name == "e" { "" } else { priority };
                grammar += &format!("{name}{priority}: {}\n", choices.join(" | "));
            }
            grammar += "W: /[ab]+/\n";
            let without = load_grammar(&grammar);
            for operator in ["\"+\"", "\"*\"", "\"a\"", "\"b\""] {
                // Declaring a terminal that no rule uses is an error.
                if random(3) > 0 || operator == "\"+\"" {
                    grammar += &format!("{} {operator}\n", ["%left", "%right"][random(2)]);
                }
            }
            let (Ok(without), Ok(frontend)) = (without, load_grammar(&grammar)) else {
                continue;
            };
            let mut parser = without_tables(&frontend, &Ambiguity::Resolve);
            parser.shortcut = None;
            let other = without_tables(&without, &Ambiguity::Resolve);
            for _ in 0..8 {
                let text: String = (0..random(12))
                    .map(|_| ["+a", "*a", "a", "b", "+", "*"][random(6)])
                    .collect();
                let text = format!("a{text}");
                let result = outcome(&parser, &text);
                accepted += u32::from(!result.starts_with("error"));
                changed += u32::from(result != outcome(&other, &text));
            }
        }
        assert!(accepted > 1000 && changed > 300, "{accepted} {changed}");
    }

    /// The tables ignore priorities, so they must only be used where those cannot matter. Other
    /// terminals that match the same text are where that could go wrong.
    #[test]
    fn precedence_tables_change_no_result_with_priorities() {
        const PARTS: [&str; 13] = [
            "e", "e", "e", "x", "y", "_z", "\"+\"", "\"*\"", "\"a\"", "\"b\"", "W", "\"ab\"",
            "(e | x)",
        ];
        const WORDS: [&str; 6] = [
            "/[ab]+/", "/[cd]+/", "/[a-d]+/", "/b\\+?/", "/[+*]/", "/a?b/",
        ];
        let mut state = 0x2545_f491_4f6c_dd1d_u64;
        let mut random = move |limit: usize| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            (state >> 33) as usize % limit
        };
        let (mut by_tables, mut others, mut errors) = (0, 0, 0);
        for _ in 0..3000 {
            let mut grammar = "start: e\ne: \"a\" | e \"+\" e | e \"*\" e\n".to_string();
            for name in ["e", "x", "y", "_z"] {
                let choices: Vec<String> = (0..1 + random(3))
                    .map(|_| {
                        // A single symbol is a terminal, so that no rule leads back to itself.
                        let length = 1 + random(4);
                        let parts = if length == 1 { &PARTS[6..12] } else { &PARTS };
                        let symbols = (0..length).map(|_| parts[random(parts.len())]);
                        symbols.collect::<Vec<_>>().join(" ")
                    })
                    .collect();
                let priority = ["", ".1", ".2", ".3"][random(4)];
                grammar += &format!("{name}{priority}: {}\n", choices.join(" | "));
            }
            let priority = ["", "", ".5"][random(3)];
            grammar += &format!("W{priority}: {}\n", WORDS[random(WORDS.len())]);
            for operator in ["\"+\"", "\"*\"", "\"a\"", "\"b\""] {
                if random(4) > 0 || operator == "\"+\"" {
                    grammar += &format!("{} {operator}\n", ["%left", "%right"][random(2)]);
                }
            }
            let Ok(frontend) = load_grammar(&grammar) else {
                continue;
            };
            let parser = earley(&frontend, &Ambiguity::Resolve, false);
            let shortcut = parser.shortcut.as_ref().unwrap();
            if shortcut.all_terminals.is_none() {
                continue;
            }
            let plain = plain(&frontend, &Ambiguity::Resolve);
            for _ in 0..8 {
                let text: String = (0..random(9))
                    .map(|_| ["+a", "*a", "+c", "a", "b", "*", "*ab"][random(7)])
                    .collect();
                let text = format!("a{text}");
                let expected = outcome(&plain, &text);
                assert_eq!(outcome(&parser, &text), expected, "{text:?}\n{grammar}");
                let mut tokenizer = frontend.tokenizer(&text);
                if shortcut
                    .run(&mut tokenizer, &mut shortcut.tables.tree_builder())
                    .is_ok()
                {
                    by_tables += 1;
                } else if expected.starts_with("error") {
                    errors += 1;
                } else {
                    others += 1;
                }
            }
        }
        assert!(
            by_tables > 1000 && others > 500 && errors > 5000,
            "{by_tables} {others} {errors}"
        );
    }

    /// Without the tables, this would take minutes and gigabytes.
    #[test]
    fn precedence_tables_work_with_priorities_and_keywords() {
        let grammar = r#"
            start: statement
            statement.2: "if" e "then" e | e
            e: e "+" e | e "-" e | e "*" e | NAME | INT
            NAME: /[a-z]+/
            INT: /[0-9]+/
            %left "+" "-"
            %left "*"
            %import WS
            %ignore WS
        "#;
        let frontend = load_grammar(&normalize_grammar(grammar)).unwrap();
        let parser = earley(&frontend, &Ambiguity::Resolve, false);
        let plain = plain(&frontend, &Ambiguity::Resolve);
        for text in [
            "if a + b * 2 then a - b - iff",
            "a + if",
            "if then then then",
            "thenx * 2 + ifx",
        ] {
            assert_eq!(outcome(&parser, text), outcome(&plain, text), "{text}");
        }
        let long = format!("if a{} then b", " + x * 2".repeat(5000));
        // The tree is too deep to print.
        assert!(parser.parse(&mut frontend.tokenizer(&long)).is_ok());
    }

    /// A text with an error needs no more than one derivation of each item.
    #[test]
    fn errors_take_little_memory_with_precedence_or_priorities() {
        let operators = "| e \"+\" e | e \"*\" e\n";
        for (rules, ambiguity) in [
            (format!("e: \"1\" {operators}"), Ambiguity::Explicit),
            (format!("e.2: \"1\" {operators}"), Ambiguity::Resolve),
            (
                format!("e: \"1\" {operators}%left \"+\"\n%left \"*\"\n"),
                Ambiguity::Resolve,
            ),
        ] {
            let frontend = load_grammar(&format!("start: e\n{rules}")).unwrap();
            let config = ParserConfig::default()
                .ambiguity(ambiguity.clone())
                .max_memory(Some(3_000_000));
            let parser = EarleyParser::new(frontend.clone(), Arc::new(config));
            let plain = plain(&frontend, &ambiguity);
            for end in ["+", "+*1", "1", "?"] {
                for numbers in [3, 20, 100] {
                    let text = format!("1{}{end}", "+1*1".repeat(numbers / 2));
                    let result = outcome(&parser, &text);
                    assert!(result.starts_with("error"), "{text}");
                    assert_eq!(result, outcome(&plain, &text), "{text}\n{rules}");
                }
            }
        }
    }

    /// In tests, `prefer_derivations` checks how often it tries items. Trying one again each time
    /// it is reached took 87 million attempts for the first grammar, which has 43 items, and did
    /// not get to an end for the second one.
    #[test]
    fn many_cycles_take_few_attempts() {
        let cases = [
            (
                r#"
                start: e
                e: "*"
                e.2: [y] y? x
                x.2: e* | (e | x) y?
                y.1: e* e e | [y] y
                %left "*"
                "#,
                "",
            ),
            (
                r#"
                start: e
                e: "a" | e "+" e | e "*" e
                e.2: [y] y? x | W "b" "+" W
                x.2: e* | (e | x) _z y? y
                y.1: e* e e | "a" e | [y] y
                _z.2: y?
                W: /[ab]+/
                %left "+"
                %left "*"
                "#,
                "a+a*",
            ),
        ];
        for (grammar, text) in cases {
            let frontend = load_grammar(&normalize_grammar(grammar)).unwrap();
            for parser in [
                plain(&frontend, &Ambiguity::Resolve),
                without_tables(&frontend, &Ambiguity::Resolve),
            ] {
                let tree = parser.parse(&mut frontend.tokenizer(text)).unwrap();
                let words: String = tree.tokens().map(|token| token.word()).collect();
                assert_eq!(words, text);
            }
        }
    }

    #[test]
    fn tables_change_no_result() {
        assert_same_outcomes(with_tables, |case, parser| {
            let has_tables = parser.tables("").is_some();
            assert_eq!(has_tables, case.has_tables, "{}", case.grammar);
        });
    }

    /// Errors have to stay the same, whether they are found with the tables or not. This includes
    /// the order of what could follow.
    #[test]
    fn tables_change_no_result_with_random_grammars() {
        const TERMINALS: [&str; 9] = [
            "\"a\"", "\"b\"", "\"c\"", "\"ab\"", "\"a\"?", "\"b\"*", "WORD", "HIGH", "\"/\"",
        ];
        const RULES: [&str; 5] = ["start", "v", "w", "?x", "_y"];
        let mut state = 0x9e37_79b9_7f4a_7c15_u64;
        let mut random = move |limit: usize| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            (state >> 33) as usize % limit
        };
        let (mut with_columns, mut with_all_tokens, mut unknown) = (0, 0, 0);

        for _ in 0..3000 {
            let mut grammar = String::new();
            for name in RULES {
                let choices: Vec<String> = (0..1 + random(3))
                    .map(|_| {
                        let symbols = (0..usize::from(random(8) > 0) * (1 + random(3))).map(|_| {
                            if random(5) < 2 {
                                RULES[1 + random(4)].trim_start_matches('?')
                            } else {
                                TERMINALS[random(TERMINALS.len())]
                            }
                        });
                        symbols.collect::<Vec<_>>().join(" ")
                    })
                    .collect();
                grammar += &format!("{name}: {}\n", choices.join(" | "));
            }
            grammar += "WORD: /[a-c]+/\nHIGH.2: /c[ab]/\n%ignore \" \"\n%ignore /\\/\\/a*/\n";
            let Ok(frontend) = load_grammar(&grammar) else {
                continue;
            };
            let parser = with_tables(&frontend, &Ambiguity::Resolve);
            let Some(tables) = parser.tables("") else {
                continue;
            };
            let explicit = with_tables(&frontend, &Ambiguity::Explicit);
            let other = without_tables(&frontend, &Ambiguity::Resolve);
            let other_explicit = without_tables(&frontend, &Ambiguity::Explicit);
            for _ in 0..40 {
                let length = [4, 9, 25][random(3)];
                let text: String = (0..random(length))
                    .map(|_| ["a", "b", "c", "a", "b", "c", " ", "/", "//", "d"][random(10)])
                    .collect();
                assert_eq!(
                    outcome(&parser, &text),
                    outcome(&other, &text),
                    "{text:?}\n{grammar}"
                );
                assert_eq!(
                    outcome(&explicit, &text),
                    outcome(&other_explicit, &text),
                    "explicit {text:?}\n{grammar}"
                );
                if tables.parse_unique(&mut frontend.tokenizer(&text)).is_err() {
                    match tables.find_failure(&mut frontend.tokenizer(&text)) {
                        Some(failure) if failure.has_alternatives => with_all_tokens += 1,
                        Some(_) => with_columns += 1,
                        None => unknown += 1,
                    }
                }
            }
        }
        let counts = (with_columns, with_all_tokens, unknown);
        assert!(with_columns > 5000 && with_all_tokens > 500, "{counts:?}");
    }

    /// Every level of the list has two trees here. Copying them each time takes minutes.
    #[test]
    fn explicit_mode_copies_no_lists() {
        for (list, length) in [(r#""a" "," list"#, 1000), (r#"list "," "a""#, 20_000)] {
            let grammar = format!("start: list\nlist: {list} | \"a\" | one\none: \"a\"\n");
            let frontend = load_grammar(&grammar).unwrap();
            let parser = without_tables(&frontend, &Ambiguity::Explicit);
            let mut tokenizer = frontend.tokenizer(&vec!["a"; length].join(","));
            let Ok(Ast::Tree(name, trees)) = parser.parse(&mut tokenizer) else {
                panic!("{grammar}");
            };
            assert_eq!((name.as_str(), trees.len()), ("_ambiguity", 2));
            drop_all(trees);
        }
    }

    /// Building every derivation again wherever an item is used took more than 75 million steps for
    /// the first grammar.
    #[test]
    fn explicit_mode_works_with_many_cycles() {
        let cases = [
            ("start: e\ne: x\nx: y? e* e* x?\ny: x*\n", "", Some(320)),
            ("start: e\ne: _z\nx: x? x* e*\n_z: x e*\n", "", Some(150)),
            // These have too many trees.
            (
                "start: e\ne: W | (e | x) | e\nx: [y]\ny: e* x* [y] y?\nW: /[ab]+/\n",
                "",
                None,
            ),
            (
                "start: e\ne: \"*\"\ne: [x] | e* x* [x] e\nx: \"+\"?\n%left \"+\"\n",
                "*",
                None,
            ),
            (
                "start: e\ne: \"a\" | e \"+\" e | e \"*\" e\ne: x*\nx: [x] x* x? e*\n",
                "a",
                None,
            ),
        ];
        for (grammar, text, count) in cases {
            let config = Arc::new(
                ParserConfig::default()
                    .ambiguity(Ambiguity::Explicit)
                    .max_memory(Some(64 << 20)),
            );
            let parser = EarleyParser::new(load_grammar(grammar).unwrap(), config);
            match parser.parse(&mut parser.parser_frontend.tokenizer(text)) {
                Ok(Ast::Tree(name, trees)) => {
                    assert_eq!(name.as_str(), "_ambiguity");
                    assert_eq!(Some(trees.len()), count, "{grammar}");
                }
                Err(SwiftletError::Parse(ParseError::MemoryLimit { .. })) => {
                    assert_eq!(count, None, "{grammar}");
                }
                other => panic!("{other:?}\n{grammar}"),
            }
        }
    }

    /// In tests, `build_all_sequence` compares every result to that of a plain search, unless that
    /// takes too long. So this only has to use grammars with many cycles.
    #[test]
    fn explicit_mode_works_with_random_grammars() {
        const PARTS: [&str; 12] = [
            "e", "e", "x", "_y", "x?", "_y?", "e*", "x*", "(e | x)", "\"+\"", "\"a\"", "\"a\"",
        ];
        let mut state = 0x1234_5678_9abc_def1_u64;
        let mut random = move |limit: usize| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            (state >> 33) as usize % limit
        };
        let (mut ambiguous, mut limited) = (0, 0);
        for _ in 0..1000 {
            let mut grammar = "start: e\ne: \"a\" | e \"+\" e\n".to_string();
            for name in ["e", "x", "_y"] {
                let choices: Vec<String> = (0..1 + random(2))
                    .map(|_| {
                        let symbols = (0..random(4)).map(|_| PARTS[random(PARTS.len())]);
                        symbols.collect::<Vec<_>>().join(" ")
                    })
                    .collect();
                grammar += &format!("{name}: {}\n", choices.join(" | "));
            }
            let Ok(frontend) = load_grammar(&grammar) else {
                continue;
            };
            let config = Arc::new(
                ParserConfig::default()
                    .ambiguity(Ambiguity::Explicit)
                    .max_memory(Some(1 << 20)),
            );
            let parser = EarleyParser::new(frontend, config);
            for text in ["", "a", "a+a", "aa+a"] {
                let result = outcome(&parser, text);
                ambiguous += u32::from(result.contains("_ambiguity"));
                limited += u32::from(result.contains("more memory"));
            }
        }
        assert!(
            ambiguous > 300 && limited * 2 < ambiguous,
            "{ambiguous} {limited}"
        );
    }

    #[test]
    fn tables_are_created_once_enough_text_was_parsed() {
        let frontend = test_frontend(CASES[0].grammar, Arc::new(ParserConfig::default()));
        let parser = earley(&frontend, &Ambiguity::Resolve, false);
        let plain = plain(&frontend, &Ambiguity::Resolve);
        let text = "1 + 2 * (3 + 4)";
        let expected = outcome(&plain, text);

        assert_eq!(outcome(&parser, text), expected);
        assert!(parser.tables.get().is_none(), "created too early");
        for _ in 0..parser.table_cost().div_ceil(text.len()) {
            assert_eq!(outcome(&parser, text), expected);
        }
        let tables = parser.tables.get().and_then(Option::as_ref);
        let tables = tables.expect("tables should exist by now");
        // The parser really gets its result from them.
        let ast = tables.parse_unique(&mut frontend.tokenizer(text));
        assert_eq!(describe(&ast.unwrap()), expected);
    }

    #[test]
    fn a_hidden_start_rule_gets_no_tables() {
        let frontend = test_frontend("_top: \"a\"+", Arc::new(ParserConfig::default()));
        let config = ParserConfig::default().start("_top".to_string());
        let parser = EarleyParser::new(frontend, Arc::new(config));
        assert!(parser.tables(&"a".repeat(100_000)).is_none());
    }

    /// Items share a token only if they wait for the same terminal.
    #[test]
    fn terminals_that_match_the_same_text_keep_their_own_tokens() {
        let grammar = "start: a | b\na: A\nb: B\nA: /[a-z]/\nB: /[a-y]/";
        let frontend = test_frontend(grammar, Arc::new(ParserConfig::default()));
        for create in [plain, without_tables, with_tables] {
            let parser = create(&frontend, &Ambiguity::Explicit);
            let ast = parser.parse(&mut frontend.tokenizer("x")).unwrap();
            let mut terminals: Vec<&str> = ast.tokens().map(|token| token.terminal()).collect();
            terminals.sort_unstable();
            assert_eq!(terminals, ["A", "B"]);
        }
    }
}
