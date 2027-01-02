//! `Parser::parse_all_errors`, which goes on after an error in a text.

use swiftlet::error::{ParseError, SwiftletError};
use swiftlet::preclude::*;

/// Statements with brackets and blocks, as in many programming languages.
const CODE: &str = r#"
start: statement*
?statement: assign | block | cond | loop
assign: NAME "=" expr ";"
block: "{" statement* "}"
cond: "if" "(" expr ")" statement
loop: "for" "(" assign expr ";" expr ")" statement
?expr: expr "+" term | term
?term: NUM | NAME | call | "(" expr ")"
call: NAME "(" [expr ("," expr)*] ")"
NAME: /[a-z]+/
NUM: /[0-9]+/
%reserve NAME
%import WS
%ignore WS
%recover ";" "}"
"#;

const LINES: &str = r#"
start: statement+
?statement: assign | block
assign: NAME "=" expr _NL
block: "if" NAME ":" _NL _INDENT statement+ _DEDENT
?expr: NUM | "(" NUM ("+" NUM)* ")"
NAME: /[a-z]+/
NUM: /[0-9]+/
_NL: /(\r?\n[\t ]*)+/
%reserve NAME
%indent _NL _INDENT _DEDENT inside "(" ")"
%ignore " "
%recover _NL
"#;

const JSON: &str = r#"
start: value
?value: list | object | NUM | STR
list: "[" [value ("," value)*] "]"
object: "{" [pair ("," pair)*] "}"
pair: STR ":" value
NUM: /[0-9]+/
STR: /"[^"]*"/
%import WS
%ignore WS
%recover "," "]" "}"
"#;

fn config(algorithm: Algorithm) -> ParserConfig {
    ParserConfig::default().algorithm(algorithm)
}

fn parsers(grammar: &str) -> [Parser; 2] {
    [Algorithm::LALR, Algorithm::CLR].map(|algorithm| {
        let parser = Swiftlet::from_str(grammar)
            .unwrap()
            .parser(config(algorithm));
        parser.check().unwrap();
        parser
    })
}

/// Collects the tokens of a tree, and checks that each node is inside of the one above it.
fn tokens(tree: &Ast, found: &mut Vec<(usize, usize)>) {
    match tree {
        Ast::Token(token) => found.push((token.start(), token.end())),
        Ast::Tree(_, children) => {
            for child in children {
                if let (Some(inner), Some(outer)) = (child.span(), tree.span()) {
                    assert!(
                        outer.start <= inner.start && inner.end <= outer.end,
                        "{tree:?}"
                    );
                }
                tokens(child, found);
            }
        }
        _ => {}
    }
}

/// Small numbers that look random, but are the same each time.
struct Random(u64);

impl Random {
    fn below(&mut self, limit: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % limit as u64) as usize
    }
}

fn location(error: &SwiftletError) -> usize {
    match error {
        SwiftletError::Parse(
            ParseError::FailedToParse { location, .. } | ParseError::Unindent { location, .. },
        ) => *location,
        other => panic!("{other}"),
    }
}

/// Checks what holds for every text, and returns how many errors there are.
///
/// `unknown` has the characters that are not always part of a token.
fn check(parsers: &[Parser], text: &str, unknown: &str) -> usize {
    let mut count = 0;
    for parser in parsers {
        let (tree, errors) = parser.parse_all_errors(text, 20).unwrap();
        count = errors.len();
        match parser.parse(text) {
            Ok(expected) => {
                assert!(errors.is_empty(), "{text:?}");
                assert_eq!(tree, expected, "{text:?}");
            }
            Err(error) => {
                // `parse` names the place where its first choice of tokens fails. Other tokens can
                // lead further: `ifa:` is also `if a:`.
                assert!(location(&errors[0]) >= location(&error), "{text:?}");
                if location(&errors[0]) == location(&error) {
                    assert_eq!(errors[0].to_string(), error.to_string(), "{text:?}");
                }
                assert!(errors.len() <= 20);
            }
        }
        let locations: Vec<usize> = errors.iter().map(location).collect();
        assert!(
            locations.is_sorted_by(|a, b| a < b),
            "{text:?}: {locations:?}"
        );

        // Every token is in the tree, once and in the order of the text.
        let mut found = Vec::new();
        tokens(&tree, &mut found);
        assert!(found.is_sorted_by(|a, b| a.1 <= b.0), "{text:?}: {found:?}");
        let mut missing = text.to_string();
        for (start, end) in found.iter().rev() {
            missing.replace_range(start..end, "");
        }
        let is_unknown = |ch: char| !(ch.is_whitespace() || unknown.contains(ch));
        assert!(
            !missing.contains(is_unknown),
            "{text:?}: {missing:?} in {tree:?}"
        );
    }
    count
}

