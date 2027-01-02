//! Uses the rules of a grammar file in `grammar!`.
//!
//! The macro reads `arithmetic.lark`, which is next to this file, while the program compiles. The
//! finished program does not need it.
//!
//! Try to rename `sum` in `arithmetic.lark`: the program no longer compiles.

use swiftlet::actions::{Children, Lexeme};
use swiftlet::error::SwiftletError;
use swiftlet_macros::grammar;

grammar! {
    Print, algorithm = LALR, keep_all_tokens = false, actions = PrintActions, r#"
        start: "print" sum
        %import arithmetic (sum)
        %import WS
        %ignore WS
    "#
}

struct Calculator;

/// Returns the values on both sides of an operator.
fn operands(mut children: Children<f64>) -> (f64, f64) {
    match (children.next(), children.next()) {
        (Some(left), Some(right)) => (left, right),
        _ => unreachable!("operators have two sides"),
    }
}

// The imported rules have methods too. Names after `->` are the same as in `arithmetic.lark`.
impl<'t> PrintActions<'t> for Calculator {
    type Value = f64;
    type Error = SwiftletError;

    fn token(&mut self, _terminal: &str, token: Lexeme<'t>) -> Result<f64, SwiftletError> {
        Ok(token.text().parse().expect("NUMBER only matches numbers"))
    }

    fn start(&mut self, mut children: Children<f64>) -> Result<f64, SwiftletError> {
        Ok(children.next().expect("start has one child"))
    }

    fn number(&mut self, mut children: Children<f64>) -> Result<f64, SwiftletError> {
        Ok(children.next().expect("number has one child"))
    }

    fn add(&mut self, children: Children<f64>) -> Result<f64, SwiftletError> {
        let (left, right) = operands(children);
        Ok(left + right)
    }

    fn sub(&mut self, children: Children<f64>) -> Result<f64, SwiftletError> {
        let (left, right) = operands(children);
        Ok(left - right)
    }

    fn mul(&mut self, children: Children<f64>) -> Result<f64, SwiftletError> {
        let (left, right) = operands(children);
        Ok(left * right)
    }
}

fn main() {
    for text in ["print 1 + 2 * 3", "print 2 * (3 + 4)", "print 1 +"] {
        match Print::parse_with(text, &mut Calculator) {
            Ok(value) => println!("{text}: {value}"),
            Err(error) => println!("{text}: {error}"),
        }
    }
}
