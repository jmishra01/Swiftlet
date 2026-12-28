use swiftlet::{ParserConfig, Swiftlet};

fn main() {
    // One template for both lists. The `_` leaves no node of its own.
    let grammar = r#"
    start: numbers ";" names
    numbers: _sep{NUMBER, ","}
    names: _sep{NAME, "|"}
    _sep{item, separator}: item (separator item)*
    NUMBER: /\d+/
    NAME: /[a-z]+/
    "#;

    let parser = Swiftlet::from_str(grammar)
        .expect("failed to load grammar")
        .parser(ParserConfig::default());

    match parser.parse("1,2,3;a|b") {
        Ok(ast) => ast.pretty_print(),
        Err(err) => eprintln!("{}", err),
    }
}
