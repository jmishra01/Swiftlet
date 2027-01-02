//! WebAssembly bindings that power the Swiftlet website playground.
//!
//! [`parse`] returns a JSON string. The tree is sent as a flat, pre-order list of rows with
//! a depth, so that very deep trees need no recursion on either side.

use serde::Serialize;
use std::cell::RefCell;
use swiftlet::ast::Ast;
use swiftlet::error::{LexerError, ParseError, SwiftletError};
use swiftlet::grammar::Algorithm;
use swiftlet::{Ambiguity, ParserConfig, Swiftlet};
use wasm_bindgen::prelude::*;

/// Larger trees are refused, because showing them would freeze the page.
const MAX_ROWS: usize = 100_000;

/// One node of the tree. Offsets are UTF-16 code units, as used by JavaScript strings.
#[derive(Debug, Serialize, PartialEq)]
#[serde(tag = "kind", rename_all = "lowercase")]
enum Row {
    Tree {
        depth: usize,
        name: String,
    },
    Token {
        depth: usize,
        name: String,
        text: String,
        start: usize,
        end: usize,
    },
    /// A part that the text left out.
    Missing {
        depth: usize,
    },
}

/// Which editor an error belongs to, or `Engine` for neither.
#[derive(Debug, Serialize, PartialEq)]
#[serde(rename_all = "lowercase")]
enum Source {
    Grammar,
    Text,
    Engine,
}

#[derive(Debug, Serialize)]
struct Failure {
    source: Source,
    message: String,
    /// UTF-16 offset in the text, when the error points at one.
    offset: Option<usize>,
    line: Option<usize>,
    column: Option<usize>,
    expected: Vec<String>,
}

#[derive(Debug, Serialize)]
#[serde(untagged)]
enum Outcome {
    Parsed { rows: Vec<Row> },
    Failed { error: Failure },
}

thread_local! {
    static LAST_PANIC: RefCell<String> = const { RefCell::new(String::new()) };
}

/// Records panic messages, because a panic reaches JavaScript only as a bare trap.
#[wasm_bindgen(start)]
pub fn start() {
    std::panic::set_hook(Box::new(|info| {
        let message = info
            .payload()
            .downcast_ref::<String>()
            .cloned()
            .or_else(|| info.payload().downcast_ref::<&str>().map(|s| s.to_string()))
            .unwrap_or_else(|| info.to_string());
        LAST_PANIC.with(|last| *last.borrow_mut() = message);
    }));
}

/// Returns the message of the last panic, or an empty string.
#[wasm_bindgen]
pub fn last_panic() -> String {
    LAST_PANIC.with(|last| last.borrow().clone())
}

/// Parses `text` with `grammar` and returns the outcome as JSON. `algorithm` is `earley`, `clr` or
/// `lalr`. Without `keep_all_tokens`, strings written in a rule are left out of the tree. With
/// `maybe_placeholders`, the tree shows where a `[...]` is missing.
#[wasm_bindgen]
pub fn parse(
    grammar: &str,
    text: &str,
    start: &str,
    algorithm: &str,
    explicit: bool,
    keep_all_tokens: bool,
    maybe_placeholders: bool,
) -> String {
    let result = parse_algorithm(algorithm).and_then(|algorithm| {
        let config = ParserConfig::default()
            .start(start.to_string())
            .algorithm(algorithm)
            .ambiguity(if explicit {
                Ambiguity::Explicit
            } else {
                Ambiguity::Resolve
            })
            .keep_all_tokens(keep_all_tokens)
            .maybe_placeholders(maybe_placeholders);
        run(grammar, text, config)
    });
    let outcome = match result {
        Ok(rows) => Outcome::Parsed { rows },
        Err(error) => Outcome::Failed { error },
    };
    serde_json::to_string(&outcome).expect("the outcome contains only strings and numbers")
}

fn parse_algorithm(name: &str) -> Result<Algorithm, Failure> {
    match name {
        "earley" => Ok(Algorithm::Earley),
        "clr" => Ok(Algorithm::CLR),
        "lalr" => Ok(Algorithm::LALR),
        _ => Err(Failure {
            source: Source::Engine,
            ..grammar_failure(format!("There is no algorithm named \"{name}\""))
        }),
    }
}

fn run(grammar: &str, text: &str, config: ParserConfig) -> Result<Vec<Row>, Failure> {
    let offsets = utf16_offsets(text);
    let ast = Swiftlet::from_str(grammar)
        // Anything that fails while loading is about the grammar, even a position.
        .map_err(|error| grammar_failure(error.to_string()))?
        .parser(config)
        .parse(text)
        .map_err(|error| failure(error, &offsets))?;
    let rows = flatten(&ast, &offsets);
    // Otherwise a deep tree overflows the stack, and the page has to be reloaded.
    ast.drop_deep();
    rows.ok_or_else(|| Failure {
        source: Source::Engine,
        ..grammar_failure(format!(
            "The tree has more than {MAX_ROWS} nodes, too many to show"
        ))
    })
}

