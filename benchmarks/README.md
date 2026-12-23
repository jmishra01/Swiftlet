# Parser comparison

Compares the speed of Swiftlet with other Rust parser crates. Each one parses the same
generated JSON texts and builds the same value, which is checked before anything is timed.

```bash
make compare-parsers                     # all parsers, takes about a minute after building
make compare-parsers PARSER=swiftlet     # only parsers with "swiftlet" in their name
```

This is a separate package, not part of the main workspace, so its dependencies do not affect
other builds. Building it needs a C compiler for tree-sitter.

## Results

Median times on an Apple M1 Pro with Rust 1.95, on 2026-12-23:

| Parser | 2 KB | 100 KB | 1 MB | Speed at 1 MB |
|---|---|---|---|---|
| swiftlet LALR | 0.079 ms | 3.551 ms | 39.160 ms | 25.5 MB/s |
| swiftlet CLR | 0.079 ms | 3.545 ms | 36.350 ms | 27.5 MB/s |
| swiftlet Earley | 0.144 ms | 6.501 ms | 67.634 ms | 14.8 MB/s |
| winnow | 0.007 ms | 0.336 ms | 3.402 ms | 294.0 MB/s |
| nom | 0.008 ms | 0.381 ms | 3.919 ms | 255.2 MB/s |
| peg | 0.008 ms | 0.376 ms | 3.986 ms | 250.9 MB/s |
| chumsky | 0.016 ms | 0.732 ms | 7.382 ms | 135.5 MB/s |
| lalrpop | 0.033 ms | 0.877 ms | 8.477 ms | 118.0 MB/s |
| pest | 0.032 ms | 1.435 ms | 16.861 ms | 59.3 MB/s |
| lrpar | 0.152 ms | 6.622 ms | 67.000 ms | 14.9 MB/s |
| tree-sitter | 0.169 ms | 7.842 ms | 83.736 ms | 11.9 MB/s |
| rustemo LR | 0.207 ms | 9.229 ms | 98.310 ms | 10.2 MB/s |
| rustemo GLR | 0.739 ms | 231.374 ms | - | - |
| santiago | 1.285 ms | 57.922 ms | 660.922 ms | 1.5 MB/s |
| earlgrey | 2.530 ms | 112.635 ms | 1119.560 ms | 0.9 MB/s |

Swiftlet, santiago and earlgrey take their grammar at runtime. The others were built ahead of
time here, or are written directly in Rust, which allows optimizations that Swiftlet cannot use.

## Reading the results

- JSON is one simple, unambiguous format. The results say nothing about ambiguous grammars,
  error messages or memory use.
- The time includes building the value and freeing it. Strings keep their escapes.
- santiago and earlgrey have tokens that own their text, so they also copy every string.
- tree-sitter also records what it needs to update a tree after an edit.
- rustemo GLR skips the 1 MB text, which takes it more than half a minute per run.
- Results vary by several percent between runs. Compare only numbers from the same run.

## Adding a parser

Add a module to `src/parsers` that turns a text into a `Value`, and list it in `entries` in
`src/main.rs`.

santiago is licensed under the GPL-3.0. That is no problem for running this package, but do not
distribute a compiled binary of it under the MIT license.
