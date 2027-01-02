//! WebAssembly bindings behind the `swiftlet-wasm` npm package.
//!
//! The JavaScript in `js/` wraps this in the public API. Trees cross the boundary as a flat,
//! pre-order list with depths, so that very deep trees need no recursion on either side.
//! Failures are thrown as JSON strings, which the wrapper turns into `SwiftletError`s.

use serde::Serialize;
use std::cell::RefCell;
use swiftlet::ast::Ast;
use swiftlet::error::{LexerError, ParseError, SwiftletError};
use swiftlet::grammar::Algorithm;
use swiftlet::{Ambiguity, ParserConfig, Swiftlet};
use wasm_bindgen::prelude::*;

/// A node: its depth, name and place in the text.
#[derive(Debug, Serialize, PartialEq)]
#[serde(untagged)]
enum Node<'a> {
    /// A token: depth, name, start, end, line, column.
    Token(usize, &'a str, usize, usize, usize, usize),
    /// A tree has its number of children after the same fields.
    Tree(usize, &'a str, usize, usize, usize, usize, usize),
    /// A tree that matched no text.
    Empty(usize, &'a str),
    /// A part that the text left out. Has only a depth.
    Missing([usize; 1]),
}

#[derive(Debug, Serialize, PartialEq, Clone, Copy)]
#[serde(rename_all = "lowercase")]
enum Kind {
    Grammar,
    Syntax,
    Memory,
}

#[derive(Debug, Serialize)]
struct Failure {
    kind: Kind,
    message: String,
    #[serde(flatten)]
    place: Option<Place>,
}

/// A tree and all errors of its text.
#[derive(Debug, Serialize)]
struct Found<'a> {
    nodes: Vec<Node<'a>>,
    errors: Vec<Failure>,
}

#[derive(Debug, Serialize, PartialEq)]
struct Place {
    offset: usize,
    line: usize,
    column: usize,
    expected: Vec<String>,
}

impl From<Failure> for JsValue {
    fn from(failure: Failure) -> Self {
        let json = serde_json::to_string(&failure);
        JsValue::from_str(&json.expect("a failure contains only strings and numbers"))
    }
}

thread_local! {
    static LAST_PANIC: RefCell<String> = const { RefCell::new(String::new()) };
}

/// Records panic messages, because a panic reaches JavaScript only as a bare trap.
#[wasm_bindgen(start)]
pub fn start() {
    std::panic::set_hook(Box::new(|info| {
        LAST_PANIC.with(|last| *last.borrow_mut() = info.to_string());
    }));
}

/// Returns the message of the last panic, or an empty string.
#[wasm_bindgen]
pub fn last_panic() -> String {
    LAST_PANIC.with(|last| last.borrow().clone())
}

/// A parser for one grammar.
#[wasm_bindgen]
pub struct Parser {
    inner: swiftlet::Parser,
}

#[wasm_bindgen]
impl Parser {
    /// Loads a grammar. `algorithm` is "earley", "clr" or "lalr". `imports` has the name and the
    /// text of each grammar that it can import from, one after the other.
    #[wasm_bindgen(constructor)]
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        grammar: &str,
        start: &str,
        algorithm: &str,
        explicit: bool,
        max_memory: Option<f64>,
        keep_all_tokens: bool,
        maybe_placeholders: bool,
        imports: Vec<String>,
    ) -> Result<Parser, JsValue> {
        // This is a whole number. If it does not fit, the largest one is used instead.
        let max_memory = max_memory.map(|bytes| bytes as usize);
        Ok(Self::load(
            grammar,
            start,
            algorithm,
            explicit,
            max_memory,
            keep_all_tokens,
            maybe_placeholders,
            &imports,
        )?)
    }

    /// Parses `text` and returns its nodes as JSON.
    pub fn parse(&self, text: &str) -> Result<String, JsValue> {
        let ast = self.run(text)?;
        let json = serde_json::to_string(&flatten(&ast, &Positions::new(text)));
        // Otherwise a deep tree overflows the stack, and no parser works after that.
        ast.drop_deep();
        Ok(json.expect("nodes contain only strings and numbers"))
    }

    /// Like `parse`, but goes on after errors. Returns an object with the nodes and the errors.
    pub fn parse_all_errors(&self, text: &str, max_errors: usize) -> Result<String, JsValue> {
        let (ast, errors) = self.run_all(text, max_errors)?;
        let json = serde_json::to_string(&Found {
            nodes: flatten(&ast, &Positions::new(text)),
            errors,
        });
        ast.drop_deep();
        Ok(json.expect("nodes and failures contain only strings and numbers"))
    }

    /// Throws if the grammar has a conflict that the algorithm cannot settle.
    pub fn check(&self) -> Result<(), JsValue> {
        Ok(self.conflict()?)
    }
}

