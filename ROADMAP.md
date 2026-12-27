# Swiftlet roadmap

This roadmap lists what we plan to work on next. It has no fixed dates. Each release is listed in the [changelog](CHANGELOG.md), and items move from here to the changelog when they ship. Priorities can change; if you want to help with an item, open an issue first so we can agree on the approach.

## Near term (next 1–2 minor releases)

- **Make the ambiguity example reliable.** `crates/swiftlet/examples/ambiguity_grammar.rs` has a TODO saying it has failed intermittently. Make it deterministic and run it in CI.
- **Make Earley cheaper for short texts.** Since 0.9.0, Earley builds lookup tables sooner. A program that stops soon after can now take up to about 20% longer. Tune when the tables are built.
- **Recover Python parsing speed.** Since 0.9.0, parsing from Python is 2–10% slower than in 0.8.0 for some texts. Bring it back before the Lark comparison numbers are updated.
- **Skip the tree in `parse_with` for Earley.** Earley still builds a tree first for grammars with conflicts, so `parse_with` gives no speed-up there.

## Medium term

- **Better error messages.** Improve messages for grammar conflicts and parse errors, with suggestions for how to fix them.
- **Same behaviour in every language.** Keep the Rust, Python and JavaScript (`swiftlet-js`) bindings on the same grammar behaviour, checked by one shared test suite.
- **Lark feature gaps.** Find the Lark features that users rely on and Swiftlet does not yet have, using [`lark_migration.md`](lark_migration.md) as the guide.
- **Compile-time checks beyond CLR and LALR.** Extend the `grammar!` macro's checks and generated code to more cases where this is possible.

## Longer term

- **A stable API, later.** No 1.0 release is planned yet, so a new minor version can still contain breaking changes. If 1.0 is planned later, define its criteria and list the changes still needed to reach it.
- **More documentation and examples.** Worked examples for real uses such as config files, small languages and log parsing.
