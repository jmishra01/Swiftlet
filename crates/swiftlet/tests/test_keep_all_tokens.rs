//! Tests for `ParserConfig::keep_all_tokens`.

use swiftlet::Ambiguity;
use swiftlet::preclude::*;

/// Writes a tree as `name(child, child)`, with the text of tokens.
fn shape(ast: &Ast) -> String {
    match ast {
        Ast::Token(token) => token.word().to_string(),
        Ast::Tree(name, children) => {
            let children: Vec<String> = children.iter().map(shape).collect();
            format!("{name}({})", children.join(", "))
        }
    }
}

/// Parses with every algorithm and checks that the trees are equal.
fn parse(grammar: &str, text: &str, keep_all_tokens: bool) -> String {
    let swiftlet = Swiftlet::from_str(grammar).unwrap();
    let mut shapes = [
        (Algorithm::Earley, Ambiguity::Resolve),
        (Algorithm::Earley, Ambiguity::Explicit),
        (Algorithm::CLR, Ambiguity::Resolve),
        (Algorithm::LALR, Ambiguity::Resolve),
    ]
    .map(|(algorithm, ambiguity)| {
        let parser = swiftlet.parser(
            ParserConfig::default()
                .start("s".to_string())
                .algorithm(algorithm)
                .ambiguity(ambiguity)
                .keep_all_tokens(keep_all_tokens),
        );
        let first = shape(&parser.parse(text).unwrap());
        // After enough text, Earley switches to LR tables.
        for _ in 0..200 {
            assert_eq!(shape(&parser.parse(text).unwrap()), first);
        }
        first
    })
    .to_vec();
    shapes.dedup();
    assert_eq!(shapes.len(), 1, "{shapes:?}");
    shapes.remove(0)
}

#[test]
fn strings_in_rules_are_dropped_on_request() {
    let grammar = r#"
        s: s "+" t | t
        t: t "-" x | x
        x: INT
        %import INT
        "#;
    assert_eq!(
        parse(grammar, "1+2-3", true),
        "s(s(t(x(1))), +, t(t(x(2)), -, x(3)))"
    );
    assert_eq!(
        parse(grammar, "1+2-3", false),
        "s(s(t(x(1))), t(t(x(2)), x(3)))"
    );
}

#[test]
fn expanded_rules_count_children_without_strings() {
    let grammar = r#"
        s: atom
        ?atom: INT | "(" sum ")"
        sum: atom ("+" atom)*
        %import INT
        "#;
    assert_eq!(parse(grammar, "(1+2)", true), "s(atom((, sum(1, +, 2), )))");
    assert_eq!(parse(grammar, "(1+2)", false), "s(sum(1, 2))");
}

#[test]
fn regexes_and_named_terminals_stay() {
    let grammar = r#"
        s: "let"i NAME PLUS /[0-9]/ "a".."c" ";"
        NAME: "x"
        PLUS: "+"
        "#;
    assert_eq!(parse(grammar, "LETx+1b;", false), "s(x, +, 1, b)");
}

#[test]
fn a_keyword_stays_if_a_terminal_has_its_name() {
    let grammar = "s: \"if\" \"then\"\nIF: \"if\"\n";
    assert_eq!(parse(grammar, "ifthen", false), "s(if)");
}

#[test]
fn a_string_is_dropped_next_to_a_terminal_with_another_name() {
    let grammar = "s: \"+\" \"-\" PLUS\nPLUS: \"+\"\n";
    assert_eq!(parse(grammar, "+-+", false), "s(+)");
}

#[test]
fn a_rule_of_only_strings_has_no_children() {
    assert_eq!(parse(r#"s: "a" "b""#, "ab", false), "s()");
}

#[test]
fn precedence_still_works() {
    let grammar = r#"
        s: e
        ?e: e "+" e -> add | e "*" e -> mul | INT
        %left "+"
        %left "*"
        %import INT
        "#;
    let parser = Swiftlet::from_str(grammar).unwrap().parser(
        ParserConfig::default()
            .start("s".to_string())
            .keep_all_tokens(false),
    );
    let ast = parser.parse("1+2*3").unwrap();
    assert_eq!(shape(&ast), "s(add(1, mul(2, 3)))");
}
