//! Calculates while parsing, with a method for every rule. The compiler makes sure that the methods
//! fit the grammar.
//!
//! Try to rename `mul` in the grammar: the program no longer compiles.

use swiftlet::actions::{Children, Lexeme};
use swiftlet::error::SwiftletError;
use swiftlet_macros::grammar;

grammar! {
    Calc, algorithm = LALR, keep_all_tokens = false, actions = CalcActions, r#"
        start: sum
        ?sum: sum "+" product -> add | sum "-" product -> sub | product
        ?product: product "*" atom -> mul | product "/" atom -> div | atom
        ?atom: NUMBER | "(" sum ")"
        NUMBER: /\d+(\.\d+)?/
        %import WS
        %ignore WS
    "#
}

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

struct Calculator;

/// Returns the values on both sides of an operator.
fn operands(mut children: Children<f64>) -> (f64, f64) {
    match (children.next(), children.next()) {
        (Some(left), Some(right)) => (left, right),
        _ => unreachable!("operators have two sides"),
    }
}

impl<'t> CalcActions<'t> for Calculator {
    type Value = f64;
    type Error = CalcError;

    fn token(&mut self, _terminal: &str, token: Lexeme<'t>) -> Result<f64, CalcError> {
        Ok(token.text().parse().expect("NUMBER only matches numbers"))
    }

    fn start(&mut self, mut children: Children<f64>) -> Result<f64, CalcError> {
        Ok(children.next().expect("start has one child"))
    }

    fn add(&mut self, children: Children<f64>) -> Result<f64, CalcError> {
        let (left, right) = operands(children);
        Ok(left + right)
    }

    fn sub(&mut self, children: Children<f64>) -> Result<f64, CalcError> {
        let (left, right) = operands(children);
        Ok(left - right)
    }

    fn mul(&mut self, children: Children<f64>) -> Result<f64, CalcError> {
        let (left, right) = operands(children);
        Ok(left * right)
    }

    fn div(&mut self, children: Children<f64>) -> Result<f64, CalcError> {
        match operands(children) {
            (_, 0.0) => Err(CalcError::DivisionByZero),
            (left, right) => Ok(left / right),
        }
    }
}

fn main() {
    for text in ["1 + 2 * 3", "(1 + 2) * 3", "1 / 0", "1 +"] {
        match Calc::parse_with(text, &mut Calculator) {
            Ok(value) => println!("{text} = {value}"),
            Err(CalcError::DivisionByZero) => println!("{text}: division by zero"),
            Err(CalcError::Syntax(error)) => println!("{text}: {error}"),
        }
    }
}
