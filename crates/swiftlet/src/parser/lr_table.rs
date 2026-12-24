//! ACTION and GOTO tables in the form that the LR driver reads: symbols are numbered, so that
//! looking up an entry is indexing into an array.

use crate::compiled::{Reader, Symbols, Writer, read_symbol};
use crate::grammar::Rule;
use crate::lexer::{LexerConf, LookAhead, OnlyTerminal, Symbol, TerminalDef};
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

impl Cell {
    /// Returns a number for the cell, or `None` if it is a conflict.
    fn to_number(self) -> Option<u32> {
        match self {
            Cell::Error => Some(0),
            Cell::Accept => Some(1),
            Cell::Shift(state) => Some(2 + 2 * state),
            Cell::Reduce(rule) => Some(3 + 2 * rule),
            Cell::Conflict => None,
        }
    }

    fn from_number(number: u32) -> Self {
        match number {
            0 => Cell::Error,
            1 => Cell::Accept,
            _ if number.is_multiple_of(2) => Cell::Shift(number / 2 - 1),
            _ => Cell::Reduce(number / 2 - 1),
        }
    }
}

/// Entry of the table behind [`OnlyTerminal`].
#[derive(Clone, Copy)]
enum Only {
    /// No terminal, or several.
    None,
    Byte(u32),
    /// Index into the expected terminals.
    Other(u32),
}

/// The terminals to look for in a state, in matching order.
struct Expected {
    terminals: Vec<(usize, Arc<TerminalDef>)>,
    /// One row for each byte that the text can continue with, and one for the end of the text.
    /// The bits of a row tell which terminals can match there.
    rows: Vec<u64>,
    /// The terminal for each byte that only one terminal can start with.
    only: Box<[Only; 256]>,
}

impl Expected {
    const ROWS: usize = 257;

    fn new(terminals: Vec<(usize, Arc<TerminalDef>)>) -> Self {
        let words = terminals.len().div_ceil(64);
        let mut rows = vec![0_u64; Self::ROWS * words];
        for (index, (_, def)) in terminals.iter().enumerate() {
            for row in 0..Self::ROWS {
                if def.can_start_with(u8::try_from(row).ok()) {
                    rows[row * words + index / 64] |= 1 << (index % 64);
                }
            }
        }
        let mut only = Box::new([Only::None; 256]);
        for (row, only) in only.iter_mut().enumerate() {
            let mut matching = rows[row * words..(row + 1) * words]
                .iter()
                .enumerate()
                .filter(|(_, bits)| **bits != 0);
            if let (Some((word, bits)), None) = (matching.next(), matching.next())
                && bits.is_power_of_two()
            {
                let index = word as u32 * 64 + bits.trailing_zeros();
                let (id, def) = &terminals[index as usize];
                *only = if def.is_plain_byte() {
                    Only::Byte(*id as u32)
                } else {
                    Only::Other(index)
                };
            }
        }
        Self {
            terminals,
            rows,
            only,
        }
    }

    /// Returns whether any terminal can match where the text continues with `byte`.
    fn has(&self, byte: Option<u8>) -> bool {
        let words = self.terminals.len().div_ceil(64);
        let row = byte.map_or(Self::ROWS - 1, usize::from) * words;
        self.rows[row..row + words].iter().any(|bits| *bits != 0)
    }

    /// Returns the terminals that may match at the positions of `ahead`.
    fn matching<'a, 'b>(
        &'a self,
        ahead: LookAhead<'b>,
    ) -> impl Iterator<Item = &'a (usize, Arc<TerminalDef>)> + use<'a, 'b> {
        let words = self.terminals.len().div_ceil(64);
        let bits_of = move |word: usize| {
            ahead.union_next_bytes(|byte| {
                let row = byte.map_or(Self::ROWS - 1, usize::from);
                self.rows[row * words + word]
            })
        };
        let mut word = 0;
        let mut bits = if words > 0 { bits_of(0) } else { 0 };
        std::iter::from_fn(move || {
            while bits == 0 {
                word += 1;
                if word >= words {
                    return None;
                }
                bits = bits_of(word);
            }
            let index = word * 64 + bits.trailing_zeros() as usize;
            bits &= bits - 1;
            Some(&self.terminals[index])
        })
    }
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
    /// The different sets of expected terminals, sorted by priority, then literals before
    /// patterns, then definition order.
    expected: Vec<Expected>,
    /// Index into `expected` for each state.
    expected_in: Vec<usize>,
}

impl LrTable {
    pub(crate) fn new(
        lexer: &LexerConf,
        rules: &[Arc<Rule>],
        action: Action,
        goto: &GoTo,
        use_priorities: bool,
    ) -> Self {
        let (non_terminal_ids, origins) = number_origins(rules);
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
        // Many states expect the same terminals.
        let mut expected_ids: FxHashMap<Vec<usize>, usize> = FxHashMap::default();
        let mut expected_in = Vec::with_capacity(states);
        let mut expected_sets = Vec::new();
        for mut terminals in expected {
            terminals.sort_by(|(_, a): &(usize, Arc<TerminalDef>), (_, b)| {
                b.priority
                    .cmp(&a.priority)
                    .then_with(|| a.tie_break().cmp(&b.tie_break()))
            });
            let ids = terminals.iter().map(|(id, _)| *id).collect();
            expected_in.push(*expected_ids.entry(ids).or_insert_with(|| {
                expected_sets.push(Expected::new(terminals));
                expected_sets.len() - 1
            }));
        }

        Self {
            terminals,
            actions,
            conflicts,
            gotos,
            non_terminals,
            origins,
            expected: expected_sets,
            expected_in,
        }
    }

