//! Tests for `ParserConfig::maybe_placeholders`. What the trees look like is in
//! `tests/grammar/optional.json`, which all packages run.

use swiftlet::preclude::*;

const WORDS: &str = "\nA: \"a\"\nB: \"b\"\nX: \"x\"";

fn algorithms() -> [Algorithm; 3] {
    [Algorithm::Earley, Algorithm::CLR, Algorithm::LALR]
}

fn config(algorithm: Algorithm) -> ParserConfig {
    ParserConfig::default()
        .algorithm(algorithm)
        .keep_all_tokens(false)
}

/// Writes the words of a tree, with its children in brackets.
fn words(ast: &Ast) -> String {
    match ast {
        Ast::Token(token) => token.word().to_string(),
        Ast::Missing => "-".to_string(),
        Ast::Tree(_, children) => {
            let children: Vec<String> = children.iter().map(words).collect();
            format!("({})", children.join(" "))
        }
    }
}

fn check(grammar: &str, cases: &[(&str, &str)]) {
    let swiftlet = Swiftlet::from_str(&format!("{grammar}{WORDS}")).unwrap();
    for algorithm in algorithms() {
        let parser = swiftlet.parser(config(algorithm.clone()).maybe_placeholders(true));
        for (text, expected) in cases {
            let tree = parser.parse(text).unwrap();
            assert_eq!(words(&tree), *expected, "{algorithm} {grammar} {text:?}");
        }
    }
}

/// Lark rejects these grammars, because a text can leave out either part. Swiftlet takes the parts
/// from the left.
#[test]
fn parts_that_can_take_each_others_place_fill_up_from_the_left() {
    check(
        "start: X [A] [A]",
        &[("x", "(x - -)"), ("xa", "(x a -)"), ("xaa", "(x a a)")],
    );
    check("start: X A? [A]", &[("x", "(x -)"), ("xa", "(x a -)")]);
    check("start: X ([A])?", &[("x", "(x -)"), ("xa", "(x a)")]);
    check(
        "start: X ([A])~2",
        &[("x", "(x - -)"), ("xa", "(x a -)"), ("xaa", "(x a a)")],
    );
    check(
        "start: X [A B]~2",
        &[("x", "(x - - - -)"), ("xab", "(x a b - -)")],
    );
}

#[test]
fn a_start_rule_can_be_missing() {
    check("?start: [A]", &[("", "-"), ("a", "a")]);
    check("start: [A]", &[("", "(-)"), ("a", "(a)")]);
}

/// Each of these optional parts doubles the number of alternatives, so some are moved to a rule of
/// their own.
#[test]
fn many_optional_parts_keep_their_places() {
    let grammar = format!("start: {} X", "[A B] ".repeat(3)) + &"[B] [A \"y\"] ".repeat(5);
    let swiftlet = Swiftlet::from_str(&format!("{grammar}{WORDS}")).unwrap();
    for algorithm in [Algorithm::Earley] {
        let parser = swiftlet.parser(config(algorithm).maybe_placeholders(true));
        for (text, count) in [("x", 17), ("abx", 17), ("ababxbaybay", 17)] {
            let tree = parser.parse(text).unwrap();
            assert_eq!(tree.children().unwrap().len(), count, "{text} {tree}");
        }
    }
}

/// Without the option, these two groups are one rule. With it, they leave different nodes.
#[test]
fn similar_groups_are_told_apart() {
    check(
        "start: X (A [B] | B) X (A B? | B) X",
        &[("xaxax", "(x a - x a x)"), ("xabxabx", "(x a b x a b x)")],
    );
}

#[test]
fn parsers_of_one_grammar_do_not_affect_each_other() {
    let swiftlet = Swiftlet::from_str(&format!("start: X [\"y\" A]{WORDS}")).unwrap();
    for algorithm in algorithms() {
        for _ in 0..2 {
            for (keeps, placeholders, expected) in [
                (false, false, "(x)"),
                (false, true, "(x -)"),
                (true, false, "(x)"),
                (true, true, "(x - -)"),
            ] {
                let config = config(algorithm.clone())
                    .keep_all_tokens(keeps)
                    .maybe_placeholders(placeholders);
                let tree = swiftlet.parser(config).parse("x").unwrap();
                assert_eq!(words(&tree), expected);
            }
        }
    }
}

#[test]
fn all_trees_of_an_ambiguous_text_have_placeholders() {
    let swiftlet = Swiftlet::from_str(&format!("start: e\ne: e [A] e | X{WORDS}")).unwrap();
    let config = config(Algorithm::Earley)
        .ambiguity(swiftlet::Ambiguity::Explicit)
        .maybe_placeholders(true);
    let tree = swiftlet.parser(config).parse("xxx").unwrap();
    let mut found: Vec<String> = tree
        .trees_named("start")
        .unwrap()
        .into_iter()
        .map(words)
        .collect();
    found.sort();
    assert_eq!(found, ["((((x) - (x)) - (x)))", "(((x) - ((x) - (x))))"]);
}

#[test]
fn long_lists_and_memory_limits_work() {
    let text = "x".repeat(20_000);
    let list = Swiftlet::from_str(&format!("start: item\nitem: X [A] [item]{WORDS}")).unwrap();
    for algorithm in algorithms() {
        let config = config(algorithm).maybe_placeholders(true);
        let tree = list.parser(config.clone()).parse(&text).unwrap();
        // One for each `[A]`, and one for the last `[item]`.
        let missing = tree.iter_all().filter(|node| node.is_missing()).count();
        assert_eq!(missing, text.len() + 1);
        tree.drop_deep();
        let error = list
            .parser(config.max_memory(100_000))
            .parse(&text)
            .unwrap_err();
        assert!(error.to_string().contains("more memory"), "{error}");
    }
}

#[test]
fn missing_nodes_have_no_name_and_no_position() {
    let missing = Ast::Missing;
    assert!(missing.is_missing() && !missing.is_suppressed() && !missing.is_anonymous());
    assert_eq!(
        (missing.span(), missing.tree_name(), missing.last_child()),
        (None, None, None)
    );
    assert!(missing.as_tree().is_none() && missing.as_token().is_none());
    assert!(missing.children().is_none() && missing.trees_named("x").is_none());
    let tree = Ast::Tree("x".into(), vec![missing]);
    assert!(!tree.is_missing());
    assert_eq!(tree.inline_text(), "Tree(\"x\", [None])");
    tree.pretty_print();
}