/// Maps every byte offset of `text`, its end included, to a UTF-16 offset.
fn utf16_offsets(text: &str) -> Vec<usize> {
    let mut offsets = Vec::with_capacity(text.len() + 1);
    let mut units = 0;
    for ch in text.chars() {
        offsets.extend(std::iter::repeat_n(units, ch.len_utf8()));
        units += ch.len_utf16();
    }
    offsets.push(units);
    offsets
}

fn at(offsets: &[usize], byte: usize) -> usize {
    offsets[byte.min(offsets.len() - 1)]
}

/// Lists the nodes in reading order, or returns `None` if there are more than [`MAX_ROWS`].
fn flatten(ast: &Ast, offsets: &[usize]) -> Option<Vec<Row>> {
    let mut rows = Vec::new();
    let mut pending = vec![(ast, 0)];
    while let Some((node, depth)) = pending.pop() {
        if rows.len() == MAX_ROWS {
            return None;
        }
        match node {
            Ast::Token(token) => rows.push(Row::Token {
                depth,
                name: token.terminal().to_string(),
                text: token.word().to_string(),
                start: at(offsets, token.start()),
                end: at(offsets, token.end()),
            }),
            Ast::Missing => rows.push(Row::Missing { depth }),
            Ast::Tree(name, children) => {
                rows.push(Row::Tree {
                    depth,
                    name: name.to_string(),
                });
                pending.extend(children.iter().rev().map(|child| (child, depth + 1)));
            }
        }
    }
    Some(rows)
}

fn grammar_failure(message: String) -> Failure {
    Failure {
        source: Source::Grammar,
        message,
        offset: None,
        line: None,
        column: None,
        expected: Vec::new(),
    }
}

