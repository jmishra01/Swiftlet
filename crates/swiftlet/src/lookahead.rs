//! Matches simple lookaheads at the start or the end of a pattern, such as the one that keeps
//! keywords out of names in `(?!(if|else)\b)[a-z]+`, without a regex. Only `fancy_regex` knows
//! lookaheads, and it takes longer than the `regex` crate.

use crate::compiled::{Reader, Writer};
use regex_syntax::hir::{Class, Hir, HirKind, Look};

/// A pattern cut into its lookaheads and the part in between, which alone decides what a match
/// contains.
#[derive(Debug, PartialEq)]
pub(crate) struct Split<'p> {
    /// The flags that all parts need, as in `(?i:…)`.
    pub(crate) flags: &'p str,
    /// The text in the lookahead at the start, and whether it is negative.
    pub(crate) before: Option<(&'p str, bool)>,
    pub(crate) body: &'p str,
    /// The same for the lookahead at the end.
    pub(crate) after: Option<(&'p str, bool)>,
}

impl<'p> Split<'p> {
    /// Returns `None` if the pattern has no lookahead at its start or end, or if it may not mean
    /// the same once it is cut. The pattern must be valid, and not verbose.
    pub(crate) fn new(pattern: &'p str) -> Option<Self> {
        let bytes = pattern.as_bytes();
        // The groups that are not inside others.
        let mut groups = Vec::new();
        let mut open = Vec::new();
        let mut at = 0;
        while let Some(byte) = bytes.get(at) {
            match byte {
                b'\\' => at += 1,
                b'[' => at = Self::class_end(bytes, at)?,
                b'(' => open.push(at),
                b')' => {
                    let start = open.pop()?;
                    if open.is_empty() {
                        groups.push((start, at));
                    }
                }
                // A lookahead only belongs to the first or last choice.
                b'|' if open.is_empty() => return None,
                _ => {}
            }
            at += 1;
        }

        let lookahead = |(start, end): (usize, usize)| {
            let text = &pattern[start + 1..end];
            let negative = text.strip_prefix("?!").map(|text| (text, true));
            negative.or_else(|| text.strip_prefix("?=").map(|text| (text, false)))
        };
        // The grammar writes the flags of a terminal around the whole pattern.
        if let [(0, end)] = groups.as_slice()
            && *end + 1 == pattern.len()
            && let Some((flags, inner)) = pattern[1..*end].split_once(':')
            && let Some(flags) = flags.strip_prefix('?')
            && flags.bytes().all(|flag| b"imsu".contains(&flag))
        {
            let split = Self::new(inner)?;
            // Flags in flags are rare.
            return split.flags.is_empty().then_some(Self { flags, ..split });
        }
        // Flags such as `(?i)` also change what comes after them.
        let has_flags = groups.iter().any(|(start, end)| {
            let text = &pattern[start + 1..*end];
            text.starts_with('?') && !["?:", "?!", "?="].iter().any(|kind| text.starts_with(kind))
        });
        if has_flags {
            return None;
        }
        let first = groups.first().filter(|(start, _)| *start == 0);
        let before = first.and_then(|group| Some((lookahead(*group)?, group.1 + 1)));
        let start = before.map_or(0, |(_, end)| end);
        let last = groups.last();
        let last = last.filter(|(from, end)| *end + 1 == pattern.len() && *from >= start);
        let after = last.and_then(|group| Some((lookahead(*group)?, group.0)));
        if before.is_none() && after.is_none() {
            return None;
        }
        Some(Self {
            flags: "",
            before: before.map(|(lookahead, _)| lookahead),
            body: &pattern[start..after.map_or(pattern.len(), |(_, start)| start)],
            after: after.map(|(lookahead, _)| lookahead),
        })
    }

    /// Returns the offset of the `]` that ends the class starting at `at`.
    fn class_end(bytes: &[u8], mut at: usize) -> Option<usize> {
        let mut depth = 0;
        loop {
            match bytes.get(at)? {
                b'\\' => at += 1,
                b'[' => {
                    depth += 1;
                    if bytes.get(at + 1) == Some(&b'^') {
                        at += 1;
                    }
                    // A `]` that comes first is a member.
                    if bytes.get(at + 1) == Some(&b']') {
                        at += 1;
                    }
                }
                b']' if depth == 1 => return Some(at),
                b']' => depth -= 1,
                _ => {}
            }
            at += 1;
        }
    }
}

/// One step of a [`Lookahead`].
#[derive(Clone, Copy, Debug)]
enum Unit {
    /// A character from ASCII whose bit is set.
    Char {
        ascii: u128,
        /// Whether characters outside ASCII may fit too. Only the regex can tell.
        has_others: bool,
    },
    /// The `\b` at the end of a word, or at its start.
    WordBoundary,
}

impl Unit {
    fn of_ranges(ranges: impl Iterator<Item = (u32, u32)>) -> Self {
        let (mut ascii, mut has_others) = (0, false);
        for (start, end) in ranges {
            for code in start..=end.min(0x7F) {
                ascii |= 1 << code;
            }
            has_others |= end > 0x7F;
        }
        Self::Char { ascii, has_others }
    }
}

/// A lookahead that is a choice between short sequences of characters, such as keywords.
#[derive(Clone, Debug)]
pub(crate) struct Lookahead {
    is_negative: bool,
    /// Each starts with a character.
    choices: Vec<Vec<Unit>>,
    /// For each character of ASCII, the choices that can start with it.
    by_first: Vec<Vec<u16>>,
    /// Whether a choice may start with a character outside ASCII.
    has_others: bool,
}

impl Lookahead {
    /// Keeps patterns such as `[ab]?[ab]?[ab]?…` from growing without end.
    const MAX_CHOICES: usize = 2000;

    /// Returns `None` if the pattern in the lookahead is not simple enough.
    pub(crate) fn new(hir: &Hir, is_negative: bool) -> Option<Self> {
        let mut choices = vec![Vec::new()];
        Self::add(hir, &mut choices)?;
        Self::of_choices(choices, is_negative)
    }

    fn of_choices(choices: Vec<Vec<Unit>>, is_negative: bool) -> Option<Self> {
        let mut by_first = vec![Vec::new(); 0x80];
        let mut has_others = false;
        for (index, choice) in choices.iter().enumerate() {
            let Some(Unit::Char {
                ascii,
                has_others: others,
            }) = choice.first()
            else {
                return None;
            };
            has_others |= others;
            for (code, fitting) in by_first.iter_mut().enumerate() {
                if ascii & (1 << code) != 0 {
                    fitting.push(u16::try_from(index).ok()?);
                }
            }
        }
        Some(Self {
            is_negative,
            choices,
            by_first,
            has_others,
        })
    }

    /// Continues each of the `choices` with everything that `hir` can match.
    fn add(hir: &Hir, choices: &mut Vec<Vec<Unit>>) -> Option<()> {
        let mut push = |unit: Unit| choices.iter_mut().for_each(|choice| choice.push(unit));
        match hir.kind() {
            HirKind::Empty => {}
            HirKind::Literal(literal) => {
                for byte in literal.0.iter() {
                    if !byte.is_ascii() {
                        return None;
                    }
                    push(Unit::of_ranges(std::iter::once((
                        u32::from(*byte),
                        u32::from(*byte),
                    ))));
                }
            }
            HirKind::Class(Class::Unicode(class)) => {
                push(Unit::of_ranges(class.iter().map(|range| {
                    (u32::from(range.start()), u32::from(range.end()))
                })))
            }
            HirKind::Class(Class::Bytes(class)) => {
                push(Unit::of_ranges(class.iter().map(|range| {
                    (u32::from(range.start()), u32::from(range.end()))
                })))
            }
            HirKind::Look(Look::WordUnicode | Look::WordAscii) => push(Unit::WordBoundary),
            HirKind::Capture(capture) => Self::add(&capture.sub, choices)?,
            HirKind::Concat(hirs) => {
                for hir in hirs {
                    Self::add(hir, choices)?;
                }
            }
            HirKind::Alternation(hirs) => {
                let mut all = Vec::new();
                for hir in hirs {
                    let mut with = choices.clone();
                    Self::add(hir, &mut with)?;
                    all.append(&mut with);
                    if all.len() > Self::MAX_CHOICES {
                        return None;
                    }
                }
                *choices = all;
            }
            HirKind::Repetition(repetition) if (repetition.min, repetition.max) == (0, Some(1)) => {
                let mut with = choices.clone();
                Self::add(&repetition.sub, &mut with)?;
                choices.append(&mut with);
            }
            HirKind::Repetition(_) | HirKind::Look(_) => return None,
        }
        (choices.len() <= Self::MAX_CHOICES).then_some(())
    }

    /// Returns whether the lookahead lets a match go on at `at`, or `None` if only the regex can
    /// tell.
    pub(crate) fn allows(&self, text: &[u8], at: usize) -> Option<bool> {
        let is_found = match text.get(at) {
            None => false,
            Some(first) => match self.by_first.get(usize::from(*first)) {
                Some(fitting) => self.find(fitting, text, at)?,
                None if self.has_others => return None,
                None => false,
            },
        };
        Some(is_found != self.is_negative)
    }

    fn find(&self, fitting: &[u16], text: &[u8], start: usize) -> Option<bool> {
        let is_word = |byte: u8| byte.is_ascii_alphanumeric() || byte == b'_';
        'choices: for index in fitting {
            let mut at = start + 1;
            for unit in &self.choices[usize::from(*index)][1..] {
                let next = text.get(at).copied();
                let is_ascii = next.is_none_or(|byte| byte.is_ascii());
                match unit {
                    Unit::Char { ascii, .. } if is_ascii => {
                        if next.is_none_or(|byte| ascii & (1 << byte) == 0) {
                            continue 'choices;
                        }
                        at += 1;
                    }
                    Unit::Char {
                        has_others: false, ..
                    } => continue 'choices,
                    // All characters before this one are from ASCII.
                    Unit::WordBoundary if is_ascii => {
                        if is_word(text[at - 1]) == next.is_some_and(is_word) {
                            continue 'choices;
                        }
                    }
                    _ => return None,
                }
            }
            return Some(true);
        }
        Some(false)
    }

    pub(crate) fn write(&self, writer: &mut Writer) {
        writer.flag(self.is_negative);
        writer.list(self.choices.iter(), |writer, choice| {
            writer.list(choice.iter(), |writer, unit| match unit {
                Unit::Char { ascii, has_others } => {
                    writer.flag(true);
                    writer.number(*ascii as u64);
                    writer.number((*ascii >> 64) as u64);
                    writer.flag(*has_others);
                }
                Unit::WordBoundary => writer.flag(false),
            });
        });
    }

    pub(crate) fn read(reader: &mut Reader) -> Option<Self> {
        let is_negative = reader.flag()?;
        let choices = reader.list(|reader| {
            reader.list(|reader| {
                if !reader.flag()? {
                    return Some(Unit::WordBoundary);
                }
                Some(Unit::Char {
                    ascii: u128::from(reader.number()?) | u128::from(reader.number()?) << 64,
                    has_others: reader.flag()?,
                })
            })
        })?;
        Self::of_choices(choices, is_negative)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn patterns_are_only_cut_where_that_keeps_their_meaning() {
        let split = |before, body, after| {
            Some(Split {
                flags: "",
                before,
                body,
                after,
            })
        };
        for (pattern, expected) in [
            (
                r"(?!if\b)[a-z]+",
                split(Some((r"if\b", true)), "[a-z]+", None),
            ),
            ("a+(?=[(])", split(None, "a+", Some(("[(]", false)))),
            (
                "(?!a)(b)(?!c)",
                split(Some(("a", true)), "(b)", Some(("c", true))),
            ),
            (
                "(?!(a|b)c)(?:d|e)",
                split(Some(("(a|b)c", true)), "(?:d|e)", None),
            ),
            (
                r"(?![)\]])[](?!]",
                split(Some((r"[)\]]", true)), "[](?!]", None),
            ),
            ("(?!a)", split(Some(("a", true)), "", None)),
            ("[a-z]+", None),
            (r"\(?!a\)", None),
            ("(?!a)b|c", None),
            ("a|b(?!c)", None),
            ("a(?i)b(?!c)", None),
            ("(?<!a)b(?!c)", None),
            ("(a(?!b))+", None),
            ("a(?!b)c", None),
        ] {
            assert_eq!(Split::new(pattern), expected, "{pattern}");
        }
        for pattern in ["(?i:(?!a)b)", "(?im:a(?=:))"] {
            let split = Split::new(pattern).unwrap();
            assert!(split.flags.starts_with('i'), "{pattern}");
        }
        for pattern in [
            "(?x:(?!a)b)",
            "(?-i:(?!a)b)",
            "(?i:(?s:(?!a)b))",
            "(?i:(?!a)b)c",
        ] {
            assert_eq!(Split::new(pattern), None, "{pattern}");
        }
    }

    #[test]
    fn lookaheads_know_what_they_can_decide() {
        for (pattern, text, expected) in [
            (r"(if|else)\b", "if", Some(true)),
            (r"(if|else)\b", "else(", Some(true)),
            (r"(if|else)\b", "iff", Some(false)),
            (r"(if|else)\b", "els", Some(false)),
            (r"(if|else)\b", "é", Some(false)),
            (r"(if|else)\b", "ifé", None),
            (r"ifs?\b", "ifs ", Some(true)),
            ("(?i)as", "aS", Some(true)),
            // The long s is a lower case S too.
            ("(?i)as", "aſ", None),
            (r"\w", "é", None),
            ("[a-z]", "", Some(false)),
        ] {
            let hir = regex_syntax::parse(pattern).unwrap();
            let lookahead = Lookahead::new(&hir, false).unwrap();
            assert_eq!(
                lookahead.allows(text.as_bytes(), 0),
                expected,
                "{pattern} {text}"
            );
        }
        for pattern in [
            "a*",
            "a?",
            r"\bif",
            "é",
            "(?m)a$",
            "[ab]?".repeat(20).as_str(),
        ] {
            let hir = regex_syntax::parse(pattern).unwrap();
            assert!(Lookahead::new(&hir, true).is_none(), "{pattern}");
        }
    }
}
