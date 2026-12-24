//! Lists the names that the nodes of a tree can have, to check that a program handles all of them.

use swiftlet::preclude::*;

const GRAMMAR: &str = r#"
start: sum
?sum: sum "+" atom -> add | sum "-" atom -> sub | atom
?atom: INT | "(" sum ")"
%import (WS, INT)
%ignore WS
"#;

/// The names that the rest of this program knows.
const HANDLED: [&str; 2] = ["start", "add"];

fn main() {
    let parser = Swiftlet::from_str(GRAMMAR)
        .expect("the grammar is valid")
        .parser(ParserConfig {
            keep_all_tokens: false,
            ..ParserConfig::default()
        });

    // `sum` and `atom` are missing: they always have a single child, which takes their place.
    let names = parser.node_names();
    println!("names: {names:?}");

    // A check like this fits well into a unit test.
    for name in names
        .iter()
        .filter(|name| !HANDLED.contains(&name.as_str()))
    {
        println!("not handled: {name}");
    }
}
