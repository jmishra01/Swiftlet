//! ACTION and GOTO tables in the form that the LR driver reads: symbols are numbered, so that
//! looking up an entry is indexing into an array.

use crate::compiled::{Reader, Symbols, Writer, read_symbol};
use crate::grammar::Rule;
use crate::lexer::{LexerConf, LookAhead, OnlyTerminal, Symbol, TerminalDef};
use crate::parser::lr::ParseAction;
use crate::parser::lr_grammar::{
    LrGrammar, LrState, SymbolId, add_terminal, add_terminals, has_terminal, numbers_in,
};
use crate::parser_frontends::{GrammarRules, GrammarRuntime};
use rustc_hash::FxHashMap;
use std::cmp::Reverse;
use std::collections::VecDeque;
use std::sync::{Arc, OnceLock};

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

    fn new(action: ParseAction) -> Self {
        match action {
            ParseAction::Shift(state) => Cell::Shift(state as u32),
            ParseAction::Reduce(rule) => Cell::Reduce(rule as u32),
            ParseAction::Accepted => Cell::Accept,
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
pub(crate) struct Expected {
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
        let mut only = Box::new([Only::None; 256]);
        let mut is_taken = [false; 256];
        for (index, (id, def)) in terminals.iter().enumerate() {
            let entry = if def.is_plain_byte() {
                Only::Byte(*id as u32)
            } else {
                Only::Other(index as u32)
            };
            let mut add = |row: usize| {
                rows[row * words + index / 64] |= 1 << (index % 64);
                if let Some(is_taken) = is_taken.get_mut(row) {
                    only[row] = if *is_taken { Only::None } else { entry };
                    *is_taken = true;
                }
            };
            // Most terminals start with one or two bytes, so this does not try all of them.
            match def.first_bytes() {
                Some(bytes) => numbers_in(bytes).for_each(&mut add),
                None => (0..Self::ROWS).for_each(&mut add),
            }
        }
        Self {
            terminals,
            rows,
            only,
        }
    }

    /// Returns whether any terminal can match where the text continues with `byte`, or at the end of
    /// the text if it is `None`.
    pub(crate) fn has(&self, byte: Option<u8>) -> bool {
        let words = self.terminals.len().div_ceil(64);
        let row = byte.map_or(Self::ROWS - 1, usize::from) * words;
        self.rows[row..row + words].iter().any(|bits| *bits != 0)
    }

    /// Returns the terminal that starts with `byte` if there is just one.
    pub(crate) fn only(&self, byte: u8) -> Option<OnlyTerminal<'_>> {
        match self.only[usize::from(byte)] {
            Only::None => None,
            Only::Byte(id) => Some(OnlyTerminal::Byte(id as usize)),
            Only::Other(index) => {
                let (id, def) = &self.terminals[index as usize];
                Some(OnlyTerminal::Other(*id, def))
            }
        }
    }

    /// Returns the terminals that may match at the positions of `ahead`.
    pub(crate) fn matching<'a, 'b>(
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

/// An entry of the action table that neither precedence nor priority decides.
pub(crate) struct Conflict {
    /// What is left after `%left` and `%right`.
    pub(crate) actions: Vec<ParseAction>,
    /// The description and the hint for the error, once it was needed.
    pub(crate) text: OnceLock<(String, String)>,
}

pub(crate) struct LrTable {
    /// Terminals by number.
    terminals: Vec<Arc<Symbol>>,
    /// One row for each state, with a cell for each terminal.
    actions: Vec<Cell>,
    /// The actions behind each `Cell::Conflict`, by state and terminal.
    conflicts: FxHashMap<(usize, usize), Conflict>,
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
    /// Creates the table for the states of an automaton for `grammar`.
    pub(crate) fn new(
        frontend: &GrammarRuntime,
        grammar: &LrGrammar,
        states: &[LrState],
        use_priorities: bool,
    ) -> Self {
        let rules = &grammar.rules;
        let (non_terminal_ids, origins) = number_origins(rules);
        let non_terminals = non_terminal_ids.len();
        // The number of each non-terminal in this table, if a rule defines it.
        let columns: Vec<Option<usize>> = grammar
            .non_terminals
            .iter()
            .map(|symbol| non_terminal_ids.get(symbol).copied())
            .collect();

        let lexer = frontend.get_lexer();
        let mut in_order: Vec<(usize, &Arc<TerminalDef>)> = grammar
            .terminals
            .iter()
            .enumerate()
            .filter_map(|(id, symbol)| Some((id, lexer.get_terminal_def(symbol)?)))
            .collect();
        in_order.sort_by_key(|(_, def)| matching_order(def));

        // Leaves out the end of the text, which is not a token.
        let mut tokens = vec![0; grammar.words];
        for (id, _) in &in_order {
            add_terminal(&mut tokens, *id);
        }

        let width = grammar.terminals.len();
        let mut actions = vec![Cell::Error; states.len() * width];
        let mut gotos = vec![NO_STATE; states.len() * non_terminals];
        let mut conflicts = FxHashMap::default();
        // Many states expect the same terminals.
        let mut expected_ids: FxHashMap<Vec<u64>, usize> = FxHashMap::default();
        let mut expected_in = Vec::with_capacity(states.len());
        let mut expected = Vec::new();
        let mut known = vec![0; grammar.words];
        let mut clashing = vec![0; grammar.words];
        for (index, state) in states.iter().enumerate() {
            let row = &mut actions[index * width..][..width];
            known.fill(0);
            clashing.fill(0);
            for &(symbol, target) in &state.next {
                match symbol {
                    SymbolId::Terminal(id) => {
                        row[id] = Cell::Shift(target as u32);
                        add_terminal(&mut known, id);
                    }
                    SymbolId::NonTerminal(id) => {
                        if let Some(column) = columns[id] {
                            gotos[index * non_terminals + column] = target as u32;
                        }
                    }
                }
            }
            for (action, terminals) in &state.finished {
                let cell = Cell::new(*action);
                for id in numbers_in(terminals) {
                    row[id] = cell;
                }
                for ((clashing, known), more) in clashing.iter_mut().zip(&known).zip(&**terminals) {
                    *clashing |= known & more;
                }
                add_terminals(&mut known, terminals);
            }
            for id in numbers_in(&clashing) {
                let choices = state.choices(frontend, grammar, id);
                row[id] = decide(rules, &choices, use_priorities);
                if row[id] == Cell::Conflict {
                    let conflict = Conflict {
                        actions: choices,
                        text: OnceLock::new(),
                    };
                    conflicts.insert((index, id), conflict);
                }
            }

            for (known, tokens) in known.iter_mut().zip(&tokens) {
                *known &= tokens;
            }
            let next = expected.len();
            let set = expected_ids.get(&known).copied().unwrap_or_else(|| {
                let terminals = in_order.iter().filter(|(id, _)| has_terminal(&known, *id));
                let terminals = terminals.map(|(id, def)| (*id, (*def).clone())).collect();
                expected.push(Expected::new(terminals));
                expected_ids.insert(known.clone(), next);
                next
            });
            expected_in.push(set);
        }

        let mut table = Self {
            terminals: grammar.terminals.clone(),
            actions,
            conflicts,
            gotos,
            non_terminals,
            origins,
            expected,
            expected_in,
        };
        table.drop_unreachable_conflicts();
        table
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

    /// Returns the number of states.
    pub(crate) fn states(&self) -> usize {
        self.expected_in.len()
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

    /// Returns the terminals to look for in `state`.
    pub(crate) fn expected_in(&self, state: usize) -> &Expected {
        &self.expected[self.expected_in[state]]
    }

    /// Returns all terminals that can be tokens, as if a state expected every one of them.
    pub(crate) fn expect_all(&self, lexer: &LexerConf) -> Expected {
        let mut terminals: Vec<(usize, Arc<TerminalDef>)> = self
            .terminals
            .iter()
            .enumerate()
            .filter_map(|(id, symbol)| Some((id, lexer.get_terminal_def(symbol)?.clone())))
            .collect();
        terminals.sort_by_key(|(_, def)| matching_order(def));
        Expected::new(terminals)
    }

    /// Returns the terminals to look for in `state`, in matching order. There are none if the
    /// state only waits for a rule that can never be completed.
    pub(crate) fn expected(&self, state: usize) -> &[(usize, Arc<TerminalDef>)] {
        &self.expected_in(state).terminals
    }

    /// Returns whether a terminal expected in `state` can start with `byte`, or match at the end of
    /// the text if it is `None`.
    pub(crate) fn expects(&self, state: usize, byte: Option<u8>) -> bool {
        self.expected_in(state).has(byte)
    }

    /// Returns the terminal expected in `state` that starts with `byte` if there is just one.
    pub(crate) fn only_expected(&self, state: usize, byte: u8) -> Option<OnlyTerminal<'_>> {
        self.expected_in(state).only(byte)
    }

    /// Like `expected`, but leaves out terminals that cannot match what comes next.
    pub(crate) fn expected_next<'a, 'b>(
        &'a self,
        state: usize,
        ahead: LookAhead<'b>,
    ) -> impl Iterator<Item = &'a (usize, Arc<TerminalDef>)> + use<'a, 'b> {
        self.expected_in(state).matching(ahead)
    }

    /// Returns all terminals, in the order of their numbers.
    pub(crate) fn terminals(&self) -> &[Arc<Symbol>] {
        &self.terminals
    }

    pub(crate) fn symbol(&self, terminal: usize) -> &Arc<Symbol> {
        &self.terminals[terminal]
    }

    /// Returns everything that is behind a `Cell::Conflict`, by state and terminal.
    pub(crate) fn conflicts(&self) -> &FxHashMap<(usize, usize), Conflict> {
        &self.conflicts
    }

    /// Returns what is behind a `Cell::Conflict`.
    pub(crate) fn conflict(&self, state: usize, terminal: usize) -> &Conflict {
        &self.conflicts[&(state, terminal)]
    }

    /// Returns the state and the terminal of the conflict to report for the grammar.
    pub(crate) fn first_conflict(&self) -> Option<(usize, usize)> {
        let conflicts = self.conflicts.keys().copied();
        conflicts.min_by_key(|(state, terminal)| (*state, self.symbol(*terminal).as_str()))
    }

    /// Returns the states that `state` leads to, each with the symbol before it.
    fn next_states(&self, state: usize) -> impl Iterator<Item = (SymbolId, usize)> {
        let width = self.terminals.len();
        let row = self.actions[state * width..][..width].iter().enumerate();
        let shifts = row.filter_map(move |(id, cell)| {
            let target = match cell {
                Cell::Shift(target) => *target as usize,
                Cell::Conflict => {
                    let mut actions = self.conflict(state, id).actions.iter();
                    actions.find_map(|action| match action {
                        ParseAction::Shift(target) => Some(*target),
                        _ => None,
                    })?
                }
                _ => return None,
            };
            Some((SymbolId::Terminal(id), target))
        });
        let gotos = &self.gotos[state * self.non_terminals..][..self.non_terminals];
        let gotos = gotos.iter().enumerate();
        let gotos = gotos.filter(|(_, target)| **target != NO_STATE);
        shifts.chain(gotos.map(|(id, target)| (SymbolId::NonTerminal(id), *target as usize)))
    }

    /// Forgets the conflicts in states that nothing leads to. Precedence can remove the only way
    /// to a state.
    fn drop_unreachable_conflicts(&mut self) {
        if self.conflicts.is_empty() {
            return;
        }
        let mut is_reached = vec![false; self.expected_in.len()];
        is_reached[0] = true;
        let mut pending = vec![0];
        while let Some(from) = pending.pop() {
            for (_, target) in self.next_states(from) {
                if !std::mem::replace(&mut is_reached[target], true) {
                    pending.push(target);
                }
            }
        }
        let width = self.terminals.len();
        let Self {
            actions, conflicts, ..
        } = self;
        conflicts.retain(|(state, terminal), _| {
            if !is_reached[*state] {
                actions[state * width + terminal] = Cell::Error;
            }
            is_reached[*state]
        });
    }

    /// Returns the fewest symbols that lead from the start to `state`, each with the state after it.
    pub(crate) fn path_to(&self, state: usize, rules: &[Arc<Rule>]) -> Vec<(Arc<Symbol>, usize)> {
        let mut names: Vec<Option<&Arc<Symbol>>> = vec![None; self.non_terminals];
        for (rule, origin) in rules.iter().zip(&self.origins) {
            names[*origin] = Some(&rule.origin);
        }
        // The state before each state that was reached, and the symbol between them.
        let mut reached: FxHashMap<usize, (usize, &Arc<Symbol>)> = FxHashMap::default();
        let mut pending = VecDeque::from([0]);
        while let Some(from) = pending.pop_front() {
            if from == state {
                break;
            }
            for (symbol, target) in self.next_states(from) {
                let symbol = match symbol {
                    SymbolId::Terminal(id) => Some(&self.terminals[id]),
                    SymbolId::NonTerminal(id) => names[id],
                };
                if let Some(symbol) = symbol
                    && target != 0
                    && !reached.contains_key(&target)
                {
                    reached.insert(target, (from, symbol));
                    pending.push_back(target);
                }
            }
        }
        let steps = std::iter::successors(reached.get(&state), |(from, _)| reached.get(from));
        let mut after = state;
        let mut path: Vec<_> = steps
            .map(|(from, symbol)| ((*symbol).clone(), std::mem::replace(&mut after, *from)))
            .collect();
        path.reverse();
        path
    }
}

/// Sorts terminals by priority, then literals before patterns, then definition order.
fn matching_order(def: &TerminalDef) -> (Reverse<isize>, (bool, bool, usize)) {
    (Reverse(def.priority), def.tie_break())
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

impl LrState {
    /// Returns all actions that are possible when `terminal` comes next.
    fn actions(&self, terminal: usize) -> Vec<ParseAction> {
        let is_next = |(symbol, _): &&(SymbolId, usize)| *symbol == SymbolId::Terminal(terminal);
        let shift = self.next.iter().find(is_next);
        let finished = self.finished.iter();
        let finished = finished.filter(|(_, terminals)| has_terminal(terminals, terminal));
        shift
            .map(|(_, target)| ParseAction::Shift(*target))
            .into_iter()
            .chain(finished.map(|(action, _)| *action))
            .collect()
    }

    /// Like `actions`, but leaves out those that `%left` and `%right` rule out.
    pub(crate) fn choices(
        &self,
        frontend: &GrammarRuntime,
        grammar: &LrGrammar,
        terminal: usize,
    ) -> Vec<ParseAction> {
        let mut choices = self.actions(terminal);
        let symbol = &grammar.terminals[terminal];
        apply_precedence(frontend.get_parser(), &grammar.rules, symbol, &mut choices);
        choices
    }
}

/// Settles the shift-reduce conflicts that `%left` and `%right` cover.
fn apply_precedence(
    grammar: &GrammarRules,
    rules: &[Arc<Rule>],
    terminal: &Arc<Symbol>,
    actions: &mut Vec<ParseAction>,
) {
    let is_shift = |action: &ParseAction| matches!(action, ParseAction::Shift(_));
    if !grammar.uses_precedence() || !actions.iter().any(is_shift) {
        return;
    }
    let mut shifts = true;
    actions.retain(|action| {
        let ParseAction::Reduce(rule) = action else {
            return true;
        };
        let prefers_reduce = grammar.prefers_reduce(&rules[*rule], terminal);
        shifts &= prefers_reduce != Some(true);
        prefers_reduce != Some(false)
    });
    if !shifts {
        actions.retain(|action| !is_shift(action));
    }
}

/// Picks the action to take. Priorities only settle a choice between reductions, and only if they
/// all differ. A helper that rules with different priorities share only wins or loses if that is
/// right for all of them. `%left` and `%right` have been applied already.
fn decide(rules: &[Arc<Rule>], actions: &[ParseAction], use_priorities: bool) -> Cell {
    if let [action] = actions {
        return Cell::new(*action);
    }
    if !use_priorities {
        return Cell::Conflict;
    }
    let mut choices = Vec::with_capacity(actions.len());
    for &action in actions {
        let rule = match action {
            ParseAction::Reduce(rule) => rule,
            ParseAction::Accepted => 0,
            ParseAction::Shift(_) => return Cell::Conflict,
        };
        choices.push((rules[rule].rule_option.priorities(), Cell::new(action)));
    }
    choices.sort_by_key(|(priorities, _)| *priorities);
    let mut pairs = choices.windows(2);
    if pairs.any(|pair| matches!(pair, [((_, below), _), ((above, _), _)] if below >= above)) {
        return Cell::Conflict;
    }
    choices.pop().map_or(Cell::Error, |(_, cell)| cell)
}

#[cfg(feature = "debug")]
impl LrTable {
    /// Prints the ACTION and GOTO tables for debug tracing.
    pub(crate) fn debug(&self, rules: &[Arc<Rule>]) {
        let width = self.terminals.len();
        let pad = |symbols: &mut dyn Iterator<Item = &Arc<Symbol>>| {
            symbols
                .map(|symbol| symbol.as_str().len())
                .max()
                .unwrap_or(0)
                + 2
        };

        println!("\nAction Table\n============");
        let pad_to = pad(&mut self.terminals.iter());
        for (index, cell) in self.actions.iter().enumerate() {
            let (state, terminal) = (index / width, index % width);
            let name = self.terminals[terminal].as_str();
            match cell {
                Cell::Error => {}
                Cell::Conflict => {
                    let actions = &self.conflict(state, terminal).actions;
                    println!("\t{state} | {name:pad_to$}-> {actions:?}");
                }
                _ => println!("\t{state} | {name:pad_to$}-> {cell:?}"),
            }
        }

        println!("\nGoto Table\n----------");
        let pad_to = pad(&mut rules.iter().map(|rule| &rule.origin));
        for (state, gotos) in self.gotos.chunks(self.non_terminals).enumerate() {
            for (id, next) in gotos
                .iter()
                .enumerate()
                .filter(|(_, next)| **next != NO_STATE)
            {
                let rule = self.origins.iter().position(|origin| *origin == id);
                let name = rule.map_or("", |rule| rules[rule].origin.as_str());
                println!("\t{state} | {name:pad_to$}-> {next}");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::load_grammar::load_grammar;

    #[test]
    fn expected_terminals_are_found_by_the_next_byte() {
        // Terminals that start with the same byte, with many bytes, or with any if they can be
        // empty. The keywords fill more than one word of bits.
        let keywords: Vec<String> = (0..70).map(|index| format!("\"k{index}\"")).collect();
        let grammar = format!(
            "start: \"+\" | \"+=\" | \"-\" | WORD | {}\nWORD: /[a-z]+/\n",
            keywords.join(" | ")
        );
        for grammar in [&grammar, "start: \"a\" | EMPTY\nEMPTY: /b*/\n"] {
            let frontend = load_grammar(grammar).unwrap();
            let lexer = frontend.get_lexer();
            let rules = frontend.get_parser().get_all_expansion();
            let terminals: Vec<_> = rules
                .iter()
                .flat_map(|rule| &rule.expansion)
                .filter_map(|symbol| lexer.get_terminal_def(symbol).cloned())
                .enumerate()
                .collect();
            assert!(terminals.len() > 1);

            let expected = Expected::new(terminals.clone());
            for byte in (0..=u8::MAX).map(Some).chain([None]) {
                let starting = terminals.iter().filter(|(_, def)| def.can_start_with(byte));
                let starting: Vec<usize> = starting.map(|(id, _)| *id).collect();
                assert_eq!(expected.has(byte), !starting.is_empty(), "{byte:?}");
                let Some(byte) = byte else { continue };
                let only = expected.only(byte).map(|only| match only {
                    OnlyTerminal::Byte(id) => (id, true),
                    OnlyTerminal::Other(id, _) => (id, false),
                });
                let single = (starting.len() == 1).then(|| starting[0]);
                let single = single.map(|id| (id, terminals[id].1.is_plain_byte()));
                assert_eq!(only, single, "{byte}");
            }
        }
    }
}
