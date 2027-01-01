# FIRST, FOLLOW and lookaheads in CLR and LALR

An LR parser reads tokens from left to right. When it has read all symbols of a rule, it has to decide
whether the rule is finished. It decides by the next token, the **lookahead**. CLR and LALR use the same
parsing loop and only differ in how they find out which lookaheads are right.

| Algorithm | What it uses | Where |
|---|---|---|
| CLR | FIRST, with lookaheads kept in each item | [clr.rs](../crates/swiftlet/src/parser/clr.rs) |
| LALR | FOLLOW for each state, not for the whole grammar | [lalr.rs](../crates/swiftlet/src/parser/lalr.rs) |

Contents:

1. [FIRST and FOLLOW](#1-first-and-follow)
2. [How CLR builds its states](#2-how-clr-builds-its-states)
3. [How LALR finds its lookaheads](#3-how-lalr-finds-its-lookaheads)
4. [Cycles: `propagate`](#4-cycles-propagate)
5. [Conflicts that only LALR has](#5-conflicts-that-only-lalr-has)
6. [See it yourself](#6-see-it-yourself)

The examples use the short notation of textbooks. `•` shows how much of a rule has been read, and
`{;}` is a set of lookaheads. `END` is the end of the text. The state numbers are made up.

------------------------------------------------------------------------

# 1. FIRST and FOLLOW

-   **FIRST(X)**: the terminals that `X` can start with.
-   **FOLLOW(X)**: the terminals that can come right after `X`, anywhere in the grammar.

```
S → A B C
A → "a"
B → "b" | (empty)
C → "c"
```

| | FIRST | FOLLOW |
|---|---|---|
| `S` | `a` | `END` |
| `A` | `a` | `b`, `c` (`B` can be empty) |
| `B` | `b` | `c` |
| `C` | `c` | `END` |

The simplest LR method, SLR(1), finishes a rule for `X` before any terminal in FOLLOW(X). Swiftlet does
not do this. FOLLOW mixes all places where `X` is used, so it reports conflicts that a state does not
really have.

------------------------------------------------------------------------

# 2. How CLR builds its states

```
S → A ";" | "(" A ")"
A → "x" B | "p"
B → "y" A | "q"
```

A state is a set of **items**. An item is a rule, the place of the dot, and the lookaheads that may
follow the finished rule.

## Start

The first state starts from `[Root → • S, {END}]`. `Root` is an extra rule around the start rule. The
items that a state starts from are its **kernel**.

## Closure

If the dot is before a non-terminal, its rules are added. Their lookaheads are FIRST of what comes
after the non-terminal. If all of that can be empty, the lookaheads of the item are added too.

```
state 0:
  Root → • S          {END}   kernel
  S → • A ";"         {END}   nothing comes after S, so END is passed on
  S → • "(" A ")"     {END}
  A → • "x" B         {;}     FIRST(";")
  A → • "p"           {;}
```

## Moving the dot

The items are grouped by the symbol after the dot. Moving the dot past it gives the kernel of the next
state. The lookaheads do not change.

| From state 0 over | New kernel |
|---|---|
| `S` | `Root → S •  {END}` |
| `A` | `S → A • ";"  {END}` |
| `"("` | `S → "(" • A ")"  {END}` |
| `"x"` | `A → "x" • B  {;}` |
| `"p"` | `A → "p" •  {;}` |

## Known or new

A state is only used again if its kernel is exactly the same, **with the same lookaheads**. This is
where recursion ends:

```
A → "x" • B  {;}   --"y"-->   B → "y" • A  {;}   --"x"-->   A → "x" • B  {;}
```

After `"("`, the lookahead is `)` instead of `;`, so the states for `A` and `B` are built again:

```
from the start:  A → "p" •  {;}
after "(":       A → "p" •  {)}
```

All six states inside `A` and `B` exist twice. CLR has 19 states for this grammar, LALR has 13. For
large grammars, the difference is much bigger.

CLR needs no further step: a finished item already has the terminals that it may be finished before.

## In the code

-   `first_sets` computes FIRST for all non-terminals.
-   `ClrGrammar::closure` collects the lookaheads for each non-terminal until no set grows any more.
-   `Automaton::new` is the main loop. It only compares kernels, which determine the rest of a state.
-   Items that only differ in their lookahead are one `Item` with a set of lookaheads.

------------------------------------------------------------------------

# 3. How LALR finds its lookaheads

LALR builds its states without lookaheads, so states that only differ in those are one state from the
start. It then computes the lookaheads with the method of DeRemer and Pennello (1982).

It keeps a `follow` set for each **transition** over a non-terminal: a pair of a state and the
non-terminal that is read there. (0, A) means "`A`, read in state 0".

```
S → A B C             state 0:  S → • A B C
A → "a"               state 1:  S → A • B C
B → "b" | (empty)     state 2:  S → A B • C
C → "c"
```

## Step 1: direct terminals

The terminals that can be read right after the transition:

| Transition | `follow` | Why |
|---|---|---|
| (0, S) | `END` | `S` is the start rule |
| (0, A) | `b` | state 1 can read `b` |
| (1, B) | `c` | state 2 can read `c` |
| (2, C) | nothing | `C` is the last symbol of its rule |

## Step 2: `reads` looks past empty symbols

After `A`, the parser is in state 1, which has a transition over `B`. `B` can be empty, so what follows
`B` can also follow `A`:

```
(0, A) reads (1, B)
follow(0, A) = {b} ∪ {c} = {b, c}
```

## Step 3: `includes` looks at the rule around it

`C` ends the rule `S → A B C`. When `C` is finished, so is `S`, and what follows `S` also follows `C`:

```
(2, C) includes (0, S)
follow(2, C) = {} ∪ {END} = {END}
```

This also holds if everything after the symbol can be empty. In `S → A B`, `A` would include `S` too.

The transition over `S` has to be in the state where the rule began. This keeps the sets apart for each
state, unlike FOLLOW.

## Step 4: `lookback` goes from transitions to rules

The parser finishes a *rule* in a *state*, so it needs lookaheads for that pair. To finish a rule, it
drops the symbols of the rule, is **back** in the state where the rule began, and takes the transition
over the non-terminal from there. The next token has to be one that can follow this transition.

For each transition, the rule is followed from the state where it begins to the state where it ends:

| Transition | Rule | Ends in the state | Lookaheads there |
|---|---|---|---|
| (0, A) | `A → "a"` | after `"a"` | `b`, `c` |
| (1, B) | `B → "b"` | after `"b"` | `c` |
| (1, B) | `B → (empty)` | state 1 itself | `c` |
| (2, C) | `C → "c"` | after `"c"` | `END` |
| (0, S) | `S → A B C` | after `C` | `END` |

If a rule can begin in several states but ends in the same one, its lookaheads are the **union** of their
`follow` sets. Here LALR can lose information that CLR keeps, see [section 5](#5-conflicts-that-only-lalr-has).

## Example: the text `ac`

1.  Read `a`. The next token is `c`, so `A` is finished. This needs `reads`.
2.  `B` is finished as empty before `c`. Read `c`.
3.  At the end of the text, `C` is finished. This needs `includes`.
4.  `S` is finished.

## In the code

`Automaton::lookaheads` has all four steps, with variables of the same names. `includes` and `lookback`
are collected in the same loop.

------------------------------------------------------------------------

# 4. Cycles: `propagate`

`reads` and `includes` both say "this set also needs everything in that set". `propagate` applies them,
also over several steps. Sets can need each other:

```
S → A ";"             state 0:  the start
A → "x" B | "p"       state 1:  A → "x" • B
B → "y" A | "q"       state 2:  B → "y" • A   ("x" leads back to state 1)
```

| Transition | Direct terminals | `includes` |
|---|---|---|
| (0, A) | `;` | none |
| (1, B) | nothing | (0, A), (2, A) |
| (2, A) | nothing | (1, B) |

(1, B) and (2, A) need each other, so both have to end up with the same set. `propagate` finds such
groups with a depth-first search, like Tarjan's algorithm for strongly connected components:

-   `open` has the sets that are not final yet.
-   `lowest` has the lowest place in `open` that each set can reach. It is 0 for sets that were not
    visited, and `DONE` for final ones.

| Step | `open` | What happens |
|---|---|---|
| 1. Visit (0, A) | (0, A) | It needs nothing, so it is final: `{;}` |
| 2. Visit (1, B) | (1, B) | Its place is 1, and so is `lowest` |
| 3. It needs (0, A) | (1, B) | That is final, so its set is added: `{;}` |
| 4. It needs (2, A) | (1, B), (2, A) | Not visited yet, so visit it: place 2 |
| 5. (2, A) needs (1, B) | (1, B), (2, A) | Still open, so this is a cycle. (2, A) gets `{;}`, and its `lowest` is now 1 |
| 6. Leave (2, A) | (1, B), (2, A) | `lowest` is not its own place, so it stays open |
| 7. Leave (1, B) | empty | `lowest` is its own place, so the group is complete. All its members get the set of (1, B) |

The copy in step 7 is needed because of the order. If (1, B) had looked at (2, A) before (0, A), then
(2, A) would have got the set of (1, B) while it was still empty.

Each set is visited once. Repeating all steps until nothing changes would give the same result, but can
take many rounds.

------------------------------------------------------------------------

# 5. Conflicts that only LALR has

```
start: "a" e "c" | "a" f "d" | "b" f "c" | "b" e "d"
e: "x"
f: "x"
```

After `x`, the parser has to finish `e` or `f`. Which one is right depends on the letter before and the
letter after:

| | before `c` | before `d` |
|---|---|---|
| after `a` | `e` | `f` |
| after `b` | `f` | `e` |

**CLR** has two states, and the next token decides in both:

```
after "a" "x":   e → "x" •  {c}      f → "x" •  {d}
after "b" "x":   e → "x" •  {d}      f → "x" •  {c}
```

**LALR** has one state for both, with the union of the lookaheads. It no longer knows which letter came
first, and both rules fit both tokens. This is a **reduce-reduce conflict**:

```
after "x":   e → "x" •  {c, d}      f → "x" •  {c, d}
```

Merging states never adds a *shift*-reduce conflict. The merged states have the same items apart from
the lookaheads, so they can read the same terminals. If one of those clashes with a lookahead after
merging, it already did in one of the CLR states.

## What helps

-   **Use CLR or Earley.** Both parse `axc`, `axd`, `bxc` and `bxd`.
-   **Write separate rules for the two contexts.** LALR then parses all four texts too:

        start: "a" e "c" | "a" f "d" | "b" f2 "c" | "b" e2 "d"
        e: "x"
        f: "x"
        e2: "x"
        f2: "x"

-   **A rule priority does not help here.** With `f.5: "x"`, the conflict is gone, but LALR finishes `f`
    every time and rejects the valid texts `axc` and `bxd`. A priority is for texts that fit both rules.

The hint in the error message knows the difference. It looks at the CLR states that LALR merged, and
only suggests a priority where no valid text is lost. See
[lalr_conflicts.rs](../crates/swiftlet/src/parser/lalr_conflicts.rs).

------------------------------------------------------------------------

# 6. See it yourself

With the `debug` feature, `ParserConfig::debug(true)` prints the FIRST sets (CLR), the states and the
tables.

The output has more rules and states than the examples here, because Swiftlet puts the alternatives of a
rule into helper rules such as `_or_expr_1`. For the grammar in [section 2](#2-how-clr-builds-its-states),
it prints 24 states for CLR and 16 for LALR, instead of 19 and 13.

The test `lookaheads_match_merged_canonical_states` in [lalr.rs](../crates/swiftlet/src/parser/lalr.rs)
checks that the lookaheads of LALR are the same as those of CLR after merging its states.
