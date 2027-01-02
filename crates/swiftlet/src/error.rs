use std::io;
use thiserror::Error;

/// Returns the 1-based `line` of `text`, which the caret is lined up with.
pub(crate) fn source_line(text: &str, line: usize) -> &str {
    let line = text.split('\n').nth(line.saturating_sub(1));
    line.unwrap_or(text).trim_end_matches('\r')
}

/// Names the word or the character that was not expected.
fn found(unexpected: Option<&str>) -> String {
    unexpected.map_or_else(|| "end of the text".to_string(), |word| format!("{word:?}"))
}

/// Returns the word or the single character that `text` starts with.
fn first_word(text: &str) -> &str {
    /// A longer word is cut, since the message shows the line as well.
    const MAX_CHARS: usize = 30;

    let word = text.chars().take_while(|ch| is_word_char(*ch));
    let chars = word.take(MAX_CHARS).count().max(1);
    let end = text.char_indices().nth(chars);
    &text[..end.map_or(text.len(), |(index, _)| index)]
}

fn is_word_char(ch: char) -> bool {
    ch.is_alphanumeric() || ch == '_'
}

/// Describes what could have come next. Nothing can once the start rule is complete.
fn expectation(names: &[String]) -> String {
    /// A longer list would bury the rest of the message.
    const MAX_NAMES: usize = 12;

    let mut names: Vec<&str> = names.iter().map(String::as_str).collect();
    // Every algorithm finds them in a different order. Strings come first.
    names.sort_unstable();
    names.dedup();
    if names.len() > MAX_NAMES {
        let more = names.len() - MAX_NAMES + 1;
        return format!("{} or {more} others", names[..MAX_NAMES - 1].join(", "));
    }
    match names.split_last() {
        None => "the end of the text".to_string(),
        Some((last, [])) => last.to_string(),
        Some((last, others)) => format!("{} or {last}", others.join(", ")),
    }
}

/// Suggests how to fix a text, or the grammar, if the cause of an error is likely.
fn text_hint(word: &str, names: &[String]) -> Option<String> {
    if word.starts_with([' ', '\t']) {
        return Some(
            "the grammar does not allow a space here. If spaces have no meaning, \
ignore them with `%import WS` and `%ignore WS`."
                .to_string(),
        );
    }
    let length = word.chars().count();
    if length < 2 || !word.chars().all(is_word_char) {
        return None;
    }
    let lower = word.to_lowercase();
    let keywords = names.iter().filter_map(|name| {
        let keyword = name.strip_prefix('"')?.strip_suffix('"')?;
        keyword.chars().all(is_word_char).then_some(keyword)
    });
    let (distance, keyword) = keywords
        .map(|keyword| (distance(&lower, &keyword.to_lowercase()), keyword))
        .min()?;
    if distance == 0 {
        // The word is the keyword itself if only the text after it is wrong.
        return (word != keyword).then(|| {
            format!("did you mean {keyword:?}? The grammar tells upper and lower case apart.")
        });
    }
    let is_close = distance <= length.min(keyword.chars().count()) / 3;
    is_close.then(|| format!("did you mean {keyword:?}?"))
}

/// Counts the characters to add, remove, replace or swap with the next one to get from `a` to `b`.
fn distance(a: &str, b: &str) -> usize {
    let (a, b): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
    let mut before: Vec<usize> = Vec::new();
    let mut last: Vec<usize> = (0..=b.len()).collect();
    for i in 1..=a.len() {
        let mut row = vec![i];
        for j in 1..=b.len() {
            let replaced = last[j - 1] + usize::from(a[i - 1] != b[j - 1]);
            let mut best = replaced.min(last[j] + 1).min(row[j - 1] + 1);
            if i > 1 && j > 1 && a[i - 1] == b[j - 2] && a[i - 2] == b[j - 1] {
                best = best.min(before[j - 2] + 1);
            }
            row.push(best);
        }
        before = std::mem::replace(&mut last, row);
    }
    last[b.len()]
}

/// Writes a hint on a line of its own.
fn hint_line(hint: Option<String>) -> String {
    hint.map_or_else(String::new, |hint| format!("\nHint: {hint}"))
}

