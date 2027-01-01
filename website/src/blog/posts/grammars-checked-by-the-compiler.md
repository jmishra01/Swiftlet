---
title: Grammars that the Rust compiler checks
description: The grammar! macro finds mistakes in a grammar while your program compiles, gives every rule a typed method, and makes parsing faster. With complete programs.
date: 2026-12-24
---
A grammar in a string has a weakness: nobody looks at it until the program runs. A misspelled rule is an error at
startup, or in a test if you have one. The names of rules appear again in the code that reads the tree, and nothing tells
you if the two no longer fit together.

In Rust, the `grammar!` macro moves all of this into the compiler. It is in a crate of its own:

```bash
cargo add swiftlet swiftlet-macros
```

## Check the grammar

Give the macro a name, options and a grammar. It creates a type with that name:

```rust
use swiftlet_macros::grammar;

grammar! {
    /// Settings such as `name = "value";`.
    pub Settings, algorithm = LALR, r#"
        start: pair*
        pair: NAME "=" value ";"
        ?value: STRING | NUMBER | NAME
        NAME: /[a-z_]+/
        STRING: /"[^"]*"/
        NUMBER: /\d+/
        %import WS
        %ignore WS
    "#
}

fn main() {
    // The grammar is known to be valid, so there is no error to handle here.
    let parser = Settings::parser();

    for text in [r#"host = "localhost"; port = 8080;"#, "port = ;"] {
        match parser.parse(text) {
            Ok(tree) => tree.pretty_print(),
            Err(error) => println!("{error}"),
        }
    }
}
```

There is no error to handle for the grammar itself. This is the output, first a tree and then an error in the text:

```output
start
 pair
  host
  =
  "localhost"
  ;
 pair
  port
  =
  8080
  ;
Failed to parse at position 7 (line 1, column 8): unexpected ";". Expected NAME, NUMBER or STRING.
port = ;
       ^
```

If you write `valeu` instead of `value` in the rule `pair`, the program does not compile:

```output
error: Rule 'valeu' is used, but production rules are not defined.
```

With CLR or LALR, conflicts are compiler errors as well. This grammar does not say whether `1 + 2 + 3` starts with
`1 + 2` or ends with `2 + 3`:

```rust
grammar! {
    pub Calc, algorithm = LALR, r#"
        start: expr
        ?expr: expr "+" expr -> add | INT
        %import INT
    "#
}
```

```output
error: the grammar has a conflict: reduce by `add -> expr "+" expr` or shift before "+"
```

[Operator precedence without the ladder of rules](/blog/operator-precedence/) shows how to settle it. Earley, the
default, accepts any grammar and has no conflicts to report.

## Skip the tree

Often a tree is only a step on the way to your own values. `parse_with` leaves it out: it calls your code for every token
and every rule, and passes on what you return. It works with every parser, with or without the macro, through the trait
`Actions`. Its method `rule` gets the name of the rule as a string:

```rust
fn rule(&mut self, rule: &str, children: Children<f64>) -> Result<f64, CalcError> {
    let values: Vec<f64> = children.collect();
    match (rule, values.as_slice()) {
        ("add", [a, b]) => Ok(a + b),
        ("sub", [a, b]) => Ok(a - b),
        // and so on
```

