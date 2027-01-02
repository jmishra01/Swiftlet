use crate::ast::NodeName;
use crate::compiled::{self, Reader, Writer};
use crate::error::{GrammarError, SwiftletError};
use crate::indent::{LineRules, Lines, Place, column_after, count_blanks};
use crate::lookahead::{Lookahead, Split};
use crate::reserved::Reserved;
use crate::scanner::{Scan, Scanner};
use fancy_regex::{Match, Regex, RegexBuilder};
use regex_syntax::hir::{Class, Hir, HirKind};
use rustc_hash::FxHashMap;
use std::cell::{Ref, RefCell};
use std::fmt::{Debug, Display, Formatter};
use std::hash::{Hash, Hasher};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, OnceLock};
use thread_local::ThreadLocal;

/// Distinguishes grammar terminals from non-terminals.
#[derive(Clone, Hash, Eq, PartialEq)]
pub enum Symbol {
    Terminal(String),
    NonTerminal(NodeName),
}

impl Symbol {
    /// Returns the underlying symbol text as a borrowed string slice.
    pub fn as_str(&self) -> &str {
        match self {
            Symbol::Terminal(value) => value.as_str(),
            Symbol::NonTerminal(value) => value.as_str(),
        }
    }

    /// Returns the underlying symbol text as an owned string.
    #[inline]
    pub fn get_value(&self) -> String {
        self.as_str().to_string()
    }

    /// Returns the symbol text as the name of a tree node, which non-terminals share.
    #[inline]
    pub(crate) fn node_name(&self) -> NodeName {
        match self {
            Symbol::Terminal(value) => value.as_str().into(),
            Symbol::NonTerminal(value) => value.clone(),
        }
    }

    #[inline(always)]
    /// Returns `true` when this symbol is terminal.
    pub fn is_terminal(&self) -> bool {
        matches!(self, Symbol::Terminal(_))
    }

    /// Returns whether the symbol text starts with `prefix`.
    pub fn starts_with(&self, prefix: &str) -> bool {
        match self {
            Symbol::Terminal(value) => value.starts_with(prefix),
            Symbol::NonTerminal(value) => value.starts_with(prefix),
        }
    }
}

impl Display for Symbol {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

impl Debug for Symbol {
    /// Formats symbol as `Terminal(name)` or `NonTerminal(name)`.
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        match self {
            Symbol::Terminal(value) => write!(f, "Terminal({})", value),
            Symbol::NonTerminal(value) => write!(f, "NonTerminal({})", value),
        }
    }
}

#[derive(Debug, Clone)]
pub(crate) enum Pattern {
    PatternStr(String),
    PatternRegex(LazyRegex),
}

/// A regex that is compiled when it is first needed. Scanners make many of them unnecessary.
#[derive(Debug)]
pub(crate) struct LazyRegex {
    source: String,
    flags: RegexFlag,
    /// The regex of the first thread that needed it, with the key of that thread.
    first: OnceLock<(ThreadKey, Regex)>,
    /// The regexes of other threads. Threads that share one wait for each other's search caches.
    others: Box<ThreadLocal<Apart>>,
}

/// Keeps the regexes of different threads on different cache lines, which have up to 128 bytes.
///
/// Each match writes to the `RefCell`. On a shared line, that would slow down the other threads.
#[derive(Debug)]
#[repr(align(128))]
struct Apart(RefCell<OtherRegex>);

/// The regex of a thread that was not the first to need it.
///
/// Compiling a regex can take longer than parsing a short text, so this starts with a clone. A
/// clone has search caches of its own, but not if the pattern uses lookarounds or other features
/// that only `fancy_regex` has. Then the thread compiles the regex too, once it has used it often.
#[derive(Debug)]
struct OtherRegex {
    /// A new thread can take over the place of one that has ended. But only the first thread that
    /// uses the search caches of a regex gets to them without locks, so it needs new ones.
    thread: ThreadKey,
    regex: Regex,
    /// How often this thread used `regex`, up to `MAX_USES`.
    uses: u32,
}

impl OtherRegex {
    /// A match takes some 60 to 500 ns longer with a clone that shares its caches, depending on how
    /// many threads use them. This many matches take about as much longer as compiling a regex.
    const MAX_USES: u32 = 1000;

    fn new(thread: ThreadKey, regex: &Regex) -> Self {
        Self {
            thread,
            regex: regex.clone(),
            uses: 0,
        }
    }
}

/// Tells threads apart, also from those that have ended.
///
/// Looking it up for every match takes too long, so a tokenizer does it once. With the key of
/// another thread, regexes still give the same results, but the threads slow each other down.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct ThreadKey(usize);

impl ThreadKey {
    pub(crate) fn current() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        thread_local!(static KEY: ThreadKey = ThreadKey(NEXT.fetch_add(1, Ordering::Relaxed)));
        KEY.with(|key| *key)
    }
}

impl Clone for LazyRegex {
    fn clone(&self) -> Self {
        Self::new(self.source.clone(), self.flags.clone())
    }
}

impl LazyRegex {
    fn new(source: String, flags: RegexFlag) -> Self {
        Self {
            source,
            flags,
            first: OnceLock::new(),
            others: Box::default(),
        }
    }

    fn compile(&self) -> Result<Regex, Box<fancy_regex::Error>> {
        RegexBuilder::new(&self.source)
            .case_insensitive(self.flags.i)
            .multi_line(self.flags.m)
            .dot_matches_new_line(self.flags.s)
            .unicode_mode(self.flags.u)
            .verbose_mode(self.flags.x)
            .build()
            .map_err(Box::new)
    }

    /// Compiles the regex, whose source must be known to be valid.
    fn compile_valid(&self) -> Regex {
        self.compile()
            .unwrap_or_else(|err| panic!("Invalid pattern /{}/: {err}", self.source))
    }

    /// Finds a match in `text`. The source of the regex must be known to be valid.
    #[inline]
    fn find<'t>(&self, text: &'t str, thread: ThreadKey) -> Option<Match<'t>> {
        // With more than one call of `Regex::find`, parsing was 3 to 4% slower. The compiler probably
        // does not inline it then.
        let other;
        let regex = match self.first.get() {
            Some((owner, regex)) if *owner == thread => regex,
            _ => {
                other = self.other(thread);
                match &other {
                    Some(other) => &other.regex,
                    None => &self.first.get()?.1,
                }
            }
        };
        regex.find(text).ok()?
    }

    /// Returns the regex of a thread that was not the first to need it, and `None` for the first.
    ///
    /// Kept apart from `find`, so that the common case stays short.
    #[cold]
    #[inline(never)]
    fn other(&self, thread: ThreadKey) -> Option<Ref<'_, OtherRegex>> {
        let (owner, first) = self.first.get_or_init(|| (thread, self.compile_valid()));
        if *owner == thread {
            return None;
        }
        let cell = &self
            .others
            .get_or(|| Apart(RefCell::new(OtherRegex::new(thread, first))))
            .0;
        let other = cell.borrow();
        if other.thread == thread && other.uses == OtherRegex::MAX_USES {
            return Some(other);
        }
        drop(other);
        let mut other = cell.borrow_mut();
        if other.thread != thread {
            *other = OtherRegex::new(thread, &other.regex);
        }
        other.uses += 1;
        // `fancy_regex` leaves a pattern that the `regex` crate can handle to that crate.
        if other.uses == OtherRegex::MAX_USES && parse_regex(&self.source, &self.flags).is_none() {
            other.regex = self.compile_valid();
        }
        drop(other);
        Some(cell.borrow())
    }
}

