# Changelog

### Unreleased

These fixes apply to both the Rust crate and the Python package.

### Changed
Some grammars and inputs that were accepted by mistake are now rejected:
- Input left over after a complete parse is an error. It used to be dropped silently.
- `[...]` in a terminal means "optional", as it does in a rule. It used to be a character class; write `"b" | "c"` for that.
- Undefined terminals, unknown `%import` names, duplicate terminals and self-referencing terminals are grammar errors.
- String literals resolve escapes, so `"\n"` is a line break.
- Repeating a rule adds alternatives instead of replacing the first definition.
- Python: token and tree offsets, and `len(token)`, count characters instead of bytes, so `text[token.get_start():token.get_end()]` is the token's text.

### Fixed
- `/a|b/` could skip text before `b`, and alternation leaked out of its part of a terminal (`/a|b/ "c"`).
- Errors show only the line they are on, with the caret under the unexpected text rather than under the last line of the input.
- Errors about leftover input say "Expected the end of the input" instead of listing nothing.
- Rules can match nothing (`start: A?` on empty input).
- Alternatives inside `[...]`, `(...)+` and aliases were joined into one sequence.
- `+`, `*` and `?` in terminals apply to the whole operand, and strings such as `"+"` match literally.
- Terminals that differ only in case (`"a"` and `"A"`) no longer collide, and an alias can be used more than once.
- Inline regexes are Unicode-aware; `/.+/` used to panic.
- Explicit mode builds the parts that trees have in common only once, which is about twice as fast on ambiguous text and much faster on long unambiguous text. The number of trees still grows exponentially.
- `%ignore` accepts regexes, and matches strings literally.
- Literals that start with an underscore, such as `"_"`, are no longer left out of the tree.
- Ranges can be used in rules, and their endpoints are literal.
- Invalid regexes, reversed ranges, negative priorities and missing start rules no longer panic.
- Python: a panic in the Rust core raises an exception instead of ending the process.
- Python: an `AttributeError` raised inside a `Transformer` or `Visitor` method is no longer hidden, and rules without a method no longer print a message.
- Cyclic grammars no longer overflow the stack in explicit mode, and terminals that match nothing no longer loop forever.
- An alias with the same name as a rule no longer removes that rule's parent from the tree.
- CLR follows the documented token order: longest match, then literals, then definition order. Earley now settles equally long matches the same way.
- CLR no longer loops forever when a priority hides a conflict between rules that match nothing.
- When the preferred token leads nowhere, the other matching tokens are tried.
- Earley takes rule priorities into account.
- Building the tree for deeply nested input no longer overflows the stack.
- Loading time no longer doubles with every optional in a rule.
- Python: deeply nested results no longer crash the interpreter. Rust: `Ast::drop_deep` frees such a result without overflowing the stack, and printing or searching it no longer recurses.
- Token line numbers count every line break, and the error caret lines up after full-width characters.
- `CNAME` matches one-character names, and `STRING` and `QUOTE` handle escaped quotes.
- `WS_INLINE` matches only spaces and tabs. It used to match line breaks too.

