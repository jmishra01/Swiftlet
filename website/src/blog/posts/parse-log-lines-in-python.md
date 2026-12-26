---
title: The log line that split() couldn’t read
description: Why split() and regex struggle with log lines, and how a short grammar in Python handles them.
date: 2026-12-26
---
Say a support message comes in: Bob Smith can’t log in. You open the log, and somewhere among thousands of lines is this
one:

```
2026-12-26 10:15:02 ERROR [auth] "Login failed for bob smith" user_id=42 reason="bad password"
```

You don’t want to read thousands of lines yourself, so you write some Python. The first thing to try is `split()`:

```output
['2026-12-26', '10:15:02', 'ERROR', '[auth]', '"Login', 'failed', 'for', 'bob', 'smith"', 'user_id=42', 'reason="bad', 'password"']
```

The message comes out in five pieces and `reason` in two, because `split()` cuts at every space, including the ones
inside quotes. The line has a **pattern**, and `split()` knows nothing about it.

A regex is the next thing to try. You can write one that matches the line, but look at what it keeps from the
`key=value` pairs:

```python
import re

line = '2026-12-26 10:15:02 ERROR [auth] "Login failed" user_id=42 reason="bad password"'
m = re.match(r'(\S+ \S+) (\w+) \[(\w+)\] "([^"]*)"(?: (\w+)=("[^"]*"|\S+))*', line)
print(m.groups()[-2:])
```

```output
('reason', '"bad password"')
```

`user_id` is missing, because a repeated group keeps only its last match. You would need a second regex for the pairs.
And if a line doesn’t match, you get `None`, which doesn’t tell you why.

