use crate::value::{Borrowed, Value};
use nom::branch::alt;
use nom::bytes::complete::{tag, take_while, take_while1};
use nom::character::complete::{anychar, char, digit1, one_of};
use nom::combinator::{all_consuming, map, opt, recognize, value as constant};
use nom::multi::{many0_count, separated_list0};
use nom::sequence::{delimited, separated_pair};
use nom::{IResult, Parser};

pub fn parse(text: &'static str) -> Borrowed {
    all_consuming(delimited(space, value, space))
        .parse(text)
        .unwrap()
        .1
}

fn space(input: &str) -> IResult<&str, &str> {
    take_while(|ch| matches!(ch, ' ' | '\t' | '\r' | '\n')).parse(input)
}

fn string(input: &str) -> IResult<&str, &str> {
    let plain = take_while1(|ch| ch != '"' && ch != '\\');
    let text = recognize(many0_count(alt((plain, recognize((char('\\'), anychar))))));
    delimited(char('"'), text, char('"')).parse(input)
}

fn number(input: &str) -> IResult<&str, f64> {
    let exponent = (one_of("eE"), opt(one_of("+-")), digit1);
    let text = recognize((
        opt(char('-')),
        digit1,
        opt((char('.'), digit1)),
        opt(exponent),
    ));
    map(text, |text: &str| text.parse().unwrap()).parse(input)
}

fn value(input: &str) -> IResult<&str, Value<&str>> {
    let pair = separated_pair(string, (space, char(':'), space), value);
    let pairs = separated_list0((space, char(','), space), pair);
    let items = separated_list0((space, char(','), space), value);
    alt((
        map(
            delimited((char('{'), space), pairs, (space, char('}'))),
            Value::Obj,
        ),
        map(
            delimited((char('['), space), items, (space, char(']'))),
            Value::Arr,
        ),
        map(string, Value::Str),
        map(number, Value::Num),
        constant(Value::Bool(true), tag("true")),
        constant(Value::Bool(false), tag("false")),
        constant(Value::Null, tag("null")),
    ))
    .parse(input)
}
