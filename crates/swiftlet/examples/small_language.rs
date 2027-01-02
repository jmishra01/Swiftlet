//! Runs a small language with variables, `if` and `while`. The rules for a shipping fee are written
//! in it, so they can change without a new version of the program.

use std::collections::HashMap;
use swiftlet::preclude::*;

const GRAMMAR: &str = r#"
start: statement*
?statement: NAME "=" expr -> set
          | "if" condition block ["else" block] -> if
          | "while" condition block -> while
block: "{" statement* "}"
condition: expr COMPARE expr
?expr: expr "+" expr -> add
     | expr "-" expr -> sub
     | expr "*" expr -> mul
     | expr "/" expr -> div
     | "(" expr ")"
     | NUMBER
     | NAME

%left "+" "-"
%left "*" "/"

COMPARE: "<=" | "<" | ">=" | ">" | "=="
NAME: /[a-z_]+/
NUMBER: /\d+(\.\d+)?/
%import (WS, SH_COMMENT)
%ignore WS
%ignore SH_COMMENT
"#;

const RULES: &str = "\
fee = 5
if total >= 100 {
    fee = 0
} else {
    # 2 more for every 5 kg above 10 kg
    extra = weight - 10
    while extra > 0 {
        fee = fee + 2
        extra = extra - 5
    }
}
";

type Variables = HashMap<String, f64>;

/// How often loops may repeat in one run.
const MAX_REPEATS: usize = 10_000;

struct Interpreter {
    variables: Variables,
    repeats: usize,
}

/// Returns the text of a token.
fn word(token: &Ast) -> &str {
    token.as_token().expect("names and signs are tokens").word()
}

/// Puts the line where `tree` starts in front of a message.
fn error_at(tree: &Ast, message: &str) -> String {
    let line = tree.tokens().next().map_or(0, |token| token.line());
    // The first line is 0.
    format!("line {}: {message}", line + 1)
}

impl Interpreter {
    /// Returns the value of an expression.
    fn value(&self, expr: &Ast) -> Result<f64, String> {
        let (name, children) = match expr {
            Ast::Token(token) if token.terminal() == "NUMBER" => {
                return Ok(token.word().parse().expect("NUMBER only matches numbers"));
            }
            Ast::Token(token) => {
                let value = self.variables.get(token.word()).copied();
                let message = format!("`{}` has no value", token.word());
                return value.ok_or_else(|| error_at(expr, &message));
            }
            Ast::Tree(name, children) => (name.as_str(), children),
            _ => unreachable!("only with `maybe_placeholders`"),
        };
        let (left, right) = (self.value(&children[0])?, self.value(&children[1])?);
        match name {
            "add" => Ok(left + right),
            "sub" => Ok(left - right),
            "mul" => Ok(left * right),
            "div" if right == 0.0 => Err(error_at(expr, "division by zero")),
            "div" => Ok(left / right),
            _ => unreachable!("the grammar has no operator `{name}`"),
        }
    }

    /// Returns whether a condition is true.
    fn holds(&self, condition: &Ast) -> Result<bool, String> {
        let children = condition.children().expect("a condition is a tree");
        let (left, right) = (self.value(&children[0])?, self.value(&children[2])?);
        Ok(match word(&children[1]) {
            "<" => left < right,
            "<=" => left <= right,
            ">" => left > right,
            ">=" => left >= right,
            _ => left == right,
        })
    }

    /// Runs a statement, or all statements of a block.
    fn run(&mut self, tree: &Ast) -> Result<(), String> {
        let (name, children) = tree.as_tree().expect("statements are trees");
        match name {
            "start" | "block" => {
                for statement in children {
                    self.run(statement)?;
                }
            }
            "set" => {
                let value = self.value(&children[1])?;
                self.variables.insert(word(&children[0]).into(), value);
            }
            "if" => {
                if self.holds(&children[0])? {
                    self.run(&children[1])?;
                } else if let Some(other) = children.get(2) {
                    self.run(other)?;
                }
            }
            "while" => {
                while self.holds(&children[0])? {
                    self.repeats += 1;
                    if self.repeats > MAX_REPEATS {
                        return Err(error_at(tree, "the loop does not end"));
                    }
                    self.run(&children[1])?;
                }
            }
            _ => unreachable!("the grammar has no statement `{name}`"),
        }
        Ok(())
    }
}

/// Runs the rules for an order and returns the fee.
fn fee(rules: &Ast, total: f64, weight: f64) -> Result<f64, String> {
    let variables = Variables::from([("total".into(), total), ("weight".into(), weight)]);
    let mut interpreter = Interpreter {
        variables,
        repeats: 0,
    };
    interpreter.run(rules)?;
    let fee = interpreter.variables.get("fee").copied();
    fee.ok_or_else(|| "the rules set no `fee`".to_string())
}

fn main() {
    let parser = Swiftlet::from_str(GRAMMAR)
        .expect("the grammar is valid")
        .parser(
            ParserConfig::default()
                .algorithm(Algorithm::LALR)
                .keep_all_tokens(false),
        );

    let rules = parser.parse(RULES).expect("the rules are valid");
    for (total, weight) in [(40.0, 8.0), (40.0, 18.0), (120.0, 18.0)] {
        let fee = fee(&rules, total, weight).expect("the rules work");
        println!("total {total}, weight {weight}: fee {fee}");
    }

    println!();
    for rules in [
        "fee = 5\nif total > {\n    fee = 0\n}",
        "fee = 5\nfee = fee + wieght",
        "fee = 5\nwhile weight > 10 {\n    fee = fee + 2\n}",
    ] {
        let result = parser
            .parse(rules)
            .map_err(|error| error.to_string())
            .and_then(|rules| fee(&rules, 40.0, 18.0));
        match result {
            Ok(fee) => println!("fee {fee}"),
            Err(message) => println!("{message}"),
        }
    }
}