impl Pattern {
    /// Attempts to capture a token match at the beginning of `text`.
    pub(crate) fn capture(&self, text: &str, thread: ThreadKey) -> Option<(usize, usize)> {
        match self {
            Pattern::PatternStr(name) => {
                if text.starts_with(name) {
                    return Some((name.len(), name.len()));
                }
                None
            }
            Pattern::PatternRegex(regex) => {
                let found = regex.find(text, thread)?;
                Some((found.end(), found.as_str().len()))
            }
        }
    }
}

/// Regex compilation flags passed to [`TerminalDef::with_regex`]
///
/// Each field corresponds to a standard regex modifier flag.
/// The default enables only Unicode mode (`u = true`).
#[derive(Debug, Clone)]
pub(crate) struct RegexFlag {
    pub(crate) i: bool, // Case-insensitive
    pub(crate) m: bool, // Multi-line
    pub(crate) s: bool, // Dot matches all
    pub(crate) u: bool, // Unicode matching
    pub(crate) x: bool, // verbose
}

impl Default for RegexFlag {
    /// Returns default regex flags used for terminal definitions.
    fn default() -> Self {
        Self {
            i: false,
            m: false,
            s: false,
            u: true,
            x: false,
        }
    }
}

/// Parses a regex, or returns `None` if it uses syntax that only `fancy_regex` knows, such as
/// look-around.
fn parse_regex(pattern: &str, flag: &RegexFlag) -> Option<Hir> {
    regex_syntax::ParserBuilder::new()
        .case_insensitive(flag.i)
        .multi_line(flag.m)
        .dot_matches_new_line(flag.s)
        .unicode(flag.u)
        .ignore_whitespace(flag.x)
        .build()
        .parse(pattern)
        .ok()
}

/// The bytes that a match of a terminal can start with, as a bit set.
///
/// It may contain bytes that no match starts with, but never lacks one that does.
#[derive(Debug, Clone, Default)]
pub(crate) struct FirstBytes([u64; 4]);

impl FirstBytes {
    /// Returns the first byte of a literal, or `None` if it is empty.
    fn of_literal(text: &str) -> Option<Self> {
        let mut first = Self::default();
        let byte = *text.as_bytes().first()?;
        first.insert(byte, byte);
        Some(first)
    }

    /// Returns the first bytes of a regex, or `None` if it can match nothing at all.
    fn of_regex(hir: &Hir) -> Option<Self> {
        let mut first = Self::default();
        let can_be_empty = first.add(hir);
        (!can_be_empty).then_some(first)
    }

    /// Adds what `hir` can start with, and returns whether it can match nothing.
    fn add(&mut self, hir: &Hir) -> bool {
        match hir.kind() {
            HirKind::Empty | HirKind::Look(_) => true,
            HirKind::Literal(literal) => {
                self.insert(literal.0[0], literal.0[0]);
                false
            }
            HirKind::Class(Class::Unicode(class)) => {
                // The first byte of a character never decreases as the code points go up.
                let lead = |ch: char| ch.encode_utf8(&mut [0; 4]).as_bytes()[0];
                for range in class.iter() {
                    self.insert(lead(range.start()), lead(range.end()));
                }
                false
            }
            HirKind::Class(Class::Bytes(class)) => {
                for range in class.iter() {
                    self.insert(range.start(), range.end());
                }
                false
            }
            HirKind::Repetition(repetition) => self.add(&repetition.sub) || repetition.min == 0,
            HirKind::Capture(capture) => self.add(&capture.sub),
            HirKind::Concat(parts) => parts.iter().all(|part| self.add(part)),
            HirKind::Alternation(choices) => {
                // Every choice counts, so this must not stop at one that can be empty.
                let mut can_be_empty = false;
                for choice in choices {
                    can_be_empty |= self.add(choice);
                }
                can_be_empty
            }
        }
    }

    fn insert(&mut self, from: u8, to: u8) {
        for byte in from..=to {
            self.0[usize::from(byte / 64)] |= 1 << (byte % 64);
        }
    }

    pub(crate) fn union(&self, other: &Self) -> Self {
        Self(std::array::from_fn(|word| self.0[word] | other.0[word]))
    }

    fn contains(&self, byte: u8) -> bool {
        self.0[usize::from(byte / 64)] & (1 << (byte % 64)) != 0
    }
}

/// Returns whether a match of `hir` may contain a line break.
fn may_contain_newline(hir: &Hir) -> bool {
    match hir.kind() {
        HirKind::Empty | HirKind::Look(_) => false,
        HirKind::Literal(literal) => literal.0.contains(&b'\n'),
        HirKind::Class(Class::Unicode(class)) => class
            .iter()
            .any(|range| (range.start()..=range.end()).contains(&'\n')),
        HirKind::Class(Class::Bytes(class)) => class
            .iter()
            .any(|range| (range.start()..=range.end()).contains(&b'\n')),
        HirKind::Repetition(repetition) => may_contain_newline(&repetition.sub),
        HirKind::Capture(capture) => may_contain_newline(&capture.sub),
        HirKind::Concat(hirs) | HirKind::Alternation(hirs) => hirs.iter().any(may_contain_newline),
    }
}

/// Defines a terminal token and its matching pattern.
#[derive(Debug, Clone)]
pub struct TerminalDef {
    pub(crate) name: Arc<Symbol>,
    #[allow(dead_code)]
    pub(crate) value: String,
    pub(crate) pattern: Pattern,
    pub(crate) min_width: usize,
    pub(crate) max_width: usize,
    pub(crate) priority: isize,
    /// Whether the grammar spells the terminal out as text rather than as a pattern.
    pub(crate) is_literal: bool,
    /// Whether the terminal is a string written in a rule, such as a keyword.
    pub(crate) is_in_rule: bool,
    /// Position among the grammar's terminals; the last tie-breaker between equal matches.
    pub(crate) order: usize,
    /// What a match can start with, to skip the pattern where it cannot match. `None` if
    /// that is unknown or the match may be empty.
    first_bytes: Option<FirstBytes>,
    /// Whether a match may contain a line break. `true` if that is unknown.
    has_newlines: bool,
    /// A faster way to match the regex, if it is simple enough.
    scanner: Option<Scanner>,
    /// The lookaheads at the start and the end of the regex. The fields above are about the part in
    /// between then.
    lookaheads: Lookaheads,
    /// Words that are keywords instead, because of `%reserve`.
    pub(crate) reserved: Option<Arc<Reserved>>,
}

#[derive(Debug, Clone, Default)]
struct Lookaheads {
    before: Option<Lookahead>,
    after: Option<Lookahead>,
}

/// Parses a regex with a simple lookahead at its start or end, and returns the rest apart. `None`
/// if it has none or is not simple enough.
fn parse_lookaheads(value: &str, flag: &RegexFlag) -> Option<(Hir, Lookaheads)> {
    // A verbose pattern can have brackets in comments.
    if flag.x {
        return None;
    }
    let split = Split::new(value)?;
    let parse = |text: &str| {
        let text = if split.flags.is_empty() {
            format!("(?:{text})")
        } else {
            format!("(?{}:{text})", split.flags)
        };
        parse_regex(&text, flag)
    };
    let lookahead = |lookahead: Option<(&str, bool)>| {
        Some(match lookahead {
            Some((text, is_negative)) => Some(Lookahead::new(&parse(text)?, is_negative)?),
            None => None,
        })
    };
    let lookaheads = Lookaheads {
        before: lookahead(split.before)?,
        after: lookahead(split.after)?,
    };
    Some((parse(split.body)?, lookaheads))
}

impl TerminalDef {
    /// Ranks equally long matches of equal priority, smallest first: strings written in a rule
    /// first, then other literals, then the order of definition.
    pub(crate) fn tie_break(&self) -> (bool, bool, usize) {
        (!self.is_in_rule, !self.is_literal, self.order)
    }

