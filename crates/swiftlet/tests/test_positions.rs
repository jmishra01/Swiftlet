//! Positions of trees that the shared cases in `tests/grammar` cannot check.

use std::ops::Range;
use swiftlet::actions::{Actions, Children, Lexeme};
use swiftlet::ast::NodeName;
use swiftlet::error::SwiftletError;
use swiftlet::{Algorithm, Ambiguity, Ast, ParserConfig, Swiftlet, line_column};

const GRAMMAR: &str = r#"
start: statement* end
statement: NAME "=" value ";"
?value: INT | "(" value ")" | value "+" INT -> add
end: "."?
NAME: /[a-z]+/
%import (INT, WS)
%ignore WS
"#;

/// An ambiguous grammar, for which Earley has no tables.
const AMBIGUOUS: &str = r#"
start: e
?e: e "+" e -> add | "(" e ")" -> group | INT | "[" x "]"
x: "!"*
%import (INT, WS)
%ignore WS
"#;

/// Lists the names and positions of rules in the order in which actions see them.
struct Spans;

impl<'t> Actions<'t> for Spans {
    type Value = Vec<(String, Option<Range<usize>>)>;
    type Error = SwiftletError;

    fn token(&mut self, _: &str, _: Lexeme<'t>) -> Result<Self::Value, SwiftletError> {
        Ok(Vec::new())
    }

    fn rule(
        &mut self,
        rule: &str,
        children: Children<'_, Self::Value>,
    ) -> Result<Self::Value, SwiftletError> {
        let found = (rule.to_string(), children.span());
        Ok(children.flatten().chain([found]).collect())
    }
}

fn spans(ast: &Ast) -> Vec<(String, Option<Range<usize>>)> {
    match ast {
        Ast::Token(_) | Ast::Missing => Vec::new(),
        Ast::Tree(name, children) => {
            assert_eq!(name.span(), ast.span());
            let found = (name.to_string(), ast.span());
            children.iter().flat_map(spans).chain([found]).collect()
        }
    }
}

#[test]
fn actions_get_the_positions_of_the_tree() {
    for (grammar, text, algorithms) in [
        (
            GRAMMAR,
            " a = (1 + 2);\nb = 3; ",
            &[Algorithm::Earley, Algorithm::CLR, Algorithm::LALR][..],
        ),
        (AMBIGUOUS, "1 + (2) + [ ] + [!! ] ", &[Algorithm::Earley]),
    ] {
        let grammar = Swiftlet::from_str(grammar).unwrap();
        for algorithm in algorithms {
            for ambiguity in [Ambiguity::Resolve, Ambiguity::Explicit] {
                for keeps in [true, false] {
                    let config = ParserConfig::default()
                        .algorithm(algorithm.clone())
                        .ambiguity(ambiguity.clone())
                        .keep_all_tokens(keeps);
                    let parser = grammar.parser(config);
                    let expected = spans(&parser.parse(text).unwrap());
                    assert!(expected.len() >= 5);
                    let found = parser.parse_with(text, &mut Spans).unwrap();
                    assert_eq!(found, expected, "{algorithm:?} {ambiguity:?} {keeps}");
                }
            }
        }
    }
}

#[test]
fn names_are_equal_wherever_their_nodes_are() {
    let parser = Swiftlet::from_str(GRAMMAR)
        .unwrap()
        .parser(ParserConfig::default());
    let (one, other) = (
        parser.parse("a=1;").unwrap(),
        parser.parse("  a=1;").unwrap(),
    );
    assert_eq!(one, other);
    assert_ne!(one.span(), other.span());

    let by_hand = Ast::Tree(NodeName::from("start"), Vec::new());
    assert_eq!(by_hand.span(), None);
}

#[test]
fn nodes_stay_small() {
    // A position must not make trees take more memory.
    assert!(size_of::<Ast>() <= 56);
}

#[test]
fn lines_and_columns_start_at_one() {
    let text = "é\n\nab";
    let found: Vec<_> = [0, 2, 3, 4, 5, 6]
        .map(|offset| line_column(text, offset))
        .to_vec();
    assert_eq!(found, [(1, 1), (1, 2), (2, 1), (3, 1), (3, 2), (3, 3)]);
}
