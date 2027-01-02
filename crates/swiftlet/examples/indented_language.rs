//! Runs a small language whose blocks are indented, like in Python. `%indent` finds out where they
//! start and end.

use std::collections::HashMap;
use swiftlet::preclude::*;

const GRAMMAR: &str = r#"
start: _statement*
_statement: set | show | if | repeat
set: NAME "=" expr _NL
show: "show" expr _NL
if: "if" expr ":" _block ["else" ":" _block]
repeat: "repeat" expr ":" _block
_block: _NL _INDENT block _DEDENT
block: _statement+
?expr: expr "+" expr -> add
     | expr "-" expr -> sub
     | "(" expr ")"
     | NUMBER
     | NAME
%left "+" "-"

NAME: /[a-z_]+/
NUMBER: /[0-9]+/
COMMENT: /#[^\n]*/
_NL: /(\r?\n[\t ]*)+/

%reserve NAME
%indent _NL _INDENT _DEDENT inside "(" ")"
%import WS_INLINE
%ignore (WS_INLINE, COMMENT)
"#;

const PROGRAM: &str = "\
# Counts down
count = 3
repeat count:
    show count
    count = count - 1

    if count:
        show 0
    else:
        show (100 +
              count)  # a line can go on between brackets
show count
";

/// Runs the statements of a block, and adds what they show to `output`.
fn run(block: &Ast, variables: &mut HashMap<String, i64>, output: &mut Vec<i64>) {
    for statement in block.children().expect("a block is a tree") {
        let (name, children) = statement.as_tree().expect("statements are trees");
        match (name, children) {
            ("set", [name, expr]) => {
                let name = name.as_token().expect("a name is a token").word();
                variables.insert(name.to_string(), value(expr, variables));
            }
            ("show", [expr]) => output.push(value(expr, variables)),
            ("if", [condition, then, other @ ..]) => {
                if value(condition, variables) != 0 {
                    run(then, variables, output);
                } else if let [other] = other {
                    run(other, variables, output);
                }
            }
            ("repeat", [times, block]) => {
                for _ in 0..value(times, variables) {
                    run(block, variables, output);
                }
            }
            _ => unreachable!("the grammar has no such statement"),
        }
    }
}

/// Returns the value of an expression. Names without a value are 0.
fn value(expr: &Ast, variables: &HashMap<String, i64>) -> i64 {
    match expr {
        Ast::Token(token) if token.terminal() == "NUMBER" => token.word().parse().unwrap_or(0),
        Ast::Token(token) => variables.get(token.word()).copied().unwrap_or(0),
        Ast::Tree(name, children) => {
            let (left, right) = (
                value(&children[0], variables),
                value(&children[1], variables),
            );
            if name == "add" {
                left + right
            } else {
                left - right
            }
        }
        Ast::Missing => unreachable!("the parser does not use `maybe_placeholders`"),
    }
}

fn main() {
    let config = ParserConfig::default()
        .algorithm(Algorithm::LALR)
        .keep_all_tokens(false);
    let parser = Swiftlet::from_str(GRAMMAR)
        .expect("the grammar is valid")
        .parser(config);

    let program = parser.parse(PROGRAM).expect("the program is valid");
    let mut output = Vec::new();
    run(&program, &mut HashMap::new(), &mut output);
    println!("{output:?}");
    assert_eq!(output, [3, 0, 2, 0, 1, 100, 0]);

    // Errors about the indentation say what is wrong.
    for program in [
        "repeat 2:\nshow 1\n",
        "show 1\n    show 2\n",
        "repeat 2:\n    show 1\n  show 2\n",
    ] {
        println!("\n{}", parser.parse(program).unwrap_err());
    }
}
