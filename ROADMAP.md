# Swiftlet roadmap

This roadmap lists what we plan to work on next. It has no fixed dates. Each release is listed in the [changelog](CHANGELOG.md), and items move from here to the changelog when they ship. Priorities can change; if you want to help with an item, open an issue first so we can agree on the approach.

## Near term (next 1–2 minor releases)

All items planned here are done. The next ones will come from the lists below.

## Medium term

- **Better error messages.** Improve messages for grammar conflicts and parse errors, with suggestions for how to fix them.
- **Same behaviour in every language.** Keep the Rust, Python and JavaScript (`swiftlet-js`) bindings on the same grammar behaviour, checked by one shared test suite.
- **Lark feature gaps.** Add the small Lark features that many projects use: more built-in terminals such as `NUMBER`, Python errors with the line and column, `v_args` and `Discard` for transformers, and `#` comments. [Issue 130](https://github.com/jmishra01/Swiftlet/issues/130) has the full list.
- **Compile-time checks beyond CLR and LALR.** Extend the `grammar!` macro's checks and generated code to more cases where this is possible.

## Longer term

- **A stable API, later.** No 1.0 release is planned yet, so a new minor version can still contain breaking changes. If 1.0 is planned later, define its criteria and list the changes still needed to reach it.
- **More documentation and examples.** Worked examples for real uses such as config files, small languages and log parsing.
