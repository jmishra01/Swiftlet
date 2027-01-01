use std::sync::Arc;
use swiftlet::error::{ParseError, SwiftletError};
use swiftlet::grammar::Algorithm;
use swiftlet::{ParserConfig, Swiftlet};

fn clr_option(start: &str) -> Arc<ParserConfig> {
    Arc::new(
        ParserConfig::default()
            .algorithm(Algorithm::CLR)
            .start(start.to_string()),
    )
}

#[test]
fn clr_returns_conflict_for_ambiguous_grammar() {
    let grammar = r#"
    start: expr
    expr: expr "+" expr
        | INT
    %import (WS, INT)
    %ignore WS
    "#;

    let parser = Swiftlet::from_str(grammar)
        .expect("ambiguous grammar should still build")
        .parser(clr_option("start"));

    let err = parser
        .parse("1 + 2 + 3")
        .expect_err("CLR parse should report a conflict");

    assert!(matches!(
        err,
        SwiftletError::Parse(ParseError::Conflict { .. })
    ));
}

#[test]
fn clr_returns_failed_to_parse_for_unknown_start_token() {
    let grammar = r#"
    start: expr
    expr: INT
    %import (WS, INT)
    %ignore WS
    "#;

    let parser = Swiftlet::from_str(grammar)
        .expect("parser should build")
        .parser(clr_option("start"));

    let err = parser
        .parse("abc")
        .expect_err("non-numeric input should be rejected");

    assert!(matches!(
        err,
        SwiftletError::Parse(ParseError::FailedToParse { .. })
    ));
}

#[test]
fn clr_returns_failed_to_parse_for_incomplete_expression() {
    let grammar = r#"
    start: expr
    expr: INT "+" INT
    %import (WS, INT)
    %ignore WS
    "#;

    let parser = Swiftlet::from_str(grammar)
        .expect("parser should build")
        .parser(clr_option("start"));

    let err = parser
        .parse("42 +")
        .expect_err("missing right-hand token should be rejected");

    assert!(matches!(
        err,
        SwiftletError::Parse(ParseError::FailedToParse { .. })
    ));
}

#[test]
fn new_returns_file_read_error_for_missing_grammar_file() {
    let missing_path = std::env::temp_dir().join("swiftlet_missing_grammar_file.lark");
    let path = missing_path.to_string_lossy().into_owned();

    let err = match Swiftlet::from_file(path.as_str()) {
        Ok(_) => panic!("missing grammar file should return an error"),
        Err(err) => err,
    };

    assert!(matches!(
        err,
        SwiftletError::GrammarFileReadError { path: err_path, .. } if err_path == path
    ));
}

#[test]
fn names_written_together_are_not_split() {
    // Each grammar with the line and column where its error is.
    for (grammar, place) in [
        ("start: abC\nab: \"a\"\nC: \"c\"", "line 1, column 8"),
        ("start: Ab\nA: \"a\"\nb: \"b\"", "line 1, column 8"),
        ("start: Foo", "line 1, column 8"),
        ("start: A\nA: /a/g\ng: \"g\"", "line 2, column 4"),
        ("start: A\nA: /a/if", "line 2, column 4"),
    ] {
        let error = Swiftlet::from_str(grammar).err().unwrap().to_string();
        let expected = format!("Failed to parse grammar: Syntax error at {place}.");
        assert!(error.starts_with(&expected), "{grammar}: {error}");
    }
}

#[test]
fn a_name_that_starts_with_i_is_not_the_flag_of_a_string() {
    let swiftlet = Swiftlet::from_str("start: \"a\"if\nif: \"b\"").unwrap();
    let parser = swiftlet.parser(ParserConfig::default());
    assert!(parser.parse("ab").is_ok());
    assert!(parser.parse("Ab").is_err());
}

const ALGORITHMS: [Algorithm; 3] = [Algorithm::Earley, Algorithm::CLR, Algorithm::LALR];

fn parser(grammar: &str, algorithm: Algorithm) -> swiftlet::Parser {
    Swiftlet::from_str(grammar)
        .unwrap_or_else(|error| panic!("{error}\n{grammar}"))
        .parser(ParserConfig::default().algorithm(algorithm))
}

const QUERY: &str = r#"
start: "select" NAME "from" NAME ("where" NAME "=" /[0-9]+/)?
NAME: /[a-z]+/
%import WS
%ignore WS
"#;

