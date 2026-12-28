use std::sync::Arc;
use swiftlet::error::{ParseError, SwiftletError};
use swiftlet::grammar::Algorithm;
use swiftlet::{ParserConfig, Swiftlet};

fn clr_option(start: &str) -> Arc<ParserConfig> {
    Arc::new(
        ParserConfig::default()
            .algorithm(Algorithm::CLR)
            .start(start.to_string()),
    )
}

#[test]
fn clr_returns_conflict_for_ambiguous_grammar() {
    let grammar = r#"
    start: expr
    expr: expr "+" expr
        | INT
    %import (WS, INT)
    %ignore WS
    "#;

    let parser = Swiftlet::from_str(grammar)
        .expect("ambiguous grammar should still build")
        .parser(clr_option("start"));

    let err = parser
        .parse("1 + 2 + 3")
        .expect_err("CLR parse should report a conflict");

    assert!(matches!(
        err,
        SwiftletError::Parse(ParseError::Conflict { .. })
    ));
}

#[test]
fn clr_returns_failed_to_parse_for_unknown_start_token() {
    let grammar = r#"
    start: expr
    expr: INT
    %import (WS, INT)
    %ignore WS
    "#;

    let parser = Swiftlet::from_str(grammar)
        .expect("parser should build")
        .parser(clr_option("start"));

    let err = parser
        .parse("abc")
        .expect_err("non-numeric input should be rejected");

    assert!(matches!(
        err,
        SwiftletError::Parse(ParseError::FailedToParse { .. })
    ));
}

#[test]
fn clr_returns_failed_to_parse_for_incomplete_expression() {
    let grammar = r#"
    start: expr
    expr: INT "+" INT
    %import (WS, INT)
    %ignore WS
    "#;

    let parser = Swiftlet::from_str(grammar)
        .expect("parser should build")
        .parser(clr_option("start"));

    let err = parser
        .parse("42 +")
        .expect_err("missing right-hand token should be rejected");

    assert!(matches!(
        err,
        SwiftletError::Parse(ParseError::FailedToParse { .. })
    ));
}

#[test]
fn new_returns_file_read_error_for_missing_grammar_file() {
    let missing_path = std::env::temp_dir().join("swiftlet_missing_grammar_file.lark");
    let path = missing_path.to_string_lossy().into_owned();

    let err = match Swiftlet::from_file(path.as_str()) {
        Ok(_) => panic!("missing grammar file should return an error"),
        Err(err) => err,
    };

    assert!(matches!(
        err,
        SwiftletError::GrammarFileReadError { path: err_path, .. } if err_path == path
    ));
}

#[test]
fn names_written_together_are_not_split() {
    // Each grammar with the line and column where its error is.
    for (grammar, place) in [
        ("start: abC\nab: \"a\"\nC: \"c\"", "line 1, column 8"),
        ("start: Ab\nA: \"a\"\nb: \"b\"", "line 1, column 8"),
        ("start: Foo", "line 1, column 8"),
        ("start: A\nA: /a/g\ng: \"g\"", "line 2, column 4"),
        ("start: A\nA: /a/if", "line 2, column 4"),
    ] {
        let error = Swiftlet::from_str(grammar).err().unwrap().to_string();
        let expected = format!("Failed to parse grammar: Syntax error at {place}.");
        assert!(error.starts_with(&expected), "{grammar}: {error}");
    }
}

#[test]
fn a_name_that_starts_with_i_is_not_the_flag_of_a_string() {
    let swiftlet = Swiftlet::from_str("start: \"a\"if\nif: \"b\"").unwrap();
    let parser = swiftlet.parser(ParserConfig::default());
    assert!(parser.parse("ab").is_ok());
    assert!(parser.parse("Ab").is_err());
}