    /// Writes the terminal the way the grammar does, instead of by a generated name.
    pub(crate) fn display_name(&self) -> String {
        match &self.pattern {
            Pattern::PatternStr(text) => format!("{text:?}"),
            _ if self.name.as_str().starts_with("__PATTERN__") => format!("/{}/", self.value),
            _ => self.name.as_str().to_string(),
        }
    }

    /// Creates a literal-string terminal definition.
    pub(crate) fn with_string(name: &str, value: &str, priority: isize) -> Self {
        let name = Arc::new(Symbol::Terminal(name.to_string()));

        Self {
            name,
            value: value.to_string(),
            pattern: Pattern::PatternStr(value.to_string()),
            min_width: value.len(),
            max_width: value.len(),
            priority,
            is_literal: true,
            is_in_rule: false,
            order: 0,
            first_bytes: FirstBytes::of_literal(value),
            has_newlines: value.contains('\n'),
            scanner: None,
            lookaheads: Lookaheads::default(),
            reserved: None,
        }
    }

    /// Creates a regex-based terminal definition from a pattern known to be valid.
    pub(crate) fn with_regex(
        name: &str,
        value: &str,
        regex_flag: RegexFlag,
        priority: isize,
    ) -> Self {
        Self::try_with_regex(name, value, regex_flag, priority)
            .unwrap_or_else(|err| panic!("{err}"))
    }

    /// Creates a regex-based terminal definition, reporting an invalid pattern as an error.
    pub(crate) fn try_with_regex(
        name: &str,
        value: &str,
        regex_flag: RegexFlag,
        priority: isize,
    ) -> Result<Self, SwiftletError> {
        let name = Arc::new(Symbol::Terminal(name.to_string()));
        let (pattern, hir, lookaheads, min_width, max_width) = {
            // The group anchors every alternative of `a|b`, not just the first. The newline ends
            // a trailing `# comment` in a verbose pattern.
            let end = if regex_flag.x { "\n" } else { "" };
            let anchored = format!("^(?:{value}{end})");
            let (hir, lookaheads) = match parse_regex(&anchored, &regex_flag) {
                Some(hir) => (Some(hir), Lookaheads::default()),
                None => parse_lookaheads(value, &regex_flag).map_or_else(
                    || (None, Lookaheads::default()),
                    |(hir, lookaheads)| (Some(hir), lookaheads),
                ),
            };
            let regex = LazyRegex::new(anchored, regex_flag);
            // Reports an invalid pattern now rather than later.
            let compiled = regex.compile().map_err(|err| {
                GrammarError::Parse(format!("Invalid pattern /{value}/ for '{name}': {err}"))
            })?;
            regex.first.get_or_init(|| (ThreadKey::current(), compiled));
            let pr = Pattern::PatternRegex(regex);

            let (min, max) = match re_parser::parse(value) {
                Ok(re_ast) => (re_ast.min_width(), re_ast.max_width().unwrap_or(usize::MAX)),
                Err(_) => {
                    if value.contains("+") || value.contains("*") {
                        (value.len(), usize::MAX)
                    } else {
                        (value.len(), value.len())
                    }
                }
            };
            (pr, hir, lookaheads, min, max)
        };

        Ok(Self {
            name,
            value: value.to_string(),
            pattern,
            min_width,
            max_width,
            priority,
            is_literal: false,
            is_in_rule: false,
            order: 0,
            first_bytes: hir.as_ref().and_then(FirstBytes::of_regex),
            has_newlines: hir.as_ref().is_none_or(may_contain_newline),
            scanner: hir.as_ref().and_then(Scanner::new),
            lookaheads,
            reserved: None,
        })
    }

