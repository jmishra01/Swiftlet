//! Turns the patterns of several terminals into one state machine that finds the best match.

use regex_automata::hybrid::LazyStateID;
use regex_automata::hybrid::dfa::{Cache, DFA};
use regex_automata::nfa::thompson::{self, WhichCaptures};
use regex_automata::util::syntax;
use regex_automata::{Anchored, Input};
use std::collections::HashMap;
use swiftlet::compiled::{Pattern, Terminal};

/// Machines with more states before they are simplified are given up.
const MAX_STATES: usize = 4_000;
/// Bytes for the states of one regex. If they do not suffice, the regex is given up.
const CACHE_SIZE: usize = 1 << 24;

/// Number of ASCII characters.
pub(crate) const ASCII: usize = 128;

/// What a state does with a character outside ASCII.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(crate) enum Other {
    /// No match can contain it here.
    Stop,
    /// All of them lead to this state.
    To(usize),
    /// It depends on the character.
    Unclear,
}

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub(crate) struct State {
    /// Number of the terminal that matches the text so far. It is better than any before it.
    pub(crate) accepts: Option<usize>,
    /// The next state for each ASCII character.
    pub(crate) next: Vec<Option<usize>>,
    pub(crate) other: Other,
}

impl State {
    /// Returns whether nothing can follow.
    pub(crate) fn is_final(&self) -> bool {
        self.other == Other::Stop && self.next.iter().all(Option::is_none)
    }
}

/// A state machine whose first state is the start.
#[derive(Debug)]
pub(crate) struct Machine {
    pub(crate) states: Vec<State>,
}

/// The regexes that can still match, by index, with the state that each is in.
type Key = Vec<(usize, LazyStateID)>;

struct Regex {
    dfa: DFA,
    cache: Cache,
    number: usize,
    priority: isize,
}

impl Regex {
    fn new(terminal: &Terminal) -> Option<Self> {
        let (source, flags) = match &terminal.pattern {
            Pattern::Text(text) => (regex_syntax_escape(text), syntax::Config::new()),
            Pattern::Regex {
                source,
                ignore_case,
                multi_line,
                dot_matches_new_line,
                unicode,
                verbose,
            } => {
                let flags = syntax::Config::new()
                    .case_insensitive(*ignore_case)
                    .multi_line(*multi_line)
                    .dot_matches_new_line(*dot_matches_new_line)
                    .unicode(*unicode)
                    .ignore_whitespace(*verbose);
                (source.to_string(), flags)
            }
        };
        // Fails for syntax that only `fancy_regex` knows, such as look-around.
        let dfa = DFA::builder()
            .configure(
                DFA::config()
                    .cache_capacity(CACHE_SIZE)
                    .skip_cache_capacity_check(true),
            )
            .thompson(thompson::Config::new().which_captures(WhichCaptures::None))
            .syntax(flags)
            .build(&source)
            .ok()?;
        Some(Self {
            cache: dfa.create_cache(),
            dfa,
            number: terminal.number,
            priority: terminal.priority,
        })
    }
}

/// Escapes a text for use as a regex.
fn regex_syntax_escape(text: &str) -> String {
    let mut escaped = String::new();
    for ch in text.chars() {
        if ch.is_ascii_punctuation() {
            escaped.push('\\');
        }
        escaped.push(ch);
    }
    escaped
}

/// Runs several regexes side by side.
struct Regexes(Vec<Regex>);

impl Regexes {
    fn start(&mut self) -> Option<Key> {
        let input = Input::new("").anchored(Anchored::Yes);
        let states = self.0.iter_mut().enumerate().map(|(index, regex)| {
            let state = regex.dfa.start_state_forward(&mut regex.cache, &input);
            Some((index, state.ok()?))
        });
        states.collect()
    }

    /// Reads a byte, or the end of the text if it is `None`. Returns the best regex that matches
    /// the text before it, and the regexes that can match more.
    ///
    /// The outer `None` means that this cannot be told.
    fn step(&mut self, key: &Key, byte: Option<u8>) -> Option<(Option<usize>, Key)> {
        let mut accepts = None;
        let mut next = Vec::with_capacity(key.len());
        for &(index, state) in key {
            let Regex { dfa, cache, .. } = &mut self.0[index];
            // The regexes report a match one byte late.
            let state = match byte {
                Some(byte) => dfa.next_state(cache, state, byte),
                None => dfa.next_eoi_state(cache, state),
            };
            let state = state.ok()?;
            if state.is_quit() || cache.clear_count() > 0 {
                return None;
            }
            if state.is_match() && accepts.is_none() {
                accepts = Some(index);
            }
            if !state.is_dead() {
                next.push((index, state));
            }
        }
        if let Some(best) = accepts {
            // They are sorted by priority. A longer match does not make up for a lower one.
            let priority = self.0[best].priority;
            next.retain(|(index, _)| self.0[*index].priority >= priority);
        }
        Some((accepts, next))
    }
}

