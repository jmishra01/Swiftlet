//! Regression tests for grammar and parser bugs, many first reported against Python's Lark.
//! Every case runs on every backend unless it is about one of them.

use std::sync::Arc;
use swiftlet::ast::Ast;
use swiftlet::error::{GrammarError, LexerError, ParseError, SwiftletError};
use swiftlet::grammar::Algorithm;
use swiftlet::{Ambiguity, Parser, ParserConfig, Swiftlet};

fn parser(grammar: &str, algorithm: Algorithm, ambiguity: Ambiguity) -> Parser {
    Swiftlet::from_str(grammar)
        .unwrap_or_else(|err| panic!("{err}\n{grammar}"))
        .parser(
            ParserConfig::default()
                .algorithm(algorithm)
                .ambiguity(ambiguity),
        )
}

fn backends(grammar: &str) -> [Parser; 3] {
    [Algorithm::Earley, Algorithm::CLR, Algorithm::LALR]
        .map(|algo| parser(grammar, algo, Ambiguity::Resolve))
}

/// Compact tree text: `rule(child, ...)`, with tokens shown as their matched text.
fn show(ast: &Ast) -> String {
    match ast {
        Ast::Token(token) => token.word().to_string(),
        Ast::Missing => "None".to_string(),
        Ast::Tree(name, children) => {
            let children: Vec<_> = children.iter().map(show).collect();
            format!("{name}({})", children.join(" "))
        }
    }
}

#[track_caller]
fn accepts(grammar: &str, cases: &[(&str, &str)]) {
    for parser in backends(grammar) {
        for (text, tree) in cases {
            match parser.parse(text) {
                Ok(ast) => assert_eq!(show(&ast), *tree, "{text:?}\n{grammar}"),
                Err(err) => panic!("{text:?} should parse: {err}\n{grammar}"),
            }
        }
    }
}

#[track_caller]
fn rejects(grammar: &str, texts: &[&str]) {
    for parser in backends(grammar) {
        for text in texts {
            if let Ok(ast) = parser.parse(text) {
                panic!("{text:?} should fail, got {}\n{grammar}", show(&ast));
            }
        }
    }
}

#[track_caller]
fn grammar_error(grammar: &str, expected: &str) {
    match Swiftlet::from_str(grammar) {
        Ok(_) => panic!("grammar should be rejected:\n{grammar}"),
        Err(err) => assert!(err.to_string().contains(expected), "{err}"),
    }
}

// ---------- Input that is left over ----------