impl Parser {
    #[allow(clippy::too_many_arguments)]
    fn load(
        grammar: &str,
        start: &str,
        algorithm: &str,
        explicit: bool,
        max_memory: Option<usize>,
        keep_all_tokens: bool,
        maybe_placeholders: bool,
        imports: &[String],
    ) -> Result<Self, Failure> {
        let imports = imports
            .as_chunks()
            .0
            .iter()
            .map(|[name, text]| (name, text));
        let config = ParserConfig::default()
            .start(start.to_string())
            .algorithm(match algorithm {
                "earley" => Algorithm::Earley,
                "clr" => Algorithm::CLR,
                "lalr" => Algorithm::LALR,
                _ => return Err(in_grammar(format!("Unknown algorithm \"{algorithm}\""))),
            })
            .ambiguity(if explicit {
                Ambiguity::Explicit
            } else {
                Ambiguity::Resolve
            })
            .debug(false)
            .max_memory(max_memory)
            .keep_all_tokens(keep_all_tokens)
            .maybe_placeholders(maybe_placeholders);
        // Whatever fails while loading is about the grammar, even if it has a position.
        let inner = Swiftlet::from_str_with_imports(grammar, imports)
            .map_err(|error| in_grammar(error.to_string()))?
            .parser(config);
        // A parser with a conflict still parses the texts that avoid it, so only a missing start
        // rule and a grammar that needs another algorithm are errors here.
        match inner.check() {
            Err(SwiftletError::Parse(ParseError::RuleNotFound(rule))) => Err(in_grammar(format!(
                "The grammar has no rule named \"{rule}\""
            ))),
            Err(error @ SwiftletError::Grammar(_)) => Err(in_grammar(error.to_string())),
            _ => Ok(Self { inner }),
        }
    }

    fn run(&self, text: &str) -> Result<Ast, Failure> {
        self.inner.parse(text).map_err(|error| failure(error, text))
    }

    fn run_all(&self, text: &str, max_errors: usize) -> Result<(Ast, Vec<Failure>), Failure> {
        let found = self.inner.parse_all_errors(text, max_errors);
        let (ast, errors) = found.map_err(|error| failure(error, text))?;
        let errors = errors.into_iter().map(|error| failure(error, text));
        Ok((ast, errors.collect()))
    }

    fn conflict(&self) -> Result<(), Failure> {
        self.inner.check().map_err(|error| failure(error, ""))
    }
}

/// Converts byte offsets to the UTF-16 offsets, lines and columns that JavaScript editors use.
struct Positions {
    /// The UTF-16 offset of every byte, and of the end.
    units: Vec<usize>,
    /// The UTF-16 offset at which each line starts.
    lines: Vec<usize>,
}

impl Positions {
    fn new(text: &str) -> Self {
        let mut units = Vec::with_capacity(text.len() + 1);
        let mut lines = vec![0];
        let mut unit = 0;
        for ch in text.chars() {
            units.extend(std::iter::repeat_n(unit, ch.len_utf8()));
            unit += ch.len_utf16();
            if ch == '\n' {
                lines.push(unit);
            }
        }
        units.push(unit);
        Self { units, lines }
    }

    fn offset(&self, byte: usize) -> usize {
        self.units[byte.min(self.units.len() - 1)]
    }

    /// Returns the line and column of an offset, both counted from 1.
    fn line_column(&self, offset: usize) -> (usize, usize) {
        let line = self.lines.partition_point(|start| *start <= offset);
        (line, offset - self.lines[line - 1] + 1)
    }
}

fn flatten<'a>(ast: &'a Ast, positions: &Positions) -> Vec<Node<'a>> {
    let mut nodes = Vec::new();
    let mut pending = vec![(ast, 0)];
    while let Some((node, depth)) = pending.pop() {
        let place = node.span().map(|span| {
            let start = positions.offset(span.start);
            let (line, column) = positions.line_column(start);
            (start, positions.offset(span.end), line, column)
        });
        match node {
            Ast::Token(token) => {
                let (start, end, line, column) = place.unwrap_or_default();
                let name = token.terminal();
                nodes.push(Node::Token(depth, name, start, end, line, column));
            }
            Ast::Missing => nodes.push(Node::Missing([depth])),
            Ast::Tree(name, children) => {
                nodes.push(match place {
                    Some((start, end, line, column)) => {
                        Node::Tree(depth, name, start, end, line, column, children.len())
                    }
                    None => Node::Empty(depth, name),
                });
                pending.extend(children.iter().rev().map(|child| (child, depth + 1)));
            }
        }
    }
    nodes
}

