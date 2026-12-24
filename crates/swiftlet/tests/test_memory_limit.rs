use swiftlet::ast::Ast;
use swiftlet::error::{ParseError, SwiftletError};
use swiftlet::grammar::Algorithm;
use swiftlet::{Ambiguity, ParserConfig, Swiftlet};

const MB: usize = 1024 * 1024;
const AMBIGUOUS: &str = "start: e\ne: e \"-\" e | \"1\"";
const NESTED: &str = "start: e\ne: \"(\" e \")\" | \"1\"";

fn parse(grammar: &str, text: &str, config: ParserConfig) -> Result<Ast, SwiftletError> {
    Swiftlet::from_str(grammar)
        .unwrap()
        .parser(config)
        .parse(text)
}

fn assert_stopped(result: Result<Ast, SwiftletError>, max_memory: usize) {
    match result {
        Err(SwiftletError::Parse(ParseError::MemoryLimit { limit })) => {
            assert_eq!(limit, max_memory);
        }
        Err(other) => panic!("expected the memory limit, got: {other}"),
        Ok(_) => panic!("expected the memory limit, but the text was parsed"),
    }
}

/// Without a limit this needs some terabytes.
#[test]
fn stops_an_explosion_of_trees() {
    let text = vec!["1"; 20].join("-");
    let config = ParserConfig {
        ambiguity: Ambiguity::Explicit,
        max_memory: Some(16 * MB),
        ..ParserConfig::default()
    };
    assert_stopped(parse(AMBIGUOUS, &text, config), 16 * MB);
}

/// Rules that can match nothing give a tree that doubles with each rule.
#[test]
fn stops_a_single_tree_that_explodes() {
    let mut grammar = "start: r0 \"x\"\n".to_string();
    for rule in 0..40 {
        grammar += &format!("r{rule}: r{next} r{next}\n", next = rule + 1);
    }
    grammar += "r40: \"y\"?";
    let config = ParserConfig {
        max_memory: Some(16 * MB),
        ..ParserConfig::default()
    };
    assert_stopped(parse(&grammar, "x", config), 16 * MB);
}

#[test]
fn stops_while_filling_the_chart_and_choosing_by_priority() {
    let text = vec!["1"; 400].join("-");
    for grammar in [AMBIGUOUS, "start: e\ne.2: e \"-\" e\ne: \"1\""] {
        let config = ParserConfig {
            max_memory: Some(MB),
            ..ParserConfig::default()
        };
        assert_stopped(parse(grammar, &text, config), MB);
    }
}

/// Dropping the unfinished tree must not overflow the stack either.
#[test]
fn stops_all_algorithms_on_long_nested_text() {
    let depth = 200_000;
    let text = format!("{}1{}", "(".repeat(depth), ")".repeat(depth));
    for algorithm in [Algorithm::Earley, Algorithm::CLR, Algorithm::LALR] {
        for ambiguity in [Ambiguity::Resolve, Ambiguity::Explicit] {
            let parser = |max_memory| {
                let config = ParserConfig {
                    algorithm: algorithm.clone(),
                    ambiguity: ambiguity.clone(),
                    max_memory,
                    ..ParserConfig::default()
                };
                Swiftlet::from_str(NESTED).unwrap().parser(config)
            };
            parser(None).parse(&text).unwrap().drop_deep();
            for limit in [MB, 40 * MB, 70 * MB] {
                match parser(Some(limit)).parse(&text) {
                    Ok(ast) => {
                        assert!(limit > MB);
                        ast.drop_deep();
                    }
                    stopped => assert_stopped(stopped, limit),
                }
            }
        }
    }
}

#[test]
fn does_not_change_a_parse_that_fits() {
    let text = ["1"; 8].join("-");
    for ambiguity in [Ambiguity::Resolve, Ambiguity::Explicit] {
        let config = |max_memory| ParserConfig {
            ambiguity: ambiguity.clone(),
            max_memory,
            ..ParserConfig::default()
        };
        let limited = parse(AMBIGUOUS, &text, config(Some(16 * MB))).unwrap();
        assert_eq!(limited, parse(AMBIGUOUS, &text, config(None)).unwrap());
    }
}

/// The limit is for each parse, so one that was stopped does not affect the next.
#[test]
fn parser_works_after_it_was_stopped() {
    let parser = Swiftlet::from_str(AMBIGUOUS).unwrap().parser(ParserConfig {
        ambiguity: Ambiguity::Explicit,
        max_memory: Some(MB),
        ..ParserConfig::default()
    });
    assert_stopped(parser.parse(&vec!["1"; 20].join("-")), MB);
    for _ in 0..100 {
        assert!(parser.parse("1-1-1-1").is_ok());
    }
}

#[test]
fn a_wrong_text_is_still_a_syntax_error() {
    let config = ParserConfig {
        max_memory: Some(MB),
        ..ParserConfig::default()
    };
    let error = parse(AMBIGUOUS, "1-+", config).unwrap_err();
    assert!(matches!(error, SwiftletError::Lexer(_)), "{error}");
}