/// The rest of a character that starts with some byte: the ranges of the bytes to come.
fn continuations(first: u8) -> Option<Bytes> {
    const ANY: (u8, u8) = (0x80, 0xBF);
    Some(match first {
        0xC2..=0xDF => vec![ANY],
        0xE0 => vec![(0xA0, 0xBF), ANY],
        0xED => vec![(0x80, 0x9F), ANY],
        0xE1..=0xEF => vec![ANY, ANY],
        0xF0 => vec![(0x90, 0xBF), ANY, ANY],
        0xF1..=0xF3 => vec![ANY, ANY, ANY],
        0xF4 => vec![(0x80, 0x8F), ANY, ANY],
        _ => return None,
    })
}

/// The ranges of some bytes that follow each other.
type Bytes = Vec<(u8, u8)>;

struct Builder {
    regexes: Regexes,
    /// Where each part of a character leads, `None` if that depends on the rest of it.
    characters: HashMap<(Key, Bytes), Option<Key>>,
}

impl Builder {
    /// Returns the state after a character whose remaining bytes are in `rest`, if it is the same
    /// for all of them.
    fn after_character(&mut self, key: Key, rest: &[(u8, u8)]) -> Option<Key> {
        let Some(((first, last), rest)) = rest.split_first() else {
            return Some(key);
        };
        if key.is_empty() {
            return Some(key);
        }
        let known = (key, [&[(*first, *last)], rest].concat());
        if let Some(result) = self.characters.get(&known) {
            return result.clone();
        }
        let mut result = None;
        for byte in *first..=*last {
            // No match ends within a character.
            let next = match self.regexes.step(&known.0, Some(byte)) {
                Some((None, next)) => self.after_character(next, rest),
                _ => None,
            };
            if next.is_none() || (result.is_some() && result != next) {
                result = None;
                break;
            }
            result = next;
        }
        self.characters.insert(known, result.clone());
        result
    }

    /// Returns what the regexes accept in the state `key`, and the states that follow: one for each
    /// ASCII character, and that for all others unless it depends on the character.
    #[allow(clippy::type_complexity)]
    fn explore(&mut self, key: &Key) -> Option<(Option<usize>, Vec<Key>, Option<Key>)> {
        let (accepts, _) = self.regexes.step(key, None)?;
        let mut next = Vec::with_capacity(ASCII);
        for byte in 0..ASCII as u8 {
            let (accepted, after) = self.regexes.step(key, Some(byte))?;
            // Look-ahead such as `$` makes a match depend on what follows.
            if accepted != accepts {
                return None;
            }
            next.push(after);
        }
        let mut other: Option<Key> = None;
        for first in 0x80..=u8::MAX {
            let Some(rest) = continuations(first) else {
                continue;
            };
            let (accepted, after) = self.regexes.step(key, Some(first))?;
            if accepted != accepts {
                return None;
            }
            let after = self.after_character(after, &rest);
            if after.is_none() || (other.is_some() && other != after) {
                return Some((accepts, next, None));
            }
            other = after;
        }
        Some((accepts, next, other))
    }
}

impl Machine {
    /// Creates the machine for `terminals`, which must be sorted by priority, highest first.
    ///
    /// Returns `None` if that is not possible, or if a terminal can match nothing.
    pub(crate) fn new(terminals: &[Terminal]) -> Option<Self> {
        let regexes = terminals.iter().map(Regex::new).collect::<Option<_>>()?;
        let mut builder = Builder {
            regexes: Regexes(regexes),
            characters: HashMap::new(),
        };
        let mut numbers: HashMap<Key, usize> = HashMap::new();
        let mut keys = vec![builder.regexes.start()?];
        numbers.insert(keys[0].clone(), 0);
        let mut states: Vec<State> = Vec::new();
        while let Some(key) = keys.get(states.len()).cloned() {
            if keys.len() > MAX_STATES {
                return None;
            }
            let (accepts, next, other) = builder.explore(&key)?;
            let mut number = |key: Key| {
                (!key.is_empty()).then(|| {
                    *numbers.entry(key).or_insert_with_key(|key| {
                        keys.push(key.clone());
                        keys.len() - 1
                    })
                })
            };
            states.push(State {
                accepts: accepts.map(|index| builder.regexes.0[index].number),
                next: next.into_iter().map(&mut number).collect(),
                other: match other.map(&mut number) {
                    Some(Some(state)) => Other::To(state),
                    Some(None) => Other::Stop,
                    None => Other::Unclear,
                },
            });
        }
        if states[0].accepts.is_some() {
            return None;
        }
        let mut machine = Self { states };
        machine.remove_dead_ends();
        machine.merge_equal_states();
        Some(machine)
    }

