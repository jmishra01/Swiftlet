//! Checks that do not depend on one grammar: the three algorithms agree with each other,
//! ambiguous results are the same on every run, and random input never panics.
//!
//! The random inputs come from a small seeded generator, so a failure can be reproduced.

use swiftlet::grammar::Algorithm;
use swiftlet::{Ambiguity, Parser, ParserConfig, Swiftlet};

/// Small deterministic generator (xorshift), so the tests need no extra dependency.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }

    fn pick<'a>(&mut self, items: &[&'a str]) -> &'a str {
        items[self.below(items.len())]
    }
}

const EXPRESSIONS: &str = "start: sum\n\
    sum: product (\"+\" product)*\n\
    product: atom (\"*\" atom)*\n\
    atom: INT | \"(\" sum \")\"\n\
    %import (WS, INT)\n\
    %ignore WS";

fn parser(grammar: &str, algorithm: Algorithm, ambiguity: Ambiguity) -> Parser {
    Swiftlet::from_str(grammar)
        .unwrap_or_else(|err| panic!("{err}\n{grammar}"))
        .parser(
            ParserConfig::default()
                .algorithm(algorithm)
                .ambiguity(ambiguity)
                .max_memory(Some(64 * 1024 * 1024)),
        )
}

/// Writes a random expression that the grammar accepts.
fn expression(rng: &mut Rng, depth: usize, out: &mut String) {
    if depth == 0 || rng.below(3) == 0 {
        out.push_str(&rng.below(100).to_string());
        return;
    }
    match rng.below(4) {
        0 => {
            out.push('(');
            expression(rng, depth - 1, out);
            out.push(')');
        }
        1 => {
            expression(rng, depth - 1, out);
            out.push_str(rng.pick(&[" + ", "+", " * ", "*"]));
            expression(rng, depth - 1, out);
        }
        _ => {
            expression(rng, depth - 1, out);
            out.push_str(rng.pick(&[" + ", " * "]));
            expression(rng, depth - 1, out);
        }
    }
}

/// Makes a small change to the text, so that many results are errors.
fn mutate(rng: &mut Rng, text: &str) -> String {
    let mut chars: Vec<char> = text.chars().collect();
    let symbols = ['+', '*', '(', ')', '1', ' ', 'x'];
    match rng.below(3) {
        0 if !chars.is_empty() => {
            let at = rng.below(chars.len());
            chars.remove(at);
        }
        1 => {
            let at = rng.below(chars.len() + 1);
            chars.insert(at, symbols[rng.below(symbols.len())]);
        }
        _ if !chars.is_empty() => {
            let at = rng.below(chars.len());
            chars[at] = symbols[rng.below(symbols.len())];
        }
        _ => {}
    }
    chars.into_iter().collect()
}

#[test]
fn algorithms_agree_on_generated_expressions() {
    let clr = parser(EXPRESSIONS, Algorithm::CLR, Ambiguity::Resolve);
    let lalr = parser(EXPRESSIONS, Algorithm::LALR, Ambiguity::Resolve);
    let earley = parser(EXPRESSIONS, Algorithm::Earley, Ambiguity::Resolve);

    let mut rng = Rng(0x5eed_1234_abcd_0001);
    for _ in 0..300 {
        let mut valid = String::new();
        expression(&mut rng, 4, &mut valid);
        let texts = [mutate(&mut rng, &valid), valid];

        for text in texts {
            let results = [
                ("CLR", clr.parse(&text)),
                ("LALR", lalr.parse(&text)),
                ("Earley", earley.parse(&text)),
            ];
            let first_ok = results[0].1.is_ok();
            for (name, result) in &results {
                assert_eq!(
                    result.is_ok(),
                    first_ok,
                    "{name} and CLR disagree on {text:?}"
                );
            }
            if first_ok {
                let trees: Vec<String> = results
                    .iter()
                    .map(|(_, result)| format!("{:?}", result.as_ref().unwrap()))
                    .collect();
                assert_eq!(trees[0], trees[1], "LALR tree differs for {text:?}");
                assert_eq!(trees[0], trees[2], "Earley tree differs for {text:?}");
            }
        }
    }
}

#[test]
fn explicit_ambiguity_is_the_same_on_every_run() {
    let grammar = r#"
        e: t
        x: t "+" t
        y: t "-" t
        t: x | y | i
        i: "id"
        %import WS
        %ignore WS
        "#;
    let parser = Swiftlet::from_str(grammar).unwrap().parser(
        ParserConfig::default()
            .start("e".to_string())
            .algorithm(Algorithm::Earley)
            .ambiguity(Ambiguity::Explicit),
    );

    let first = parser.parse("id + id - id").unwrap();
    // Both derivations sit under one `_ambiguity` node, in the same order every time.
    let (name, children) = first.as_tree().expect("a tree");
    assert_eq!(name, "_ambiguity");
    assert_eq!(children.len(), 2);

    let expected = format!("{first:?}");
    for _ in 0..200 {
        let again = parser.parse("id + id - id").unwrap();
        assert_eq!(format!("{again:?}"), expected);
    }
}

