//! The grammar in the form that the CLR and LALR automata are built from: symbols are numbered, so
//! that a set of terminals is a list of bits.

use crate::grammar::Rule;
use crate::lexer::Symbol;
use crate::parser::lr::{get_last_symbol, nullable_set, setup};
use crate::parser_frontends::GrammarRuntime;
use indexmap::IndexSet;
use std::sync::Arc;

/// Number of the terminal that marks the end of the input.
pub(crate) const END: usize = 0;

/// The number of a symbol. Terminals and non-terminals are numbered separately.
#[derive(Clone, Copy, Eq, Hash, PartialEq)]
pub(crate) enum SymbolId {
    Terminal(usize),
    NonTerminal(usize),
}

pub(crate) struct LrGrammar {
    /// The last one is the augmented start rule.
    pub(crate) rules: Vec<Arc<Rule>>,
    pub(crate) terminals: Vec<Arc<Symbol>>,
    pub(crate) non_terminals: Vec<Arc<Symbol>>,
    /// The symbols of each rule.
    pub(crate) expansions: Vec<Vec<SymbolId>>,
    /// The rules of each non-terminal.
    pub(crate) productions: Vec<Vec<usize>>,
    /// Whether each non-terminal can match nothing.
    pub(crate) nullable: Vec<bool>,
    /// Length of a set of terminals, which has one bit for the number of each.
    pub(crate) words: usize,
}

impl LrGrammar {
    pub(crate) fn new(parser_frontend: Arc<GrammarRuntime>, start: Arc<Symbol>) -> Self {
        let (rules, mapped) = setup(parser_frontend, start);

        let mut terminals: IndexSet<Arc<Symbol>> = IndexSet::from_iter([get_last_symbol()]);
        let mut non_terminals: IndexSet<Arc<Symbol>> = IndexSet::new();
        let expansions = rules
            .iter()
            .map(|rule| {
                let symbols = rule.expansion.iter().map(|symbol| {
                    if symbol.is_terminal() {
                        SymbolId::Terminal(terminals.insert_full(symbol.clone()).0)
                    } else {
                        SymbolId::NonTerminal(non_terminals.insert_full(symbol.clone()).0)
                    }
                });
                symbols.collect()
            })
            .collect();
        let productions = non_terminals
            .iter()
            .map(|symbol| {
                let productions = mapped.get(symbol).into_iter().flatten();
                productions.map(|(rule, _)| *rule).collect()
            })
            .collect();
        let nullable = nullable_set(&rules);
        let nullable = non_terminals
            .iter()
            .map(|symbol| nullable.contains(symbol))
            .collect();

        Self {
            rules,
            words: terminals.len().div_ceil(64),
            terminals: terminals.into_iter().collect(),
            non_terminals: non_terminals.into_iter().collect(),
            expansions,
            productions,
            nullable,
        }
    }

    pub(crate) fn symbol(&self, id: SymbolId) -> &Arc<Symbol> {
        match id {
            SymbolId::Terminal(id) => &self.terminals[id],
            SymbolId::NonTerminal(id) => &self.non_terminals[id],
        }
    }

    pub(crate) fn is_nullable(&self, id: SymbolId) -> bool {
        matches!(id, SymbolId::NonTerminal(id) if self.nullable[id])
    }

    /// Returns the terminals in `set`.
    pub(crate) fn terminals_in(&self, set: &[u64]) -> impl Iterator<Item = &Arc<Symbol>> {
        let is_member = |id: usize| set[id / 64] & (1 << (id % 64)) != 0;
        let terminals = self.terminals.iter().enumerate();
        terminals.filter_map(move |(id, terminal)| is_member(id).then_some(terminal))
    }
}

/// Adds a terminal to `set`.
pub(crate) fn add_terminal(set: &mut [u64], id: usize) {
    set[id / 64] |= 1 << (id % 64);
}

/// Adds the terminals of `more` to `set`. Returns whether any of them are new.
pub(crate) fn add_terminals(set: &mut [u64], more: &[u64]) -> bool {
    let mut has_grown = false;
    for (known, bits) in set.iter_mut().zip(more) {
        has_grown |= bits & !*known != 0;
        *known |= bits;
    }
    has_grown
}
