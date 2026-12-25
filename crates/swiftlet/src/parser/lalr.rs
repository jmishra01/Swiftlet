//! LALR(1) parser. The automaton has one state per LR(0) item set, so it stays far smaller than
//! the canonical LR(1) one that CLR builds.
//!
//! Lookaheads are computed with the method of DeRemer and Pennello, "Efficient Computation of
//! LALR(1) Look-Ahead Sets" (1982). The names `reads`, `includes` and `lookback` are theirs.

use crate::error::SwiftletError;
use crate::{
    ParserConfig,
    ast::Ast,
    lexer::{Symbol, Tokenizer},
    non_terms,
    parser::ParserBackend,
    parser::lr::{Action, GoTo, LrParser, ParseAction, get_last_symbol},
    parser::lr_grammar::{END, LrGrammar, SymbolId, add_terminal, add_terminals},
    parser_frontends::GrammarRuntime,
};
use indexmap::{IndexMap, IndexSet};
use rustc_hash::{FxBuildHasher, FxHashMap};
use std::sync::Arc;

/// An LR(0) item: a rule index and the position of the dot.
type Item = (usize, usize);

/// LALR(1) parser with precomputed ACTION and GOTO tables.
pub struct LalrParser {
    lr: LrParser,
}

impl LalrParser {
    /// Creates an LALR parser and builds its ACTION/GOTO tables.
    pub(crate) fn new(
        parser_frontend: Arc<GrammarRuntime>,
        parser_conf: Arc<ParserConfig>,
    ) -> LalrParser {
        LalrParser {
            lr: Self::table_parser(parser_frontend, parser_conf, true),
        }
    }

    /// Creates the table-driven parser alone. Without `use_priorities`, text that runs into a
    /// conflict between reductions fails to parse.
    pub(crate) fn table_parser(
        parser_frontend: Arc<GrammarRuntime>,
        parser_conf: Arc<ParserConfig>,
        use_priorities: bool,
    ) -> LrParser {
        let grammar = LrGrammar::new(parser_frontend.clone(), non_terms!(parser_conf.start));
        let automaton = Automaton::new(&grammar);

        #[cfg(feature = "debug")]
        if parser_conf.debug {
            automaton.debug(&grammar);
        }

        let (action, goto) = automaton.tables(&grammar);
        LrParser::new(
            parser_frontend,
            parser_conf,
            grammar.rules,
            action,
            goto,
            use_priorities,
        )
    }
}

impl LalrParser {
    /// Creates the parser from finished tables.
    pub(crate) fn from_tables(lr: LrParser) -> Self {
        Self { lr }
    }

    /// Returns the table-driven parser.
    pub(crate) fn tables(&self) -> &LrParser {
        &self.lr
    }
}

impl ParserBackend for LalrParser {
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

/// One state of the LR(0) automaton.
struct State {
    /// Rules that can be reduced here.
    complete: Vec<usize>,
    /// Target state for each symbol that can follow.
    next: IndexMap<SymbolId, usize, FxBuildHasher>,
}

/// The LR(0) automaton of a grammar.
struct Automaton {
    /// The kernel items that identify each state.
    #[cfg_attr(not(any(test, feature = "debug")), allow(dead_code))]
    kernels: IndexSet<Vec<Item>, FxBuildHasher>,
    states: Vec<State>,
}

impl Automaton {
    fn new(grammar: &LrGrammar) -> Self {
        let start = vec![(grammar.rules.len() - 1, 0)];
        let mut kernels: IndexSet<Vec<Item>, FxBuildHasher> = IndexSet::from_iter([start]);
        let mut states = Vec::new();
        // The last state that each non-terminal was expanded in.
        let mut expanded_in = vec![usize::MAX; grammar.non_terminals.len()];

        while let Some(kernel) = kernels.get_index(states.len()) {
            let mut complete = Vec::new();
            let mut moved: IndexMap<SymbolId, Vec<Item>, FxBuildHasher> = IndexMap::default();
            let mut pending = kernel.clone();
            while let Some((rule, dot)) = pending.pop() {
                let Some(&symbol) = grammar.expansions[rule].get(dot) else {
                    complete.push(rule);
                    continue;
                };
                moved.entry(symbol).or_default().push((rule, dot + 1));
                if let SymbolId::NonTerminal(id) = symbol
                    && expanded_in[id] != states.len()
                {
                    expanded_in[id] = states.len();
                    pending.extend(grammar.productions[id].iter().map(|rule| (*rule, 0)));
                }
            }

            let next = moved
                .into_iter()
                .map(|(symbol, mut kernel)| {
                    kernel.sort_unstable();
                    (symbol, kernels.insert_full(kernel).0)
                })
                .collect();
            states.push(State { complete, next });
        }
        Self { kernels, states }
    }