#[test]
fn trailing_input_is_an_error() {
    rejects(r#"start: "a" "b""#, &["abZZZ", "ab ab"]);
    let ints = "start: INT+\n%import (WS, INT)\n%ignore WS";
    rejects(ints, &["1 2 x"]);
    accepts(ints, &[("1 2 \n", "start(1 2)")]);
}

/// The ignored text starts like a token that could follow, but nothing comes after it.
#[test]
fn ignored_text_at_the_end_can_look_like_a_token() {
    let names = "NAME: /[a-z]+/";
    accepts(
        &format!("start: NAME (\"/\" NAME)?\n{names}\n%ignore /\\/\\/[^\\n]*/"),
        &[
            ("a//", "start(a)"),
            ("a/b//", "start(a / b)"),
            ("a//b", "start(a)"),
        ],
    );
    let lines =
        format!("start: line (\"\\n\" line)*\nline: NAME+\n{names}\n%import WS\n%ignore WS");
    accepts(&lines, &[("a\n", "start(line(a))")]);
    rejects(
        &format!("start: NAME \"/\" NAME\n{names}\n%ignore \"//\""),
        &["a//", "a/"],
    );
}

// ---------- Terminals ----------

#[test]
fn every_regex_alternative_is_anchored() {
    let grammar = "start: \"x\" A\nA: /a|b/";
    accepts(grammar, &[("xa", "start(x a)"), ("xb", "start(x b)")]);
    rejects(grammar, &["xzzb"]);
    rejects(r#"start: "x" /a|b/"#, &["xzzb"]);
}

/// Lark #1414, #1633, #1745.
#[test]
fn alternation_stays_inside_its_part_of_a_terminal() {
    let grammar = "start: T\nT: /admin|user/ \"_id\"";
    accepts(
        grammar,
        &[
            ("admin_id", "start(admin_id)"),
            ("user_id", "start(user_id)"),
        ],
    );
    rejects(grammar, &["admin", "admin_"]);
}

#[test]
fn terminal_operators_apply_to_the_whole_operand() {
    accepts(
        "start: T\nT: \"a\" [\"b\"]",
        &[("a", "start(a)"), ("ab", "start(ab)")],
    );
    accepts("start: T\nT: \"ab\"+", &[("abab", "start(abab)")]);
    rejects("start: T\nT: \"ab\"+", &["abb"]);
    let group = "start: T\nT: \"x\" (\"ab\")*";
    accepts(group, &[("x", "start(x)"), ("xabab", "start(xabab)")]);
    rejects(group, &["xabb"]);
}

#[test]
fn terminal_strings_match_literally() {
    accepts(
        "start: N PLUS N\nPLUS: \"+\"\nN: /[0-9]/",
        &[("1+2", "start(1 + 2)")],
    );
    let dot = r#"start: "a.b"i"#;
    accepts(dot, &[("A.B", "start(A.B)")]);
    rejects(dot, &["axb"]);
    accepts(r#"start: "f("i ")""#, &[("F()", "start(F( ))")]);
}

/// Lark #309.
#[test]
fn string_escapes_are_resolved() {
    accepts(r#"start: "\\" "a""#, &[("\\a", "start(\\ a)")]);
    accepts(r#"start: "\"" "\n" "a""#, &[("\"\na", "start(\" \n a)")]);
    accepts("start: T\nT: \"\\t\" \"x\"", &[("\tx", "start(\tx)")]);
}

#[test]
fn literals_may_contain_spaces() {
    accepts(r#"start: "a b" "c""#, &[("a bc", "start(a b c)")]);
}

/// Lark #1633, #1643.
#[test]
fn range_endpoints_are_literal() {
    let grammar = "start: T\nT: \"^\"..\"z\"";
    accepts(grammar, &[("z", "start(z)"), ("^", "start(^)")]);
    rejects(grammar, &["5"]);
    accepts(r#"start: "a".."c" "d""#, &[("bd", "start(b d)")]);
    grammar_error("start: T\nT: \"z\"..\"a\"", "reversed");
    grammar_error("start: T\nT: \"ab\"..\"z\"", "single character");
}

#[test]
fn differently_cased_terminals_do_not_collide() {
    for grammar in [r#"start: "a" "A""#, "start: /a/ /A/"] {
        accepts(grammar, &[("aA", "start(a A)")]);
        rejects(grammar, &["aa", "AA"]);
    }
    let named = "start: \"if\" IF\nIF: \"zz\"";
    accepts(named, &[("ifzz", "start(if zz)")]);
    rejects(named, &["zzzz", "ifif"]);
    let flags = r#"start: "a" "b" | "c" "a"i"#;
    accepts(flags, &[("cA", "start(c A)")]);
    rejects(flags, &["Ab"]);
}

#[test]
fn literals_with_a_leading_underscore_stay_in_the_tree() {
    accepts(
        r#"start: "a" "_" "_b"i "__c""#,
        &[("a__b__c", "start(a _ _b __c)")],
    );
    // A terminal that is named to be hidden still is, even when written as a literal.
    accepts("start: \"a\" \"_x\"\n_X: \"_x\"", &[("a_x", "start(a)")]);
}

#[test]
fn inline_regexes_are_unicode_by_default() {
    accepts("start: /.+/", &[("aé", "start(aé)")]);
    accepts(r"start: /\w+/ /\W/", &[("é!", "start(é !)")]);
    accepts("start: \"<\" /[^>]+/ \">\"", &[("<é>", "start(< é >)")]);
}

#[test]
fn terminals_can_have_negative_priority() {
    let grammar = "start: ANY | WORD\nANY.-1: /.+/\nWORD: /[a-z]+/";
    for parser in backends(grammar) {
        let ast = parser.parse("ab").unwrap();
        assert_eq!(ast.tokens().next().unwrap().terminal(), "WORD");
    }
    grammar_error("start.-1: \"a\"", "negative priority");
}

#[test]
fn invalid_terminals_are_grammar_errors() {
    grammar_error("start: T\nT: /(/", "Invalid pattern");
    grammar_error("start: /(/", "Invalid pattern");
    grammar_error("start: T\nT: \"a\" T | \"b\"", "refers to itself");
    grammar_error("start: T\nT: \"a\" U\nU: \"b\" T", "refers to itself");
    grammar_error(
        "start: T\nT: a\na: \"x\"",
        "cannot be used inside a terminal",
    );
    // `a` is not a flag, and it cannot be written against the regex (Lark #1527).
    grammar_error("start: T\nT: /\\w/a", "Failed to parse grammar");
    grammar_error("start: T\nT: \"a\"\nT: \"b\"", "more than once");
}

#[test]
fn undefined_terminals_are_grammar_errors() {
    grammar_error("start: FOO", "'FOO' is used");
    grammar_error("start: T\nT: FOO \"a\"", "'FOO' is used");
    grammar_error("start: \"a\"\n%ignore FOO", "'FOO' is used");
    grammar_error("start: \"a\"\n%import FOO", "not a built-in terminal");
}

#[test]
fn built_in_terminals_cover_short_names_and_escaped_quotes() {
    accepts("start: CNAME\n%import CNAME", &[("x", "start(x)")]);
    accepts(
        "start: STRING\n%import STRING",
        &[(r#""a\"b""#, r#"start("a\"b")"#)],
    );
}

// ---------- Rules ----------

#[test]
fn inline_whitespace_does_not_match_line_breaks() {
    let grammar = "start: \"a\" \"b\"\n%import WS_INLINE\n%ignore WS_INLINE";
    accepts(grammar, &[("a \t b", "start(a b)")]);
    rejects(grammar, &["a\nb", "a \r\n b"]);
}

/// Lark #526, #741.
#[test]
fn rules_can_match_nothing() {
    accepts("start: A?\nA: \"a\"", &[("", "start()"), ("a", "start(a)")]);
    accepts(
        "start: A*\nA: \"a\"",
        &[("", "start()"), ("aa", "start(a a)")],
    );
    accepts(
        "start: b C\nb: A?\nA: \"a\"\nC: \"c\"",
        &[("c", "start(b() c)"), ("ac", "start(b(a) c)")],
    );
    accepts("start: b b \"x\"\nb: \"\"", &[("x", "start(b() b() x)")]);
}

#[test]
fn alternatives_inside_groups_stay_separate() {
    let maybe = r#"start: "x" ["b" | "c" "d"]"#;
    accepts(
        maybe,
        &[
            ("x", "start(x)"),
            ("xb", "start(x b)"),
            ("xcd", "start(x c d)"),
        ],
    );
    rejects(maybe, &["xbcd", "xc"]);
    accepts(
        "start: \"x\" (A B?)+\nA: \"a\"\nB: \"b\"",
        &[("xa", "start(x a)"), ("xaba", "start(x a b a)")],
    );
    accepts(
        "start: A? B -> v\nA: \"a\"\nB: \"b\"",
        &[("ab", "v(a b)"), ("b", "v(b)")],
    );
}

/// Lark #1312, #1436.
#[test]
fn repeating_an_optional_terminates() {
    for grammar in ["start: (A?)*\nA: \"a\"", "start: [A]*\nA: \"a\""] {
        accepts(grammar, &[("", "start()"), ("aa", "start(a a)")]);
    }
}

#[test]
fn repeated_rules_and_aliases_keep_every_definition() {
    accepts(
        "start: \"a\"\nstart: \"b\"",
        &[("a", "start(a)"), ("b", "start(b)")],
    );
    accepts(
        "start: e e\ne: \"x\" -> v\n | \"y\" -> v",
        &[("xy", "start(v(x) v(y))")],
    );
    // The alias must not let `a` match what `b` matches.
    let shared = "start: a b\na: \"x\" -> b\nb: \"y\"";
    accepts(shared, &[("xy", "start(b(x) b(y))")]);
    rejects(shared, &["yy", "xx"]);
}

/// Lark #506: every optional used to double the number of productions.
#[test]
fn many_optionals_load_quickly() {
    let optionals: String = ('a'..='z').map(|ch| format!("\"{ch}\"? ")).collect();
    accepts(
        &format!("start: {optionals}"),
        &[("adz", "start(a d z)"), ("", "start()")],
    );
}

#[test]
fn missing_start_rule_is_a_parse_error() {
    for algorithm in [Algorithm::Earley, Algorithm::CLR, Algorithm::LALR] {
        let parser = Swiftlet::from_str("start: \"a\"").unwrap().parser(
            ParserConfig::default()
                .start("nope".to_string())
                .algorithm(algorithm),
        );
        assert!(matches!(
            parser.parse("a"),
            Err(SwiftletError::Parse(ParseError::RuleNotFound(name))) if name == "nope"
        ));
    }
}

#[test]
fn check_reports_grammar_problems() {
    let build = |grammar: &str, start: &str, algorithm| {
        Swiftlet::from_str(grammar)
            .unwrap()
            .parser(
                ParserConfig::default()
                    .start(start.to_string())
                    .algorithm(algorithm),
            )
            .check()
    };
    let ambiguous = "start: e\ne: e \"+\" e | \"1\"";
    let message = build(ambiguous, "start", Algorithm::CLR)
        .unwrap_err()
        .to_string();
    assert!(
        message.contains("finish `e -> e \"+\" e` (reduce) or read on (shift)"),
        "{message}"
    );
    assert!(build(ambiguous, "start", Algorithm::Earley).is_ok());

    // A priority settles this one.
    let settled = "start: x | y\nx: \"a\"\ny.5: \"a\"";
    assert!(build(settled, "start", Algorithm::CLR).is_ok());

    for algorithm in [Algorithm::Earley, Algorithm::CLR, Algorithm::LALR] {
        assert!(matches!(
            build("start: \"a\"", "nope", algorithm),
            Err(SwiftletError::Parse(ParseError::RuleNotFound(_)))
        ));
    }
}

#[test]
fn rules_that_never_finish_are_rejected_without_a_panic() {
    assert!(matches!(
        Swiftlet::from_str("start: \"b\" x\nx: y\ny: x"),
        Err(SwiftletError::Grammar(GrammarError::NonProductiveRule(rule))) if rule == "x"
    ));
}

// ---------- Directives and grammar text ----------

#[test]
fn ignore_accepts_regexes_and_matches_strings_literally() {
    accepts(
        "start: \"a\" \"b\"\n%ignore /\\t+/",
        &[("a\t\tb", "start(a b)")],
    );
    let dot = "start: \"a\" \"b\"\n%ignore \".\"";
    accepts(dot, &[("a..b", "start(a b)")]);
    rejects(dot, &["axb"]);
    accepts(
        "start: \"a\" \"b\"\nC.10: /#[^\\n]*\\n/\n%ignore C",
        &[("a#hi\nb", "start(a b)")],
    );
}

/// Lark #1626, #1701.
#[test]
fn grammar_text_may_have_comments_continuations_and_a_bom() {
    let tree = [("ab", "start(a b)")];
    accepts(
        "// first\n// second\nstart: \"a\" \"b\" // last\n// end",
        &tree,
    );
    accepts(
        "start: a b\n\n// between\n\na: \"a\"\n  // inner\nb: \"b\"",
        &[("ab", "start(a(a) b(b))")],
    );
    accepts(
        "start: \"a\" // one\n  | \"b\" // two",
        &[("b", "start(b)")],
    );
    accepts("start: \"a\" \\\n  \"b\"", &tree);
    accepts("\u{feff}start: \"a\" \"b\"", &tree);
    accepts(r#"start: "//" "b""#, &[("//b", "start(// b)")]);
}

// ---------- Parser robustness ----------

/// Lark #1585, #1729.
#[test]
fn cyclic_grammars_have_finite_explicit_results() {
    for (grammar, text) in [
        ("start: \"a\" | start start*", "aa"),
        ("start: a\na: b | \"x\"\nb: a", "x"),
        ("start: start | \"x\"", "x"),
    ] {
        let parser = parser(grammar, Algorithm::Earley, Ambiguity::Explicit);
        assert!(parser.parse(text).is_ok(), "{grammar}");
    }
}

#[test]
fn explicit_mode_returns_every_tree_once() {
    let parser = parser(
        "start: e\ne: e \"+\" e | \"1\"",
        Algorithm::Earley,
        Ambiguity::Explicit,
    );
    // Catalan numbers.
    for (terms, count) in [(1, 1), (2, 1), (3, 2), (4, 5), (5, 14), (9, 1430)] {
        let ast = parser.parse(&vec!["1"; terms].join("+")).unwrap();
        let trees: Vec<String> = match &ast {
            Ast::Tree(name, trees) if name == "_ambiguity" => trees.iter().map(show).collect(),
            tree => vec![show(tree)],
        };
        let unique: std::collections::HashSet<_> = trees.iter().collect();
        assert_eq!((trees.len(), unique.len()), (count, count), "{terms} terms");
    }
}

/// Lark #1640.
#[test]
fn empty_matches_do_not_loop() {
    let grammar = "start: Z+\nZ: /x*/";
    accepts(grammar, &[("x", "start(x)"), ("", "start()")]);
    rejects(grammar, &["y", "xy"]);
    accepts("start: \"a\" Z\nZ: /x*/", &[("a", "start(a )")]);
}

#[test]
fn errors_point_at_the_unexpected_text() {
    let grammar = "start: \"a\" \"b\" \"c\"\n%import WS\n%ignore WS";
    for (text, position, excerpt) in [
        ("a\n  x\nc", "(line 2, column 3)", "\n  x\n  ^"),
        ("a x c\nd", "(line 1, column 3)", "\na x c\n  ^"),
        ("a\r\nb x\r\n", "(line 2, column 3)", "\nb x\n  ^"),
        ("a b\n\n", "(line 1, column 4)", "\na b\n   ^"),
    ] {
        for parser in backends(grammar) {
            let message = parser.parse(text).unwrap_err().to_string();
            assert!(message.contains(position), "{message}");
            assert!(message.ends_with(excerpt), "{message}");
        }
    }
}

#[test]
fn leftover_input_is_named_in_the_error() {
    for parser in backends("start: \"a\"") {
        let message = parser.parse("ab").unwrap_err().to_string();
        assert!(
            message.contains("unexpected \"b\". Expected the end of the text."),
            "{message}"
        );
        let message = parser.parse("b").unwrap_err().to_string();
        assert!(message.contains("Expected \"a\"."), "{message}");
    }
}

/// Lark #1746.
#[test]
fn deep_nesting_does_not_overflow_the_stack() {
    let depth = 5_000;
    let text = format!("{}x{}", "(".repeat(depth), ")".repeat(depth));
    let grammar = r#"start: "(" start ")" | "x""#;
    for (algorithm, ambiguity) in [
        (Algorithm::Earley, Ambiguity::Resolve),
        (Algorithm::Earley, Ambiguity::Explicit),
        (Algorithm::CLR, Ambiguity::Resolve),
        (Algorithm::LALR, Ambiguity::Resolve),
    ] {
        let ast = parser(grammar, algorithm, ambiguity).parse(&text).unwrap();
        assert_eq!(ast.tokens().count(), 2 * depth + 1);
    }
}

#[test]
fn very_deep_trees_can_be_used_and_dropped() {
    let depth = 200_000;
    let text = format!("{}x{}", "(".repeat(depth), ")".repeat(depth));
    let nested = parser(
        "start: \"(\" start \")\" | \"x\"",
        Algorithm::Earley,
        Ambiguity::Resolve,
    );
    let ast = nested.parse(&text).unwrap();
    assert!(ast.inline_text().len() > depth);
    assert!(!ast.contains_tree("missing"));
    assert_eq!(ast.trees_named("start").unwrap().len(), depth + 1);
    ast.drop_deep();

    // CLR has built most of the tree when it finds the error.
    let list = parser(
        "start: e\ne: e \"x\" | \"x\"",
        Algorithm::CLR,
        Ambiguity::Resolve,
    );
    assert!(list.parse(&format!("{}!", "x".repeat(depth))).is_err());
}

/// Lark #472, #1646.
#[test]
fn tokens_report_their_line() {
    let grammar = "start: WORD+\n%import (WS, WORD)\n%ignore WS";
    for parser in backends(grammar) {
        let ast = parser.parse("a\n\nb c\nd").unwrap();
        let lines: Vec<_> = ast.tokens().map(|token| token.line()).collect();
        assert_eq!(lines, [0, 2, 2, 3]);
    }
}

/// Lark #1530.
#[test]
fn caret_lines_up_after_wide_characters() {
    for parser in backends(r#"start: "古古" "a""#) {
        let message = parser.parse("古古b").unwrap_err().to_string();
        assert!(message.ends_with("古古b\n    ^"), "{message}");
    }
}

#[test]
fn alias_does_not_affect_a_rule_with_the_same_name() {
    accepts(
        "start: a\na: b | \"x\" -> b\nb: \"y\"",
        &[("x", "start(b(x))"), ("y", "start(a(b(y)))")],
    );
    accepts(
        "start: \"a\" -> v | \"b\" -> v",
        &[("a", "v(a)"), ("b", "v(b)")],
    );
}

#[test]
fn longest_token_wins_then_the_literal_then_the_first_defined() {
    for (grammar, text, terminal) in [
        ("start: A | B\nA: /a+/\nB: /[ab]{2}/", "ab", "B"),
        ("start: N | IF\nN: /[a-z]+/\nIF: \"if\"", "if", "IF"),
        ("start: N | IF\nN: /[a-z]{2}/\nIF: \"if\"", "if", "IF"),
        ("start: N | IF\nN: /[a-z]+/\nIF: \"if\"i", "If", "IF"),
        ("start: IF | N\nN: /[a-z]+/\nIF: \"if\"", "iffy", "N"),
        ("start: N | M\nM: /[a-z]+/\nN: /[a-y]+/", "if", "M"),
        ("start: N | IF\nN.1: /[a-z]+/\nIF: \"if\"", "if", "N"),
    ] {
        for parser in backends(grammar) {
            let ast = parser.parse(text).unwrap();
            let token = ast.tokens().next().unwrap();
            assert_eq!(token.terminal(), terminal, "{text:?}\n{grammar}");
        }
    }
}

#[test]
fn keywords_in_rules_do_not_split_longer_names() {
    let names = "NAME: /[a-z]+/\n%import WS\n%ignore WS";
    accepts(
        &format!("start: \"if\" NAME | NAME\n{names}"),
        &[("iffy", "start(iffy)"), ("if y", "start(if y)")],
    );
    accepts(
        &format!("start: \"if\"i NAME | NAME\n{names}"),
        &[("iffy", "start(iffy)"), ("IF y", "start(IF y)")],
    );
    accepts(
        &format!("start: item+\nitem: \"not\" NAME -> no | NAME -> yes\n{names}"),
        &[("nothing not a", "start(yes(nothing) no(not a))")],
    );
    // A keyword still wins if both match the same text, whatever the order of the rules.
    for rules in ["assign | when", "when | assign"] {
        accepts(
            &format!("start: {rules}\nassign: NAME NAME\nwhen: \"if\" NAME\n{names}"),
            &[
                ("if x", "start(when(if x))"),
                ("iffy x", "start(assign(iffy x))"),
            ],
        );
    }
    let grammar = format!("start: NAME NAME -> assign | \"if\" NAME -> when\n{names}");
    let ast = parser(&grammar, Algorithm::Earley, Ambiguity::Explicit).parse("if x");
    assert_eq!(show(&ast.unwrap()), "when(if x)");
    // The shorter token is used where the longer one does not fit.
    accepts(
        &format!("start: \"if\" NAME \"!\" | NAME\n{names}"),
        &[("iffy!", "start(if fy !)")],
    );
    // A priority still comes before the length.
    accepts(
        "start: IF NAME | NAME\nIF.1: \"if\"\nNAME: /[a-z]+/",
        &[("iffy", "start(if fy)")],
    );
}

/// `NAME` also matches after the line break, if that is skipped as ignored text.
#[test]
fn tokens_are_not_skipped_as_ignored_text() {
    let names = "NAME: /[a-z]+/\n%import WS\n%ignore WS";
    let trees = [
        ("a b\nc d\n", "start(line(a b \n) line(c d \n))"),
        ("a\n  b\n", "start(line(a \n) line(b \n))"),
    ];
    accepts(
        &format!("start: line+\nline: NAME+ \"\\n\"\n{names}"),
        &trees,
    );
    accepts(
        &format!("start: line+\nline: NAME+ NL\nNL: \"\\n\"\n{names}"),
        &trees,
    );
    accepts(
        &format!("start: line (\"\\n\" line)*\nline: NAME+\n{names}"),
        &[("a b\nc", "start(line(a b) \n line(c))")],
    );
    // The same order applies when other tokens have to be tried.
    accepts(
        &format!("start: line+\nline: \"if\" NAME \"!\" \"\\n\" | NAME+ \"\\n\"\n{names}"),
        &[(
            "a b\niffy!\nc\n",
            "start(line(a b \n) line(if fy ! \n) line(c \n))",
        )],
    );
}

/// A priority can hide the conflict that lets an empty rule be reduced forever.
#[test]
fn clr_stops_reducing_empty_rules() {
    let grammar = "start: A x+ | B x\nx.2: D+ y+ | D D y?\ny.5: C A? A | C? | C A?\n\
                   A: /[ab]+/\nB: /a+/\nC: \"a\"\nD: /b+a?/";
    let parser = parser(grammar, Algorithm::CLR, Ambiguity::Resolve);
    for text in ["ab", "abab", "bbb"] {
        let _ = parser.parse(text);
    }
}

#[test]
fn other_tokens_are_tried_when_the_preferred_one_fails() {
    accepts(
        "start: X Y | Z \"c\"\nX: \"a\"\nY: \"bd\"\nZ: \"ab\"",
        &[("abd", "start(a bd)"), ("abc", "start(ab c)")],
    );
    // The first token is only known to be wrong at the end of the text.
    accepts(
        "start: A B+ \"!\" | C B+ \"?\"\nA: \"xb\"\nB: \"b\"\nC: \"x\"",
        &[("xbbb?", "start(x b b b ?)"), ("xbbb!", "start(xb b b !)")],
    );
    rejects(
        "start: X Y | Z \"c\"\nX: \"a\"\nY: \"bd\"\nZ: \"ab\"",
        &["ab", "abe", "abcd"],
    );
    // Each terminal is only tried with its own longest match.
    rejects("start: A \"b\"\nA: \"a\" \"b\"?", &["ab"]);
}

#[test]
fn trying_other_tokens_works_in_explicit_mode() {
    let grammar = "start: X Y | Z \"c\"\nX: \"a\"\nY: \"bd\"\nZ: \"ab\"";
    let ast = parser(grammar, Algorithm::Earley, Ambiguity::Explicit)
        .parse("abd")
        .unwrap();
    assert_eq!(show(&ast), "start(a bd)");
}

#[test]
fn rule_priority_resolves_ambiguity() {
    accepts(
        "start: x | y\nx: \"a\"\ny.5: \"a\"",
        &[("a", "start(y(a))")],
    );
    accepts(
        "start: x | y\nx.5: \"a\"\ny.2: \"a\"",
        &[("a", "start(x(a))")],
    );
    // The preferred rule can be further down.
    let ast = parser(
        "start: x | y\nx: n\ny: m\nn: \"a\"\nm.3: \"a\"",
        Algorithm::Earley,
        Ambiguity::Resolve,
    )
    .parse("a")
    .unwrap();
    assert_eq!(show(&ast), "start(y(m(a)))");
}

#[test]
fn rule_priority_works_in_cyclic_grammars() {
    let parser = parser(
        "start: x\nx.2: x x | y | \"a\"\ny.3: x | \"a\"?",
        Algorithm::Earley,
        Ambiguity::Resolve,
    );
    for text in ["", "a", "aaaaaa"] {
        parser.parse(text).unwrap();
    }
}

#[test]
fn hidden_rules_are_inlined_in_order() {
    accepts(
        "start: _l \"x\" _r _l\n_l: \"a\" \"b\"\n_r: \"c\" _l \"d\"",
        &[("abxcabdab", "start(a b x c a b d a b)")],
    );
    accepts(
        "start: _E _l _l\n_l: \"a\"? \"b\"\n_E: \"e\"",
        &[("ebab", "start(b a b)"), ("eabb", "start(a b b)")],
    );
    accepts(
        "start: \"[\" x (\",\" x)* \"]\"\nx: A+\nA: \"a\"",
        &[("[aa,a,aaa]", "start([ x(a a) , x(a) , x(a a a) ])")],
    );
}

/// The nodes of a hidden rule go to the rule that uses it, but no rule uses the start rule.
#[test]
fn lr_keeps_a_hidden_start_rule() {
    for algorithm in [Algorithm::CLR, Algorithm::LALR] {
        let parser = Swiftlet::from_str("_start: _E x*\nx: A\n_E: \"e\"\nA: \"a\"")
            .unwrap()
            .parser(Arc::new(
                ParserConfig::default()
                    .start("_start".to_string())
                    .algorithm(algorithm),
            ));
        for (text, expected) in [
            ("e", "_start()"),
            ("ea", "_start(x(a))"),
            ("eaa", "_start(x(a) x(a))"),
        ] {
            assert_eq!(show(&parser.parse(text).unwrap()), expected);
        }
    }
}

/// Takes minutes if every item copies the ones before it.
#[test]
fn long_repetitions_take_linear_time() {
    let count = 200_000;
    let text = "ab".repeat(count);
    for algorithm in [Algorithm::CLR, Algorithm::LALR] {
        let parser = parser(
            "start: (A B)+\nA: \"a\"\nB: \"b\"",
            algorithm,
            Ambiguity::Resolve,
        );
        let ast = parser.parse(&text).unwrap();
        let words: String = ast.tokens().map(|token| token.word()).collect();
        assert_eq!(ast.children().map(<[_]>::len), Some(2 * count));
        assert_eq!(words, text);
    }
}

/// Earley columns are searched while they are small and indexed once they grow.
#[test]
fn earley_handles_columns_of_any_size() {
    for count in 1..=20 {
        let names: Vec<String> = (0..count)
            .map(|i| format!("r{}", "x".repeat(i + 1)))
            .collect();
        let mut grammar = format!("start: item+\nitem: {}\n", names.join(" | "));
        for (i, name) in names.iter().enumerate() {
            // Every rule is reachable twice, and starts with something that can be empty.
            let next = &names[(i + 1) % count];
            grammar += &format!("{name}: gap \"<{i}>\" | gap \"(\" {next} \")\"\n");
        }
        grammar += "gap: \"-\"?\n";
        let parser = parser(&grammar, Algorithm::Earley, Ambiguity::Resolve);
        for (i, name) in names.iter().enumerate() {
            let next = &names[(i + 1) % count];
            let ast = parser
                .parse(&format!("<{i}>-(-<{}>)", (i + 1) % count))
                .unwrap();
            assert_eq!(
                show(&ast),
                format!(
                    "start(item({name}(gap() <{i}>)) item({name}(gap(-) ( {next}(gap(-) <{}>) ))))",
                    (i + 1) % count
                )
            );
        }
    }
}

/// LR parsers keep the terminals that can match in groups of 64.
#[test]
fn many_terminals_can_be_expected_at_once() {
    let words: Vec<String> = (0..150).map(|i| format!("k{i}")).collect();
    let grammar = format!(
        "start: (WORD | {})*\nWORD: /[a-z]+/\n%import WS\n%ignore WS",
        words
            .iter()
            .map(|word| format!("{word:?}"))
            .collect::<Vec<_>>()
            .join(" | ")
    );
    let text = format!("{} abc", words.join(" "));
    accepts(&grammar, &[(&text, &format!("start({text})"))]);
    rejects(&grammar, &["k150 k", "-"]);
}

/// Ignoring case, one character can match others that take more bytes.
#[test]
fn one_character_strings_can_match_several_bytes() {
    accepts(
        "start: (\"k\"i | \"é\"i | \"x\")+",
        &[
            ("kK\u{212A}x", "start(k K \u{212A} x)"),
            ("éÉx", "start(é É x)"),
        ],
    );
}

/// Earley switches to LR tables after a while if the grammar has no conflicts. That must not
/// change any result.
#[test]
fn earley_gives_the_same_result_after_many_texts() {
    let cases = [
        // Both terminals match `a`, and Earley follows both. The first tree that it completes is
        // not the one of the first terminal.
        (
            "start: p | q\np: r\nr: A\nq: B\nA: /[ab]/\nB: /[ab]/",
            &["a", "ab"][..],
        ),
        (
            "start: (A x)* A?\nx: E B | E\nE: /c?/\nA: \"a\"\nB: \"b\"",
            &["aab", "ac"],
        ),
        // Precedence settles the conflicts, but there are still two trees.
        (
            "%left \"+\"\nstart: e\ne: e \"+\" e | \"1\"",
            &["1+1+1", "1+"],
        ),
        (
            "start: (\"a\" | b)+\nb: \"b\" \"c\"?",
            &["abcb", "ac", "abd"],
        ),
        (
            "start: NAME (\"/\" NAME)?\nNAME: /[a-z]+/\nC: /\\/\\/[a-z]*/\n%ignore C",
            &["a//b", "a/b"],
        ),
    ];
    for (grammar, texts) in cases {
        for ambiguity in [Ambiguity::Resolve, Ambiguity::Explicit] {
            let parser = parser(grammar, Algorithm::Earley, ambiguity);
            let parse = |text: &str| match parser.parse(text) {
                Ok(tree) => show(&tree),
                Err(err) => err.to_string(),
            };
            let first: Vec<String> = texts.iter().map(|text| parse(text)).collect();
            for _ in 0..2000 {
                texts.iter().for_each(|text| drop(parse(text)));
            }
            let last: Vec<String> = texts.iter().map(|text| parse(text)).collect();
            assert_eq!(first, last, "{grammar}");
        }
    }
}

/// Earley leaves out items that the next character rules out, but messages still name them.
#[test]
fn earley_errors_list_everything_that_could_follow() {
    let parser = parser(
        "start: \"a\" (\"b\" | \"c\" x | y)\nx: \"d\"\ny: \"e\" | \"f\" y",
        Algorithm::Earley,
        Ambiguity::Resolve,
    );
    let expected = |text| match parser.parse(text) {
        Err(SwiftletError::Lexer(LexerError::Tokenization { mut expected, .. })) => {
            expected.sort();
            expected.join(" ")
        }
        other => panic!("{other:?}"),
    };
    assert_eq!(expected("z"), "a");
    assert_eq!(expected("az"), "b c e f");
    assert_eq!(expected("acz"), "d");
    assert_eq!(expected("af"), "e f");
}
