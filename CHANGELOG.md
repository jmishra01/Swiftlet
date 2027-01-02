# Changelog

### Rust: v0.14.0 & Python: v0.14.0 & npm: v0.14.0 - 2027-01-02

Changes in `v0.13.0..v0.14.0`

This release can parse languages with indented blocks, like Python, and find all syntax errors of a text instead of only the first. Grammars can take rules and terminals from other grammars, and the new option `maybe_placeholders` marks the parts in `[...]` that a text does not have. Grammars that work with 0.13.0 need no changes and give the same trees. Rust programs that `match` on `Ast` need one more arm, see **Changed**.

### Added
- A grammar can take rules and terminals from others: `%import numbers (INT, expr)` reads `numbers.g` or `numbers.gmr` next to the grammar, with everything that the two use. For a grammar in a string, give the texts by name: `Swiftlet::from_str_with_imports` in Rust, and the option `imports` in Python and JavaScript. `grammar!` reads the files when the program is compiled. An import with a dot, as in Lark, gets an error that shows how to write it. ([#193](https://github.com/jmishra01/Swiftlet/issues/193))
- `%indent _NL _INDENT _DEDENT` parses languages with indented blocks, like Python, in Rust, `grammar!`, Python and JavaScript. Blank lines and comments do not count, and neither do line breaks between the brackets listed after `inside`. A line that goes back to an indentation that no block has gives an error of its own, in Rust `ParseError::Unindent`. It works with CLR and LALR. ([#202](https://github.com/jmishra01/Swiftlet/issues/202))
- `parse_all_errors` finds all syntax errors of a text, not only the first. The line `%recover ";"` in a grammar lists the tokens after which the parser can go on. The result is the list of errors and a tree in which each wrong part is a node `_error`, so an editor or a compiler can show everything at once. It works with CLR and LALR, in Rust, `grammar!`, Python and JavaScript, where it is called `parseAllErrors`. The [grammar reference](grammar_reference.md#finding-all-errors) has the details. ([#203](https://github.com/jmishra01/Swiftlet/issues/203))
- The option `maybe_placeholders` puts a `None` in the tree for each symbol of a `[...]` that is missing in the text, so the other children keep their place, as in Lark. For `start: NAME [":" TYPE] "=" VALUE`, the value is then always the third child. It is `Ast::Missing` in Rust, `None` in Python and `null` in JavaScript, where the option is called `maybePlaceholders`. Actions in Rust return a value for it with the new method `missing`. The [grammar reference](grammar_reference.md#parts-that-are-missing) explains how many `None` a part leaves, and the playground can show them. ([#201](https://github.com/jmishra01/Swiftlet/issues/201))

### Changed
- Rust: `Ast` has a third variant, `Missing`. A `match` that lists only `Tree` and `Token` no longer compiles: add `Ast::Missing => ...` or a `_` arm. Without `maybe_placeholders`, no tree has this variant, so the arm can be `unreachable!()`. ([#201](https://github.com/jmishra01/Swiftlet/issues/201))

### Rust: v0.13.0 & Python: v0.13.0 & npm: v0.13.0 - 2027-01-01

Changes in `v0.12.1..v0.13.0`

This release can keep the keywords of a grammar out of names with `%reserve`, and trees know their position in the text. Trees in Python are faster. CLR and LALR no longer ignore some rule priorities. If you use one of these two and your grammar has priorities or aliases (`-> name`), check its results after the update: another rule can win now, or a conflict can be reported. In Python, `get_start()` and `get_end()` of a tree can differ if `keep_all_tokens` is false. Other grammars need no changes.

### Added
- `%reserve NAME` keeps the keywords of a grammar out of names, so `DELETE FROM t WHERE` no longer parses with `WHERE` as an alias. `except` lists keywords that can still be names, and the error for a reserved word says that it is one. This takes the place of a lookahead with all keywords, such as `/(?!(select|from)\b)[a-z]+/`, and is about as fast. ([#182](https://github.com/jmishra01/Swiftlet/issues/182))
- Trees know their position in the text, including strings that are left out of them. Rust has `Ast::span()`, `Children::span()` for actions, and `line_column()` for the line and the column. In JavaScript, trees have `start`, `end`, `line` and `column`, which are `null` if the rule matched no token. ([#185](https://github.com/jmishra01/Swiftlet/issues/185))
- Python: trees have `get_line()` and `get_column()`, and tokens have `get_column()`. All count from 0, like `get_line()` of a token. ([#185](https://github.com/jmishra01/Swiftlet/issues/185))

### Changed
- Python: `get_start()` and `get_end()` of a `Tree` return the position of everything that its rule matched. Before, strings that were left out of the tree did not count, so for `(1 + 2)` with `keep_all_tokens=False`, the tree started at the `1`. Trees that keep all strings have the same position as before, and so have trees that are created by hand, as long as the trees in them keep all strings. A parsed tree also keeps its position after `set_children()`. ([#185](https://github.com/jmishra01/Swiftlet/issues/185))

### Performance
- Python: trees are faster to build and to search. In our tests with a SQL query and a JSON text, `iter_subtree()` and `find_token()` take 60 to 70% less time, and `parse` 5 to 10% less. `find_data()` and `scan_values()` no longer run in Python either. A `Transformer` is faster on short texts if many rules have no method: 25 to 35% less time for the SQL query. ([#176](https://github.com/jmishra01/Swiftlet/issues/176))

### Fixed
- CLR and LALR give an alternative with an alias (`-> name`) the priority of its rule. Before, an alias won against rules without a priority and lost against others, so a conflict could stay hidden and valid texts were rejected. Grammars that depend on this now report the conflict, for example `a: "x"` and `b: "x" -> q` where both fit. To choose one, give its rule a priority, such as `b.2: "x" -> q`. Earley is not affected. ([#186](https://github.com/jmishra01/Swiftlet/issues/186))
- CLR and LALR use the priority of a rule also if it has several alternatives or groups, such as `x.2: "a" | "b"` or `x.2: ("a" | "b") "c"`. Before, they reported a conflict, or preferred a rule with a lower priority. In a grammar with priorities, another rule can win now, or a conflict can be reported between rules with the same priority. Hints for conflicts now suggest a priority for such rules too. Earley is not affected. ([#195](https://github.com/jmishra01/Swiftlet/issues/195))

### Rust: v0.12.1 & Python: v0.12.1 & npm: v0.12.1 - 2027-01-01

Changes in `v0.12.0..v0.12.1`

This release only fixes two bugs. If you use the npm package for texts that others send, please update. Grammars need no changes, and the trees stay the same.

### Fixed
- npm: a text with about 14,000 or more nested levels, such as brackets, no longer crashes the package. After such a crash, no parser in the same page or process worked until it was restarted.
- CLR and LALR report the conflict of a broken grammar with `%left` or `%right` again, where 0.12.0 could panic. In Python, this was a `PanicException`. ([#187](https://github.com/jmishra01/Swiftlet/issues/187))

### Rust: v0.12.0 & Python: v0.12.0 & npm: v0.12.0 - 2027-01-01

Changes in `v0.11.0..v0.12.0`

This release accepts more of Lark's grammar syntax: `#` comments, empty alternatives and `!rule`. Patterns that keep keywords out of names are faster, and Rust programs that use `grammar!` with Earley start faster. Errors from LALR point at the right word, and hints for conflicts suggest only what helps. Grammars that work with 0.11.0 need no changes and give the same trees.

### Added
- Grammars can have comments that start with `#`, as in Lark. `//` still works. ([#152](https://github.com/jmishra01/Swiftlet/issues/152))
- An alternative can be empty: `x: | "a"` and `x: "a" |` are the same as `x: "a"?`. With a name, such as `x: INT | -> missing`, it gets a node of its own. ([#152](https://github.com/jmishra01/Swiftlet/issues/152))
- `!rule` keeps the strings of one rule in the tree if `keep_all_tokens` is false. ([#152](https://github.com/jmishra01/Swiftlet/issues/152))

### Changed
- Rust: `grammar!` also puts parsers for Earley into the program, so the grammar is no longer loaded when the program runs. In our tests with three small grammars, the first call of `parser()` takes about a fifth of the time or less. If the grammar has no conflicts, Earley uses its LALR tables from the first text on. ([#131](https://github.com/jmishra01/Swiftlet/issues/131))
- Terminals with a simple lookahead at the start or end are faster, such as names that leave out keywords: `/(?!(select|from)\b)[a-z]+/`. They no longer need the slower regex engine for most texts. In our test, parsing a SQL query with such a name takes about 40% less time. ([#172](https://github.com/jmishra01/Swiftlet/issues/172))

### Fixed
- Python: `get_start()` and `get_end()` of a `Tree` no longer fail if its first or last child has no tokens, such as the node of a rule that matched nothing. They use the first and last token that is there. A tree without any token still raises a `RuntimeError`. ([#145](https://github.com/jmishra01/Swiftlet/issues/145))
- The hint for a conflict between rules now suggests priorities that settle it, also for three or more rules. If a priority would make CLR or LALR reject valid texts because a later token decides, the hint says so and names such a text. ([#146](https://github.com/jmishra01/Swiftlet/issues/146))
- LALR reports the word that does not fit, and not the one after it. This went wrong if that word can follow elsewhere in the grammar. Messages of LALR also no longer list words as expected that cannot follow at that place. ([#156](https://github.com/jmishra01/Swiftlet/issues/156))

### Rust: v0.11.0 & Python: v0.11.0 & npm: v0.11.0 - 2027-01-01

Changes in `v0.10.2..v0.11.0`

This release makes errors easier to understand: they say what was found, name what was expected as your grammar does, and suggest a fix if the cause is likely. Grammars can import more of Lark's terminals, and Python gets a `ParseError` with details, `v_args`, `Discard` and methods for terminals. The text of error messages is different, and some Rust patterns need `..`. Read **Changed** before you upgrade, and in Python also **Fixed** and the last item of **Added** if you use a `Transformer`.

### Added
- Grammars can import more built-in terminals, which match the same texts as in Lark: `NUMBER`, `SIGNED_NUMBER`, `FLOAT`, `SIGNED_FLOAT`, `LETTER`, `CPP_COMMENT`, `C_COMMENT`, `SQL_COMMENT`, and `ESCAPED_STRING`, which is the same as `STRING`. ([#149](https://github.com/jmishra01/Swiftlet/issues/149))
- Rust: `SwiftletError::hint` returns the suggestion in a message, `SwiftletError::unexpected` the word that does not fit, and `SwiftletError::expected_names` and `SwiftletError::expectation` what could have come next, such as `"+", "-" or NUMBER`. They are for programs that write their own messages.
- Python: a text that does not match raises the new `ParseError`, with the attributes `line`, `column`, `position`, `unexpected`, `expected` and `hint`. It is a `ValueError`, so existing code still works. ([#150](https://github.com/jmishra01/Swiftlet/issues/150))
- Python: `v_args` chooses what the methods of a `Transformer` get: each child as an argument with `inline=True`, or a `Tree` with `tree=True`. A method that returns `Discard` leaves its node out. ([#151](https://github.com/jmishra01/Swiftlet/issues/151))
- Python: a `Transformer` can have methods for terminals, such as `def NAME(self, word)`. If a transformer already has a method with the name of a terminal, it is now called, unless there is a callback for that terminal. ([#151](https://github.com/jmishra01/Swiftlet/issues/151))

### Changed
- A parse error says what was found, and names what was expected as the grammar does: `unexpected "x". Expected "(" or NUMBER.` instead of `Expected one of: ["(", "\\d+"]`. It suggests a fix for a misspelled keyword, for upper and lower case, and for spaces that the grammar does not ignore. The message is now the same for all algorithms.
- A conflict message shows symbols that lead to the conflict, says what the parser could do there, and suggests a fix, such as ``add `%left "+"` to the grammar``. This includes the warning in Python and the compiler error of `grammar!`.
- Rust: `ParseError::Conflict` has the new field `hint`, and `ParseError::FailedToParse` and `LexerError::Tokenization` have `details`. All three are `#[non_exhaustive]`, so a pattern for them needs `..`.
- Threads that share a parser no longer slow each other down. On a SQL grammar, six threads with one LALR parser parse about twice as many texts per second. With Earley, this helps most for ambiguous grammars: with `Ambiguity::Explicit`, four threads that shared a parser were slower than one. Each thread now has its own regexes and names, which takes a little more memory.

### Performance
- The tables of LALR parsers take about 30% to 65% less time to build. Earley uses the same tables once a program has parsed enough text, so a program that stops soon after that now loses at most about 16% of its time, not 34%, in our tests with 13 grammars.
- Python: parsing a text takes about 2% to 6% less time than in 0.8.0. In 0.9.0, it took longer than in 0.8.0. This was measured with arithmetic, JSON and SQL grammars. ([#118](https://github.com/jmishra01/Swiftlet/pull/118), [#119](https://github.com/jmishra01/Swiftlet/pull/119))
- Rust: with Earley, `Parser::parse_with` no longer builds a tree first for grammars with conflicts. In our tests, this takes about 10% to 20% less time, and about 4% less for a very ambiguous grammar. Only an ambiguous text with `Ambiguity::Explicit` still needs the tree.

### Fixed
- Python: the position in the message of a parse error counts characters, like the positions of tokens. It used to count bytes.
- Python: calling a `Transformer` on a tree no longer changes the tree. Before, a tree whose rule had no method got the transformed values as its children, and transforming it again silently dropped those that were not a `Tree` or `Token`, such as a list returned by a method. Such a rule now gives a new `Tree`, and a child that is neither a `Tree` nor a `Token` is kept. If you read the results from the tree you passed in, use the returned value instead.

### Rust: v0.10.2 & Python: v0.10.2 & npm: v0.10.2 - 2026-12-29

Changes in `v0.10.1..v0.10.2`

This release ships type stubs with the Python package, so IDEs and type checkers can see `Swiftlet`, `Tree` and `Token`. The Rust crates and the npm package have no changes in behaviour.

### Fixed
- Python: IDEs and type checkers now see `Swiftlet`, `Tree` and `Token`, with suggestions and documentation. The package ships type stubs and a `py.typed` marker; before, the import was flagged because these names live in a compiled module.

### Rust: v0.10.1 & Python: v0.10.1 & npm: v0.10.1 - 2026-12-29

Changes in `v0.10.0..v0.10.1`

This release adds counted repetition and rule templates to grammars. It also rejects a grammar in which a name is written against another name or a flag, such as `abC`, which earlier versions read as two items. See **Fixed** before you upgrade.

### Added
- Grammars can repeat an item a given number of times, in rules and in terminals: `x~3` for exactly three, and `x~1..3` for one to three. A rule allows counts up to 256.
- Grammars can have rule templates: `_sep{x, s}: x (s x)*`, used as `_sep{NUMBER, ","}`.

### Fixed
- Python: a grammar syntax error on a line that lost its backslashes, such as `"\""` in a string that is not raw, now suggests `r"""..."""`. ([#110](https://github.com/jmishra01/Swiftlet/issues/110))
- A name written against another name or a flag is now an error. Before, `abC` was read as `ab C`, `Ab` as `A b`, and the regex `/a/g` as `/a/` followed by the rule `g`. Put a space between two items.

### Changed
- A syntax error in a grammar names what was expected, such as `a rule name` or `"("`. Before, it listed the regular expressions that the grammar loader uses.

### Rust: v0.10.0 & Python: v0.10.0 & npm: v0.10.0 - 2026-12-27

Changes in `v0.9.0..v0.10.0`

This release makes the public Rust API smaller, and rejects grammars with a rule that can never match. In Rust, read **Changed** before you upgrade. For Python and npm, only the rejected grammars are different.

### Changed
- A grammar with a rule that can never match, because each of its alternatives leads to endless recursion, such as `a: a "x"`, is now rejected when it is loaded. In Rust, the error is the new `GrammarError::NonProductiveRule`, and `grammar!` reports it when the program is compiled. Add an alternative that ends the recursion, or remove the rule. ([`eaa29fe`](https://github.com/jmishra01/Swiftlet/commit/eaa29fe))
- Rust: the fields of `ParserConfig` are private. Set them with the methods of the same names: write `ParserConfig::new().algorithm(Algorithm::LALR)` instead of `ParserConfig { algorithm: Algorithm::LALR, ..Default::default() }`. ([`65f15b4`](https://github.com/jmishra01/Swiftlet/commit/65f15b4))
- Rust: the modules `lexer`, `parser` and `parser_frontends` are private, and `ParserEngine` is no longer exported. `swiftlet::lexer::Token` is now `swiftlet::Token`. ([`65f15b4`](https://github.com/jmishra01/Swiftlet/commit/65f15b4))
- Rust: `Algorithm`, `Ambiguity` and the error enums are `#[non_exhaustive]`, so a `match` on them needs a `_` arm. ([`65f15b4`](https://github.com/jmishra01/Swiftlet/commit/65f15b4))

### Rust: v0.9.0 & Python: v0.9.0 & npm: v0.9.0 - 2026-12-26

Changes in `v0.8.0..v0.9.0`

This release makes Earley much faster with ambiguous grammars, creates CLR and LALR parsers faster, and stores tokens directly in the tree. Grammars and trees stay the same. In Rust, read **Changed** before you upgrade. For Python and npm, everything under **Performance** and **Fixed** applies too, although most numbers there were measured in Rust. In Python, parsing itself is a little slower than in 0.8.0, as the last point under **Performance** explains.

### Changed
- Rust: `Ast::Token` holds a `Token` instead of an `Arc<Token>`, and `Ast::as_token`, `Ast::tokens` and `Ast::find_tokens` return `&Token`. Code that only reads tokens, such as `token.word()`, works as before. Write `Ast::Token(token)` instead of `Ast::Token(Arc::new(token))`, and `token.clone()` to keep a token without its tree. ([`90852f2`](https://github.com/jmishra01/Swiftlet/commit/90852f2))
- `max_memory` counts less for every token, because tokens take up less memory. The same limit allows larger trees. ([`90852f2`](https://github.com/jmishra01/Swiftlet/commit/90852f2))

### Performance
- Earley uses LALR tables much sooner for large grammars without conflicts. In Rust, a parser for a small programming language with 125 rules takes 15 ms instead of 62 ms for 200 KB of short texts. Programs that stop soon after the tables were created can take longer than before, up to about 20% in our tests. ([`e645dac`](https://github.com/jmishra01/Swiftlet/commit/e645dac), [`542d20c`](https://github.com/jmishra01/Swiftlet/commit/542d20c))
- Earley parses long ambiguous texts much faster with `ambiguity` set to resolve, if the grammar has no priorities. For 400 numbers joined by operators, it takes 11 ms instead of 83 ms in Rust. Twice as much text takes about four times as long there, not six to seven times. The trees are the same. ([`1ffd200`](https://github.com/jmishra01/Swiftlet/commit/1ffd200))
- Earley chooses by rule priorities faster. In Rust, a text with 400 numbers joined by operators whose rules have priorities takes about 340 ms instead of 610 ms, and 190 MB of memory instead of 240 MB. If a text is not ambiguous, priorities add almost no time: a 10 KB JSON text takes about 45% less time with a grammar that has priorities and conflicts. The trees are the same. ([`e25ca47`](https://github.com/jmishra01/Swiftlet/commit/e25ca47))
- Earley parses right-recursive lists in linear time and memory in more grammars with conflicts: with rule priorities, with several rules for the list, and with an optional part after it. In Rust, a list of 1000 numbers takes less than 0.5 ms instead of 20 to 32 ms, and less than 1 MB of memory instead of 24 to 36 MB. The trees are the same. ([`4c2fbc6`](https://github.com/jmishra01/Swiftlet/commit/4c2fbc6), [`1c0f5a4`](https://github.com/jmishra01/Swiftlet/commit/1c0f5a4))
- Earley parses right-recursive lists in linear time and memory with rule priorities, or with `ambiguity` set to explicit, even if a separator can follow the whole list, such as with an optional trailing comma. In Rust, a list of 2025 numbers takes about 1 ms instead of 131 ms, and 2 MB of memory instead of 101 MB. If the text is ambiguous, this needs the token after the separator to tell whether the list goes on, as with a trailing comma. A text that is only ambiguous near its end took up to about 60% longer than before in our tests. The trees are the same. ([`1c0f5a4`](https://github.com/jmishra01/Swiftlet/commit/1c0f5a4), [`2d79a57`](https://github.com/jmishra01/Swiftlet/commit/2d79a57))
- Earley is much faster if a grammar with `%left` or `%right` also has rule priorities. It now uses LALR tables for such grammars too, as long as `%left` and `%right` settle all ambiguities of a text and no other terminal matches a token as well. In Rust, a text with 200 numbers joined by operators takes 0.03 ms instead of 47 s, and one twice as long takes twice as long. Creating a parser for such a grammar takes longer, for example 0.02 ms instead of 0.002 ms for five rules. Where the tables cannot be used, the 200 numbers take about 1 s, and need about 15% to 25% more memory than before, which also counts towards `max_memory`. The trees are the same. ([`af86ec4`](https://github.com/jmishra01/Swiftlet/commit/af86ec4), [`d4a7eec`](https://github.com/jmishra01/Swiftlet/commit/d4a7eec))
- Earley reports errors sooner in long ambiguous texts if the grammar has rule priorities, `%left` or `%right`, or with `ambiguity` set to explicit. In Rust, a text with 200 numbers joined by operators and an error at its end takes about 6 ms instead of more than 100 ms with `%left` and `%right`, and 4 MB of memory instead of about 100 MB. With `max_memory`, such a text now leads to the error itself more often, instead of the error about memory. Some ambiguous texts without errors take up to about 10% longer. Error messages are the same. ([`d4a7eec`](https://github.com/jmishra01/Swiftlet/commit/d4a7eec))
- Tokens no longer need an allocation each. In Rust, parsing a 20 KB JSON text, reading the tokens and freeing the tree takes about 15% less time with LALR and with Earley. The tree of a 1 MB JSON text takes about 40% less memory with LALR. With `keep_all_tokens` set to false, it takes about 25% less memory and as long as before. ([`90852f2`](https://github.com/jmishra01/Swiftlet/commit/90852f2))
- With `ambiguity` set to explicit, the trees of an ambiguous text need more memory, because every derivation has its own copy of the tokens. ([`90852f2`](https://github.com/jmishra01/Swiftlet/commit/90852f2), [`81f8634`](https://github.com/jmishra01/Swiftlet/commit/81f8634))
- Earley copies far fewer nodes with `ambiguity` set to explicit. In Rust, a text with 10 numbers joined by operators and all its 4862 trees takes 2.3 ms instead of 22 ms, and 13 MB of memory instead of 22 MB. A list of 1000 numbers of which one is ambiguous takes 0.7 ms instead of 102 ms if the list is left-recursive. A text with only one tree takes as long as with `ambiguity` set to resolve, which is about 70% less time than before. Some texts now stay within `max_memory` that did not before. The trees and their order are the same. ([`81f8634`](https://github.com/jmishra01/Swiftlet/commit/81f8634))
- Earley no longer gets stuck in some grammars with `ambiguity` set to explicit, if rules can lead back to themselves without matching any text. In Rust, a grammar with four rules and 320 trees for an empty text did not finish within 10 s, and now takes about 5 ms. If there are too many trees, `max_memory` stops the parse much sooner. In such grammars, some texts need up to about twice as much memory as before, so they can reach `max_memory` earlier. The trees and their order are the same. ([`e41e8ff`](https://github.com/jmishra01/Swiftlet/commit/e41e8ff))
- CLR parsers are created much faster. In Rust, it takes 0.05 ms instead of 0.24 ms for a JSON grammar, and 1.2 ms instead of 168 ms for the grammar of a small programming language with 125 rules. The tables are the same. If a grammar has several conflicts, `check` may report a different one first. ([`c2dfac9`](https://github.com/jmishra01/Swiftlet/commit/c2dfac9), [`408468d`](https://github.com/jmishra01/Swiftlet/commit/408468d), [`f3edc55`](https://github.com/jmishra01/Swiftlet/commit/f3edc55))
- LALR parsers are created faster, and so are the tables that Earley uses for grammars without conflicts. In Rust, it takes 0.4 ms instead of 2.1 ms for the grammar of the same small language, 2.8 ms instead of 63 ms for one with 60 levels of operators, and 2.4 ms instead of 192 ms for one with 400 kinds of statements. For the last one, it also needs 16 MB of memory at most instead of 196 MB. The tables are the same. ([`408468d`](https://github.com/jmishra01/Swiftlet/commit/408468d), [`f3edc55`](https://github.com/jmishra01/Swiftlet/commit/f3edc55))
- The first grammar that a program loads takes about 1.3 ms instead of 9 ms, with every algorithm, because Swiftlet reads grammars with a CLR parser of its own. ([`c2dfac9`](https://github.com/jmishra01/Swiftlet/commit/c2dfac9), [`f3edc55`](https://github.com/jmishra01/Swiftlet/commit/f3edc55))
- Python: threads that share a `Swiftlet` object parse at the same time instead of waiting for each other. With four threads, the parsing itself takes about 60% less time with CLR and LALR, and about 30% less with Earley. Creating the Python tree still needs the GIL, so the total gain is smaller. ([`0fb78a5`](https://github.com/jmishra01/Swiftlet/commit/0fb78a5))
- Python: parsing a text takes about 2% to 10% longer than in 0.8.0, mostly more for longer texts, while creating a parser takes about 25% to 45% less time. Part of this comes from storing tokens in the tree, and part from the upgrade of the Python bindings library, after which freeing a tree takes about 14% longer. This was measured after the release, with arithmetic, JSON and SQL grammars. Parsing in Rust did not get slower in our benchmark. ([`90852f2`](https://github.com/jmishra01/Swiftlet/commit/90852f2), [`43bd27e`](https://github.com/jmishra01/Swiftlet/commit/43bd27e))

### Fixed
- Earley no longer takes exponential time for some grammars with rule priorities, `%left` or `%right` in which rules can lead back to themselves without matching any text. With `ambiguity` set to resolve, a grammar with five rules took 3 s for an empty text, and another one did not finish a text with four characters. In Rust, they now take less than 0.1 ms and about 1 ms. `max_memory` did not stop such a parse. The trees are the same. ([`fc7db90`](https://github.com/jmishra01/Swiftlet/commit/fc7db90))

### Security
- Python: the bindings use pyo3 0.29, which fixes the advisories RUSTSEC-2026-0176 and RUSTSEC-2026-0177. ([`43bd27e`](https://github.com/jmishra01/Swiftlet/commit/43bd27e))

### Rust: v0.8.0 & Python: v0.8.0 & npm: v0.8.0 - 2026-12-24

Changes in `v0.7.2..v0.8.0`

In Rust, this release adds the `grammar!` macro, which checks grammars while your program compiles and makes parsing faster, and `parse_with`, which parses without building a tree. Grammars and trees stay the same. In Rust, read **Changed** before you upgrade. For Python and npm, only the changes to tree nodes and `max_memory` matter.

### Added
- Rust: `Parser::parse_with` parses a text directly into your own values. It calls your code for every token and rule instead of building a tree. A 1 MB JSON text takes about 40% less time with LALR than parsing it, converting the tree and freeing it. Earley still builds a tree first for grammars with conflicts, so it is not faster there. See the example `parse_with_actions`.
- Rust: the `grammar!` macro in the new crate `swiftlet-macros` checks a grammar when your program compiles. Invalid grammars, missing start rules, and conflicts with CLR or LALR become compiler errors. With CLR and LALR, the finished tables become part of your program, so that it does not have to load the grammar: in Rust, the first parser of a program for a JSON grammar takes about 0.06 ms to create instead of 10 ms.
- Rust: with CLR and LALR, `grammar!` also writes Rust code that finds the tokens. With `keep_all_tokens` set to false, a 1 MB JSON text takes about 25% less time with `parse` than without the macro, and about 33% less with `parse_with`. If all tokens are kept, `parse` gains about 15%. Terminals that this does not suit, such as those with look-around, are still found with regexes. The results are the same.
- Rust: with `actions = Name`, `grammar!` also generates a trait for `parse_with` that has a method for every rule and alias. A missing or misspelled one is a compiler error, instead of a rule name that no `match` arm handles.
- Rust: `Parser::node_names` returns the names that the nodes of a tree can have.

### Changed
- Rust: the name in `Ast::Tree` and `Symbol::NonTerminal` is a `NodeName` instead of a `String`. `name.as_str()` and comparisons with a string literal work as before. Write `"expr".into()` to create a name, and `name.to_string()` to get a `String`.
- `max_memory` no longer counts the name of every tree node, because nodes share their names. The same limit allows slightly larger trees.

### Performance
- Tree nodes share the name of their rule instead of each having a copy. In Rust, parsing a 1 MB JSON text with LALR, reading the tree and freeing it takes about 5% less time. With `keep_all_tokens` set to false, parsing it and freeing the tree takes about 9% less.

### Rust: v0.7.2 & Python: v0.7.2 & npm: v0.7.2 - 2026-12-24

Changes in `v0.7.1..v0.7.2`

This release makes Earley faster at finding errors, and all three algorithms faster if strings are left out of the tree. Grammars, trees and error messages stay the same. It applies to Rust, Python and npm.

### Performance
- Earley finds errors faster in texts that it parses with LALR tables: it no longer parses the text again from the start to tell what could have followed. In Rust, a 7 KB JSON text with an error takes about 40% less time than in 0.7.1, and 25% less than in 0.6.0. Error messages stay the same. Texts that are nested thousands of levels deep where the error is take 10% to 20% longer than in 0.7.1.
- Parsing with LALR or CLR tables, which Earley also uses for grammars without conflicts, allocates no memory for tokens that are left out of the tree. In Rust, a 1 MB JSON text takes about 17% less time with `keep_all_tokens` set to false. With the default, it takes as long as before.

### Rust: v0.7.1 & Python: v0.7.1 & npm: v0.7.1 - 2026-12-24

Changes in `v0.7.0..v0.7.1`

This release makes Earley parsers quick to create again. Grammars, trees and error messages stay the same. It applies to Rust, Python and npm.

### Performance
- Creating an Earley parser takes about as long as in 0.6.0 again. In 0.7.0 it took 4 to 10 times as long, which made it slower to parse just one short text with a new parser.

### Rust: v0.7.0 & Python: v0.7.0 & npm: v0.7.0 - 2026-12-24

Changes in `v0.6.0..v0.7.0`

This release makes parsing faster with all three algorithms, and adds options to limit the memory of a parse and to leave strings in rules out of the tree. Unless you set these options, grammars and trees stay the same. In Rust, read **Changed** before you upgrade. Everything else applies to Rust, Python and npm.

### Added
- `max_memory` (`maxMemory` in JavaScript) limits about how many bytes one parse may use, with all three algorithms. A parse that needs more fails with an error, instead of using up the memory of the computer. This can happen with short texts: with explicit ambiguity, 16 operands of `e: e "-" e` have 9.7 million trees. There is no limit by default.
- `keep_all_tokens` (`keepAllTokens` in JavaScript). Set it to false to leave strings written in a rule, such as `"+"`, out of the tree, as Lark does. Named terminals and regexes stay. The default is true, so trees do not change.

### Changed
- Rust: `ParserConfig` has the new fields `max_memory` and `keep_all_tokens`, and `ParseError` the new variant `MemoryLimit`. Add `..ParserConfig::default()` if you list all fields.

### Performance
- CLR and LALR hardly slow down with the number of keywords in a grammar, because they only try terminals that can start with the next character. In Rust, 5,000 tokens parse 2.5 times faster with 20 keywords, and 6 times faster with 150.
- CLR and LALR allocate less memory for `*`, `+`, groups, `_rules` and `?rules`. All three algorithms match simple terminals, such as numbers, names and quoted strings, without a regex. Together with the change above, a 53 KB JSON text takes about half the time in Rust with CLR and LALR. Earley gains little.
- Earley uses LALR tables for grammars without conflicts, once it has parsed enough text to make up for creating them. In Rust, a 53 KB JSON text takes about a third of the time, as little as with LALR. Texts with an error near the end can take about 20% longer.
- Earley skips rules that cannot start with the next character, and allocates less memory to build trees. This also helps before there are tables, and with grammars that have conflicts.

### Rust: v0.6.0 & Python: v0.6.0 & npm: v0.6.0 - 2026-12-24

Changes in `v0.5.0..v0.6.0`

This release adds operator precedence, stops keywords from splitting longer names, and makes parsing faster. Read **Changed** before you upgrade: some grammars now give different trees. Everything applies to Rust, Python and npm.

### Changed

Some grammars now give different trees:
- A string in a rule has the same priority as other terminals, so a keyword does not split a longer name. With `start: "if" NAME | NAME`, `iffy` is one `NAME`; it used to be `if` and `fy`. If both match the same text, the keyword is still used.
- The same goes for any terminal that matches more text than the string. With `"-" e | NUM` and `NUM: /-?[0-9]+/`, `-5` is one `NUM`. To get the old tree, use a named terminal with a priority instead of the string, such as `MINUS.1: "-"`.
- A terminal with priority 1 wins over a string in a rule. They used to have the same priority.
- A token that matches right away comes before one that only matches after ignored text. So a named terminal can win over an ignored comment that starts with the same text, as a string in a rule already did. With `SLASH: "/"` and `//` comments ignored, a `///` comment can be read as a `SLASH` and a `//` comment.

### Added
- `%left` and `%right` set the precedence and associativity of operators, so `e: e "+" e | e "*" e` no longer needs one rule per level. They work the same way with Earley, CLR and LALR.

### Fixed
- A named terminal such as `NL: "\n"` was skipped if `%ignore WS` also matches it and another token could follow, so `line: NAME+ NL` joined several lines into one. Strings in a rule did not have this problem.
- Earley rejected some texts that end in ignored text, if that starts like a token that could follow. With `NAME ("/" NAME)?` and `//` comments ignored, `a//` now parses, as it does with CLR and LALR.
- Earley merged nested nodes of a `?rule` that is declared on several lines, such as `?e: e "+" N` and `?e: N`. It now keeps them apart, as CLR and LALR do.

### Performance
- The lexer skips terminals that cannot start with the next character. In Rust, a 1 MB JSON text takes about 30% less time with CLR and LALR, and 20% less with Earley. In Python, where building the tree takes part of the time, shorter texts take 13% to 18% less with LALR and 9% to 13% less with Earley.

### Rust: v0.5.0 & Python: v0.5.0 & npm: v0.5.0 - 2026-12-23

Changes in `v0.4.0..v0.5.0`

This release makes parsing faster, most of all for long texts. Grammars, trees and error messages stay the same. Unless a line says otherwise, it applies to Rust, Python and npm.

Times from Python for a JSON text, on one Linux machine:

| Task | 0.4.0 | 0.5.0 | Speedup |
|---|---|---|---|
| LALR, 63 KB | 10.5 ms | 6.1 ms | 1.7x |
| LALR, 1 MB | 552 ms | 158 ms | 3.5x |
| Earley, 63 KB | 54.5 ms | 9.9 ms | 5.5x |
| Earley, 1 MB | 1170 ms | 272 ms | 4.3x |
| LALR parse and `Transformer`, 63 KB | 17.9 ms | 6.8 ms | 2.6x |
| Earley parse and `Transformer`, 63 KB | 62.7 ms | 9.9 ms | 6.3x |

CLR gains as much as LALR. The last two rows use the new `transformer` option.

### Changed
- Rust: `EarleyItem` and `Backpointer` in `parser::earley` are no longer public. No public function used them.
- Rust and Python: with debug output on, CLR and LALR print `action:` instead of `lr_table:` for each step.
- Python: a `Token` from a parse keeps the whole text in memory for as long as it exists. To keep a few tokens from many large texts, store `token.get_word()` instead.

### Added
- Python: `parser.parse(text, transformer=...)` returns what a `Transformer` makes of the text, without building the tree in between.

### Fixed
- CLR and LALR took quadratic time for long repetitions such as `("," value)*`.
- Python: a `Transformer` can handle trees of any depth. Deep ones used to raise `RecursionError`.

### Performance
- CLR and LALR look up their tables by number instead of by name.
- Earley no longer searches for the items that a completed rule belongs to, and needs less than a third of the memory.
- Python: `Transformer` takes about half the time, and `iter_subtree`, `find_pred` and `find_data` are several times faster.

### Rust: v0.4.0 & Python: v0.4.0 & npm: v0.4.0 - 2026-12-23

Changes in `v0.3.0..v0.4.0`

This release adds a third parsing algorithm, LALR(1). Unless a line says otherwise, it applies to both Rust and Python.

### Changed
- Conflict messages have a new wording, also in `Parser::check` and the Python warning. Code that compares the exact text needs an update.
- Rust: `Algorithm` has a new variant, so a `match` on it without a wildcard needs a new arm.
- The `LICENSE` file is now MIT, as the crates already said. It used to hold the text of GPL-3.0. The packages now include the license.

### Added
- LALR(1) parser: `Algorithm::LALR` in Rust, `algorithm="lalr"` in Python. It builds much smaller tables than CLR, so the parser is quicker to create, most of all for larger grammars. A few grammars that work with CLR have a conflict with LALR.
- New npm package `swiftlet-wasm`, which runs Swiftlet in browsers and Node.js through WebAssembly, with any of the three algorithms. It returns nested trees, reports where a text is wrong, and includes TypeScript types.

### Fixed
- When parsing runs into a conflict, the error names the rules and the token involved instead of just saying "Shift-Reduce conflict". Rules and tokens are written as in the grammar, without generated names.

### Rust: v0.3.0 & Python: v0.3.0 - 2026-12-23

Changes in `v0.2.2..v0.3.0`

This release fixes many cases where Swiftlet built a wrong tree, accepted invalid input or crashed. Unless a line says otherwise, it applies to both Rust and Python. Read **Changed** before you upgrade: some grammars need a small edit.

### Changed

Grammars and inputs that were accepted by mistake are now rejected:
- Input left over after a complete parse is an error. It used to be dropped silently.
- Undefined terminals, unknown `%import` names, duplicate terminals and self-referencing terminals are grammar errors.
- Negative rule priorities are grammar errors. Terminals can have them.

Some grammars now have a different meaning:
- `[...]` in a terminal means "optional", as it does in a rule. It used to be a character class; write `"b" | "c"` for that.
- String literals resolve escapes, so `"\n"` is a line break.
- Repeating a rule adds alternatives instead of replacing the first definition.
- `WS_INLINE` matches only spaces and tabs. It used to match line breaks too; use `WS` for that.

Some trees come out differently:
- CLR follows the documented token order: priority, longest match, literals, then definition order. Earley now settles equally long matches the same way.
- Earley takes rule priorities into account.
- Literals that start with an underscore, such as `"_"`, are no longer left out of the tree.

Rust API:
- `ParseError::FailedToParse` has named fields for the position, the expected terminals and the text, instead of a single string.
- The minimum supported Rust version is 1.88.

Python API:
- Token and tree offsets, and `len(token)`, count characters instead of bytes, so `text[token.get_start():token.get_end()]` is the token's text.
- Creating a parser raises `ValueError` if the start rule is missing, and gives a `UserWarning` if the grammar has a CLR conflict. Both used to show up only while parsing.
- An `AttributeError` raised inside a `Transformer` or `Visitor` method is no longer hidden, and rules without a method no longer print a message.

### Added
- Grammars can contain `//` comments, `\` line continuations and a byte order mark.
- Ranges such as `"a".."z"` can be used in rules, and terminals can have a negative priority.
- Rust: `Parser::check` reports a missing start rule or a CLR conflict without parsing anything.
- Rust: `Ast::drop_deep` frees a very deeply nested result without overflowing the stack.
- Python: wheels for Intel Macs, ARM Linux, Alpine and older Linux systems, and a source package for everything else.

### Fixed

Grammars
- `/a|b/` could skip text before `b`, and alternation leaked out of its part of a terminal (`/a|b/ "c"`).
- Alternatives inside `[...]`, `(...)+` and aliases were joined into one sequence.
- `+`, `*` and `?` in terminals apply to the whole operand, and strings such as `"+"` match literally. So do the endpoints of a range.
- Terminals that differ only in case (`"a"` and `"A"`) no longer collide, and an alias can be used more than once.
- An alias with the same name as a rule no longer removes that rule's parent from the tree.
- `%ignore` accepts regexes, and matches strings literally.
- Inline regexes are Unicode-aware.
- `CNAME` matches one-character names, and `STRING` and `QUOTE` handle escaped quotes.

Parsing
- Rules can match nothing (`start: A?` on empty input).
- When the preferred token leads nowhere, the other matching tokens are tried.
- Terminals that match nothing no longer loop forever, and neither does CLR when a priority hides a conflict between rules that match nothing.

Crashes
- Inline `/.+/`, invalid regexes, reversed ranges, negative priorities and missing start rules no longer panic.
- Cyclic grammars no longer overflow the stack in explicit mode, and neither does building the tree for deeply nested input.
- Python: a panic in the Rust core raises an exception instead of ending the process, and deeply nested results no longer crash the interpreter.

Errors
- Errors show only the line they are on, with the caret under the unexpected text. The caret also lines up after tabs and full-width characters.
- Errors about leftover input say "Expected the end of the input" instead of listing nothing.
- Token line numbers count every line break.

### Performance
- Loading time no longer doubles with every optional in a rule.
- Explicit mode builds the parts that trees have in common only once, which is about twice as fast on ambiguous text and much faster on long unambiguous text. The number of trees still grows exponentially.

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