fn random_texts(grammar: &str, words: &[&str], unknown: &str, seed: u64) {
    let parsers = parsers(grammar);
    let mut random = Random(seed);
    let rounds = std::env::var("ROUNDS").map_or(3000, |rounds| rounds.parse().unwrap());
    for _ in 0..rounds {
        let length = random.below(25);
        let text: String = (0..length)
            .map(|_| words[random.below(words.len())])
            .collect();
        check(&parsers, &text, unknown);
    }
}

#[test]
fn random_code() {
    let words = [
        "a", "b ", "1", "=", "=", ";", ";", "+", "(", ")", "{", "}", "if", "for", ",", "?", " ",
        "a=1;", "b = c;",
    ];
    random_texts(CODE, &words, "?", 7);
}

#[test]
fn random_json() {
    let words = [
        "[", "]", "{", "}", ",", ",", ":", "1", "\"a\"", "\"", "?", " ", "[1,2]",
    ];
    random_texts(JSON, &words, "?\"a", 11);
}

#[test]
fn random_lines() {
    let words = [
        "a", "=", "1", "if", ":", "\n", "\n", "\n  ", "\n  ", "\n    ", "(", ")", "+", "?", " ",
        "a=1", "if a:", "\na=1\n", "\n\t",
    ];
    random_texts(LINES, &words, "?", 13);
}

/// One mistake in a text should lead to one error.
#[test]
fn one_mistake_gives_one_error() {
    let parsers = parsers(CODE);
    let text = "a = 1 ; if ( a + 1 ) { b = f ( 1 , c ) ; c = ( 2 + 3 ) ; } d = 4 ; \
for ( i = 0 ; i ; i + 1 ) { e = i ; } g = 5 ;";
    let words: Vec<&str> = text.split(' ').collect();
    assert_eq!(check(&parsers, text, "?"), 0);
    let mut total = 0;
    let mut more = Vec::new();
    for at in 0..words.len() {
        for change in 0..3 {
            let mut words = words.clone();
            match change {
                0 => drop(words.remove(at)),
                1 => words.insert(at, "?"),
                _ => words[at] = ")",
            }
            let text = words.join(" ");
            let count = check(&parsers, &text, "?");
            total += 1;
            if count > 1 {
                more.push((count, text));
            }
        }
    }
    // Without a `{`, for example, the `}` is another error.
    assert!(
        more.len() * 10 < total,
        "{} of {total}: {more:#?}",
        more.len()
    );
}

fn simple(rest: &str) -> String {
    format!(
        "start: statement*\nstatement: NAME \"=\" NUMBER \";\"\nNAME: /[a-z]+/\n\
NUMBER: /[0-9]+/\n%import WS\n%ignore WS\n{rest}"
    )
}

fn names(tree: &Ast) -> Vec<&str> {
    let children = tree.children().unwrap().iter();
    children.filter_map(Ast::tree_name).collect()
}

/// A text in another language does not give thousands of errors. The rest is in the last node.
#[test]
fn errors_are_limited() {
    for parser in parsers(&simple("%recover \";\"")) {
        let text = "a = ; b = 1; ".repeat(50);
        let (tree, errors) = parser.parse_all_errors(&text, 3).unwrap();
        assert_eq!(errors.len(), 3);
        let expected = ["_error", "statement", "_error", "statement", "_error"];
        assert_eq!(names(&tree), expected);
        assert_eq!(tree.span(), Some(0..text.trim_end().len()));
        let (_, errors) = parser.parse_all_errors(&text, 50).unwrap();
        assert_eq!(errors.len(), 50);
        let (_, errors) = parser.parse_all_errors(&text, 0).unwrap();
        assert_eq!(errors.len(), 1);
    }
}

