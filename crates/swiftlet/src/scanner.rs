//! Matches simple patterns, such as `\d+` or `"[^"]*"`, with loops over bytes. Tokens tend to be
//! short, so that starting a regex search often costs more than the search itself.

use crate::compiled::{Reader, Writer};
use regex_syntax::hir::{Class, Hir, HirKind, Look};

/// Outcome of looking for a pattern at the start of a text.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Scan {
    /// The pattern matches this many bytes.
    Match(usize),
    NoMatch,
    /// Only the regex can tell.
    Unknown,
}

/// What a byte means for a [`CharClass`].
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Member {
    No,
    Yes,
    /// The byte starts a character outside ASCII, and only some of those belong to the class.
    Unknown,
}

/// A set of characters, looked up by their first byte.
#[derive(Clone, Debug)]
struct CharClass(Box<[Member; 256]>);

impl CharClass {
    fn new(ranges: impl Iterator<Item = (u32, u32)>) -> Self {
        let mut members = Box::new([Member::No; 256]);
        let mut others = Member::No;
        for (start, end) in ranges {
            for code in start..=end.min(0x7F) {
                members[code as usize] = Member::Yes;
            }
            if end > 0x7F {
                let has_all = start <= 0x80 && end == u32::from(char::MAX);
                others = if has_all {
                    Member::Yes
                } else {
                    Member::Unknown
                };
            }
        }
        members[0x80..].fill(others);
        Self(members)
    }

    fn of_byte(byte: u8) -> Option<Self> {
        let code = u32::from(byte);
        byte.is_ascii()
            .then(|| Self::new(std::iter::once((code, code))))
    }

    fn of_class(class: &Class) -> Option<Self> {
        match class {
            Class::Unicode(class) => {
                Some(Self::new(class.iter().map(|range| {
                    (u32::from(range.start()), u32::from(range.end()))
                })))
            }
            Class::Bytes(class) if class.is_ascii() => {
                Some(Self::new(class.iter().map(|range| {
                    (u32::from(range.start()), u32::from(range.end()))
                })))
            }
            Class::Bytes(_) => None,
        }
    }

    /// Writes which bytes are members. All bytes outside ASCII mean the same.
    fn write(&self, writer: &mut Writer) {
        for bytes in self.0[..0x80].chunks(64) {
            let bits = bytes.iter().rev().fold(0, |bits, member| {
                bits << 1 | u64::from(*member == Member::Yes)
            });
            writer.number(bits);
        }
        writer.number(match self.0[0x80] {
            Member::No => 0,
            Member::Yes => 1,
            Member::Unknown => 2,
        });
    }

    fn read(reader: &mut Reader) -> Option<Self> {
        let mut members = Box::new([Member::No; 256]);
        for bytes in members[..0x80].chunks_mut(64) {
            let bits = reader.number()?;
            for (index, member) in bytes.iter_mut().enumerate() {
                if bits & (1 << index) != 0 {
                    *member = Member::Yes;
                }
            }
        }
        members[0x80..].fill(match reader.number()? {
            0 => Member::No,
            1 => Member::Yes,
            2 => Member::Unknown,
            _ => return None,
        });
        Some(Self(members))
    }

    /// Returns the only character of the class if it is a single one from ASCII.
    fn as_byte(&self) -> Option<u8> {
        let mut members = (0..=u8::MAX).filter(|byte| self.get(*byte) != Member::No);
        let byte = members.next()?;
        (byte.is_ascii() && members.next().is_none()).then_some(byte)
    }

    fn get(&self, byte: u8) -> Member {
        self.0[usize::from(byte)]
    }

    /// Returns whether no character can belong to both classes.
    fn is_disjoint(&self, other: &Self) -> bool {
        self.0
            .iter()
            .zip(other.0.iter())
            .all(|(a, b)| *a == Member::No || *b == Member::No)
    }
}