fn failure(error: SwiftletError, offsets: &[usize]) -> Failure {
    let hint = error.hint();
    let is_at_end = error.unexpected().is_none();
    let is_unindent = matches!(error, SwiftletError::Parse(ParseError::Unindent { .. }));
    let mut expected = error.expected_names().to_vec();
    match error {
        SwiftletError::Lexer(LexerError::Tokenization {
            location,
            line,
            column,
            ..
        })
        | SwiftletError::Parse(
            ParseError::FailedToParse {
                location,
                line,
                column,
                ..
            }
            | ParseError::Unindent {
                location,
                line,
                column,
                ..
            },
        ) => {
            expected.sort();
            expected.dedup();
            let message = if is_unindent {
                "The indentation of this line does not match any outer level"
            } else if is_at_end {
                "The text ended before the parser was finished"
            } else if expected.is_empty() {
                "The text should have ended here"
            } else {
                "The text does not match the grammar here"
            };
            Failure {
                source: Source::Text,
                message: hint.map_or_else(
                    || message.to_string(),
                    |hint| format!("{message}\nHint: {hint}"),
                ),
                offset: Some(at(offsets, location)),
                line: Some(line),
                column: Some(column),
                expected,
            }
        }
        // Conflicts and missing rules only show up here, but the grammar is what needs fixing.
        SwiftletError::Parse(ParseError::Conflict {
            description, hint, ..
        }) => grammar_failure(format!(
            "The grammar has a conflict: {description}.\nHint: {hint}"
        )),
        SwiftletError::Parse(ParseError::RuleNotFound(rule)) => {
            grammar_failure(format!("The grammar has no rule named \"{rule}\""))
        }
        other => grammar_failure(other.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(
        grammar: &str,
        text: &str,
        start: &str,
        algorithm: Algorithm,
        explicit: bool,
        keep_all_tokens: bool,
    ) -> Result<Vec<Row>, Failure> {
        let config = ParserConfig::default()
            .start(start.to_string())
            .algorithm(algorithm)
            .ambiguity(if explicit {
                Ambiguity::Explicit
            } else {
                Ambiguity::Resolve
            })
            .keep_all_tokens(keep_all_tokens);
        super::run(grammar, text, config)
    }

    const GRAMMAR: &str = r#"
        start: expr
        expr: expr "+" INT -> add
            | INT
        %import (WS, INT)
        %ignore WS
        "#;

    #[test]
    fn deep_trees_do_not_overflow_the_stack() {
        for depth in [30_000, 60_000] {
            let text = format!("{}x{}", "(".repeat(depth), ")".repeat(depth));
            let parse = move || {
                let grammar = r#"start: "(" start ")" | "x""#;
                run(grammar, &text, "start", Algorithm::LALR, false, true).is_ok()
            };
            // Web pages have a small stack as well.
            let thread = std::thread::Builder::new().stack_size(512 * 1024);
            let has_all_rows = thread.spawn(parse).unwrap().join().unwrap();
            assert_eq!(has_all_rows, 3 * depth < MAX_ROWS);
        }
    }

    #[test]
    fn rows_are_in_reading_order() {
        for algorithm in [Algorithm::Earley, Algorithm::CLR, Algorithm::LALR] {
            let rows = run(GRAMMAR, "1 + 23", "start", algorithm.clone(), false, true).unwrap();
            let seen: Vec<_> = rows
                .iter()
                .map(|row| match row {
                    Row::Tree { depth, name } => (*depth, name.as_str()),
                    Row::Token { depth, text, .. } => (*depth, text.as_str()),
                    Row::Missing { depth } => (*depth, "None"),
                })
                .collect();
            assert_eq!(
                seen,
                [
                    (0, "start"),
                    (1, "add"),
                    (2, "expr"),
                    (3, "1"),
                    (2, "+"),
                    (2, "23")
                ]
            );
        }
    }

    #[test]
    fn strings_in_rules_can_be_left_out() {
        for algorithm in [Algorithm::Earley, Algorithm::CLR, Algorithm::LALR] {
            let rows = run(GRAMMAR, "1 + 23", "start", algorithm, false, false).unwrap();
            let words: Vec<_> = rows
                .iter()
                .filter_map(|row| match row {
                    Row::Token { text, .. } => Some(text.as_str()),
                    Row::Tree { .. } | Row::Missing { .. } => None,
                })
                .collect();
            assert_eq!(words, ["1", "23"]);
        }
    }

    #[test]
    fn missing_parts_can_be_shown() {
        let json = parse(
            "start: \"x\" [\"y\"]",
            "x",
            "start",
            "lalr",
            false,
            true,
            true,
        );
        assert!(json.contains(r#"{"kind":"missing","depth":1}"#), "{json}");
    }

    #[test]
    fn offsets_count_utf16_units() {
        let rows = run(
            "start: /.+?(?=b)/ \"b\"",
            "é😀b",
            "start",
            Algorithm::Earley,
            false,
            true,
        )
        .unwrap();
        let Some(Row::Token { start, end, .. }) = rows.last() else {
            panic!("expected a token");
        };
        assert_eq!((*start, *end), (3, 4));
    }

    #[test]
    fn text_errors_point_into_the_text() {
        for algorithm in [Algorithm::Earley, Algorithm::CLR, Algorithm::LALR] {
            let error = run(GRAMMAR, "1 + x", "start", algorithm.clone(), false, true).unwrap_err();
            assert_eq!(error.source, Source::Text);
            assert_eq!(error.offset, Some(4));
            assert_eq!((error.line, error.column), (Some(1), Some(5)));

            let unfinished =
                run(GRAMMAR, "1 + ", "start", algorithm.clone(), false, true).unwrap_err();
            assert!(unfinished.message.contains("ended before"));
        }
    }

    #[test]
    fn wrong_indentation_is_an_error_in_the_text() {
        let grammar = "start: item+\nitem: \"é\" _NL [_INDENT item+ _DEDENT]\n_NL: /\\n/\n\
%indent _NL _INDENT _DEDENT\n%ignore \" \"";
        let text = "é\n  é\n é";
        let error = run(grammar, text, "start", Algorithm::LALR, false, true).unwrap_err();
        assert!(matches!(error.source, Source::Text));
        assert_eq!(
            (error.offset, error.line, error.column),
            (Some(7), Some(3), Some(2))
        );
        assert!(error.message.contains("does not match any outer level"));
        assert!(error.expected.is_empty());
    }

    #[test]
    fn conflicts_name_the_rule_and_the_token() {
        let grammar = "start: expr\nexpr: expr \"-\" expr | INT\n%import INT";
        for algorithm in [Algorithm::CLR, Algorithm::LALR] {
            let error = run(grammar, "1-2-3", "start", algorithm, false, true).unwrap_err();
            assert_eq!(error.source, Source::Grammar);
            assert_eq!(
                error.message,
                "The grammar has a conflict: after `expr \"-\" expr` and before \"-\", the parser can \
                 finish `expr -> expr \"-\" expr` (reduce) or read on (shift).\n\
                 Hint: add `%left \"-\"` to the grammar to group from the left, or `%right \"-\"` to \
                 group from the right. Earley accepts this grammar as it is."
            );
        }
    }

    #[test]
    fn huge_trees_are_refused() {
        let grammar = "start: expr\nexpr: expr \"-\" expr | INT\n%import INT";
        let text = ["1"; 11].join("-");
        let error = run(grammar, &text, "start", Algorithm::Earley, true, true).unwrap_err();
        assert_eq!(error.source, Source::Engine);
    }

    #[test]
    fn grammar_errors_are_reported_as_such() {
        let missing_rule = run(GRAMMAR, "1", "nope", Algorithm::Earley, false, true).unwrap_err();
        assert_eq!(missing_rule.source, Source::Grammar);
        let undefined = run(
            "start: missing",
            "1",
            "start",
            Algorithm::Earley,
            false,
            true,
        )
        .unwrap_err();
        assert_eq!(undefined.source, Source::Grammar);
        let malformed = run("start: (", "1", "start", Algorithm::Earley, false, true).unwrap_err();
        assert_eq!(malformed.source, Source::Grammar);
    }
}
