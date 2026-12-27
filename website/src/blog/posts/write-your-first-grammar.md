---
title: Write your first grammar with a recipe
description: Build a small grammar in Python one line at a time, and use it to double the ingredients of a recipe.
date: 2026-12-27
---
You have a cookie recipe that serves four, and eight people are coming. The ingredients are in a text file:

```
2 cups flour
1 1/2 cups brown sugar, firmly packed
3/4 tsp salt
3 eggs, beaten
```

Doubling four lines by hand is easy. But you have a folder full of recipes, so you decide to write a bit of Python. Each
line seems to be an amount, a unit and an ingredient, so you try `split()`:

```python
for line in ["2 cups flour", "1 1/2 cups brown sugar, firmly packed", "3 eggs, beaten"]:
    print(line.split())
```

```output
['2', 'cups', 'flour']
['1', '1/2', 'cups', 'brown', 'sugar,', 'firmly', 'packed']
['3', 'eggs,', 'beaten']
```

The first line is fine. In the second, the amount is in two pieces, and the unit has moved from position 1 to position 2.
In the third, position 1 isn’t a unit at all. You could add an `if` for each case, but the next recipe may need another
one.

You can still read all of these lines without effort, because they follow a pattern: an amount, sometimes a unit, an
ingredient, sometimes a note. A **grammar** is a way to write that pattern down, and a parser uses it to read the text.

