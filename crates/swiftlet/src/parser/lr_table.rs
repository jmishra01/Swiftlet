//! ACTION and GOTO tables in the form that the LR driver reads: symbols are numbered, so that
//! looking up an entry is indexing into an array.

use crate::grammar::Rule;
use crate::lexer::{LexerConf, Symbol, TerminalDef};
use crate::parser::lr::{Action, GoTo, ParseAction, get_last_symbol, unexpected_symbol};
use indexmap::IndexSet;
use rustc_hash::FxHashMap;
use std::sync::Arc;

/// Number of the terminal that marks the end of the input.
pub(crate) const END: usize = 0;
/// Number of the terminal that stands for text no expected terminal matches. It has no actions.
pub(crate) const UNEXPECTED: usize = 1;

/// Marks a missing GOTO entry.
const NO_STATE: u32 = u32::MAX;

/// What to do in a state when a terminal comes next.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Cell {
    /// The terminal is not allowed here.
    Error,
    /// Go to this state.
    Shift(u32),
    /// Reduce by this rule.
    Reduce(u32),
    Accept,
    /// Several actions are possible, and neither precedence nor priority decides between them.
    Conflict,
}

pub(crate) struct LrTable {
    /// Terminals by number.
    terminals: Vec<Arc<Symbol>>,
    /// One row for each state, with a cell for each terminal.
    actions: Vec<Cell>,
    /// The actions behind each `Cell::Conflict`, by state and terminal.
    conflicts: FxHashMap<(usize, usize), IndexSet<ParseAction>>,
    /// One row for each state, with the next state for each non-terminal.
    gotos: Vec<u32>,
    /// Number of non-terminals that rules define.
    non_terminals: usize,
    /// Number of the non-terminal that each rule defines.
    origins: Vec<usize>,
    /// Terminals expected in each state, sorted by priority, then literals before patterns, then
    /// definition order.
    expected: Vec<Vec<(usize, Arc<TerminalDef>)>>,
}

impl LrTable {
    pub(crate) fn new(
        lexer: &LexerConf,
        rules: &[Arc<Rule>],
        action: Action,
        goto: &GoTo,
        use_priorities: bool,
    ) -> Self {
        let mut non_terminal_ids: FxHashMap<&Arc<Symbol>, usize> = FxHashMap::default();
        let mut origins = Vec::with_capacity(rules.len());
        for rule in rules {
            let next = non_terminal_ids.len();
            origins.push(*non_terminal_ids.entry(&rule.origin).or_insert(next));
        }
        let non_terminals = non_terminal_ids.len();

        let mut terminals = vec![get_last_symbol(), unexpected_symbol()];
        let mut terminal_ids: FxHashMap<Arc<Symbol>, usize> =
            terminals.iter().cloned().zip(0..).collect();
        for (_, symbol) in action.keys() {
            if !terminal_ids.contains_key(symbol) {
                terminal_ids.insert(symbol.clone(), terminals.len());
                terminals.push(symbol.clone());
            }
        }

        let from = action.keys().map(|(state, _)| *state);
        let to = goto.iter().flat_map(|((from, _), to)| [*from, *to]);
        let shifts = action.values().flatten().filter_map(|action| match action {
            ParseAction::Shift(state) => Some(*state),
            _ => None,
        });
        let states = from
            .chain(to)
            .chain(shifts)
            .max()
            .map_or(1, |last| last + 1);

        let mut gotos = vec![NO_STATE; states * non_terminals];
        for ((state, symbol), next) in goto {
            if let Some(id) = non_terminal_ids.get(symbol) {
                gotos[state * non_terminals + id] = *next as u32;
            }
        }

        let mut actions = vec![Cell::Error; states * terminals.len()];
        let mut conflicts = FxHashMap::default();
        let mut expected = vec![Vec::new(); states];
        for ((state, symbol), choices) in action {
            let terminal = terminal_ids[&symbol];
            if let Some(def) = lexer.get_terminal_def(&symbol) {
                expected[state].push((terminal, def.clone()));
            }
            let cell = decide(rules, &choices, use_priorities);
            actions[state * terminals.len() + terminal] = cell;
            if cell == Cell::Conflict {
                conflicts.insert((state, terminal), choices);
            }
        }
        for terminals in &mut expected {
            terminals.sort_by(|(_, a): &(usize, Arc<TerminalDef>), (_, b)| {
                b.priority
                    .cmp(&a.priority)
                    .then_with(|| a.tie_break().cmp(&b.tie_break()))
            });
        }

        Self {
            terminals,
            actions,
            conflicts,
            gotos,
            non_terminals,
            origins,
            expected,
        }
    }

    pub(crate) fn action(&self, state: usize, terminal: usize) -> Cell {
        self.actions[state * self.terminals.len() + terminal]
    }

    /// Returns the state to go to from `state` after reducing by `rule`.
    pub(crate) fn goto(&self, state: usize, rule: usize) -> Option<usize> {
        let next = self.gotos[state * self.non_terminals + self.origins[rule]];
        (next != NO_STATE).then_some(next as usize)
    }

    /// Returns the terminals to look for in `state`, in matching order. There are none if the
    /// state only waits for a rule that can never be completed.
    pub(crate) fn expected(&self, state: usize) -> &[(usize, Arc<TerminalDef>)] {
        &self.expected[state]
    }

    pub(crate) fn symbol(&self, terminal: usize) -> &Arc<Symbol> {
        &self.terminals[terminal]
    }

    /// Returns the actions behind a `Cell::Conflict`.
    pub(crate) fn conflict(&self, state: usize, terminal: usize) -> &IndexSet<ParseAction> {
        &self.conflicts[&(state, terminal)]
    }

    /// Returns the terminal and the actions of the conflict to report for the grammar.
    pub(crate) fn first_conflict(&self) -> Option<(&Arc<Symbol>, &IndexSet<ParseAction>)> {
        self.conflicts
            .iter()
            .map(|((state, terminal), actions)| (*state, self.symbol(*terminal), actions))
            .min_by_key(|(state, terminal, _)| (*state, terminal.as_str()))
            .map(|(_, terminal, actions)| (terminal, actions))
    }
}

/// Picks the action to take. Priorities only settle a choice between reductions, and only if they
/// all differ. `%left` and `%right` have been applied already.
fn decide(rules: &[Arc<Rule>], actions: &IndexSet<ParseAction>, use_priorities: bool) -> Cell {
    let cell = |action: &ParseAction| match action {
        ParseAction::Shift(state) => Cell::Shift(*state as u32),
        ParseAction::Reduce(rule) => Cell::Reduce(*rule as u32),
        ParseAction::Accepted => Cell::Accept,
    };
    if actions.len() == 1 {
        return cell(&actions[0]);
    }
    if !use_priorities {
        return Cell::Conflict;
    }
    let mut choices = Vec::with_capacity(actions.len());
    for action in actions {
        let rule = match action {
            ParseAction::Reduce(rule) => *rule,
            ParseAction::Accepted => 0,
            ParseAction::Shift(_) => return Cell::Conflict,
        };
        choices.push((rules[rule].rule_option.priority(), cell(action)));
    }
    choices.sort_by_key(|(priority, _)| *priority);
    if choices.windows(2).any(|pair| pair[0].0 == pair[1].0) {
        return Cell::Conflict;
    }
    choices.pop().map_or(Cell::Error, |(_, cell)| cell)
}
