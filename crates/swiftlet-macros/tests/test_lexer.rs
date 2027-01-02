//! Checks that parsers with a generated lexer do the same as those that are created at runtime.

use swiftlet::preclude::*;
use swiftlet_macros::grammar;

/// Returns every text of up to `length` of the `pieces`.
fn texts(pieces: &[&str], length: usize) -> Vec<String> {
    let mut all = vec![String::new()];
    let mut from = 0;
    for _ in 0..length {
        let to = all.len();
        for index in from..to {
            for piece in pieces {
                all.push(format!("{}{piece}", all[index]));
            }
        }
        from = to;
    }
    all
}

/// Writes a tree with the position of every token.
fn describe(ast: &Ast) -> String {
    match ast {
        Ast::Token(token) => {
            let (start, end, line) = (token.start(), token.end(), token.line());
            format!("{}@{start}-{end}/{line}", token.terminal())
        }
        Ast::Missing => "None".to_string(),
        Ast::Tree(name, children) => {
            let children: Vec<String> = children.iter().map(describe).collect();
            format!("{name}({})", children.join(" "))
        }
    }
}

fn check(parser: &Parser, grammar: &str, algorithm: Algorithm, pieces: &[&str], length: usize) {
    let expected = Swiftlet::from_str(grammar)
        .unwrap()
        .parser(ParserConfig::default().algorithm(algorithm));
    let mut parsed = 0;
    for text in texts(pieces, length) {
        match (parser.parse(&text), expected.parse(&text)) {
            (Ok(found), Ok(expected)) => {
                assert_eq!(describe(&found), describe(&expected), "{text:?}");
                parsed += 1;
            }
            (Err(found), Err(expected)) => {
                assert_eq!(found.to_string(), expected.to_string(), "{text:?}");
            }
            (found, expected) => panic!("{text:?}: {found:?} but {expected:?}"),
        }
    }
    assert!(parsed > 5, "{parsed}");
}

grammar! { Json, algorithm = LALR, r#"
    start: value
    ?value: object | array | STRING | NUMBER | "true" | "null"
    object: "{" [pair ("," pair)*] "}"
    pair: STRING ":" value
    array: "[" [value ("," value)*] "]"
    STRING: /"([^"\\]|\\.)*"/
    NUMBER: /-?\d+(\.\d+)?([eE][+-]?\d+)?/
    WS: /[ \t\r\n]+/
    %ignore WS
"# }

#[test]
fn json_works() {
    let pieces = [
        "1",
        "-2.5e+3",
        "\"é\\\"\n\"",
        "[",
        "]",
        "{",
        "}",
        ",",
        ":",
        " \n",
        "true",
    ];
    check(Json::parser(), Json::GRAMMAR, Algorithm::LALR, &pieces, 5);
    let pieces = ["1", ".", "e", "-", "٣", "\"", "\\", "東", "\n", "tru"];
    check(Json::parser(), Json::GRAMMAR, Algorithm::LALR, &pieces, 5);
}

// Keywords and names compete, in different ways in different places.
grammar! { Words, algorithm = CLR, r#"
    start: (statement ";")+
    statement: "if" NAME "in"i NAME | "in" NUMBER | NAME "=" (NAME | HIGH) | "é" UNICODE
    HIGH.2: "if"
    NAME: /[a-z]+/
    NUMBER: /\d+/
    UNICODE: /\w+/
    COMMENT: /#[^\n]*/
    %ignore /\s+/
    %ignore COMMENT
"# }

#[test]
fn keywords_work() {
    let pieces = ["if", "in", "IN", "x", "=", "7", ";", " ", "#é\n", "é"];
    check(Words::parser(), Words::GRAMMAR, Algorithm::CLR, &pieces, 5);
    let pieces = [
        "if x in y;",
        "x=if",
        "x=iffy;",
        "é aé٣;",
        "in 7;",
        " \n",
        "#",
        "\u{a0}",
    ];
    check(Words::parser(), Words::GRAMMAR, Algorithm::CLR, &pieces, 4);
}

// Things that the generated code leaves to the tables.
grammar! { Odd, algorithm = LALR, r#"
    start: (AHEAD | "b" | LINE | SPACED | EMPTY "!" | OPEN)+
    AHEAD: /a(?=b)/
    LINE: /c$/
    SPACED: / +d/
    EMPTY: /e*/
    OPEN: /a+?/
    %ignore " "
"# }

#[test]
fn unusual_terminals_work() {
    let pieces = ["a", "b", "c", "d", "e", "!", " "];
    check(Odd::parser(), Odd::GRAMMAR, Algorithm::LALR, &pieces, 6);
}

// The first choice of tokens may be wrong.
grammar! { Retry, algorithm = LALR, r#"
    start: (A "b" | AB "c")+
    A: /ab?/
    AB: /ab/
"# }

#[test]
fn other_tokens_are_tried() {
    check(
        Retry::parser(),
        Retry::GRAMMAR,
        Algorithm::LALR,
        &["a", "b", "c"],
        8,
    );
}

grammar! { Names, algorithm = LALR, r#"
    start: "DELETE"i "FROM" NAME alias? where?
    alias: NAME | "für"i NAME
    where: "WHERE"i NAME
    NAME: /\w+/i
    %ignore " "
    %reserve NAME except "FROM"
"# }

#[test]
fn reserved_words_work() {
    let pieces = [
        "DELETE FROM ",
        "t ",
        "where ",
        "WHERE",
        "FROM ",
        "From ",
        "FÜR ",
        "é",
        "d",
    ];
    check(Names::parser(), Names::GRAMMAR, Algorithm::LALR, &pieces, 5);
}

grammar! { Outline, algorithm = LALR, r#"
    start: item+
    item: NAME list? _NL [_INDENT item+ _DEDENT]
    list: "(" NAME ("," NAME)* ")"
    NAME: /[a-z]+/
    COMMENT: /#[^\n]*/
    _NL: /(\r?\n[\t ]*)+/
    %indent _NL _INDENT _DEDENT inside "(" ")"
    %ignore (" ", COMMENT)
"# }

#[test]
fn indentation_works() {
    let pieces = ["a", "b(", ")", ",", "\n", "\n  ", "\n\t", " #c"];
    check(
        Outline::parser(),
        Outline::GRAMMAR,
        Algorithm::LALR,
        &pieces,
        5,
    );
}

grammar! { Settings, algorithm = LALR, r#"
    start: setting*
    setting: NAME "=" value ";"
    ?value: NUMBER | "(" value ")"
    NAME: /[a-z]+/
    NUMBER: /[0-9]+/
    %recover ";"
    %ignore " "
"# }

#[test]
fn all_errors_are_found() {
    let expected = Swiftlet::from_str(Settings::GRAMMAR)
        .unwrap()
        .parser(ParserConfig::default().algorithm(Algorithm::LALR));
    let mut most = 0;
    for text in texts(&["a", "=", "1", ";", "(", ")", " ?"], 6) {
        let (tree, errors) = Settings::parser().parse_all_errors(&text, 9).unwrap();
        let (other_tree, other_errors) = expected.parse_all_errors(&text, 9).unwrap();
        assert_eq!(describe(&tree), describe(&other_tree), "{text:?}");
        let messages = |errors: &[_]| errors.iter().map(ToString::to_string).collect::<Vec<_>>();
        let (errors, other_errors): (Vec<String>, _) = (messages(&errors), messages(&other_errors));
        assert_eq!(errors, other_errors, "{text:?}");
        most = most.max(errors.len());
    }
    assert_eq!(most, 6);
}
