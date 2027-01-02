//! Checks that parsers read from data do the same as those that the data was made from.

use swiftlet::Ambiguity;
use swiftlet::compiled::{decode, encode};
use swiftlet::preclude::*;

const CALC: &str = r#"
    start: sum
    ?sum: sum "+" product -> add | sum "-" product -> add | product
    ?product: product "*" atom | atom
    ?atom: NUMBER | "(" sum ")" | "-" atom -> neg
    NUMBER: /\d+(\.\d+)?/
    WS: /[ \t\n]+/
    %ignore WS
"#;

const PRECEDENCE: &str = r#"
    start: e
    e: e "-" e | e "*" e | e "^" e | INT
    %left "-"
    %left "*"
    %right "^"
    %import INT
"#;

/// Patterns that need a regex, flags, priorities, and terminals that compete.
const TERMINALS: &str = r#"
    start: (KEYWORD | NAME | _HIDDEN | "end"i | /x(?!y)/ | "é".."ü" | ESCAPED)+
    KEYWORD.2: "if" | "else"
    NAME: /(?!(fiz|buz)z\b)[a-z]*z/i
    _HIDDEN: /\d\w?/
    ESCAPED: /'(\\.|[^'])*'/s
    %ignore " "
    %ignore /#[^\n]*\n/
"#;

const AMBIGUOUS: &str = r#"
    start: e
    e.2: e "-" e | e "*" e -> times
    e.1: INT | INT INT -> pair
    %import INT
"#;

fn configs(algorithms: &[Algorithm]) -> Vec<ParserConfig> {
    let configs = algorithms.iter().flat_map(|algorithm| {
        [(true, false), (false, false), (true, true), (false, true)].map(
            |(keep_all_tokens, maybe_placeholders)| {
                ParserConfig::default()
                    .algorithm(algorithm.clone())
                    .keep_all_tokens(keep_all_tokens)
                    .maybe_placeholders(maybe_placeholders)
            },
        )
    });
    configs.collect()
}

/// Returns the configurations for Earley.
fn earley_configs() -> Vec<ParserConfig> {
    let configs = configs(&[Algorithm::Earley]);
    let with = |ambiguity: Ambiguity| {
        let configs = configs.clone().into_iter();
        configs.map(move |config| config.ambiguity(ambiguity.clone()))
    };
    with(Ambiguity::Resolve)
        .chain(with(Ambiguity::Explicit))
        .collect()
}

fn outcome(parser: &Parser, text: &str) -> String {
    match parser.parse(text) {
        Ok(tree) => format!("{tree:?}"),
        Err(error) => error.to_string(),
    }
}

/// Returns whether the grammar has no conflict, and so could be compared.
fn check(grammar: &str, config: &ParserConfig, texts: &[String]) -> bool {
    let create = || {
        let swiftlet = Swiftlet::from_str(grammar).unwrap_or_else(|e| panic!("{e}\n{grammar}"));
        swiftlet.parser(config.clone())
    };
    let original = create();
    let data = encode(&original);
    assert_eq!(data.is_some(), original.check().is_ok(), "{grammar}");
    let Some(data) = data else { return false };
    // Programs would otherwise differ from build to build.
    assert_eq!(encode(&create()).as_ref(), Some(&data), "{grammar}");

    let parser = decode(&data, config.clone(), None).unwrap();
    assert_eq!(encode(&parser).as_ref(), Some(&data), "{grammar}");
    assert_eq!(parser.node_names(), original.node_names(), "{grammar}");
    assert!(parser.check().is_ok());
    for text in texts {
        assert_eq!(
            outcome(&parser, text),
            outcome(&original, text),
            "{text:?}\n{grammar}"
        );
    }
    true
}

/// Returns every text of up to `length` of the `pieces`.
fn texts(pieces: &[&str], length: usize) -> Vec<String> {
    let mut all = vec![String::new()];
    let mut from = 0;
    for _ in 0..length {
        let to = all.len();
        for index in from..to {
            all.extend(
                pieces
                    .iter()
                    .map(|piece| format!("{}{piece}", all[index]))
                    .collect::<Vec<_>>(),
            );
        }
        from = to;
    }
    all
}

