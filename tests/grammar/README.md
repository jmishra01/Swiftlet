# Shared grammar tests

The Rust crate, the Python package and the npm package run these cases, so that a grammar behaves the same in all three. To
add one, edit a JSON file here. No other file has to change.

| Package | Runner |
|---|---|
| Rust | [`crates/swiftlet/tests/test_shared.rs`](../../crates/swiftlet/tests/test_shared.rs) |
| Python | [`pyswiftlet/tests/test_shared.py`](../../pyswiftlet/tests/test_shared.py) |
| npm | [`swiftlet-js/test/shared.test.js`](../../swiftlet-js/test/shared.test.js) |

Each file is a list of cases:

| Key | Meaning |
|---|---|
| `name` | What the case is about |
| `grammar` | The grammar, as a string or a list of lines |
| `imports` | The names and texts of the grammars that this one imports from. A text is a string or a list of lines |
| `start`, `ambiguity`, `keep_all_tokens`, `maybe_placeholders` | Options of the parser. Without them, the defaults are used |
| `algorithms` | The algorithms to test. Default: all three |
| `conflicts` | The algorithms that report a conflict. They do not parse the texts |
| `texts` | Texts, each with its `tree` or `error`. A tree can come with `positions`. With a list of `errors` next to the `tree`, the text is parsed with `parse_all_errors` |
| `grammar_error` | A part of the message, for a grammar that cannot be used. Such a case has no texts |

- A tree is a list with its name and then its children. A token is an object with the name of the terminal and the text:
  `["add", {"INT": "1"}, {"+": "+"}, {"INT": "2"}]`. A part that is missing in the text, which needs `maybe_placeholders`, is `null`.
- The positions are a list of all trees, each before its children: the name, the text that the rule matched, and the line and
  column where it starts, both counted from 1. A tree that matched no token has `null` and no line or column:
  `[["add", "1 + 2", 1, 1], ["end", null]]`.
- An error has the `line` and the `column`, both counted from 1, what was `unexpected`, what was `expected`, and the `hint` if
  there is one. If it is not about something unexpected, it has the `problem` instead of these two. Columns are also counted in the unit of the language, so keep emoji out of the line before an error.

The runners also check that the offsets and the line of every token fit the text. Each language counts offsets in its own unit:
bytes in Rust, characters in Python and UTF-16 code units in JavaScript. Token lines start at 0 in Rust and Python, and at 1 in
JavaScript.
