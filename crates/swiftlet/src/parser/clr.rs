//! Canonical LR(1) parser. Its states tell apart what may follow each rule, so there are more of
//! them than with LALR, but no conflicts that come from merging states.
//!
//! All items of a state that only differ in their lookahead are one `Item` with a set of
//! lookaheads. Terminals are numbered, so that such a set is a list of bits.

use crate::error::SwiftletError;
use crate::{
    ParserConfig,
    ast::Ast,
    lexer::{Symbol, Tokenizer},
    non_terms,
    parser::ParserBackend,
    parser::lr::{Action, GoTo, LrParser, ParseAction},
    parser::lr_grammar::{END, LrGrammar, SymbolId, add_terminal, add_terminals},
    parser_frontends::GrammarRuntime,
};
use indexmap::{IndexMap, IndexSet};
use rustc_hash::{FxBuildHasher, FxHashMap};
use std::rc::Rc;
use std::sync::Arc;

/// A set of terminals, with one bit for the number of each.
type Terminals = Rc<[u64]>;

/// A rule with the dot at some position, and the terminals that may follow the finished rule.
#[derive(Clone, Eq, Hash, PartialEq)]
pub(crate) struct Item {
    pub(crate) rule: usize,
    pub(crate) dot: usize,
    lookaheads: Terminals,
}

/// What can follow a symbol within its rule.
struct Rest {
    /// The terminals that the rest of the rule can start with.
    first: Vec<u64>,
    is_nullable: bool,
}

/// What the construction of the automaton needs to know about the grammar.
pub(crate) struct ClrGrammar {
    grammar: LrGrammar,
    /// What follows each symbol of each rule.
    rests: Vec<Vec<Rest>>,
}

impl ClrGrammar {
    pub(crate) fn new(parser_frontend: Arc<GrammarRuntime>, start: Arc<Symbol>) -> Self {
        let grammar = LrGrammar::new(parser_frontend, start);
        let first = first_sets(&grammar);
        let rests = grammar
            .expansions
            .iter()
            .map(|expansion| {
                (1..=expansion.len())
                    .map(|dot| Rest::new(&expansion[dot..], &first, &grammar))
                    .collect()
            })
            .collect();
        Self { grammar, rests }
    }

    /// Returns the terminals that may follow the rule of `item`.
    pub(crate) fn lookaheads(&self, item: &Item) -> impl Iterator<Item = &Arc<Symbol>> {
        self.grammar.terminals_in(&item.lookaheads)
    }

    /// Returns the items of the state that starts from the items of `kernel`.
    ///
    /// All rules of a non-terminal that is next somewhere get the same lookaheads, so these are
    /// collected for each non-terminal.
    pub(crate) fn closure(&self, kernel: &[Item]) -> Vec<Item> {
        let grammar = &self.grammar;
        let words = grammar.words;
        let mut reached = Reached {
            lookaheads: vec![0; grammar.non_terminals.len() * words],
            pending: Vec::new(),
            is_pending: vec![false; grammar.non_terminals.len()],
        };
        for item in kernel {
            if let Some(SymbolId::NonTerminal(next)) = grammar.expansions[item.rule].get(item.dot) {
                let rest = &self.rests[item.rule][item.dot];
                reached.add(*next, rest, &item.lookaheads);
            }
        }
        let mut lookaheads = Vec::with_capacity(words);
        while let Some(origin) = reached.pending.pop() {
            reached.is_pending[origin] = false;
            lookaheads.clear();
            lookaheads.extend_from_slice(&reached.lookaheads[origin * words..][..words]);
            for &rule in &grammar.productions[origin] {
                if let Some(SymbolId::NonTerminal(next)) = grammar.expansions[rule].first() {
                    reached.add(*next, &self.rests[rule][0], &lookaheads);
                }
            }
        }

        let mut items = kernel.to_vec();
        for (origin, lookaheads) in reached.lookaheads.chunks(words).enumerate() {
            // Without a lookahead, the non-terminal is not next anywhere.
            if lookaheads.iter().all(|bits| *bits == 0) {
                continue;
            }
            let lookaheads: Terminals = lookaheads.into();
            items.extend(grammar.productions[origin].iter().map(|rule| Item {
                rule: *rule,
                dot: 0,
                lookaheads: lookaheads.clone(),
            }));
        }
        items
    }
}

/// The non-terminals that are next in some item of a state.
struct Reached {
    /// The lookaheads for the rules of each non-terminal, one after the other.
    lookaheads: Vec<u64>,
    /// Non-terminals with lookaheads that their rules have not passed on yet.
    pending: Vec<usize>,
    is_pending: Vec<bool>,
}

