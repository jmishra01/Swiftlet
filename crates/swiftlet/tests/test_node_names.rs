//! Tests for `Parser::node_names`.

use std::collections::BTreeSet;
use swiftlet::Ambiguity;
use swiftlet::preclude::*;

fn configs() -> Vec<(ParserConfig, Ambiguity)> {
    let mut configs = Vec::new();
    for (algorithm, ambiguity) in [
        (Algorithm::Earley, Ambiguity::Resolve),
        (Algorithm::Earley, Ambiguity::Explicit),
        (Algorithm::CLR, Ambiguity::Resolve),
        (Algorithm::LALR, Ambiguity::Resolve),
    ] {
        for (keep_all_tokens, maybe_placeholders) in
            [(true, false), (false, false), (true, true), (false, true)]
        {
            let config = ParserConfig::default()
                .algorithm(algorithm.clone())
                .ambiguity(ambiguity.clone())
                .keep_all_tokens(keep_all_tokens)
                .maybe_placeholders(maybe_placeholders);
            configs.push((config, ambiguity.clone()));
        }
    }
    configs
}

fn collect_names(ast: &Ast, names: &mut BTreeSet<String>) {
    if let Ast::Tree(name, children) = ast {
        names.insert(name.to_string());
        children
            .iter()
            .for_each(|child| collect_names(child, names));
    }
}

/// Returns every text of up to `length` characters from `characters`.
fn texts(characters: &str, length: usize) -> Vec<String> {
    let mut all = vec![String::new()];
    let mut last = all.clone();
    for _ in 0..length {
        last = last
            .iter()
            .flat_map(|text| characters.chars().map(move |next| format!("{text}{next}")))
            .collect();
        all.extend(last.iter().cloned());
    }
    all
}

fn names(grammar: &str, start: &str, algorithm: Algorithm, keep_all_tokens: bool) -> Vec<String> {
    let config = ParserConfig::default()
        .start(start.to_string())
        .algorithm(algorithm)
        .keep_all_tokens(keep_all_tokens);
    Swiftlet::from_str(grammar)
        .unwrap()
        .parser(config)
        .node_names()
}

#[test]
fn rules_without_nodes_are_left_out() {
    let grammar = r#"
        start: sum
        ?sum: sum "+" product -> add | sum "-" product -> add | product
        ?product: product "*" atom -> mul | atom
        ?atom: INT | "(" sum ")"
        unused: INT
        %import INT
    "#;
    let lalr = |keep| names(grammar, "start", Algorithm::LALR, keep);
    assert_eq!(lalr(false), ["add", "mul", "start"]);
    // The parentheses count as children here.
    assert_eq!(lalr(true), ["add", "atom", "mul", "start"]);
}

#[test]
fn a_rule_with_aliases_needs_a_node_only_without_them() {
    let all = "start: \"a\" -> x | \"b\" -> y";
    let some = "start: \"a\" -> x | \"b\"";
    assert_eq!(names(all, "start", Algorithm::LALR, true), ["x", "y"]);
    assert_eq!(names(some, "start", Algorithm::LALR, true), ["start", "x"]);
}

#[test]
fn hidden_start_rules_are_named_if_they_become_the_root() {
    let grammar = "_s: x\nx: \"a\"";
    assert_eq!(names(grammar, "_s", Algorithm::LALR, true), ["_s", "x"]);
    assert_eq!(names(grammar, "_s", Algorithm::Earley, true), ["x"]);
    assert!(names(grammar, "missing", Algorithm::Earley, true).is_empty());
}

/// Compares the names with those in the trees of all short texts, for random grammars.
#[test]
fn trees_have_no_other_names() {
    let mut seed = 1u64;
    let mut random = |limit: u64| {
        seed = seed
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (seed >> 33) % limit
    };
    let texts = texts("ab", 5);
    let (mut exact, mut left_out, mut total) = (0, 0, 0);
    for _ in 0..150 {
        let mut grammar = String::from("B: \"b\"\n");
        for name in ["start", "x", "y", "_z"] {
            let expand = if name == "x" { "?" } else { "" };
            let mark = ["", "", "!"][random(3) as usize];
            let mut alternatives: Vec<String> = (0..1 + random(3))
                .map(|_| {
                    let symbols: Vec<String> = (0..1 + random(3))
                        .map(|_| {
                            let symbol =
                                ["x", "y", "_z", "\"a\"", "B", "(\"a\" | B)"][random(6) as usize];
                            let operator = ["", "", "", "?", "+"][random(5) as usize];
                            format!("{symbol}{operator}")
                        })
                        .collect();
                    let alias = ["", "", "", " -> p", " -> q", " -> y"][random(6) as usize];
                    format!("{}{alias}", symbols.join(" "))
                })
                .collect();
            alternatives.push(["\"a\"", "B"][random(2) as usize].to_string());
            grammar += &format!("{mark}{expand}{name}: {}\n", alternatives.join(" | "));
        }
        let swiftlet = Swiftlet::from_str(&grammar).unwrap();
        for (config, ambiguity) in configs() {
            // Such trees can be too many to list.
            let config = config.max_memory(Some(1_000_000));
            let parser = swiftlet.parser(config.clone());
            let expected: BTreeSet<String> = parser.node_names().into_iter().collect();
            let mut found = BTreeSet::new();
            for text in &texts {
                if let Ok(tree) = parser.parse(text) {
                    collect_names(&tree, &mut found);
                }
            }
            assert!(
                found.is_subset(&expected),
                "{found:?} but {expected:?}\n{config}\n{grammar}"
            );
            left_out += usize::from(!expected.contains("x"));
            // Only this mode shows every tree, but `_ambiguity` just for ambiguous grammars.
            if matches!(ambiguity, Ambiguity::Explicit) {
                found.insert("_ambiguity".to_string());
                total += 1;
                exact += usize::from(found == expected);
            }
        }
    }
    // Names that never occur would make people write code that never runs. The rest needs longer
    // texts.
    assert!(exact * 100 > total * 95, "{exact} of {total}");
    assert!(left_out > 0);
}
