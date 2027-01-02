use crate::value::{Borrowed, Value, scalar, unquote};
use swiftlet::ast::Ast;
use swiftlet::grammar::Algorithm;
use swiftlet::{Parser, ParserConfig, Swiftlet};

const GRAMMAR: &str = r#"
start: value
?value: object | array | STRING | NUMBER | "true" | "false" | "null"
object: "{" [pair ("," pair)*] "}"
pair: STRING ":" value
array: "[" [value ("," value)*] "]"
STRING: /"([^"\\]|\\.)*"/
NUMBER: /-?\d+(\.\d+)?([eE][+-]?\d+)?/
WS: /[ \t\r\n]+/
%ignore WS
"#;

pub fn new(algorithm: Algorithm) -> Parser {
    Swiftlet::from_str(GRAMMAR).unwrap().parser(ParserConfig::default().algorithm(algorithm))
}

pub fn parse(parser: &Parser, text: &'static str) -> Borrowed {
    convert(&parser.parse(text).unwrap(), text)
}

fn convert(ast: &Ast, text: &'static str) -> Borrowed {
    let (name, children) = match ast {
        Ast::Token(token) => return scalar(&text[token.start()..token.end()]),
        Ast::Tree(name, children) => (name.as_str(), children),
        Ast::Missing => unreachable!("only with `maybe_placeholders`"),
    };
    let items = children.iter().filter(|child| !is_punctuation(child));
    match name {
        "array" => Value::Arr(items.map(|item| convert(item, text)).collect()),
        "object" => Value::Obj(items.map(|pair| convert_pair(pair, text)).collect()),
        _ => convert(&children[0], text),
    }
}

fn convert_pair(pair: &Ast, text: &'static str) -> (&'static str, Borrowed) {
    let children = pair.children().unwrap();
    let key = children[0].as_token().unwrap();
    let value = children.last().unwrap();
    (unquote(&text[key.start()..key.end()]), convert(value, text))
}

fn is_punctuation(ast: &Ast) -> bool {
    ast.as_token()
        .is_some_and(|token| matches!(token.word(), "{" | "}" | "[" | "]" | "," | ":"))
}
