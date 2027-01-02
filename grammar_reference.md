# Grammar Reference

A grammar defines the structure of a language and determines how text
input is transformed into a **parse tree** or **AST (Abstract Syntax
Tree)**.

The grammar syntax is inspired by [EBNF](https://en.wikipedia.org/wiki/Extended_Backus–Naur_form) and [Lark](https://lark-parser.readthedocs.io/en/stable/index.html), while being
optimized for high-performance parsing in Rust.

A grammar consists of two main components:

-   **Rules** define hierarchical language structure
-   **Terminals** define atomic tokens recognized by the lexer

------------------------------------------------------------------------

# 1. Grammar Structure

A grammar file consists of **rule definitions**, **terminal
definitions**, and **directives**.

Example:

    start: expr

    expr: expr "+" term
        | term

    term: NUMBER

    NUMBER: /\d+/

    %ignore " "

In this grammar:

| Element | Description |
|---|---|
| `start` | entry point of the parser |
| `expr`, `term` | grammar rules |
| `NUMBER` | terminal token |
| `%ignore` | grammar directive |

------------------------------------------------------------------------

# 2. Rules

Rules define **syntactic structures**.

Rule names must be **lowercase**.

### Syntax

    rule_name: definition

Example:

    sentence: noun_phrase verb_phrase
    noun_phrase: "the" noun
    verb_phrase: verb noun_phrase

Rules can reference:

-   terminals
-   other rules
-   string literals
-   grouped expressions

Rules form the **hierarchical structure of the parse tree**.

Example: [gr_rule.rs](crates/swiftlet/examples/gr_rule.rs)

## Marks before the name

These change what a rule leaves in the tree:

| Definition | Effect |
|---|---|
| `_rule: ...` | The rule gets no node. Its children go to the parent. The `_` is part of the name |
| `?rule: ...` | The same, but only if it has exactly one child |
| `!rule: ...` | Strings in this rule stay in the tree, even if `keep_all_tokens` is false |

`!` can be combined with the others, as in `!?rule` and `!_rule`. It is only written in the definition,
not where the rule is used. It needs 0.12.0.

With `keep_all_tokens` set to false, this tells the ranges apart and leaves out all other strings:

    start: "[" value ("," value)* "]"
    ?value: INT | range
    !range: INT "-" INT | "-" INT | INT "-"
    %import INT

- `!` applies to groups and aliases in the rule, and to strings that it passes to a template. It does not
  apply to other rules that the rule uses.
- Terminals whose name starts with `_` are left out in any case.
- By default, all strings are kept, and `!` changes nothing.

Example: [gr_rule_marks.rs](crates/swiftlet/examples/gr_rule_marks.rs)

------------------------------------------------------------------------

# 3. Terminals

Terminals represent **tokens produced by the lexer**.

Terminal names must be **uppercase**.

### Syntax

    TERMINAL: definition

Example:

    NUMBER: /\d+/
    PLUS: "+"
    IDENTIFIER: /[a-zA-Z_][a-zA-Z0-9_]*/

Terminals can be defined using:

-   string literals
-   regular expressions
-   combinations of other terminals

Example: [gr_terminals.rs](crates/swiftlet/examples/gr_terminals.rs)

------------------------------------------------------------------------

# 4. String Literals

String literals match exact text in the input.

Example:

    PLUS: "+"
    MINUS: "-"
    LPAREN: "("

They are useful for operators and keywords.

The escapes `\n`, `\r`, `\t`, `\f`, `\v`, `\\`, `\"`, `\'`, `\xHH` and `\uHHHH` are
supported. Add `i` after the closing quote to ignore case: `"select"i`.

A range such as `"a".."z"` matches one character between the two endpoints.

Strings in a rule are part of the tree. To leave them out, set `keep_all_tokens` to false in the
parser configuration. Only [rules marked with `!`](#marks-before-the-name) then keep theirs. Named
terminals and regexes stay. So does `"if"` if the grammar defines
`IF: "if"`, because both are the same terminal.

Example: [gr_string_literals.rs](crates/swiftlet/examples/gr_string_literals.rs)

------------------------------------------------------------------------

# 5. Regular Expressions

Regular expressions allow flexible token definitions.

Example:

    NUMBER: /\d+/
    FLOAT: /\d+\.\d+/
    NAME: /[a-zA-Z_]+/

Regex terminals are compiled into the lexer for efficient matching.

Example: [gr_regular_expression.rs](crates/swiftlet/examples/gr_regular_expression.rs)

------------------------------------------------------------------------

# 6. Alternatives

Rules may contain multiple alternatives using `|`.

Example:

    expr: expr "+" term
        | expr "-" term
        | term

This means that `expr` can match any of the listed alternatives.

An alternative can be empty, which matches no text. These three rules are the same, and the last one shows
the intent best:

    sign: | "-"
    sign: "-" |
    sign: "-"?

An empty alternative can have a name, as in `value: INT | -> missing`. Note that a `|` before the first
alternative makes the rule optional, also if it is on a line of its own. This needs 0.12.0.


Example: [gr_alternatives.rs](crates/swiftlet/examples/gr_alternatives.rs)

------------------------------------------------------------------------

# 7. Repetition Operators

Grammar expressions support repetition operators.

| Operator | Meaning      |
|----------|--------------|
| `*`      | zero or more |
| `+`      | one or more  |
| `?`      | optional     |
| `[...]`  | optional, and can [leave a `None`](#parts-that-are-missing) in the tree |

Example:

    list: NUMBER ("," NUMBER)*

Matches:

    1
    1,2
    1,2,3

Example: [gr_repetition_operators.rs](crates/swiftlet/examples/gr_repetition_operators.rs)

## Parts that are missing

`x?` and `[x]` accept the same texts. If the text does not have the part, both leave nothing in the tree, so the children
after it move forward:

    start: NAME [":" TYPE] "=" VALUE
    TYPE: "int" | "str"
    NAME: /[a-z]+/
    VALUE: /[0-9]+/
    %import WS
    %ignore WS

Here `VALUE` is the third child for `x: int = 4`, but the second one for `x = 5`. Your code has to look which of the two it
got. To keep every child in its place, set `maybe_placeholders` to true in the parser configuration. A missing `[...]` then
leaves a `None` for each symbol in it. With `keep_all_tokens` set to false as well, which is the usual choice, `start` has
these children:

| Text | Without the option | With `maybe_placeholders` |
|---|---|---|
| `x: int = 4` | `["x", "int", "4"]` | `["x", "int", "4"]` |
| `x = 5` | `["x", "5"]` | `["x", None, "5"]` |

The name is now always the first child, the type the second, and the value the third.

The option is off by default, and this needs 0.14.0. `None` is called `Ast::Missing` in Rust, `None` in Python and `null` in
JavaScript:

| Language | Option | A child is missing if |
|---|---|---|
| Rust: `ParserConfig` | `.maybe_placeholders(true)` | `child.is_missing()` |
| Rust: `grammar!` | `maybe_placeholders = true` | `child.is_missing()` |
| Python | `maybe_placeholders=True` | `child is None` |
| JavaScript | `maybePlaceholders: true` | `child === null` |

### How many `None`

There is one `None` for each symbol that would be in the tree if the text had the part. Strings such as `":"` only count if
they are part of the tree. So the number depends on `keep_all_tokens`, which is false in the rows where strings are left out.
The table compares the grammar above with the same grammar that has `[":" "int"]`, without a named terminal in the brackets:

| Part | Strings are | `x: int = 4` | `x = 5` |
|---|---|---|---|
| `[":" TYPE]` | left out | `["x", "int", "4"]` | `["x", None, "5"]` |
| `[":" TYPE]` | kept | `["x", ":", "int", "=", "4"]` | `["x", None, None, "=", "5"]` |
| `[":" "int"]` | left out | `["x", "4"]` | `["x", "5"]` |
| `[":" "int"]` | kept | `["x", ":", "int", "=", "4"]` | `["x", None, None, "=", "5"]` |

In the third row, the strings are never in the tree, so there is nothing to hold a place for. To see whether the text had the
part, give it a name, as `TYPE` does.

| Part that is missing | Number of `None` | Why |
|---|---|---|
| `[A]` | 1 | |
| `[A B]` | 2 | One for each symbol |
| `[A \| B C]` | 2 | The longest alternative counts |
| `[A [B]]` | 2 | Parts in the brackets count too. If the text has only `A`, there is one `None` for `B` |
| `[A~3]` | 3 | The same as `[A A A]` |
| `[A+]`, `[A*]`, `[(A B)+]` | 0 | A repetition has no fixed number of children |
| `[_rule]`, `[_TOKEN]` | 0 | They have no node of their own |

- Only `[...]` leaves a `None`. `x?`, `x*` and an empty alternative leave nothing, so you can choose for each part.
- In a rule marked with `!`, strings are part of the tree, so they count.
- `None` is a child like any other. With `?rule: A [B]`, a missing `B` leaves two children, so the node stays. With
  `?start: [A]`, the result of an empty text is only `None`.
- If several parts can match the same text, as in `[A] [A]`, the first one gets it: `a` gives `a`, `None`.
- Transformers and [actions](https://docs.rs/swiftlet/latest/swiftlet/actions/trait.Actions.html) get the `None` among the
  children. In Rust, actions need a method `missing` that returns the value for it.

You can try this in the [playground](https://jmishra01.github.io/Swiftlet/playground/): choose "Show None" for
"Missing [parts]".

Example: [gr_missing_parts.rs](crates/swiftlet/examples/gr_missing_parts.rs)

## Counted repetition

`~` repeats an item a given number of times. It works in rules and in terminals.

| Syntax   | Meaning             |
|----------|---------------------|
| `x~3`    | exactly three `x`   |
| `x~1..3` | one to three `x`    |

    start: pair~1..3
    pair: HEX "=" HEX
    HEX: /[0-9a-f]/~2

Both ends of a range are included. In a rule, the largest count is 256. A terminal is limited
only by the size of the regex that it becomes.

Example: [gr_counted_repetition.rs](crates/swiftlet/examples/gr_counted_repetition.rs)

## Templates

A template is a rule with parameters. Each use writes the rule out with the arguments in place
of the parameters:

    start: _sep{NUMBER, ","} ";" _sep{NAME, "|"}
    _sep{item, separator}: item (separator item)*
    NUMBER: /\d+/
    NAME: /[a-z]+/

- Parameters are lowercase names. An argument is a rule, a terminal, a string, a regex, a range
  or another template use. To pass a group, give it a rule of its own.
- A node is named after the template, such as `pair` for `pair{NUMBER}`. As with rules,
  `_name{...}` puts its children into the parent, and `?name{...}` does so when there is one child.
- Priorities and aliases work as in rules: `name{x}.2: x -> alias`.
- A template cannot be the start rule, and it can only be defined once. A template that is never
  used is not checked.
- A grammar can expand into at most 1000 template rules.

Example: [gr_template.rs](crates/swiftlet/examples/gr_template.rs)

------------------------------------------------------------------------

# 8. Grouping

Parentheses allow grouping expressions.

Example:

    expr: term ("+" term)*

Grouping controls:

-   repetition scope
-   precedence
-   expression structure


Example:
* [gr_repetition_operators.rs](crates/swiftlet/examples/gr_repetition_operators.rs)
* [gr_grouping.rs](crates/swiftlet/examples/gr_grouping.rs)

------------------------------------------------------------------------

# 9. Terminal Priority

When multiple terminals match the same text, **priority determines which
token wins**.

### Syntax

    TOKEN.priority: pattern

Example:

    KEYWORD.10: "select"
    IDENTIFIER: /[a-zA-Z_]+/

Higher priority terminals are matched first. The default is `0`, and a terminal's
priority may be negative.

------------------------------------------------------------------------

# 10. Regex Flags

Regular expressions support optional flags.

Example:

    SELECT: "select"i

Matches:

    select
    SELECT
    Select

Supported flags:

| Flag | Description         |
|------|---------------------|
| `i`  | ignore case         |
| `m`  | multiline           |
| `s`  | dot matches newline |
| `u`  | unicode             |
| `x`  | verbose regex       |


Example: [gr_regex_flags.rs](crates/swiftlet/examples/gr_regex_flags.rs)


------------------------------------------------------------------------

# 11. Token Matching Priority

When multiple terminals match the same input, resolution follows this
order:

1.  Highest **priority**
2.  **Longest regex match**
3.  **Longest literal**
4.  **Terminal definition order**

This ensures deterministic token selection.

A string in a rule follows the same order, so a keyword does not split a longer name. With
this grammar, `iffy` is one `NAME`, and `if y` is the keyword followed by a `NAME`:

    start: "if" NAME | NAME
    NAME: /[a-z]+/
    %ignore " "

If the keyword and the name match the same text, the keyword is used. But if the text does not parse that
way, the keyword is tried as a name. [`%reserve`](#reserved-words) prevents that.

Between terminals of equal priority, one that matches right away comes before one that only
matches after skipping ignored text. So a rule can use `"\n"` even if `%ignore WS` would skip it.

If the text does not parse with the preferred tokens, the other matching tokens are
tried. Each terminal is only tried with its own longest match. CLR and LALR limit how
long they search; Earley tries them all.

### Earley can choose other tokens

If the preferred tokens do not fit to the end, the text may still parse with others, and in more
than one way. Then the algorithms can choose different tokens. CLR and LALR try to keep the preferred
tokens at the start of the text. Earley does not, so a token with a lower priority can win:

    start: (A | B)+
    A.2: "a"
    B: /a+b?/

For `aab`, `A` is preferred twice, but then nothing matches the `b`:

| Algorithm | Tokens |
|-----------|--------|
| CLR, LALR | `A("a") B("ab")` |
| Earley    | `B("aab")` |

Both are valid. If the preferred tokens fit to the end, as in `aa`, all three algorithms use them.
Different tokens are most likely with terminal priorities, but also possible without them.

So check your trees when you change the algorithm of such a grammar. To get the same tokens from
all three, write the terminals so that only one way to split a text fits. In Earley,
`Ambiguity::Explicit` shows all trees of a text whose preferred tokens do not fit.

## Rule priority

A rule can have a priority too. When a text can be parsed in several ways, Earley picks
the tree whose rules have the highest total priority, and CLR and LALR use priorities to settle
reduce-reduce conflicts:

    start: x | y
    x: "a"
    y.5: "a"

All alternatives of a rule have its priority, also those with an alias and those in groups such as `("a" | "b")`.
If rules with different priorities contain the same group, CLR and LALR only use them where all these rules would win or
all would lose. Otherwise they report the conflict.

LALR can also report such a conflict where only one rule fits, because it does not keep apart what
came before. A priority would then make it reject valid texts, so use CLR instead.

With CLR and LALR, a priority chooses a rule before the parser sees what comes after the next token.
If a later token needs the other rule, valid texts are rejected, so change the rules instead. The
hint in the error says what helps, and names a text that a priority would reject.

If more than two rules fit, give each of them a different priority. One is not enough.

------------------------------------------------------------------------

# 12. Grammar Directives

Directives modify grammar behavior.

They start with `%`.

## Ignore

The `%ignore` directive tells the lexer to ignore certain tokens.

Example:

    %ignore " "
    %ignore /\t+/
    %ignore /\n+/

Typically used for:

-   whitespace
-   comments
-   formatting characters

Ignored tokens do not appear in the parse tree.

Example: [gr_ignore.rs](crates/swiftlet/examples/gr_ignore.rs)

------------------------------------------------------------------------

## Reserved words

`%reserve` keeps the keywords of the grammar out of a terminal, so that they are never read as names. It needs
0.13.0.

    start: "DELETE"i "FROM"i NAME alias? where?
    alias: NAME
    where: "WHERE"i NAME

    NAME: /[a-z_]+/i
    %ignore " "
    %reserve NAME

| Input | With `%reserve NAME` | Without |
|---|---|---|
| `DELETE FROM t WHERE x` | `WHERE` is the keyword | the same |
| `DELETE FROM t WHERE` | error: a name is missing at the end | `WHERE` is an alias of `t` |
| `DELETE FROM where` | error: `"where" is a reserved word, so it is not a NAME.` | `where` is a name |
| `DELETE FROM wherever` | `wherever` is a name | the same |

-   **Keywords** are the strings in rules, and terminals made only of strings that a rule uses, such as
    `DIRECTION: "ASC"i | "DESC"i`.
-   Only whole words are reserved. Upper and lower case matter as they do for the keyword: `"where"i` also
    reserves `WHERE`, and `"where"` does not.
-   Each terminal needs its own line, and some rule must use it.

To allow some keywords as names everywhere, list them after `except`, written as in the rules. Terminals
work too:

    %reserve NAME except ("OVER"i, "PARTITION"i)
    %reserve NAME except DIRECTION

To allow a keyword in one place only, add it to the rule: `alias: NAME | "WHERE"i`. Its token is then
called `WHERE`, not `NAME`.

A keyword that you add to the grammar later is reserved as well, so texts that use it as a name no longer
parse, unless you add it to `except`.

------------------------------------------------------------------------

## Indentation

In languages like Python, the indentation tells where a block starts and ends. `%indent` finds that out. It needs
0.14.0 and the algorithm CLR or LALR. Earley is the default, so set the algorithm; with Earley, you get an error.

    start: statement+
    ?statement: assign | block
    assign: NAME "=" NUMBER _NL
    block: "if" NAME ":" _NL _INDENT statement+ _DEDENT

    NAME: /[a-z]+/
    NUMBER: /[0-9]+/
    _NL: /(\r?\n[\t ]*)+/

    %reserve NAME
    %indent _NL _INDENT _DEDENT
    %import WS_INLINE
    %ignore WS_INLINE

`%indent` takes three terminals, in this order. You can choose other names.

| Terminal | Meaning | Who defines it |
|---|---|---|
| `_NL` | the end of a line | you, as a terminal that matches line breaks |
| `_INDENT` | the start of a block: the line is indented more than the one before | `%indent` |
| `_DEDENT` | the end of a block | `%indent` |

`_INDENT` and `_DEDENT` match no text. This is what the parser sees:

| Text | Tokens |
|---|---|
| `if a:` | `"if"` `NAME` `":"` `_NL` |
| `    b = 1` | `_INDENT` `NAME` `"="` `NUMBER` `_NL` |
| `    if c:` | `"if"` `NAME` `":"` `_NL` |
| `        d = 2` | `_INDENT` `NAME` `"="` `NUMBER` `_NL` |
| `e = 3` | `_DEDENT` `_DEDENT` `NAME` `"="` `NUMBER` `_NL` |

The last line ends two blocks at once, so it starts with two `_DEDENT`.

### Which lines count

-   Blank lines, and lines with only ignored text such as comments, do not count. They give no `_NL`, and their
    indentation does not matter.
-   At the end of the text, all open blocks end. If the last line has no line break, its `_NL` is added.
-   A tab goes on to the next multiple of 8 columns, so one tab is as deep as 8 spaces.
-   The first line has to start in the first column.

### Line breaks between brackets

After `inside`, list pairs of brackets: the one that opens, then the one that closes. Line breaks between them
do not count, so a long line can go on without a new block:

    %indent _NL _INDENT _DEDENT inside "(" ")" "[" "]"

    total = (1 +
        2)
    next = 3

Without `inside`, no brackets are special. Brackets can also be terminals, such as `LPAR RPAR`.

### Ignore spaces, not line breaks

Use `WS_INLINE`, which has only spaces and tabs. `WS` also skips line breaks, so `%ignore WS` is an error
together with `%indent`. To ignore comments, leave out the line break after them: `COMMENT: /#[^\n]*/`.

### Errors

If a line goes back to an indentation that no open block has, the error says so:

    if a:
        b = 1
      c = 2

    Failed to parse at position 18 (line 3, column 3): unindent does not match any outer level.

The errors for a block that is missing, or that starts where none can, have a hint about the indentation.

Example: [indented_language.rs](crates/swiftlet/examples/indented_language.rs)

------------------------------------------------------------------------

## Finding all errors

Usually, parsing stops at the first syntax error. A compiler or an editor wants to show all of them. `%recover`
lists the tokens that end a part of the text, so the parser knows where it can go on. It needs 0.14.0 and the
algorithm CLR or LALR.

    start: statement*
    ?statement: set | block
    set: NAME "=" sum ";"
    block: "{" statement* "}"
    sum: value ("+" value)*
    ?value: NUMBER | NAME | "(" sum ")"

    NAME: /[a-z]+/
    NUMBER: /[0-9]+/
    %recover ";" "}"
    %import WS
    %ignore WS

Each language has a method that returns the tree and a list of errors:

| Language | Call |
|---|---|
| Rust | `let (tree, errors) = parser.parse_all_errors(text, 100)?;` |
| Python | `tree, errors = parser.parse_all_errors(text)` |
| JavaScript | `const { tree, errors } = parser.parseAllErrors(text);` |

This text has two mistakes:

    a = 1;
    b = ;
    { c = 3; d 4; }

    Failed to parse at position 11 (line 2, column 5): unexpected ";". Expected "(", NAME or NUMBER.
    Failed to parse at position 24 (line 3, column 12): unexpected "4". Expected "=".

For a text without errors, the list is empty and the tree is the same as from `parse`. `parse` itself does not
change: it still stops at the first error.

### The tree of a text with errors

What is wrong becomes a node `_error`, with the tokens that were read or skipped. Everything else is in the tree
as usual. For the text above, the tree is:

    start
      set       a = 1 ;
      set       b = _error ;
      block
        {
        set     c = 3 ;
        _error  d 4 ;
        }

-   The wrong part is as small as possible. In `b = ;` only the sum is missing, so the `_error` is inside of `set`
    and has no children. In `d 4;` it takes the place of the whole statement.
-   So a node such as `set` can have an `_error` in place of a child. Look for `_error` in the tree before you
    work with it, or work with it only if there are no errors.
-   `_error` has a position like other nodes, unless it has nothing in it. Characters that belong to no
    token, such as `?` here, are not among its children, but its position covers them.
-   With `keep_all_tokens` off, `_error` leaves out strings such as `"="` as well.

### Which tokens to list

List what ends a part: `";"` and `"}"` for statements, `","` and `"]"` for lists, or `_NL` for lines. Strings and
terminals both work, each has to be used in a rule, and there can be more than one `%recover` line.

-   The parser skips to the next of these tokens after which the text can go on. Pairs of `()`, `[]` and `{}` are skipped
    as a whole, so a `;` inside of them does not end the part around them.
-   Without `%recover`, there is at most one error, and the `_error` has the rest of the text.
-   With [`%indent`](#indentation), list the end of a line: `%recover _NL`. The end of a block then counts as well.
-   One mistake can still lead to a second error, for example if a `{` is missing and its `}` is left over.
-   There are at most 100 errors. To change that, use the second argument in Rust, `max_errors` in Python and
    `maxErrors` in JavaScript.

Examples: [Rust](crates/swiftlet/examples/all_errors.rs) and [Python](pyswiftlet/examples/all_errors.py)

------------------------------------------------------------------------

## Precedence

`%left` and `%right` say how operators group, so that one rule can hold all of them:

    start: expr
    expr: expr "+" expr
        | expr "-" expr
        | expr "*" expr
        | expr "^" expr
        | INT

    %left "+" "-"
    %left "*"
    %right "^"

    %import INT

Each line is a level. **Later lines bind tighter**, so `1+2*3` is `1+(2*3)`. Operators on the
same line group by its direction:

| Directive | Groups | Input | Result |
|---|---|---|---|
| `%left` | From the left | `8-3-2` | `(8-3)-2` |
| `%right` | From the right | `2^3^2` | `2^(3^2)` |

A line lists string literals or terminals, written as in the rules. Parentheses and commas
work too: `%left ("+", MINUS)`. An operator can only be on one line, and some rule must use it.

### Why two `%left` lines?

The second `%left` puts `"*"` on a level of its own, above `"+"` and `"-"`. With `"*"` on the
first line, all three would be on the same level:

    %left "+" "-" "*"
    %right "^"

They would then group from the left, in the order they appear in the text:

| Input | `"*"` on its own line | `"*"` on the first line |
|---|---|---|
| `2+3*4` | `2+(3*4)` = 14 | `(2+3)*4` = 20 |
| `10-2*3` | `10-(2*3)` = 4 | `(10-2)*3` = 24 |
| `2*3+4` | `(2*3)+4` = 10 | `(2*3)+4` = 10 |

This is a valid grammar, so there is no error, only a different tree. `"+"` and `"-"` do belong
on one line: `8-3+2` is `(8-3)+2`.

### How it works

The parser has read `expr "+" expr` and `"*"` comes next. It can finish the rule or read on:

-   The rule has the precedence of its **last terminal**, here `"+"`.
-   If the rule's level is higher, the parser finishes it. If the next token's level is
    higher, it reads on.
-   On the same level, `%left` finishes the rule and `%right` reads on.
-   If either has no precedence, the directives do not decide. CLR and LALR report a conflict
    as usual. The message says where the conflict is and suggests a line that settles it.

A group works as if its choices were written out: `expr ("+" | "*") expr` is the same as
`expr "+" expr | expr "*" expr`. Terminals inside a named rule, such as `op: "+" | "-"`, do not
count.

CLR and LALR decide as soon as they see the next token, and do not go back. If the preferred way
turns out not to fit, they reject the text, while Earley still finds another way to parse it.

When all three algorithms accept a text, they build the same tree, unless
[they choose other tokens](#earley-can-choose-other-tokens). Two things are special about Earley:

-   With `Ambiguity::Explicit`, it still returns every tree.
-   It is fast as long as precedence settles all ambiguities that a text runs into. If others
    remain, it compares all trees, which is slow for long expressions. If the grammar also has
    rule priorities, the same happens if another terminal matches a token at least as well as
    the one that is used.

### Unary minus

`-` has one level, but a sign usually binds tighter than a subtraction. Give the sign a rule
of its own:

    ?expr: expr "-" expr
         | expr "*" expr
         | unary
    ?unary: "-" unary
          | INT

    %left "-"
    %left "*"

Example: [gr_precedence.rs](crates/swiftlet/examples/gr_precedence.rs)

------------------------------------------------------------------------

## Import

The `%import` directive makes built-in terminals available, so that you do not have to define them.

Example:

    %import INT
    %import WS

Or

    %import (INT, WS)

See [Common Terminals](#13-common-terminals) for the names you can import.

Example: [gr_import.rs](crates/swiftlet/examples/gr_import.rs)

### From other grammars

With the name of a grammar in front, `%import` takes rules and terminals from that one. It needs 0.14.0.

    start: "print" sum
    %import numbers (sum, INT)

If the grammar is in a file, this reads `numbers.g` or `numbers.gmr` in the same folder:

    sum: value ("+" value)*
    value: INT | "(" sum ")"
    %import INT

If it is a string, give the other grammars by name:

| | |
|---|---|
| Rust | `Swiftlet::from_str_with_imports(grammar, [("numbers", numbers)])` |
| Rust, `grammar!` | nothing to do: it reads `numbers.g` or `numbers.gmr` in the folder of the Rust file when the program is compiled |
| Python | `Swiftlet(grammar, imports={"numbers": numbers})` |
| JavaScript | `Swiftlet.create(grammar, { imports: { numbers } })` |

The list can have rules, terminals and templates. To import from several grammars, write one line for each:

    start: setting+
    setting: NAME "=" (sum | date) ";"
    NAME: /[a-z]+/

    %import numbers (sum)
    %import dates (date, YEAR)
    %import WS
    %ignore WS

Here, `dates.gmr` could be:

    date: YEAR "-" value "-" value
    value: /[0-9]{2}/
    YEAR: /[0-9]{4}/

Both grammars have a rule `value`. That is fine, because neither list has it: they are called `numbers__value` and
`dates__value`. For a grammar in a string, give both texts, as in `imports={"numbers": numbers, "dates": dates}`.

An imported rule always uses the rules of its own grammar. If `numbers` has `value` in its list and `dates` does not, `value`
is the one of `numbers`, and `date` still uses `dates__value`.

A name that is in both lists is an error, and so is one that your grammar defines as well. Imports cannot be renamed, so
rename it in one of the grammars.

Examples: [Rust](crates/swiftlet/examples/import_from_grammars.rs),
[`grammar!`](crates/swiftlet-macros/examples/import_from_grammars.rs),
[Python](pyswiftlet/examples/import_from_grammars.py) and
[JavaScript](swiftlet-js/examples/import_from_grammars.js)

- Everything that `sum` uses comes along. What is not in the list gets a prefix, so that it cannot clash with your own names:
  `value` is called `numbers__value` in the tree, and `_sep` would be called `_numbers__sep`. Names after `->` and built-in
  terminals keep their names.
- To use a name in your own rules, put it in the list. `numbers__value` cannot be written in a grammar.
- Strings in rules are shared. `%left`, `%right` and `%reserve` in your grammar also count for imported rules.
- `%ignore`, `%reserve` and `%recover` in the other grammar do not come along. `%left` and `%right` there are an error, because the trees
  could be different without them.
- `%indent` in the other grammar is an error too, so the rules for blocks belong in your grammar. Brackets in imported rules
  count for its `inside`.
- The other grammar can import from more grammars. If two of them use the same rule or terminal, there is only one of it.
- Grammars that import each other in a circle are an error.
- Files are only found in the same folder. There are no paths such as `folder.numbers`.
- If a folder has both `numbers.g` and `numbers.gmr`, that is an error. The main grammar in `from_file` can have any extension.
- Names of grammars have only lowercase letters, digits and `_`.

------------------------------------------------------------------------

## Comments

Text from `//` or `#` to the end of the line is a comment; `#` needs 0.12.0. A `\` at the end of a line continues
the definition on the next one.

    // Greeting grammar
    start: "hello" NAME  // the name is required
    NAME: /[a-z]+/       # lowercase only

In Rust, `"#` ends a string that starts with `r#"`. If your grammar has a `#` right after a quote, write
`r##"..."##`.

------------------------------------------------------------------------

# 13. Common Terminals

These terminals are built in. Import the ones you need with `%import`:

    start: CNAME "=" INT
    %import (CNAME, INT, WS)
    %ignore WS

| Terminal | Pattern | Matches |
|---|---|---|
| `CNAME` | `[_a-zA-Z][_a-zA-Z0-9]*` | An identifier, such as `my_var1` |
| `WORD` | `[a-zA-Z]+` | One or more letters |
| `LETTER` | `[a-zA-Z]` | One letter |
| `LCASE_LETTER` | `[a-z]` | One lowercase letter |
| `UCASE_LETTER` | `[A-Z]` | One uppercase letter |
| `DIGIT` | `\d` | One digit |
| `HEXDIGIT` | `[a-fA-F0-9]+` | One or more hexadecimal digits |
| `INT` | `\d+` | An integer without a sign |
| `SIGNED_INT` | `(-\|\+)\d+` | An integer with a required `+` or `-` |
| `N_INT` | `-\s*\d+` | A negative integer; spaces may follow the `-` |
| `DECIMAL` | `\d+\.\d+` | A decimal number, such as `3.14` |
| `NUMBER` | `([0-9]+(\.[0-9]*)?\|\.[0-9]+)([eE][+-]?[0-9]+)?` | A number, such as `3`, `3.14` or `1e5` |
| `SIGNED_NUMBER` | | A `NUMBER` with an optional `+` or `-` |
| `FLOAT` | | A `NUMBER` with a decimal point or an exponent, such as `3.14` or `1e5` |
| `SIGNED_FLOAT` | | A `FLOAT` with an optional `+` or `-` |
| `STRING` | `"(?:[^"\\\n]\|\\.)*"` | Text in double quotes, with `\` escapes |
| `ESCAPED_STRING` | | The same as `STRING`, with its name in Lark |
| `QUOTE` | `'(?:[^'\\\n]\|\\.)*'` | Text in single quotes, with `\` escapes |
| `WS` | `[ \t\f\r\n]+` | Whitespace, including line breaks |
| `WS_INLINE` | `[ \t]+` | Spaces and tabs |
| `NEWLINE` | `(\r?\n)+` | One or more line breaks |
| `CR` | `\r` | A carriage return |
| `LF` | `\n` | A line feed |
| `SH_COMMENT` | `#[^\n]*` | A `#` comment, up to the end of the line |
| `CPP_COMMENT` | `//[^\n]*` | A `//` comment, up to the end of the line |
| `SQL_COMMENT` | `--[^\n]*` | A `--` comment, up to the end of the line |
| `C_COMMENT` | `/\*[^*]*\*+([^/*][^*]*\*+)*/` | A `/* … */` comment, which can have several lines |

`NUMBER`, `SIGNED_NUMBER`, `FLOAT`, `SIGNED_FLOAT`, `LETTER`, `ESCAPED_STRING`, `CPP_COMMENT`, `C_COMMENT` and
`SQL_COMMENT` need version 0.11.0 or later.

------------------------------------------------------------------------

# 14. Parse Tree Construction

The parser builds a **parse tree** according to the rule hierarchy.

Example grammar:

    expr: expr "+" term
        | term

    term: NUMBER

Input:

    3 + 5

Parse tree:

    expr
     ├─ expr
     │   └─ term
     │       └─ NUMBER(3)
     ├─ "+"
     └─ term
         └─ NUMBER(5)

Each rule becomes a **node in the parse tree**. An optional part that the text does not have leaves nothing, or a `None` if
you [ask for it](#parts-that-are-missing).

## Aliases

`->` after an alternative gives its node another name. This tells alternatives of one rule apart:

    start: expr
    expr: expr "+" INT -> add
        | expr "-" INT -> sub
        | INT
    %import INT

For `1+2`, the node is called `add` instead of `expr`. An alternative without an alias keeps the name of the
rule.

Example: [gr_alias_rule.rs](crates/swiftlet/examples/gr_alias_rule.rs)

------------------------------------------------------------------------

# 15. Operator Precedence Example

Example grammar supporting operator precedence:

    start: expr

    expr: expr "+" term
        | expr "-" term
        | term

    term: term "*" factor
        | term "/" factor
        | factor

    factor: NUMBER
          | "(" expr ")"

    NUMBER: /\d+/

    %import WS
    %ignore WS

Input:

    3 + 4 * 5

The parse tree correctly reflects multiplication having higher
precedence than addition.

With [`%left` and `%right`](#precedence), a single rule is enough.

------------------------------------------------------------------------

# 16. Best Practices

To write maintainable grammars:

1. Keep rules small `Avoid very long rules`.
2. Avoid ambiguous terminals `Ensure tokens do not overlap unnecessarily`.
3. Use priorities when necessary `Resolve token conflicts explicitly`.
4. Import common terminals `Use the built-in ones instead of writing your own`.
5. Ignore whitespace `Always define whitespace rules`.

------------------------------------------------------------------------

# 17. Complete Example Grammar

    start: statement+

    statement: assignment
             | expr

    assignment: NAME "=" expr

    expr: expr "+" term -> add
        | expr "-" term -> sub
        | term

    term: term "*" factor -> mult
        | term "/" factor -> divide
        | factor

    factor: NUMBER
          | NAME
          | "(" expr ")"

    NAME: /[a-zA-Z_]+/
    NUMBER: /\d+/
  
    %import WS
    %ignore WS
    %ignore /\t+/

Example input:

    x = 10
    y = x + 5 * 3

This grammar supports:

-   assignments
-   arithmetic expressions
-   variables

------------------------------------------------------------------------

# 18. Summary

A grammar describes how text input is structured and parsed.

Key concepts include:

-   **rules** for structure
-   **terminals** for tokens
-   **operators** for repetition
-   **directives** for grammar behavior

The grammar system enables building **robust, high-performance parsers**
for programming languages, data formats, and DSLs.
