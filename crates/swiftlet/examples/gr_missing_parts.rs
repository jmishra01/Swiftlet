//! Optional parts that leave a `None` in the tree if the text does not have them.

use swiftlet::preclude::*;

fn main() {
    let grammar = r#"
        start: field+
        field: NAME [":" TYPE] "=" VALUE
        TYPE: "int" | "str"
        NAME: /[a-z]+/
        VALUE: /[0-9]+/
        %import WS
        %ignore WS
        "#;

    let config = ParserConfig::default()
        .algorithm(Algorithm::LALR)
        .keep_all_tokens(false)
        .maybe_placeholders(true);
    let parser = Swiftlet::from_str(grammar)
        .expect("failed to load the grammar")
        .parser(config);
    let tree = parser.parse("x: int = 4\ny = 5").unwrap();

    for field in tree.children().unwrap() {
        // There are always three children, so each has its place.
        let [name, kind, value] = field.children().unwrap() else {
            unreachable!("a field has a name, a type and a value");
        };
        let word = |node: &Ast| node.as_token().map(|token| token.word().to_string());
        println!(
            "{} has the type {} and the value {}",
            word(name).unwrap(),
            word(kind).unwrap_or_else(|| "unknown".to_string()),
            word(value).unwrap()
        );
    }
}
