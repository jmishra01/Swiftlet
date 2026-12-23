use crate::value::Value;

peg::parser! {
    pub grammar json() for str {
        rule _() = quiet!{[' ' | '\t' | '\r' | '\n']*}

        rule string() -> &'input str
            = "\"" text:$(([^ '"' | '\\'] / "\\" [_])*) "\"" { text }

        rule number() -> f64
            = text:$("-"? ['0'..='9']+ ("." ['0'..='9']+)? (['e' | 'E'] ['+' | '-']? ['0'..='9']+)?)
            {? text.parse().or(Err("number")) }

        rule pair() -> (&'input str, Value<&'input str>)
            = key:string() _ ":" _ value:value() { (key, value) }

        rule value() -> Value<&'input str>
            = "{" _ pairs:(pair() ** (_ "," _)) _ "}" { Value::Obj(pairs) }
            / "[" _ items:(value() ** (_ "," _)) _ "]" { Value::Arr(items) }
            / text:string() { Value::Str(text) }
            / number:number() { Value::Num(number) }
            / "true" { Value::Bool(true) }
            / "false" { Value::Bool(false) }
            / "null" { Value::Null }

        pub rule file() -> Value<&'input str> = _ value:value() _ { value }
    }
}