#[test]
fn random_grammars_and_texts_never_panic() {
    let pieces = [
        "a", "b", "A", "B", ":", "|", "(", ")", "*", "+", "?", "\"x\"", "\"", "/a+/", "/", " ",
        "\n", "%ignore", "%import", "%left", "%right", "->", "[", "]", ".", "..", "_", "\\",
    ];
    let text_chars = ['a', 'b', 'x', ' ', '(', ')', '+', '1', '\n'];

    let mut rng = Rng(0x0bad_5eed_0002_1111);
    let mut loaded = 0;
    for round in 0..1500 {
        // Every other grammar is built from rules, so that many of them load;
        // the rest are noise, which tests the error paths.
        let grammar = if round % 2 == 0 {
            random_rule_grammar(&mut rng)
        } else {
            let mut noise = String::new();
            for _ in 0..(1 + rng.below(20)) {
                noise.push_str(rng.pick(&pieces));
            }
            noise
        };
        let Ok(swiftlet) = Swiftlet::from_str(&grammar) else {
            continue;
        };
        loaded += 1;

        for algorithm in [Algorithm::Earley, Algorithm::CLR, Algorithm::LALR] {
            let config = ParserConfig::default()
                .algorithm(algorithm)
                .max_memory(Some(8 * 1024 * 1024));
            let Ok(text) = std::panic::catch_unwind(|| swiftlet.parser(config)) else {
                panic!("creating a parser panicked for {grammar:?}");
            };
            for _ in 0..3 {
                let input: String = (0..rng.below(12))
                    .map(|_| text_chars[rng.below(text_chars.len())])
                    .collect();
                let _ = text.parse(&input);
            }
        }
    }
    // Half the grammars are built from rules, so enough of them must load to exercise the parsers.
    assert!(loaded > 300, "only {loaded} random grammars loaded");
}

/// Writes a grammar with 1 to 4 rules, each with 1 to 3 alternatives of 1 to 3 symbols.
fn random_rule_grammar(rng: &mut Rng) -> String {
    let symbols = [
        "\"a\"",
        "\"b\"",
        "\"+\"",
        "\"(\" r0 \")\"",
        "INT",
        "r0",
        "r1",
        "r2",
        "r3",
    ];
    let rules = 1 + rng.below(4);
    let mut grammar = String::new();
    for rule in 0..rules {
        grammar.push_str(&format!("r{rule}:"));
        for alternative in 0..(1 + rng.below(3)) {
            if alternative > 0 {
                grammar.push_str(" |");
            }
            // Often let a rule end with text alone; a rule that can never end does not load.
            let choices = if alternative == 0 && rng.below(2) == 0 {
                &["\"a\"", "\"b\"", "\"+\"", "INT"][..]
            } else {
                &symbols[..]
            };
            for _ in 0..(1 + rng.below(3)) {
                grammar.push(' ');
                grammar.push_str(rng.pick(choices));
                grammar.push_str(rng.pick(&["", "", "*", "+", "?"]));
            }
        }
        grammar.push('\n');
    }
    grammar.push_str("%import (WS, INT)\n%ignore WS\n");
    grammar
}

/// Random grammars and texts: the three algorithms report a wrong text at the same place, and with
/// the same message.
#[test]
fn algorithms_agree_on_errors() {
    let mut rng = Rng(0x1234_5678_9abc_def1);
    let symbols = ["x", "y", "z", "\"a\"", "\"b\"", "\"c\"", "\"(\"", "\")\""];
    let (mut errors, mut grammars) = (0, 0);
    for _ in 0..600 {
        let mut grammar = String::new();
        for name in ["start", "x", "y", "z"] {
            let alternatives: Vec<String> = (0..1 + rng.below(3))
                .map(|_| {
                    let length = 1 + rng.below(3);
                    let parts: Vec<&str> = (0..length).map(|_| rng.pick(&symbols)).collect();
                    parts.join(" ")
                })
                .collect();
            grammar += &format!("{name}: {}\n", alternatives.join(" | "));
        }
        // Some rules never end.
        let Ok(swiftlet) = Swiftlet::from_str(&grammar) else {
            continue;
        };
        let parsers = [Algorithm::Earley, Algorithm::CLR, Algorithm::LALR]
            .map(|algorithm| swiftlet.parser(ParserConfig::default().algorithm(algorithm)));
        if parsers.iter().any(|parser| parser.check().is_err()) {
            continue;
        }
        grammars += 1;
        for _ in 0..40 {
            let length = rng.below(7);
            let text: String = (0..length)
                .map(|_| rng.pick(&["a", "b", "c", "(", ")", "?"]))
                .collect();
            let [earley, clr, lalr] = parsers
                .each_ref()
                .map(|parser| parser.parse(&text).map_err(|error| error.to_string()));
            assert_eq!(earley.is_ok(), clr.is_ok(), "{text:?}\n{grammar}");
            assert_eq!(clr, lalr, "{text:?}\n{grammar}");
            if let Err(error) = clr {
                assert_eq!(earley.unwrap_err(), error, "{text:?}\n{grammar}");
                errors += 1;
            }
        }
    }
    assert!(grammars > 100 && errors > 1000, "{grammars} {errors}");
}

