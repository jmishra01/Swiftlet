---
title: Earley, CLR or LALR?
description: Swiftlet has three parsing algorithms for the same grammars. What they accept, how fast they are, and how to choose one.
date: 2026-12-24
---
Swiftlet can parse the same grammar with three algorithms. Changing between them is one word in the configuration, and if
all three accept a text, they build the same tree. So why have three?

The short answer: **start with Earley, and change to LALR when your grammar has settled down.** The rest of this post is
about why, and about the grammars for which that does not work.

## Earley takes any grammar

Earley is the default. While it reads the text, it keeps track of every way in which the grammar could match so far. So
it needs no preparation and accepts any context-free grammar, even one in which a text has several meanings.

This grammar has that problem. An `else` could belong to either `if`:

```example earley explicit
start: stmt
?stmt: "if" NAME "then" stmt -> if
     | "if" NAME "then" stmt "else" stmt -> if_else
     | NAME

NAME: /[a-z]+/
%import WS
%ignore WS
---
if a then if b then x else y
```

`explicit` ambiguity lists all trees under `_ambiguity`. With `resolve`, the default, Earley picks one of them.

## CLR and LALR decide in advance

The two LR algorithms turn the grammar into a table before they read any text. For each situation, the table has one
action: read the next token, or finish a rule. Following it is fast. But if two actions are possible, there is a
**conflict**, and this is what the same grammar gives:

```example lalr error
start: stmt
?stmt: "if" NAME "then" stmt -> if
     | "if" NAME "then" stmt "else" stmt -> if_else
     | NAME

NAME: /[a-z]+/
%import WS
%ignore WS
---
if a then if b then x else y
```

A conflict can be good news. It points at a place where your language may have two meanings, before a user finds it. In
Rust, `parser.check()` reports conflicts without parsing a text. In Python, you get a warning when you create the parser.

Not every conflict is an ambiguity, though. LR parsers look only one token ahead, and some clear grammars need more.

## The small difference between CLR and LALR

CLR, or canonical LR(1), remembers exactly how it got to each situation. That can make large tables. LALR merges
situations that differ only in which token may follow. The tables are much smaller, so creating the parser is quicker.

Rarely, merging loses something that the parser needs. Here, whether `x` is a name or a number depends on both brackets:

```example clr
start: "(" name ")"
     | "[" name "]"
     | "(" number "]"
     | "[" number ")"

name: "x"
number: "x"
---
(x]
```

CLR parses this. LALR merges the two situations after `x`, and reports a conflict:

```example lalr error
start: "(" name ")"
     | "[" name "]"
     | "(" number "]"
     | "[" number ")"

name: "x"
number: "x"
---
(x]
```

Grammars like this are easy to construct and hard to find in practice.

## How fast are they?

Median times for the same JSON texts in Rust, from the
[benchmarks](https://github.com/jmishra01/Swiftlet/blob/main/benchmarks/README.md) in the repository, for version 0.9.0 on an
Apple M1 Pro:

| Algorithm | 2 KB | 100 KB | 1 MB |
|---|--:|--:|--:|
| LALR | 0.040 ms | 1.714 ms | 17.792 ms |
| CLR | 0.039 ms | 1.697 ms | 17.604 ms |
| Earley | 0.039 ms | 1.664 ms | 17.319 ms |

LALR and CLR are nearly the same, because once the tables exist they do the same work. Earley is as fast
here, because the JSON grammar has no conflicts. For such grammars, Earley switches to LALR tables once it has parsed
enough text to make up for creating them.

That does not work for grammars with conflicts. There, Earley can be much slower, above all if you ask for all trees:
their number can explode with the length of the text.

## How to choose

| Your situation | Use |
|---|---|
| You are still working on the grammar | Earley |
| The text can have several meanings, and you want to see them | Earley with `explicit` |
| The grammar has no conflicts, and speed matters | LALR |
| LALR reports a conflict and CLR does not | CLR |
| Both report a conflict | Earley, or fix the grammar |

If the conflict is about operators, as in `expr: expr "+" expr`, you do not need to rewrite anything. A line or two with
`%left` and `%right` settle it, as [this post](/blog/operator-precedence/) shows.

This is how to set the algorithm:

```rust
let parser = grammar.parser(ParserConfig {
    algorithm: Algorithm::LALR,
    ..Default::default()
});
```

```python
parser = Swiftlet(grammar, algorithm="lalr")
```

```js
const parser = await Swiftlet.create(grammar, { algorithm: 'lalr' });
```

In the [playground](/playground/) it is a menu, which is the quickest way to find out what your grammar allows.
