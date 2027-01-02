<div align="center">
<img src="https://github.com/jmishra01/Swiftlet/blob/main/images/Swiftlet-Icon.png" width=120 height=120/> 
<h1> Swiftlet - Text parsing library</h1>

**[Website](https://jmishra01.github.io/Swiftlet/)** |
**[Playground](https://jmishra01.github.io/Swiftlet/playground/)** |
**[GitHub](https://github.com/jmishra01/Swiftlet)** |
**[crates.io](https://crates.io/crates/swiftlet)** |
**[PyPI](https://pypi.org/project/swiftlet/)** |
**[npm](https://www.npmjs.com/package/swiftlet-wasm)** |
**[API docs](https://docs.rs/swiftlet)**

[![CI](https://github.com/jmishra01/Swiftlet/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/jmishra01/Swiftlet/actions/workflows/ci.yml)
[![Crates.io](https://img.shields.io/crates/d/swiftlet.svg)](https://crates.io/crates/swiftlet)
[![Crates.io](https://img.shields.io/crates/v/swiftlet.svg)](https://crates.io/crates/swiftlet)
[![PyPI version](https://img.shields.io/pypi/v/swiftlet.svg)](https://pypi.org/project/swiftlet/)

</div>


Swiftlet is a high-performance text-parsing library for Rust, inspired by Python’s [Lark](https://lark-parser.readthedocs.io/en/stable/index.html).

It accepts a context-free grammar (CFG) as input and generates an efficient parser capable 
of analyzing and validating any text that conforms to the specified grammar.
The parser constructs a well-structured Abstract Syntax Tree (AST), enabling further semantic analysis, 
transformation, or code generation.

Designed with Rust’s performance, and safety in mind, Swiftlet aims to provide a robust, extensible, 
and developer-friendly framework for building custom parsers, interpreters, and compilers with minimal boilerplate.

**[Try it in your browser](https://jmishra01.github.io/Swiftlet/playground/)**, without installing anything.

## Installation

```bash
cargo add swiftlet          # Rust
pip install swiftlet        # Python
npm install swiftlet-wasm   # JavaScript
```

## When to use it

Swiftlet reads the grammar while your program runs. It is a good fit if you
* want one grammar to work in Rust, Python and JavaScript,
* load or change grammars without compiling again,
* need to parse an ambiguous grammar, or
* use Lark in Python and need more speed.

Another library is a better fit if
* the grammar is fixed, your program is in Rust and speed matters most. A parser that is built into your program is
  faster.
* you parse a common format such as JSON, which has its own fast parsers.
* you need an API that no longer changes. Until version 1.0, a new minor version can contain breaking changes. The
  [changelog](https://github.com/jmishra01/Swiftlet/blob/main/CHANGELOG.md) lists them.

## Performance

![Bar charts of the time to parse about 25 KB in Python. Swiftlet takes 1.61 ms for JSON and 2.22 ms for arithmetic, the shortest times of the parsing libraries shown.](https://raw.githubusercontent.com/jmishra01/Swiftlet/main/images/medium/benchmark-chart.png)

The graph shows version 0.10.0, used from Python. Each library turns JSON into Python values and calculates a long
expression. [swiftlet-benchmarks](https://github.com/jmishra01/swiftlet-benchmarks) has the code and all results.

How much faster than [Lark](https://github.com/lark-parser/lark) Swiftlet parses in Python, for arithmetic, JSON and SQL:

| Algorithm | Text | Swiftlet |
|---|---|--:|
| LALR | 25 KB | 9.1x to 10.5x |
| Earley | 4 KB | 143x to 158x |

These numbers were measured shortly before version 0.11.0, on one computer, an Apple M1 Pro. The
[benchmarks](https://github.com/jmishra01/Swiftlet/blob/main/benchmarks/README.md) show all results, how they were
measured and how to run them yourself.

## Features
* Earley parser, capable to parse any context free grammar (CFG).
  * Use cache, to further optimize parsing.
* Canonical LR (CLR) parser is less powerful than an Earley parser, but it is fast and memory-efficient.
* LALR(1) parser builds much smaller tables than CLR, so it is quicker to create. It rejects a few grammars that CLR accepts.
* EBNF base grammar
* Operator precedence and associativity with `%left` and `%right`.
* Reserved words with `%reserve`, so that keywords are never read as names.
* Grammars can import rules and terminals from others, such as `%import numbers (INT, expr)`.
* Languages with indented blocks, like Python, with `%indent` (CLR and LALR).
* Finds all syntax errors of a text, not only the first, with `%recover` (CLR and LALR).
* Context-aware tokenization support, including parser-guided terminal selection for ambiguous token sets.
* Builds a parse-tree (AST) based on the grammar.
* Display each step of parser, when debug set true.
* Line and column tracking.
* Optional memory limit for each parse (`max_memory`), for text or grammars that you do not trust.
* Knows the position of every tree and token in the text (`Ast::span` and `line_column`).
* Optionally leaves strings such as `"+"` out of the tree (`keep_all_tokens: false`), as Lark does.
* Optionally shows where a `[...]` is missing in the text (`maybe_placeholders`), so that the other children of a node keep their
  place. The [grammar reference](https://github.com/jmishra01/Swiftlet/blob/main/grammar_reference.md#parts-that-are-missing)
  has examples.

## Example

```rust
use swiftlet::preclude::*;

fn calculate(ast: &Ast) -> i32 {
  match ast {
    Ast::Token(token) => {
      token.word().parse::<i32>().unwrap()
    }
    Ast::Tree(tree, children) => {
      match tree.as_str() {
        "start" | "expr" => calculate(&children[0]),
        "add" => calculate(&children[0]) + calculate(&children[2]),
        "sub" => calculate(&children[0]) - calculate(&children[2]),
        _ => {
          panic!("Invalid tree: {}", tree);
        }
      }
    }
    // Only parsers with `maybe_placeholders` return anything else.
    _ => unreachable!()
  }
}

fn main() {
  let grammar = r#"
        start: expr
        expr: expr "+" INT -> add
            | expr "-" INT -> sub
            | INT
        %import (WS, INT)
        %ignore WS
        "#;

  let conf = ParserConfig::default();
  let grammar = Swiftlet::from_str(grammar).expect("failed to load grammar");
  let parser = grammar.parser(conf);
  let text = "10 - 2 + 5 - 2";

  match parser.parse(text) {
    Ok(tree) => {
      println!("AST: "); tree.pretty_print();
      println!("Total: {}", calculate(&tree));
    }
    Err(e) => {
      println!("Error: {}", e);
    }
  }
}
```

**Output**
```terminaloutput
AST: 
start
  sub
    add
      sub
        expr  10
        -
        2
      +
      5
    -
    2
    
Total: 11
```

These articles build something complete, step by step:

* [A config file](https://jmishra01.github.io/Swiftlet/blog/parse-a-config-file-in-python/) in Python
* [Log lines](https://jmishra01.github.io/Swiftlet/blog/parse-log-lines-in-python/) in Python
* [A small language](https://jmishra01.github.io/Swiftlet/blog/a-small-language-in-rust/) with variables, `if` and `while`, in Rust
* [A search filter](https://jmishra01.github.io/Swiftlet/blog/search-filters-in-javascript/) in JavaScript

There are many short programs in the examples folders, for [Rust](crates/swiftlet/examples),
[Python](pyswiftlet/examples) and [JavaScript](swiftlet-js/examples). `import_from_grammars` is there for each of them, and
shows how grammars can share rules.

## Checking grammars at compile time

In Rust, the `grammar!` macro from the `swiftlet-macros` crate reports mistakes in a grammar as compiler errors. That
includes conflicts, if you choose CLR or LALR:

```rust
swiftlet_macros::grammar! {
    pub Sum, algorithm = LALR, r#"
        start: INT ("+" INT)*
        %import (WS, INT)
        %ignore WS
    "#
}

let tree = Sum::parser().parse("1 + 2")?;
```

The first call of `Sum::parser()` creates the parser, and later calls return the same one. The finished
parser is part of your program with every algorithm, so this takes well under a millisecond for most grammars.

With CLR and LALR, the macro also writes Rust code that finds the tokens, so parsing is faster than without the macro. With
`keep_all_tokens = false`, a 1 MB JSON text takes about a quarter less time, and a third less with `parse_with`. If all
tokens are kept, more of the time goes into the tree and the gain is smaller. The results are the same.

With `actions = SumActions`, the macro also generates a trait with a method for every rule. `Sum::parse_with` calls these
methods to turn a text directly into your own values, and the compiler tells you if one is missing or misspelled. The
[documentation of the macro](https://docs.rs/swiftlet-macros) has an example.

There are complete programs in the examples folders. Run them with `cargo run -p swiftlet-macros --example <name>`, or
`-p swiftlet` for the last two:

| Example | Shows |
|---|---|
| [`checked_grammar`](crates/swiftlet-macros/examples/checked_grammar.rs) | a grammar that is checked while the program compiles |
| [`typed_actions`](crates/swiftlet-macros/examples/typed_actions.rs) | a method for every rule |
| [`compiled_parser`](crates/swiftlet-macros/examples/compiled_parser.rs) | how much time the tables and the lexer in the program save |
| [`parse_with_actions`](crates/swiftlet/examples/parse_with_actions.rs) | your own values without a tree, and without the macro |
| [`node_names`](crates/swiftlet/examples/node_names.rs) | which nodes a tree can have |

## JavaScript
To use Swiftlet in a browser or Node.js, see the [`swiftlet-wasm` package](swiftlet-js/README.md).

## Grammar reference
Click [here](https://github.com/jmishra01/Swiftlet/blob/main/grammar_reference.md)

## Coming from Lark?
The [migration guide](https://github.com/jmishra01/Swiftlet/blob/main/lark_migration.md) shows what to change in your grammar and your Python code.

## Contributing
[`CONTRIBUTING.md`](https://github.com/jmishra01/Swiftlet/blob/main/CONTRIBUTING.md) says how bug fixes, releases and version numbers work.
