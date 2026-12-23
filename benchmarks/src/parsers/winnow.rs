use crate::value::{Borrowed, Value};
use winnow::ascii::digit1;
use winnow::combinator::{alt, delimited, dispatch, opt, peek, repeat, separated, separated_pair};
use winnow::prelude::*;
use winnow::token::{any, one_of, take_while};

pub fn parse(text: &'static str) -> Borrowed {
    delimited(space, value, space).parse(text).unwrap()
}

fn space<'a>(input: &mut &'a str) -> ModalResult<&'a str> {
    take_while(0.., [' ', '\t', '\r', '\n']).parse_next(input)
}

fn string<'a>(input: &mut &'a str) -> ModalResult<&'a str> {
    let plain = take_while(1.., |ch| ch != '"' && ch != '\\').void();
    let text = repeat::<_, _, (), _, _>(0.., alt((plain, ('\\', any).void()))).take();
    delimited('"', text, '"').parse_next(input)
}

fn number(input: &mut &str) -> ModalResult<f64> {
    let exponent = (one_of(['e', 'E']), opt(one_of(['+', '-'])), digit1);
    (opt('-'), digit1, opt(('.', digit1)), opt(exponent))
        .take()
        .map(|text: &str| text.parse().unwrap())
        .parse_next(input)
}

fn value<'a>(input: &mut &'a str) -> ModalResult<Value<&'a str>> {
    let comma = (space, ',', space);
    dispatch! {peek(any);
        '{' => {
            let pair = separated_pair(string, (space, ':', space), value);
            delimited(('{', space), separated(0.., pair, comma), (space, '}')).map(Value::Obj)
        },
        '[' => {
            delimited(('[', space), separated(0.., value, comma), (space, ']')).map(Value::Arr)
        },
        '"' => string.map(Value::Str),
        't' => "true".value(Value::Bool(true)),
        'f' => "false".value(Value::Bool(false)),
        'n' => "null".value(Value::Null),
        _ => number.map(Value::Num),
    }
    .parse_next(input)
}
