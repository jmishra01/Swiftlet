use std::io;
use thiserror::Error;

/// Returns the 1-based `line` of `text`, which the caret is lined up with.
pub(crate) fn source_line(text: &str, line: usize) -> &str {
    let line = text.split('\n').nth(line.saturating_sub(1));
    line.unwrap_or(text).trim_end_matches('\r')
}

/// Describes what could have come next. Nothing can once the start rule is complete.
fn expectation(expected: &[String]) -> String {
    if expected.is_empty() {
        "the end of the input.".to_string()
    } else {
        format!("one of: {expected:?}")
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
        "Tokenization failed at text {location} (line {line}, column {column}). Expected {}\n{}\n{caret}",
        expectation(expected),
        source_line(text, *line)
    )]
    Tokenization {
        location: usize,
        line: usize,
        column: usize,
        expected: Vec<String>,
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
    /// A Shift/reduce or reduce/reduce conflict was found in the grammar.
    /// `description` names the possible actions, their rules and the terminal that comes next.
    /// For full detail, rebuild with `debug: true`
    #[error("Parser conflict: {description}\nFor more information, run with debug: true.")]
    Conflict { description: String },
    #[error("Didn't find transition for non-terminal: {0:?}")]
    Transition(String),
    #[error(
        "Failed to parse at position {location} (line {line}, column {column}). \
Expected {}\n{}\n{caret}",
        expectation(expected),
        source_line(text, *line)
    )]
    FailedToParse {
        location: usize,
        line: usize,
        column: usize,
        expected: Vec<String>,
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