#[test]
fn parse_errors_name_what_was_found_and_expected() {
    for (text, found, expected) in [
        ("x", "\"x\"", "\"select\""),
        ("", "end of the text", "\"select\""),
        ("select 12 from b", "\"12\"", "NAME"),
        ("select a from b where c = ", "end of the text", "/[0-9]+/"),
        ("select a from b; c", "\";\"", "\"where\""),
        (
            "select a from b where c = 1 é",
            "\"é\"",
            "the end of the text",
        ),
    ] {
        for algorithm in ALGORITHMS {
            let error = parser(QUERY, algorithm).parse(text).unwrap_err();
            let message = error.to_string();
            let wanted = format!("): unexpected {found}. Expected {expected}.\n{text}\n");
            assert!(message.contains(&wanted), "{message}");
            assert_eq!(error.hint(), None);
            let word = error.unexpected().map(|word| format!("{word:?}"));
            assert_eq!(word.as_deref().unwrap_or("end of the text"), found);
            assert_eq!(error.expectation().as_deref(), Some(expected));
        }
    }
}

#[test]
fn expected_terminals_are_listed_in_the_same_order_by_every_algorithm() {
    let letters: Vec<String> = ('a'..='p').map(|letter| format!("\"{letter}\"")).collect();
    let long = format!("start: {}", letters.join(" | "));
    let some = letters[..11].join(", ");
    for (grammar, expected) in [
        (
            "start: B | \"-\" | /c/ | \"+\" | D\nB: /b/\nD: \"d\"",
            "\"+\", \"-\", /c/, B or D",
        ),
        (&long, &format!("{some} or 5 others")),
    ] {
        for algorithm in ALGORITHMS {
            let error = parser(grammar, algorithm).parse("?").unwrap_err();
            assert_eq!(error.expectation().as_deref(), Some(expected));
        }
    }
}

#[test]
fn parse_errors_suggest_a_fix() {
    let sum = "start: INT (\"+\" INT)*\n%import INT";
    for (grammar, text, expected) in [
        (QUERY, "selct a from b", "did you mean \"select\"?"),
        (QUERY, "select a form b", "did you mean \"from\"?"),
        (
            QUERY,
            "Select a from b",
            "did you mean \"select\"? The grammar tells upper and lower case apart.",
        ),
        (sum, "1 + 2", "%ignore WS"),
        (sum, "1+2 ", "%ignore WS"),
    ] {
        for algorithm in ALGORITHMS {
            let error = parser(grammar, algorithm).parse(text).unwrap_err();
            let hint = error.hint().unwrap();
            assert!(hint.contains(expected), "{hint}");
            assert!(error.to_string().ends_with(&format!("^\nHint: {hint}")));
        }
    }
    // A different word is not a typo, and a line break can have a meaning.
    for (grammar, text) in [
        (QUERY, "delete a"),
        (QUERY, "select a to b"),
        (sum, "1\n+2"),
    ] {
        assert_eq!(
            parser(grammar, Algorithm::LALR)
                .parse(text)
                .unwrap_err()
                .hint(),
            None
        );
    }
}

/// Every `%left` or `%right` line that a hint suggests has to settle the conflict.
#[test]
fn hints_for_conflicts_settle_them() {
    for (grammar, line) in [
        ("start: e\ne: e \"+\" e | \"1\"", "%left \"+\""),
        ("start: e\ne: e \"+\" e | \"1\"", "%right \"+\""),
        ("start: e\n?e: e \"+\" e -> add | \"1\"", "%left \"+\""),
        (
            "start: e\ne: e (\"+\" | \"-\") e | \"1\"",
            "%right \"+\" \"-\"",
        ),
        (
            "start: s\n?s: \"if\" \"c\" \"then\" s -> if | \"if\" \"c\" \"then\" s \"else\" s -> both | \"x\"",
            "%right \"then\" \"else\"",
        ),
        (
            "start: s\ns: \"if\" \"c\" \"then\" s (\"else\" s)? | \"x\"",
            "%right \"then\" \"else\"",
        ),
    ] {
        for algorithm in [Algorithm::CLR, Algorithm::LALR] {
            let error = parser(grammar, algorithm.clone()).check().unwrap_err();
            let hint = error.hint().unwrap();
            assert!(hint.contains(&format!("`{line}`")), "{hint}\n{grammar}");
            assert!(error.to_string().ends_with(&format!(".\nHint: {hint}")));
            let fixed = format!("{grammar}\n{line}");
            assert!(parser(&fixed, algorithm).check().is_ok(), "{fixed}");
        }
    }
}

