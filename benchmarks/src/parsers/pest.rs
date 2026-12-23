use crate::value::{Borrowed, Value, scalar, unquote};
use pest::{Parser, iterators::Pair};

#[derive(pest_derive::Parser)]
#[grammar = "grammars/json.pest"]
struct JsonParser;

pub fn parse(text: &'static str) -> Borrowed {
    let mut pairs = JsonParser::parse(Rule::file, text).unwrap();
    convert(pairs.next().unwrap())
}

fn convert(pair: Pair<'static, Rule>) -> Borrowed {
    match pair.as_rule() {
        Rule::object => Value::Obj(
            pair.into_inner()
                .map(|member| {
                    let mut parts = member.into_inner();
                    let key = unquote(parts.next().unwrap().as_str());
                    (key, convert(parts.next().unwrap()))
                })
                .collect(),
        ),
        Rule::array => Value::Arr(pair.into_inner().map(convert).collect()),
        _ => scalar(pair.as_str()),
    }
}
