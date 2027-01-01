//! Tells conflicts that a grammar has anyway from those that LALR adds by merging states.
//!
//! Each state of LALR stands for all states of CLR with the same rules and dots. Where LALR has to
//! choose between two rules, CLR may know which one fits from what came before. A rule priority
//! makes LALR take the same rule every time, which then rejects valid texts.

use crate::lexer::Symbol;
use crate::parser::clr::{self, ClrGrammar};
use crate::parser::lalr;
use crate::parser::lr::ParseAction;
use crate::parser::lr_table::LrTable;
use crate::parser_frontends::GrammarRuntime;
use rustc_hash::FxHashMap;
use std::sync::Arc;

/// CLR can have far more states than LALR. This many items take about 0.1 seconds in an optimized
/// build. A grammar for SQL has about 60,000.
const MAX_ITEMS: usize = 500_000;

/// What CLR does where LALR has conflicts.
pub(crate) struct SplitConflicts {
    /// The choices in each state of CLR that the state of LALR stands for, by state and terminal
    /// of the conflict. States in which the terminal is not allowed are left out.
    choices: FxHashMap<(usize, usize), Vec<Vec<ParseAction>>>,
}

impl SplitConflicts {
    /// Looks up the conflicts of `table`, which is the LALR table for `start`. Returns `None` if
    /// CLR would take too long.
    pub(crate) fn new(
        frontend: &Arc<GrammarRuntime>,
        start: Arc<Symbol>,
        table: &LrTable,
    ) -> Option<Self> {
        Self::with_limit(frontend, start, table, MAX_ITEMS)
    }

    fn with_limit(
        frontend: &Arc<GrammarRuntime>,
        start: Arc<Symbol>,
        table: &LrTable,
        max_items: usize,
    ) -> Option<Self> {
        let grammar = ClrGrammar::new(frontend.clone(), start);
        let clr = clr::Automaton::with_limit(&grammar, max_items)?;
        // This numbers the states the way that the table does.
        let lalr = lalr::Automaton::new(&grammar.grammar);

        let mut terminals: FxHashMap<usize, Vec<usize>> = FxHashMap::default();
        for (state, terminal) in table.conflicts().keys() {
            terminals.entry(*state).or_default().push(*terminal);
        }
        let mut choices: FxHashMap<_, Vec<_>> = FxHashMap::default();
        for (kernel, state) in clr.into_kernels_and_states(&grammar) {
            let core: Vec<lalr::Item> = kernel.iter().map(|item| (item.rule, item.dot)).collect();
            let Some(merged) = lalr.kernels.get_index_of(&core) else {
                continue;
            };
            for &terminal in terminals.get(&merged).into_iter().flatten() {
                let found = state.choices(frontend, &grammar.grammar, terminal);
                if !found.is_empty() {
                    choices.entry((merged, terminal)).or_default().push(found);
                }
            }
        }
        Some(Self { choices })
    }

    /// Returns the choices of CLR for a conflict of LALR.
    fn choices(&self, state: usize, terminal: usize) -> &[Vec<ParseAction>] {
        let choices = self.choices.get(&(state, terminal));
        choices.map_or(&[], Vec::as_slice)
    }

    /// Returns whether CLR has this conflict too, at least after some texts.
    pub(crate) fn is_in_clr(&self, state: usize, terminal: usize) -> bool {
        let mut choices = self.choices(state, terminal).iter();
        choices.any(|choices| choices.len() > 1)
    }

    /// Returns whether LALR can prefer the rules in `preferred` in every conflict between
    /// reductions without rejecting texts that CLR accepts.
    pub(crate) fn can_prefer(&self, table: &LrTable, preferred: impl Fn(usize) -> bool) -> bool {
        let is_shift = |action: &ParseAction| matches!(action, ParseAction::Shift(_));
        let conflicts = table.conflicts().iter();
        // Priorities do not settle the others.
        let mut conflicts =
            conflicts.filter(|(_, conflict)| !conflict.actions.iter().any(is_shift));
        conflicts.all(|(&(state, terminal), conflict)| {
            let mut wins = conflict
                .actions
                .iter()
                .filter(|action| matches!(action, ParseAction::Reduce(rule) if preferred(*rule)));
            wins.all(|action| {
                let mut choices = self.choices(state, terminal).iter();
                choices.all(|choices| choices.contains(action))
            })
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ParserConfig;
    use crate::grammar::Algorithm;
    use crate::load_grammar::load_grammar;
    use crate::non_terms;
    use crate::parser::lalr::LalrParser;

    #[test]
    fn large_automata_are_given_up() {
        let grammar = "start: \"a\" x | \"b\" y\nx: \"c\" | y\ny: \"c\"\n";
        let frontend = load_grammar(grammar).unwrap();
        let config = Arc::new(ParserConfig::default().algorithm(Algorithm::LALR));
        let lalr = LalrParser::table_parser(frontend.clone(), config, true);
        let split = |max_items| {
            SplitConflicts::with_limit(&frontend, non_terms!("start"), lalr.table(), max_items)
        };
        assert!(split(5).is_none());
        let (state, terminal) = lalr.table().first_conflict().unwrap();
        assert!(split(100).unwrap().is_in_clr(state, terminal));
    }
}