#[test]
fn other_problems_are_still_errors() {
    let load = |grammar: &str, config| Swiftlet::from_str(grammar).unwrap().parser(config);
    let message =
        |parser: Parser, text: &str| parser.parse_all_errors(text, 9).unwrap_err().to_string();

    let parser = load(&simple(""), ParserConfig::default());
    let expected = "Failed to parse grammar: Finding all syntax errors needs the algorithm CLR or \
LALR, but this parser uses Earley.";
    assert_eq!(message(parser, "a = 1;"), expected);

    let lalr = config(Algorithm::LALR);
    let parser = load(&simple(""), lalr.clone().start("nope".to_string()));
    assert!(message(parser, "a = 1;").contains("nope"));

    let parser = load(
        &simple("%recover \";\""),
        lalr.clone().max_memory(Some(2000)),
    );
    assert!(message(parser, &"a = ; ".repeat(100)).contains("2000 bytes"));

    // The text has an error and then runs into a conflict.
    let grammar = "start: (x \";\")+\nx: \"a\" x | x \"b\" | \"c\"\n%recover \";\"";
    let parser = load(grammar, lalr);
    assert!(message(parser, "a;acb;").contains("conflict"));
}

/// Tokens that are only right because of what follows do not become errors once there is another
/// error in the text.
#[test]
fn right_parts_stay_right() {
    let grammar = "start: (pair \";\")+\npair: A B | AB C\nA: \"a\"\nAB.2: \"ab\"\nB: \"b\"\nC: \"c\"\n\
%recover \";\"";
    for parser in parsers(grammar) {
        assert!(parser.parse("ab;").is_ok());
        let (_, errors) = parser.parse_all_errors("ab;x;ab;abc;c;", 9).unwrap();
        let locations: Vec<_> = errors.iter().map(location).collect();
        assert_eq!(locations, [3, 12]);
    }
}

#[test]
fn start_rules_without_a_node_of_their_own() {
    let load = |start: &str, text: &str| {
        let grammar = format!("{start}: x\nx: \"(\" y \")\"\ny: \"a\"\n%recover \")\"");
        let start = start.trim_start_matches('?').to_string();
        let parser = Swiftlet::from_str(&grammar).unwrap();
        let parser = parser.parser(config(Algorithm::LALR).start(start));
        let (tree, errors) = parser.parse_all_errors(text, 9).unwrap();
        assert_eq!(errors.len(), 1);
        tree
    };
    for start in ["start", "?start", "_start"] {
        let tree = load(start, "");
        assert_eq!(names(&tree), ["_error"], "{start}");
        let tree = load(start, "(a)a)");
        assert_eq!(names(&tree), ["x", "_error"], "{start}");
        assert_eq!(tree.span(), Some(0..5), "{start}");
    }
    let tree = load("?start", "(b)");
    assert_eq!(tree.tree_name(), Some("x"));
    assert_eq!(names(&tree), ["_error"]);
}

/// Neither a long text nor deep nesting makes this take much longer than usual.
#[test]
fn large_texts_end_soon() {
    let start = std::time::Instant::now();
    let parsers = parsers(CODE);
    let texts = [
        "a = ; b = 1; ".repeat(20_000),
        "{".repeat(50_000),
        "a = (".repeat(20_000),
        format!("{}?{}", "(".repeat(20_000), ")".repeat(20_000)),
        "}".repeat(50_000),
        "? ".repeat(50_000),
        format!("a = {}; b = ;", "f(".repeat(20_000)),
        format!("{} a = ; {}", "{".repeat(20_000), "}".repeat(20_000)),
    ];
    for text in &texts {
        let (tree, errors) = parsers[0].parse_all_errors(text, 100).unwrap();
        assert!(!errors.is_empty());
        tree.drop_deep();
    }
    println!("{:?}", start.elapsed());
}
