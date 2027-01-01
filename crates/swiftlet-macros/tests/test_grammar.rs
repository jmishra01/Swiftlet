use swiftlet::actions::{Children, Lexeme};
use swiftlet::ast::Ast;
use swiftlet::error::{ParseError, SwiftletError};
use swiftlet_macros::grammar;

grammar! {
    /// Uses the defaults.
    Defaults, r#"
        start: INT ("+" INT)*
        %import (WS, INT)
        %ignore WS
    "#
}

const LIMIT: usize = 100;

mod inner {
    swiftlet_macros::grammar! {
        #[derive(Clone, Copy, Debug)]
        pub(crate) Options,
        algorithm = LALR,
        start = "sum",
        keep_all_tokens = false,
        max_memory = super::LIMIT * 100,
        r#"
            sum: INT ("+" INT)*
            %import INT
        "#,
    }
}

grammar! {
    Ambiguous, ambiguity = Explicit, r#"
        start: e
        e: e "-" e | "1"
    "#
}

fn child_count(ast: &Ast) -> usize {
    ast.children().expect("root is a tree").len()
}

#[test]
fn defaults_match_the_runtime_api() {
    let runtime = swiftlet::Swiftlet::from_str(Defaults::GRAMMAR)
        .unwrap()
        .parser(swiftlet::ParserConfig::default());
    let text = "1 + 2 + 3";
    let tree = Defaults::parser().parse(text).unwrap();
    assert_eq!(child_count(&tree), 5);
    assert_eq!(
        format!("{tree:?}"),
        format!("{:?}", runtime.parse(text).unwrap())
    );
    assert!(Defaults::parser().parse("1 +").is_err());
}

#[test]
fn options_are_passed_on() {
    let tree = inner::Options::parser().parse("1+2+3").unwrap();
    assert_eq!(tree.tree_name(), Some("sum"));
    assert_eq!(child_count(&tree), 3);

    let long = vec!["1"; 10_000].join("+");
    assert!(matches!(
        inner::Options::parser().parse(&long),
        Err(SwiftletError::Parse(ParseError::MemoryLimit {
            limit: 10_000
        }))
    ));

    let tree = Ambiguous::parser().parse("1-1-1").unwrap();
    assert!(format!("{tree:?}").contains("_ambiguity"));
}

#[test]
fn the_parser_is_created_once() {
    let threads: Vec<_> = (0..4)
        .map(|_| std::thread::spawn(|| std::ptr::from_ref(Defaults::parser()).addr()))
        .collect();
    let here = std::ptr::from_ref(Defaults::parser()).addr();
    for thread in threads {
        assert_eq!(thread.join().unwrap(), here);
    }
}

grammar! {
    Operators, keep_all_tokens = false, actions = OperatorActions, r#"
        start: e
        ?e: e "-" e -> sub | e "^" e -> pow | INT
        %left "-"
        %right "^"
        %import INT
    "#
}

struct Show;

impl<'t> OperatorActions<'t> for Show {
    type Value = String;
    type Error = SwiftletError;

    fn token(&mut self, _: &str, token: Lexeme<'t>) -> Result<String, SwiftletError> {
        Ok(token.text().to_string())
    }

    fn start(&mut self, mut children: Children<String>) -> Result<String, SwiftletError> {
        Ok(children.next().unwrap())
    }

    fn sub(&mut self, children: Children<String>) -> Result<String, SwiftletError> {
        Ok(format!("({})", children.collect::<Vec<_>>().join("-")))
    }

    fn pow(&mut self, children: Children<String>) -> Result<String, SwiftletError> {
        Ok(format!("({})", children.collect::<Vec<_>>().join("^")))
    }
}

/// With Earley, the precedence of operators has to be in the program too.
#[test]
fn earley_keeps_the_precedence() {
    let value = Operators::parse_with("1-2-3^4^5", &mut Show).unwrap();
    assert_eq!(value, "((1-2)-(3^(4^5)))");
    let config = swiftlet::ParserConfig::default().keep_all_tokens(false);
    let grammar = swiftlet::Swiftlet::from_str(Operators::GRAMMAR).unwrap();
    let runtime = grammar.parser(config);
    for text in ["1-2-3^4^5", "1^2-3", "1-", "-1", ""] {
        let describe = |parser: &swiftlet::Parser| format!("{:?}", parser.parse(text));
        assert_eq!(describe(Operators::parser()), describe(&runtime));
    }
}

mod alias_priority {
    swiftlet_macros::grammar! {
        pub(crate) Clr, algorithm = CLR, r#"
            start: a | b
            a.5: "x" -> p
            b.2: "x"
        "#
    }
    swiftlet_macros::grammar! {
        pub(crate) Lalr, algorithm = LALR, r#"
            start: a | b
            a.2: "x" -> p
            b.5: "x"
        "#
    }
}

#[test]
fn an_alias_has_the_priority_of_its_rule() {
    let name = |tree: &Ast| {
        let child = tree.children().unwrap().first();
        child.and_then(Ast::tree_name).map(str::to_string)
    };
    let tree = alias_priority::Clr::parser().parse("x").unwrap();
    assert_eq!(name(&tree).as_deref(), Some("p"));
    let tree = alias_priority::Lalr::parser().parse("x").unwrap();
    assert_eq!(name(&tree).as_deref(), Some("b"));
}

mod alternatives_priority {
    swiftlet_macros::grammar! {
        pub(crate) Clr, algorithm = CLR, r#"
            start: x | y
            x.2: "a" | "b"
            y.1: "a"
        "#
    }
    swiftlet_macros::grammar! {
        pub(crate) Lalr, algorithm = LALR, r#"
            start: x | y
            x.1: "a" | "b"
            y.2: ("a" | "b") "c"?
        "#
    }
    swiftlet_macros::grammar! {
        pub(crate) Earley, algorithm = Earley, r#"
            start: x | y
            x.1: "a" | "b"
            y.2: ("a" | "b") "c"?
        "#
    }
}

#[test]
fn alternatives_have_the_priority_of_their_rule() {
    use alternatives_priority::{Clr, Earley, Lalr};
    for (parser, expected) in [
        (Clr::parser(), "x"),
        (Lalr::parser(), "y"),
        (Earley::parser(), "y"),
    ] {
        let tree = parser.parse("a").unwrap();
        let child = tree.children().unwrap().first();
        assert_eq!(child.and_then(Ast::tree_name), Some(expected));
    }
}
