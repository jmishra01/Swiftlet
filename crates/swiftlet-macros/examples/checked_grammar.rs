//! Checks a grammar while the program compiles.
//!
//! Try to break the grammar, for example by misspelling `value` in the rule `pair`. The program no
//! longer compiles, and the error says why.

use swiftlet_macros::grammar;

grammar! {
    /// Settings such as `name = "value";`.
    pub Settings, algorithm = LALR, r#"
        start: pair*
        pair: NAME "=" value ";"
        ?value: STRING | NUMBER | NAME
        NAME: /[a-z_]+/
        STRING: /"[^"]*"/
        NUMBER: /\d+/
        %import WS
        %ignore WS
    "#
}

fn main() {
    // The grammar is known to be valid, so there is no error to handle here.
    let parser = Settings::parser();

    for text in [r#"host = "localhost"; port = 8080;"#, "port = ;"] {
        match parser.parse(text) {
            Ok(tree) => tree.pretty_print(),
            Err(error) => println!("{error}"),
        }
    }
}