The [whole program](https://github.com/jmishra01/Swiftlet/blob/main/crates/swiftlet/examples/parse_with_actions.rs) is in
the repository. If you want to stay with strings, `parser.node_names()` lists the names that can occur, so that a test
can [check that you handle them all](https://github.com/jmishra01/Swiftlet/blob/main/crates/swiftlet/examples/node_names.rs).

## A method for every rule

With the macro, you do not need strings. The option `actions` generates a trait with a method for every rule and alias:

```rust
use swiftlet::actions::{Children, Lexeme};
use swiftlet::error::SwiftletError;
use swiftlet_macros::grammar;

grammar! {
    Calc, algorithm = LALR, keep_all_tokens = false, actions = CalcActions, r#"
        start: sum
        ?sum: sum "+" product -> add | sum "-" product -> sub | product
        ?product: product "*" atom -> mul | product "/" atom -> div | atom
        ?atom: NUMBER | "(" sum ")"
        NUMBER: /\d+(\.\d+)?/
        %import WS
        %ignore WS
    "#
}

#[derive(Debug)]
enum CalcError {
    DivisionByZero,
    Syntax(SwiftletError),
}

// Errors of the parser itself have to fit into the error type too.
impl From<SwiftletError> for CalcError {
    fn from(error: SwiftletError) -> Self {
        Self::Syntax(error)
    }
}

struct Calculator;

/// Returns the values on both sides of an operator.
fn operands(mut children: Children<f64>) -> (f64, f64) {
    match (children.next(), children.next()) {
        (Some(left), Some(right)) => (left, right),
        _ => unreachable!("operators have two sides"),
    }
}

impl<'t> CalcActions<'t> for Calculator {
    type Value = f64;
    type Error = CalcError;

    fn token(&mut self, _terminal: &str, token: Lexeme<'t>) -> Result<f64, CalcError> {
        Ok(token.text().parse().expect("NUMBER only matches numbers"))
    }

    fn start(&mut self, mut children: Children<f64>) -> Result<f64, CalcError> {
        Ok(children.next().expect("start has one child"))
    }

    fn add(&mut self, children: Children<f64>) -> Result<f64, CalcError> {
        let (left, right) = operands(children);
        Ok(left + right)
    }

    fn sub(&mut self, children: Children<f64>) -> Result<f64, CalcError> {
        let (left, right) = operands(children);
        Ok(left - right)
    }

    fn mul(&mut self, children: Children<f64>) -> Result<f64, CalcError> {
        let (left, right) = operands(children);
        Ok(left * right)
    }

    fn div(&mut self, children: Children<f64>) -> Result<f64, CalcError> {
        match operands(children) {
            (_, 0.0) => Err(CalcError::DivisionByZero),
            (left, right) => Ok(left / right),
        }
    }
}

fn main() {
    for text in ["1 + 2 * 3", "(1 + 2) * 3", "1 / 0", "1 +"] {
        match Calc::parse_with(text, &mut Calculator) {
            Ok(value) => println!("{text} = {value}"),
            Err(CalcError::DivisionByZero) => println!("{text}: division by zero"),
            Err(CalcError::Syntax(error)) => println!("{text}: {error}"),
        }
    }
}
```

```output
1 + 2 * 3 = 7
(1 + 2) * 3 = 9
1 / 0: division by zero
1 +: Failed to parse at position 3 (line 1, column 4): unexpected end of the text. Expected "(" or NUMBER.
1 +
   ^
```

`sum`, `product` and `atom` have no method. They start with `?` and always have a single child, which takes their place.

Now rename `mul` to `times` in the grammar, and forget the code. The compiler does not:

```output
error[E0407]: method `mul` is not a member of trait `CalcActions`
error[E0046]: not all trait items implemented, missing: `times`
```

## Faster, too

If the compiler reads the grammar anyway, it can do more of the work. With CLR and LALR, the macro puts two things into
your program:

- **The tables.** The parser does not load the grammar when the program starts.
- **The lexer.** Rust code finds the tokens, instead of regexes.

Neither changes a result. These are times for JSON with LALR and `keep_all_tokens = false` on an Apple M1 Pro:

| | At runtime | With `grammar!` |
|---|--:|--:|
| Create the parser | 10 ms | 0.06 ms |
| Parse 1 MB into a tree | 13.9 ms | 10.4 ms |
| Parse 1 MB into your own values | 11.8 ms | 7.9 ms |

If you keep all tokens, which is the default, more of the time goes into the tree, and the gain is smaller. Some terminals
still need a regex, such as those with look-around. With Earley, the macro does not write a lexer, so parsing is about as
fast as without it. From version 0.12.0 on, the finished parser is in the program with Earley too.

To measure it on your computer, run this
[example](https://github.com/jmishra01/Swiftlet/blob/main/crates/swiftlet-macros/examples/compiled_parser.rs) in the
repository:

```bash
cargo run --release -p swiftlet-macros --example compiled_parser
```

## When to use it

| Your situation | Use |
|---|---|
| The grammar is part of your Rust program | `grammar!` |
| You want your own values, not a tree | `grammar!` with `actions` |
| The grammar comes from a file or a user | `Swiftlet::from_str` |
| You are still trying things out | the [playground](/playground/) |

If you do not know which algorithm to pick, read [Earley, CLR or LALR?](/blog/earley-clr-or-lalr/) first.
