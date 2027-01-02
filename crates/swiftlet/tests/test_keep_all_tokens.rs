//! Tests for `ParserConfig::keep_all_tokens`.

use swiftlet::Ambiguity;
use swiftlet::preclude::*;

/// Writes a tree as `name(child, child)`, with the text of tokens.
fn shape(ast: &Ast) -> String {
    match ast {
        Ast::Token(token) => token.word().to_string(),
        Ast::Missing => "None".to_string(),
        Ast::Tree(name, children) => {
            let children: Vec<String> = children.iter().map(shape).collect();
            format!("{name}({})", children.join(", "))
        }
    }
}

/// Parses with every algorithm and checks that the trees are equal.
fn parse(grammar: &str, text: &str, keep_all_tokens: bool) -> String {
    let swiftlet = Swiftlet::from_str(grammar).unwrap();
    let mut shapes = [
        (Algorithm::Earley, Ambiguity::Resolve),
        (Algorithm::Earley, Ambiguity::Explicit),
        (Algorithm::CLR, Ambiguity::Resolve),
        (Algorithm::LALR, Ambiguity::Resolve),
    ]
    .map(|(algorithm, ambiguity)| {
        let parser = swiftlet.parser(
            ParserConfig::default()
                .start("s".to_string())
                .algorithm(algorithm)
                .ambiguity(ambiguity)
                .keep_all_tokens(keep_all_tokens),
        );
        let first = shape(&parser.parse(text).unwrap());
        // After enough text, Earley switches to LR tables.
        for _ in 0..200 {
            assert_eq!(shape(&parser.parse(text).unwrap()), first);
        }
        first
    })
    .to_vec();
    shapes.dedup();
    assert_eq!(shapes.len(), 1, "{shapes:?}");
    shapes.remove(0)
}

#[test]
fn strings_in_rules_are_dropped_on_request() {
    let grammar = r#"
        s: s "+" t | t
        t: t "-" x | x
        x: INT
        %import INT
        "#;
    assert_eq!(
        parse(grammar, "1+2-3", true),
        "s(s(t(x(1))), +, t(t(x(2)), -, x(3)))"
    );
    assert_eq!(
        parse(grammar, "1+2-3", false),
        "s(s(t(x(1))), t(t(x(2)), x(3)))"
    );
}

#[test]
fn expanded_rules_count_children_without_strings() {
    let grammar = r#"
        s: atom
        ?atom: INT | "(" sum ")"
        sum: atom ("+" atom)*
        %import INT
        "#;
    assert_eq!(parse(grammar, "(1+2)", true), "s(atom((, sum(1, +, 2), )))");
    assert_eq!(parse(grammar, "(1+2)", false), "s(sum(1, 2))");
}

#[test]
fn regexes_and_named_terminals_stay() {
    let grammar = r#"
        s: "let"i NAME PLUS /[0-9]/ "a".."c" ";"
        NAME: "x"
        PLUS: "+"
        "#;
    assert_eq!(parse(grammar, "LETx+1b;", false), "s(x, +, 1, b)");
}

#[test]
fn a_keyword_stays_if_a_terminal_has_its_name() {
    let grammar = "s: \"if\" \"then\"\nIF: \"if\"\n";
    assert_eq!(parse(grammar, "ifthen", false), "s(if)");
}

#[test]
fn a_string_is_dropped_next_to_a_terminal_with_another_name() {
    let grammar = "s: \"+\" \"-\" PLUS\nPLUS: \"+\"\n";
    assert_eq!(parse(grammar, "+-+", false), "s(+)");
}

