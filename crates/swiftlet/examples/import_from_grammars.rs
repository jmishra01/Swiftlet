//! Uses the rules of one grammar in two others.
//!
//! `arithmetic.lark` describes calculations. `settings.lark` imports them from that file, and so does a
//! grammar in a string.

use swiftlet::error::SwiftletError;
use swiftlet::{Algorithm, Ast, ParserConfig, Swiftlet};

const SETTINGS: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/examples/settings.lark");

/// Returns the text of a token.
fn word(node: &Ast) -> &str {
    node.as_token()
        .expect("names and numbers are tokens")
        .word()
}

/// Calculates the value of an imported rule. Names after `->` are the same as in `arithmetic.lark`.
fn calculate(node: &Ast) -> f64 {
    let (name, children) = node.as_tree().expect("calculations are trees");
    let value = |index: usize| calculate(&children[index]);
    match name {
        "add" => value(0) + value(1),
        "sub" => value(0) - value(1),
        "mul" => value(0) * value(1),
        "number" => word(&children[0]).parse().expect("a number"),
        _ => unreachable!("arithmetic.lark has no '{name}'"),
    }
}

fn main() -> Result<(), SwiftletError> {
    let config = ParserConfig::default()
        .algorithm(Algorithm::LALR)
        .keep_all_tokens(false);

    // A grammar in a file finds the other one in its own folder.
    let settings = Swiftlet::from_file(SETTINGS)?.parser(config.clone());
    let tree = settings.parse("width = 2 * (3 + 4); height = 12 - 1.5;")?;
    for setting in tree.iter_trees("setting") {
        let [name, sum] = setting.children().expect("a setting is a tree") else {
            unreachable!("a setting has a name and a value");
        };
        println!("{} = {}", word(name), calculate(sum));
    }

    // A grammar in a string gets the others by name.
    let grammar = r#"
        start: "print" sum
        %import arithmetic (sum)
        %import WS
        %ignore WS
    "#;
    let arithmetic = include_str!("arithmetic.lark");
    let print = Swiftlet::from_str_with_imports(grammar, [("arithmetic", arithmetic)])?;
    let tree = print.parser(config).parse("print 1 + 2 * 3")?;
    println!(
        "{}",
        calculate(&tree.children().expect("start is a tree")[0])
    );
    Ok(())
}