    /// Returns what the terminal matches, for code that is generated.
    pub(crate) fn describe(&self) -> compiled::Pattern<'_> {
        match &self.pattern {
            Pattern::PatternStr(text) => compiled::Pattern::Text(text),
            Pattern::PatternRegex(LazyRegex { source, flags, .. }) => compiled::Pattern::Regex {
                source,
                ignore_case: flags.i,
                multi_line: flags.m,
                dot_matches_new_line: flags.s,
                unicode: flags.u,
                verbose: flags.x,
            },
        }
    }

    /// Returns whether a match may contain a line break.
    pub(crate) fn may_have_newlines(&self) -> bool {
        self.has_newlines
    }

    /// Writes all but the name.
    pub(crate) fn write(&self, writer: &mut Writer) {
        writer.text(&self.value);
        writer.option(
            match &self.pattern {
                Pattern::PatternStr(_) => None,
                Pattern::PatternRegex(regex) => Some(regex),
            },
            |writer, LazyRegex { source, flags, .. }| {
                writer.text(source);
                for flag in [flags.i, flags.m, flags.s, flags.u, flags.x] {
                    writer.flag(flag);
                }
            },
        );
        writer.index(self.min_width);
        writer.index(self.max_width);
        writer.signed(self.priority as i64);
        writer.flag(self.is_literal);
        writer.flag(self.is_in_rule);
        writer.index(self.order);
        writer.option(self.first_bytes.as_ref(), |writer, bytes| {
            bytes.0.iter().for_each(|word| writer.number(*word));
        });
        writer.flag(self.has_newlines);
        writer.option(self.scanner.as_ref(), |writer, scanner| {
            scanner.write(writer);
        });
        for lookahead in [&self.lookaheads.before, &self.lookaheads.after] {
            writer.option(lookahead.as_ref(), |writer, lookahead| {
                lookahead.write(writer);
            });
        }
        writer.option(self.reserved.as_ref(), |writer, reserved| {
            reserved.write(writer);
        });
    }

    pub(crate) fn read(reader: &mut Reader, name: Arc<Symbol>) -> Option<Self> {
        let value = reader.text()?.to_string();
        let regex = reader.option(|reader| {
            let source = reader.text()?.to_string();
            let flags = RegexFlag {
                i: reader.flag()?,
                m: reader.flag()?,
                s: reader.flag()?,
                u: reader.flag()?,
                x: reader.flag()?,
            };
            Some(LazyRegex::new(source, flags))
        })?;
        Some(Self {
            name,
            // The text of a literal is its value.
            pattern: regex
                .map_or_else(|| Pattern::PatternStr(value.clone()), Pattern::PatternRegex),
            value,
            min_width: reader.index()?,
            max_width: reader.index()?,
            priority: reader.signed()?.try_into().ok()?,
            is_literal: reader.flag()?,
            is_in_rule: reader.flag()?,
            order: reader.index()?,
            first_bytes: reader.option(|reader| {
                let mut words = [0; 4];
                for word in &mut words {
                    *word = reader.number()?;
                }
                Some(FirstBytes(words))
            })?,
            has_newlines: reader.flag()?,
            scanner: reader.option(Scanner::read)?,
            lookaheads: Lookaheads {
                before: reader.option(Lookahead::read)?,
                after: reader.option(Lookahead::read)?,
            },
            reserved: reader.option(Reserved::read)?.map(Arc::new),
        })
    }

    /// Returns a reference to the terminal symbol name (avoids Arc clone at call site).
    pub fn get_name(&self) -> &Arc<Symbol> {
        &self.name
    }

    /// Returns whether a match may start with `byte`, or at the end of the text if it is `None`.
    pub(crate) fn can_start_with(&self, byte: Option<u8>) -> bool {
        match &self.first_bytes {
            Some(first_bytes) => byte.is_some_and(|byte| first_bytes.contains(byte)),
            None => true,
        }
    }

    /// Returns the bytes that a match may start with, as a set of 256 bits. `None` if a match may be
    /// empty, or if that is unknown. Then it may start with any byte and at the end of the text.
    pub(crate) fn first_byte_set(&self) -> Option<&FirstBytes> {
        self.first_bytes.as_ref()
    }

    /// The bits of the bytes that a match can start with. `None` if that is unknown.
    pub(crate) fn first_bytes(&self) -> Option<&[u64; 4]> {
        self.first_bytes.as_ref().map(|bytes| &bytes.0)
    }

    /// Returns whether the terminal is a single byte other than a line break.
    pub(crate) fn is_plain_byte(&self) -> bool {
        matches!(&self.pattern, Pattern::PatternStr(text) if text.len() == 1 && text != "\n")
    }

    /// Describes a match of `length` bytes at `start`.
    #[inline]
    fn probe_of(&self, text: &str, start: usize, length: usize, line: usize) -> TokenProbe {
        let next_start = start + length;
        let newlines = if self.has_newlines {
            count_newlines(&text[start..next_start])
        } else {
            0
        };
        TokenProbe {
            start,
            line,
            next_start,
            next_line: line + newlines,
            priority: self.priority,
        }
    }

    /// Attempts to match this terminal at the beginning of `text`.
    pub(crate) fn capture(&self, text: &str, thread: ThreadKey) -> Option<(usize, usize)> {
        if !self.can_start_with(text.as_bytes().first().copied()) {
            return None;
        }
        self.capture_rest(text, thread)
    }

    /// Like `capture`, for a text whose first byte `can_start_with` has accepted.
    #[inline]
    fn capture_rest(&self, text: &str, thread: ThreadKey) -> Option<(usize, usize)> {
        let found = self.capture_any(text, thread)?;
        match &self.reserved {
            Some(reserved) if reserved.contains(&text[..found.0]) => None,
            _ => Some(found),
        }
    }

    /// Returns whether a match may start like `word`, which is in lower case, or like the same word
    /// in upper case.
    pub(crate) fn may_start(&self, word: &str) -> bool {
        let Some(first) = word.bytes().next() else {
            return false;
        };
        !first.is_ascii()
            || self.can_start_with(Some(first))
            || self.can_start_with(Some(first.to_ascii_uppercase()))
    }

    /// Returns the word at the start of `text` that the terminal only does not match because it is
    /// reserved.
    fn reserved_word<'t>(&self, text: &'t str, thread: ThreadKey) -> Option<&'t str> {
        let reserved = self.reserved.as_ref()?;
        if !self.can_start_with(text.as_bytes().first().copied()) {
            return None;
        }
        let (length, _) = self.capture_any(text, thread)?;
        let word = &text[..length];
        reserved.contains(word).then_some(word)
    }

    /// Like `capture_rest`, but also matches reserved words.
    #[inline]
    fn capture_any(&self, text: &str, thread: ThreadKey) -> Option<(usize, usize)> {
        if let Pattern::PatternStr(literal) = &self.pattern
            && literal.len() == 1
        {
            // Its only byte has just been compared.
            return Some((1, 1));
        }
        match self.scanner.as_ref().map(|scanner| scanner.scan(text)) {
            Some(Scan::Match(length))
                if self.lookaheads.before.is_none() && self.lookaheads.after.is_none() =>
            {
                Some((length, length))
            }
            Some(Scan::NoMatch) => None,
            Some(Scan::Match(length)) => self.look_ahead(text, Some(length), thread),
            Some(Scan::Unknown) | None => self.look_ahead(text, None, thread),
        }
    }

    /// Checks the lookaheads for a match of `length`, or uses the regex if that is unknown.
    fn look_ahead(
        &self,
        text: &str,
        length: Option<usize>,
        thread: ThreadKey,
    ) -> Option<(usize, usize)> {
        let Lookaheads { before, after } = &self.lookaheads;
        let allows = |lookahead: &Option<Lookahead>, at: usize| match lookahead {
            Some(lookahead) => lookahead.allows(text.as_bytes(), at),
            None => Some(true),
        };
        let starts = allows(before, 0);
        if starts == Some(false) {
            return None;
        }
        // Without the second lookahead here, a shorter match may still have it.
        if let Some(length) = length
            && starts == Some(true)
            && allows(after, length) == Some(true)
        {
            return Some((length, length));
        }
        self.pattern.capture(text, thread)
    }
}

impl PartialEq for TerminalDef {
    /// Compares terminal definitions by name and source pattern text.
    fn eq(&self, other: &Self) -> bool {
        self.name == other.name && self.value == other.value
    }
}

/// Stores a concrete token slice and its source location metadata.
#[derive(Clone, Debug)]
pub struct Token {
    source: Arc<str>,
    start: usize,
    end: usize,
    line: usize,
    pub terminal: Arc<Symbol>,
    /// Precomputed: the token is left out of the tree, because `terminal` starts with `_` but not
    /// `__`, or because the parser does not keep strings written in rules.
    pub terminal_is_hidden: bool,
}

impl Token {
    /// Creates a token with source position metadata.
    pub fn new(
        source: impl Into<Arc<str>>,
        start: usize,
        end: usize,
        line: usize,
        terminal: Arc<Symbol>,
    ) -> Self {
        let name = terminal.as_str();
        let terminal_is_hidden = name.starts_with('_') && !name.starts_with("__");
        Self {
            source: source.into(),
            start,
            end,
            line,
            terminal,
            terminal_is_hidden,
        }
    }

    /// Returns the token start byte offset.
    pub fn start(&self) -> usize {
        self.start
    }

    /// Returns the token end byte offset.
    pub fn end(&self) -> usize {
        self.end
    }

    /// Returns the zero-based source line where the token starts.
    pub fn line(&self) -> usize {
        self.line
    }

    /// Returns the terminal name associated with this token.
    pub fn terminal(&self) -> &str {
        self.terminal.as_str()
    }

    /// Returns the token text from the shared source buffer.
    pub fn word(&self) -> &str {
        if self.start <= self.end && self.end <= self.source.len() {
            &self.source[self.start..self.end]
        } else {
            &self.source
        }
    }
}

impl Display for Token {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        let text = format!(
            "Token {{ word: {}, start: {}, end: {}, line: {}, terminal: {:?}  }}",
            self.word(),
            self.start,
            self.end,
            self.line,
            self.terminal
        );
        f.write_str(&text)
    }
}

impl PartialEq for Token {
    fn eq(&self, other: &Self) -> bool {
        self.word() == other.word() && self.line == other.line && self.terminal == other.terminal
    }
}

impl Eq for Token {}

impl Hash for Token {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.word().hash(state);
        self.line().hash(state);
        self.terminal().hash(state);
    }
}

/// Allocation-free result of a token peek: just the offsets and metadata needed to
/// rank candidates and, for the winner, build the `Token` afterward.
///
/// Many terminals are peeked at one position but only the winner is consumed, so building
/// the `Token` after selection avoids building tokens that are immediately discarded.
#[derive(Clone, Copy, Debug)]
pub(crate) struct TokenProbe {
    /// Byte offset where the match starts (after skipping ignored terminals).
    pub(crate) start: usize,
    /// Source line at `start`.
    pub(crate) line: usize,
    /// Byte offset immediately after the match (also the token's end offset).
    pub(crate) next_start: usize,
    /// Source line after consuming the match.
    pub(crate) next_line: usize,
    /// Matched terminal's priority.
    pub(crate) priority: isize,
}

impl TokenProbe {
    /// Returns whether the match consumed no text.
    pub(crate) fn is_empty(&self) -> bool {
        self.start == self.next_start
    }
}

/// Counts line breaks in `text`.
pub(crate) fn count_newlines(text: &str) -> usize {
    text.bytes().filter(|byte| *byte == b'\n').count()
}

