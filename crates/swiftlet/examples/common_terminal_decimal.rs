use swiftlet::{Swiftlet, grammar::Algorithm};

fn main() {
    let grammar = r#"
    start: expr
    expr: expr "+" number | number
    number: DECIMAL | INT
    %import (INT, WS, DECIMAL)
    %ignore WS
    "#;

    let text = "12.34 + 10";

    let parser = Swiftlet::from_str(grammar)
        .map(|grammar| {
            grammar
                .parser()
                .algorithm(Algorithm::CLR)
                .debug(true)
                .build()
        })
        .expect("failed to build parser");
    match parser.parse(text) {
        Ok(ast) => {
            ast.print()
            // Output: Tree("start", [Tree("hello", ["hello"]), Tree("world", ["world"])])
        }
        Err(err) => eprintln!("{}", err),
    }
}