/// More about an error in a text. [`SwiftletError`] has methods to read it.
#[derive(Debug)]
pub struct Details {
    /// What could have come next, as the grammar writes it: `"+"`, `NUMBER` or `/[a-z]+/`.
    pub(crate) expected_names: Vec<String>,
    /// Whether the text ended too early, apart from text that the grammar ignores.
    pub(crate) is_at_end: bool,
    /// The word that does not fit and the terminal that `%reserve` keeps it out of, if that is why.
    pub(crate) reserved: Option<(String, String)>,
    /// What `%indent` has to do with the error.
    pub(crate) indentation: Option<Indentation>,
}

/// How the indentation of a line does not match the grammar.
#[derive(Debug)]
pub(crate) enum Indentation {
    /// The terminal for the start of a block does not fit.
    Deeper(String),
    /// The terminal for the end of a block does not fit.
    Back(String),
    /// Only the start of a block would fit.
    Missing,
}

/// The hint for [`ParseError::Unindent`].
const UNINDENT_HINT: &str = "this line has to start in the same column as an earlier line whose \
block has not ended.";

impl Details {
    /// Returns the word or the character at `location`, or `None` if the text ends there.
    fn unexpected<'a>(&'a self, text: &'a str, location: usize) -> Option<&'a str> {
        if let Some(Indentation::Deeper(name) | Indentation::Back(name)) = &self.indentation {
            return Some(name);
        }
        let rest = text.get(location..)?;
        (!self.is_at_end && !rest.is_empty()).then(|| first_word(rest))
    }

    fn hint(&self, text: &str, location: usize) -> Option<String> {
        if let Some(indentation) = &self.indentation {
            let hint = match indentation {
                Indentation::Deeper(_) => {
                    "this line is indented too far, because no block can start here."
                }
                Indentation::Back(_) => {
                    "this line is indented less than the one before, but the block is not complete."
                }
                Indentation::Missing => {
                    "a block has to start here, with a line that is indented more than the one before."
                }
            };
            return Some(hint.to_string());
        }
        let word = self.unexpected(text, location)?;
        if let Some((word, terminal)) = &self.reserved {
            return Some(format!(
                "{word:?} is a reserved word, so it is not a {terminal}."
            ));
        }
        text_hint(word, &self.expected_names)
    }
}

/// Errors produced while loading or transforming grammars.
#[non_exhaustive]
#[derive(Debug, Error)]
pub enum GrammarError {
    #[error("Failed to parse grammar: {0}")]
    Parse(String),
    #[error("Rule '{0}' is used, but production rules are not defined.")]
    RuleProductionNotFound(String),
    /// A rule matches no text, because every alternative needs a rule that never finishes,
    /// as in `a: a "x"`.
    #[error(
        "Rule '{0}' can never match: each of its alternatives leads to endless recursion. \
Add an alternative that ends it."
    )]
    NonProductiveRule(String),
}

/// Errors produced while tokenizing parser input.
#[non_exhaustive]
#[derive(Debug, Error)]
pub enum LexerError {
    #[error(
        "Failed to parse at position {location} (line {line}, column {column}): \
unexpected {}. Expected {}.\n{}\n{caret}{}",
        found(details.unexpected(text, *location)),
        expectation(&details.expected_names),
        source_line(text, *line),
        hint_line(details.hint(text, *location))
    )]
    #[non_exhaustive]
    Tokenization {
        location: usize,
        line: usize,
        column: usize,
        /// The strings and regexes that could have come next.
        expected: Vec<String>,
        details: Box<Details>,
        text: String,
        caret: String,
    },
    #[error("Tokenization State Error: Something went wrong at state {0}")]
    State(String),
}

