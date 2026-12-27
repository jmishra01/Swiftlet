//! Grammars whose rules can lead back to themselves without matching any text. With
//! `Ambiguity::Explicit`, Earley got stuck in them or took seconds.

mod time_limit;

use swiftlet::ast::Ast;
use swiftlet::error::{ParseError, SwiftletError};
use swiftlet::{Ambiguity, ParserBuilder};

/// Returns the number of trees, or `None` if they need too much memory.
fn count_trees(grammar: &'static str, text: &'static str) -> Option<usize> {
    let options = |builder: ParserBuilder| {
        builder
            .ambiguity(Ambiguity::Explicit)
            .max_memory(Some(32 << 20))
    };
    match time_limit::parse(grammar, text, options) {
        Ok(Ast::Tree(name, trees)) if name.as_str() == "_ambiguity" => Some(trees.len()),
        Ok(_) => Some(1),
        Err(SwiftletError::Parse(ParseError::MemoryLimit { .. })) => None,
        Err(error) => panic!("{error}"),
    }
}

#[test]
fn optional_parts_around_repeated_ones() {
    let grammar = r#"
start: e
e: x
x: y? e* e* x?
y: x*
"#;
    assert_eq!(count_trees(grammar, ""), Some(320));
}

#[test]
fn a_hidden_rule_in_a_cycle() {
    let grammar = r#"
start: e
e: _z
x: x? x* e*
_z: x e*
"#;
    assert_eq!(count_trees(grammar, ""), Some(150));
}

#[test]
fn a_rule_that_is_its_own_choice() {
    let grammar = r#"
start: e
e: W | (e | x) | e
x: [y]
y: e* x* [y] y?
W: /[ab]+/
"#;
    assert_eq!(count_trees(grammar, ""), None);
}

#[test]
fn a_cycle_with_precedence() {
    let grammar = r#"
start: e
e: "*"
e: [x] | e* x* [x] e
x: "+"?
%left "+"
"#;
    assert_eq!(count_trees(grammar, "*"), None);
}

#[test]
fn a_cycle_around_a_hidden_token_rule() {
    let grammar = r#"
start: e
e: _z y?
x: e*
y: x e y?
_z: y? y? | W
W: /[ab]+/
"#;
    assert_eq!(count_trees(grammar, "b"), None);
}

#[test]
fn many_choices_with_precedence() {
    let grammar = r#"
start: e
e: "a"
e: [x] | [y] _z x? x?
x: "*" y? | (e | x) | x* [y]
y: "*" y | x?
_z: e y? x | "a"
%left "*"
"#;
    assert_eq!(count_trees(grammar, "a"), None);
}

/// Here, few of the steps are different, but they come in very many orders.
#[test]
fn repeated_parts_between_operators() {
    let grammar = r#"
start: e
e: "a" | e "+" e | e "*" e
e: x*
x: [x] x* x? e*
"#;
    assert_eq!(count_trees(grammar, "a"), None);
}

#[test]
fn cycles_with_priorities_and_precedence() {
    let grammar = r#"
start: e
e: "a" | "*" | "+" | "b"
e: y x* x? x*
x.1: "*" | x? [y]
y: x* y? | (y | _z)? x*
_z: "*" | [y] e e
W: /[ab]+/
%left "+"
%right "*"
%left "a"
%right "b"
"#;
    assert_eq!(count_trees(grammar, ""), None);
}

#[test]
fn cycles_with_a_hidden_rule_with_a_priority() {
    let grammar = r#"
start: e
e: "a" | "*" | "+" | "b"
e: x y? | _z x* | [x] (e | x) (e | x)
x: "a" (y | _z)? [y] W
y: "*" | x* | y? (y | _z)? _z [y]
_z.1: (y | _z)? | x "+"
W: /[ab]+/
%left "+"
%right "b"
"#;
    assert_eq!(count_trees(grammar, ""), None);
}

#[test]
fn cycles_between_operators_with_a_priority() {
    let grammar = r#"
start: e
e: "a" | e "+" e | e "*" e
e: e* (e | x) | (e | x) e e "+"
x.1: y
y: x* y y? x* | e*
_z: y? [x] x*
W: /[ab]+/
%left "+"
"#;
    assert_eq!(count_trees(grammar, ""), None);
}