#[test]
fn typical_grammars_work() {
    let configs = configs(&[Algorithm::LALR, Algorithm::CLR]).into_iter();
    for config in configs.chain(earley_configs()) {
        for (grammar, pieces) in [
            (CALC, ["1", "2.5", "+", "-", "*", "(", ")", " \n"]),
            (PRECEDENCE, ["1", "23", "-", "*", "^", "-", "4", " "]),
            (
                TERMINALS,
                ["if", "z", "x", "7", "'\\'\n'", "ENDy", "# \n", "é "],
            ),
        ] {
            assert!(check(grammar, &config, &texts(&pieces, 4)));
        }
    }
}

#[test]
fn ambiguous_grammars_work_with_earley() {
    for config in earley_configs() {
        for start in ["start", "e"] {
            let texts = texts(&["1", " ", "-", "*", "23"], 4);
            let config = config.clone().start(start.to_string());
            assert!(check(AMBIGUOUS, &config, &texts));
            assert!(check(
                &format!("{AMBIGUOUS} %ignore \" \""),
                &config,
                &texts
            ));
        }
        // A rule that is listed twice, and a hidden start rule.
        let grammar =
            "start: _s\n_s: x | x | (x | \"b\")+ | (\"b\" | x)+\nx: \"a\" | \"a\" | \"a\"?";
        for start in ["start", "_s"] {
            let config = config.clone().start(start.to_string());
            assert!(check(grammar, &config, &texts(&["a", "b"], 5)));
        }
    }
}

#[test]
fn random_grammars_work() {
    let mut seed = 1u64;
    let mut random = |limit: u64| {
        seed = seed
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (seed >> 33) % limit
    };
    let texts = texts(&["a", "b", "c"], 5);
    let mut checked = 0;
    for _ in 0..400 {
        let mut grammar = String::from("C: /c+/\n%ignore \"d\"\n");
        for name in ["start", "?x", "y", "_z"] {
            let mut alternatives: Vec<String> = (0..1 + random(3))
                .map(|_| {
                    let symbols: Vec<String> = (0..1 + random(3))
                        .map(|_| {
                            let symbol =
                                ["x", "y", "_z", "\"a\"", "\"b\"", "C"][random(6) as usize];
                            format!("{symbol}{}", ["", "", "?", "+"][random(4) as usize])
                        })
                        .collect();
                    let alias = ["", "", " -> p", " -> y"][random(4) as usize];
                    format!("{}{alias}", symbols.join(" "))
                })
                .collect();
            alternatives.push(["\"a\"", "\"b\"", "C"][random(3) as usize].to_string());
            let mark = ["", "!"][random(2) as usize];
            grammar += &format!("{mark}{name}: {}\n", alternatives.join(" | "));
        }
        for config in configs(&[Algorithm::LALR, Algorithm::CLR]) {
            checked += usize::from(check(&grammar, &config, &texts));
        }
        for config in earley_configs() {
            // Some of these texts have a great many trees.
            let config = config.max_memory(1_000_000);
            assert!(check(&grammar, &config, &texts[..40]));
        }
    }
    assert!(checked > 100, "{checked}");
}

#[test]
fn unsuitable_data_is_not_read() {
    let [config, ..] = &configs(&[Algorithm::LALR])[..] else {
        unreachable!()
    };
    let swiftlet = Swiftlet::from_str(CALC).unwrap();
    let data = encode(&swiftlet.parser(config.clone())).unwrap();
    for length in 0..data.len() {
        assert!(decode(&data[..length], config.clone(), None).is_none());
    }
    let with = |algorithm, start: &str| {
        ParserConfig::default()
            .algorithm(algorithm)
            .start(start.to_string())
    };
    assert!(decode(&data, with(Algorithm::LALR, "start"), None).is_some());
    assert!(decode(&data, with(Algorithm::CLR, "start"), None).is_none());
    assert!(decode(&data, with(Algorithm::LALR, "sum"), None).is_none());
    assert!(decode(&data, with(Algorithm::Earley, "start"), None).is_none());

    // With tables, with a precedence, and with a conflict.
    for grammar in [CALC, PRECEDENCE, AMBIGUOUS] {
        let swiftlet = Swiftlet::from_str(grammar).unwrap();
        let data = encode(&swiftlet.parser(ParserConfig::default())).unwrap();
        for length in 0..data.len() {
            assert!(decode(&data[..length], ParserConfig::default(), None).is_none());
        }
        assert!(decode(&data, with(Algorithm::Earley, "start"), None).is_some());
        assert!(decode(&data, with(Algorithm::LALR, "start"), None).is_none());
    }
}
