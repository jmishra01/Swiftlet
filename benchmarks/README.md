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

The numbers below were measured on 24 December 2026 on an Apple M1 Pro with macOS 27.3, Lark 1.3.1 and CPython 3.15.3.
Other programs were running, so each time is the lowest of eight runs of the script with `--seconds 0.12`. Swiftlet has
the code of version 0.6.0. There are also numbers for [version 0.5.0](#version-050).

#### LALR

| Grammar | Task | Swiftlet (ms) | Lark (ms) | Swiftlet is |
|---|---|--:|--:|--:|
| Arithmetic | create the parser | 0.095 | 1.098 | 11.6x faster |
| Arithmetic | parse 102 characters | 0.012 | 0.067 | 5.6x faster |
| Arithmetic | parse 25,006 characters | 2.454 | 17.763 | 7.2x faster |
| JSON | create the parser | 0.284 | 2.600 | 9.2x faster |
| JSON | parse 147 characters | 0.014 | 0.089 | 6.4x faster |
| JSON | parse 25,092 characters | 1.864 | 15.457 | 8.3x faster |
| SQL | create the parser | 0.268 | 2.520 | 9.4x faster |
| SQL | parse 123 characters | 0.009 | 0.049 | 5.4x faster |
| SQL | parse 25,002 characters | 1.614 | 12.783 | 7.9x faster |

#### Earley

| Grammar | Task | Swiftlet (ms) | Lark (ms) | Swiftlet is |
|---|---|--:|--:|--:|
| Arithmetic | create the parser | 0.063 | 0.931 | 14.8x faster |
| Arithmetic | parse 102 characters | 0.018 | 1.102 | 61.2x faster |
| Arithmetic | parse 4,002 characters | 0.590 | 42.282 | 71.7x faster |
| JSON | create the parser | 0.204 | 1.743 | 8.5x faster |
| JSON | parse 147 characters | 0.021 | 1.383 | 65.9x faster |
| JSON | parse 4,060 characters | 0.466 | 37.158 | 79.7x faster |
| SQL | create the parser | 0.204 | 1.911 | 9.4x faster |
| SQL | parse 123 characters | 0.013 | 0.796 | 61.2x faster |
| SQL | parse 4,058 characters | 0.361 | 29.417 | 81.5x faster |

#### Earley, basic lexer in Lark

| Grammar | Task | Swiftlet (ms) | Lark (ms) | Swiftlet is |
|---|---|--:|--:|--:|
| Arithmetic | create the parser | 0.064 | 0.933 | 14.6x faster |
| Arithmetic | parse 102 characters | 0.018 | 0.929 | 51.6x faster |
| Arithmetic | parse 4,002 characters | 0.589 | 34.258 | 58.2x faster |
| JSON | create the parser | 0.203 | 1.747 | 8.6x faster |
| JSON | parse 147 characters | 0.021 | 1.150 | 54.8x faster |
| JSON | parse 4,060 characters | 0.466 | 30.063 | 64.5x faster |
| SQL | create the parser | 0.205 | 1.932 | 9.4x faster |
| SQL | parse 123 characters | 0.013 | 0.602 | 46.3x faster |
| SQL | parse 4,058 characters | 0.361 | 23.046 | 63.8x faster |

### Version 0.5.0

The same comparison with the code of version 0.5.0, for the larger texts:

| Grammar | LALR | Earley |
|---|--:|--:|
| Arithmetic | 6.2x faster | 66.1x faster |
| JSON | 6.9x faster | 72.1x faster |
| SQL | 6.7x faster | 77.1x faster |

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

Median times of version 0.7.1 on an Apple M1 Pro with Rust 1.95, on 2026-12-24. Other programs were running:

| Parser | 2 KB | 100 KB | 1 MB | Speed at 1 MB |
|---|---|---|---|---|
| swiftlet LALR | 0.048 ms | 2.253 ms | 21.926 ms | 45.6 MB/s |
| swiftlet CLR | 0.048 ms | 2.177 ms | 21.770 ms | 45.9 MB/s |
| swiftlet Earley | 0.049 ms | 2.223 ms | 22.282 ms | 44.9 MB/s |
| winnow | 0.007 ms | 0.341 ms | 3.434 ms | 291.3 MB/s |
| nom | 0.008 ms | 0.390 ms | 3.918 ms | 255.3 MB/s |
| peg | 0.008 ms | 0.377 ms | 3.780 ms | 264.6 MB/s |
| chumsky | 0.016 ms | 0.730 ms | 7.233 ms | 138.3 MB/s |
| lalrpop | 0.034 ms | 0.878 ms | 8.425 ms | 118.7 MB/s |
| pest | 0.033 ms | 1.504 ms | 16.844 ms | 59.4 MB/s |
| lrpar | 0.153 ms | 7.045 ms | 66.656 ms | 15.0 MB/s |
| tree-sitter | 0.173 ms | 8.486 ms | 77.934 ms | 12.8 MB/s |
| rustemo LR | 0.201 ms | 9.395 ms | 88.822 ms | 11.3 MB/s |
| rustemo GLR | 0.739 ms | 314.584 ms | - | - |
| santiago | 1.243 ms | 61.005 ms | 623.115 ms | 1.6 MB/s |
| earlgrey | 2.533 ms | 148.208 ms | 1110.895 ms | 0.9 MB/s |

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