/// Returns whether terminals draw `ch` two columns wide.
fn is_wide(ch: char) -> bool {
    matches!(ch as u32,
        0x1100..=0x115F | 0x2E80..=0x303E | 0x3041..=0xA4CF | 0xAC00..=0xD7A3 | 0xF900..=0xFAFF
        | 0xFE30..=0xFE6F | 0xFF00..=0xFF60 | 0xFFE0..=0xFFE6 | 0x1F300..=0x1F64F
        | 0x1F900..=0x1F9FF | 0x20000..=0x3FFFD)
}

/// The terminal to look for if just one can start with the next byte.
#[derive(Clone, Copy)]
pub(crate) enum OnlyTerminal<'a> {
    /// The terminal with this number, which is that byte and nothing else.
    Byte(usize),
    Other(usize, &'a TerminalDef),
}

/// The text after the cursor of a [`Tokenizer`], where the next token is looked for.
#[derive(Clone, Copy)]
pub(crate) struct LookAhead<'a> {
    text: &'a str,
    thread: ThreadKey,
    /// `(offset, line)` of the cursor and of each position behind some ignored text.
    positions: &'a [(usize, usize)],
}

impl LookAhead<'_> {
    /// Finds the first position that `terminal` matches at.
    #[inline]
    pub(crate) fn probe(&self, terminal: &TerminalDef) -> Option<TokenProbe> {
        self.positions.iter().find_map(|&(start, line)| {
            let (length, _) = terminal.capture(&self.text[start..], self.thread)?;
            Some(terminal.probe_of(self.text, start, length, line))
        })
    }

    /// Returns the next byte at each position, `None` at the end of the text.
    pub(crate) fn next_bytes(&self) -> impl Iterator<Item = Option<u8>> + '_ {
        let text = self.text.as_bytes();
        self.positions
            .iter()
            .map(|(start, _)| text.get(*start).copied())
    }

    /// Combines, with `|`, what `f` returns for the next byte at each position, `None` at the end
    /// of the text.
    #[inline]
    pub(crate) fn union_next_bytes(&self, f: impl Fn(Option<u8>) -> u64) -> u64 {
        self.positions.iter().fold(0, |bits, (start, _)| {
            bits | f(self.text.as_bytes().get(*start).copied())
        })
    }
}

/// Tokenizes input text using the configured terminal definitions.
#[derive(Debug, Clone)]
pub struct Tokenizer {
    text: Arc<str>,
    start: usize,
    line: usize,
    len: usize,
    ignore_terminals: Arc<[Arc<TerminalDef>]>,
    /// The bytes that ignored text can start with. `None` if that is unknown.
    ignored_bytes: Option<FirstBytes>,
    /// Memoized list of `(offset, line)` positions at which a terminal should be probed,
    /// starting from `self.start` and after greedily skipping leading ignored terminals.
    ///
    /// The trajectory depends only on `start` / `line` and the (fixed) ignore set -- never on
    /// which terminal is being peeked -- so it is shared across all peeks at the current
    /// position and rebuild only when `commit_position` advances the cursor. This avoids
    /// re-running the whitespace/ignores regexes once per expected terminal in every column.
    ///
    /// Empty until computed. Clearing it keeps the buffer, so tokens do not allocate one each.
    skip_cache: RefCell<Vec<(usize, usize)>>,
    /// Number of consecutive commits that did not move the cursor.
    empty_matches: usize,
    /// Where the cursor is in its line, if the grammar uses `%indent`.
    lines: Option<Box<Lines>>,
    /// The thread that created this.
    thread: ThreadKey,
}

impl Tokenizer {
    /// Creates a tokenizer from input text and ignored terminals.
    pub(crate) fn new(text: Arc<str>, ignore_terminals: Arc<[Arc<TerminalDef>]>) -> Self {
        let len = text.len();
        let ignored_bytes = ignore_terminals
            .iter()
            .try_fold(FirstBytes::default(), |bytes, terminal| {
                Some(bytes.union(terminal.first_bytes.as_ref()?))
            });

        Self {
            text,
            start: 0usize,
            line: 0usize,
            len,
            ignore_terminals,
            ignored_bytes,
            skip_cache: RefCell::new(Vec::new()),
            empty_matches: 0,
            lines: None,
            thread: ThreadKey::current(),
        }
    }

    /// Makes the tokenizer follow the lines of the text. It must be at the start.
    pub(crate) fn with_lines(mut self, rules: &Arc<LineRules>) -> Self {
        self.lines = Some(Box::new(Lines::new(rules.clone())));
        self
    }

    /// Returns where the cursor is in its line, if the grammar uses `%indent`.
    pub(crate) fn lines(&self) -> Option<&Lines> {
        self.lines.as_deref()
    }

    /// Like `lines`, to change the state. Use `set_brackets` for the number of brackets.
    pub(crate) fn lines_mut(&mut self) -> Option<&mut Lines> {
        self.lines.as_deref_mut()
    }

    /// Goes back to an earlier state of the lines. The cursor has to be set as well.
    pub(crate) fn set_lines(&mut self, lines: Option<Box<Lines>>) {
        let brackets = lines.as_ref().map_or(0, |lines| lines.brackets);
        self.set_brackets(brackets);
        self.lines = lines;
    }

    /// Sets how many brackets are open. Line breaks are only skipped between brackets.
    pub(crate) fn set_brackets(&mut self, brackets: usize) {
        let Some(lines) = &mut self.lines else {
            return;
        };
        if (lines.brackets == 0) != (brackets == 0) {
            let ignored = if brackets == 0 {
                &lines.rules.outside
            } else {
                &lines.rules.in_brackets
            };
            self.ignore_terminals = ignored.terminals.clone();
            self.ignored_bytes = ignored.bytes.clone();
            self.skip_cache.get_mut().clear();
        }
        lines.brackets = brackets;
    }

    /// Goes to the first token of a line that has just started. Lines without any are skipped.
    pub(crate) fn start_line(&mut self) {
        let Some(lines) = self.lines.as_deref() else {
            return;
        };
        let Place::Start(mut line_start) = lines.place else {
            return;
        };
        let newline = lines.rules.newline.clone();
        let (mut start, mut line) = (self.start, self.line);
        let place = loop {
            let blanks = count_blanks(&self.text[line_start..]);
            // The line break may have matched more than the blanks, such as a comment.
            let content = start.max(line_start + blanks);
            let mut next = content;
            loop {
                let skipped = self.ignored_at(next);
                if skipped == 0 {
                    break;
                }
                next += skipped;
            }
            if next == self.len {
                start = content;
                break Place::After;
            }
            match newline.capture(&self.text[next..], self.thread) {
                Some((length, _)) if length > 0 => {
                    let end = next + length;
                    line += count_newlines(&self.text[start..end]);
                    if let Some(at) = self.text[next..end].rfind('\n') {
                        line_start = next + at + 1;
                    }
                    start = end;
                }
                _ => {
                    start = content;
                    let blanks = &self.text[line_start..line_start + blanks];
                    break Place::Indented(column_after(blanks));
                }
            }
        };
        if start != self.start {
            self.commit_position(start, line);
        }
        if let Some(lines) = self.lines_mut() {
            lines.place = place;
        }
    }

    /// Returns how many zero-width tokens in a row were consumed at the current position.
    pub(crate) fn empty_matches(&self) -> usize {
        self.empty_matches
    }

    /// Returns the cursor as `(offset, line)`, in the form `commit_position` takes.
    pub(crate) fn position(&self) -> (usize, usize) {
        (self.start, self.line)
    }

