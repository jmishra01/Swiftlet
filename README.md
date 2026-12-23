# <img src="images/Swiftlet-Icon.png" width=80 height=80/> Swiftlet - Text parsing library
[![Crates.io](https://img.shields.io/crates/d/swiftlet.svg)](https://crates.io/crates/swiftlet)
[![Crates.io](https://img.shields.io/crates/v/swiftlet.svg)](https://crates.io/crates/swiftlet)

**[Website](https://jmishra01.github.io/Swiftlet/)** |
**[Playground](https://jmishra01.github.io/Swiftlet/playground/)** |
**[GitHub](https://github.com/jmishra01/Swiftlet)** |
**[crates.io](https://crates.io/crates/swiftlet)** |
**[PyPI](https://pypi.org/project/swiftlet/)** |
**[npm](https://www.npmjs.com/package/swiftlet-wasm)** |
**[API docs](https://docs.rs/swiftlet)**

Swiftlet is a high-performance text-parsing library for Rust, inspired by Python’s [Lark](https://lark-parser.readthedocs.io/en/stable/index.html).

It accepts a context-free grammar (CFG) as input and generates an efficient parser capable 
of analyzing and validating any text that conforms to the specified grammar.
The parser constructs a well-structured Abstract Syntax Tree (AST), enabling further semantic analysis, 
transformation, or code generation.

Designed with Rust’s performance, and safety in mind, Swiftlet aims to provide a robust, extensible, 
and developer-friendly framework for building custom parsers, interpreters, and compilers with minimal boilerplate.

## Features
* Earley parser, capable to parse any context free grammar (CFG).
  * Use cache, to further optimize parsing.
* Canonical LR (CLR) parser is less powerful than an Earley parser, but it is fast and memory-efficient.
* LALR(1) parser builds much smaller tables than CLR, so it is quicker to create. It rejects a few grammars that CLR accepts.
* EBNF base grammar
* Operator precedence and associativity with `%left` and `%right`.
* Context-aware tokenization support, including parser-guided terminal selection for ambiguous token sets.
* Builds a parse-tree (AST) based on the grammar.
* Display each step of parser, when debug set true.
* Line and column tracking.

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

**For more examples, please check examples folder.**

## JavaScript
To use Swiftlet in a browser or Node.js, see the [`swiftlet-wasm` package](swiftlet-js/README.md).

## Grammar reference
Click [here](https://github.com/jmishra01/Swiftlet/blob/main/grammar_reference.md)

## Coming from Lark?
The [migration guide](https://github.com/jmishra01/Swiftlet/blob/main/lark_migration.md) shows what to change in your grammar and your Python code.
