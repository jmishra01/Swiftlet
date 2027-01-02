//! Tests for `Parser::parse_with`.

use swiftlet::Ambiguity;
use swiftlet::actions::{Actions, Children, Lexeme};
use swiftlet::error::{ParseError, SwiftletError};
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
        Ast::Missing => "None".to_string(),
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

    fn missing(&mut self) -> Result<String, SwiftletError> {
        Ok("None".to_string())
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
        for (keep_all_tokens, maybe_placeholders) in
            [(true, false), (false, false), (true, true), (false, true)]
        {
            let config = ParserConfig::default()
                .algorithm(algorithm.clone())
                .ambiguity(ambiguity.clone())
                .keep_all_tokens(keep_all_tokens)
                .maybe_placeholders(maybe_placeholders);
            let (trees, actions) = (swiftlet.parser(config.clone()), swiftlet.parser(config));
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
fn actions_see_what_is_missing() {
    let words = "\nA: \"a\"\nB: \"b\"\nX: \"x\"";
    for (grammar, texts) in [
        ("start: X [\"y\" A] [B]", ["x", "xya", "xyab"]),
        ("!start: [A] \"y\" [\"z\" B] | x\nx: X", ["y", "ayzb", "x"]),
        ("?start: [_h]\n_h: [A] B [_h]", ["", "b", "abbab"]),
        ("start: item\nitem: X [A] [item]", ["x", "xaxxa", "xxx"]),
        // Ambiguous, so the LR algorithms only report a conflict.
        (
            "start: [A] start [B] | X | start start",
            ["x", "axb", "xxb"],
        ),
    ] {
        check(&format!("{grammar}{words}"), &texts);
    }
}

#[test]
fn actions_need_a_value_for_what_is_missing() {
    let swiftlet = Swiftlet::from_str("start: \"x\" [\"y\"]").unwrap();
    for algorithm in [Algorithm::Earley, Algorithm::CLR, Algorithm::LALR] {
        let config = ParserConfig::default().algorithm(algorithm);
        let parser = swiftlet.parser(config.clone());
        assert_eq!(parser.parse_with("x", &mut Count).unwrap(), 2);
        let parser = swiftlet.parser(config.maybe_placeholders(true));
        assert_eq!(parser.parse_with("xy", &mut Count).unwrap(), 3);
        let error = parser.parse_with("x", &mut Count).unwrap_err();
        assert!(matches!(
            error,
            SwiftletError::Parse(ParseError::NoValueForMissing)
        ));
        assert!(error.to_string().contains("method `missing`"), "{error}");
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
fn conflicts_and_long_lists_work() {
    // The same conflict for every value, in right-recursive lists and with an alias that `?` rules
    // and hidden rules pass on.
    check(
        r#"
        start: list
        list: item | item "," list
        ?item: NAME -> name | NAME -> other | "(" list ")" | _pair
        _pair: NAME ":" item | NAME ":" list
        NAME: /[a-z]/
        "#,
        &["a", "a,b,c,d,e,f", "(a,(b)),c", "a:b,c:(d,e)", "a,", "(a"],
    );
    // Statements that look the same up to the end, and a dangling else.
    check(
        r#"
        start: (one | two)*
        one: NAME* ";"
        two: NAME* "!" | "if" NAME two ["else" two]
        NAME: /[a-z]+/
        %ignore " "
        "#,
        &["", "a b c; d!", "if a if b c! else d!", "if a", "a b"],
    );
}

#[test]
fn priorities_and_hidden_start_rules_work() {
    check(
        "start: x\nx.1: A A? -> low\n  | y\ny.2: A A\nA: \"a\"",
        &["a", "aa", "aaa"],
    );
    let grammar = "_start: INT | _start \"+\" _start\n%import INT";
    let swiftlet = Swiftlet::from_str(grammar).unwrap();
    let parser = swiftlet.parser(ParserConfig::default().start("_start".to_string()));
    for text in ["1", "1+2", "1+2+3"] {
        let expected = describe(&parser.parse(text).unwrap());
        let found = parser.parse_with(text, &mut Describe).unwrap();
        assert_eq!(expected, found);
    }
}

/// Counts the nodes.
struct Count;

impl<'t> Actions<'t> for Count {
    type Value = usize;
    type Error = SwiftletError;

    fn token(&mut self, _: &str, _: Lexeme<'t>) -> Result<usize, SwiftletError> {
        Ok(1)
    }

    fn rule(&mut self, _: &str, children: Children<usize>) -> Result<usize, SwiftletError> {
        Ok(children.sum::<usize>() + 1)
    }
}

#[test]
fn deep_nesting_and_memory_limits_work_with_conflicts() {
    let grammar = "start: e\ne: \"(\" e \")\" | A | b\nb: A\nA: \"a\"";
    let swiftlet = Swiftlet::from_str(grammar).unwrap();
    let depth = 20_000;
    let text = format!("{}a{}", "(".repeat(depth), ")".repeat(depth));
    let parser = swiftlet.parser(ParserConfig::default());
    // A start node, a node and two brackets for each level, and the innermost `e` and `a`.
    let count = parser.parse_with(&text, &mut Count).unwrap();
    assert_eq!(count, 3 * depth + 3);

    let parser = swiftlet.parser(ParserConfig::default().max_memory(Some(100_000)));
    let error = parser.parse_with(&text, &mut Count).unwrap_err();
    assert!(matches!(
        error,
        SwiftletError::Parse(ParseError::MemoryLimit { .. })
    ));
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
        let parser = swiftlet.parser(
            ParserConfig::default()
                .algorithm(algorithm)
                .keep_all_tokens(false),
        );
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
    let parser = swiftlet.parser(ParserConfig::default().start("other".to_string()));
    assert!(parser.parse_with("1", &mut Describe).is_err());
}