    /// Returns whether only ignored text remains.
    pub(crate) fn at_end(&self) -> bool {
        self.with_trajectory(|trajectory| {
            trajectory
                .last()
                .is_some_and(|(start, _)| *start == self.len)
        })
    }

    /// Runs `f` on the skip trajectory of the current position, computing it if needed.
    fn with_trajectory<T>(&self, f: impl FnOnce(&[(usize, usize)]) -> T) -> T {
        let mut cache = self.skip_cache.borrow_mut();
        if cache.is_empty() {
            self.skip_trajectory(&mut cache);
        }
        f(&cache)
    }

    /// Returns where unexpected text starts: after any ignored text, unless nothing follows it.
    fn error_start(&self) -> usize {
        self.with_trajectory(|trajectory| match trajectory.last() {
            Some((start, _)) if *start < self.len => *start,
            _ => self.start,
        })
    }

    /// Returns a `^` marker padded to line up with the column that errors are reported at.
    pub(crate) fn caret(&self) -> String {
        let prefix = &self.text[..self.error_start()];
        let segment = prefix.rsplit('\n').next().unwrap_or_default();
        let mut caret: String = segment
            .chars()
            .map(|ch| match ch {
                '\t' => "\t",
                ch if is_wide(ch) => "  ",
                _ => " ",
            })
            .collect();
        caret.push('^');
        caret
    }

    /// Returns the byte offset that errors are reported at.
    pub(crate) fn get_start(&self) -> usize {
        self.error_start()
    }

    /// Returns the `(line, column)` pair that errors are reported at.
    pub(crate) fn get_line_column(&self) -> (usize, usize) {
        self.line_column(self.error_start())
    }

    /// Returns the next word and the first of the `expected` terminals that would match it if it
    /// were not reserved.
    pub(crate) fn reserved_word<'d>(
        &self,
        expected: impl IntoIterator<Item = &'d Arc<TerminalDef>>,
    ) -> Option<(String, String)> {
        let text = &self.text[self.error_start()..];
        expected.into_iter().find_map(|def| {
            let word = def.reserved_word(text, self.thread)?;
            Some((word.to_string(), def.display_name()))
        })
    }

    /// Returns the original tokenizer input text.
    pub(crate) fn get_text(&self) -> &str {
        &self.text
    }

    /// Runs `f` on what follows the token that `terminal` matches at the cursor, if it matches.
    pub(crate) fn look_past<T>(
        &self,
        terminal: &TerminalDef,
        f: impl FnOnce(LookAhead) -> T,
    ) -> Option<T> {
        let probe = self.probe(terminal)?;
        let mut next = self.clone();
        next.commit_position(probe.next_start, probe.next_line);
        Some(next.look_ahead(f))
    }

    /// Goes back to the start of the text.
    pub(crate) fn restart(&mut self) {
        self.commit_position(0, 0);
        self.empty_matches = 0;
    }

    /// Advances the cursor to `(next_start, next_line)` and invalidates the skip cache.
    pub(crate) fn commit_position(&mut self, next_start: usize, next_line: usize) {
        self.empty_matches = if next_start == self.start {
            self.empty_matches + 1
        } else {
            0
        };
        self.start = next_start;
        self.line = next_line;
        // Cursor moved -- the cached skip trajectory no longer applies.
        self.skip_cache.get_mut().clear();
    }

    /// Builds an owned token over the shared source buffer (cheap `Arc` refcount bumps only).
    pub(crate) fn build_token(
        &self,
        start: usize,
        end: usize,
        line: usize,
        terminal: &Arc<Symbol>,
        is_dropped: bool,
    ) -> Token {
        let mut token = Token::new(self.text.clone(), start, end, line, terminal.clone());
        token.terminal_is_hidden |= is_dropped;
        token
    }

    /// Builds the probe trajectory from `self.start`: every `(offset, line)` at which a
    /// terminal is attempted, walking forward past leading ignored terminals. Mirrors the
    /// original per-call skip loop exactly, but is computed once and cached in `trajectory`.
    fn skip_trajectory(&self, trajectory: &mut Vec<(usize, usize)>) {
        let mut start = self.start;
        let mut line = self.line;

        loop {
            trajectory.push((start, line));

            let skipped = self.ignored_at(start);
            if skipped == 0 {
                break;
            }
            line += count_newlines(&self.text[start..start + skipped]);
            start += skipped;
        }
    }

    /// Returns the length of the longest ignored terminal at `start`, or 0 if there is none.
    fn ignored_at(&self, start: usize) -> usize {
        let rest = &self.text[start..];
        self.ignore_terminals
            .iter()
            .filter_map(|term_def| term_def.capture(rest, self.thread))
            .map(|(end, _)| end)
            .max()
            .unwrap_or(0)
    }

    /// Finds the only position that matters for terminals that start with the bytes that
    /// `can_start` accepts. Returns `None` if there may be several.
    #[inline]
    fn only_position(&self, can_start: impl Fn(Option<u8>) -> bool) -> Option<(usize, usize)> {
        let (mut start, mut line) = self.position();
        loop {
            let byte = self.text.as_bytes().get(start).copied();
            let is_ignored = match &self.ignored_bytes {
                Some(ignored) => byte.is_some_and(|byte| ignored.contains(byte)),
                None => true,
            };
            if !is_ignored {
                return Some((start, line));
            }
            if can_start(byte) {
                return None;
            }
            let skipped = self.ignored_at(start);
            if skipped == 0 {
                return Some((start, line));
            }
            line += count_newlines(&self.text[start..start + skipped]);
            start += skipped;
        }
    }

    fn line_column(&self, location: usize) -> (usize, usize) {
        let prefix = &self.text[..location];
        let line = prefix.chars().filter(|ch| *ch == '\n').count() + 1;
        let column = prefix
            .rsplit('\n')
            .next()
            .map(|segment| segment.chars().count() + 1)
            .unwrap_or(1);
        (line, column)
    }

    /// Runs `f` on what follows the cursor, to look for several terminals. `f` must not use the
    /// tokenizer itself.
    pub(crate) fn look_ahead<T>(&self, f: impl FnOnce(LookAhead) -> T) -> T {
        self.with_trajectory(|positions| {
            f(LookAhead {
                text: &self.text,
                thread: self.thread,
                positions,
            })
        })
    }

    /// Probes for the terminal that `only_terminal` returns for the next byte that is not ignored.
    ///
    /// Returns `None` if other positions or terminals have to be considered, or if the terminal
    /// does not match any text. `can_start` tells which bytes any terminal can start with.
    #[inline]
    pub(crate) fn probe_only<'a>(
        &self,
        can_start: impl Fn(Option<u8>) -> bool,
        only_terminal: impl Fn(u8) -> Option<OnlyTerminal<'a>>,
    ) -> Option<(usize, TokenProbe)> {
        let (start, line) = self.only_position(can_start)?;
        match only_terminal(*self.text.as_bytes().get(start)?)? {
            OnlyTerminal::Byte(id) => {
                let probe = TokenProbe {
                    start,
                    line,
                    next_start: start + 1,
                    next_line: line,
                    // There is no other match to compare it with.
                    priority: 0,
                };
                Some((id, probe))
            }
            OnlyTerminal::Other(id, terminal) => {
                let (length, _) = terminal.capture_rest(&self.text[start..], self.thread)?;
                let probe = terminal.probe_of(&self.text, start, length, line);
                (length > 0).then_some((id, probe))
            }
        }
    }

    /// Probes for `terminal` at the current cursor without allocating a `Token`.
    ///
    /// Returns the match offsets and metadata, or `None` if the terminal does not match.
    pub(crate) fn probe(&self, terminal: &TerminalDef) -> Option<TokenProbe> {
        self.look_ahead(|ahead| ahead.probe(terminal))
    }
}