impl Reached {
    /// Adds a non-terminal that is next in a rule, before `rest`. `lookaheads` are those of the
    /// rule.
    fn add(&mut self, next: usize, rest: &Rest, lookaheads: &[u64]) {
        let known = &mut self.lookaheads[next * lookaheads.len()..][..lookaheads.len()];
        let mut has_grown = false;
        for ((known, first), lookaheads) in known.iter_mut().zip(&rest.first).zip(lookaheads) {
            // The lookaheads of the rule show through if the rest can be empty.
            let bits = first | if rest.is_nullable { *lookaheads } else { 0 };
            has_grown |= bits & !*known != 0;
            *known |= bits;
        }
        if has_grown && !self.is_pending[next] {
            self.is_pending[next] = true;
            self.pending.push(next);
        }
    }
}

impl Rest {
    fn new(symbols: &[SymbolId], first: &[Vec<u64>], grammar: &LrGrammar) -> Self {
        let mut rest = Self {
            first: vec![0; grammar.words],
            is_nullable: true,
        };
        for symbol in symbols {
            match *symbol {
                SymbolId::Terminal(id) => add_terminal(&mut rest.first, id),
                SymbolId::NonTerminal(id) => {
                    add_terminals(&mut rest.first, &first[id]);
                }
            }
            rest.is_nullable = grammar.is_nullable(*symbol);
            if !rest.is_nullable {
                break;
            }
        }
        rest
    }
}

/// Computes the terminals that each non-terminal can start with.
fn first_sets(grammar: &LrGrammar) -> Vec<Vec<u64>> {
    let mut first = vec![vec![0; grammar.words]; grammar.non_terminals.len()];
    let mut has_grown = true;
    while has_grown {
        has_grown = false;
        for (origin, rules) in grammar.productions.iter().enumerate() {
            for &rule in rules {
                let start = Rest::new(&grammar.expansions[rule], &first, grammar);
                has_grown |= add_terminals(&mut first[origin], &start.first);
            }
        }
    }
    first
}

/// Canonical LR parser with precomputed ACTION and GOTO tables.
pub struct ClrParser {
    lr: LrParser,
}

impl ClrParser {
    /// Creates a CLR parser and builds canonical items plus ACTION/GOTO tables.
    pub(crate) fn new(
        parser_frontend: Arc<GrammarRuntime>,
        parser_conf: Arc<ParserConfig>,
    ) -> ClrParser {
        let grammar = ClrGrammar::new(parser_frontend.clone(), non_terms!(parser_conf.start));
        let automaton = Automaton::new(&grammar);

        #[cfg(feature = "debug")]
        if parser_conf.debug {
            grammar.debug_first_sets();
            automaton.debug(&grammar);
        }

        let (action, goto) = automaton.tables(&grammar);
        ClrParser {
            lr: LrParser::new(
                parser_frontend,
                parser_conf,
                grammar.grammar.rules,
                action,
                goto,
                true,
            ),
        }
    }
}

impl ClrParser {
    /// Creates the parser from finished tables.
    pub(crate) fn from_tables(lr: LrParser) -> Self {
        Self { lr }
    }

    /// Returns the table-driven parser.
    pub(crate) fn tables(&self) -> &LrParser {
        &self.lr
    }
}

impl ParserBackend for ClrParser {
    fn get_parser_frontend(&self) -> &Arc<GrammarRuntime> {
        self.lr.get_parser_frontend()
    }

    fn check(&self) -> Result<(), SwiftletError> {
        self.lr.check()
    }

    fn parse(&self, tokenizer: &mut Tokenizer) -> Result<Ast, SwiftletError> {
        self.lr.parse(tokenizer)
    }
}

/// One state of the automaton.
struct State {
    /// The items of rules that can be reduced here.
    complete: Vec<Item>,
    /// Target state for each symbol that can follow.
    next: Vec<(SymbolId, usize)>,
}

/// The canonical LR(1) automaton.
pub(crate) struct Automaton {
    /// The items that each state starts from, sorted. They determine all its other items, so a
    /// known state is recognized without computing those.
    #[cfg_attr(not(feature = "debug"), allow(dead_code))]
    kernels: IndexSet<Vec<Item>, FxBuildHasher>,
    states: Vec<State>,
}

