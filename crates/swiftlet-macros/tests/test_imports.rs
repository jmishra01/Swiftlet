//! `%import` of other grammars in `grammar!`, from files next to this one.

use swiftlet::actions::{Children, Lexeme};
use swiftlet::error::SwiftletError;
use swiftlet::{Algorithm, ParserConfig, Swiftlet, compiled};
use swiftlet_macros::grammar;

grammar! {
    Clr, algorithm = CLR, r#"
        start: "print" sum
        %import numbers (sum)
    "#
}
grammar! {
    Lalr, algorithm = LALR, keep_all_tokens = false, actions = SumActions, r#"
        start: "print" sum
        %import numbers (sum)
    "#
}
grammar! {
    Earley, r#"
        start: "print" sum
        %import numbers (sum)
    "#
}

const IMPORTS: [(&str, &str); 2] = [
    ("numbers", include_str!("numbers.lark")),
    ("digits", include_str!("digits.lark")),
];

#[test]
fn parsers_are_the_same_as_at_run_time() {
    for (parser, algorithm) in [
        (Clr::parser(), Algorithm::CLR),
        (Earley::parser(), Algorithm::Earley),
    ] {
        let config = ParserConfig::default().algorithm(algorithm);
        let swiftlet = Swiftlet::from_str_with_imports(Clr::GRAMMAR, IMPORTS).unwrap();
        let expected = swiftlet.parser(config.clone());
        for text in ["print1", "print12+3", "print", "1+2"] {
            let [found, expected] = [parser, &expected]
                .map(|parser| parser.parse(text).map_err(|error| error.to_string()));
            assert_eq!(found, expected);
        }
        // Without usable data, the parser comes from the texts.
        let fallback = compiled::parser_with_imports(&[], Clr::GRAMMAR, &IMPORTS, config, None);
        assert!(fallback.parse("print1+2").is_ok());
    }
}

struct Adder;

impl<'t> SumActions<'t> for Adder {
    type Value = u64;
    type Error = SwiftletError;

    fn token(&mut self, _terminal: &str, token: Lexeme<'t>) -> Result<u64, SwiftletError> {
        Ok(token.text().parse().unwrap_or(0))
    }

    fn start(&mut self, children: Children<u64>) -> Result<u64, SwiftletError> {
        Ok(children.sum())
    }

    fn sum(&mut self, children: Children<u64>) -> Result<u64, SwiftletError> {
        Ok(children.sum())
    }

    fn numbers__n(&mut self, children: Children<u64>) -> Result<u64, SwiftletError> {
        Ok(children.sum())
    }
}

#[test]
fn actions_have_methods_for_imported_rules() {
    assert_eq!(Lalr::parse_with("print1+20+3", &mut Adder).unwrap(), 24);
}
