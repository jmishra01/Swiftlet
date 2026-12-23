//! What sets LALR apart from CLR; the cases shared by all backends are in the other test files.

use swiftlet::error::{ParseError, SwiftletError};
use swiftlet::grammar::Algorithm;
use swiftlet::{Parser, ParserConfig, Swiftlet};

fn parser(grammar: &str, algorithm: Algorithm) -> Parser {
    Swiftlet::from_str(grammar)
        .unwrap_or_else(|err| panic!("{err}\n{grammar}"))
        .parser(ParserConfig {
            algorithm,
            ..Default::default()
        })
}

/// LR(1) but not LALR(1): `x` and `y` need to know what came before "c".
const NOT_LALR: &str = "start: \"a\" x \"d\" | \"b\" y \"d\" | \"a\" y \"e\" | \"b\" x \"e\"\n\
                        x: \"c\"\ny: \"c\"";

#[test]
fn merged_states_can_conflict() {
    let clr = parser(NOT_LALR, Algorithm::CLR);
    assert!(clr.check().is_ok());
    assert!(clr.parse("acd").is_ok());

    let lalr = parser(NOT_LALR, Algorithm::LALR);
    let message = lalr.check().unwrap_err().to_string();
    assert!(
        message.contains("reduce by `x -> \"c\"` or reduce by `y -> \"c\"`"),
        "{message}"
    );
    assert!(matches!(
        lalr.parse("acd"),
        Err(SwiftletError::Parse(ParseError::Conflict { .. }))
    ));
}

/// In LALR, "c" can be followed by either terminal after both "a" and "b", so the lexer may be
/// offered a terminal that does not fit there.
#[test]
fn tokens_offered_by_merged_states_do_not_reject_valid_text() {
    let grammar =
        "start: \"a\" x SHORT \"zz\" | \"b\" x LONG\nx: \"c\"\nSHORT: \"z\"\nLONG: \"zzz\"";
    let expected = parser(grammar, Algorithm::CLR);
    let lalr = parser(grammar, Algorithm::LALR);
    for text in ["aczzz", "bczzz"] {
        let tree = format!("{:?}", expected.parse(text).unwrap());
        assert_eq!(format!("{:?}", lalr.parse(text).unwrap()), tree);
    }
    for text in ["acz", "bcz", "bczz"] {
        assert!(lalr.parse(text).is_err(), "{text}");
    }
}

#[test]
fn ambiguous_grammars_conflict() {
    let lalr = parser("start: e\ne: e \"+\" e | \"1\"", Algorithm::LALR);
    assert!(lalr.check().is_err());
    // Text that avoids the conflict still parses.
    assert!(lalr.parse("1+1").is_ok());
    let message = lalr.parse("1+1+1").unwrap_err().to_string();
    assert!(
        message.contains("reduce by `e -> e \"+\" e` or shift before \"+\""),
        "{message}"
    );
}

#[test]
fn conflicts_at_the_end_of_the_text_say_so() {
    let lalr = parser("start: x | y\nx: \"a\"\ny: \"a\"", Algorithm::LALR);
    let message = lalr.parse("a").unwrap_err().to_string();
    assert!(message.contains("at the end of the text"), "{message}");
}

/// Rules and terminals that Swiftlet generates have names that the grammar does not contain.
#[test]
fn conflicts_are_written_like_the_grammar() {
    for (grammar, expected) in [
        (
            "start: x+ x+\nx: \"_a\"",
            "Parser conflict: reduce by `x+ x` in `start` or reduce by `x` in `start` before \"_a\"",
        ),
        (
            "start: (x | y) \"b\"\nx: /a/\ny: /a/",
            "reduce by `x -> /a/` or reduce by `y -> /a/` before \"b\"",
        ),
        (
            "start: \"c\" (e | \"b\") \"d\"\ne: e (\"+\" | \"-\") e -> op | \"1\"",
            "reduce by `op -> e (\"+\" | \"-\") e` or shift before",
        ),
        (
            "start: \"a\"+ \"b\"? x \"c\"\nx: \"b\"?",
            "reduce by `x -> \"b\"` or reduce by `x -> (nothing)` before \"c\"",
        ),
        (
            "start: \"c\"? (start \"+\" start | \"1\")",
            "reduce by `start -> \"c\" (start \"+\" start | \"1\")` or reduce by",
        ),
    ] {
        let message = match parser(grammar, Algorithm::LALR).check() {
            Ok(()) => panic!("no conflict:\n{grammar}"),
            Err(error) => error.to_string(),
        };
        assert!(message.contains(expected), "{message}\n{grammar}");
        for generated in ["_expr", "__", "@"] {
            assert!(!message.contains(generated), "{message}\n{grammar}");
        }
    }
}
