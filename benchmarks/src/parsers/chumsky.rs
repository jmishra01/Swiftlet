use crate::value::{Borrowed, Value};
use chumsky::prelude::*;

type Extra = extra::Err<Simple<'static, char>>;

pub fn new() -> impl Parser<'static, &'static str, Borrowed, Extra> {
    recursive(|value| {
        let space = one_of(" \t\r\n").repeated();
        let digits = one_of('0'..='9').repeated().at_least(1);
        let exponent = one_of("eE")
            .then(one_of("+-").or_not())
            .then(digits.clone());
        let number = just('-')
            .or_not()
            .then(digits.clone())
            .then(just('.').then(digits).or_not())
            .then(exponent.or_not())
            .to_slice()
            .map(|text: &str| text.parse().unwrap());
        let string = none_of("\"\\")
            .ignored()
            .or(just('\\').then(any()).ignored())
            .repeated()
            .to_slice()
            .delimited_by(just('"'), just('"'));
        let array = value
            .clone()
            .separated_by(just(','))
            .collect()
            .delimited_by(just('['), space.then(just(']')));
        let object = string
            .padded_by(space)
            .then_ignore(just(':'))
            .then(value)
            .separated_by(just(','))
            .collect()
            .delimited_by(just('{'), space.then(just('}')));
        choice((
            just("null").to(Value::Null),
            just("true").to(Value::Bool(true)),
            just("false").to(Value::Bool(false)),
            number.map(Value::Num),
            string.map(Value::Str),
            array.map(Value::Arr),
            object.map(Value::Obj),
        ))
        .padded_by(space)
    })
}
