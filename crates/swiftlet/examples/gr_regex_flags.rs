use swiftlet::Swiftlet;

fn main() {
    let grammar = r#"
    start: "hello"i
    "#;

    let texts = ["hello", "Hello", "HELLO", "HeLLo"];

    let parser = Swiftlet::from_str(grammar)
        .map(|grammar| grammar.parser().build())
        .expect("failed to build parser");
    for text in texts {
        match parser.parse(text) {
            Ok(ast) => {
                ast.print()
                // Output:
                // Tree("start", ["hello"])
                // Tree("start", ["Hello"])
                // Tree("start", ["HELLO"])
                // Tree("start", ["HeLLo"])
            }
            Err(err) => eprintln!("{}", err),
        }
    }
}