#[test]
fn a_rule_of_only_strings_has_no_children() {
    assert_eq!(parse(r#"s: "a" "b""#, "ab", false), "s()");
}

#[test]
fn precedence_still_works() {
    let grammar = r#"
        s: e
        ?e: e "+" e -> add | e "*" e -> mul | INT
        %left "+"
        %left "*"
        %import INT
        "#;
    let parser = Swiftlet::from_str(grammar).unwrap().parser(
        ParserConfig::default()
            .start("s".to_string())
            .keep_all_tokens(false),
    );
    let ast = parser.parse("1+2*3").unwrap();
    assert_eq!(shape(&ast), "s(add(1, mul(2, 3)))");
}

#[test]
fn marked_rules_keep_their_strings() {
    let grammar = r#"
        s: "(" x ")" y
        !x: "(" INT ("," | ";")* ")"
        y: "(" INT ("," | ";")* ")"
        %import INT
        "#;
    assert_eq!(
        parse(grammar, "((1,;))(2,)", false),
        "s(x((, 1, ,, ;, )), y(2))"
    );
    assert_eq!(
        parse(grammar, "((1,;))(2,)", true),
        "s((, x((, 1, ,, ;, )), ), y((, 2, ,, )))"
    );
}

#[test]
fn a_mark_works_with_hidden_and_expanded_rules() {
    let grammar = r#"
        s: "-" _x "-" z
        !_x: "a" "-" _y
        _y: "a" "-"
        !?z: "a" | "-" INT
        %import INT
        "#;
    assert_eq!(parse(grammar, "-a-a--a", false), "s(a, -, a)");
    assert_eq!(parse(grammar, "-a-a---1", false), "s(a, -, z(-, 1))");
    let grammar = grammar.replace("!?z", "?!z");
    assert_eq!(parse(&grammar, "-a-a--a", false), "s(a, -, a)");
}

#[test]
fn a_mark_applies_to_aliases() {
    let grammar = r#"
        s: x "+" x
        !x: "+" INT -> plus | INT
        %import INT
        "#;
    assert_eq!(parse(grammar, "1++2", false), "s(x(1), plus(+, 2))");
}

#[test]
fn a_mark_applies_to_strings_that_are_passed_to_templates() {
    let grammar = r#"
        s: x ";" y ";" z
        !x: _sep{INT, ","}
        y: _sep{INT, ","}
        z: pair{INT, ","}
        _sep{item, mark}: item ("+" | _more{item, mark})*
        _more{item, mark}: mark item
        !pair{item, mark}: item mark item "+"
        %import INT
        "#;
    assert_eq!(
        parse(grammar, "1,2+,3;1,2+;1,2+", false),
        "s(x(1, ,, 2, ,, 3), y(1, 2), z(pair(1, ,, 2, +)))"
    );
}

#[test]
fn a_mark_does_not_keep_hidden_terminals() {
    assert_eq!(parse("!s: _A \"b\"\n_A: \"a\"", "ab", false), "s(b)");
}

/// Two lists that only differ in the rule they belong to need no decision before they end.
#[test]
fn a_mark_causes_no_conflicts() {
    let grammar = "s: x | y\n!x: \"a\"* \"1\"\ny: \"a\"* \"2\"\n";
    assert_eq!(parse(grammar, "aaa1", false), "s(x(a, a, a, 1))");
    assert_eq!(parse(grammar, "aaa2", false), "s(y())");
}

#[test]
fn a_mark_belongs_to_definitions() {
    for (grammar, message) in [
        ("s: !x\nx: \"a\"", "'!x' cannot be used here"),
        ("s: \"a\" -> !x", "'!x' cannot be used here"),
        (
            "s: x{\"a\"}\nx{!y}: y",
            "Parameter '!y' cannot start with '!'",
        ),
    ] {
        let error = Swiftlet::from_str(grammar).err().unwrap().to_string();
        assert!(error.contains(message), "{error}");
    }
}

/// Writes the tree that is left of one with all tokens, if only these rules keep strings.
fn without_strings(ast: &Ast, keeps: &[&str]) -> String {
    let Ast::Tree(name, children) = ast else {
        return shape(ast);
    };
    let children: Vec<String> = children
        .iter()
        .filter(|child| {
            let is_string = matches!(child, Ast::Token(token) if token.terminal() != "WORD");
            !is_string || name.as_str() == "_ambiguity" || keeps.contains(&name.as_str())
        })
        .map(|child| without_strings(child, keeps))
        .collect();
    format!("{name}({})", children.join(", "))
}

/// Leaves strings out of a full tree, and compares that to what the parsers return.
#[test]
fn random_grammars_keep_the_right_strings() {
    const PARTS: [&str; 14] = [
        "\"a\"",
        "\"b\"",
        "WORD",
        "\"a\"",
        "\"b\"?",
        "\"a\"*",
        "(\"a\" | \"b\")",
        "(\"b\" WORD | \"a\" | )",
        "(\"a\" | WORD)+",
        "t{\"a\"}",
        "x",
        "y",
        "(x | \"b\")*",
        "(\"b\" y?)~1..2",
    ];
    let mut state = 0x2545_f491_4f6c_dd1d_u64;
    let mut random = move |limit: usize| {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        (state >> 33) as usize % limit
    };
    let mut parsed = [0; 4];
    for _ in 0..1500 {
        let mut grammar = "WORD: \"c\"\n!t{p}: p \"b\"\n".to_string();
        let mut keeps = vec!["t"];
        for name in ["s", "x", "y"] {
            if random(2) == 0 {
                keeps.push(name);
                grammar += "!";
            }
            let choices: Vec<String> = (0..1 + random(3))
                .map(|_| {
                    let parts = (0..random(4)).map(|_| PARTS[random(PARTS.len())]);
                    parts.collect::<Vec<_>>().join(" ")
                })
                .collect();
            grammar += &format!("{name}: {}\n", choices.join(" | "));
        }
        let Ok(swiftlet) = Swiftlet::from_str(&grammar) else {
            continue;
        };
        for (index, (algorithm, ambiguity)) in [
            (Algorithm::Earley, Ambiguity::Resolve),
            (Algorithm::Earley, Ambiguity::Explicit),
            (Algorithm::CLR, Ambiguity::Resolve),
            (Algorithm::LALR, Ambiguity::Resolve),
        ]
        .into_iter()
        .enumerate()
        {
            let parser = |keep_all_tokens| {
                swiftlet.parser(
                    ParserConfig::default()
                        .start("s".to_string())
                        .algorithm(algorithm.clone())
                        .ambiguity(ambiguity.clone())
                        .max_memory(1 << 22)
                        .keep_all_tokens(keep_all_tokens),
                )
            };
            let (full, short) = (parser(true), parser(false));
            for _ in 0..12 {
                let text: String = (0..random(8)).map(|_| ["a", "b", "c"][random(3)]).collect();
                let (full, short) = (full.parse(&text), short.parse(&text));
                let (Ok(full), Ok(short)) = (full.as_ref(), short.as_ref()) else {
                    // Without the strings, more trees fit into the memory.
                    let message = full.map_or_else(|error| error.to_string(), |_| String::new());
                    assert!(
                        short.is_err() || message.contains("memory"),
                        "{message}\n{grammar}"
                    );
                    continue;
                };
                assert_eq!(
                    shape(short),
                    without_strings(full, &keeps),
                    "{algorithm} {text:?}\n{grammar}"
                );
                parsed[index] += 1;
            }
        }
    }
    assert!(parsed.iter().all(|count| *count > 100), "{parsed:?}");
}