We’ll write one with [Swiftlet](https://pypi.org/project/swiftlet/), a parsing library written in Rust that you can use
from Python. It is inspired by [Lark](https://lark-parser.readthedocs.io/), so if you have used Lark, the grammar will look
familiar. If you haven’t, you don’t need to know it for this article. Install Swiftlet:

```
pip install swiftlet
```

## Start with the easiest line

`2 cups flour` is a number and two words. As a grammar, that is:

```python
from swiftlet import Swiftlet

GRAMMAR = r"""
    start: INT WORD WORD

    %import (INT, WORD, WS)
    %ignore WS
"""

parser = Swiftlet(GRAMMAR, algorithm="lalr", keep_all_tokens=False)
parser.parse("2 cups flour").pretty_print()
```

```output
 start
   2
   cups
   flour
```

There are two kinds of names in a grammar:

- **Terminals**, in uppercase, are the small pieces of text. `INT` is a whole number and `WORD` is a run of letters. Both
  are built in, so `%import` is enough to use them.
- **Rules**, in lowercase, say how the pieces fit together. Parsing begins at the rule called `start`.

`WS` is whitespace, and `%ignore WS` lets it appear between any two pieces. The result is a **tree**: the rule’s name at
the top, and the parts it matched below.

The two options can stay as they are for this article. `algorithm="lalr"` picks a fast parsing method, and
`keep_all_tokens=False` leaves punctuation out of the tree.

## Eggs have no unit

This grammar can’t read `3 eggs`, because it insists on two words. It would also reject `2 cups brown sugar`, which has
three. So the unit has to be optional, and the ingredient can be one or more words:

```python
GRAMMAR = r"""
    start: INT UNIT? item
    item: WORD+

    UNIT: "cups" | "cup" | "tbsp" | "tsp"

    %import (INT, WORD, WS)
    %ignore WS
"""

parser = Swiftlet(GRAMMAR, algorithm="lalr", keep_all_tokens=False)
parser.parse("2 cups brown sugar").pretty_print()
parser.parse("3 eggs").pretty_print()
```

```output
 start
   2
   cups
   item
     brown
     sugar
 start
   3
   item   eggs
```

Three symbols do the work: `?` means optional, `+` means one or more, and `|` means or.

`UNIT` is the first terminal of our own. It lists the units we know, which is how the parser can tell that `cups` is a unit
and `eggs` is not. `item` is our second rule, and it gets its own place in the tree, so `brown sugar` stays together.

## Half a teaspoon

Next come the fractions. An amount can be `2`, `3/4` or `1 1/2`, and the grammar can say just that:

```python
GRAMMAR = r"""
    start: amount UNIT? item
    amount: INT | FRACTION | INT FRACTION
    item: WORD+

    FRACTION: /\d+\/\d+/
    UNIT: "cups" | "cup" | "tbsp" | "tsp"

    %import (INT, WORD, WS)
    %ignore WS
"""

parser = Swiftlet(GRAMMAR, algorithm="lalr", keep_all_tokens=False)
parser.parse("1 1/2 cups brown sugar").pretty_print()
```

```output
 start
   amount
     1
     1/2
   cups
   item
     brown
     sugar
```

`FRACTION` is written as a regular expression, between two slashes: digits, a slash, digits. Regexes work well for small
pieces like this one, and the rules take care of the order.

`amount` holds both parts of `1 1/2`. The unit comes after it, however many parts the amount has.

## The note, and the rest of the recipe

Two things are missing. Some lines end with a comma and a note, and a recipe has more than one line. What we called `start`
until now describes a single line, so it becomes `line`, and the new `start` is one or more of those:

```python
GRAMMAR = r"""
    start: line+
    line: amount UNIT? item note?
    amount: INT | FRACTION | INT FRACTION
    item: WORD+
    note: "," WORD+

    FRACTION: /\d+\/\d+/
    UNIT: "cups" | "cup" | "tbsp" | "tsp"

    %import (INT, WORD, WS)
    %ignore WS
"""

RECIPE = """\
2 cups flour
1 1/2 cups brown sugar, firmly packed
3/4 tsp salt
3 eggs, beaten
"""

parser = Swiftlet(GRAMMAR, algorithm="lalr", keep_all_tokens=False)
parser.parse(RECIPE).pretty_print()
```

```output
 start
   line
     amount   2
     cups
     item   flour
   line
     amount
       1
       1/2
     cups
     item
       brown
       sugar
     note
       firmly
       packed
   line
     amount   3/4
     tsp
     item   salt
   line
     amount   3
     item   eggs
     note   beaten
```

That is the finished grammar. Read it from the top and it describes the recipe: a recipe is some lines, and a line is an
amount, maybe a unit, an item and maybe a note.

`WS` includes line breaks, so the parser doesn’t see where a line ends. It doesn’t need to here: every ingredient begins
with an amount, so a number after a word means that a new one has started.

## Double it

Now for the reason we started. A `Transformer` turns the tree into something else. It has one method per rule, and each
method gets the parts that the rule matched:

```python
from fractions import Fraction
from swiftlet import Transformer

def show(number):
    whole, rest = divmod(number, 1)
    return " ".join(str(part) for part in (whole, rest) if part)

class Double(Transformer):
    def amount(self, child):
        return show(2 * sum(Fraction(part) for part in child))

    def item(self, child):
        return " ".join(child)

    def note(self, child):
        return "(" + " ".join(child) + ")"

    def line(self, child):
        return " ".join(child)

    def start(self, child):
        return "\n".join(child)

print(parser.parse(RECIPE, transformer=Double()))
```

```output
4 cups flour
3 cups brown sugar (firmly packed)
1 1/2 tsp salt
6 eggs (beaten)
```

`amount` adds up its parts and doubles the sum, so `1 1/2` becomes `3`. The other methods only put the words back
together. `show` writes a number the way a recipe does, which is why the salt says `1 1/2` and not `3/2`.

None of these methods looks for a position or checks whether a line has a unit. The grammar has already sorted that out.

## When a line doesn’t fit

Sooner or later, one of your recipes will have a line like this:

```python
try:
    parser.parse("a pinch of salt")
except ValueError as error:
    print(error)
```

```output
Failed to parse at position 0 (line 1, column 1). Expected one of: ["\\d+\\/\\d+", "\\d+"]
a pinch of salt
^
```

The line has no amount, so it isn’t what the grammar describes. You get an error with the position and a list of what could
have come there, `FRACTION` and `INT`, shown as their patterns. With `split()`, you would have had `a` as the amount.

## The symbols we used

| In the grammar | Meaning |
|---|---|
| `name: ...` | A rule, which gets its own place in the tree |
| `NAME: ...` | A terminal, a small piece of text |
| `"cup"` | Exactly this text |
| `/\d+/` | Text that matches a regular expression |
| `a b` | `a`, then `b` |
| `a \| b` | `a` or `b` |
| `a?` | `a` or nothing |
| `a+` | One or more of `a` |
| `%import` | Use a built-in terminal |
| `%ignore` | Skip this text between the pieces |

## What’s next

To learn more about Swiftlet:

- [Playground](/playground/): try a grammar in your browser, with nothing to install.
- [Grammar reference](/grammar/): every rule, terminal and operator the grammar supports.
- [Python package](https://pypi.org/project/swiftlet/): installation, usage and `Transformer` examples.
- [Source on GitHub](https://github.com/jmishra01/Swiftlet): the code and more examples.