/// Holds the symbol-to-[`TerminalDef`] lookup table used to configure a [`Tokenizer`].
#[derive(Debug)]
pub(crate) struct LexerConf {
    sym_terminal_def: Arc<FxHashMap<Arc<Symbol>, Arc<TerminalDef>>>,
}

impl LexerConf {
    /// Creates lexer configuration from terminal definitions.
    pub fn new(terminals: Vec<Arc<TerminalDef>>) -> Self {
        let it = terminals
            .iter()
            .map(|terminal_def| (terminal_def.name.clone(), terminal_def.clone()));
        let sym_terminal_def = FxHashMap::from_iter(it);

        Self {
            sym_terminal_def: Arc::new(sym_terminal_def),
        }
    }

    /// Returns the [`TerminalDef`] registered for `name`, or `None` if unknown.
    pub(crate) fn get_terminal_def(&self, name: &Arc<Symbol>) -> Option<&Arc<TerminalDef>> {
        self.sym_terminal_def.get(name)
    }

    /// Returns all terminal definitions, in the order of the grammar.
    pub(crate) fn terminals(&self) -> Vec<&Arc<TerminalDef>> {
        let mut terminals: Vec<_> = self.sym_terminal_def.values().collect();
        terminals.sort_by_key(|def| (def.order, def.name.as_str()));
        terminals
    }

    /// Creates a tokenizer over `text` with a provided ignore-symbol set.
    pub fn tokenize(&self, text: &str, ignore_terminals: Arc<[Arc<TerminalDef>]>) -> Tokenizer {
        Tokenizer::new(Arc::<str>::from(text), ignore_terminals)
    }
}