/// Returns the length of the character that starts with `byte`.
fn char_len(byte: u8) -> usize {
    match byte {
        0..0xC0 => 1,
        0xC0..0xE0 => 2,
        0xE0..0xF0 => 3,
        _ => 4,
    }
}

/// A part of a pattern: a choice between sequences of characters, repeated greedily.
#[derive(Clone, Debug)]
struct Part {
    /// No two choices can start with the same character, and none is empty.
    choices: Vec<Vec<CharClass>>,
    min: u32,
    max: u32,
}

impl Part {
    fn once(choices: Vec<Vec<CharClass>>) -> Self {
        Self {
            choices,
            min: 1,
            max: 1,
        }
    }

    fn starts_apart_from(&self, other: &Self) -> bool {
        self.choices
            .iter()
            .all(|a| other.choices.iter().all(|b| a[0].is_disjoint(&b[0])))
    }

    /// Matches as often as possible from `at` on. A `Match` holds the end offset.
    fn scan(&self, text: &[u8], mut at: usize) -> Scan {
        let mut count = 0;
        'repeat: while count < self.max
            && let Some(first) = text.get(at)
        {
            for choice in &self.choices {
                match choice[0].get(*first) {
                    Member::No => continue,
                    Member::Unknown => return Scan::Unknown,
                    Member::Yes => {}
                }
                at += char_len(*first);
                for class in &choice[1..] {
                    match text.get(at).map_or(Member::No, |byte| class.get(*byte)) {
                        Member::Yes => at += char_len(text[at]),
                        Member::No if count < self.min => return Scan::NoMatch,
                        // The match may end before this repetition.
                        _ => return Scan::Unknown,
                    }
                }
                count += 1;
                // Runs of one class, such as the text of a string, are skipped in a tight loop.
                // All bytes outside ASCII mean the same, so this never stops inside a character
                // that belongs to the class. Only for `min <= 1`, which needs no exact count.
                if let [class] = choice.as_slice()
                    && self.min <= 1
                    && self.max == u32::MAX
                {
                    let rest = &text[at..];
                    at += rest
                        .iter()
                        .position(|byte| class.get(*byte) != Member::Yes)
                        .unwrap_or(rest.len());
                }
                continue 'repeat;
            }
            break;
        }
        if count < self.min {
            Scan::NoMatch
        } else {
            Scan::Match(at)
        }
    }
}

/// What a pattern is made of.
enum Piece {
    Part(Part),
    /// A group that may be left out and is more than a [`Part`] can hold, such as `(\.\d+)?`.
    Optional(Vec<Piece>),
}

/// A [`Piece`] in the form that is fastest to match.
#[derive(Clone, Debug)]
enum Step {
    /// One ASCII character.
    Byte(u8),
    /// As many characters of the class as possible.
    Run {
        class: CharClass,
        can_be_empty: bool,
    },
    Part(Part),
    Optional(Vec<Step>),
}

impl Step {
    fn of(piece: Piece) -> Self {
        match piece {
            Piece::Part(part) => Self::new(part),
            Piece::Optional(pieces) => Self::Optional(pieces.into_iter().map(Self::of).collect()),
        }
    }

    fn new(part: Part) -> Self {
        if let [choice] = part.choices.as_slice()
            && let [class] = choice.as_slice()
        {
            if (part.min, part.max) == (1, 1)
                && let Some(byte) = class.as_byte()
            {
                return Self::Byte(byte);
            }
            if part.min <= 1 && part.max == u32::MAX {
                return Self::Run {
                    class: class.clone(),
                    can_be_empty: part.min == 0,
                };
            }
        }
        Self::Part(part)
    }

    fn write(&self, writer: &mut Writer) {
        match self {
            Self::Byte(byte) => {
                writer.number(0);
                writer.number(u64::from(*byte));
            }
            Self::Run {
                class,
                can_be_empty,
            } => {
                writer.number(1);
                class.write(writer);
                writer.flag(*can_be_empty);
            }
            Self::Part(part) => {
                writer.number(2);
                writer.list(part.choices.iter(), |writer, choice| {
                    writer.list(choice.iter(), |writer, class| class.write(writer));
                });
                writer.number(u64::from(part.min));
                writer.number(u64::from(part.max));
            }
            Self::Optional(steps) => {
                writer.number(3);
                writer.list(steps.iter(), |writer, step| step.write(writer));
            }
        }
    }

