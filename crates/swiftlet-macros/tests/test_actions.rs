//! Tests for the trait that `actions = ...` generates.

use swiftlet::actions::{Actions, Children, Lexeme};
use swiftlet::error::SwiftletError;
use swiftlet_macros::grammar;

type Result<T> = std::result::Result<T, SwiftletError>;

/// Writes down what is called, for grammars whose rules are given as a list.
struct Describe;

fn describe(rule: &str, children: Children<String>) -> Result<String> {
    Ok(format!(
        "{rule}({})",
        children.collect::<Vec<_>>().join(" ")
    ))
}

impl<'t> Actions<'t> for Describe {
    type Value = String;
    type Error = SwiftletError;

    fn token(&mut self, _: &str, token: Lexeme<'t>) -> Result<String> {
        Ok(token.text().to_string())
    }

    fn rule(&mut self, rule: &str, children: Children<String>) -> Result<String> {
        describe(rule, children)
    }
}

macro_rules! describe {
    ($trait:ident: $($rule:ident)*) => {
        impl<'t> $trait<'t> for Describe {
            type Value = String;
            type Error = SwiftletError;

            fn token(&mut self, _: &str, token: Lexeme<'t>) -> Result<String> {
                Ok(token.text().to_string())
            }

            $(fn $rule(&mut self, children: Children<String>) -> Result<String> {
                describe(stringify!($rule).trim_start_matches("r#"), children)
            })*
        }
    };
}

grammar! {
    Calc, algorithm = LALR, keep_all_tokens = false, actions = CalcActions, r#"
        start: sum
        ?sum: sum "+" product -> add | sum "-" product -> add | product
        ?product: product "*" atom -> mul | atom
        ?atom: INT | "(" sum ")"
        %import (WS, INT)
        %ignore WS
    "#
}
describe!(CalcActions: add mul start);

mod inner {
    swiftlet_macros::grammar! {
        // The parentheses are children too.
        pub Kept, actions = KeptActions, r#"
            start: match
            match: "(" match ")" | _list
            _list: ("a" -> type)+
        "#
    }
}
use inner::KeptActions;
describe!(KeptActions: r#match start r#type);

grammar! {
    Ambiguous, ambiguity = Explicit, actions = AmbiguousActions, r#"
        start: e
        e: e "-" e | "1"
    "#
}
describe!(AmbiguousActions: _ambiguity e start);

#[test]
fn each_rule_calls_its_method() {
    for (text, expected) in [
        ("1 + 2 * 3", "start(add(1 mul(2 3)))"),
        ("(1 - 2) * 3", "start(mul(add(1 2) 3))"),
    ] {
        assert_eq!(Calc::parse_with(text, &mut Describe).unwrap(), expected);
    }
    assert!(Calc::parse_with("1 +", &mut Describe).is_err());
}

grammar! {
    Marked, algorithm = LALR, keep_all_tokens = false, actions = MarkedActions, r##"
        # Only calls keep their strings.
        start: "(" call ")" | "(" _list{INT, ","} ")"
        !call: NAME "(" _list{INT, ","} ")" | -> nothing
        _list{item, mark}: item (mark item)*
        NAME: /[a-z]+/
        %import INT
    "##
}
describe!(MarkedActions: call nothing start);

#[test]
fn marked_rules_get_their_strings() {
    for (text, expected) in [
        ("(f(1,2))", "start(call(f ( 1 , 2 )))"),
        ("(1,2)", "start(1 2)"),
        ("()", "start(nothing())"),
    ] {
        assert_eq!(Marked::parse_with(text, &mut Describe).unwrap(), expected);
        let parser = Marked::parser();
        assert_eq!(parser.parse_with(text, &mut Describe).unwrap(), expected);
    }
}

#[test]
fn methods_see_the_same_as_untyped_actions() {
    for text in ["a", "aa", "(aa)", "((a))"] {
        assert_eq!(
            inner::Kept::parse_with(text, &mut Describe).unwrap(),
            inner::Kept::parser()
                .parse_with(text, &mut Describe)
                .unwrap()
        );
    }
    for text in ["1", "1-1", "1-1-1"] {
        assert_eq!(
            Ambiguous::parse_with(text, &mut Describe).unwrap(),
            Ambiguous::parser().parse_with(text, &mut Describe).unwrap()
        );
    }
}

grammar! {
    Words, algorithm = LALR, actions = WordsActions, "start: WORD+\nWORD: /[a-z]/\n%ignore \" \""
}

/// Borrows from the text, and has an error of its own.
#[derive(Default)]
struct Collect {
    calls: usize,
}

#[derive(Debug)]
enum WordError {
    Forbidden(usize),
    Syntax,
}

impl From<SwiftletError> for WordError {
    fn from(_: SwiftletError) -> Self {
        Self::Syntax
    }
}

impl<'t> WordsActions<'t> for Collect {
    type Value = Vec<&'t str>;
    type Error = WordError;

    fn token(
        &mut self,
        terminal: &str,
        token: Lexeme<'t>,
    ) -> std::result::Result<Vec<&'t str>, WordError> {
        assert_eq!(terminal, "WORD");
        self.calls += 1;
        match token.text() {
            "x" => Err(WordError::Forbidden(token.start())),
            text => Ok(vec![text]),
        }
    }

    fn start(
        &mut self,
        children: Children<Vec<&'t str>>,
    ) -> std::result::Result<Vec<&'t str>, WordError> {
        Ok(children.flatten().collect())
    }
}