fn in_grammar(message: String) -> Failure {
    Failure {
        kind: Kind::Grammar,
        message,
        place: None,
    }
}

fn failure(error: SwiftletError, text: &str) -> Failure {
    let hint = error.hint();
    let found = match error.unexpected() {
        Some(word) => format!("Unexpected {word:?}"),
        None => "Unexpected end of the text".to_string(),
    };
    let wanted = error.expectation().unwrap_or_default();
    match error {
        SwiftletError::Lexer(LexerError::Tokenization {
            location, expected, ..
        })
        | SwiftletError::Parse(ParseError::FailedToParse {
            location, expected, ..
        }) => {
            let expected_text = format!(". Expected {wanted}");
            in_text(text, location, expected, &found, &expected_text, hint)
        }
        SwiftletError::Parse(ParseError::Unindent { location, .. }) => {
            let problem = "Unindent does not match any outer level";
            in_text(text, location, Vec::new(), problem, "", hint)
        }
        SwiftletError::Parse(ParseError::Conflict {
            description, hint, ..
        }) => in_grammar(format!(
            "The grammar has a conflict: {description}.\nHint: {hint}"
        )),
        error @ SwiftletError::Parse(ParseError::MemoryLimit { .. }) => Failure {
            kind: Kind::Memory,
            message: error.to_string(),
            place: None,
        },
        other => in_grammar(other.to_string()),
    }
}

fn in_text(
    text: &str,
    location: usize,
    mut expected: Vec<String>,
    found: &str,
    wanted: &str,
    hint: Option<String>,
) -> Failure {
    expected.sort();
    expected.dedup();
    let positions = Positions::new(text);
    let offset = positions.offset(location);
    let (line, column) = positions.line_column(offset);
    let hint = hint.map_or_else(String::new, |hint| format!("\nHint: {hint}"));
    Failure {
        kind: Kind::Syntax,
        message: format!("{found} at line {line}, column {column}{wanted}{hint}"),
        place: Some(Place {
            offset,
            line,
            column,
            expected,
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const GRAMMAR: &str = "start: WORD+\nWORD: /[^\\s!]+/\n%import WS\n%ignore WS";

    fn load(grammar: &str, algorithm: &str) -> Parser {
        Parser::load(grammar, "start", algorithm, false, None, true, false, &[]).unwrap()
    }

    #[test]
    fn positions_count_utf16_units() {
        let text = "é😀\n😀 b";
        let ast = load(GRAMMAR, "earley").run(text).unwrap();
        let nodes = flatten(&ast, &Positions::new(text));
        assert_eq!(
            nodes,
            [
                Node::Tree(0, "start", 0, 8, 1, 1, 3),
                Node::Token(1, "WORD", 0, 3, 1, 1),
                Node::Token(1, "WORD", 4, 6, 2, 1),
                Node::Token(1, "WORD", 7, 8, 2, 4),
            ]
        );
    }

    #[test]
    fn syntax_errors_have_a_place() {
        for algorithm in ["earley", "clr", "lalr"] {
            let error = load(GRAMMAR, algorithm).run("a\n😀 !").unwrap_err();
            assert_eq!(error.kind, Kind::Syntax);
            let place = error.place.unwrap();
            assert_eq!((place.offset, place.line, place.column), (5, 2, 4));
        }
    }

    #[test]
    fn grammar_errors_are_found_on_loading() {
        for (grammar, start) in [
            ("start: (", "start"),
            ("start: x", "start"),
            (GRAMMAR, "no"),
        ] {
            let error = Parser::load(grammar, start, "earley", false, None, true, false, &[])
                .err()
                .unwrap();
            assert_eq!(error.kind, Kind::Grammar);
        }
    }

    #[test]
    fn conflicts_do_not_prevent_loading() {
        let parser = load("start: e\ne: e \"-\" e | \"1\"", "lalr");
        assert!(parser.run("1-1").is_ok());
        assert_eq!(parser.conflict().unwrap_err().kind, Kind::Grammar);
    }
}
