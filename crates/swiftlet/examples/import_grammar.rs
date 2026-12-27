use swiftlet::Swiftlet;
use swiftlet::grammar::Algorithm;

fn main() {
    let text = r#"
        start: expr
        expr: expr "+" INT | INT
        %import ( WS, INT )
        %ignore WS
        "#;

    let text_parser = Swiftlet::from_str(text)
        .map(|grammar| grammar.parser().algorithm(Algorithm::CLR).build())
        .expect("failed to build parser");

    let parsed = text_parser.parse("1234 + 3953");

    match parsed {
        Ok(ast) => ast.pretty_print(),
        Err(err) => eprintln!("{}", err),
    }
}
