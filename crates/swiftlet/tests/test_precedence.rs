//! `%left` and `%right`. Every backend has to group operators the same way.

use swiftlet::ast::Ast;
use swiftlet::grammar::Algorithm;
use swiftlet::{Ambiguity, Parser, ParserConfig, Swiftlet};

const ALGORITHMS: [Algorithm; 3] = [Algorithm::Earley, Algorithm::CLR, Algorithm::LALR];

fn parser(grammar: &str, algorithm: Algorithm) -> Parser {
    Swiftlet::from_str(grammar)
        .unwrap_or_else(|err| panic!("{err}\n{grammar}"))
        .parser(ParserConfig {
            algorithm,
            ..Default::default()
        })
}

/// Writes a tree with parentheses around every node that has several children.
fn grouping(ast: &Ast) -> String {
    match ast {
        Ast::Token(token) => token.word().to_string(),
        Ast::Tree(_, children) => {
            let parts: Vec<String> = children.iter().map(grouping).collect();
            match parts.as_slice() {
                [part] => part.clone(),
                parts => format!("({})", parts.concat()),
            }
        }
    }
}

#[track_caller]
fn assert_groups(grammar: &str, cases: &[(&str, &str)]) {
    for algorithm in ALGORITHMS {
        let parser = parser(grammar, algorithm.clone());
        parser
            .check()
            .unwrap_or_else(|err| panic!("{algorithm}: {err}\n{grammar}"));
        for (text, expected) in cases {
            let tree = parser
                .parse(text)
                .unwrap_or_else(|err| panic!("{algorithm}: {err}\n{grammar}"));
            assert_eq!(grouping(&tree), *expected, "{algorithm}: {text}\n{grammar}");
        }
    }
}

#[track_caller]
fn assert_rejected(grammar: &str, expected: &str) {
    let message = match Swiftlet::from_str(grammar) {
        Ok(_) => panic!("accepted\n{grammar}"),
        Err(err) => err.to_string(),
    };
    assert!(message.contains(expected), "{message}");
}

const ARITHMETIC: &[(&str, &str)] = &[
    ("1", "1"),
    ("1+2*3", "(1+(2*3))"),
    ("1*2+3", "((1*2)+3)"),
    ("8-3-2", "((8-3)-2)"),
    ("8-3+2*4/5-1", "(((8-3)+((2*4)/5))-1)"),
    ("2^3^2", "(2^(3^2))"),
    ("1*2^3^4*5+6", "(((1*(2^(3^4)))*5)+6)"),
];

#[test]
fn operators_group_by_level_and_associativity() {
    assert_groups(
        r#"
        start: e
        e: e "+" e | e "-" e | e "*" e | e "/" e | e "^" e | NUM
        NUM: /\d+/
        %left "+" "-"
        %left "*" "/"
        %right "^"
        "#,
        ARITHMETIC,
    );
}

#[test]
fn aliases_groups_lists_and_named_terminals_work() {
    assert_groups(
        r#"
        %left ("+", MINUS)
        %left ("*", "/")
        %right POW
        start: e
        ?e: e ("+" | MINUS) e -> sum
          | e ("*" | "/") e -> product
          | e POW e -> power
          | NUM
        MINUS: "-"
        POW: "^"
        NUM: /\d+/
        "#,
        ARITHMETIC,
    );
}

/// Every choice in a group has the precedence that it would have on its own.
#[test]
fn groups_work_like_separate_alternatives() {
    assert_groups(
        "start: e\ne: e (\"+\" | \"*\") e | \"1\"\n%left \"+\"\n%left \"*\"",
        &[("1+1*1", "(1+(1*1))"), ("1*1+1", "((1*1)+1)")],
    );
    assert_groups(
        "start: e\ne: e \"+\" (e | \"(\" e \")\") | \"1\"\n%left \"+\"",
        &[("1+1+1", "((1+1)+1)"), ("1+(1+1)+1", "((1+((1+1)))+1)")],
    );
}

/// Earley used to merge nested nodes of the same `?rule`, which lost the grouping.
#[test]
fn expanded_rules_with_repeated_declarations_keep_the_grouping() {
    assert_groups(
        "start: e\n?e: e \"+\" e\n?e: e \"*\" e\n?e: /\\d/\n%left \"+\"\n%left \"*\"",
        &[("1+2*3", "(1+(2*3))"), ("1+2+3", "((1+2)+3)")],
    );
    assert_groups(
        "start: e\n?e: e \"+\" N\n?e: N\nN: /\\d/",
        &[("1+2+3", "((1+2)+3)")],
    );
}

#[test]
fn a_conflict_stays_unless_both_sides_have_a_precedence() {
    let grammar = "start: e\ne: e \"+\" e | e \"*\" e | \"1\"\n%left \"+\"";
    for algorithm in [Algorithm::CLR, Algorithm::LALR] {
        assert!(parser(grammar, algorithm).check().is_err());
    }
}

#[test]
fn prefix_and_postfix_operators_use_their_level() {
    assert_groups(
        r#"
        start: e
        e: "not" e | e "?" | e "!" | e "+" e | e "*" e | NUM
        NUM: /\d+/
        %left "?"
        %right "not"
        %left "+"
        %left "*"
        %left "!"
        "#,
        &[
            ("not1+2", "(not(1+2))"),
            ("1+not2+3", "(1+(not(2+3)))"),
            ("1*not2+3", "(1*(not(2+3)))"),
            ("1+2*3?", "((1+(2*3))?)"),
            ("1+2?*3", "(((1+2)?)*3)"),
            ("1+2*3!", "(1+(2*(3!)))"),
            ("not1?", "((not1)?)"),
        ],
    );
}