    fn read(reader: &mut Reader) -> Option<Self> {
        Some(match reader.number()? {
            0 => Self::Byte(reader.number()?.try_into().ok()?),
            1 => Self::Run {
                class: CharClass::read(reader)?,
                can_be_empty: reader.flag()?,
            },
            2 => Self::Part(Part {
                choices: reader.list(|reader| reader.list(CharClass::read))?,
                min: reader.small()?,
                max: reader.small()?,
            }),
            3 => Self::Optional(reader.list(Step::read)?),
            _ => return None,
        })
    }

    /// Matches an optional group from `at` on. It calls [`Step::scan`], which must not contain
    /// this loop, or it would no longer be inlined.
    #[inline(never)]
    fn scan_group(steps: &[Step], text: &[u8], at: usize) -> Scan {
        let mut end = at;
        for (index, step) in steps.iter().enumerate() {
            match step.scan(text, end) {
                Scan::Match(next) => end = next,
                // The group cannot even start here, so it is left out.
                Scan::NoMatch if index == 0 => return Scan::Match(at),
                // The regex may match less of the group, or leave it out.
                _ => return Scan::Unknown,
            }
        }
        Scan::Match(end)
    }

    /// Matches from `at` on. A `Match` holds the end offset.
    #[inline]
    fn scan(&self, text: &[u8], at: usize) -> Scan {
        match self {
            Self::Byte(byte) => match text.get(at) {
                Some(next) if next == byte => Scan::Match(at + 1),
                _ => Scan::NoMatch,
            },
            Self::Run {
                class,
                can_be_empty,
            } => {
                let rest = &text[at..];
                let end = rest.iter().position(|byte| class.get(*byte) != Member::Yes);
                let length = end.unwrap_or(rest.len());
                if end.is_some_and(|end| class.get(rest[end]) == Member::Unknown) {
                    Scan::Unknown
                } else if length == 0 && !can_be_empty {
                    Scan::NoMatch
                } else {
                    Scan::Match(at + length)
                }
            }
            Self::Part(part) => part.scan(text, at),
            Self::Optional(steps) => Self::scan_group(steps, text, at),
        }
    }
}

/// A pattern made of [`Part`]s and optional groups that follow each other.
///
/// Every part takes as much as it can. A regex tries that first too, so if it leads to a match,
/// the regex finds the same one.
#[derive(Clone, Debug)]
pub(crate) struct Scanner {
    steps: Vec<Step>,
    /// Whether no match exists if taking as much as possible does not lead to one.
    is_exact: bool,
}

impl Scanner {
    /// Creates a scanner, or returns `None` if the pattern is not simple enough. The pattern may
    /// start with `^`.
    pub(crate) fn new(hir: &Hir) -> Option<Self> {
        let mut parts = Vec::new();
        match hir.kind() {
            HirKind::Concat(hirs) => {
                let is_anchor =
                    |hir: &Hir| matches!(hir.kind(), HirKind::Look(Look::Start | Look::StartLF));
                let anchors = usize::from(hirs.first().is_some_and(is_anchor));
                for hir in &hirs[anchors..] {
                    Self::add(hir, &mut parts)?;
                }
            }
            _ => Self::add(hir, &mut parts)?,
        }
        Some(Self {
            is_exact: Self::is_exact(&parts),
            steps: parts.into_iter().map(Step::of).collect(),
        })
    }

