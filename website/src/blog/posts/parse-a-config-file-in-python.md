---
title: Parse a config file in Python
description: Describe a small config format in a grammar and turn it into a dictionary, with types, lists, comments and useful error messages.
date: 2026-12-24
---
Many programs start with a config format that a few calls to `split("=")` can read. Then someone needs a `#` inside a
quoted string, or a list, and the code grows special cases. A grammar describes the whole format in one place, and
Swiftlet does the reading.

This is the format we will parse:

```
# service settings
[server]
host = "127.0.0.1"  # local only
port = 8080
debug = false

[limits]
timeout = 2.5
origins = ["https://a.example", "https://b.example/#top"]
```

Install Swiftlet with `pip install swiftlet`.

## Write the grammar

Start from the top. A file has sections, a section has a header and entries, and an entry has a name and a value:

```example lalr
start: _NL* section*
section: header entry*
header: _OPEN CNAME _CLOSE _NL+
entry: CNAME _EQUALS value _NL+

?value: STRING | DECIMAL | INT | BOOL | list
list: _OPEN [value (_COMMA value)*] _CLOSE

BOOL: "true" | "false"
_OPEN: "["
_CLOSE: "]"
_EQUALS: "="
_COMMA: ","
_NL: NEWLINE

%import (CNAME, STRING, DECIMAL, INT, NEWLINE, WS_INLINE, SH_COMMENT)
%ignore WS_INLINE
%ignore SH_COMMENT
---
[limits]
timeout = 2.5  # seconds
ports = [80, 443]

```

Four things in it are worth a closer look:

- **Names that start with `_` stay out of the tree.** We need the brackets to read the file, but not afterwards.
- **`?value` disappears too.** A rule that starts with `?` is replaced by its child if it has only one, so the tree has
  no `value` nodes.
- **Line breaks matter here**, because they end an entry. That is why the grammar ignores `WS_INLINE`, which is only
  spaces and tabs, and not `WS`.
- **The `#` in a string is safe.** After `=`, the parser looks for a value, and the string is matched as a whole.

## Turn the tree into a dictionary

A `Transformer` has one method per rule. Swiftlet calls it with the list of children, which have been transformed
already, and puts the result in their place:

```python
from swiftlet import Swiftlet, Transformer

GRAMMAR = r"""
start: _NL* section*
section: header entry*
header: _OPEN CNAME _CLOSE _NL+
entry: CNAME _EQUALS value _NL+

?value: STRING | DECIMAL | INT | BOOL | list
list: _OPEN [value (_COMMA value)*] _CLOSE

BOOL: "true" | "false"
_OPEN: "["
_CLOSE: "]"
_EQUALS: "="
_COMMA: ","
_NL: NEWLINE

%import (CNAME, STRING, DECIMAL, INT, NEWLINE, WS_INLINE, SH_COMMENT)
%ignore WS_INLINE
%ignore SH_COMMENT
"""

class ToDict(Transformer):
    def start(self, sections):
        return dict(sections)

    def section(self, children):
        name, *entries = children
        return name, dict(entries)

    def header(self, children):
        return children[0]

    def entry(self, children):
        name, value = children
        return name, value

    def list(self, values):
        return values

to_dict = ToDict({
    "BOOL": lambda word: word == "true",
    "STRING": lambda word: word[1:-1],
})
parser = Swiftlet(GRAMMAR, algorithm="lalr")

def load(text):
    return parser.parse(text + "\n", transformer=to_dict)
```

Methods handle rules, and the dictionary passed to `ToDict` handles terminals. `INT` and `DECIMAL` are not in it, because
Swiftlet converts them to `int` and `float` for you. `load` adds a line break so that the last line does not need one.

Passing the transformer to `parse` is faster than calling it on a finished tree, because the tree is never built.

```python
config = load("""
# service settings
[server]
host = "127.0.0.1"  # local only
port = 8080
debug = false

[limits]
timeout = 2.5
origins = ["https://a.example", "https://b.example/#top"]
""")
print(config["server"])
print(config["limits"])
```

```output
{'host': '127.0.0.1', 'port': 8080, 'debug': False}
{'timeout': 2.5, 'origins': ['https://a.example', 'https://b.example/#top']}
```

The string function only removes the quotes. If your format has escapes such as `\n`, replace it with a function that
handles them.

## Errors come for free

A text that does not match raises a `ParseError`, which is a `ValueError`. It says where it went wrong:

```python
try:
    load("[server]\nport = \n")
except ValueError as error:
    print(error)
```

```output
Failed to parse at position 16 (line 2, column 8): unexpected "\n". Expected BOOL, DECIMAL, INT, STRING or _OPEN.
port = 
       ^
```

To write your own message, or to mark the place in an editor, use `error.line`, `error.column`, `error.unexpected` and
`error.expected`. These attributes and the wording above need version 0.11.0 or later. The
[Python guide](/guides/python/#errors) lists them all.

## Where to go next

Try to add dates or nested tables to the format: a date only needs a terminal and one more alternative in `value`. The
[grammar reference](/grammar/) lists all operators and built-in terminals, and in the [playground](/playground/) you can
see the tree change while you type.
