use swiftlet::Swiftlet;

fn main() {
    let grammar = r#"
    start: HELLO "(" WORLD ")"
    HELLO: "hello"
    WORLD: "world"
    "#;

    let text = "hello(world)";

    let parser = Swiftlet::from_str(grammar)
        .map(|grammar| grammar.parser().build())
        .expect("failed to build parser");
    match parser.parse(text) {
        Ok(ast) => {
            ast.print()
            // Output: Tree("start", ["hello", "(", "world", ")"])
        }
        Err(err) => eprintln!("{}", err),
    }
}