    /// Computes the terminals that may follow when a rule is reduced in a state, keyed by
    /// `(state, rule)`. The augmented rule is left out.
    fn lookaheads(&self, grammar: &LrGrammar) -> FxHashMap<(usize, usize), Vec<u64>> {
        let words = grammar.words;
        // The state and the non-terminal of each transition over one.
        let transitions: IndexSet<(usize, usize), FxBuildHasher> = self
            .states
            .iter()
            .enumerate()
            .flat_map(|(state, State { next, .. })| {
                next.keys().filter_map(move |symbol| match symbol {
                    SymbolId::Terminal(_) => None,
                    SymbolId::NonTerminal(id) => Some((state, *id)),
                })
            })
            .collect();
        let number_of = |state, id| transitions.get_index_of(&(state, id)).unwrap();

        // Terminals that can be read right after each transition, possibly past empty rules.
        let start = grammar.expansions[grammar.rules.len() - 1][0];
        let mut follow = vec![0; transitions.len() * words];
        let mut reads: Vec<Vec<usize>> = Vec::with_capacity(transitions.len());
        for (&(state, id), terminals) in transitions.iter().zip(follow.chunks_mut(words)) {
            let symbol = SymbolId::NonTerminal(id);
            let target = self.states[state].next[&symbol];
            let mut read = Vec::new();
            for next in self.states[target].next.keys() {
                match *next {
                    SymbolId::Terminal(id) => add_terminal(terminals, id),
                    SymbolId::NonTerminal(id) if grammar.nullable[id] => {
                        read.push(number_of(target, id));
                    }
                    SymbolId::NonTerminal(_) => {}
                }
            }
            if state == 0 && symbol == start {
                add_terminal(terminals, END);
            }
            reads.push(read);
        }
        propagate(&mut follow, words, &reads);

        // A transition that ends a rule is also followed by whatever follows the rule itself.
        let mut includes: Vec<Vec<usize>> = vec![Vec::new(); transitions.len()];
        let mut lookback: Vec<((usize, usize), usize)> = Vec::new();
        for (index, &(from, origin)) in transitions.iter().enumerate() {
            for &rule in &grammar.productions[origin] {
                let expansion = &grammar.expansions[rule];
                let nullable_tail = expansion
                    .iter()
                    .rev()
                    .take_while(|symbol| grammar.is_nullable(**symbol))
                    .count();
                let mut state = from;
                for (dot, symbol) in expansion.iter().enumerate() {
                    if let SymbolId::NonTerminal(id) = *symbol
                        && dot + 1 + nullable_tail >= expansion.len()
                    {
                        includes[number_of(state, id)].push(index);
                    }
                    state = self.states[state].next[symbol];
                }
                lookback.push(((state, rule), index));
            }
        }
        propagate(&mut follow, words, &includes);

        let mut lookaheads: FxHashMap<_, Vec<u64>> = FxHashMap::default();
        for (reduction, transition) in lookback {
            let known = lookaheads
                .entry(reduction)
                .or_insert_with(|| vec![0; words]);
            add_terminals(known, &follow[transition * words..][..words]);
        }
        lookaheads
    }