    /// Returns `false` for patterns with optional groups, which are not looked into.
    fn is_exact(pieces: &[Piece]) -> bool {
        let parts: Option<Vec<&Part>> = pieces
            .iter()
            .map(|piece| match piece {
                Piece::Part(part) => Some(part),
                Piece::Optional(_) => None,
            })
            .collect();
        let Some(parts) = parts else {
            return false;
        };
        parts.iter().enumerate().all(|(index, part)| {
            part.min == part.max || {
                // What can come next: parts that may be left out, and the first that may not.
                let rest = &parts[index + 1..];
                let optional = rest.iter().take_while(|next| next.min == 0).count();
                rest.iter()
                    .take(optional + 1)
                    .all(|next| part.starts_apart_from(next))
            }
        })
    }

    fn add(hir: &Hir, pieces: &mut Vec<Piece>) -> Option<()> {
        match hir.kind() {
            HirKind::Capture(capture) => Self::add(&capture.sub, pieces)?,
            HirKind::Concat(hirs) => {
                for hir in hirs {
                    Self::add(hir, pieces)?;
                }
            }
            HirKind::Repetition(repetition) if repetition.greedy => {
                if let Some(choices) = Self::choices(&repetition.sub) {
                    pieces.push(Piece::Part(Part {
                        choices,
                        min: repetition.min,
                        max: repetition.max.unwrap_or(u32::MAX),
                    }));
                } else if (repetition.min, repetition.max) == (0, Some(1)) {
                    let mut group = Vec::new();
                    Self::add(&repetition.sub, &mut group)?;
                    pieces.push(Piece::Optional(group));
                } else {
                    return None;
                }
            }
            _ => pieces.push(Piece::Part(Part::once(Self::choices(hir)?))),
        }
        Some(())
    }

    fn choices(hir: &Hir) -> Option<Vec<Vec<CharClass>>> {
        let choices = match hir.kind() {
            HirKind::Capture(capture) => return Self::choices(&capture.sub),
            HirKind::Alternation(hirs) => hirs
                .iter()
                .map(Self::sequence)
                .collect::<Option<Vec<_>>>()?,
            _ => vec![Self::sequence(hir)?],
        };
        let are_apart = choices.iter().enumerate().all(|(index, choice)| {
            !choice.is_empty()
                && choices[..index]
                    .iter()
                    .all(|other| choice[0].is_disjoint(&other[0]))
        });
        are_apart.then_some(choices)
    }

    fn sequence(hir: &Hir) -> Option<Vec<CharClass>> {
        match hir.kind() {
            HirKind::Capture(capture) => Self::sequence(&capture.sub),
            HirKind::Literal(literal) => literal.0.iter().map(|b| CharClass::of_byte(*b)).collect(),
            HirKind::Class(class) => Some(vec![CharClass::of_class(class)?]),
            HirKind::Concat(hirs) => {
                let sequences: Option<Vec<_>> = hirs.iter().map(Self::sequence).collect();
                Some(sequences?.into_iter().flatten().collect())
            }
            _ => None,
        }
    }

    pub(crate) fn write(&self, writer: &mut Writer) {
        writer.list(self.steps.iter(), |writer, step| step.write(writer));
        writer.flag(self.is_exact);
    }

    pub(crate) fn read(reader: &mut Reader) -> Option<Self> {
        Some(Self {
            steps: reader.list(Step::read)?,
            is_exact: reader.flag()?,
        })
    }

