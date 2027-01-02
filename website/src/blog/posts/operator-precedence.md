---
title: Operator precedence without the ladder of rules
description: Why 1 + 2 * 3 needs help from the grammar, the classic way to give it, and the shorter way with %left and %right. With a calculator in Rust.
date: 2026-12-24
---
The most natural grammar for arithmetic says that an expression is two expressions with an operator between them. It is
also ambiguous. Nothing in it says whether `1 + 2 * 3` is `(1 + 2) * 3` or `1 + (2 * 3)`. Ask Swiftlet for all trees,
and it returns both:

```example earley explicit
start: expr
?expr: expr "+" expr -> add
     | expr "*" expr -> mul
     | INT

%import (WS, INT)
%ignore WS
---
1 + 2 * 3
```

## The classic way: one rule per level

You can build the precedence into the rules. Each level only refers to the levels that bind tighter:

```example earley
start: sum

?sum: sum "+" product -> add
    | sum "-" product -> sub
    | product

?product: product "*" INT -> mul
        | product "/" INT -> div
        | INT

%import (WS, INT)
%ignore WS
---
1 + 2 * 3
```

This works in any parser generator, and there is only one tree. But the grammar no longer looks like the language. With
ten levels you need ten rules, and whether an operator groups from the left or the right depends on which side of it a
rule refers to itself.

## The short way: say it directly

Since version 0.6.0, you can keep the natural rule and state the precedence next to it:

```example lalr
start: expr
?expr: expr "+" expr -> add
     | expr "-" expr -> sub
     | expr "*" expr -> mul
     | expr "/" expr -> div
     | expr "^" expr -> pow
     | INT

%left "+" "-"
%left "*" "/"
%right "^"

%import (WS, INT)
%ignore WS
---
8 - 3 - 2 ^ 3 ^ 2
```

Each line is a level, and **later lines bind tighter**. Operators on the same line group in the direction that the
directive names: `8 - 3 - 2` is `(8 - 3) - 2`, and `2 ^ 3 ^ 2` is `2 ^ (3 ^ 2)`.

The directives work the same with all three algorithms. For CLR and LALR they do more than pick a tree: without them,
these algorithms report a conflict for this grammar.

## A calculator in Rust

Signs and parentheses go into a rule of their own. A sign binds tighter than any operator here, although `-` is on the
lowest level as a subtraction:

```rust
use swiftlet::preclude::*;

const GRAMMAR: &str = r#"
    start: expr
    ?expr: expr "+" expr -> add
         | expr "-" expr -> sub
         | expr "*" expr -> mul
         | expr "/" expr -> div
         | expr "^" expr -> pow
         | unary
    ?unary: "-" unary -> neg
          | "(" expr ")" -> group
          | INT

    %left "+" "-"
    %left "*" "/"
    %right "^"

    %import (WS, INT)
    %ignore WS
"#;

fn calculate(ast: &Ast) -> f64 {
    match ast {
        Ast::Token(token) => token.word().parse().unwrap(),
        Ast::Tree(name, children) => match (name.as_str(), children.as_slice()) {
            ("start", [value]) => calculate(value),
            ("group", [_, value, _]) => calculate(value),
            ("neg", [_, value]) => -calculate(value),
            ("add", [left, _, right]) => calculate(left) + calculate(right),
            ("sub", [left, _, right]) => calculate(left) - calculate(right),
            ("mul", [left, _, right]) => calculate(left) * calculate(right),
            ("div", [left, _, right]) => calculate(left) / calculate(right),
            ("pow", [left, _, right]) => calculate(left).powf(calculate(right)),
            _ => unreachable!("unexpected node: {name}"),
        },
        _ => unreachable!("only with `maybe_placeholders`"),
    }
}

fn main() {
    let grammar = Swiftlet::from_str(GRAMMAR).expect("the grammar is valid");
    let parser = grammar.parser(ParserConfig::default().algorithm(Algorithm::LALR));

    for text in ["1 + 2 * 3", "8 - 3 - 2", "2 ^ 3 ^ 2", "-2 * (3 + 4)", "2 * * 3"] {
        match parser.parse(text) {
            Ok(tree) => println!("{text} = {}", calculate(&tree)),
            Err(error) => println!("{error}"),
        }
    }
}
```

```output
1 + 2 * 3 = 7
8 - 3 - 2 = 3
2 ^ 3 ^ 2 = 512
-2 * (3 + 4) = -14
Failed to parse at position 4 (line 1, column 5): unexpected "*". Expected "(", "-" or INT.
2 * * 3
    ^
```

The `_` in patterns such as `[left, _, right]` is the operator itself. Swiftlet keeps strings from the rules in the tree.

One detail to know: in this grammar `-2 ^ 2` is `(-2) ^ 2`, because the sign binds tighter than `^`. Mathematicians read
it the other way round. Languages disagree about this, so decide what yours should do.

## Which one to use

Use `%left` and `%right` for plain binary operators. Write out the levels if they differ in more than their operators,
for example if a comparison may not be chained. The [grammar reference](/grammar/#precedence) has the exact rules, and
[Earley, CLR or LALR?](/blog/earley-clr-or-lalr/) explains what a conflict is.
