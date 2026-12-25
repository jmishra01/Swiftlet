//! LALR(1) parser. The automaton has one state per LR(0) item set, so it stays far smaller than
//! the canonical LR(1) one that CLR builds.
//!
//! Lookaheads are computed with the method of DeRemer and Pennello, "Efficient Computation of
//! LALR(1) Look-Ahead Sets" (1982). The names `reads`, `includes` and `lookback` are theirs.

use crate::error::SwiftletError;
use crate::{
    ParserConfig,
    ast::Ast,
    grammar::Rule,
    lexer::{Symbol, Tokenizer},
    non_terms,
    parser::ParserBackend,
    parser::lr::{
        Action, GoTo, LrParser, ParseAction, SymbolMap, get_last_symbol, nullable_set, setup,
    },
    parser_frontends::GrammarRuntime,
};
use indexmap::{IndexMap, IndexSet};
use rustc_hash::{FxHashMap, FxHashSet};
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
        let (rules, mapped) = setup(parser_frontend.clone(), non_terms!(parser_conf.start));
        let automaton = Automaton::new(&rules, &mapped);

        #[cfg(feature = "debug")]
        if parser_conf.debug {
            automaton.debug(&rules);
        }

        let (action, goto) = automaton.tables(&rules, &mapped);
        LrParser::new(
            parser_frontend,
            parser_conf,
            rules,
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
    next: IndexMap<Arc<Symbol>, usize>,
}

/// The LR(0) automaton of a grammar whose last rule is the augmented start rule.
struct Automaton {
    /// The kernel items that identify each state.
    #[cfg_attr(not(feature = "debug"), allow(dead_code))]
    kernels: IndexSet<Vec<Item>>,
    states: Vec<State>,
}