A parser works differently: you describe what a line looks like, and it does the matching.
[Swiftlet](https://pypi.org/project/swiftlet/) is a parsing library written in Rust with Python bindings. It is inspired
by [Lark](https://lark-parser.readthedocs.io/), so if you have used Lark, the grammar style will be familiar. Install it:

```
pip install swiftlet
```

## Teaching Python to read your log

### First, when and how bad

Start with the date, the time and the level. Each gets a name and a pattern. These are called **terminals**:

```python
from swiftlet import Swiftlet

TERMINALS = r"""
    DATE: /\d{4}-\d{2}-\d{2}/
    TIME: /\d{2}:\d{2}:\d{2}/
    LEVEL: "INFO" | "WARN" | "ERROR"
    NAME: /[a-z_]+/

    %import (INT, STRING, WS)
    %ignore WS
"""

GRAMMAR = "start: DATE TIME LEVEL\n" + TERMINALS

parser = Swiftlet(GRAMMAR, algorithm="lalr", keep_all_tokens=False)
parser.parse("2026-12-26 10:15:02 ERROR").pretty_print()
```

```output
 start
   2026-12-26
   10:15:02
   ERROR
```

`algorithm="lalr"` picks a fast parser that suits a fixed format like this one. `keep_all_tokens=False` leaves literal
strings such as `"["` out of the tree.

### Then, who and what

Next, add the service name in brackets and the quoted message:

```python
GRAMMAR = 'start: DATE TIME LEVEL "[" NAME "]" STRING\n' + TERMINALS

parser = Swiftlet(GRAMMAR, algorithm="lalr", keep_all_tokens=False)
parser.parse('2026-12-26 10:15:02 ERROR [auth] "Login failed for bob smith"').pretty_print()
```

```output
 start
   2026-12-26
   10:15:02
   ERROR
   auth
   "Login failed for bob smith"
```

The message stays in one piece this time. `STRING` is a ready-made terminal for quoted text.

### Finally, the details

That leaves the `key=value` pairs, where the regex had trouble. A line can have any number of them, including none, and
`pair*` says exactly that:

```python
GRAMMAR = r'''
    start: DATE TIME LEVEL "[" NAME "]" STRING pair*
    pair: NAME "=" value
    ?value: INT | STRING | NAME
''' + TERMINALS

parser = Swiftlet(GRAMMAR, algorithm="lalr", keep_all_tokens=False)
line = '2026-12-26 10:15:02 ERROR [auth] "Login failed for bob smith" user_id=42 reason="bad password"'
parser.parse(line).pretty_print()
```

Both pairs are in the tree, `user_id` included:

```output
 start
   2026-12-26
   10:15:02
   ERROR
   auth
   "Login failed for bob smith"
   pair
     user_id
     42
   pair
     reason
     "bad password"
```

## Now you can ask questions

A dictionary is easier to search than a tree. A `Transformer` builds one from each line, with one method per rule:

```python
from swiftlet import Transformer

def unquote(v):
    return v[1:-1] if isinstance(v, str) and v.startswith('"') else v

class ToRecord(Transformer):
    def pair(self, child):
        key, value = child
        return key, unquote(value)

    def start(self, child):
        date, time, level, service, message, *pairs = child
        return {"time": f"{date} {time}", "level": level, "service": service,
                "message": unquote(message), **dict(pairs)}

parser = Swiftlet(GRAMMAR, algorithm="lalr", keep_all_tokens=False)
line = '2026-12-26 10:15:02 ERROR [auth] "Login failed for bob smith" user_id=42 reason="bad password"'
print(parser.parse(line, transformer=ToRecord()))
```

```output
{'time': '2026-12-26 10:15:02', 'level': 'ERROR', 'service': 'auth', 'message': 'Login failed for bob smith', 'user_id': 42, 'reason': 'bad password'}
```

Now you can answer support: it was user 42, with a bad password. `user_id` is already an `int`, so you can compare it
without converting it.

## The line that didn’t fit

Next, run the whole file. Parse one line at a time, so a bad line is reported and the rest still load:

```python
LOG = """\
2026-12-26 10:14:58 INFO [web] "Request served" status=200 ms=12
2026-12-26 10:15:02 ERROR [auth] "Login failed for bob smith" user_id=42 reason="bad password"
2026-12-26 10:15:07 WARN [web] "Slow request" status=200 ms=1840
2026-12-26 10:15:09 ERROR [db] connection lost
"""

records = []
for number, text in enumerate(LOG.splitlines(), 1):
    try:
        records.append(parser.parse(text, transformer=ToRecord()))
    except ValueError as error:
        # The first line of the message lists what was expected; show where it stopped.
        where = "\n".join(str(error).splitlines()[1:])
        print(f"line {number}: could not parse\n{where}")

print([r["message"] for r in records if r["level"] == "ERROR"])
print([r["message"] for r in records if r.get("ms", 0) > 1000])
```

```output
line 4: could not parse
2026-12-26 10:15:09 ERROR [db] connection lost
                               ^
['Login failed for bob smith']
['Slow request']
```

The rejected line says `connection lost`, from the database. Its message has no quotes, so it doesn’t fit the pattern and
isn’t in the list of errors. Check rejected lines, because some of them matter. The caret shows where parsing stopped.

## The full script

Here is everything in one file. Save it as `log_parser.py`:

```python
from swiftlet import Swiftlet, Transformer

GRAMMAR = r'''
    start: DATE TIME LEVEL "[" NAME "]" STRING pair*
    pair: NAME "=" value
    ?value: INT | STRING | NAME

    DATE: /\d{4}-\d{2}-\d{2}/
    TIME: /\d{2}:\d{2}:\d{2}/
    LEVEL: "INFO" | "WARN" | "ERROR"
    NAME: /[a-z_]+/

    %import (INT, STRING, WS)
    %ignore WS
'''

LOG = """\
2026-12-26 10:14:58 INFO [web] "Request served" status=200 ms=12
2026-12-26 10:15:02 ERROR [auth] "Login failed for bob smith" user_id=42 reason="bad password"
2026-12-26 10:15:07 WARN [web] "Slow request" status=200 ms=1840
2026-12-26 10:15:09 ERROR [db] connection lost
"""

def unquote(v):
    return v[1:-1] if isinstance(v, str) and v.startswith('"') else v

class ToRecord(Transformer):
    def pair(self, child):
        key, value = child
        return key, unquote(value)

    def start(self, child):
        date, time, level, service, message, *pairs = child
        return {"time": f"{date} {time}", "level": level, "service": service,
                "message": unquote(message), **dict(pairs)}

parser = Swiftlet(GRAMMAR, algorithm="lalr", keep_all_tokens=False)

records = []
for number, text in enumerate(LOG.splitlines(), 1):
    try:
        records.append(parser.parse(text, transformer=ToRecord()))
    except ValueError as error:
        # The first line of the message lists what was expected; show where it stopped.
        where = "\n".join(str(error).splitlines()[1:])
        print(f"line {number}: could not parse\n{where}")

print([r["message"] for r in records if r["level"] == "ERROR"])
print([r["message"] for r in records if r.get("ms", 0) > 1000])
```

## What’s next

To learn more about Swiftlet:

- [Playground](/playground/): try a grammar in your browser, with nothing to install.
- [Grammar reference](/grammar/): every rule, terminal and operator the grammar supports.
- [Python package](https://pypi.org/project/swiftlet/): installation, usage and `Transformer` examples.
- [Source on GitHub](https://github.com/jmishra01/Swiftlet): the code and more examples.
