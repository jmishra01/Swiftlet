//! Grammars whose rules can lead back to themselves without matching any text. With rule
//! priorities, `%left` or `%right`, Earley got stuck in them or took seconds to choose a tree.

mod time_limit;

use swiftlet::ParserConfig;
use swiftlet::error::{ParseError, SwiftletError};

/// Checks that the tree has all of `text`.
fn assert_parses(grammar: &'static str, text: &'static str) {
    let tree = time_limit::parse(grammar, text, ParserConfig::default()).unwrap();
    let words: String = tree.tokens().map(|token| token.word()).collect();
    assert_eq!(words, text);
}

#[test]
fn an_empty_text_with_priorities_and_precedence() {
    let grammar = r#"
start: e
e: "*"
e.2: [y] y? x
x.2: e* | (e | x) y?
y.1: e* e e | [y] y
%left "*"
"#;
    assert_parses(grammar, "");
}

#[test]
fn an_empty_text_with_precedence() {
    let grammar = r#"
start: e
e: "*"
e: [y] y? x
x: e* | (e | x) y?
y: e* e e | [y] y
%left "*"
"#;
    assert_parses(grammar, "");
}

/// This one was fast before, as the grammar is expanded in another way without `%left`.
#[test]
fn an_empty_text_with_priorities() {
    let grammar = r#"
start: e
e: "*"
e.2: [y] y? x
x.2: e* | (e | x) y?
y.1: e* e e | [y] y
"#;
    assert_parses(grammar, "");
}

#[test]
fn operators_with_priorities_and_precedence() {
    let grammar = r#"
start: e
e: "a" | e "+" e | e "*" e
e.2: [y] y? x | W "b" "+" W
x.2: e* | (e | x) _z y? y
y.1: e* e e | "a" e | [y] y
_z.2: y?
W: /[ab]+/
%left "+"
%left "*"
"#;
    assert_parses(grammar, "a+a*");
}

/// Choosing the tree takes little time here, but the tree is huge: it has the same parts many
/// times. Only `max_memory` can stop that.
#[test]
fn a_huge_tree_is_stopped_by_the_memory_limit() {
    let grammar = r#"
start: e
e: "a" | "*" | "b"
e: y? y? [y] | e*
x.1: (e | x) | [y] | [x]
y: [y] [x] (y | _z)? y?
_z: [y]
%right "b"
"#;
    let config = ParserConfig {
        max_memory: Some(16 << 20),
        ..ParserConfig::default()
    };
    let result = time_limit::parse(grammar, "*a", config);
    assert!(matches!(
        result,
        Err(SwiftletError::Parse(ParseError::MemoryLimit { .. }))
    ));
}