    /// Removes transitions that cannot lead to a match.
    fn remove_dead_ends(&mut self) {
        let mut is_useful = vec![false; self.states.len()];
        loop {
            let before = is_useful.clone();
            for (index, state) in self.states.iter().enumerate().rev() {
                is_useful[index] |= state.accepts.is_some()
                    || state.other == Other::Unclear
                    || matches!(state.other, Other::To(next) if is_useful[next])
                    || state.next.iter().flatten().any(|next| is_useful[*next]);
            }
            if is_useful == before {
                break;
            }
        }
        for state in &mut self.states {
            for next in &mut state.next {
                *next = next.filter(|next| is_useful[*next]);
            }
            if matches!(state.other, Other::To(next) if !is_useful[next]) {
                state.other = Other::Stop;
            }
        }
    }

    /// Merges states that behave the same, and drops those that are not used.
    fn merge_equal_states(&mut self) {
        // Starts with one group, and splits groups until all their states agree.
        let mut group_of = vec![0; self.states.len()];
        let mut count = 1;
        loop {
            let mut groups: HashMap<State, usize> = HashMap::new();
            // The first state comes first, and so stays the start.
            let next: Vec<usize> = (0..self.states.len())
                .map(|index| {
                    let known = groups.len();
                    // Groups are only ever split, since this tells the old ones apart as well.
                    let mut state = self.grouped(index, &group_of);
                    state.next.push(Some(group_of[index]));
                    *groups.entry(state).or_insert(known)
                })
                .collect();
            group_of = next;
            if groups.len() == count {
                break;
            }
            count = groups.len();
        }
        let mut merged: Vec<Option<State>> = vec![None; count];
        for index in 0..self.states.len() {
            let state = self.grouped(index, &group_of);
            merged[group_of[index]].get_or_insert(state);
        }
        let merged: Vec<State> = merged.into_iter().flatten().collect();

        let mut numbers = HashMap::from([(0, 0)]);
        let mut order = vec![0];
        let mut states = Vec::new();
        while let Some(&index) = order.get(states.len()) {
            let mut state: State = merged[index].clone();
            let mut number = |next: usize| {
                *numbers.entry(next).or_insert_with(|| {
                    order.push(next);
                    order.len() - 1
                })
            };
            for next in state.next.iter_mut().flatten() {
                *next = number(*next);
            }
            if let Other::To(next) = &mut state.other {
                *next = number(*next);
            }
            states.push(state);
        }
        self.states = states;
    }

    /// Returns a state with groups in place of states.
    fn grouped(&self, index: usize, group_of: &[usize]) -> State {
        let State {
            accepts,
            next,
            other,
        } = &self.states[index];
        State {
            accepts: *accepts,
            next: next.iter().map(|next| next.map(|n| group_of[n])).collect(),
            other: match other {
                Other::To(next) => Other::To(group_of[*next]),
                other => *other,
            },
        }
    }

    /// Returns whether some character can start a match in both machines.
    pub(crate) fn overlaps(&self, other: &Self) -> bool {
        let (a, b) = (&self.states[0], &other.states[0]);
        let is_shared = |(a, b): (&Option<usize>, &Option<usize>)| a.is_some() && b.is_some();
        a.next.iter().zip(&b.next).any(is_shared)
            || (a.other != Other::Stop && b.other != Other::Stop)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Does what the generated code does.
    fn run(machine: &Machine, text: &str) -> Result<Option<(usize, usize)>, ()> {
        let (mut state, mut found) = (0, None);
        for (at, ch) in text.char_indices().chain([(text.len(), '\0')]) {
            if let Some(terminal) = machine.states[state].accepts {
                found = Some((terminal, at));
            }
            let next = if at == text.len() {
                None
            } else if ch.is_ascii() {
                machine.states[state].next[ch as usize]
            } else {
                match machine.states[state].other {
                    Other::Stop => None,
                    Other::To(next) => Some(next),
                    Other::Unclear => return Err(()),
                }
            };
            match next {
                Some(next) => state = next,
                None => break,
            }
        }
        Ok(found)
    }

    fn terminal(number: usize, priority: isize, source: &str) -> Terminal<'_> {
        Terminal {
            number,
            priority,
            pattern: Pattern::Regex {
                source,
                ignore_case: false,
                multi_line: false,
                dot_matches_new_line: false,
                unicode: true,
                verbose: false,
            },
            reserved: Vec::new(),
        }
    }

