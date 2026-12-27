---
title: How fast is your Python parser?
description: A price formula that split() gets wrong, a grammar that gets it right, and the speed of Python parsing libraries.
date: 2026-12-27
---
You are building a small shop tool. Staff can type a price as a formula, such as `120 + 15 * 3`: a base price, plus
three extras at 15 each. The answer should be 165.

Your first version splits on spaces and works from left to right:

```python
formula = "120 + 15 * 3"
parts = formula.split()
total = int(parts[0])
for op, number in zip(parts[1::2], parts[2::2]):
    total = total + int(number) if op == "+" else total * int(number)
print(total)
```

```output
405
```

It prints 405. The code added first and multiplied second, because `split()` gives you pieces and knows nothing about
which operator comes first. It also fails on `120+15*3`, which has no spaces to split on.

`eval()` would give the right number, but it runs any Python that a user types. What you need is a parser: something
that knows the shape of a formula.

## Describe the formula, then read it

With a parsing library you write down the rules once. Here they are in Swiftlet, a parser written in Rust that you can
use from Python (`pip install swiftlet`):

```python
from swiftlet import Swiftlet, Transformer

grammar = r"""
start: expr
?expr: expr "+" term -> add
    | expr "-" term -> sub
    | term
?term: term "*" atom -> mul
    | term "/" atom -> div
    | atom
atom: INT
%import (INT, WS)
%ignore WS
"""

class Evaluate(Transformer):
    def start(self, c): return c[0]
    def atom(self, c): return c[0]
    def add(self, c): return c[0] + c[1]
    def sub(self, c): return c[0] - c[1]
    def mul(self, c): return c[0] * c[1]
    def div(self, c): return c[0] / c[1]

parser = Swiftlet(grammar, algorithm="lalr", keep_all_tokens=False)
print(parser.parse("120 + 15 * 3", transformer=Evaluate()))
```

```output
165
```

The order of operations is in the rules. An `expr` is made of terms joined by `+` or `-`, and a `term` is made of
numbers joined by `*` or `/`. So `15 * 3` is put together before anything is added to it.

Spaces no longer matter, and a typo such as `120 + * 3` is rejected with the line and column where it went wrong.

## Which library should you use?

One short formula parses in no time with almost anything. But suppose the tool grows: formulas get long, price lists
arrive as JSON files, and parsing runs on every request. Then the choice of library starts to matter, and Python has
many of them.

[swiftlet-benchmarks](https://github.com/jmishra01/swiftlet-benchmarks) gives each library the same two jobs: turn JSON
into Python values, and calculate a long expression with `+ - * /`. Every answer is checked before anything is timed.
Each library has its own file, so you can read how it was used.

These are the times for about 25 KB of input, in milliseconds. Lower is better. tree-sitter was tested on JSON only.

| Library | JSON | Arithmetic |
|---|--:|--:|
| Swiftlet (LALR) | 1.61 | 2.22 |
| tree-sitter | 3.36 | - |
| PLY | 7.95 | 7.63 |
| pe | 8.16 | 8.67 |
| SLY | 10.09 | 9.63 |
| Lark (LALR) + lark-cython | 10.52 | 11.96 |
| funcparserlib | 14.91 | 18.18 |
| Lark (LALR) | 15.69 | 17.43 |
| Arpeggio | 26.46 | 24.23 |
| parsimonious | 26.71 | 32.92 |
| parsy | 32.65 | 26.44 |
| pyparsing | 36.77 | 28.28 |
| rply | 40.16 | 50.64 |
| ANTLR4 | 41.79 | 45.45 |
| textX | 47.83 | 87.70 |
| Lark (Earley) | 356.44 | 446.69 |
| TatSu | 692.39 | 1122.56 |

The test used Swiftlet 0.10.0 on an Apple M1 Pro with CPython 3.14.10. Other programs were running, and each time is the
lowest of three runs.

## What the numbers say

Swiftlet was the fastest parsing library in both jobs. The next one took about twice as long on JSON (tree-sitter) and
3.4 times as long on arithmetic (PLY). Lark, with its LALR parser, took about 9.7 and 7.9 times as long.

There is one result to take seriously before you pick anything. Python’s own `json.loads` read the same JSON in 0.14 ms,
about 11 times faster than Swiftlet. If your input is plain JSON, use `json.loads`. A parsing library is for the formats
that have no ready-made parser, like your price formulas.

Speed is also only one reason to choose. These tests use two small, clear-cut grammars. They do not compare error
messages, memory use, or how each library copes with a grammar that can be read in more than one way. Each grammar was
written in a straightforward way and not tuned, so an expert in one of these libraries may get it to run faster.

## Back to the price

`120 + 15 * 3` now gives 165, with or without spaces, and nothing a user types is run as code. When you want a new rule,
such as brackets or percentages, you add it to the grammar. On inputs of about 100 characters, the arithmetic test took
Swiftlet about 0.011 ms, so checking a formula on every request costs very little.

## What’s next

If you want to read or try more:

- [Playground](/playground/): a grammar and its parse tree, in your browser.
- [Grammar reference](/grammar/): everything you can write in a grammar.
- [Python package](https://pypi.org/project/swiftlet/): installation and usage.
- [Benchmarks](https://github.com/jmishra01/swiftlet-benchmarks): the code and full results, including parser creation
  times.