#[test]
fn values_can_borrow_and_errors_can_be_custom() {
    let mut actions = Collect::default();
    let text = String::from("a b c");
    let words = Words::parse_with(&text, &mut actions).unwrap();
    assert_eq!(words, ["a", "b", "c"]);
    assert_eq!(actions.calls, 3);

    let mut parse = |text| Words::parse_with(text, &mut actions);
    assert!(matches!(parse("a x"), Err(WordError::Forbidden(2))));
    assert!(matches!(parse("1"), Err(WordError::Syntax)));
}

grammar! {
    Lists, algorithm = LALR, actions = ListActions, r#"
        start: list{WORD} ";" list{INT}
        list{item}: item ("," item)*
        %import (WORD, INT)
    "#
}

describe!(ListActions: list start);

#[test]
fn uses_of_a_template_share_its_method() {
    assert_eq!(
        Lists::parse_with("a,b;1", &mut Describe).unwrap(),
        "start(list(a , b) ; list(1))"
    );
}

grammar! {
    Fields, algorithm = LALR, keep_all_tokens = false, maybe_placeholders = true, actions = FieldActions, r#"
        start: NAME [":" TYPE] "=" VALUE
        TYPE: "int" | "str"
        NAME: /[a-z]+/
        VALUE: /[0-9]+/
    "#
}

grammar! {
    EarleyFields, maybe_placeholders = true, actions = EarleyFieldActions, r#"
        start: "x" ["y"]
    "#
}

struct Fields3;

impl<'t> FieldActions<'t> for Fields3 {
    type Value = Option<&'t str>;
    type Error = SwiftletError;

    fn token(&mut self, _: &str, token: Lexeme<'t>) -> Result<Option<&'t str>> {
        Ok(Some(token.text()))
    }

    fn missing(&mut self) -> Result<Option<&'t str>> {
        Ok(None)
    }

    fn start(&mut self, children: Children<Option<&'t str>>) -> Result<Option<&'t str>> {
        // The type is always the second of three.
        let [_, kind, _] = children.collect::<Vec<_>>()[..] else {
            panic!("not three children");
        };
        Ok(kind)
    }
}

impl<'t> EarleyFieldActions<'t> for Describe {
    type Value = String;
    type Error = SwiftletError;

    fn token(&mut self, _: &str, token: Lexeme<'t>) -> Result<String> {
        Ok(token.text().to_string())
    }

    fn missing(&mut self) -> Result<String> {
        Ok("None".to_string())
    }

    fn start(&mut self, children: Children<String>) -> Result<String> {
        describe("start", children)
    }
}

#[test]
fn missing_parts_have_a_value() {
    let kind = |text| Fields::parse_with(text, &mut Fields3).unwrap();
    assert_eq!(kind("x:int=4"), Some("int"));
    assert_eq!(kind("x=5"), None);
    assert_eq!(
        Fields::parser()
            .parse("x=5")
            .unwrap()
            .children()
            .unwrap()
            .len(),
        3
    );
    let parse = |text| EarleyFields::parse_with(text, &mut Describe).unwrap();
    assert_eq!(
        (parse("x"), parse("xy")),
        ("start(x None)".into(), "start(x y)".into())
    );
}