    const PATTERNS: [&str; 24] = [
        "a",
        "ab",
        "aab",
        "a+",
        "a*b",
        "(a|ab)(b|1)?",
        "(ab|a)(b|1)?",
        "a+?b?",
        "[a-b]+",
        r"\d+",
        r"\d+(\.\d+)?",
        r"\w+",
        r"\w",
        "[^a]",
        "[^a1]+",
        "é",
        "é+a",
        "[é-ü]",
        ".",
        ".+b",
        "(?i)AB",
        r"(?:a|\.)+1",
        "[^b]*b",
        "東a?",
    ];

    fn texts() -> Vec<String> {
        let mut texts = vec![String::new()];
        let mut from = 0;
        for _ in 0..5 {
            let to = texts.len();
            for index in from..to {
                for ch in ['a', 'b', '1', '.', 'é', '東'] {
                    texts.push(format!("{}{ch}", texts[index]));
                }
            }
            from = to;
        }
        texts
    }

    /// Compares machines with regexes that are tried one by one.
    #[test]
    fn machines_find_the_best_match() {
        let regexes =
            PATTERNS.map(|pattern| fancy_regex::Regex::new(&format!("^(?:{pattern})")).unwrap());
        let texts = texts();
        let ends = regexes.map(|regex| {
            let ends = texts
                .iter()
                .map(|text| regex.find(text).unwrap().map(|m| m.end()));
            ends.collect::<Vec<_>>()
        });
        let mut seed = 1u64;
        let mut random = |limit: u64| {
            seed = seed
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            ((seed >> 33) % limit) as usize
        };
        let (mut clear, mut total) = (0, 0);
        for round in 0..250 {
            // Every pattern alone, then random sets.
            let mut chosen: Vec<(usize, isize)> = if round < PATTERNS.len() {
                vec![(round, 0)]
            } else {
                (0..2 + random(4))
                    .map(|_| (random(PATTERNS.len() as u64), [0, 0, 0, 1][random(4)]))
                    .collect()
            };
            chosen.sort_by_key(|(_, priority)| -priority);
            let sources: Vec<String> = chosen
                .iter()
                .map(|(index, _)| format!("^(?:{})", PATTERNS[*index]))
                .collect();
            let terminals: Vec<Terminal> = chosen
                .iter()
                .zip(&sources)
                .enumerate()
                .map(|(number, ((_, priority), source))| terminal(number, *priority, source))
                .collect();
            let machine = Machine::new(&terminals).unwrap();
            for (at, text) in texts.iter().enumerate() {
                let mut best: Option<(usize, usize)> = None;
                for (number, (index, priority)) in chosen.iter().enumerate() {
                    if let Some(end) = ends[*index][at]
                        && best.is_none_or(|(other, length)| {
                            (*priority, end) > (chosen[other].1, length)
                        })
                    {
                        best = Some((number, end));
                    }
                }
                total += 1;
                if let Ok(found) = run(&machine, text) {
                    assert_eq!(found, best, "{text:?} {chosen:?} {sources:?}");
                    clear += 1;
                }
            }
        }
        // Some patterns treat characters outside ASCII differently, such as `\d`.
        assert!(clear * 2 > total, "{clear} of {total}");
    }

    #[test]
    fn unsuitable_patterns_are_refused() {
        for source in ["a*", "a(?=b)", "a$", r"a\b", "(?m)a$"] {
            assert!(
                Machine::new(&[terminal(0, 0, source)]).is_none(),
                "{source}"
            );
        }
    }

    #[test]
    fn machines_are_small() {
        let states = |source| {
            Machine::new(&[terminal(0, 0, source)])
                .unwrap()
                .states
                .len()
        };
        assert_eq!(states("[a-z]+"), 2);
        assert_eq!(states("aaa|baa"), 4);
        assert_eq!(states(r#""([^"\\]|\\.)*""#), 4);
        assert_eq!(states(r"\d+"), 2);
    }
}