impl Automaton {
    pub(crate) fn new(grammar: &ClrGrammar) -> Self {
        let mut end = vec![0; grammar.grammar.words];
        add_terminal(&mut end, END);
        let start = Item {
            rule: grammar.grammar.rules.len() - 1,
            dot: 0,
            lookaheads: end.into(),
        };
        let mut kernels: IndexSet<Vec<Item>, FxBuildHasher> = IndexSet::from_iter([vec![start]]);
        let mut states = Vec::new();

        while let Some(kernel) = kernels.get_index(states.len()) {
            let mut complete = Vec::new();
            let mut moved: IndexMap<SymbolId, Vec<Item>, FxBuildHasher> = IndexMap::default();
            for mut item in grammar.closure(kernel) {
                match grammar.grammar.expansions[item.rule].get(item.dot) {
                    Some(symbol) => {
                        item.dot += 1;
                        moved.entry(*symbol).or_default().push(item);
                    }
                    None => complete.push(item),
                }
            }
            let next = moved
                .into_iter()
                .map(|(symbol, mut kernel)| {
                    kernel.sort_unstable_by_key(|item| (item.rule, item.dot));
                    (symbol, kernels.insert_full(kernel).0)
                })
                .collect();
            states.push(State { complete, next });
        }
        Self { kernels, states }
    }

    /// Builds the ACTION and GOTO tables.
    fn tables(&self, grammar: &ClrGrammar) -> (Action, GoTo) {
        let mut action: Action = FxHashMap::default();
        let mut goto: GoTo = FxHashMap::default();
        for (index, state) in self.states.iter().enumerate() {
            for &(symbol, target) in &state.next {
                let key = (index, grammar.grammar.symbol(symbol).clone());
                match symbol {
                    SymbolId::Terminal(_) => {
                        let actions = action.entry(key).or_default();
                        actions.insert(ParseAction::Shift(target));
                    }
                    SymbolId::NonTerminal(_) => {
                        goto.insert(key, target);
                    }
                }
            }
            for item in &state.complete {
                let finished = if item.rule == grammar.grammar.rules.len() - 1 {
                    ParseAction::Accepted
                } else {
                    ParseAction::Reduce(item.rule)
                };
                for terminal in grammar.lookaheads(item) {
                    let actions = action.entry((index, terminal.clone())).or_default();
                    actions.insert(finished.clone());
                }
            }
        }
        (action, goto)
    }

    /// Returns all items of each state.
    #[cfg(any(test, feature = "debug"))]
    pub(crate) fn items(&self, grammar: &ClrGrammar) -> impl Iterator<Item = Vec<Item>> {
        self.kernels.iter().map(|kernel| grammar.closure(kernel))
    }

    /// Returns `(state, symbol, target state)` for each transition.
    #[cfg(any(test, feature = "debug"))]
    pub(crate) fn transitions<'a>(
        &'a self,
        grammar: &'a ClrGrammar,
    ) -> impl Iterator<Item = (usize, &'a Arc<Symbol>, usize)> {
        self.states
            .iter()
            .enumerate()
            .flat_map(move |(from, state)| {
                let next = state.next.iter();
                next.map(move |(symbol, to)| (from, grammar.grammar.symbol(*symbol), *to))
            })
    }

    /// Prints states and transitions for debug tracing.
    #[cfg(feature = "debug")]
    fn debug(&self, grammar: &ClrGrammar) {
        println!("Canonical Items:");
        println!("================");
        for (index, items) in self.items(grammar).enumerate() {
            println!("I-{index}:");
            for item in items {
                let (origin, before_dot, after_dot) =
                    crate::parser::utils::dot_state(&grammar.grammar.rules[item.rule], item.dot);
                for lookahead in grammar.lookaheads(&item) {
                    println!(
                        "\t{:>3}; {origin} -> {before_dot} ● {after_dot} ; {}",
                        item.rule,
                        lookahead.as_str()
                    );
                }
            }
        }
        println!();

        println!("Transitions:");
        println!("============");
        for (from, symbol, to) in self.transitions(grammar) {
            println!("\t(I-{from:<2}, {}): I-{to}", symbol.as_str());
        }
    }
}

