"""Tests for `Transformer` and `Visitor`."""

import contextlib
import io
import unittest

from swiftlet import Swiftlet, Transformer, Tree, Visitor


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

    def test_visitor_visits_every_node(self) -> None:
        seen = []

        class Names(Visitor):
            def start(self, tree):
                seen.append(tree.get_name())

            def item(self, tree):
                seen.append(tree.get_name())

        Names()(self.parse())
        self.assertEqual(seen, ["start", "item"])


if __name__ == "__main__":
    unittest.main()
