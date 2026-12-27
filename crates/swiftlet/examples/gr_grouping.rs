use swiftlet::Swiftlet;

fn main() {
    let grammar = r#"
    start: (hello | namaster) world
    hello: "Hello"
    namaster: "Namaste"
    world: "World"
    "#;

    let texts = ["HelloWorld", "NamasteWorld"];

    let parser = Swiftlet::from_str(grammar)
        .map(|grammar| grammar.parser().build())
        .expect("failed to build parser");
    for text in texts {
        match parser.parse(text) {
            Ok(ast) => {
                ast.print()
                // Output: Tree("start", [Tree("hello", ["hello"]), Tree("world", ["world"])])
            }
            Err(err) => eprintln!("{}", err),
        }
    }
}
