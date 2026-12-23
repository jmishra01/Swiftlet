# Benchmarks

Two comparisons that you can run yourself. Speed depends on the grammar, the text and the machine, so measure your own
case before you choose a library.

The numbers below were measured on 23 December 2026 on an Apple M1 Pro with macOS 27.3, with Swiftlet built from the
`main` branch. That is newer than version 0.4.0, which is slower: see [the published version](#the-published-version).

## Swiftlet and Lark, in Python

[`python/compare_lark.py`](python/compare_lark.py) gives both libraries the same grammars and the same texts:
arithmetic, JSON and a small part of SQL.

```bash
pip install ./pyswiftlet -r benchmarks/python/requirements.txt
python benchmarks/python/compare_lark.py
```

- Both build a full tree of Python objects. The trees are checked to be equal before anything is timed.
- Lark runs with `keep_all_tokens=True`, because Swiftlet always keeps all tokens. By default, Lark leaves out tokens
  like `","`, which is less work.
- Each number is the median time of a call. Creating the parser and parsing are timed separately.
- Lark uses its default lexers, except in the last table. Its default for Earley tries more ways to split the text into
  tokens than Swiftlet does, so the last table uses its simpler `basic` lexer.
- Lark is written in Python. Its optional `lark-cython` package makes it faster, and is not measured here.

Swiftlet `main`, Lark 1.3.1, CPython 3.13.13, Darwin arm64

#### LALR

| Grammar | Task | Swiftlet (ms) | Lark (ms) | Swiftlet is |
|---|---|--:|--:|--:|
| Arithmetic | create the parser | 0.095 | 1.088 | 11.4x faster |
| Arithmetic | parse 102 characters | 0.013 | 0.063 | 4.9x faster |
| Arithmetic | parse 25,006 characters | 2.747 | 16.275 | 5.9x faster |
| JSON | create the parser | 0.272 | 2.480 | 9.1x faster |
| JSON | parse 147 characters | 0.016 | 0.083 | 5.2x faster |
| JSON | parse 25,092 characters | 2.206 | 14.651 | 6.6x faster |
| SQL | create the parser | 0.255 | 2.435 | 9.6x faster |
| SQL | parse 123 characters | 0.010 | 0.045 | 4.6x faster |
| SQL | parse 25,002 characters | 1.845 | 11.728 | 6.4x faster |

#### Earley

| Grammar | Task | Swiftlet (ms) | Lark (ms) | Swiftlet is |
|---|---|--:|--:|--:|
| Arithmetic | create the parser | 0.064 | 0.891 | 14.0x faster |
| Arithmetic | parse 102 characters | 0.019 | 1.033 | 53.9x faster |
| Arithmetic | parse 4,002 characters | 0.634 | 41.398 | 65.3x faster |
| JSON | create the parser | 0.196 | 1.694 | 8.7x faster |
| JSON | parse 147 characters | 0.023 | 1.282 | 55.1x faster |
| JSON | parse 4,060 characters | 0.524 | 34.904 | 66.6x faster |
| SQL | create the parser | 0.195 | 1.840 | 9.4x faster |
| SQL | parse 123 characters | 0.013 | 0.729 | 54.3x faster |
| SQL | parse 4,058 characters | 0.394 | 27.978 | 71.0x faster |

#### Earley, basic lexer in Lark

| Grammar | Task | Swiftlet (ms) | Lark (ms) | Swiftlet is |
|---|---|--:|--:|--:|
| Arithmetic | create the parser | 0.063 | 0.879 | 13.9x faster |
| Arithmetic | parse 102 characters | 0.019 | 0.855 | 45.0x faster |
| Arithmetic | parse 4,002 characters | 0.631 | 32.996 | 52.3x faster |
| JSON | create the parser | 0.195 | 1.717 | 8.8x faster |
| JSON | parse 147 characters | 0.023 | 1.087 | 46.8x faster |
| JSON | parse 4,060 characters | 0.523 | 29.100 | 55.7x faster |
| SQL | create the parser | 0.196 | 1.847 | 9.4x faster |
| SQL | parse 123 characters | 0.013 | 0.575 | 43.1x faster |
| SQL | parse 4,058 characters | 0.397 | 22.333 | 56.2x faster |

### The published version

The same comparison with `pip install swiftlet==0.4.0`, for the larger texts:

| Grammar | LALR | Earley |
|---|--:|--:|
| Arithmetic | 3.7x faster | 22.6x faster |
| JSON | 3.9x faster | 20.1x faster |
| SQL | 3.7x faster | 26.1x faster |

## Swiftlet and other Rust libraries

[`rust`](rust) parses 25 KB of JSON with Swiftlet, [chumsky](https://crates.io/crates/chumsky),
[LALRPOP](https://crates.io/crates/lalrpop) and [pest](https://crates.io/crates/pest). All of them produce the same
value, which is checked before anything is timed. For Swiftlet, the time includes turning its tree into that value.

```bash
cd benchmarks/rust
cargo run --release
```

chumsky 0.14.2, LALRPOP 0.23.2, pest 2.9.7, Rust 1.95.0:

| Library | Grammar is read | Time (ms) | Compared with the fastest |
|---|---|--:|--:|
| chumsky | Rust code | 0.214 | 1.0x |
| LALRPOP | while compiling | 0.228 | 1.1x |
| pest | while compiling | 0.365 | 1.7x |
| Swiftlet, LALR | while running | 1.427 | 6.7x |
| Swiftlet, Earley | while running | 2.403 | 11.2x |

Swiftlet is the slowest here. The others build the grammar into your program when it is compiled, while Swiftlet
reads it when your program runs. Choose one of them if the grammar is fixed and speed matters most.
