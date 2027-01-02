//! Reports all syntax errors of a text at once, as a compiler or an editor does. `%recover` names the
//! tokens after which the parser can go on.

use swiftlet::preclude::*;

const GRAMMAR: &str = r#"
start: _statement*
_statement: set | block
set: NAME "=" _sum ";"
block: "{" _statement* "}"
_sum: _value ("+" _value)*
_value: NUMBER | NAME | "(" _sum ")"

NAME: /[a-z]+/
NUMBER: /[0-9]+/
%import WS
%ignore WS
%recover ";" "}"
"#;

const TEXT: &str = "\
a = 1;
b = (2 + ;
{
    c = 3;
    d 4;
}
e = 5;
";

fn main() {
    let config = ParserConfig::default().algorithm(Algorithm::LALR);
    let parser = Swiftlet::from_str(GRAMMAR)
        .expect("the grammar is correct")
        .parser(config);

    let (tree, errors) = parser
        .parse_all_errors(TEXT, 100)
        .expect("the grammar has no conflicts");
    for error in &errors {
        println!("{error}\n");
    }

    // The statements without a mistake are in the tree as usual. Others can have a wrong part inside.
    println!("Correct statements:");
    for statement in tree.iter_trees("set") {
        if statement.iter_trees("_error").next().is_none() {
            println!("  {}", &TEXT[statement.span().expect("not empty")]);
        }
    }
    println!("Parts that are wrong:");
    for part in tree.iter_trees("_error") {
        println!("  {}", part.span().map_or("", |span| &TEXT[span]));
    }
}
