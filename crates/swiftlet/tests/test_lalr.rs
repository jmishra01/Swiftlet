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
        message.contains("reduce by `x -> C` or reduce by `y -> C`"),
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
    assert!(lalr.parse("1+1+1").is_err());
}
