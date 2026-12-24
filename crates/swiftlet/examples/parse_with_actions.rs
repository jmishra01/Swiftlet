//! Calculates while parsing, without building a tree.

use swiftlet::actions::{Actions, Children, Lexeme};
use swiftlet::error::SwiftletError;
use swiftlet::preclude::*;

const GRAMMAR: &str = r#"
start: sum
?sum: sum "+" product -> add | sum "-" product -> sub | product
?product: product "*" atom -> mul | product "/" atom -> div | atom
?atom: NUMBER | "(" sum ")"
NUMBER: /\d+(\.\d+)?/
WS: /[ \t\n]+/
%ignore WS
"#;

struct Calculator;

#[derive(Debug)]
enum CalcError {
    DivisionByZero,
    Syntax(SwiftletError),
}

// Errors of the parser itself have to fit into the error type too.
impl From<SwiftletError> for CalcError {
    fn from(error: SwiftletError) -> Self {
        Self::Syntax(error)
    }
}

impl<'t> Actions<'t> for Calculator {
    type Value = f64;
    type Error = CalcError;

    fn token(&mut self, _terminal: &str, token: Lexeme<'t>) -> Result<f64, CalcError> {
        Ok(token.text().parse().expect("NUMBER only matches numbers"))
    }

    fn rule(&mut self, rule: &str, children: Children<f64>) -> Result<f64, CalcError> {
        let values: Vec<f64> = children.collect();
        match (rule, values.as_slice()) {
            ("add", [a, b]) => Ok(a + b),
            ("sub", [a, b]) => Ok(a - b),
            ("mul", [a, b]) => Ok(a * b),
            ("div", [_, 0.0]) => Err(CalcError::DivisionByZero),
            ("div", [a, b]) => Ok(a / b),
            (_, [value]) => Ok(*value),
            _ => unreachable!("the grammar has no such rule"),
        }
    }
}

fn main() {
    let parser = Swiftlet::from_str(GRAMMAR)
        .expect("the grammar is valid")
        .parser(ParserConfig {
            algorithm: Algorithm::LALR,
            // The actions do not need the operators.
            keep_all_tokens: false,
            ..ParserConfig::default()
        });

    for text in ["1 + 2 * 3", "(1 + 2) * 3", "1 / 0", "1 +"] {
        match parser.parse_with(text, &mut Calculator) {
            Ok(value) => println!("{text} = {value}"),
            Err(CalcError::DivisionByZero) => println!("{text}: division by zero"),
            Err(CalcError::Syntax(error)) => println!("{text}: {error}"),
        }
    }
}
