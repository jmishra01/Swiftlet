use swiftlet::Swiftlet;

fn main() {
    let grammar = r#"
    start: hello world
    hello: "hello"
    world: "world"
    name: /\w+/
    "#;

    let text = "helloworld";

    let parser = Swiftlet::from_str(grammar)
        .map(|grammar| grammar.parser().build())
        .expect("failed to build parser");
    match parser.parse(text) {
        Ok(ast) => {
            ast.print()
            // Output: Tree("start", [Tree("hello", ["hello"]), Tree("world", ["world"])])
        }
        Err(err) => eprintln!("=> {}", err),
    }
}
