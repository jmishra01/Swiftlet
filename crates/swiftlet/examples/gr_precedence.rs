//! A calculator whose operators get their precedence from `%left` and `%right`.

use swiftlet::preclude::*;

fn calculate(ast: &Ast) -> f64 {
    match ast {
        Ast::Token(token) => token.word().parse().unwrap(),
        Ast::Missing => unreachable!("only with `maybe_placeholders`"),
        Ast::Tree(name, children) => match (name.as_str(), children.as_slice()) {
            ("start", [value]) => calculate(value),
            ("group", [_, value, _]) => calculate(value),
            ("neg", [_, value]) => -calculate(value),
            ("add", [left, _, right]) => calculate(left) + calculate(right),
            ("sub", [left, _, right]) => calculate(left) - calculate(right),
            ("mul", [left, _, right]) => calculate(left) * calculate(right),
            ("div", [left, _, right]) => calculate(left) / calculate(right),
            ("pow", [left, _, right]) => calculate(left).powf(calculate(right)),
            _ => panic!("unexpected node: {name}"),
        },
    }
}

fn main() {
    // Later lines bind tighter. Without them, `1 + 2 * 3` would be ambiguous.
    let grammar = r#"
        start: expr
        ?expr: expr "+" expr -> add
            | expr "-" expr -> sub
            | expr "*" expr -> mul
            | expr "/" expr -> div
            | expr "^" expr -> pow
            | unary
        ?unary: "-" unary -> neg
            | "(" expr ")" -> group
            | INT

        %left "+" "-"
        %left "*" "/"
        %right "^"

        %import (WS, INT)
        %ignore WS
        "#;
    let swiftlet = Swiftlet::from_str(grammar).expect("failed to load grammar");

    for algorithm in [Algorithm::Earley, Algorithm::CLR, Algorithm::LALR] {
        println!("{algorithm}");
        let parser = swiftlet.parser(ParserConfig::default().algorithm(algorithm));
        for (text, expected) in [
            ("1 + 2 * 3", 7.0),
            ("8 - 3 - 2", 3.0),
            ("2 ^ 3 ^ 2", 512.0),
            ("-2 * (3 + 4)", -14.0),
        ] {
            let tree = parser.parse(text).expect("failed to parse");
            let result = calculate(&tree);
            assert_eq!(result, expected);
            println!("  {text} = {result}");
        }
    }
}
