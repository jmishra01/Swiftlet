---
title: The shipping fee that changed every week
description: Move rules that change often out of your Rust program and into a small language of your own, with variables, if and while.
date: 2027-01-01
---
You maintain a shop, and its shipping fee is a few lines of Rust. Parcels cost 5. Then orders from 100 on ship for free.
Then heavy parcels cost more. Each change is small, but each one needs you, a build and a release.

So you move the numbers into a config file. That works until the next request: 2 more for every 5 kg above 10 kg. That is
not a number, it is a rule. What your colleagues want to write looks more like this:

```
fee = 5
if total >= 100 {
    fee = 0
} else {
    # 2 more for every 5 kg above 10 kg
    extra = weight - 10
    while extra > 0 {
        fee = fee + 2
        extra = extra - 5
    }
}
```

Calling `split()` on that leads nowhere: blocks contain other blocks, and `a - b * c` has an order of its own. This text
is a small program, so it needs a small language. With [Swiftlet](https://crates.io/crates/swiftlet), that takes a
grammar and about 100 lines of Rust.

## What the language looks like

The rules above only use three kinds of statements: set a variable, `if` and `while`. The grammar names them:

```example lalr
start: statement*
?statement: NAME "=" expr -> set
          | "if" condition block ["else" block] -> if
          | "while" condition block -> while
block: "{" statement* "}"
condition: expr COMPARE expr
?expr: expr "+" expr -> add
     | expr "-" expr -> sub
     | expr "*" expr -> mul
     | expr "/" expr -> div
     | "(" expr ")"
     | NUMBER
     | NAME

%left "+" "-"
%left "*" "/"

COMPARE: "<=" | "<" | ">=" | ">" | "=="
NAME: /[a-z_]+/
NUMBER: /\d+(\.\d+)?/
%import (WS, SH_COMMENT)
%ignore WS
%ignore SH_COMMENT
---
fee = 5
if total >= 100 {
    fee = 0
} else {
    # 2 more for every 5 kg above 10 kg
    extra = weight - 10
    while extra > 0 {
        fee = fee + 2
        extra = extra - 5
    }
}
```

Most of it reads like the language itself. Some parts need a word:

- **A block has statements, and statements have blocks.** This is how an `if` fits into a `while`, as deep as you like.
- **`%left` settles the order of operators.** The later line binds tighter, so `*` comes before `+`.
  [Operator precedence without the ladder of rules](/blog/operator-precedence/) explains it in detail.
- **`->` names a node.** `a + b` becomes a node `add`, so the Rust code does not have to look at the sign.
- **`"<="` comes before `"<"`.** A terminal takes the first alternative that fits. The other way round, `<=` would be read
  as `<`, and the `=` would be an error.
- **There is no `;`.** A statement ends where the next one starts, and the grammar leaves no doubt where that is.

The tree above has all tokens. Our program will set `keep_all_tokens` to false, which leaves out the brackets and
keywords.

## Run it

Swiftlet can also calculate while it parses, and for a calculator that is the best way. Here it is not: the body of a
`while` runs many times, and one branch of an `if` does not run at all. So we keep the tree and walk through it.

The program needs the variables, and a count of how often loops have repeated. More on that below.

```rust
type Variables = HashMap<String, f64>;

/// How often loops may repeat in one run.
const MAX_REPEATS: usize = 10_000;

struct Interpreter {
    variables: Variables,
    repeats: usize,
}
```

Two helpers read a word from the tree and tell where a problem is:

```rust
/// Returns the text of a token.
fn word(token: &Ast) -> &str {
    token.as_token().expect("names and signs are tokens").word()
}

/// Puts the line where `tree` starts in front of a message.
fn error_at(tree: &Ast, message: &str) -> String {
    let line = tree.tokens().next().map_or(0, |token| token.line());
    // The first line is 0.
    format!("line {}: {message}", line + 1)
}
```

An expression is a number, a name, or an operator with two sides. The sides are expressions too, so the function calls
itself:

```rust
    /// Returns the value of an expression.
    fn value(&self, expr: &Ast) -> Result<f64, String> {
        let (name, children) = match expr {
            Ast::Token(token) if token.terminal() == "NUMBER" => {
                return Ok(token.word().parse().expect("NUMBER only matches numbers"));
            }
            Ast::Token(token) => {
                let value = self.variables.get(token.word()).copied();
                let message = format!("`{}` has no value", token.word());
                return value.ok_or_else(|| error_at(expr, &message));
            }
            Ast::Tree(name, children) => (name.as_str(), children),
            _ => unreachable!("only with `maybe_placeholders`"),
        };
        let (left, right) = (self.value(&children[0])?, self.value(&children[1])?);
        match name {
            "add" => Ok(left + right),
            "sub" => Ok(left - right),
            "mul" => Ok(left * right),
            "div" if right == 0.0 => Err(error_at(expr, "division by zero")),
            "div" => Ok(left / right),
            _ => unreachable!("the grammar has no operator `{name}`"),
        }
    }
```

A condition compares two expressions. Its tree has three children: the left side, the sign and the right side.

```rust
    /// Returns whether a condition is true.
    fn holds(&self, condition: &Ast) -> Result<bool, String> {
        let children = condition.children().expect("a condition is a tree");
        let (left, right) = (self.value(&children[0])?, self.value(&children[2])?);
        Ok(match word(&children[1]) {
            "<" => left < right,
            "<=" => left <= right,
            ">" => left > right,
            ">=" => left >= right,
            _ => left == right,
        })
    }
```

Statements return nothing. They change the variables, or decide which other statements run:

```rust
    /// Runs a statement, or all statements of a block.
    fn run(&mut self, tree: &Ast) -> Result<(), String> {
        let (name, children) = tree.as_tree().expect("statements are trees");
        match name {
            "start" | "block" => {
                for statement in children {
                    self.run(statement)?;
                }
            }
            "set" => {
                let value = self.value(&children[1])?;
                self.variables.insert(word(&children[0]).into(), value);
            }
            "if" => {
                if self.holds(&children[0])? {
                    self.run(&children[1])?;
                } else if let Some(other) = children.get(2) {
                    self.run(other)?;
                }
            }
            "while" => {
                while self.holds(&children[0])? {
                    self.repeats += 1;
                    if self.repeats > MAX_REPEATS {
                        return Err(error_at(tree, "the loop does not end"));
                    }
                    self.run(&children[1])?;
                }
            }
            _ => unreachable!("the grammar has no statement `{name}`"),
        }
        Ok(())
    }
```

The last three functions are the methods of `impl Interpreter`.

## Ask for a fee

An order brings its total and its weight, and the rules leave their answer in `fee`:

```rust
/// Runs the rules for an order and returns the fee.
fn fee(rules: &Ast, total: f64, weight: f64) -> Result<f64, String> {
    let variables = Variables::from([("total".into(), total), ("weight".into(), weight)]);
    let mut interpreter = Interpreter {
        variables,
        repeats: 0,
    };
    interpreter.run(rules)?;
    let fee = interpreter.variables.get("fee").copied();
    fee.ok_or_else(|| "the rules set no `fee`".to_string())
}
```

Now create the parser, parse the rules once, and use the tree for every order:

```rust
    let parser = Swiftlet::from_str(GRAMMAR)
        .expect("the grammar is valid")
        .parser(
            ParserConfig::default()
                .algorithm(Algorithm::LALR)
                .keep_all_tokens(false),
        );

    let rules = parser.parse(RULES).expect("the rules are valid");
    for (total, weight) in [(40.0, 8.0), (40.0, 18.0), (120.0, 18.0)] {
        let fee = fee(&rules, total, weight).expect("the rules work");
        println!("total {total}, weight {weight}: fee {fee}");
    }
```

```output
total 40, weight 8: fee 5
total 40, weight 18: fee 9
total 120, weight 18: fee 0
```

18 kg is 8 kg over the limit, so the loop runs twice and adds 4. In a real shop, `RULES` comes from a file, and a new rule
no longer needs a release.

## When a rule is wrong

The people who write the rules will make mistakes, and they do not read Rust. Swiftlet reports mistakes in the syntax.
Someone forgot the number in `if total > {`:

```output
Failed to parse at position 19 (line 2, column 12): unexpected "{". Expected "(", NAME or NUMBER.
if total > {
           ^
```

Other mistakes only show when the rules run. Every token knows its line, and `error_at` puts it in front of the message.
This is what a misspelled `weight` in line 2 gives:

```output
line 2: `wieght` has no value
```

And someone will write a loop that never ends, such as `while weight > 10` without changing `weight`. Without a limit, that
would stop your shop. This is what the count of repeats is for:

```output
line 2: the loop does not end
```

## What's next

- The [complete program](https://github.com/jmishra01/Swiftlet/blob/main/crates/swiftlet/examples/small_language.rs) is in
  the repository.
- In the [playground](/playground/), you can change the grammar and see the tree while you type.
- The [grammar reference](/grammar/) lists all operators, marks and built-in terminals.
- [Grammars that the Rust compiler checks](/blog/grammars-checked-by-the-compiler/) shows how to find mistakes in a grammar
  before the program runs.
