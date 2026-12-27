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
