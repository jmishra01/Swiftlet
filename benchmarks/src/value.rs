//! The result that every parser has to produce.

/// A JSON value. Strings are the raw text between the quotes: no parser resolves escapes.
#[derive(Clone, Debug, PartialEq)]
pub enum Value<S> {
    Null,
    Bool(bool),
    Num(f64),
    Str(S),
    Arr(Vec<Value<S>>),
    Obj(Vec<(S, Value<S>)>),
}

/// A value that borrows its strings from the text.
pub type Borrowed = Value<&'static str>;
/// A value from a crate whose tokens own their text.
pub type Owned = Value<String>;

impl<S: AsRef<str>> Value<S> {
    pub fn to_owned_value(&self) -> Owned {
        match self {
            Value::Null => Value::Null,
            Value::Bool(value) => Value::Bool(*value),
            Value::Num(value) => Value::Num(*value),
            Value::Str(text) => Value::Str(text.as_ref().to_string()),
            Value::Arr(items) => Value::Arr(items.iter().map(Value::to_owned_value).collect()),
            Value::Obj(pairs) => Value::Obj(
                pairs
                    .iter()
                    .map(|(key, value)| (key.as_ref().to_string(), value.to_owned_value()))
                    .collect(),
            ),
        }
    }
}

/// Removes the quotes around a string token.
pub fn unquote(token: &str) -> &str {
    &token[1..token.len() - 1]
}

/// Converts a token that is a value by itself.
pub fn scalar<'a, S: From<&'a str>>(token: &'a str) -> Value<S> {
    match token.as_bytes()[0] {
        b'"' => Value::Str(unquote(token).into()),
        b't' => Value::Bool(true),
        b'f' => Value::Bool(false),
        b'n' => Value::Null,
        _ => Value::Num(token.parse().unwrap()),
    }
}
