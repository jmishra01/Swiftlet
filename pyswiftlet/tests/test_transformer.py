"""Tests for `Transformer` and `Visitor`."""

import contextlib
import io
import operator
import unittest
from typing import Any

from swiftlet import Discard, Swiftlet, Transformer, Tree, Visitor, v_args


class TransformerTests(unittest.TestCase):
    def parse(self) -> Tree:
        return Swiftlet('start: item\nitem: "a"').parse("a")

    def test_errors_inside_methods_are_raised(self) -> None:
        class Broken(Transformer):
            def item(self, children):
                return children[0].missing

        class BrokenVisitor(Visitor):
            def item(self, tree):
                tree.missing

        for broken in (Broken(), BrokenVisitor()):
            with self.subTest(broken=type(broken).__name__):
                with self.assertRaisesRegex(AttributeError, "missing"):
                    broken(self.parse())

    def test_rules_without_a_method_are_kept_quietly(self) -> None:
        class Upper(Transformer):
            def item(self, children):
                return children[0].upper()

        output = io.StringIO()
        with contextlib.redirect_stdout(output):
            tree = Upper()(self.parse())

        self.assertEqual(tree.get_name(), "start")
        self.assertEqual(tree.get_children(), ["A"])
        self.assertEqual(output.getvalue(), "")

    def test_token_callbacks_convert_words(self) -> None:
        class Pair(Transformer):
            def start(self, children):
                return children

        tree = lambda: Swiftlet("start: INT WORD INT\n%import (INT, WORD)").parse("1ab2")
        self.assertEqual(Pair()(tree()), [1, "ab", 2])
        self.assertEqual(Pair({"WORD": str.upper, "INT": float})(tree()), [1.0, "AB", 2.0])

        without = Pair()
        without.token_callback = None
        self.assertEqual(without(tree()), ["1", "ab", "2"])

    def test_transforming_while_parsing_gives_the_same_result(self) -> None:
        class Partial(Transformer):
            """Has no method for `pair`, whose trees are kept."""

            def __init__(self):
                super().__init__({"WORD": str.upper})
                self.calls = []

            def start(self, children):
                self.calls.append(("start", len(children)))
                return children

            def item(self, children):
                self.calls.append(("item", children))
                return tuple(children)

        for algorithm in ("earley", "clr", "lalr"):
            with self.subTest(algorithm=algorithm):
                parser = Swiftlet(
                    "start: (item | pair)+\nitem: INT | WORD\npair: \"(\" item item \")\"\n"
                    "%import (INT, WORD, WS)\n%ignore WS",
                    algorithm=algorithm,
                )
                after, during = Partial(), Partial()
                expected = after(parser.parse("1 x (a 2) b"))
                result = parser.parse("1 x (a 2) b", transformer=during)
                self.assertEqual(during.calls, after.calls)
                self.assertEqual(str(result), str(expected))
                self.assertEqual(result[0], (1,))
                self.assertEqual(result[2].get_name(), "pair")
                self.assertEqual(result[2].get_children(), ["(", ("A",), (2,), ")"])

    def test_transforming_leaves_the_tree_unchanged(self) -> None:
        class Lists(Transformer):
            """Has no method for `start`, whose tree is kept around the list."""

            def array(self, children):
                return children

        parser = Swiftlet(
            'start: value\n?value: INT | array\narray: "[" [value ("," value)*] "]"\n'
            "%import (INT, WS)\n%ignore WS"
        )
        text = "[1, [2]]"
        tree = parser.parse(text)
        before = repr(tree)
        first, second = Lists()(tree), Lists()(tree)
        self.assertEqual(repr(tree), before)
        self.assertIsNot(first, tree)
        self.assertEqual(str(first), str(second))
        self.assertEqual(str(first), str(parser.parse(text, transformer=Lists())))
        self.assertEqual(first[0], ["[", 1, ",", ["[", 2, "]"], "]"])

    def test_children_that_are_not_trees_or_tokens_are_kept(self) -> None:
        class Count(Transformer):
            def item(self, children):
                return len(children)

        others = [[1, 2], "text", None, 3]
        tree = Tree("start", [*others, Tree("kept", others), Tree("item", others)])
        result = Count()(tree)
        self.assertEqual(result.get_children()[:4], others)
        self.assertIs(result[0], others[0])
        self.assertEqual(result[4].get_children(), others)
        self.assertEqual(result[5], 4)

    def test_transforming_while_parsing_a_single_token(self) -> None:
        parser = Swiftlet("?start: INT\n%import INT")
        self.assertEqual(parser.parse("7", transformer=Transformer()), 7)

    def test_transforming_while_parsing_raises_errors(self) -> None:
        class Broken(Transformer):
            def item(self, children):
                return children[0].missing

        parser = Swiftlet('start: item\nitem: "a"')
        with self.assertRaisesRegex(AttributeError, "missing"):
            parser.parse("a", transformer=Broken())
        with self.assertRaises(ValueError):
            parser.parse("b", transformer=Broken())
        for wrong in (Broken, len, "item"):
            with self.subTest(wrong=wrong):
                with self.assertRaisesRegex(TypeError, "must be a Transformer"):
                    parser.parse("a", transformer=wrong)
        # The parser can still be used, also from inside a method.
        class Nested(Transformer):
            def item(self, children):
                return parser.parse("a").get_name()

        self.assertEqual(parser.parse("a", transformer=Nested()).get_children(), ["start"])

    def test_overridden_call_is_used_while_parsing(self) -> None:
        class Wrapped(Transformer):
            def __call__(self, tree):
                return ["wrapped", super().__call__(tree).get_name()]

        parser = Swiftlet('start: item\nitem: "a"')
        self.assertEqual(parser.parse("a", transformer=Wrapped()), ["wrapped", "start"])

    def both(self, parser: Swiftlet, text: str, transformer: Transformer) -> Any:
        """Transforms a tree and while parsing, which must give the same result."""
        result = transformer(parser.parse(text))
        self.assertEqual(str(parser.parse(text, transformer=transformer)), str(result))
        return result

    def test_v_args_on_a_class(self) -> None:
        @v_args(inline=True)
        class Calculate(Transformer):
            from operator import add, neg

            number = float
            sub = staticmethod(operator.sub)

            @classmethod
            def mul(cls, left, right):
                return left * right

            def div(self, left, right):
                return self.checked(left, right)

            def checked(self, left, right=1):
                return left / right

            @v_args()
            def group(self, children):
                return children[0]

        grammar = r"""
        ?start: sum
        ?sum: product | sum "+" product -> add | sum "-" product -> sub
        ?product: atom | product "*" atom -> mul | product "/" atom -> div
        ?atom: NUMBER -> number | "-" atom -> neg | "(" sum ")" -> group
        NUMBER: /\d+/
        %ignore " "
        """
        for algorithm in ("earley", "clr", "lalr"):
            parser = Swiftlet(grammar, algorithm=algorithm, keep_all_tokens=False)
            self.assertEqual(self.both(parser, "2 * (3 + 4) - -1 / 4", Calculate()), 14.25)

    def test_v_args_on_a_method(self) -> None:
        class Base(Transformer):
            @v_args(inline=True)
            def start(self, first, *others):
                """Joins."""
                return first + "".join(others)

            @v_args(tree=True)
            def item(self, tree):
                return f"<{tree.get_name()} {tree[0]}>"

        class Calls(Base):
            def start(self, children):
                return "calls " + super().start(*children)

        parser = Swiftlet("start: item+\nitem: LETTER\nLETTER: /[a-z]/")
        self.assertEqual(self.both(parser, "ab", Base()), "<item a><item b>")
        self.assertEqual(self.both(parser, "ab", Calls()), "calls <item a><item b>")
        self.assertEqual(Base.start.__doc__, "Joins.")
        self.assertEqual(Base().start("a", "b"), "ab")

    def test_v_args_errors(self) -> None:
        class TooFew(Transformer):
            @v_args(inline=True)
            def start(self):
                return None

        with self.assertRaises(TypeError):
            Swiftlet('start: "a"').parse("a", transformer=TooFew())
        with self.assertRaisesRegex(ValueError, "not both"):
            v_args(inline=True, tree=True)

    def test_discard_leaves_nodes_out(self) -> None:
        class Clean(Transformer):
            def comment(self, children):
                return Discard

            def SEMICOLON(self, word):
                return Discard

            def start(self, children):
                return children

        parser = Swiftlet('start: (item | comment)+\nitem: INT SEMICOLON\ncomment: "#"\nSEMICOLON: ";"\n%import INT')
        result = self.both(parser, "#1;##2;#", Clean())
        self.assertEqual([tree.get_children() for tree in result], [[1], [2]])
        self.assertEqual(self.both(parser, "##", Clean()), [])
        self.assertEqual(repr(Discard), "Discard")

        class Nothing(Transformer):
            def start(self, children):
                return Discard

        self.assertIsNone(self.both(parser, "1;", Nothing()))

    def test_methods_for_terminals(self) -> None:
        @v_args(inline=True)
        class Terminals(Transformer):
            WORD = "not a method"

            def INT(self, word):
                return -int(word)

            def NAME(self, word):
                return word.upper()

            def PLUS(self, word):
                raise AssertionError("the callback is used")

            def start(self, *children):
                return children

        parser = Swiftlet('start: (INT | NAME | WORD | PLUS)+\nNAME: /[a-z]+/\nWORD: /[A-Z]+/\nPLUS: "+"\n%import INT')
        transformer = Terminals({"PLUS": lambda word: "plus"})
        self.assertEqual(self.both(parser, "12ab+CD3", transformer), (-12, "AB", "plus", "CD", -3))
        # Conversions that were passed in are used, unless they are the default ones.
        self.assertEqual(self.both(parser, "1", Terminals({"INT": float})), (1.0,))
        transformer.token_callback = None
        self.assertEqual(self.both(parser, "1", transformer), (-1,))

    def test_deep_trees_can_be_transformed(self) -> None:
        class Depth(Transformer):
            def start(self, children):
                return 1 + max((c for c in children if isinstance(c, int)), default=0)

        depth = 50_000
        parser = Swiftlet('start: "(" start ")" | "x"', algorithm="lalr")
        text = "(" * depth + "x" + ")" * depth
        self.assertEqual(Depth()(parser.parse(text)), depth + 1)
        self.assertEqual(parser.parse(text, transformer=Depth()), depth + 1)

    def test_visitor_visits_every_node(self) -> None:
        seen = []

        class Names(Visitor):
            def start(self, tree):
                seen.append(tree.get_name())

            def item(self, tree):
                seen.append(tree.get_name())

        Names()(self.parse())
        self.assertEqual(seen, ["start", "item"])

    def test_trees_for_methods_have_their_position(self) -> None:
        class Places(Transformer):
            @v_args(tree=True)
            def pair(self, tree):
                return tree.get_start(), tree.get_end(), tree.get_line(), tree.get_column()

        grammar = 'start: pair+\npair: "(" WORD ")"\nWORD: /\\w+/\n%import WS\n%ignore WS'
        parser = Swiftlet(grammar, keep_all_tokens=False)
        text = "(é)\n ( b )"
        expected = [(0, 3, 0, 0), (5, 10, 1, 1)]
        for result in (
            parser.parse(text, transformer=Places()),
            Places()(parser.parse(text)),
        ):
            # There is no method for `start`, so it stays a tree.
            self.assertEqual(result.get_children(), expected)
            self.assertEqual((result.get_start(), result.get_end()), (0, 10))


if __name__ == "__main__":
    unittest.main()
