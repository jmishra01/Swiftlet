use swiftlet::{ParserConfig, Swiftlet};

fn main() {
    // A version has two or three numbers.
    let grammar = r#"
    start: number ("." number)~1..2
    number: /\d+/
    "#;

    let parser = Swiftlet::from_str(grammar)
        .expect("failed to load grammar")
        .parser(ParserConfig::default());

    for version in ["1.2", "1.2.3", "1.2.3.4"] {
        match parser.parse(version) {
            Ok(ast) => ast.pretty_print(),
            Err(err) => eprintln!("{}", err),
        }
    }
}