    /// Writes the table, or returns `None` if it has conflicts.
    pub(crate) fn write(&self, writer: &mut Writer, symbols: &mut Symbols) -> Option<()> {
        writer.list(self.terminals.iter(), |writer, symbol| {
            symbols.write(writer, symbol);
        });
        writer.list(self.expected.iter(), |writer, expected| {
            writer.list(expected.terminals.iter(), |writer, (id, _)| {
                writer.index(*id);
            });
        });
        writer.list(self.expected_in.iter(), |writer, index| {
            writer.index(*index);
        });
        let cells: Option<Vec<u32>> = self.actions.iter().map(|cell| cell.to_number()).collect();
        writer.sparse(&cells?);
        // Leaves 0 for a missing entry.
        let gotos: Vec<u32> = self.gotos.iter().map(|next| next.wrapping_add(1)).collect();
        writer.sparse(&gotos);
        Some(())
    }

    /// Reads a table for these rules, which must be in the order that they were numbered in.
    pub(crate) fn read(
        reader: &mut Reader,
        symbols: &[Arc<Symbol>],
        lexer: &LexerConf,
        rules: &[Arc<Rule>],
    ) -> Option<Self> {
        let (non_terminal_ids, origins) = number_origins(rules);
        let non_terminals = non_terminal_ids.len();
        let terminals = reader.list(|reader| read_symbol(reader, symbols))?;
        let expected = reader.list(|reader| {
            let terminals = reader.list(|reader| {
                let id = reader.index()?;
                Some((id, lexer.get_terminal_def(terminals.get(id)?)?.clone()))
            })?;
            Some(Expected::new(terminals))
        })?;
        let expected_in = reader.list(|reader| {
            let index = reader.index()?;
            (index < expected.len()).then_some(index)
        })?;
        let states = expected_in.len();
        let cells = reader.sparse(states.checked_mul(terminals.len())?)?;
        let gotos = reader.sparse(states.checked_mul(non_terminals)?)?;
        Some(Self {
            terminals,
            actions: cells.into_iter().map(Cell::from_number).collect(),
            conflicts: FxHashMap::default(),
            gotos: gotos.into_iter().map(|next| next.wrapping_sub(1)).collect(),
            non_terminals,
            origins,
            expected,
            expected_in,
        })
    }

    pub(crate) fn action(&self, state: usize, terminal: usize) -> Cell {
        self.actions[state * self.terminals.len() + terminal]
    }

    /// Returns the state to go to from `state` after reducing by `rule`.
    pub(crate) fn goto(&self, state: usize, rule: usize) -> Option<usize> {
        let next = self.gotos[state * self.non_terminals + self.origins[rule]];
        (next != NO_STATE).then_some(next as usize)
    }

    /// Returns the different sets of expected terminals, each in matching order.
    pub(crate) fn expected_sets(&self) -> impl Iterator<Item = &[(usize, Arc<TerminalDef>)]> {
        self.expected.iter().map(|set| set.terminals.as_slice())
    }

    /// Returns the number of the set of terminals that are expected in `state`.
    pub(crate) fn expected_set(&self, state: usize) -> usize {
        self.expected_in[state]
    }

    /// Returns the terminals to look for in `state`, in matching order. There are none if the
    /// state only waits for a rule that can never be completed.
    pub(crate) fn expected(&self, state: usize) -> &[(usize, Arc<TerminalDef>)] {
        &self.expected[self.expected_in[state]].terminals
    }

    /// Returns whether a terminal expected in `state` can start with `byte`, or match at the end of
    /// the text if it is `None`.
    pub(crate) fn expects(&self, state: usize, byte: Option<u8>) -> bool {
        self.expected[self.expected_in[state]].has(byte)
    }

    /// Returns the terminal expected in `state` that starts with `byte` if there is just one.
    pub(crate) fn only_expected(&self, state: usize, byte: u8) -> Option<OnlyTerminal<'_>> {
        let expected = &self.expected[self.expected_in[state]];
        match expected.only[usize::from(byte)] {
            Only::None => None,
            Only::Byte(id) => Some(OnlyTerminal::Byte(id as usize)),
            Only::Other(index) => {
                let (id, def) = &expected.terminals[index as usize];
                Some(OnlyTerminal::Other(*id, def))
            }
        }
    }

    /// Like `expected`, but leaves out terminals that cannot match what comes next.
    pub(crate) fn expected_next<'a, 'b>(
        &'a self,
        state: usize,
        ahead: LookAhead<'b>,
    ) -> impl Iterator<Item = &'a (usize, Arc<TerminalDef>)> + use<'a, 'b> {
        self.expected[self.expected_in[state]].matching(ahead)
    }

    /// Returns all terminals, in the order of their numbers.
    pub(crate) fn terminals(&self) -> &[Arc<Symbol>] {
        &self.terminals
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

/// Numbers the non-terminals that `rules` define, and returns the number for each rule as well.
fn number_origins(rules: &[Arc<Rule>]) -> (FxHashMap<&Arc<Symbol>, usize>, Vec<usize>) {
    let mut ids: FxHashMap<&Arc<Symbol>, usize> = FxHashMap::default();
    let mut origins = Vec::with_capacity(rules.len());
    for rule in rules {
        let next = ids.len();
        origins.push(*ids.entry(&rule.origin).or_insert(next));
    }
    (ids, origins)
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
