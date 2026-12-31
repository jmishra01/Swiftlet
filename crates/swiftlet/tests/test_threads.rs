//! Threads can share one parser.

use swiftlet::{Algorithm, ParserConfig, Swiftlet};

/// `NAME` needs the regex engine, because of its lookahead.
const GRAMMAR: &str = r#"
start: "let" NAME "=" sum
?sum: sum "+" item -> add | item
item: NAME | NUMBER
NAME: /(?!let\b)[a-z]+/
NUMBER: /[0-9]+/
%import WS
%ignore WS
"#;

#[test]
fn threads_that_share_a_parser_build_the_same_trees() {
    let grammar = Swiftlet::from_str(GRAMMAR).unwrap();
    for algorithm in [Algorithm::Earley, Algorithm::CLR, Algorithm::LALR] {
        let parser = grammar.parser(ParserConfig::new().algorithm(algorithm));
        let text = "let total = price + 12 + tax";
        let expected = parser.parse(text).unwrap();

        // The trees outlive the threads that built them.
        let trees: Vec<_> = std::thread::scope(|scope| {
            let threads: Vec<_> = (0..4)
                .map(|_| {
                    scope.spawn(|| {
                        assert!(parser.parse("let let = 1").is_err());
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
}
