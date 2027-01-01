//! Threads can share one parser.

use swiftlet::{Algorithm, Ambiguity, ParserConfig, Swiftlet};

/// Checks that threads that share a parser build the same tree of `text` as a single thread.
fn check_shared(grammar: &str, config: ParserConfig, text: &str, invalid: &str) {
    let parser = Swiftlet::from_str(grammar).unwrap().parser(config);
    let expected = parser.parse(text).unwrap();

    // The trees outlive the threads that built them.
    let trees: Vec<_> = std::thread::scope(|scope| {
        let threads: Vec<_> = (0..4)
            .map(|_| {
                scope.spawn(|| {
                    assert!(parser.parse(invalid).is_err());
                    (0..50)
                        .map(|_| parser.parse(text).unwrap())
                        .collect::<Vec<_>>()
                })
            })
            .collect();
        threads
            .into_iter()
            .flat_map(|thread| thread.join().unwrap())
            .collect()
    });

    assert_eq!(trees.len(), 200);
    assert!(trees.iter().all(|tree| *tree == expected));
}

#[test]
fn threads_can_share_a_parser() {
    // `NAME` needs the regex engine, because its lookahead is in the middle.
    let grammar = r#"
    start: "let" NAME "=" sum
    ?sum: sum "+" item -> add | item
    item: NAME | NUMBER
    NAME: /[a-z](?!et\b)[a-z]*/
    NUMBER: /[0-9]+/
    %import WS
    %ignore WS
    "#;
    for algorithm in [Algorithm::Earley, Algorithm::CLR, Algorithm::LALR] {
        let config = ParserConfig::new().algorithm(algorithm);
        check_shared(
            grammar,
            config,
            "let total = price + 12 + tax",
            "let let = 1",
        );
    }
}

#[test]
fn threads_can_share_an_earley_parser_for_an_ambiguous_grammar() {
    // Earley cannot use LR tables here, so it builds the trees from its chart.
    let grammar = r#"
    start: (declaration | assignment)+
    declaration: NAME "=" NUMBER ";"
    assignment: NAME "=" NUMBER ";"
    NAME: /[a-z]+/
    NUMBER: /[0-9]+/
    %ignore " "
    "#;
    for ambiguity in [Ambiguity::Resolve, Ambiguity::Explicit] {
        let config = ParserConfig::new().ambiguity(ambiguity);
        check_shared(grammar, config, "a = 1; b = 22; c = 333;", "a = 1; b = ;");
    }
}