/// An alias only changes a name in the tree. It must not change which texts fit, which rule wins,
/// or whether there is a conflict.
#[test]
fn aliases_change_only_names() {
    let mut rng = Rng(0x1234_5678_9abc_def1);
    let mut texts = vec![String::new()];
    for index in 0..121 {
        texts.extend(["a", "b", "c"].map(|next| format!("{}{next}", texts[index])));
    }
    let (mut conflicts, mut settled, mut parsed) = (0, 0, 0);
    for _ in 0..600 {
        let (mut plain, mut aliased) = (String::new(), String::new());
        let mut names = Vec::new();
        let mut has_priorities = false;
        for name in ["start", "x", "y", "z"] {
            let mut alternatives: Vec<String> = Vec::new();
            for _ in 0..1 + rng.below(3) {
                // The rules often match the same words.
                let (length, symbols) = if name == "start" {
                    (3, &["x", "y", "z", "\"b\"", "\"c\""][..])
                } else {
                    (2, &["\"a\"", "\"a\"", "\"b\"", "z"][..])
                };
                let parts: Vec<&str> = (0..1 + rng.below(length))
                    .map(|_| rng.pick(symbols))
                    .collect();
                let alternative = parts.join(" ");
                if !alternatives.contains(&alternative) {
                    alternatives.push(alternative);
                }
            }
            let priority = rng.pick(&["", "", ".1", ".2", ".3"]);
            has_priorities |= !priority.is_empty();
            for (index, alternative) in alternatives.iter().enumerate() {
                let line = format!("{name}{priority}: {alternative}");
                plain += &format!("{line}\n");
                aliased += &line;
                if rng.below(2) == 0 {
                    let alias = format!("{name}q{index}");
                    aliased += &format!(" -> {alias}");
                    names.push((format!("\"{alias}\""), format!("\"{name}\"")));
                }
                aliased += "\n";
            }
        }
        if Swiftlet::from_str(&plain).is_err() {
            continue;
        }
        for algorithm in [Algorithm::CLR, Algorithm::LALR] {
            let [plain_parser, aliased_parser] = [&plain, &aliased]
                .map(|grammar| parser(grammar, algorithm.clone(), Ambiguity::Resolve));
            let is_settled = plain_parser.check().is_ok();
            let result = aliased_parser.check();
            assert_eq!(
                result.is_ok(),
                is_settled,
                "{algorithm}: {result:?}\n{aliased}"
            );
            if !is_settled {
                conflicts += 1;
                continue;
            }
            settled += usize::from(has_priorities);
            for text in &texts {
                let expected = plain_parser
                    .parse(text)
                    .ok()
                    .map(|tree| format!("{tree:?}"));
                let found = aliased_parser.parse(text).ok().map(|tree| {
                    let tree = format!("{tree:?}");
                    let renamed = names.iter();
                    renamed.fold(tree, |tree, (alias, name)| tree.replace(alias, name))
                });
                assert_eq!(found, expected, "{algorithm}: {text}\n{aliased}");
                parsed += usize::from(expected.is_some());
            }
        }
    }
    assert!(
        conflicts > 100 && settled > 100 && parsed > 1000,
        "{conflicts} {settled} {parsed}"
    );
}

/// Returns every text of up to five of the letters `a`, `b` and `c`.
fn short_texts() -> Vec<String> {
    let mut texts = vec![String::new()];
    for index in 0..121 {
        texts.extend(["a", "b", "c"].map(|next| format!("{}{next}", texts[index])));
    }
    texts
}

