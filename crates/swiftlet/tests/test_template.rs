use swiftlet::{Algorithm, Ast, ParserConfig, Swiftlet};

const ALGORITHMS: [Algorithm; 3] = [Algorithm::Earley, Algorithm::CLR, Algorithm::LALR];

/// Writes a tree on one line: `name(child child)`.
fn shape(tree: &Ast) -> String {
    match tree {
        Ast::Token(token) => token.word().to_string(),
        Ast::Missing => "None".to_string(),
        Ast::Tree(name, children) => {
            let children: Vec<_> = children.iter().map(shape).collect();
            format!("{}({})", name.as_str(), children.join(" "))
        }
    }
}

/// Checks the tree that each algorithm builds for `text`.
fn check(grammar: &str, text: &str, expected: &str) {
    let swiftlet = Swiftlet::from_str(grammar).unwrap();
    for algorithm in ALGORITHMS {
        let parser = swiftlet.parser(ParserConfig::default().algorithm(algorithm.clone()));
        let tree = parser.parse(text).unwrap();
        assert_eq!(shape(&tree), expected, "{algorithm:?}: {grammar:?}");
    }
}

fn error(grammar: &str) -> String {
    match Swiftlet::from_str(grammar) {
        Ok(_) => panic!("{grammar:?} was accepted"),
        Err(error) => error.to_string(),
    }
}

#[test]
fn templates_are_named_in_the_tree() {
    check(
        "list{x, s}: x (s x)*\nstart: list{N, \",\"} \";\" list{W, \"|\"}\nN: /\\d/\nW: /[a-z]/\n",
        "1,2;a|b",
        "start(list(1 , 2) ; list(a | b))",
    );
}

#[test]
fn underscore_templates_are_inlined() {
    check(
        "start: \"[\" _sep{N, \",\"} \"]\"\n_sep{x, s}: x (s x)*\nN: /\\d/\n",
        "[1,2,3]",
        "start([ 1 , 2 , 3 ])",
    );
}

#[test]
fn arguments_can_be_rules_and_other_templates() {
    check(
        "start: pair{wrap{n}}\npair{x}: x x\nwrap{x}: \"(\" x \")\"\nn: \"1\"\n",
        "(1)(1)",
        "start(pair(wrap(( n(1) )) wrap(( n(1) ))))",
    );
}

#[test]
fn templates_can_be_recursive_and_pass_parameters_on() {
    check(
        "start: nest{\"a\"}\nnest{x}: x nest{x} | x\n",
        "aaa",
        "start(nest(a nest(a nest(a))))",
    );
    check(
        "start: outer{\"a\"}\nouter{x}: inner{x, \"b\"}\n?inner{x, y}: x y\n",
        "ab",
        "start(outer(inner(a b)))",
    );
}

#[test]
fn aliases_and_empty_arguments_work() {
    check(
        "start: op{\"+\"} op{\"-\"}\nop{o}: o N -> signed\nN: /\\d/\n",
        "+1-2",
        "start(signed(+ 1) signed(- 2))",
    );
    check("start: a{\"\"}\na{x}: x \"b\"\n", "b", "start(a(b))");
}

#[test]
fn node_names_list_templates_once() {
    let swiftlet = Swiftlet::from_str("start: p{\"a\"} p{\"b\"}\np{x}: x x\n").unwrap();
    let parser = swiftlet.parser(ParserConfig::default());
    assert_eq!(parser.node_names(), ["p", "start"]);
}

#[test]
fn mistakes_are_reported() {
    for (grammar, message) in [
        ("start: t\nt{x}: x\n", "needs arguments"),
        (
            "start: t{\"a\", \"b\"}\nt{x}: x\n",
            "takes 1 argument(s), but got 2",
        ),
        ("start: t{\"a\"}\n", "'t' is not a template"),
        ("start: t{\"a\"}\nt{x}: x\nt{x}: x\n", "more than once"),
        (
            "start: t{\"a\"}\nt{x}: x\nt: \"a\"\n",
            "as a rule and as a template",
        ),
        ("start: t{\"a\", \"b\"}\nt{x, x}: x\n", "twice"),
        (
            "start: t{\"a\"}\nt{x}: x t{w{x}}\nw{x}: x x\n",
            "more than 1000 rules",
        ),
        ("start: t{\"a\"}\nt{x}: x t{x}\n", "t"),
        ("start: t{\"a\"}\nt{x}: missing x\n", "missing"),
    ] {
        let found = error(grammar);
        assert!(found.contains(message), "{grammar:?}: {found}");
    }
}
