//! The grammar in the form that the CLR and LALR automata are built from: symbols are numbered, so
//! that a set of terminals is a list of bits.

use crate::grammar::Rule;
use crate::lexer::Symbol;
use crate::parser::lr::{ParseAction, get_last_symbol, nullable_set, setup, unexpected_symbol};
use crate::parser_frontends::GrammarRuntime;
use indexmap::IndexSet;
use rustc_hash::FxBuildHasher;
use std::rc::Rc;
use std::sync::Arc;

/// Number of the terminal that marks the end of the input.
pub(crate) const END: usize = 0;
/// Number of the terminal that stands for text no expected terminal matches. No rule uses it.
pub(crate) const UNEXPECTED: usize = 1;

/// A set of terminals, with one bit for the number of each.
pub(crate) type Terminals = Rc<[u64]>;

/// The number of a symbol. Terminals and non-terminals are numbered separately.
#[derive(Clone, Copy, Eq, Hash, PartialEq)]
pub(crate) enum SymbolId {
    Terminal(usize),
    NonTerminal(usize),
}

/// What a state of an automaton leads to.
pub(crate) struct LrState {
    /// Target state for each symbol that can follow.
    pub(crate) next: Vec<(SymbolId, usize)>,
    /// What to do for each finished rule, and the terminals that it may be done before.
    pub(crate) finished: Vec<(ParseAction, Terminals)>,
}

pub(crate) struct LrGrammar {
    /// The last one is the augmented start rule.
    pub(crate) rules: Vec<Arc<Rule>>,
    /// `END` and `UNEXPECTED` come first.
    pub(crate) terminals: Vec<Arc<Symbol>>,
    pub(crate) non_terminals: Vec<Arc<Symbol>>,
    /// The symbols of each rule.
    pub(crate) expansions: Vec<Vec<SymbolId>>,
    /// The rules of each non-terminal.
    pub(crate) productions: Vec<Vec<usize>>,
    /// Whether each non-terminal can match nothing.
    pub(crate) nullable: Vec<bool>,
    /// Length of a set of terminals.
    pub(crate) words: usize,
}

impl LrGrammar {
    /// Without `use_priorities`, the rules are those of the grammar and the augmented one.
    pub(crate) fn new(
        parser_frontend: Arc<GrammarRuntime>,
        start: Arc<Symbol>,
        use_priorities: bool,
    ) -> Self {
        let (rules, mapped) = setup(parser_frontend, start, use_priorities);

        let mut terminals: IndexSet<Arc<Symbol>, FxBuildHasher> =
            IndexSet::from_iter([get_last_symbol(), unexpected_symbol()]);
        let mut non_terminals: IndexSet<Arc<Symbol>, FxBuildHasher> = IndexSet::default();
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

    #[cfg(any(test, feature = "debug"))]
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
    #[cfg(any(test, feature = "debug"))]
    pub(crate) fn terminals_in(&self, set: &[u64]) -> impl Iterator<Item = &Arc<Symbol>> {
        numbers_in(set).map(|id| &self.terminals[id])
    }
}

/// Adds a terminal to `set`.
pub(crate) fn add_terminal(set: &mut [u64], id: usize) {
    set[id / 64] |= 1 << (id % 64);
}

/// Returns the numbers of the terminals in `set`.
pub(crate) fn numbers_in(set: &[u64]) -> impl Iterator<Item = usize> {
    set.iter().enumerate().flat_map(|(word, &bits)| {
        let rest = std::iter::successors(Some(bits), |bits| Some(bits & bits.wrapping_sub(1)));
        rest.take_while(|bits| *bits != 0)
            .map(move |bits| word * 64 + bits.trailing_zeros() as usize)
    })
}

/// Returns whether `set` contains a terminal.
pub(crate) fn has_terminal(set: &[u64], id: usize) -> bool {
    set[id / 64] & (1 << (id % 64)) != 0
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