### Added
- Python: wheels for Intel Macs, ARM Linux, Alpine and older Linux systems, and a source package for everything else.
- Grammars can contain `//` comments, `\` line continuations and a byte order mark.
- Rust: `Parser::check` reports a missing start rule or a CLR conflict without parsing anything. When a Python parser is created, a missing start rule raises an error and a conflict gives a warning.

### Rust: v0.2.3 & Python: v0.2.2 - 2026-06-17

Changes in `v0.2.1..v0.2.2`

### Added

Performance
- CLR Parser - Improve the performance by 10%.


### Rust: v0.2.2 & Python: v0.2.1 - 2026-06-14

Changes in `v0.2.0..v0.2.1`

### Added
Performance
- Leo optimization for Earley parser — Joop Leo's right-recursive optimization reduces parsing time for right-recursive grammars from O(n³) to O(n), dramatically improving throughput on large inputs.
- Tokenizer skip-cache — Introduced TokenProbe and a memoized skip_trajectory in the Tokenizer; the whitespace/ignore skip pass is now computed once per cursor position and reused for every terminal peeked at that position, eliminating redundant regex scans.
- FxHashMap for CLR tables — Replaced std::collections::HashMap with rustc_hash::FxHashMap in CLR StateSymbol, Action, and GoTo tables for faster table lookup during parsing.
- FIRST-set type alias (SymbolSet) — CLR get_first now returns &SymbolSet (an IndexSet-backed alias) instead of &HashSet<Arc<Symbol>>, providing deterministic iteration order in conflict-resolution paths.

Features
- debug flag on ParserConfig — Setting config.debug = true now prints the BNF grammar, canonical LR items, transition table, action table, and goto table to stdout during CLR parser construction (gated behind #[cfg(feature = "debug")]).
- re-parser crate — Added a new internal regex AST parser (crates/re-parser) that computes min_width / max_width for terminal patterns, enabling the lexer to skip provably-too-short and provably-too-long candidates more aggressively.
- Display for Ambiguity — Ambiguity::Resolve and Ambiguity::Explicit now implement Display, printing "resolve" and "explicit" respectively.

Visibility / API hygiene
- Several internal items narrowed from pub to pub(crate) (ParserEngine, fields in engine.rs, load_grammar.rs, clr.rs) to shrink the accidental public surface.

Documentation
- README updated with Crates.io badges.
- Python notebooks (comparison.ipynb, swiftlet.ipynb) updated.
- sql_query_parser example added to crates/swiftlet/examples/.



### v0.2.0 - 2026-04-04

Changes in `v0.1.5..v0.2.0`

### Added
- **Refactored Rust parser construction to use `Swiftlet::from_str(...)` / `Swiftlet::from_file(...)` plus `grammar.parser(...)` instead of direct string/file parser constructors.**
- **File-based Rust grammar loading now returns `SwiftletError::GrammarFileReadError` when the grammar file cannot be read, instead of panicking.**
- Kept the Python-facing constructor API unchanged while updating the bindings to use the new Rust grammar source API internally.
- **Context-aware tokenization support, including parser-guided terminal selection for ambiguous token sets.**
- Revert `LexerMode`, `Swiftlet::tokens(text)`, and `Swiftlet::print_tokens(text)` changes.
- Renamed the public error type from ParserError to SwiftletError. 
- Split error handling into nested domain-specific enums: GrammarError, LexerError, and ParseError. 
- Updated Rust parser, grammar-loading, and transformation paths to return structured SwiftletError variants. 
- Preserved Python-facing error behavior while routing binding errors through the new Rust error hierarchy. 
- Added and updated Rust and Python tests to cover the refactored error structure, including grammar file read failures.


### v0.1.5 - 2026-03-31

Changes in `v0.1.4..v0.1.5`:

### Added

- Terminal priority syntax for grammar terminals, enabling definitions like `TOKEN.10: ...`.
- Public lexer debugging APIs in Rust:
  `Swiftlet::tokens(text)` for structured token inspection.
  `Swiftlet::print_tokens(text)` for human-readable token traces.
- Matching lexer debugging APIs in Python:
  `Swiftlet.tokens(text)` and `Swiftlet.print_tokens(text)`.
- Earley `LexerMode::Dynamic` for parser-guided terminal matching at input offsets.
- Initial Earley `LexerMode::Scannerless` mode.

### Changed

- Added grammar and binding tests covering terminal priority behavior and token-stream debugging.
- Added HTTP and column expression examples.
- Added more lexer tests and token-awareness related parser improvements.
- Added SQL example improvements and import error messaging updates.
- Added Python package metadata homepage URL.
- Exposed `lexer_mode` in the Python bindings with `basic`, `dynamic`, and `scannerless` options.
- Added Rust and Python tests covering contextual terminal parsing with Earley dynamic and scannerless modes.

## Releases

### v0.1.4 - 2026-03-29

Changes in `v0.1.3..v0.1.4`:

#### Added

- Python example support.
- Additional parser and grammar tests.
- Improved grammar loading and parser build error surfacing.

#### Changed

- Removed duplicate terminal definitions.
- Removed default debug behavior.
- Updated versioning and README content.
- Upgraded the Python library packaging/version metadata.

### v0.1.3 - 2026-03-26

Changes in `v0.1.2..v0.1.3`:

#### Added

- Python `gr_*.py` example files.
- `preclude` usage support in Rust examples.
- Improved token priority behavior between overlapping tokens.

#### Changed

- Removed unused modules.
- Upgraded Rust and Python library versions.

### v0.1.2 - 2026-03-25

Changes in `v0.1.1..v0.1.2`:

#### Changed

- Revised installation instructions in the README.
- Simplified the README examples section.
- Bumped package versions for the `0.1.2` release.

### v0.1.1 - 2026-03-25

Changes in `v0.1.0..v0.1.1`:

#### Changed

- Updated CI to use newer macOS runners and removed macOS 13.
- Updated Cargo and Python project configuration.

### v0.1.0 - 2026-03-25

Initial tagged release.

#### Changed

- Refactored the Python package publish workflow.
