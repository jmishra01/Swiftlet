# Swiftlet [![PyPI Downloads](https://static.pepy.tech/personalized-badge/swiftlet?period=total&units=INTERNATIONAL_SYSTEM&left_color=BLACK&right_color=GREEN&left_text=downloads)](https://pepy.tech/projects/swiftlet)

**[Website](https://jmishra01.github.io/Swiftlet/)** |
**[Playground](https://jmishra01.github.io/Swiftlet/playground/)** |
**[GitHub](https://github.com/jmishra01/Swiftlet)** |
**[crates.io](https://crates.io/crates/swiftlet)** |
**[PyPI](https://pypi.org/project/swiftlet/)** |
**[npm](https://www.npmjs.com/package/swiftlet-wasm)** |
**[API docs](https://docs.rs/swiftlet)**

`Swiftlet` provides Python bindings for Swiftlet, a high-performance parsing library built in Rust.
It accepts an EBNF-style grammar and parses input text into a tree of `Tree` and `Token` nodes.

## Features

- Parse context-free grammars from a string or file.
- Choose the parsing algorithm with `earley`, `clr` or `lalr`.
- Control ambiguity handling with `resolve` or `explicit`.
- Parse languages with indented blocks with [`%indent`](https://jmishra01.github.io/Swiftlet/grammar/#indentation) (`clr` and `lalr`).
- Find all syntax errors of a text, not only the first, with [`%recover`](https://jmishra01.github.io/Swiftlet/grammar/#finding-all-errors) (`clr` and `lalr`).
- Inspect the parse result as `Tree` and `Token` objects from Python.
- Context-aware tokenization support, including parser-guided terminal selection for ambiguous token sets.

## Installation

```bash
pip install swiftlet
```

## Performance

![Bar charts of the time to parse about 25 KB in Python. Swiftlet takes 1.61 ms for JSON and 2.22 ms for arithmetic, the shortest times of the parsing libraries shown.](https://raw.githubusercontent.com/jmishra01/Swiftlet/main/images/medium/benchmark-chart.png)

The graph shows version 0.10.0. Each library turns JSON into Python values and calculates a long expression.
[swiftlet-benchmarks](https://github.com/jmishra01/swiftlet-benchmarks) has the code and all results.

With LALR, Swiftlet (shortly before version 0.11.0) parses arithmetic, JSON and SQL 9.1x to 10.5x as fast as
[Lark](https://github.com/lark-parser/lark) on texts of 25 KB. The
[benchmarks](https://github.com/jmishra01/Swiftlet/blob/main/benchmarks/README.md) show all results and how to run them
yourself.

## Example

```python
from swiftlet import Swiftlet, Transformer

class Calculate(Transformer):
    def start(self, child):
        return child[0]
    
    def expr(self, child):
        return child[0]
    
    def add(self, child):
        return child[0] + child[2]
    
    def sub(self, child):
        return child[0] - child[2]
    
    def mul(self, child):
        return child[0] * child[2]
    
    def div(self, child):
        return child[0] / child[2]
    
    def terms(self, child):
        return child[0]

def main():
    grammar = r"""
    start: expr
    expr: expr "+" terms -> add
        | expr "-" terms -> sub
        | terms
    terms: terms "*" INT -> mul
        | terms "/" INT -> div
        | INT
    %import (WS, INT)
    %ignore WS
    """

    text = "12 + 10 - 8 * 2 + 4"
    parser = Swiftlet(grammar)
    parsed_text = parser.parse(text)
    
    calculate = Calculate()
    result = calculate(parsed_text)

    parsed_text.pretty_print()
    print("\nResult: ", result)


if __name__ == "__main__":
    main()
```
**Output**
```
start
   add
     sub
       add
         expr
           terms   12
         +
         terms   10
       -
       mul
         terms   8
         *
         2
     +
     terms   4

Result:  10
```

If you only need the result and not the tree, pass the transformer to `parse`. This is faster, because the tree is never built:

```python
result = parser.parse(text, transformer=Calculate())
```

### More about transformers

`v_args` changes what the methods get. With `inline=True`, each child is an argument, and with `tree=True`, the method gets a
`Tree`. Use it on a class or on single methods. A method with the name of a terminal gets the text of each token, and a method
that returns `Discard` leaves its node out:

```python
from swiftlet import Discard, Swiftlet, Transformer, v_args

@v_args(inline=True)
class Settings(Transformer):
    def NAME(self, word):
        return word.lower()

    def comment(self, text):
        return Discard

    def setting(self, name, value):
        return name, value

    @v_args(tree=True)
    def start(self, tree):
        return dict(tree.get_children())

parser = Swiftlet(r"""
start: (setting | comment)+
setting: NAME "=" INT
comment: SH_COMMENT
NAME: /[A-Z]+/
%import (INT, SH_COMMENT, WS)
%ignore WS
""", keep_all_tokens=False)
print(parser.parse("PORT = 80 # web\nRETRIES = 3", transformer=Settings()))  # {'port': 80, 'retries': 3}
```

`INT` and `DECIMAL` are converted to `int` and `float` unless the transformer has its own method or callback for them. Callbacks
are passed as `Settings({"NAME": str.title})`, and are used instead of a method for the same terminal.


## Usage

Create a parser from grammar text. Write the grammar as a raw string (`r"""..."""`), so that Python keeps backslashes such as the one in `"\""`:

```python
from swiftlet import Swiftlet

parser = Swiftlet(
    grammar,
    start="start",
    algorithm="earley",
    ambiguity="resolve",
    debug=False,
    max_memory=None,
    keep_all_tokens=True,
    maybe_placeholders=False,
)
```

Create a parser from a grammar file:

```python
from swiftlet import Swiftlet

parser = Swiftlet.from_file("file_name")
```

Parse text and inspect the returned tree:

```python
tree = parser.parse("42")
print(tree.get_name())
print(tree.get_children()[0].get_children()[0].get_word())
```

With `maybe_placeholders=True`, an optional part `[...]` that the text does not have leaves a `None` for each symbol in it. The
other children keep their place, so you can unpack them:

```python
parser = Swiftlet(r"""
start: NAME [":" TYPE] "=" VALUE
TYPE: "int" | "str"
NAME: /[a-z]+/
VALUE: /[0-9]+/
%import WS
%ignore WS
""", keep_all_tokens=False, maybe_placeholders=True)

for text in ("x: int = 4", "x = 5"):
    name, kind, value = parser.parse(text).get_children()
    print(name.get_word(), kind and kind.get_word(), value.get_word())  # x int 4, then x None 5
```

The [grammar reference](https://github.com/jmishra01/Swiftlet/blob/main/grammar_reference.md#parts-that-are-missing) explains how
many `None` a part leaves.

Trees and tokens know where they are, so that you can point at a part of the text:

| Method | Meaning |
|---|---|
| `get_start()`, `get_end()` | Offsets in characters, so `text[tree.get_start():tree.get_end()]` is everything that the rule matched. This includes strings that were left out of the tree |
| `get_line()`, `get_column()` | Where it starts. Both count from 0 |

If a rule matched nothing, its tree has no position, and these methods raise a `RuntimeError`.

### Errors

A text that does not match the grammar raises a `ParseError`, which is a `ValueError`. The message shows the place. To mark it
yourself, for example in an editor, read the attributes:

```python
from swiftlet import ParseError, Swiftlet

parser = Swiftlet('start: "let" NAME\nNAME: /[a-z]+/\n%import WS\n%ignore WS')
try:
    parser.parse("let 1")
except ParseError as error:
    print(error.line, error.column, error.unexpected, error.expected)  # 1 5 1 ['NAME']
```

| Attribute | Meaning |
|---|---|
| `line`, `column` | The place, both from 1. `Token.get_line()` starts at 0 |
| `position` | The offset in characters, from 0, like `Token.get_start()` |
| `unexpected` | The word or character that does not fit, or `None` at the end of the text and for a wrong indentation |
| `expected` | A list of what could have come next, such as `"+"` or `NUMBER`. Empty if the text should have ended |
| `hint` | A suggestion for a fix, or `None` |

To get all errors of a text and not only the first, list the tokens that end a part in the grammar, and use
`parse_all_errors` with `clr` or `lalr`:

```python
parser = Swiftlet(r"""
start: set+
set: NAME "=" NUMBER ";"
NAME: /[a-z]+/
NUMBER: /[0-9]+/
%recover ";"
%import WS
%ignore WS
""", algorithm="lalr")
tree, errors = parser.parse_all_errors("a = 1; b = ; c = 3; d 4;")
print([error.column for error in errors])  # [12, 23]
print([node.get_name() for node in tree])  # ['set', '_error', 'set', '_error']
```

The errors are `ParseError` objects, at most `max_errors`, which is 100 by default. What is wrong is in the nodes `_error`. The
[grammar reference](https://github.com/jmishra01/Swiftlet/blob/main/grammar_reference.md#finding-all-errors) explains both.

## Notes

- `algorithm` accepts `earley`, `clr` or `lalr`.
- `ambiguity` accepts `resolve` or `explicit`.
- `max_memory` is about how many bytes one parse may use, such as `512 * 1024 * 1024`. A parse that needs more raises `ValueError`. Set it if you do not trust the text or the grammar: with `ambiguity="explicit"`, a short text can have billions of trees. It covers the parser and its tree, but not the Python objects made from it.
- `imports={"numbers": "..."}` gives the texts of other grammars, for `%import numbers (INT, expr)`. `Swiftlet.from_file` reads `numbers.g` or `numbers.gmr` in the same folder instead. There is [an example](https://github.com/jmishra01/Swiftlet/blob/main/pyswiftlet/examples/import_from_grammars.py).
- `keep_all_tokens=False` leaves strings written in a rule, such as `"+"`, out of the tree. Named terminals and regexes stay. This is what Lark does by default.
- `maybe_placeholders=True` puts a `None` in the tree for each symbol of a `[...]` that the text does not have. Methods of a transformer get it among the children, and so does the function that you pass to `scan_values`. Lark does this by default.
- `parse()` returns a `Tree` on success. It raises `ParseError` if the text does not match, and a plain `ValueError` if it runs into a conflict of the grammar or needs more than `max_memory`.

**Coming from Lark?** The [migration guide](https://github.com/jmishra01/Swiftlet/blob/main/lark_migration.md) shows what to change in your grammar and your code.

**For more examples, please check notebooks**
