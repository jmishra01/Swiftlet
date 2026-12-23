//! Compares Swiftlet with other Rust parsing libraries on JSON.
//!
//! Every parser turns the text into the same `Json` value, which is checked before anything is
//! timed. Run it with `cargo run --release` in this folder.

use chumsky::prelude::*;
use pest::Parser as _;
use std::fmt::Write;
use std::hint::black_box;
use std::time::{Duration, Instant};
use swiftlet::grammar::Algorithm;
use swiftlet::{ParserConfig, Swiftlet, ast::Ast};

/// Strings and numbers stay as they are written in the text.
#[derive(Clone, Debug, PartialEq)]
pub enum Json<'a> {
    Null,
    Bool(bool),
    Number(&'a str),
    Text(&'a str),
    Array(Vec<Json<'a>>),
    Object(Vec<(&'a str, Json<'a>)>),
}

// ---------------------------------------------------------------------------
// Swiftlet
// ---------------------------------------------------------------------------

/// The same grammar as in benchmarks/python/compare_lark.py.
const GRAMMAR: &str = r#"
start: value
value: object | array | STRING | NUMBER
    | "true" -> true
    | "false" -> false
    | "null" -> null
object: "{" pair ("," pair)* "}" | "{" "}"
array: "[" value ("," value)* "]" | "[" "]"
pair: STRING ":" value
STRING: /"(?:[^"\\]|\\.)*"/
NUMBER: /-?[0-9]+(?:\.[0-9]+)?(?:[eE][+-]?[0-9]+)?/
WS: /[ \t\r\n]+/
%ignore WS
"#;

fn swiftlet_parser(algorithm: Algorithm) -> swiftlet::Parser {
    let config = ParserConfig {
        algorithm,
        ..Default::default()
    };
    Swiftlet::from_str(GRAMMAR)
        .expect("the grammar is valid")
        .parser(config)
}

fn word<'a>(text: &'a str, node: &Ast) -> &'a str {
    match node {
        Ast::Token(token) => &text[token.start()..token.end()],
        Ast::Tree(name, _) => panic!("expected a token, found {name}"),
    }
}

fn from_swiftlet<'a>(text: &'a str, node: &Ast) -> Json<'a> {
    let Ast::Tree(name, children) = node else {
        let word = word(text, node);
        return if word.starts_with('"') {
            Json::Text(word)
        } else {
            Json::Number(word)
        };
    };
    // Every second child is a comma, a colon or a bracket.
    let items = children
        .iter()
        .skip(1)
        .step_by(2)
        .filter(|item| matches!(item, Ast::Tree(..)));
    match name.as_str() {
        "start" | "value" => from_swiftlet(text, &children[0]),
        "true" => Json::Bool(true),
        "false" => Json::Bool(false),
        "null" => Json::Null,
        "array" => Json::Array(items.map(|item| from_swiftlet(text, item)).collect()),
        "object" => Json::Object(
            items
                .map(|item| match item {
                    Ast::Tree(_, pair) => (word(text, &pair[0]), from_swiftlet(text, &pair[2])),
                    Ast::Token(_) => unreachable!("tokens are filtered out"),
                })
                .collect(),
        ),
        _ => panic!("unexpected tree: {name}"),
    }
}

// ---------------------------------------------------------------------------
// pest
// ---------------------------------------------------------------------------

#[derive(pest_derive::Parser)]
#[grammar = "json.pest"]
struct PestJson;

fn from_pest(pair: pest::iterators::Pair<'_, Rule>) -> Json<'_> {
    match pair.as_rule() {
        Rule::null => Json::Null,
        Rule::true_ => Json::Bool(true),
        Rule::false_ => Json::Bool(false),
        Rule::number => Json::Number(pair.as_str()),
        Rule::string => Json::Text(pair.as_str()),
        Rule::array => Json::Array(pair.into_inner().map(from_pest).collect()),
        Rule::object => Json::Object(
            pair.into_inner()
                .map(|pair| {
                    let mut parts = pair.into_inner();
                    let key = parts.next().expect("a pair has a key").as_str();
                    (key, from_pest(parts.next().expect("a pair has a value")))
                })
                .collect(),
        ),
        rule => panic!("unexpected rule: {rule:?}"),
    }
}

fn pest_parse(text: &str) -> Json<'_> {
    let mut pairs = PestJson::parse(Rule::start, text).expect("pest failed");
    from_pest(pairs.next().expect("there is a value"))
}

// ---------------------------------------------------------------------------
// LALRPOP
// ---------------------------------------------------------------------------

lalrpop_util::lalrpop_mod!(json);

// ---------------------------------------------------------------------------
// chumsky
// ---------------------------------------------------------------------------