    /// Looks for the pattern at the start of `text`.
    pub(crate) fn scan(&self, text: &str) -> Scan {
        let mut at = 0;
        for step in &self.steps {
            match step.scan(text.as_bytes(), at) {
                Scan::Match(end) => at = end,
                Scan::NoMatch if self.is_exact => return Scan::NoMatch,
                _ => return Scan::Unknown,
            }
        }
        Scan::Match(at)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scanner(pattern: &str) -> Option<Scanner> {
        Scanner::new(&regex_syntax::parse(pattern).unwrap())
    }

    #[test]
    fn common_patterns_do_not_need_the_regex() {
        for (pattern, text, expected) in [
            (r"^(?:[ \t\r\n]+)", " \n x", Scan::Match(3)),
            (r"\d+", "123a", Scan::Match(3)),
            (r"\d+\.\d+", "1.25,", Scan::Match(4)),
            (r"\d+\.\d+", "125,", Scan::NoMatch),
            ("[_a-zA-Z][_a-zA-Z0-9]*", "a_1-", Scan::Match(3)),
            (r#""[^"]*""#, "\"é😀\"é", Scan::Match(8)),
            (r#""(?:[^"\\\n]|\\.)*""#, r#""a\"\é" "b""#, Scan::Match(8)),
            (r"(-|\+)?\d{1,3}", "-12345", Scan::Match(4)),
            (r"-?\d+(\.\d+)?([eE][+-]?\d+)?", "-1.5e+3,", Scan::Match(7)),
            (r"-?\d+(\.\d+)?([eE][+-]?\d+)?", "12,", Scan::Match(2)),
            ("(?i)null", "NuLl", Scan::Match(4)),
        ] {
            assert_eq!(scanner(pattern).unwrap().scan(text), expected, "{pattern}");
        }
    }

    #[test]
    fn scanner_agrees_with_the_regex() {
        let patterns = [
            r"\d+",
            r"\w+",
            r"[^a]*",
            r"[^a]+b",
            r"a+",
            r"a*b",
            r"a*ab",
            r"a?a",
            r"a?b?1",
            r"a{2,3}",
            r"a{2,3}a",
            r"a{2}b*",
            r".{2}",
            r".{1,2}b",
            r"(ab|1)+",
            r"(ab|1)*a",
            r"(ab|1){2}",
            r"(ab|1a){1,2}b?",
            r"a(b1)*",
            r"a(b1)?b",
            r"1(\.1)?",
            r"1+(\.1+)?(a1+)?",
            r"a*(a1)?",
            r"(1a*)?1",
            r"(a1(b1)?)?a",
            r"(a*1)?a",
            r"([é-ü]1)?a",
            r"ab1",
            r"[a1](\.1)?",
            r"1+\.1+",
            r"1*\.?1*b",
            r#""(?:[^"\\]|\\.)*""#,
            r#""[^"]*""#,
            r#""+[^a]*""#,
            r"[é-ü]+a",
            r"(?i)ab",
            r"(?i)[ak]+",
            r"(?s).+",
        ];
        let mut texts = vec![String::new()];
        let mut from = 0;
        for _ in 0..5 {
            let to = texts.len();
            for index in from..to {
                for ch in ['a', 'b', '1', '.', '"', '\\', 'é'] {
                    texts.push(format!("{}{ch}", texts[index]));
                }
            }
            from = to;
        }

        for pattern in patterns {
            let anchored = format!("^(?:{pattern})");
            let scanner = scanner(&anchored).unwrap_or_else(|| panic!("/{pattern}/"));
            let regex = fancy_regex::Regex::new(&anchored).unwrap();
            for text in &texts {
                let expected = regex.find(text).unwrap().map(|found| found.end());
                match scanner.scan(text) {
                    Scan::Match(end) => assert_eq!(Some(end), expected, "/{pattern}/ {text:?}"),
                    Scan::NoMatch => assert_eq!(None, expected, "/{pattern}/ {text:?}"),
                    Scan::Unknown => {}
                }
            }
        }
    }

    #[test]
    fn unclear_cases_are_left_to_the_regex() {
        for (pattern, text) in [
            (r"\d+", "1٣"),
            // The regex matches by taking less than possible.
            ("[a-z]*z", "abz"),
            ("a(bc)*", "abcb"),
            // The regex leaves the group out.
            (r"\d+(\.\d+)?", "1.x"),
            ("(ab)?a[a-z]", "abx"),
        ] {
            assert_eq!(
                scanner(pattern).unwrap().scan(text),
                Scan::Unknown,
                "{pattern}"
            );
        }
        for pattern in [r"a\b", "a*?", "(a|ab)c", "(a*b)*", "é", "a|", "$"] {
            assert!(scanner(pattern).is_none(), "{pattern}");
        }
    }
}
