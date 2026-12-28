use swiftlet::{Algorithm, ParserConfig, Swiftlet};

const ALGORITHMS: [Algorithm; 3] = [Algorithm::Earley, Algorithm::CLR, Algorithm::LALR];

/// Checks which of `texts` each algorithm accepts.
fn check(grammar: &str, texts: &[(&str, bool)]) {
    let swiftlet = Swiftlet::from_str(grammar).unwrap();
    for algorithm in ALGORITHMS {
        let parser = swiftlet.parser(ParserConfig::default().algorithm(algorithm.clone()));
        for (text, accepted) in texts {
            assert_eq!(
                parser.parse(text).is_ok(),
                *accepted,
                "{algorithm:?}: {grammar:?} on {text:?}"
            );
        }
    }
}

#[test]
fn exact_and_ranged_counts_in_rules() {
    check(
        "start: \"a\"~3\n",
        &[("aa", false), ("aaa", true), ("aaaa", false)],
    );
    check(
        "start: \"a\"~1..3\n",
        &[("", false), ("a", true), ("aaa", true), ("aaaa", false)],
    );
    check("start: \"a\"~0 \"b\"\n", &[("b", true), ("ab", false)]);
}

#[test]
fn counts_apply_to_groups_and_nullable_items() {
    check(
        "start: (\"a\" | \"b\")~2\n",
        &[("ab", true), ("bb", true), ("a", false), ("aba", false)],
    );
    check(
        "start: (\"a\"?)~2..3 \";\"\n",
        &[(";", true), ("aaa;", true), ("aaaa;", false)],
    );
    check(
        "start: x~0..2 x~0..2\nx: \"a\"\n",
        &[("", true), ("aaaa", true), ("aaaaa", false)],
    );
}

#[test]
fn large_counts_and_nested_repeats() {
    let many = "a".repeat(256);
    let too_many = "a".repeat(257);
    check(
        "start: \"a\"~0..256\n",
        &[(&many, true), (&too_many, false)],
    );
    check(
        "start: (\"a\"~100)~3\n",
        &[(&"a".repeat(300), true), (&"a".repeat(299), false)],
    );
    check(
        "start: (\"a\" | \"b\")~20\n",
        &[(&"ab".repeat(10), true), (&"ab".repeat(9), false)],
    );
}

#[test]
fn counts_in_terminals() {
    check(
        "start: HEX\nHEX: /[0-9a-f]/~2..4\n",
        &[("a", false), ("0f", true), ("0f0f", true), ("0f0f0", false)],
    );
    check("start: T\nT: \"ab\"~2\n", &[("abab", true), ("abb", false)]);
}

#[test]
fn counted_items_stay_in_the_tree() {
    let swiftlet = Swiftlet::from_str("start: x~3\nx: \"a\"\n").unwrap();
    let tree = swiftlet
        .parser(ParserConfig::default())
        .parse("aaa")
        .unwrap();
    assert_eq!(tree.children().map(<[_]>::len), Some(3));
}

#[test]
fn invalid_counts_are_rejected() {
    for grammar in [
        "start: \"a\"~3..1\n",
        "start: \"a\"~-1\n",
        "start: \"a\"~257\n",
        "start: \"a\"~\n",
        "start: T\nT: \"a\"~3..1\n",
    ] {
        assert!(Swiftlet::from_str(grammar).is_err(), "{grammar:?}");
    }
}
