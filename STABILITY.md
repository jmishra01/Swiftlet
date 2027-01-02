# Stability

This page lists which parts of Swiftlet are public promises and which are internal. It applies to the Rust crates `swiftlet` and `swiftlet-macros`. Until a 1.0 release, a new minor version may contain breaking changes; each one is listed under **Changed** in the [changelog](CHANGELOG.md). No 1.0 release is planned yet. The rules below are the plan for when one is.

## Stable (public promise)

These items are part of the public API. Changing or removing them is a breaking change.

**Loading and parsing** (`lib.rs`)
- `Swiftlet::from_str`, `Swiftlet::from_str_with_imports`, `Swiftlet::from_file`, the `FromStr` implementation, `Swiftlet::parser`, `Swiftlet::node_names`, `Swiftlet::check`
- `Parser::parse`, `Parser::parse_with`

**Configuration**
- `ParserConfig`: `new`, `Default`, and the setters `start`, `algorithm`, `ambiguity`, `debug`, `max_memory`, `keep_all_tokens`, `maybe_placeholders`. Its fields are private, so set options only through the setters; a struct literal is not allowed.
- `Algorithm` (Earley, CLR, LALR), `Ambiguity` (resolve, explicit). `Algorithm` and `Ambiguity` are `#[non_exhaustive]`: match them with a `_` arm.

**Results**
- `Ast`: the variants `Tree`, `Token` and `Missing`, and the methods `tree_name`, `as_tree`, `as_token`, `children`, `tree`, `trees_named`, `iter_trees`, `last_child`, `contains_tree`, `inline_text`, `tokens`, `find_tokens`, `find_pred`, `scan_values`, `iter_all`, `iter_subtree`, `pretty_print`, `print`, `drop_deep`, `is_anonymous`, `is_suppressed`, `is_missing`, `span`
- `Token` (re-exported at `swiftlet::Token`): `word`, `terminal`, `start`, `end`, `line`, and its public fields
- `NodeName`: `as_str`, `span`
- `line_column`

**Typed actions** (`actions.rs`)
- The `Actions` trait, `Lexeme`, and `Children`

**Errors** (`error.rs`)
- `SwiftletError` and the variants of `GrammarError`, `LexerError` and `ParseError`. These are `#[non_exhaustive]`: match them with a `_` arm. The text of error messages is not stable; the variants and their fields are. The variants with the details of an error are `#[non_exhaustive]` too, so patterns for them need `..`.
- `SwiftletError`: the methods `hint`, `unexpected`, `expected_names` and `expectation`. What they return can change, like the messages.

**Convenience imports**
- `swiftlet::preclude`

**Grammar language**
- The syntax in [`grammar_reference.md`](grammar_reference.md), including `%import`, `%ignore`, `%left`, `%right`, `%reserve`, `%indent`, `%recover`, rule priorities and aliases.

**Macros** (`swiftlet-macros`)
- The `grammar!` macro and the code it generates for a grammar: the `parser()` and `parse_with` functions and the generated actions trait.

## Internal (may change without notice)

These are not promises. Modules marked "private" are no longer reachable from outside the crate.

- Private modules: `engine`, `parser`, `parser_frontends`, `lexer`, `transform`, `scanner`, `lookahead`, `reserved`, `imports`, `indent`, `recover`, `span`, `node_names`, `macros`, `common`
- `#[doc(hidden)]` modules: `compiled` (the `grammar!` macro's generated code calls it) and `load_grammar` (a benchmark uses it)
- Inside the public `grammar` module, only `Algorithm` is stable. `Rule` and `create_rules` are internal, and they will be made private in a future release.
- `Token.terminal` holds a `Symbol`, which is internal. Its type is not nameable from outside, but its `str` methods on `Token` are stable.
- The functions `describe`, `encode`, `decode` and `parser` in `compiled`, and the types `Description`, `Terminal`, `Pattern`, `Found`, `Lexer`
- The text printed with `debug` set to true

## Not yet decided

- Whether `Ast` should become `#[non_exhaustive]`. That would force a `_` arm in every `match`, including the README example, so it is left as it is.
- The output format of `pretty_print` and `print`
- The Python and npm APIs: they follow the Rust behaviour, which [shared tests](tests/grammar/README.md) check, but their own stability rules are not written yet

## Behaviour that counts as a promise

A change to the following is treated as a breaking change, even if the signature is the same:

- The tree that a grammar produces for a text, including node names, token order and suppressed (`keep_all_tokens` set to false) tokens, and where `Ast::Missing` stands with `maybe_placeholders` set to true
- Which texts are accepted and rejected
- The default values of `ParserConfig`

## Minimum supported Rust version (MSRV)

- The MSRV is Rust **1.88**, set as `rust-version` in each crate's `Cargo.toml`. CI builds the workspace with that version on every change.
- Raising the MSRV is a change to a minor version and is listed under **Changed** in the changelog. Patch releases never raise it.
- The MSRV does not limit newer toolchains: CI also tests the latest stable Rust.
