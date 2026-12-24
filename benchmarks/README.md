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

The numbers below were measured on 24 December 2026 on an Apple M1 Pro with macOS 27.3, Lark 1.3.1 and CPython 3.14.11.
Other programs were running, so each time is the lowest of eight runs of the script with `--seconds 0.12`. Swiftlet is
version 0.8.0. There are also numbers for [older versions](#older-versions).

#### LALR

| Grammar | Task | Swiftlet (ms) | Lark (ms) | Swiftlet is |
|---|---|--:|--:|--:|
| Arithmetic | create the parser | 0.076 | 1.144 | 15.1x faster |
| Arithmetic | parse 102 characters | 0.009 | 0.068 | 7.6x faster |
| Arithmetic | parse 25,006 characters | 1.851 | 17.624 | 9.5x faster |
| JSON | create the parser | 0.193 | 2.597 | 13.5x faster |
| JSON | parse 147 characters | 0.011 | 0.090 | 8.2x faster |
| JSON | parse 25,092 characters | 1.421 | 15.631 | 11.0x faster |
| SQL | create the parser | 0.198 | 2.574 | 13.0x faster |
| SQL | parse 123 characters | 0.007 | 0.050 | 7.1x faster |
| SQL | parse 25,002 characters | 1.250 | 12.667 | 10.1x faster |

#### Earley

| Grammar | Task | Swiftlet (ms) | Lark (ms) | Swiftlet is |
|---|---|--:|--:|--:|
| Arithmetic | create the parser | 0.043 | 0.955 | 22.2x faster |
| Arithmetic | parse 102 characters | 0.009 | 1.073 | 119.2x faster |
| Arithmetic | parse 4,002 characters | 0.301 | 42.663 | 141.7x faster |
| JSON | create the parser | 0.112 | 1.813 | 16.2x faster |
| JSON | parse 147 characters | 0.011 | 1.363 | 123.9x faster |
| JSON | parse 4,060 characters | 0.237 | 37.067 | 156.4x faster |
| SQL | create the parser | 0.129 | 2.004 | 15.5x faster |
| SQL | parse 123 characters | 0.007 | 0.793 | 113.3x faster |
| SQL | parse 4,058 characters | 0.203 | 28.958 | 142.7x faster |

#### Earley, basic lexer in Lark

| Grammar | Task | Swiftlet (ms) | Lark (ms) | Swiftlet is |
|---|---|--:|--:|--:|
| Arithmetic | create the parser | 0.043 | 0.944 | 22.0x faster |
| Arithmetic | parse 102 characters | 0.009 | 0.908 | 100.9x faster |
| Arithmetic | parse 4,002 characters | 0.299 | 34.363 | 114.9x faster |
| JSON | create the parser | 0.112 | 1.832 | 16.4x faster |
| JSON | parse 147 characters | 0.011 | 1.143 | 103.9x faster |
| JSON | parse 4,060 characters | 0.236 | 30.028 | 127.2x faster |
| SQL | create the parser | 0.130 | 1.984 | 15.3x faster |
| SQL | parse 123 characters | 0.007 | 0.610 | 87.1x faster |
| SQL | parse 4,058 characters | 0.203 | 22.868 | 112.7x faster |

### Older versions

The same comparison for the larger texts, measured earlier with CPython 3.15.3:

| Grammar | LALR, 0.5.0 | LALR, 0.6.0 | Earley, 0.5.0 | Earley, 0.6.0 |
|---|--:|--:|--:|--:|
| Arithmetic | 6.2x faster | 7.2x faster | 66.1x faster | 71.7x faster |
| JSON | 6.9x faster | 8.3x faster | 72.1x faster | 79.7x faster |
| SQL | 6.7x faster | 7.9x faster | 77.1x faster | 81.5x faster |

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

Median times of version 0.8.0 on an Apple M1 Pro with Rust 1.95, on 2026-12-24. Other programs were running:

| Parser | 2 KB | 100 KB | 1 MB | Speed at 1 MB |
|---|---|---|---|---|
| swiftlet LALR | 0.046 ms | 2.013 ms | 20.558 ms | 48.7 MB/s |
| swiftlet CLR | 0.046 ms | 2.021 ms | 20.848 ms | 48.0 MB/s |
| swiftlet Earley | 0.045 ms | 1.963 ms | 20.285 ms | 49.3 MB/s |
| winnow | 0.007 ms | 0.325 ms | 3.305 ms | 302.6 MB/s |
| nom | 0.008 ms | 0.367 ms | 3.712 ms | 269.4 MB/s |
| peg | 0.008 ms | 0.367 ms | 3.652 ms | 273.9 MB/s |
| chumsky | 0.017 ms | 0.712 ms | 7.078 ms | 141.3 MB/s |
| lalrpop | 0.035 ms | 0.830 ms | 8.184 ms | 122.2 MB/s |
| pest | 0.034 ms | 1.397 ms | 15.894 ms | 62.9 MB/s |
| lrpar | 0.163 ms | 6.479 ms | 64.923 ms | 15.4 MB/s |
| tree-sitter | 0.183 ms | 7.458 ms | 76.339 ms | 13.1 MB/s |
| rustemo LR | 0.246 ms | 8.356 ms | 87.855 ms | 11.4 MB/s |
| rustemo GLR | 0.930 ms | 205.038 ms | - | - |
| santiago | 1.630 ms | 56.669 ms | 614.317 ms | 1.6 MB/s |
| earlgrey | 3.034 ms | 107.644 ms | 1054.420 ms | 0.9 MB/s |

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