#[cfg(feature = "debug")]
impl ClrGrammar {
    /// Prints the FIRST set of every non-terminal for debug tracing.
    fn debug_first_sets(&self) {
        println!("First Set");
        println!("=========");
        let grammar = &self.grammar;
        for (symbol, first) in grammar.non_terminals.iter().zip(first_sets(grammar)) {
            let names: Vec<&str> = grammar
                .terminals_in(&first)
                .map(|sym| sym.as_str())
                .collect();
            println!("\t{:?} => {names:?}", symbol.as_str());
        }
        println!();
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::grammar::Rule;
    use crate::load_grammar::load_grammar;
    use crate::parser::lr::{SymbolMap, get_last_symbol, nullable_set, setup};
    use std::collections::{BTreeMap, BTreeSet};

    /// An item with a single lookahead: rule, dot and terminal.
    type PlainItem = (usize, usize, String);

    /// Computes the items of a state straight from the definition, one lookahead at a time.
    fn plain_closure(
        rules: &[Arc<Rule>],
        mapped: &SymbolMap,
        kernel: BTreeSet<PlainItem>,
    ) -> BTreeSet<PlainItem> {
        let nullable = nullable_set(rules);
        // The terminals that a symbol can start with.
        let first = |symbol: &Arc<Symbol>| {
            let mut seen = vec![symbol.clone()];
            let mut index = 0;
            while let Some(symbol) = seen.get(index).cloned() {
                for (_, rule) in mapped.get(&symbol).into_iter().flatten() {
                    for symbol in &rule.expansion {
                        if !seen.contains(symbol) {
                            seen.push(symbol.clone());
                        }
                        if !nullable.contains(symbol) {
                            break;
                        }
                    }
                }
                index += 1;
            }
            seen.retain(|symbol| symbol.is_terminal());
            seen
        };
        let mut items = kernel.clone();
        let mut pending: Vec<PlainItem> = kernel.into_iter().collect();
        while let Some((rule, dot, lookahead)) = pending.pop() {
            let Some((symbol, rest)) = rules[rule].expansion[dot..].split_first() else {
                continue;
            };
            let mut lookaheads = BTreeSet::new();
            let end = rest.iter().position(|symbol| !nullable.contains(symbol));
            for symbol in &rest[..end.map_or(rest.len(), |end| end + 1)] {
                lookaheads.extend(first(symbol).iter().map(|symbol| symbol.get_value()));
            }
            if end.is_none() {
                lookaheads.insert(lookahead);
            }
            for (rule, _) in mapped.get(symbol).into_iter().flatten() {
                for lookahead in &lookaheads {
                    let item = (*rule, 0, lookahead.clone());
                    if items.insert(item.clone()) {
                        pending.push(item);
                    }
                }
            }
        }
        items
    }

    /// Checks every state that can be reached, and that no two states are equal.
    #[track_caller]
    pub(crate) fn assert_is_canonical(grammar_text: &str) {
        let frontend = load_grammar(&format!("{grammar_text}\n"))
            .unwrap_or_else(|error| panic!("{error}\n{grammar_text}"));
        let (rules, mapped) = setup(frontend.clone(), non_terms!("start"));
        let grammar = ClrGrammar::new(frontend, non_terms!("start"));
        let automaton = Automaton::new(&grammar);

        let states: Vec<BTreeSet<PlainItem>> = automaton
            .items(&grammar)
            .map(|items| {
                let plain = items.iter().flat_map(|item| {
                    let lookaheads = grammar.lookaheads(item);
                    lookaheads.map(|symbol| (item.rule, item.dot, symbol.get_value()))
                });
                plain.collect()
            })
            .collect();
        let mut targets: Vec<BTreeMap<String, usize>> = vec![BTreeMap::new(); states.len()];
        for (from, symbol, to) in automaton.transitions(&grammar) {
            targets[from].insert(format!("{symbol:?}"), to);
        }

        let start = BTreeSet::from([(rules.len() - 1, 0, get_last_symbol().get_value())]);
        assert_eq!(
            states[0],
            plain_closure(&rules, &mapped, start),
            "{grammar_text}"
        );
        for (state, items) in states.iter().enumerate() {
            let mut moved: BTreeMap<String, BTreeSet<PlainItem>> = BTreeMap::new();
            for (rule, dot, lookahead) in items {
                if let Some(symbol) = rules[*rule].expansion.get(*dot) {
                    let items = moved.entry(format!("{symbol:?}")).or_default();
                    items.insert((*rule, dot + 1, lookahead.clone()));
                }
            }
            assert!(moved.keys().eq(targets[state].keys()), "{grammar_text}");
            for (symbol, kernel) in moved {
                let expected = plain_closure(&rules, &mapped, kernel);
                assert_eq!(states[targets[state][&symbol]], expected, "{grammar_text}");
            }
        }
        let distinct: BTreeSet<_> = states.iter().collect();
        assert_eq!(distinct.len(), states.len(), "{grammar_text}");
    }

    #[test]
    fn states_match_the_definition() {
        assert_is_canonical("start: l \"=\" r | r\nl: \"*\" r | \"i\"\nr: l");
        assert_is_canonical("start: \"a\" x y z \"b\"\nx: \"c\"?\ny: x \"d\"?\nz: y x");
        assert_is_canonical("start: x start x | \"a\"\nx: \"b\"?");
        // A rule that can never finish has no lookaheads, and so no items.
        assert_is_canonical("start: \"a\" | x \"b\"\nx: \"c\" x");
        assert_is_canonical("start: \"a\" | y x\nx: x \"c\"\ny: \"d\"");
    }

    /// Sets of more than 64 terminals take several words.
    #[test]
    fn many_terminals_work() {
        let strings: Vec<String> = (0..150).map(|i| format!("\"t{i}\"")).collect();
        let grammar = format!("start: x x\nx: y? ({})\ny: \"y\"", strings.join(" | "));
        assert_is_canonical(&grammar);
    }
}
