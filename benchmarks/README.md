# Benchmarks

Two comparisons that you can run yourself: with [Lark in Python](#swiftlet-and-lark-in-python), and with
[other Rust parsers](#swiftlet-and-other-rust-parsers). Speed depends on the grammar, the text and the machine, so
measure your own case before you choose a library.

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
- The script prints the median time of a call. Creating the parser and parsing are timed separately.
- Lark uses its default lexers, except in the last table. Its default for Earley tries more ways to split the text into
  tokens than Swiftlet does, so the last table uses its simpler `basic` lexer.
- Lark is written in Python. Its optional `lark-cython` package makes it faster, and is not measured here.

The numbers below were measured on 26 December 2026 on an Apple M1 Pro with macOS 27.3, Lark 1.3.1 and CPython 3.14.11.
Other programs were running, so each time is the lowest of eight runs of the script with `--seconds 0.12`. Swiftlet is
version 0.9.0. There are also numbers for [older versions](#older-versions).

#### LALR

| Grammar | Task | Swiftlet (ms) | Lark (ms) | Swiftlet is |
|---|---|--:|--:|--:|
| Arithmetic | create the parser | 0.058 | 1.124 | 19.4x faster |
| Arithmetic | parse 102 characters | 0.009 | 0.067 | 7.4x faster |
| Arithmetic | parse 25,006 characters | 1.896 | 17.246 | 9.1x faster |
| JSON | create the parser | 0.149 | 2.527 | 17.0x faster |
| JSON | parse 147 characters | 0.011 | 0.088 | 8.0x faster |
| JSON | parse 25,092 characters | 1.450 | 15.260 | 10.5x faster |
| SQL | create the parser | 0.166 | 2.507 | 15.1x faster |
| SQL | parse 123 characters | 0.007 | 0.049 | 7.0x faster |
| SQL | parse 25,002 characters | 1.274 | 12.609 | 9.9x faster |

#### Earley

| Grammar | Task | Swiftlet (ms) | Lark (ms) | Swiftlet is |
|---|---|--:|--:|--:|
| Arithmetic | create the parser | 0.043 | 0.930 | 21.6x faster |
| Arithmetic | parse 102 characters | 0.009 | 1.053 | 117.0x faster |
| Arithmetic | parse 4,002 characters | 0.305 | 41.047 | 134.6x faster |
| JSON | create the parser | 0.112 | 1.808 | 16.1x faster |
| JSON | parse 147 characters | 0.011 | 1.359 | 123.5x faster |
| JSON | parse 4,060 characters | 0.241 | 35.902 | 149.0x faster |
| SQL | create the parser | 0.130 | 1.959 | 15.1x faster |
| SQL | parse 123 characters | 0.007 | 0.777 | 111.0x faster |
| SQL | parse 4,058 characters | 0.204 | 28.476 | 139.6x faster |

#### Earley, basic lexer in Lark

| Grammar | Task | Swiftlet (ms) | Lark (ms) | Swiftlet is |
|---|---|--:|--:|--:|
| Arithmetic | create the parser | 0.043 | 0.932 | 21.7x faster |
| Arithmetic | parse 102 characters | 0.009 | 0.901 | 100.1x faster |
| Arithmetic | parse 4,002 characters | 0.303 | 33.802 | 111.6x faster |
| JSON | create the parser | 0.112 | 1.785 | 15.9x faster |
| JSON | parse 147 characters | 0.012 | 1.118 | 93.2x faster |
| JSON | parse 4,060 characters | 0.242 | 29.385 | 121.4x faster |
| SQL | create the parser | 0.129 | 1.943 | 15.1x faster |
| SQL | parse 123 characters | 0.007 | 0.589 | 84.1x faster |
| SQL | parse 4,058 characters | 0.205 | 22.869 | 111.6x faster |

### Older versions

The same comparison for the larger texts, measured earlier. Versions 0.5.0 and 0.6.0 ran with CPython 3.15.3, and
version 0.8.0 with CPython 3.14.11:

| Grammar | LALR, 0.5.0 | LALR, 0.6.0 | LALR, 0.8.0 | Earley, 0.5.0 | Earley, 0.6.0 | Earley, 0.8.0 |
|---|--:|--:|--:|--:|--:|--:|
| Arithmetic | 6.2x faster | 7.2x faster | 9.5x faster | 66.1x faster | 71.7x faster | 141.7x faster |
| JSON | 6.9x faster | 8.3x faster | 11.0x faster | 72.1x faster | 79.7x faster | 156.4x faster |
| SQL | 6.7x faster | 7.9x faster | 10.1x faster | 77.1x faster | 81.5x faster | 142.7x faster |

## Swiftlet and other Rust parsers

Compares the speed of Swiftlet with other Rust parser crates. Each one parses the same
generated JSON texts and builds the same value, which is checked before anything is timed.

```bash
make compare-parsers                     # all parsers, takes about a minute after building
make compare-parsers PARSER=swiftlet     # only parsers with "swiftlet" in their name
```

This folder is a separate package, not part of the main workspace, so its dependencies do not affect
other builds. Building it needs a C compiler for tree-sitter.

### Results

Median times of version 0.9.0 on an Apple M1 Pro with Rust 1.95, on 2026-12-26. Other programs were running:

| Parser | 2 KB | 100 KB | 1 MB | Speed at 1 MB |
|---|---|---|---|---|
| swiftlet LALR | 0.040 ms | 1.714 ms | 17.792 ms | 56.2 MB/s |
| swiftlet CLR | 0.039 ms | 1.697 ms | 17.604 ms | 56.8 MB/s |
| swiftlet Earley | 0.039 ms | 1.664 ms | 17.319 ms | 57.8 MB/s |
| winnow | 0.007 ms | 0.315 ms | 3.221 ms | 310.6 MB/s |
| nom | 0.008 ms | 0.364 ms | 3.704 ms | 270.0 MB/s |
| peg | 0.008 ms | 0.358 ms | 3.560 ms | 280.9 MB/s |
| chumsky | 0.016 ms | 0.701 ms | 6.974 ms | 143.4 MB/s |
| lalrpop | 0.032 ms | 0.812 ms | 7.935 ms | 126.0 MB/s |
| pest | 0.032 ms | 1.378 ms | 15.776 ms | 63.4 MB/s |
| lrpar | 0.149 ms | 6.378 ms | 63.835 ms | 15.7 MB/s |
| tree-sitter | 0.165 ms | 7.349 ms | 75.351 ms | 13.3 MB/s |
| rustemo LR | 0.189 ms | 8.241 ms | 86.526 ms | 11.6 MB/s |
| rustemo GLR | 0.687 ms | 208.519 ms | - | - |
| santiago | 1.196 ms | 55.403 ms | 606.739 ms | 1.6 MB/s |
| earlgrey | 2.408 ms | 106.339 ms | 1042.704 ms | 1.0 MB/s |

Swiftlet, santiago and earlgrey take their grammar at runtime. The others were built ahead of
time here, or are written directly in Rust, which allows optimizations that Swiftlet cannot use.

### Reading the results

- JSON is one simple, unambiguous format. The results say nothing about ambiguous grammars,
  error messages or memory use.
- The time includes building the value and freeing it. Strings keep their escapes.
- santiago and earlgrey have tokens that own their text, so they also copy every string.
- tree-sitter also records what it needs to update a tree after an edit.
- rustemo GLR skips the 1 MB text, which takes it more than half a minute per run.
- Results vary by several percent between runs. Compare only numbers from the same run.

### Adding a parser

Add a module to `src/parsers` that turns a text into a `Value`, and list it in `entries` in
`src/main.rs`.

santiago is licensed under the GPL-3.0. That is no problem for running this package, but do not
distribute a compiled binary of it under the MIT license.
