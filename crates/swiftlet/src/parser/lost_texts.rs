//! Finds out whether a rule priority would make CLR or LALR reject valid texts.
//!
//! If several rules can be finished at the same place, a priority chooses one of them for good. That
//! is right if the other rules fit the same texts, and wrong if a later token needs another rule.
//! This only matters for the hint in the message for a conflict.

use crate::grammar::Rule;
use crate::parser::lr::ParseAction;
use crate::parser::lr_grammar::END;
use crate::parser::lr_table::{Cell, LrTable};
use indexmap::IndexSet;
use rustc_hash::FxHashSet;
use std::collections::{BTreeSet, VecDeque};
use std::sync::Arc;

/// How many actions to try for one hint. That takes some milliseconds.
const MAX_STEPS: usize = 20_000;

/// What happens if one rule is always preferred.
#[derive(Debug, Eq, PartialEq)]
pub(crate) enum Preference {
    /// No text was found that gets lost.
    Fine,
    /// It took too long to tell.
    Unknown,
    /// Texts that go on with these terminals after the rule get lost. The last one can be the end.
    Loses(Vec<usize>),
}

/// Parser stacks that share their entries: the stack below, and the state on top.
struct Stacks(IndexSet<(usize, usize)>);

/// Different stacks for the same text.
type Choices = BTreeSet<usize>;

/// The stack of a text that was accepted.
const ACCEPTED: usize = usize::MAX;

/// A search has taken too many steps.
struct TooLong;

pub(crate) struct LostTexts<'p> {
    table: &'p LrTable,
    rules: &'p [Arc<Rule>],
    stacks: Stacks,
    steps: usize,
}

impl<'p> LostTexts<'p> {
    pub(crate) fn new(table: &'p LrTable, rules: &'p [Arc<Rule>]) -> Self {
        Self {
            table,
            rules,
            stacks: Stacks(IndexSet::from_iter([(0, 0)])),
            steps: 0,
        }
    }

    /// Returns what happens if the rule `preferred` always wins the conflict in the last state of
    /// `path` when `terminal` comes next. `path` has the states after the initial one.
    pub(crate) fn prefer(
        &mut self,
        path: impl IntoIterator<Item = usize>,
        terminal: usize,
        preferred: usize,
    ) -> Preference {
        let (stack, state) = path.into_iter().fold((0, 0), |(stack, _), state| {
            (self.stacks.0.insert_full((stack, state)).0, state)
        });
        let actions = &self.table.conflict(state, terminal).actions;
        let result = self.compare(stack, terminal, actions, preferred);
        result.unwrap_or(Preference::Unknown)
    }

    fn compare(
        &mut self,
        stack: usize,
        terminal: usize,
        actions: &[ParseAction],
        preferred: usize,
    ) -> Result<Preference, TooLong> {
        let (mut kept, mut others) = (Choices::new(), Choices::new());
        for &action in actions {
            let ParseAction::Reduce(rule) = action else {
                continue;
            };
            let Some(reduced) = self.reduce(stack, rule) else {
                continue;
            };
            let next = self.advance(&Choices::from([reduced]), terminal)?;
            if rule == preferred {
                &mut kept
            } else {
                &mut others
            }
            .extend(next);
        }
        // With LALR, the terminal may not fit here after all. `SplitConflicts` tells about that.
        if kept.is_empty() {
            return Ok(Preference::Fine);
        }

        // Goes through the texts that only parse with another rule so far, the shortest first.
        let mut known = FxHashSet::default();
        let mut pending = VecDeque::from([(kept, others, vec![terminal])]);
        while let Some((kept, others, text)) = pending.pop_front() {
            if others.is_subset(&kept) || !known.insert((kept.clone(), others.clone())) {
                continue;
            }
            if text.last() == Some(&END) {
                continue;
            }
            let mut terminals = BTreeSet::from([END]);
            for stack in &others {
                let expected = self.table.expected(self.stacks.0[*stack].1);
                terminals.extend(expected.iter().map(|(terminal, _)| *terminal));
            }
            for terminal in terminals {
                let others = self.advance(&others, terminal)?;
                if others.is_empty() {
                    continue;
                }
                let kept = self.advance(&kept, terminal)?;
                let mut text = text.clone();
                text.push(terminal);
                if kept.is_empty() {
                    return Ok(Preference::Loses(text));
                }
                pending.push_back((kept, others, text));
            }
        }
        Ok(Preference::Fine)
    }

    fn reduce(&mut self, stack: usize, rule: usize) -> Option<usize> {
        let count = self.rules[rule].expansion.len();
        let below = (0..count).fold(stack, |stack, _| self.stacks.0[stack].0);
        let state = self.table.goto(self.stacks.0[below].1, rule)?;
        Some(self.stacks.0.insert_full((below, state)).0)
    }

    /// Returns the stacks after `terminal`, following all actions of a conflict.
    fn advance(&mut self, stacks: &Choices, terminal: usize) -> Result<Choices, TooLong> {
        let mut next = Choices::new();
        let mut seen = stacks.clone();
        let mut pending: Vec<usize> = stacks.iter().copied().collect();
        while let Some(stack) = pending.pop() {
            let state = self.stacks.0[stack].1;
            let single;
            let actions = match self.table.action(state, terminal) {
                Cell::Error => continue,
                Cell::Conflict => self.table.conflict(state, terminal).actions.as_slice(),
                Cell::Shift(state) => {
                    single = [ParseAction::Shift(state as usize)];
                    &single
                }
                Cell::Reduce(rule) => {
                    single = [ParseAction::Reduce(rule as usize)];
                    &single
                }
                Cell::Accept => &[ParseAction::Accepted],
            };
            for &action in actions {
                self.steps += 1;
                if self.steps > MAX_STEPS {
                    return Err(TooLong);
                }
                match action {
                    ParseAction::Shift(state) => {
                        next.insert(self.stacks.0.insert_full((stack, state)).0);
                    }
                    ParseAction::Accepted => {
                        next.insert(ACCEPTED);
                    }
                    ParseAction::Reduce(rule) => {
                        if let Some(reduced) = self.reduce(stack, rule)
                            && seen.insert(reduced)
                        {
                            pending.push(reduced);
                        }
                    }
                }
            }
        }
        Ok(next)
    }
}