impl Automaton {
    fn new(rules: &[Arc<Rule>], mapped: &SymbolMap) -> Self {
        let mut kernels: IndexSet<Vec<Item>> = IndexSet::from_iter([vec![(rules.len() - 1, 0)]]);
        let mut states = Vec::new();

        while let Some(kernel) = kernels.get_index(states.len()) {
            let mut complete = Vec::new();
            let mut moved: IndexMap<Arc<Symbol>, Vec<Item>> = IndexMap::new();
            let mut expanded: FxHashSet<&Arc<Symbol>> = FxHashSet::default();
            let mut pending = kernel.clone();
            while let Some((rule, dot)) = pending.pop() {
                let Some(symbol) = rules[rule].expansion.get(dot) else {
                    complete.push(rule);
                    continue;
                };
                moved
                    .entry(symbol.clone())
                    .or_default()
                    .push((rule, dot + 1));
                if !symbol.is_terminal() && expanded.insert(symbol) {
                    let productions = mapped.get(symbol).into_iter().flatten();
                    pending.extend(productions.map(|(rule, _)| (*rule, 0)));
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
    fn lookaheads(
        &self,
        rules: &[Arc<Rule>],
        mapped: &SymbolMap,
    ) -> FxHashMap<(usize, usize), FxHashSet<Arc<Symbol>>> {
        let nullable = nullable_set(rules);
        let transitions: IndexSet<(usize, &Arc<Symbol>)> = self
            .states
            .iter()
            .enumerate()
            .flat_map(|(state, State { next, .. })| {
                next.keys()
                    .filter(|symbol| !symbol.is_terminal())
                    .map(move |symbol| (state, symbol))
            })
            .collect();

        // Terminals that can be read right after each transition, possibly past empty rules.
        let start = &rules[rules.len() - 1].expansion[0];
        let mut follow: Vec<FxHashSet<Arc<Symbol>>> = Vec::with_capacity(transitions.len());
        let mut reads: Vec<Vec<usize>> = Vec::with_capacity(transitions.len());
        for &(state, symbol) in &transitions {
            let target = self.states[state].next[symbol];
            let mut terminals = FxHashSet::default();
            let mut read = Vec::new();
            for next in self.states[target].next.keys() {
                if next.is_terminal() {
                    terminals.insert(next.clone());
                } else if nullable.contains(next) {
                    read.push(transitions.get_index_of(&(target, next)).unwrap());
                }
            }
            if state == 0 && symbol == start {
                terminals.insert(get_last_symbol());
            }
            follow.push(terminals);
            reads.push(read);
        }
        propagate(&mut follow, &reads);

        // A transition that ends a rule is also followed by whatever follows the rule itself.
        let mut includes: Vec<Vec<usize>> = vec![Vec::new(); transitions.len()];
        let mut lookback: Vec<((usize, usize), usize)> = Vec::new();
        for (index, &(from, origin)) in transitions.iter().enumerate() {
            for (rule_id, rule) in mapped.get(origin).into_iter().flatten() {
                let expansion = &rule.expansion;
                let nullable_tail = expansion
                    .iter()
                    .rev()
                    .take_while(|symbol| nullable.contains(*symbol))
                    .count();
                let mut state = from;
                for (dot, symbol) in expansion.iter().enumerate() {
                    if !symbol.is_terminal() && dot + 1 + nullable_tail >= expansion.len() {
                        let inner = transitions.get_index_of(&(state, symbol)).unwrap();
                        includes[inner].push(index);
                    }
                    state = self.states[state].next[symbol];
                }
                lookback.push(((state, *rule_id), index));
            }
        }
        propagate(&mut follow, &includes);

        let mut lookaheads: FxHashMap<_, FxHashSet<Arc<Symbol>>> = FxHashMap::default();
        for (reduction, transition) in lookback {
            lookaheads
                .entry(reduction)
                .or_default()
                .extend(follow[transition].iter().cloned());
        }
        lookaheads
    }

    /// Builds the ACTION and GOTO tables.
    fn tables(&self, rules: &[Arc<Rule>], mapped: &SymbolMap) -> (Action, GoTo) {
        let lookaheads = self.lookaheads(rules, mapped);
        let mut action: Action = FxHashMap::default();
        let mut goto: GoTo = FxHashMap::default();
        for (index, state) in self.states.iter().enumerate() {
            for (symbol, target) in &state.next {
                let key = (index, symbol.clone());
                if symbol.is_terminal() {
                    let actions = action.entry(key).or_default();
                    actions.insert(ParseAction::Shift(*target));
                } else {
                    goto.insert(key, *target);
                }
            }
            for &rule in &state.complete {
                if rule == rules.len() - 1 {
                    let actions = action.entry((index, get_last_symbol())).or_default();
                    actions.insert(ParseAction::Accepted);
                    continue;
                }
                for terminal in lookaheads.get(&(index, rule)).into_iter().flatten() {
                    let actions = action.entry((index, terminal.clone())).or_default();
                    actions.insert(ParseAction::Reduce(rule));
                }
            }
        }
        (action, goto)
    }

    /// Prints states and transitions for debug tracing.
    #[cfg(feature = "debug")]
    fn debug(&self, rules: &[Arc<Rule>]) {
        println!("LR(0) States:");
        println!("=============");
        for (index, (kernel, state)) in self.kernels.iter().zip(&self.states).enumerate() {
            println!("I-{index}:");
            for (rule, dot) in kernel {
                let (origin, before_dot, after_dot) =
                    crate::parser::utils::dot_state(&rules[*rule], *dot);
                println!("\t{rule:>3}; {origin} -> {before_dot} ● {after_dot}");
            }
            for (symbol, target) in &state.next {
                println!("\t{} => I-{target}", symbol.as_str());
            }
        }
        println!();
    }
}

/// Grows every set until it contains the sets it depends on, `depends_on[i]` for set `i`.
fn propagate(sets: &mut [FxHashSet<Arc<Symbol>>], depends_on: &[Vec<usize>]) {
    let mut dependents: Vec<Vec<usize>> = vec![Vec::new(); sets.len()];
    for (index, sources) in depends_on.iter().enumerate() {
        for &source in sources {
            if source != index {
                dependents[source].push(index);
            }
        }
    }
    let mut pending: IndexSet<usize> = (0..sets.len()).collect();
    while let Some(source) = pending.pop() {
        let terminals = std::mem::take(&mut sets[source]);
        for &index in &dependents[source] {
            let known = sets[index].len();
            sets[index].extend(terminals.iter().cloned());
            if sets[index].len() > known {
                pending.insert(index);
            }
        }
        sets[source] = terminals;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::load_grammar::load_grammar;
    use crate::parser::clr::tests::assert_is_canonical;
    use crate::parser::clr::{Automaton as ClrAutomaton, ClrGrammar};

    /// Checks the automaton against its definition: the canonical LR(1) automaton with all states
    /// merged that only differ in their lookaheads. Returns the number of states of both.
    #[track_caller]
    fn assert_is_merged_clr(grammar: &str) -> (usize, usize) {
        let frontend = load_grammar(&format!("{grammar}\n"))
            .unwrap_or_else(|error| panic!("{error}\n{grammar}"));
        let start = non_terms!("start");
        let (rules, mapped) = setup(frontend.clone(), start.clone());
        let automaton = Automaton::new(&rules, &mapped);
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
            let target = automaton.states[state_of[from]].next[symbol];
            assert_eq!(target, state_of[to], "{grammar}");
        }
        let mut lookaheads = automaton.lookaheads(&rules, &mapped);
        // Reductions that can never happen have no lookahead, and no item in canonical LR(1).
        lookaheads.retain(|_, terminals| !terminals.is_empty());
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