#[test]
fn unary_minus_can_be_a_rule_of_its_own() {
    assert_groups(
        r#"
        start: e
        ?e: e "+" e | e "-" e | e "*" e | unary
        ?unary: "-" unary | NUM
        NUM: /\d+/
        %left "+" "-"
        %left "*"
        "#,
        &[("-2*3", "((-2)*3)"), ("1--2-3", "((1-(-2))-3)")],
    );
}

/// The last terminal of the short form is NAME, so that is what competes with "else".
#[test]
fn dangling_else_belongs_to_the_nearest_if() {
    assert_groups(
        r#"
        start: s
        s: "if" NAME s | "if" NAME s "else" s | NAME ";"
        NAME: /[a-z]/
        %right NAME "else"
        %ignore " "
        "#,
        &[
            ("if a if b x; else y;", "(ifa(ifb(x;)else(y;)))"),
            (
                "if a if b x; else y; else z;",
                "(ifa(ifb(x;)else(y;))else(z;))",
            ),
        ],
    );
}

/// `-` after a number is no conflict here, so the precedence must not reject the text.
#[test]
fn precedence_does_not_apply_without_a_conflict() {
    assert_groups(
        "start: \"-\" list\nlist: NUM \"-\" list | NUM\nNUM: /\\d+/\n%left \"-\"",
        &[("-1-2-3", "(-(1-(2-3)))")],
    );
}

#[test]
fn rule_priorities_still_settle_the_rest() {
    let grammar = "start: e\n?e: e \"+\" e | x | y\nx: \"a\"\ny.5: \"a\"\n%left \"+\"";
    for algorithm in ALGORITHMS {
        let tree = parser(grammar, algorithm.clone()).parse("a+a+a").unwrap();
        assert_eq!(grouping(&tree), "((a+a)+a)", "{algorithm}");
        assert_eq!(tree.iter_trees("y").count(), 3, "{algorithm}");
    }
}

#[test]
fn explicit_ambiguity_still_returns_every_tree() {
    let grammar = "start: e\ne: e \"+\" e | \"1\"\n%left \"+\"";
    let tree = Swiftlet::from_str(grammar)
        .unwrap()
        .parser(ParserConfig {
            ambiguity: Ambiguity::Explicit,
            ..Default::default()
        })
        .parse("1+1+1")
        .unwrap();
    assert_eq!(tree.tree_name(), Some("_ambiguity"));
}

#[test]
fn mistakes_in_declarations_are_reported() {
    let rules = "start: start \"+\" start | \"1\"\nUNUSED: \"u\"\n";
    for (declaration, expected) in [
        ("%left \"-\"", "no rule uses it"),
        ("%left UNUSED", "no rule uses it"),
        ("%left MISSING", "not defined"),
        ("%left \"+\"\n%right \"+\"", "more than one precedence"),
        ("%left \"\"", "needs text to match"),
    ] {
        assert_rejected(&format!("{rules}{declaration}"), expected);
    }
    for declaration in ["%left", "%leftmost \"+\"", "%left start"] {
        assert!(Swiftlet::from_str(&format!("{rules}{declaration}")).is_err());
    }
}

/// Building every way to group this text would take minutes.
#[test]
fn long_expressions_are_fast() {
    let grammar = "start: e\n?e: e \"+\" e | e \"*\" e | \"1\"\n%left \"+\"\n%left \"*\"";
    let text = format!("1{}", "+1*1".repeat(5_000));
    for algorithm in ALGORITHMS {
        assert!(parser(grammar, algorithm).parse(&text).is_ok());
    }
}

/// The operands are ambiguous whatever the operators do, so Earley has to compare all trees.
#[test]
fn earley_applies_precedence_next_to_other_ambiguities() {
    let grammar = "start: e\ne: e \"+\" e | e \"*\" e | x | y\nx: \"1\"\ny: \"1\"\n\
                   %left \"+\"\n%left \"*\"";
    let earley = parser(grammar, Algorithm::Earley);
    for (text, expected) in [("1+1*1", "(1+(1*1))"), ("1*1+1+1", "(((1*1)+1)+1)")] {
        assert_eq!(grouping(&earley.parse(text).unwrap()), expected);
    }
}

/// With priorities, Earley compares all trees. They only matter where `%left` and `%right` leave a
/// choice, so the tree is the one that LALR builds.
#[test]
fn long_expressions_with_priorities_group_like_with_lalr() {
    for declarations in [
        "%left \"+\"\n%left \"*\"",
        "%right \"+\"\n%right \"*\"",
        "%left \"+\"\n%right \"*\"",
        "%right \"+\" \"*\"",
    ] {
        let grammar =
            format!("start: e\ne: a | b | \"1\"\na.1: e \"+\" e\nb.2: e \"*\" e\n{declarations}");
        let text = format!("1{}", "+1+1*1".repeat(30));
        let parse = |algorithm| parser(&grammar, algorithm).parse(&text).unwrap();
        let (earley, lalr) = (parse(Algorithm::Earley), parse(Algorithm::LALR));
        assert_eq!(grouping(&earley), grouping(&lalr), "{declarations}");
    }
}