/// `x.2: a | b` means the same as the lines `x.2: a` and `x.2: b`.
#[test]
fn alternatives_can_be_on_one_line_or_several() {
    let mut rng = Rng(0x0fed_cba9_8765_4321);
    let texts = short_texts();
    let (mut conflicts, mut settled, mut parsed) = (0, 0, 0);
    for _ in 0..600 {
        let (mut lines, mut joined) = (String::new(), String::new());
        let mut shared: Vec<String> = Vec::new();
        for name in ["start", "x", "y", "z"] {
            let symbols = if name == "start" {
                &["x", "y", "z", "\"b\"", "\"c\""][..]
            } else {
                &["\"a\"", "\"a\"", "\"b\"", "z"][..]
            };
            let mut alternatives: Vec<String> = Vec::new();
            for _ in 0..1 + rng.below(3) {
                let parts: Vec<&str> = (0..1 + rng.below(2)).map(|_| rng.pick(symbols)).collect();
                let alternative = parts.join(" ");
                if !alternatives.contains(&alternative) {
                    alternatives.push(alternative);
                }
            }
            // Some rules have the same alternatives.
            if name == "x" {
                shared.clone_from(&alternatives);
            } else if name == "y" && rng.below(3) == 0 {
                alternatives.clone_from(&shared);
            }
            let name = format!("{name}{}", rng.pick(&["", "", ".1", ".2", ".3"]));
            for alternative in &alternatives {
                lines += &format!("{name}: {alternative}\n");
            }
            joined += &format!("{name}: {}\n", alternatives.join(" | "));
        }
        if Swiftlet::from_str(&lines).is_err() {
            continue;
        }
        for algorithm in [Algorithm::CLR, Algorithm::LALR] {
            let [lines_parser, joined_parser] = [&lines, &joined]
                .map(|grammar| parser(grammar, algorithm.clone(), Ambiguity::Resolve));
            let is_settled = lines_parser.check().is_ok();
            let result = joined_parser.check();
            assert_eq!(
                result.is_ok(),
                is_settled,
                "{algorithm}: {result:?}\n{joined}"
            );
            if !is_settled {
                conflicts += 1;
                continue;
            }
            settled += 1;
            for text in &texts {
                let [expected, found] = [&lines_parser, &joined_parser]
                    .map(|parser| parser.parse(text).ok().map(|tree| format!("{tree:?}")));
                assert_eq!(found, expected, "{algorithm}: {text}\n{joined}");
                parsed += usize::from(expected.is_some());
            }
        }
    }
    assert!(
        conflicts > 100 && settled > 100 && parsed > 1000,
        "{conflicts} {settled} {parsed}"
    );
}

/// Priorities only settle conflicts. Without one, they change nothing, also if rules with
/// different priorities share a group.
#[test]
fn priorities_change_nothing_without_a_conflict() {
    let mut rng = Rng(0x7654_3210_fedc_ba98);
    let texts = short_texts();
    let (mut grammars, mut parsed) = (0, 0);
    for _ in 0..3000 {
        let (mut plain, mut with_priorities) = (String::new(), String::new());
        for name in ["start", "x", "y", "z"] {
            let symbols = if name == "start" {
                &["x", "y", "z", "\"c\""][..]
            } else {
                &[
                    "(\"a\" | \"b\")",
                    "(\"a\" | \"b\")",
                    "(\"a\" | \"b\")+",
                    "\"a\"+",
                    "\"b\"",
                    "\"c\"",
                    "z?",
                ][..]
            };
            let alternatives: Vec<String> = (0..1 + rng.below(2))
                .map(|_| {
                    let parts = (0..1 + rng.below(3)).map(|_| rng.pick(symbols));
                    parts.collect::<Vec<_>>().join(" ")
                })
                .collect();
            let alternatives = alternatives.join(" | ");
            plain += &format!("{name}: {alternatives}\n");
            let priority = rng.below(4);
            with_priorities += &format!("{name}.{priority}: {alternatives}\n");
        }
        if Swiftlet::from_str(&plain).is_err() {
            continue;
        }
        for algorithm in [Algorithm::CLR, Algorithm::LALR] {
            let [expected, found] = [&plain, &with_priorities]
                .map(|grammar| parser(grammar, algorithm.clone(), Ambiguity::Resolve));
            if expected.check().is_err() {
                continue;
            }
            let result = found.check();
            assert!(result.is_ok(), "{algorithm}: {result:?}\n{with_priorities}");
            grammars += 1;
            for text in &texts {
                let [expected, found] = [&expected, &found]
                    .map(|parser| parser.parse(text).ok().map(|tree| format!("{tree:?}")));
                assert_eq!(found, expected, "{algorithm}: {text}\n{with_priorities}");
                parsed += usize::from(expected.is_some());
            }
        }
    }
    assert!(grammars > 100 && parsed > 1000, "{grammars} {parsed}");
}
