use swiftlet::{ParserConfig, Swiftlet};

fn main() {
    // `?` removes `value` if it has one child, and `!` keeps the strings of `range`.
    let grammar = r#"
    start: "[" value ("," value)* "]"
    ?value: INT | range
    !range: INT "-" INT | "-" INT | INT "-"
    %import INT
    "#;

    let parser = Swiftlet::from_str(grammar)
        .map(|grammar| grammar.parser(ParserConfig::default().keep_all_tokens(false)))
        .expect("failed to build parser");
    match parser.parse("[1,2-5,7-]") {
        Ok(ast) => {
            ast.print()
            // Output: Tree("start", [Token(INT, "1"), Tree("range", [Token(INT, "2"), Token(-, "-"), Token(INT, "5")]), Tree("range", [Token(INT, "7"), Token(-, "-")])])
        }
        Err(err) => eprintln!("{}", err),
    }
}