fn chumsky_parser<'a>() -> impl chumsky::Parser<'a, &'a str, Json<'a>> {
    recursive(|value| {
        let digits = one_of('0'..='9').repeated().at_least(1);
        let number = just('-')
            .or_not()
            .then(digits.clone())
            .then(just('.').then(digits.clone()).or_not())
            .then(
                one_of("eE")
                    .then(one_of("+-").or_not())
                    .then(digits)
                    .or_not(),
            )
            .to_slice();
        let text = none_of("\\\"")
            .ignored()
            .or(just('\\').then(any()).ignored())
            .repeated()
            .delimited_by(just('"'), just('"'))
            .to_slice();
        let pair = text.padded().then_ignore(just(':')).then(value.clone());
        let object = pair
            .separated_by(just(','))
            .collect()
            .padded()
            .delimited_by(just('{'), just('}'));
        let array = value
            .separated_by(just(','))
            .collect()
            .padded()
            .delimited_by(just('['), just(']'));
        choice((
            just("null").to(Json::Null),
            just("true").to(Json::Bool(true)),
            just("false").to(Json::Bool(false)),
            number.map(Json::Number),
            text.map(Json::Text),
            array.map(Json::Array),
            object.map(Json::Object),
        ))
        .padded()
    })
}

// ---------------------------------------------------------------------------
// Benchmark
// ---------------------------------------------------------------------------

/// Builds a list of records of about `size` characters. It is the same on every run.
fn json_text(size: usize) -> String {
    let mut text = String::from("[");
    let mut id = 0;
    while text.len() < size {
        if id > 0 {
            text.push_str(", ");
        }
        let (score, active, zip) = (id * 37 % 1000, id % 3 == 0, 10_000 + id * 7919 % 89_999);
        write!(
            text,
            r#"{{"id": {id}, "name": "user {score}", "score": -{score}.25, "active": {active}, "manager": null, "tags": ["tag{id}", "tag{score}"], "address": {{"city": "Pune", "zip": "{zip}"}}}}"#
        )
        .expect("writing to a string works");
        id += 1;
    }
    text.push(']');
    text
}

/// Returns the median time of a call.
fn measure<T>(mut function: impl FnMut() -> T) -> Duration {
    let warm_up = Instant::now();
    while warm_up.elapsed() < Duration::from_millis(300) {
        black_box(function());
    }
    let start = Instant::now();
    black_box(function());
    let calls = (Duration::from_millis(5).as_nanos() / start.elapsed().as_nanos().max(1)).max(1);
    let mut samples = Vec::new();
    let end = Instant::now() + Duration::from_secs(2);
    while Instant::now() < end {
        let start = Instant::now();
        for _ in 0..calls {
            black_box(function());
        }
        samples.push(start.elapsed() / calls as u32);
    }
    samples.sort();
    samples[samples.len() / 2]
}

fn main() {
    let text = json_text(25_000);
    let text = text.as_str();

    let lalr = swiftlet_parser(Algorithm::LALR);
    let earley = swiftlet_parser(Algorithm::Earley);
    let lalrpop = json::ValueParser::new();
    let chumsky = chumsky_parser();

    let run_swiftlet = |parser: &swiftlet::Parser| {
        from_swiftlet(text, &parser.parse(text).expect("swiftlet failed"))
    };
    let run_lalrpop = || lalrpop.parse(text).expect("lalrpop failed");
    let run_chumsky = || chumsky.parse(text).into_result().expect("chumsky failed");

    let expected = run_swiftlet(&lalr);
    assert!(matches!(&expected, Json::Array(items) if items.len() > 100));
    assert_eq!(expected, run_swiftlet(&earley));
    assert_eq!(expected, pest_parse(text));
    assert_eq!(expected, run_lalrpop());
    assert_eq!(expected, run_chumsky());

    let rows = [
        ("chumsky", "Rust code", measure(run_chumsky)),
        ("pest", "while compiling", measure(|| pest_parse(text))),
        ("LALRPOP", "while compiling", measure(run_lalrpop)),
        (
            "Swiftlet, LALR",
            "while running",
            measure(|| run_swiftlet(&lalr)),
        ),
        (
            "Swiftlet, Earley",
            "while running",
            measure(|| run_swiftlet(&earley)),
        ),
    ];
    let fastest = rows.iter().map(|row| row.2).min().expect("there are rows");
    println!("JSON, {} characters\n", text.len());
    println!("| Library | Grammar is read | Time (ms) | Compared with the fastest |");
    println!("|---|---|--:|--:|");
    for (name, grammar, time) in rows {
        println!(
            "| {name} | {grammar} | {:.3} | {:.1}x |",
            time.as_secs_f64() * 1000.0,
            time.as_secs_f64() / fastest.as_secs_f64()
        );
    }
}
