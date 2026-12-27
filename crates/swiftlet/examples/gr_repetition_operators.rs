use swiftlet::Swiftlet;

fn main() {
    let grammar = r#"
    start: number ("+" number)+
    number: /\d+/
    "#;

    let math_expr = ["1+2", "1+2+3"];

    let parser = Swiftlet::from_str(grammar)
        .map(|grammar| grammar.parser().build())
        .expect("failed to build parser");
    for expr in math_expr {
        match parser.parse(expr) {
            Ok(ast) => {
                ast.print()
                // Output:
                // Tree("start", [Tree("number", ["1"]), "+", Tree("number", ["2"])])
                // Tree("start", [Tree("number", ["1"]), "+", Tree("number", ["2"]), "+", Tree("number", ["3"])])
            }
            Err(err) => eprintln!("{}", err),
        }
    }
}