#[test]
fn hints_fit_the_kind_of_conflict() {
    let same = "start: x | y\nx: \"a\"\ny: \"a\"";
    let hint = |grammar: &str, algorithm| parser(grammar, algorithm).check().unwrap_err().hint();
    let clr = hint(same, Algorithm::CLR).unwrap();
    assert!(
        clr.starts_with("give the rule to prefer a priority, such as `x.2: …`"),
        "{clr}"
    );
    assert!(
        parser(&same.replace("x:", "x.2:"), Algorithm::CLR)
            .check()
            .is_ok()
    );
    // CLR has this conflict too.
    assert_eq!(hint(same, Algorithm::LALR).unwrap(), clr);

    let two = "start: e\ne: e \"+\" e | e \"*\" e | \"1\"\n%left \"+\"";
    let clr = hint(two, Algorithm::CLR).unwrap();
    assert!(
        clr.starts_with("give \"+\" and \"*\" a precedence"),
        "{clr}"
    );

    // Neither precedence nor priority can help here.
    for grammar in ["start: e\ne: e e | \"1\"", "start: \"a\" -> p | \"a\" -> q"] {
        let clr = hint(grammar, Algorithm::CLR).unwrap();
        assert!(clr.starts_with("change the rules"), "{clr}");
    }
}

/// LALR has some conflicts only because it merges states. What a hint suggests must not make it
/// reject texts that the grammar allows.
#[test]
fn hints_for_lalr_keep_valid_texts() {
    const RULES: &str = "\ne: \"x\"\nf: \"x\"";
    for (start, hint, rule, algorithm) in [
        // Only one rule ever fits.
        (
            "\"a\" e \"c\" | \"a\" f \"d\" | \"b\" f \"c\" | \"b\" e \"d\"",
            "try CLR, which does not have this conflict.",
            None,
            Algorithm::CLR,
        ),
        // Both rules always fit.
        (
            "\"a\" e \"c\" | \"a\" f \"c\"",
            "give the rule to prefer a priority, such as `e.2: …`.",
            Some("e"),
            Algorithm::LALR,
        ),
        // Both fit after "a", but only `f` after "b".
        (
            "\"a\" e \"c\" | \"a\" f \"c\" | \"b\" f \"c\" | \"b\" e \"d\"",
            "give `f` a priority, as in `f.2: …`. With LALR,",
            Some("f"),
            Algorithm::LALR,
        ),
        // Both fit after "a", only `f` after "b", and only `e` after "g".
        (
            "\"a\" e \"c\" | \"a\" f \"c\" | \"b\" f \"c\" | \"b\" e \"d\" | \"g\" e \"c\" | \"g\" f \"d\"",
            "use CLR and give the rule to prefer a priority, such as `e.2: …`.",
            Some("e"),
            Algorithm::CLR,
        ),
        // Both fit in the conflict that is reported, but not in another one.
        (
            "\"g\" e \"c\" | \"g\" f \"d\" | \"b\" f \"c\" | \"b\" e \"d\" | \"a\" h \"d\" | \"a\" f \"c\" \
             | \"a\" e \"c\"\nh: \"x\"",
            "use CLR and give the rule to prefer a priority, such as `e.2: …`.",
            Some("e"),
            Algorithm::CLR,
        ),
    ] {
        let grammar = format!("start: {start}{RULES}");
        let error = parser(&grammar, Algorithm::LALR).check().unwrap_err();
        let found = error.hint().unwrap();
        assert!(found.starts_with(hint), "{found}\n{grammar}");

        let fixed = match rule {
            Some(rule) => grammar.replace(&format!("\n{rule}:"), &format!("\n{rule}.2:")),
            None => grammar.clone(),
        };
        let fixed = parser(&fixed, algorithm);
        assert!(fixed.check().is_ok(), "{grammar}");
        let earley = parser(&grammar, Algorithm::Earley);
        for first in ["a", "b", "g"] {
            for last in ["c", "d"] {
                let text = format!("{first}x{last}");
                let is_valid = earley.parse(&text).is_ok();
                assert_eq!(fixed.parse(&text).is_ok(), is_valid, "{text}\n{grammar}");
            }
        }
    }
}

#[test]
fn conflicts_show_how_to_get_there() {
    for (grammar, expected) in [
        (
            "start: a b\na: \"x\"?\nb: \"x\"?",
            "conflict: at the start and before \"x\", ",
        ),
        (
            "start: \"(\" e \")\"\ne: e \"+\" e | \"1\"",
            "conflict: after `\"(\" e \"+\" e` and before \"+\", ",
        ),
        (
            "start: \"a\" \"b\" \"c\" \"d\" \"e\" \"f\" \"g\" \"h\" \"i\" (x | y)\nx: \"j\" \"k\"\ny: \"j\" \"k\"",
            "conflict: after `… \"b\" \"c\"",
        ),
    ] {
        for algorithm in [Algorithm::CLR, Algorithm::LALR] {
            let message = parser(grammar, algorithm).check().unwrap_err().to_string();
            assert!(message.contains(expected), "{message}");
        }
    }
}
