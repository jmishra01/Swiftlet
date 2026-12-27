//! Tests for `Parser::parse_with`.

use swiftlet::Ambiguity;
use swiftlet::actions::{Actions, Children, Lexeme};
use swiftlet::error::SwiftletError;
use swiftlet::preclude::*;

/// Writes a tree with everything that actions get to see.
fn describe(ast: &Ast) -> String {
    match ast {
        Ast::Token(token) => format!(
            "{}:{:?}@{}-{}/{}",
            token.terminal(),
            token.word(),
            token.start(),
            token.end(),
            token.line()
        ),
        Ast::Tree(name, children) => {
            let children: Vec<String> = children.iter().map(describe).collect();
            format!("{name}({})", children.join(", "))
        }
    }
}

/// Does the same as `describe`, without a tree.
struct Describe;

impl<'t> Actions<'t> for Describe {
    type Value = String;
    type Error = SwiftletError;

    fn token(&mut self, terminal: &str, token: Lexeme<'t>) -> Result<String, SwiftletError> {
        let (start, end, line) = (token.start(), token.end(), token.line());
        Ok(format!(
            "{terminal}:{:?}@{start}-{end}/{line}",
            token.text()
        ))
    }

    fn rule(&mut self, rule: &str, children: Children<String>) -> Result<String, SwiftletError> {
        let children: Vec<String> = children.collect();
        Ok(format!("{rule}({})", children.join(", ")))
    }
}

/// Checks that trees and actions agree for every algorithm, also about errors.
fn check(grammar: &str, texts: &[&str]) {
    let swiftlet = Swiftlet::from_str(grammar).unwrap();
    for (algorithm, ambiguity) in [
        (Algorithm::Earley, Ambiguity::Resolve),
        (Algorithm::Earley, Ambiguity::Explicit),
        (Algorithm::CLR, Ambiguity::Resolve),
        (Algorithm::LALR, Ambiguity::Resolve),
    ] {
        for keep_all_tokens in [true, false] {
            let (trees, actions) = (
                swiftlet
                    .parser()
                    .algorithm(algorithm.clone())
                    .ambiguity(ambiguity.clone())
                    .keep_all_tokens(keep_all_tokens)
                    .build(),
                swiftlet
                    .parser()
                    .algorithm(algorithm.clone())
                    .ambiguity(ambiguity.clone())
                    .keep_all_tokens(keep_all_tokens)
                    .build(),
            );
            // After enough text, Earley switches to LR tables.
            for _ in 0..100 {
                for text in texts {
                    let expected = trees.parse(text).map(|ast| describe(&ast));
                    let found = actions.parse_with(text, &mut Describe);
                    match (expected, found) {
                        (Ok(expected), Ok(found)) => assert_eq!(expected, found, "{text}"),
                        (Err(expected), Err(found)) => {
                            assert_eq!(expected.to_string(), found.to_string(), "{text}");
                        }
                        (expected, found) => panic!("{text}: {expected:?} but {found:?}"),
                    }
                }
            }
        }
    }
}

#[test]
fn actions_see_what_the_tree_has() {
    check(
        r#"
        start: value
        ?value: list | NUMBER | "(" value ")"
        list: "[" [value ("," value)*] "]"
        NUMBER: /\d+/
        WS: /[ \n]+/
        %ignore WS
        "#,
        &["1", "[]", "[1, [2,\n (3)], 4]", "[1,", "", "[1 2]", "((7))"],
    );
}

#[test]
fn aliases_and_hidden_rules_look_like_in_the_tree() {
    check(
        r#"
        start: e _tail?
        e: e "+" t -> add | e "-" t -> add | t
        ?t: INT -> number | "(" e ")"
        _tail: ";" INT
        %import INT
        "#,
        &["1", "1+2-3", "(1+2);4", "1+", ";"],
    );
}

#[test]
fn ambiguous_grammars_work() {
    check("start: e\ne: e \"-\" e | INT\n%import INT", &["1", "1-2-3"]);
    check(
        "start: e\ne: e \"-\" e | e \"*\" e | INT\n%left \"-\"\n%left \"*\"\n%import INT",
        &["1-2*3-4", "1-"],
    );
}

#[test]
fn other_tokens_are_tried() {
    check(
        "start: A \"b\" | AB \"c\"\nA: /ab?/\nAB: /ab/",
        &["ab", "abb", "abc"],
    );
}

/// Fails for every number above 9.
struct Digits;

#[derive(Debug)]
enum DigitError {
    TooLarge(usize),
    Parser(SwiftletError),
}

impl From<SwiftletError> for DigitError {
    fn from(error: SwiftletError) -> Self {
        Self::Parser(error)
    }
}

impl<'t> Actions<'t> for Digits {
    type Value = Vec<&'t str>;
    type Error = DigitError;

    fn token(&mut self, _: &str, token: Lexeme<'t>) -> Result<Vec<&'t str>, DigitError> {
        if token.text().len() > 1 {
            return Err(DigitError::TooLarge(token.start()));
        }
        Ok(vec![token.text()])
    }

    fn rule(
        &mut self,
        _: &str,
        children: Children<Vec<&'t str>>,
    ) -> Result<Vec<&'t str>, DigitError> {
        Ok(children.flatten().collect())
    }
}

#[test]
fn values_borrow_and_errors_stop_the_parse() {
    let swiftlet = Swiftlet::from_str("start: INT (\",\" INT)*\n%import INT").unwrap();
    for algorithm in [Algorithm::Earley, Algorithm::CLR, Algorithm::LALR] {
        let parser = swiftlet
            .parser()
            .algorithm(algorithm)
            .keep_all_tokens(false)
            .build();
        for _ in 0..100 {
            let text = String::from("1,2,3");
            let digits = {
                // The values outlive the actions.
                let mut actions = Digits;
                parser.parse_with(&text, &mut actions).unwrap()
            };
            assert_eq!(digits, ["1", "2", "3"]);
            let error = parser.parse_with("1,22,3", &mut Digits).unwrap_err();
            assert!(matches!(error, DigitError::TooLarge(2)), "{error:?}");
            let error = parser.parse_with("1,,3", &mut Digits).unwrap_err();
            let DigitError::Parser(error) = error else {
                panic!("{error:?}");
            };
            assert!(error.to_string().contains("INT") || error.to_string().contains("one of"));
        }
    }
}

#[test]
fn a_missing_start_rule_is_an_error() {
    let swiftlet = Swiftlet::from_str("start: INT\n%import INT").unwrap();
    let parser = swiftlet.parser().start("other".to_string()).build();
    assert!(parser.parse_with("1", &mut Describe).is_err());
}