    /// Builds the ACTION and GOTO tables.
    fn tables(&self, grammar: &LrGrammar) -> (Action, GoTo) {
        let lookaheads = self.lookaheads(grammar);
        let mut action: Action = FxHashMap::default();
        let mut goto: GoTo = FxHashMap::default();
        for (index, state) in self.states.iter().enumerate() {
            for (&symbol, &target) in &state.next {
                let key = (index, grammar.symbol(symbol).clone());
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
            for &rule in &state.complete {
                if rule == grammar.rules.len() - 1 {
                    let actions = action.entry((index, get_last_symbol())).or_default();
                    actions.insert(ParseAction::Accepted);
                    continue;
                }
                let Some(lookaheads) = lookaheads.get(&(index, rule)) else {
                    continue;
                };
                for terminal in grammar.terminals_in(lookaheads) {
                    let actions = action.entry((index, terminal.clone())).or_default();
                    actions.insert(ParseAction::Reduce(rule));
                }
            }
        }
        (action, goto)
    }

    /// Prints states and transitions for debug tracing.
    #[cfg(feature = "debug")]
    fn debug(&self, grammar: &LrGrammar) {
        println!("LR(0) States:");
        println!("=============");
        for (index, (kernel, state)) in self.kernels.iter().zip(&self.states).enumerate() {
            println!("I-{index}:");
            for (rule, dot) in kernel {
                let (origin, before_dot, after_dot) =
                    crate::parser::utils::dot_state(&grammar.rules[*rule], *dot);
                println!("\t{rule:>3}; {origin} -> {before_dot} ● {after_dot}");
            }
            for (symbol, target) in &state.next {
                println!("\t{} => I-{target}", grammar.symbol(*symbol).as_str());
            }
        }
        println!();
    }
}

/// Grows every set of terminals until it contains the sets it depends on, `depends_on[i]` for set
/// `i`. Each set takes up `words` words of `sets`.
fn propagate(sets: &mut [u64], words: usize, depends_on: &[Vec<usize>]) {
    let mut dependents: Vec<Vec<usize>> = vec![Vec::new(); depends_on.len()];
    for (index, sources) in depends_on.iter().enumerate() {
        for &source in sources {
            if source != index {
                dependents[source].push(index);
            }
        }
    }
    let mut pending: Vec<usize> = (0..depends_on.len()).collect();
    let mut is_pending = vec![true; depends_on.len()];
    let mut terminals = vec![0; words];
    while let Some(source) = pending.pop() {
        is_pending[source] = false;
        terminals.copy_from_slice(&sets[source * words..][..words]);
        for &index in &dependents[source] {
            let has_grown = add_terminals(&mut sets[index * words..][..words], &terminals);
            if has_grown && !is_pending[index] {
                is_pending[index] = true;
                pending.push(index);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::load_grammar::load_grammar;
    use crate::parser::clr::tests::assert_is_canonical;
    use crate::parser::clr::{Automaton as ClrAutomaton, ClrGrammar};
    use rustc_hash::FxHashSet;

    /// Checks the automaton against its definition: the canonical LR(1) automaton with all states
    /// merged that only differ in their lookaheads. Returns the number of states of both.
    #[track_caller]
    fn assert_is_merged_clr(grammar: &str) -> (usize, usize) {
        let frontend = load_grammar(&format!("{grammar}\n"))
            .unwrap_or_else(|error| panic!("{error}\n{grammar}"));
        let start = non_terms!("start");
        let lr_grammar = LrGrammar::new(frontend.clone(), start.clone());
        let rules = &lr_grammar.rules;
        let automaton = Automaton::new(&lr_grammar);
        let clr_grammar = ClrGrammar::new(frontend, start);
        let clr_automaton = ClrAutomaton::new(&clr_grammar);
        let canonical: Vec<_> = clr_automaton.items(&clr_grammar).collect();

        let mut merged: FxHashMap<(usize, usize), FxHashSet<Arc<Symbol>>> = FxHashMap::default();
        let mut state_of = Vec::new();
        let root = rules.len() - 1;
        for items in &canonical {
            let mut kernel: Vec<Item> = items
                .iter()
                .filter(|item| item.dot > 0 || item.rule == root)
                .map(|item| (item.rule, item.dot))
                .collect();
            kernel.sort_unstable();
            kernel.dedup();
            let state = automaton.kernels.get_index_of(&kernel);
            let state = state.unwrap_or_else(|| panic!("no state for {kernel:?}\n{grammar}"));
            state_of.push(state);
            for item in items {
                if item.rule != root && item.dot == rules[item.rule].len() {
                    merged
                        .entry((state, item.rule))
                        .or_default()
                        .extend(clr_grammar.lookaheads(item).cloned());
                }
            }
        }
        let used: FxHashSet<usize> = state_of.iter().copied().collect();
        assert_eq!(used.len(), automaton.states.len(), "{grammar}");
        for (from, symbol, to) in clr_automaton.transitions(&clr_grammar) {
            let mut next = automaton.states[state_of[from]].next.iter();
            let target = next.find(|(id, _)| lr_grammar.symbol(**id) == symbol);
            assert_eq!(target.map(|(_, to)| *to), Some(state_of[to]), "{grammar}");
        }
        let lookaheads: FxHashMap<_, FxHashSet<_>> = automaton
            .lookaheads(&lr_grammar)
            .into_iter()
            // Reductions that can never happen have no lookahead, and no item in canonical LR(1).
            .filter(|(_, terminals)| terminals.iter().any(|bits| *bits != 0))
            .map(|(key, terminals)| (key, lr_grammar.terminals_in(&terminals).cloned().collect()))
            .collect();
        assert_eq!(lookaheads, merged, "{grammar}");
        (automaton.states.len(), canonical.len())
    }

    #[test]
    fn lookaheads_match_merged_canonical_states() {
        // Needs lookaheads that depend on the state: LALR(1), but not SLR(1).
        let (lalr, clr) = assert_is_merged_clr("start: l \"=\" r | r\nl: \"*\" r | \"i\"\nr: l");
        assert!(lalr < clr, "{lalr} < {clr}");
        // Empty rules in the middle, at the end and in a cycle.
        assert_is_merged_clr("start: \"a\" x y z \"b\"\nx: \"c\"?\ny: x \"d\"?\nz: y x");
        assert_is_merged_clr("start: x start x | \"a\"\nx: \"b\"?");
    }

    /// Compares random small grammars, many of them ambiguous or full of empty rules.
    #[test]
    fn random_grammars_match_merged_canonical_states() {
        let mut seed = 1u64;
        let mut random = |limit: u64| {
            seed = seed
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (seed >> 33) % limit
        };
        for _ in 0..400 {
            let mut grammar = String::new();
            for name in ["start", "x", "y", "z"] {
                let mut alternatives: Vec<String> = (0..1 + random(3))
                    .map(|_| {
                        let symbols = (0..1 + random(3)).map(|_| {
                            let symbol =
                                ["start", "x", "y", "z", "\"a\"", "\"b\"", "\"c\"", "\"d\""]
                                    [random(8) as usize];
                            let optional = if random(4) == 0 { "?" } else { "" };
                            format!("{symbol}{optional}")
                        });
                        symbols.collect::<Vec<_>>().join(" ")
                    })
                    .collect();
                // Canonical LR(1) has no items for rules that can never finish.
                alternatives.push(["\"a\"", "\"b\"", "\"c\""][random(3) as usize].to_string());
                grammar += &format!("{name}: {}\n", alternatives.join(" | "));
            }
            assert_is_canonical(&grammar);
            assert_is_merged_clr(&grammar);
        }
    }
}