/// Infers whether a symbol name is terminal or non-terminal from casing.
pub fn get_symbol(word: &str) -> Arc<Symbol> {
    if word.chars().any(|x| x.is_ascii_lowercase()) {
        return Arc::new(Symbol::NonTerminal(word.into()));
    }
    Arc::new(Symbol::Terminal(word.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn symbol_helpers_work() {
        let t = Symbol::Terminal("INT".to_string());
        let nt = Symbol::NonTerminal("expr".into());
        assert_eq!(t.as_str(), "INT");
        assert_eq!(nt.get_value(), "expr".to_string());
        assert!(t.is_terminal());
        assert!(!nt.is_terminal());
        assert!(nt.starts_with("ex"));
    }

    #[test]
    fn regex_flag_default_is_expected() {
        let f = RegexFlag::default();
        assert!(!f.i);
        assert!(!f.m);
        assert!(!f.s);
        assert!(f.u);
        assert!(!f.x);
    }

    #[test]
    fn other_threads_get_a_regex_of_their_own() {
        // Only the first pattern needs `fancy_regex`.
        for source in [r"^(?!let\b)[a-z]+", "^[a-z]+"] {
            let regex = LazyRegex::new(source.to_string(), RegexFlag::default());
            let find = || {
                let found = regex.find("letter 1", ThreadKey::current());
                found.map(|found| found.end())
            };
            assert_eq!(find(), Some(6));
            assert!(regex.others.get().is_none());

            // The second thread can take over the place of the first.
            for _ in 0..2 {
                std::thread::scope(|scope| {
                    scope.spawn(|| {
                        for uses in 1..=OtherRegex::MAX_USES + 1 {
                            assert_eq!(find(), Some(6));
                            let other = regex.others.get().unwrap().0.borrow();
                            assert_eq!(other.thread, ThreadKey::current());
                            assert_eq!(other.uses, uses.min(OtherRegex::MAX_USES));
                        }
                    });
                });
            }
        }
    }

    #[test]
    fn terminal_def_with_string_and_regex_capture() {
        let st = TerminalDef::with_string("PLUS", "+", 0);
        let rg = TerminalDef::with_regex("INT", r"\d+", RegexFlag::default(), 0);

        assert_eq!(st.get_name().as_ref().as_str(), "PLUS");
        assert_eq!(st.capture("+1", ThreadKey::current()).unwrap().0, 1);
        assert_eq!(rg.capture("123abc", ThreadKey::current()).unwrap().0, 3);
    }

    #[test]
    fn first_bytes_never_rule_out_a_match() {
        let flags = |text: &str| RegexFlag {
            i: text.contains('i'),
            m: text.contains('m'),
            s: text.contains('s'),
            u: !text.contains('a'),
            x: text.contains('x'),
        };
        let patterns = [
            (r"\d+", ""),
            (r"\d+", "a"),
            (r"\w+", ""),
            (r"\w+", "a"),
            (r"[^a-z]", ""),
            (r"[^\x00-\x7F]+", ""),
            (r".", ""),
            (r".", "s"),
            (r"k|ß|straße", "i"),
            (r"select\b", "i"),
            (r"a*b?", ""),
            (r"a*b?c", ""),
            (r"(a|)(b|c)", ""),
            (r"(?:-|\+)?\d{1,3}", ""),
            (r"^$\n?x", "m"),
            (r"\bfoo|\Bé", ""),
            (r"(?!if)[a-z]+", ""),
            (r"(?=[a-c])\w", ""),
            (r"(?<!x)y", ""),
            (r"(a)\1", ""),
            (r"(?>a+)b", ""),
            (r"a++b", ""),
            (r"\h+", ""),
            (r"(?i)k(?-i)x", ""),
            (r" a b # comment", "x"),
            (r"\p{Greek}+|[東-龥]", ""),
        ];
        // Every ASCII character and a few others, alone and in front of text that lets the
        // longer patterns match.
        let starts = (0..128u8)
            .map(char::from)
            .chain("éßſKΩ٣東龥\u{85}\u{2028}😀\u{10FFFF}".chars());
        let texts: Vec<String> = starts
            .flat_map(|ch| {
                ["", "a", "b", "c", "x", "1", "\nx", "oo", "elect", "traße"]
                    .map(|rest| format!("{ch}{rest}"))
            })
            .chain([String::new()])
            .collect();

        for (pattern, flag) in patterns {
            let terminal = TerminalDef::with_regex("T", pattern, flags(flag), 0);
            for text in &texts {
                assert_eq!(
                    terminal.capture(text, ThreadKey::current()),
                    terminal.pattern.capture(text, ThreadKey::current()),
                    "/{pattern}/{flag} on {text:?}"
                );
            }
        }
    }

    #[test]
    fn lookaheads_agree_with_the_regex() {
        let patterns = [
            (r"(?!(if|i|fa)\b)[a-z_]+", ""),
            (r"(?!(if|i|fa)\b)[a-z_]+", "i"),
            (r"(?!if)[a-z]+", ""),
            (r"(?!if\b)\w+", ""),
            (r"(?=i)[a-z]+", ""),
            (r"(?=[^i])\w+", ""),
            (r"[a-z]+(?![a-z_])", ""),
            (r"[a-z]+(?!f)", ""),
            (r"[fi]+(?=a)", ""),
            (r"[fi]+(?= ?a)", ""),
            (r"[fi]+(?=\b)", ""),
            (r"i(?=\b|f)", ""),
            (r"i(?=f\b)", ""),
            (r"(?!if)[fi]+(?!a)", ""),
            (r"(?!i)(?!f)[a-z]+", ""),
            (r"(?!fi|[^i])(i|f)*", ""),
            (r"(?!if\b)[a-z]+|f", ""),
            (r"f|i(?!f)", ""),
            (r"(?i)(?!if)[a-z]+", ""),
            (r"i(?i)f?(?!a)", ""),
            (r"(?!é)\w+", ""),
            (r"(?i:(?!(if|s)\b)[a-z]+)", ""),
            (r"(?i:(?!if)[a-z]+)(?!a)", ""),
            (r"(?s:(?! )(.|\n)(?!a))", ""),
            (r"(?i:(?!if))[a-z]+", ""),
            (r"(?:(?!if)[a-z]+)?f", ""),
            (r"(?! i f )[a-z]+", "x"),
            (r"(?!i$)[a-z]+", "m"),
            (r"(?!s)[a-zſ]+", "i"),
        ];
        // All texts of up to five of these characters.
        let mut texts = vec![String::new()];
        let mut from = 0;
        for _ in 0..5 {
            let to = texts.len();
            for index in from..to {
                for ch in "ifa_ éS".chars() {
                    texts.push(format!("{}{ch}", texts[index]));
                }
            }
            from = to;
        }
        texts.extend(["ſ", "sſ", "ifſ", "i\n", "if\nf"].map(str::to_string));

        for (pattern, flag) in patterns {
            let flags = RegexFlag {
                i: flag == "i",
                m: flag == "m",
                x: flag == "x",
                ..RegexFlag::default()
            };
            let terminal = TerminalDef::with_regex("T", pattern, flags, 0);
            for text in &texts {
                assert_eq!(
                    terminal.capture(text, ThreadKey::current()),
                    terminal.pattern.capture(text, ThreadKey::current()),
                    "/{pattern}/{flag} on {text:?}"
                );
            }
        }
    }

    #[test]
    fn names_that_are_not_keywords_do_not_need_the_regex() {
        for pattern in [
            r"(?!(if|else)\b)[a-z]+",
            r"(?i:(?!(if|else)\b)[a-z]+)",
            "[a-z]+(?![a-z0-9_])",
        ] {
            let terminal = TerminalDef::with_regex("NAME", pattern, RegexFlag::default(), 0);
            assert!(terminal.scanner.is_some(), "{pattern}");
            let Lookaheads { before, after } = &terminal.lookaheads;
            assert!(before.is_some() || after.is_some(), "{pattern}");
            assert!(!terminal.can_start_with(Some(b'1')), "{pattern}");
        }
    }

    #[test]
    fn first_bytes_are_known_only_for_patterns_that_need_text() {
        let first =
            |pattern: &str| FirstBytes::of_regex(&parse_regex(pattern, &RegexFlag::default())?);

        let number = first(r"^(?:-?\d+)").unwrap();
        assert!(number.contains(b'-') && number.contains(b'7'));
        assert!(!number.contains(b'"') && !number.contains(b' '));

        assert!(first(r"^(?:a*)").is_none());
        assert!(first(r"^(?:(?!if)[a-z]+)").is_none());
        assert!(FirstBytes::of_literal("").is_none());
    }

    #[test]
    fn token_new_sets_fields() {
        let tk = Token::new(
            Arc::<str>::from("xabc"),
            1,
            4,
            2,
            Arc::new(Symbol::Terminal("ID".to_string())),
        );
        assert_eq!(tk.word(), "abc");
        assert_eq!(tk.start, 1);
        assert_eq!(tk.end, 4);
        assert_eq!(tk.line, 2);
    }

    #[test]
    fn token_accessors_and_terminal_name_work() {
        let tk = Token::new(
            Arc::<str>::from("alpha beta"),
            6,
            10,
            3,
            Arc::new(Symbol::Terminal("WORD".to_string())),
        );

        assert_eq!(tk.start(), 6);
        assert_eq!(tk.end(), 10);
        assert_eq!(tk.line(), 3);
        assert_eq!(tk.terminal(), "WORD".to_string());
        assert_eq!(tk.word(), "beta");
    }

    #[test]
    fn token_word_falls_back_to_source_for_invalid_bounds() {
        let reversed = Token::new(
            Arc::<str>::from("hello"),
            4,
            2,
            0,
            Arc::new(Symbol::Terminal("TEXT".to_string())),
        );
        let beyond_end = Token::new(
            Arc::<str>::from("hello"),
            0,
            10,
            0,
            Arc::new(Symbol::Terminal("TEXT".to_string())),
        );

        assert_eq!(reversed.word(), "hello");
        assert_eq!(beyond_end.word(), "hello");
    }

    #[test]
    fn token_display_contains_core_metadata() {
        let tk = Token::new(
            Arc::<str>::from("sum"),
            0,
            3,
            1,
            Arc::new(Symbol::Terminal("IDENT".to_string())),
        );

        assert_eq!(
            tk.to_string(),
            "Token { word: sum, start: 0, end: 3, line: 1, terminal: Terminal(IDENT)  }"
        );
    }

    #[test]
    fn token_equality_depends_on_word_line_and_terminal() {
        let lhs = Token::new(
            Arc::<str>::from("abc def"),
            0,
            3,
            2,
            Arc::new(Symbol::Terminal("IDENT".to_string())),
        );
        let same = Token::new(
            Arc::<str>::from("abc xyz"),
            0,
            3,
            2,
            Arc::new(Symbol::Terminal("IDENT".to_string())),
        );
        let different_line = Token::new(
            Arc::<str>::from("abc def"),
            0,
            3,
            4,
            Arc::new(Symbol::Terminal("IDENT".to_string())),
        );
        let different_terminal = Token::new(
            Arc::<str>::from("abc def"),
            0,
            3,
            2,
            Arc::new(Symbol::Terminal("NUMBER".to_string())),
        );

        assert_eq!(lhs, same);
        assert_ne!(lhs, different_line);
        assert_ne!(lhs, different_terminal);
    }

    #[test]
    fn get_symbol_classifies_terminal_vs_non_terminal() {
        let nt = get_symbol("expr");
        let t = get_symbol("INT");
        assert_eq!(nt.as_ref().as_str(), "expr");
        assert_eq!(t.as_ref().as_str(), "INT");
        assert!(!nt.is_terminal());
        assert!(t.is_terminal());
    }

    #[test]
    fn symbol_terminal_starts_with_works() {
        let t = Symbol::Terminal("INT".to_string());
        assert!(t.starts_with("IN"));
        assert!(!t.starts_with("int"));
    }

    #[test]
    fn symbol_display_works_for_both_variants() {
        let term = Symbol::Terminal("INT".to_string());
        let non_term = Symbol::NonTerminal("expr".into());
        assert_eq!(format!("{}", term), "INT");
        assert_eq!(format!("{}", non_term), "expr");
    }

    #[test]
    fn symbol_debug_formats_non_terminal_correctly() {
        let non_term = Symbol::NonTerminal("expr".into());
        assert_eq!(format!("{:?}", non_term), "NonTerminal(expr)");
    }

    #[test]
    fn terminal_def_partial_eq_compares_name_and_value() {
        let a = TerminalDef::with_string("PLUS", "+", 0);
        let b = TerminalDef::with_string("PLUS", "+", 0);
        let different_name = TerminalDef::with_string("MINUS", "+", 0);
        let different_value = TerminalDef::with_string("PLUS", "-", 0);
        assert_eq!(a, b);
        assert_ne!(a, different_name);
        assert_ne!(a, different_value);
    }

    #[test]
    fn token_can_be_used_as_hash_map_key() {
        use std::collections::HashSet;
        let source = Arc::<str>::from("hello world");
        let sym = Arc::new(Symbol::Terminal("WORD".to_string()));
        let tok1 = Token::new(source.clone(), 0, 5, 0, sym.clone());
        let tok2 = Token::new(source.clone(), 0, 5, 0, sym.clone());
        let tok3 = Token::new(source.clone(), 6, 11, 0, sym.clone());

        let mut set = HashSet::new();
        set.insert(tok1);
        set.insert(tok2); // duplicate — should not grow the set
        set.insert(tok3);
        assert_eq!(set.len(), 2);
    }
}
