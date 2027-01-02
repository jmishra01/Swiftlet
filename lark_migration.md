# Migrating from Lark

This guide is for Python projects that use [Lark](https://github.com/lark-parser/lark) and want to try Swiftlet. The
grammar languages are close, and many rules work unchanged. The API and the trees differ in ways you need to know about.

It was checked with Lark 1.3.1 and Swiftlet 0.4.0.

## Check this first

Stay with Lark if you depend on one of these, because Swiftlet has no equivalent:

- Custom lexers, `postlex` for anything other than indentation, `lexer_callbacks` or parsing something other than text
- `%extend`, `%override` or `%declare`
- The interactive parser, or a function for `on_error`. To find all syntax errors, there is [`%recover`](#all-errors-of-a-text)
- Stand-alone generated parsers, or the CYK algorithm
- More than one start rule in the same parser

## A complete example

A calculator in Lark:

```python
from lark import Lark, Transformer, v_args

GRAMMAR = r"""
?start: sum
?sum: product
    | sum "+" product -> add
    | sum "-" product -> sub
?product: atom
    | product "*" atom -> mul
    | product "/" atom -> div
?atom: NUMBER -> number
    | "-" atom -> neg
    | "(" sum ")"

%import common.NUMBER
%import common.WS
%ignore WS
"""

@v_args(inline=True)
class Calculate(Transformer):
    def number(self, token): return float(token)
    def neg(self, value): return -value
    def add(self, left, right): return left + right
    def sub(self, left, right): return left - right
    def mul(self, left, right): return left * right
    def div(self, left, right): return left / right

parser = Lark(GRAMMAR, parser="lalr")
result = Calculate().transform(parser.parse("2 * (3 + 4) - -1"))
```

The same calculator in Swiftlet:

```python
from swiftlet import Swiftlet, Transformer

GRAMMAR = r"""
?start: sum
?sum: product
    | sum _PLUS product -> add
    | sum _MINUS product -> sub
?product: atom
    | product _STAR atom -> mul
    | product _SLASH atom -> div
?atom: NUMBER -> number
    | _MINUS atom -> neg
    | _LPAR sum _RPAR

_PLUS: "+"
_MINUS: "-"
_STAR: "*"
_SLASH: "/"
_LPAR: "("
_RPAR: ")"

%import (NUMBER, WS)
%ignore WS
"""

class Calculate(Transformer):
    def number(self, children): return float(children[0])
    def neg(self, children): return -children[0]
    def add(self, children): return children[0] + children[1]
    def sub(self, children): return children[0] - children[1]
    def mul(self, children): return children[0] * children[1]
    def div(self, children): return children[0] / children[1]

parser = Swiftlet(GRAMMAR, algorithm="lalr")
result = Calculate()(parser.parse("2 * (3 + 4) - -1"))
```

Three things changed: tokens to leave out have a name that starts with `_`, the imports have no `common.`, and the methods
get a list. The next sections explain each of them. Importing `NUMBER` needs 0.11.0.

## Grammar

### Swiftlet keeps all tokens by default

This is the difference that affects most grammars. Lark leaves out strings such as `"("` unless you set
`keep_all_tokens=True`. Swiftlet keeps them unless you set `keep_all_tokens=False`:

| Grammar | Text | Children in Lark | Children in Swiftlet |
|---|---|---|---|
| `pair: KEY ":" VALUE` | `a:1` | `a`, `1` | `a`, `:`, `1` |

Since 0.7.0, `Swiftlet(grammar, keep_all_tokens=False)` leaves strings out as Lark does, so most rules need no change.
One difference remains: if the grammar also defines a keyword under its own name, such as `IF: "if"`, then `"if"` in a
rule stays in the tree. Lark leaves it out.

Since 0.12.0, `!rule` keeps the strings of one rule, as in Lark. The exception is a terminal whose name starts with `_`:
Swiftlet always leaves it out, and Lark keeps it in such a rule.

In older versions, or to leave out only some tokens, define a terminal whose name starts with `_` and use that instead
of the string:

```
pair: KEY _COLON VALUE
_COLON: ":"
```

This matters most for rules that start with `?`. They are replaced by their child only if they have exactly one, and
tokens count. With `?atom: NUMBER | "(" sum ")"`, Swiftlet keeps an `atom` with three children for `(1)`. With `_LPAR`
and `_RPAR`, it returns the `sum` inside, as Lark does.

Otherwise, you can keep the strings and change the positions in your transformer. For `sum "+" product`, the right side
is then `children[2]`.

### Imports

Built-in terminals have no `common.` in front, and cannot be renamed with `->`:

| Lark | Swiftlet |
|---|---|
| `%import common.INT` | `%import INT` |
| `%import common (INT, WS)` | `%import (INT, WS)` |
| `%import common.INT -> NUM` | `%import INT` and `NUM: INT` |

Since 0.14.0, rules and terminals can come from other grammar files, without the dot in front. They cannot be renamed:

| Lark | Swiftlet |
|---|---|
| `%import .numbers (INT, expr)` | `%import numbers (INT, expr)` |
| `%import .numbers.expr` | `%import numbers (expr)` |

Swiftlet reads `numbers.g` or `numbers.gmr` in the folder of the grammar, so rename the files that end in `.lark`. For a
grammar in a string, pass the others with `imports={"numbers": ...}`. As in Lark, rules and terminals that are not in the
list get a prefix, such as `numbers__digit`. Two things differ:

- Names after `->` and built-in terminals get no prefix: `-> add` stays `add`, where Lark has `numbers__add`.
- If `numbers` itself imports from `digits`, the prefix is `digits__`, where Lark has `numbers__digits__`.

Paths with several parts, such as `.folder.numbers`, are not supported.

`CNAME`, `WORD`, `LCASE_LETTER`, `UCASE_LETTER`, `WS`, `WS_INLINE`, `NEWLINE`, `CR`, `LF` and
`SH_COMMENT` have the same names. Be careful with these, which have the same name and a different meaning:

| Terminal | Lark | Swiftlet |
|---|---|---|
| `SIGNED_INT` | the sign is optional | the sign is required |
| `DECIMAL` | also matches `1.` and `.5` | needs digits on both sides |
| `HEXDIGIT` | one digit | one or more digits |
| `INT`, `DIGIT` | only `0` to `9` | also digits of other scripts, such as `٣` |

Since 0.11.0, Swiftlet also has `NUMBER`, `SIGNED_NUMBER`, `FLOAT`, `SIGNED_FLOAT`, `LETTER`, `ESCAPED_STRING`,
`CPP_COMMENT`, `C_COMMENT` and `SQL_COMMENT`, which match the same texts as in Lark. In older versions, `ESCAPED_STRING` is
called `STRING`, and the others have to be defined in your grammar.

### Syntax that needs rewriting

| Lark | Swiftlet |
|---|---|
| `x:` (a rule that is empty) | `x: \|` |
| `/(?<=a)b/` (looks behind the token) | not supported, change the grammar |

These work as in Lark: `|`, `*`, `+`, `?`, `(...)`, `->`, `?rule`, `_rule`, `"a".."z"`, `"text"i`, the flags `imsux`,
priorities such as `NAME.2` and `%ignore`.

Since 0.12.0, `# comment`, empty alternatives such as `x: | B` and `!rule` work as well. In older versions, write
`// comment` and `x: B?`, and give a string that `!rule` should keep a name: `rule: A` and `A: "a"`.

Since 0.10.1, counts such as `A~3` and `A~1..3` and templates such as `_sep{item, ","}` work as well. In older versions, write
them out.

`[...]` accepts the same text. If the part is missing, Lark puts `None` in the tree, and Swiftlet does so with
`maybe_placeholders=True`. Without this option, which needs 0.14.0, it puts nothing. The
[grammar reference](grammar_reference.md#parts-that-are-missing) shows what the trees look like. In older versions, write the
two cases as separate alternatives with their own `->` name. Lark rejects grammars such as `[A] [A]`, where two parts can
match the same text, and Swiftlet gives the text to the first one.

### Keywords and names

Since 0.6.0, a keyword does not split a longer name, as with Lark's LALR parser. With this grammar, both
read `iffy` as one name, and `if y` as the keyword and a name:

```
start: "if" NAME | NAME
NAME: /[a-z]+/
%ignore " "
```

Up to 0.5.0, Swiftlet prefers a string in a rule even if a regex matches more text, so it reads `iffy` as `if` and `fy`.
If you use one of these versions, give the keyword a name, and the longer match is used:

```
start: IF NAME | NAME
IF: "if"
NAME: /[a-z]+/
%ignore " "
```

If a text does not parse with the keyword, Swiftlet tries it as a name. So in the grammar above, `if if` is the
keyword and a name. Since 0.13.0, the line `%reserve NAME` keeps all keywords of the grammar out of `NAME`. Lark does not know
this line.

### Indentation

Since 0.14.0, `%indent` takes the place of `Indenter`, `postlex` and `%declare`. In Lark:

```python
class Blocks(Indenter):
    NL_type = "_NL"
    OPEN_PAREN_types = ["LPAR"]
    CLOSE_PAREN_types = ["RPAR"]
    INDENT_type = "_INDENT"
    DEDENT_type = "_DEDENT"
    tab_len = 8

parser = Lark(grammar, parser="lalr", postlex=Blocks())  # the grammar has: %declare _INDENT _DEDENT
```

In Swiftlet, one line of the grammar says the same:

```
%indent _NL _INDENT _DEDENT inside "(" ")"
```

```python
parser = Swiftlet(grammar, algorithm="lalr")
```

It works with `lalr` and `clr`. These things differ from Lark:

| | Lark | Swiftlet |
|---|---|---|
| Blank lines at the start of the text | give a `_NL` | do not count |
| A last line without a line break | add `"\n"` to the text | works as it is |
| A tab | always counts `tab_len` columns | goes on to the next multiple of 8 columns |
| A first line that is indented | allowed | an error |
| A line that goes back to a level that does not exist | `DedentError` | `ParseError` |

The [grammar reference](grammar_reference.md#indentation) has the details.

### All errors of a text

In Lark, a function decides what to do after an error, and it has to change the parser or its input:

```python
def skip(error):
    errors.append(error)
    return True  # leave out this token and go on

tree = parser.parse(text, on_error=skip)
```

Since 0.14.0, the grammar can name the tokens that end a part, and Swiftlet goes on behind the next one. With
`%recover ";"` in the grammar:

```python
tree, errors = Swiftlet(grammar, algorithm="lalr").parse_all_errors(text)
```

The tree has a node `_error` for each part that is wrong. It works with `lalr` and `clr`, see the
[grammar reference](grammar_reference.md#finding-all-errors).

## Creating a parser

| Lark | Swiftlet |
|---|---|
| `Lark(grammar)` | `Swiftlet(grammar)` |
| `Lark.open("file.lark")` | `Swiftlet.from_file("file.lark")` |
| `parser="earley"` (the default) | `algorithm="earley"` (the default) |
| `parser="lalr"` | `algorithm="lalr"`, or `"clr"` for a few more grammars |
| `start="rule"` | `start="rule"` |
| `ambiguity="resolve"` or `"explicit"` | the same |
| `keep_all_tokens=False` (the default) | `keep_all_tokens=False` (the default is `True`) |
| `maybe_placeholders=True` (the default) | `maybe_placeholders=True` (the default is `False`) |

There are no options for the lexer. All algorithms only look for tokens that can come next, much like Lark's
`contextual` lexer.

**Conflicts.** When a grammar has a shift-reduce conflict, such as an `else` that could belong to two `if`s, Lark's LALR
parser silently shifts. Swiftlet gives a `UserWarning` when you create the parser, and raises an error for a text that
runs into the conflict. Rewrite the rule, or use `algorithm="earley"`.

**Ambiguity.** With `ambiguity="explicit"`, Lark puts `_ambig` nodes where the trees differ. Swiftlet returns one
`_ambiguity` node at the top with all complete trees. With `"resolve"`, the two libraries can choose different trees, so
compare the results for ambiguous grammars.

## Trees and tokens

| Lark | Swiftlet |
|---|---|
| `tree.data` | `tree.get_name()` |
| `tree.children` | `tree.get_children()` |
| `print(tree.pretty())` | `tree.pretty_print()` |
| `tree.find_data("name")` | `tree.find_data("name")` |
| `tree.find_pred(f)` | `tree.find_pred(f)` |
| `tree.iter_subtrees_topdown()` | `tree.iter_subtree()` |
| `tree.scan_values(f)` | `tree.scan_values(f)` |
| `token.type` | `token.get_terminal()` |
| `token.value`, or the token itself | `token.get_word()` |
| `token.start_pos`, `token.end_pos` | `token.get_start()`, `token.get_end()` |
| `token.line`, `token.column` (start at 1) | `token.get_line() + 1`, `token.get_column() + 1`, see below |
| `tree.meta.start_pos`, `tree.meta.end_pos` | `tree.get_start()`, `tree.get_end()`, see below |
| `tree.meta.line`, `tree.meta.column` | `tree.get_line() + 1`, `tree.get_column() + 1`, see below |

- **A token is not a string.** `token == "x"` is always false. Compare `token.get_word()`.
- **Strings in a rule have other type names.** `"+"` has the type `+` in Swiftlet and `PLUS` in Lark. Keywords are the
  same in both: `"if"` has the type `IF`.
- **`get_column()` is new in 0.13.0.** In older versions, calculate it from the text, starting at 1 as in Lark:
  `token.get_start() - text.rfind("\n", 0, token.get_start())`
- **Trees always have a position,** without an option such as `propagate_positions`. It includes strings that were left out
  of the tree. If the rule matched nothing, there is a `RuntimeError`, where Lark has `tree.meta.empty`. Up to 0.12, strings
  that were left out do not count, and trees have no line or column.
- **Trees are only equal to themselves.** To compare two, for example in a test, compare `str(tree)`.
- **Trees and parsers cannot be pickled.** Create the parser again in each process.

## Transformers and visitors

| Lark | Swiftlet |
|---|---|
| `T().transform(tree)` | `T()(tree)` |
| `V().visit(tree)` | `V()(tree)` |
| `@v_args(inline=True)`, `@v_args(tree=True)` | the same, since 0.11.0. There is no `meta` or `wrapper` |
| a method for a terminal, such as `def INT(self, token)` | the same, since 0.11.0. In older versions, `T({"INT": function})` |
| `Discard` | the same, since 0.11.0. In older versions, filter the list in the parent rule |

- **Tokens arrive as plain strings,** without a type or a position. If you need those, work with the tree instead.
- **`INT` and `DECIMAL` are converted** to `int` and `float` for you. This depends on the name of the terminal.
- **The tree can change in 0.10.2 and older.** Rules without a method keep their node, and its children are replaced in
  the original tree. With these versions, parse again if you still need the original.
- **Your exceptions are not wrapped.** Lark raises a `VisitError` around them, and Swiftlet raises them as they are.
- **Visitors start at the top.** Lark's `Visitor` starts at the bottom. Lark's `visit_topdown` has the same order for
  parents and children.
- **`Discard` also works while parsing.** Lark only leaves a rule out with `T().transform(tree)`, not with the
  `transformer` option.

Since 0.5.0, you can pass the transformer to `parse`, as with Lark's `transformer` option. This is faster,
because no tree is built:

```
result = parser.parse(text, transformer=Calculate())
```

## Errors

| Problem | Lark | Swiftlet |
|---|---|---|
| The grammar is wrong | `GrammarError` | `ValueError` |
| The text does not match | `UnexpectedInput` | `ParseError`, which is a `ValueError` |
| An error inside your transformer | `VisitError` | your own exception |

Since 0.11.0, a `ParseError` has these attributes. In older versions, it is a `ValueError` with only a message.

| Lark | Swiftlet |
|---|---|
| `error.line`, `error.column` | the same, both start at 1 |
| `error.pos_in_stream` | `error.position` |
| `error.token` or `error.char` | `error.unexpected`, the word or character as a string |
| `error.expected` or `error.allowed`, a set | `error.expected`, a list |

Strings are listed as in the grammar, such as `"+"` instead of `PLUS`. If the text ends too early, the place is the end of
the text, where Lark gives the last token or -1.

## Check the result

While you migrate, run both libraries on your real inputs and compare the trees:

```python
import lark
import swiftlet

def shape(node):
    if isinstance(node, lark.Tree):
        return str(node.data), [shape(child) for child in node.children]
    if isinstance(node, swiftlet.Tree):
        return node.get_name(), [shape(child) for child in node.get_children()]
    return node.get_word() if isinstance(node, swiftlet.Token) else str(node)

def check(lark_parser, swiftlet_parser, texts):
    for text in texts:
        old, new = shape(lark_parser.parse(text)), shape(swiftlet_parser.parse(text))
        assert old == new, f"{text!r}\n  Lark:     {old}\n  Swiftlet: {new}"
```

If you keep the strings in your Swiftlet grammar, create the Lark parser with `keep_all_tokens=True` for this check.
Also try texts that should be rejected.

The [grammar reference](grammar_reference.md) describes the full grammar language. If something that works in Lark is
missing here, please [open an issue](https://github.com/jmishra01/Swiftlet/issues).
