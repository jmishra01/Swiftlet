//! What is special to Rust about grammars with `%indent`. The other cases are in
//! `tests/grammar/indentation.json`.

use swiftlet::actions::{Actions, Children, Lexeme};
use swiftlet::error::{ParseError, SwiftletError};
use swiftlet::preclude::*;

const GRAMMAR: &str = r#"
start: item+
item: NAME _NL [_INDENT item+ _DEDENT]
NAME: /[a-z]+/
_NL: /(\r?\n[\t ]*)+/
%indent _NL _INDENT _DEDENT
%ignore " "
"#;

fn parser(algorithm: Algorithm) -> Parser {
    Swiftlet::from_str(GRAMMAR)
        .unwrap()
        .parser(ParserConfig::default().algorithm(algorithm))
}

#[test]
fn wrong_level_is_an_error_of_its_own() {
    for algorithm in [Algorithm::CLR, Algorithm::LALR] {
        let error = parser(algorithm).parse("é\n").unwrap_err();
        assert!(matches!(
            error,
            SwiftletError::Parse(ParseError::FailedToParse { .. })
        ));
    }
    for algorithm in [Algorithm::CLR, Algorithm::LALR] {
        let error = parser(algorithm).parse("a\n    b\n\n  c\n").unwrap_err();
        let SwiftletError::Parse(ParseError::Unindent {
            location,
            line,
            column,
            ..
        }) = error
        else {
            panic!("{error:?}");
        };
        assert_eq!((location, line, column), (11, 4, 3));
        assert_eq!(error.unexpected(), None);
        assert!(error.expected_names().is_empty());
        assert!(error.expectation().is_none());
        assert!(error.hint().is_some());
    }
}

#[test]
fn earley_reports_that_it_does_not_support_it() {
    let parser = parser(Algorithm::Earley);
    for error in [
        parser.check().unwrap_err(),
        parser.parse("a\n").unwrap_err(),
        parser.parse_with("a\n", &mut Outline).unwrap_err(),
    ] {
        let message = error.to_string();
        assert!(message.contains("`%indent` needs the algorithm CLR or LALR"));
    }
}

struct Outline;

impl<'t> Actions<'t> for Outline {
    type Value = String;
    type Error = SwiftletError;

    fn token(&mut self, _: &str, token: Lexeme<'t>) -> Result<String, SwiftletError> {
        Ok(token.text().to_string())
    }

    fn rule(&mut self, _: &str, children: Children<String>) -> Result<String, SwiftletError> {
        Ok(format!("({})", children.collect::<Vec<_>>().join(" ")))
    }
}

#[test]
fn actions_get_the_blocks() {
    for algorithm in [Algorithm::CLR, Algorithm::LALR] {
        let parser = parser(algorithm);
        let text = "a\n  b\n    c\n  d\ne";
        let value = parser.parse_with(text, &mut Outline).unwrap();
        assert_eq!(value, "((a (b (c)) (d)) (e))");
    }
}

/// More levels than there are symbols in the grammar, which limits other tokens without text.
#[test]
fn deep_blocks_end_together() {
    let depth = 500;
    let mut text = String::new();
    for level in 0..depth {
        text.push_str(&format!("{}a\n", " ".repeat(level)));
    }
    text.push('b');
    for algorithm in [Algorithm::CLR, Algorithm::LALR] {
        let ast = parser(algorithm).parse(&text).unwrap();
        assert_eq!(ast.iter_trees("item").count(), depth + 1);
        assert_eq!(ast.children().unwrap().len(), 2);
    }
}