/// Errors produced while constructing parse tables or parsing token streams.
#[non_exhaustive]
#[derive(Debug, Error)]
pub enum ParseError {
    /// A shift-reduce or reduce-reduce conflict was found in the grammar.
    ///
    /// `description` says what comes before the conflict, which terminal is next, and what the
    /// parser could do there. `hint` suggests how to settle it. For full detail, rebuild with
    /// `debug: true`.
    #[error("Parser conflict: {description}.\nHint: {hint}")]
    #[non_exhaustive]
    Conflict { description: String, hint: String },
    #[error("Didn't find transition for non-terminal: {0:?}")]
    Transition(String),
    #[error(
        "Failed to parse at position {location} (line {line}, column {column}): \
unexpected {}. Expected {}.\n{}\n{caret}{}",
        found(details.unexpected(text, *location)),
        expectation(&details.expected_names),
        source_line(text, *line),
        hint_line(details.hint(text, *location))
    )]
    #[non_exhaustive]
    FailedToParse {
        location: usize,
        line: usize,
        column: usize,
        /// The strings and regexes that could have come next.
        expected: Vec<String>,
        details: Box<Details>,
        text: String,
        caret: String,
    },
    /// A line goes back to an indentation that no open block has. Only grammars with `%indent`
    /// have this error.
    #[error(
        "Failed to parse at position {location} (line {line}, column {column}): \
unindent does not match any outer level.\n{}\n{caret}\nHint: {UNINDENT_HINT}",
        source_line(text, *line)
    )]
    #[non_exhaustive]
    Unindent {
        location: usize,
        line: usize,
        column: usize,
        text: String,
        caret: String,
    },
    #[error("Didn't find any rule for word: \"{0}\" in the given grammar.")]
    RuleNotFound(String),
    /// The parse was stopped by [`ParserConfig::max_memory`](crate::ParserConfig::max_memory).
    #[error(
        "Parsing needs more memory than the limit of {limit} bytes. \
The text is too long, or the grammar allows too many ways to read it."
    )]
    MemoryLimit { limit: usize },
    /// The text left out a `[...]` of the grammar. With `maybe_placeholders`, the actions need the
    /// method [`missing`](crate::actions::Actions::missing) then.
    #[error(
        "The text leaves out an optional part, and the actions have no value for it. \
Add the method `missing` to them, or turn off `maybe_placeholders`."
    )]
    NoValueForMissing,
}

/// Public crate-level error type returned by Swiftlet APIs.
#[non_exhaustive]
#[derive(Debug, Error)]
pub enum SwiftletError {
    #[error(transparent)]
    Grammar(#[from] GrammarError),
    #[error("Failed to read grammar file '{path}': {source}")]
    GrammarFileReadError { path: String, source: io::Error },
    #[error(transparent)]
    Lexer(#[from] LexerError),
    #[error(transparent)]
    Parse(#[from] ParseError),
}

impl SwiftletError {
    /// Returns the text, the location and the details of an error in a text.
    fn in_text(&self) -> Option<(&str, usize, &Details)> {
        match self {
            Self::Parse(ParseError::FailedToParse {
                text,
                location,
                details,
                ..
            })
            | Self::Lexer(LexerError::Tokenization {
                text,
                location,
                details,
                ..
            }) => Some((text, *location, details)),
            _ => None,
        }
    }

    /// Returns a suggestion for how to fix the text or the grammar, if there is one.
    ///
    /// The message of the error already has it. This is for programs that write their own.
    pub fn hint(&self) -> Option<String> {
        if let Self::Parse(ParseError::Conflict { hint, .. }) = self {
            return Some(hint.clone());
        }
        if let Self::Parse(ParseError::Unindent { .. }) = self {
            return Some(UNINDENT_HINT.to_string());
        }
        let (text, location, details) = self.in_text()?;
        details.hint(text, location)
    }

    /// Returns the word or the character that does not match the grammar, or `None` if the text
    /// ended too early or the error is about something else.
    pub fn unexpected(&self) -> Option<&str> {
        let (text, location, details) = self.in_text()?;
        details.unexpected(text, location)
    }

    /// Returns what could have come next in a text that does not match the grammar, as the
    /// grammar writes it: `"+"`, `NUMBER` or `/[a-z]+/`. Empty if the text should have ended.
    pub fn expected_names(&self) -> &[String] {
        self.in_text()
            .map_or(&[], |(_, _, details)| &details.expected_names)
    }

    /// Describes what could have come next in a text that does not match the grammar, such as
    /// `"+", "-" or NUMBER`.
    pub fn expectation(&self) -> Option<String> {
        self.in_text()
            .map(|(_, _, details)| expectation(&details.expected_names))
    }
}
