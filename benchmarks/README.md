# Benchmarks

Two benchmarks that you can run yourself: a [comparison with Lark in Python](#swiftlet-and-lark-in-python), and the
[speed of Swiftlet in Rust](#swiftlet-in-rust). Speed depends on the grammar, the text and the machine, so measure your
own case.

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

The numbers below were measured on 1 January 2027 on an Apple M1 Pro with macOS 27.3, Lark 1.3.1 and CPython 3.14.10.
Other programs were running, so each time is the lowest of eight runs of the script with `--seconds 0.12`. Swiftlet is
built from `main` after version 0.10.2 (commit `74d1308`), which is not released yet. There are also numbers for
[older versions](#older-versions).

#### LALR

| Grammar | Task | Swiftlet (ms) | Lark (ms) | Swiftlet is |
|---|---|--:|--:|--:|
| Arithmetic | create the parser | 0.071 | 1.112 | 15.7x faster |
| Arithmetic | parse 102 characters | 0.009 | 0.062 | 6.9x faster |
| Arithmetic | parse 25,006 characters | 1.790 | 16.343 | 9.1x faster |
| JSON | create the parser | 0.171 | 2.551 | 14.9x faster |
| JSON | parse 147 characters | 0.011 | 0.083 | 7.5x faster |
| JSON | parse 25,092 characters | 1.393 | 14.621 | 10.5x faster |
| SQL | create the parser | 0.193 | 2.636 | 13.7x faster |
| SQL | parse 123 characters | 0.007 | 0.046 | 6.6x faster |
| SQL | parse 25,002 characters | 1.206 | 11.946 | 9.9x faster |

#### Earley

| Grammar | Task | Swiftlet (ms) | Lark (ms) | Swiftlet is |
|---|---|--:|--:|--:|
| Arithmetic | create the parser | 0.054 | 0.901 | 16.7x faster |
| Arithmetic | parse 102 characters | 0.009 | 1.060 | 117.8x faster |
| Arithmetic | parse 4,002 characters | 0.287 | 40.964 | 142.7x faster |
| JSON | create the parser | 0.135 | 1.740 | 12.9x faster |
| JSON | parse 147 characters | 0.011 | 1.313 | 119.4x faster |
| JSON | parse 4,060 characters | 0.229 | 36.193 | 158.0x faster |
| SQL | create the parser | 0.161 | 1.929 | 12.0x faster |
| SQL | parse 123 characters | 0.007 | 0.750 | 107.1x faster |
| SQL | parse 4,058 characters | 0.196 | 28.297 | 144.4x faster |

#### Earley, basic lexer in Lark

| Grammar | Task | Swiftlet (ms) | Lark (ms) | Swiftlet is |
|---|---|--:|--:|--:|
| Arithmetic | create the parser | 0.054 | 0.901 | 16.7x faster |
| Arithmetic | parse 102 characters | 0.009 | 0.839 | 93.2x faster |
| Arithmetic | parse 4,002 characters | 0.284 | 32.653 | 115.0x faster |
| JSON | create the parser | 0.135 | 1.705 | 12.6x faster |
| JSON | parse 147 characters | 0.011 | 1.087 | 98.8x faster |
| JSON | parse 4,060 characters | 0.226 | 30.132 | 133.3x faster |
| SQL | create the parser | 0.157 | 1.859 | 11.8x faster |
| SQL | parse 123 characters | 0.007 | 0.583 | 83.3x faster |
| SQL | parse 4,058 characters | 0.194 | 22.805 | 117.6x faster |

### Older versions

The same comparison for the larger texts, measured earlier. Versions 0.5.0 and 0.6.0 ran with CPython 3.15.3, and
versions 0.8.0 and 0.9.0 with CPython 3.14.11:

| Grammar | LALR, 0.5.0 | LALR, 0.6.0 | LALR, 0.8.0 | LALR, 0.9.0 | Earley, 0.5.0 | Earley, 0.6.0 | Earley, 0.8.0 | Earley, 0.9.0 |
|---|--:|--:|--:|--:|--:|--:|--:|--:|
| Arithmetic | 6.2x faster | 7.2x faster | 9.5x faster | 9.1x faster | 66.1x faster | 71.7x faster | 141.7x faster | 134.6x faster |
| JSON | 6.9x faster | 8.3x faster | 11.0x faster | 10.5x faster | 72.1x faster | 79.7x faster | 156.4x faster | 149.0x faster |
| SQL | 6.7x faster | 7.9x faster | 10.1x faster | 9.9x faster | 77.1x faster | 81.5x faster | 142.7x faster | 139.6x faster |

## Swiftlet in Rust

Parses generated JSON texts with each algorithm and builds a value from the tree, which is checked before anything is
timed.

```bash
make compare-parsers PARSER=swiftlet
```

This folder is a separate package, not part of the main workspace, so its dependencies do not affect other builds.
Building it needs a C compiler.

### Results

Median times of version 0.9.0 on an Apple M1 Pro with Rust 1.95, on 2026-12-26. Other programs were running:

| Algorithm | 2 KB | 100 KB | 1 MB | Speed at 1 MB |
|---|---|---|---|---|
| LALR | 0.040 ms | 1.714 ms | 17.792 ms | 56.2 MB/s |
| CLR | 0.039 ms | 1.697 ms | 17.604 ms | 56.8 MB/s |
| Earley | 0.039 ms | 1.664 ms | 17.319 ms | 57.8 MB/s |

- JSON is one simple, unambiguous format. The results say nothing about ambiguous grammars, error messages or memory use.
- The time includes building the value and freeing it. Strings keep their escapes.
- Results vary by several percent between runs. Compare only numbers from the same run.
