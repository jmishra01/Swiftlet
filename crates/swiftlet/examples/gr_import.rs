use swiftlet::Swiftlet;

fn main() {
    let grammar = r#"
    start: hello WS world
    hello: "hello"
    world: "world"
    %import WS
    "#;

    let text = "hello world";

    let parser = Swiftlet::from_str(grammar)
        .map(|grammar| grammar.parser().build())
        .expect("failed to build parser");
    match parser.parse(text) {
        Ok(ast) => {
            ast.print()
            // Output: Tree("start", [Tree("hello", ["hello"]), " ", Tree("world", ["world"])])
        }
        Err(err) => eprintln!("{}", err),
    }
}
