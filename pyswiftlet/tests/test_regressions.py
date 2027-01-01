"""Regression tests for bugs that reached Python through the Rust core."""

import subprocess
import sys
import unittest
from concurrent.futures import ThreadPoolExecutor
from threading import Barrier

from swiftlet import Swiftlet, Token, Tree

from helpers import ALGORITHMS


def words(tree) -> list[str]:
    return [token.get_word() for token in tree.scan_values(lambda _: True)]


class RegressionTests(unittest.TestCase):
    def check(self, grammar: str, accepted: dict[str, list[str]], rejected=()) -> None:
        for algorithm in ALGORITHMS:
            parser = Swiftlet(grammar, algorithm=algorithm)
            for text, expected in accepted.items():
                with self.subTest(algorithm=algorithm, text=text):
                    self.assertEqual(words(parser.parse(text)), expected)
            for text in rejected:
                with self.subTest(algorithm=algorithm, text=text):
                    with self.assertRaises(ValueError):
                        parser.parse(text)

    def test_trailing_input_is_an_error(self) -> None:
        self.check('start: "a" "b"', {"ab": ["a", "b"]}, ["abZZZ"])

    def test_every_regex_alternative_is_anchored(self) -> None:
        self.check('start: "x" A\nA: /a|b/', {"xb": ["x", "b"]}, ["xzzb"])

    def test_rules_can_match_nothing(self) -> None:
        self.check('start: b "c"\nb: "a"?', {"c": ["c"], "ac": ["a", "c"]})

    def test_alias_named_like_a_rule(self) -> None:
        for grammar, text, name in (
            ('start: a\na: b | "x" -> b\nb: "y"', "y", "a"),
        ):
            for algorithm in ALGORITHMS:
                with self.subTest(grammar=grammar, algorithm=algorithm):
                    tree = Swiftlet(grammar, algorithm=algorithm).parse(text)
                    self.assertEqual(tree.get_children()[0].get_name(), name)

    def test_longest_token_wins(self) -> None:
        self.check("start: A | B\nA: /a+/\nB: /[ab]{2}/", {"ab": ["ab"], "aaa": ["aaa"]})

    def test_keywords_do_not_split_longer_names(self) -> None:
        self.check(
            'start: "if" NAME | NAME\nNAME: /[a-z]+/\n%import WS\n%ignore WS',
            {"iffy": ["iffy"], "if y": ["if", "y"]},
        )

    def test_tokens_are_not_skipped_as_ignored_text(self) -> None:
        self.check(
            'start: line ("\\n" line)*\nline: NAME+\nNAME: /[a-z]+/\n%import WS\n%ignore WS',
            {"a b\nc": ["a", "b", "\n", "c"]},
        )

    def test_other_tokens_are_tried(self) -> None:
        self.check(
            'start: X Y | Z "c"\nX: "a"\nY: "bd"\nZ: "ab"',
            {"abd": ["a", "bd"], "abc": ["ab", "c"]},
            ["ab", "abe"],
        )

    def test_rule_priority(self) -> None:
        for grammar, text, name in (
            ('start: x | y\nx: "a"\ny.5: "a"', "a", "y"),
        ):
            for algorithm in ALGORITHMS:
                with self.subTest(grammar=grammar, algorithm=algorithm):
                    tree = Swiftlet(grammar, algorithm=algorithm).parse(text)
                    self.assertEqual(tree.get_children()[0].get_name(), name)

    def test_group_alternatives_stay_separate(self) -> None:
        self.check(
            'start: "x" ["b" | "c" "d"]',
            {"x": ["x"], "xb": ["x", "b"], "xcd": ["x", "c", "d"]},
            ["xbcd"],
        )

    def test_differently_cased_literals_do_not_collide(self) -> None:
        self.check('start: "a" "A"', {"aA": ["a", "A"]}, ["aa", "AA"])

    def test_literals_with_a_leading_underscore_stay_in_the_tree(self) -> None:
        self.check('start: "a" "_" "_b"', {"a__b": ["a", "_", "_b"]})

    def test_ignore_accepts_a_regex(self) -> None:
        self.check('start: "a" "b"\n%ignore /\\t+/', {"a\t\tb": ["a", "b"]})

    def test_inline_whitespace_does_not_match_line_breaks(self) -> None:
        self.check(
            'start: "a" "b"\n%import WS_INLINE\n%ignore WS_INLINE',
            {"a \t b": ["a", "b"]},
            ["a\nb"],
        )

    def test_inline_regex_matches_unicode(self) -> None:
        self.check("start: /.+/", {"aé": ["aé"]})

    def test_token_lines_follow_ignored_newlines(self) -> None:
        for algorithm in ALGORITHMS:
            parser = Swiftlet(
                "start: WORD+\n%import (WS, WORD)\n%ignore WS", algorithm=algorithm
            )
            tokens = parser.parse("a\n\nb").get_children()
            self.assertTrue(all(isinstance(token, Token) for token in tokens))
            self.assertEqual([token.get_line() for token in tokens], [0, 2])

    def test_offsets_count_characters(self) -> None:
        text = "é 古古 b"
        for algorithm in ALGORITHMS:
            with self.subTest(algorithm=algorithm):
                parser = Swiftlet(
                    'start: "é" "古古" "b"\n%import WS\n%ignore WS', algorithm=algorithm
                )
                tree = parser.parse(text)
                for token in tree.get_children():
                    found = text[token.get_start() : token.get_end()]
                    self.assertEqual(found, token.get_word())
                    self.assertEqual(len(token), len(found))
                self.assertEqual((tree.get_start(), tree.get_end()), (0, len(text)))

    def test_empty_children_do_not_hide_the_position_of_a_tree(self) -> None:
        grammar = """
        start: none nested "a" "b" nested none
        nested: none none
        none: |
        """
        for algorithm in ALGORITHMS:
            with self.subTest(algorithm=algorithm):
                tree = Swiftlet(grammar, algorithm=algorithm).parse("ab")
                self.assertEqual((tree.get_start(), tree.get_end()), (0, 2))
                # It only has empty trees.
                nested = tree.get_children()[1]
                for position in (nested.get_start, nested.get_end):
                    with self.assertRaisesRegex(RuntimeError, "has no tokens"):
                        position()

    def test_position_includes_strings_that_were_left_out(self) -> None:
        parser = Swiftlet(
            'start: "(" x ")" y\nx: "-" INT\ny: "!"\n%import INT',
            keep_all_tokens=False,
        )
        tree = parser.parse("(-12)!")
        self.assertEqual((tree.get_start(), tree.get_end()), (0, 6))
        self.assertEqual([(t.get_start(), t.get_end()) for t in tree.find_data("x")], [(1, 4)])
        self.assertEqual(tree.find_tree("y").get_start(), 5)

    def test_a_tree_keeps_its_position_when_it_changes(self) -> None:
        tree = Swiftlet("start: INT+\n%import (INT, WS)\n%ignore WS").parse("1 2")
        tree.set_children([])
        self.assertEqual((tree.get_start(), tree.get_end()), (0, 3))

    def test_position_of_trees_made_by_hand(self) -> None:
        parsed = Swiftlet('start: "(" INT ")"\n%import INT', keep_all_tokens=False).parse("(1)")
        empty = Swiftlet('start: "a"?').parse("")
        token = Token("x", 5, 6, 2, "X")
        # They go by the first and last child that has a position.
        tree = Tree("a", [empty, Tree("b", []), Tree("b", [parsed]), token, empty])
        self.assertEqual((tree.get_start(), tree.get_end()), (0, 6))
        self.assertEqual((tree.get_line(), tree.get_column()), (0, 0))

        tree = Tree("a", [token])
        self.assertEqual((tree.get_start(), tree.get_end(), tree.get_line()), (5, 6, 2))
        for node in (tree, token):
            with self.assertRaisesRegex(RuntimeError, "only tokens from a parser"):
                node.get_column()
        with self.assertRaisesRegex(RuntimeError, "has no tokens"):
            Tree("a", [empty]).get_line()

    def test_lines_and_columns_count_characters(self) -> None:
        parser = Swiftlet("start: word+\nword: WORD\nWORD: /\\S+/\n%import WS\n%ignore WS")
        tree = parser.parse("é😀 a\n\n 😀 b")
        nodes = [node for word in tree for node in (word, word.get_children()[0])]
        places = [(node.get_start(), node.get_line(), node.get_column()) for node in nodes]
        expected = [(0, 0, 0), (3, 0, 3), (7, 2, 1), (9, 2, 3)]
        self.assertEqual(places, [place for place in expected for _ in range(2)])

    def test_bad_grammars_raise_instead_of_ending_the_process(self) -> None:
        for grammar in (
            "start: T\nT: /(/",
            'start: T\nT: "z".."a"',
            'start.-1: "a"',
            "start: FOO",
        ):
            for algorithm in ALGORITHMS:
                with self.subTest(grammar=grammar, algorithm=algorithm):
                    with self.assertRaises(ValueError):
                        Swiftlet(grammar, algorithm=algorithm)

    def test_deep_trees_do_not_crash(self) -> None:
        # In a process of its own, since a failure ends the process.
        code = """
import threading
from swiftlet import Swiftlet, Tree

def run(algorithm):
    depth = 100_000
    parser = Swiftlet('start: "(" start ")" | X\\nX: "x"', algorithm=algorithm)
    tree = parser.parse("(" * depth + "x" + ")" * depth)
    assert (tree.get_start(), tree.get_end()) == (0, 2 * depth + 1)
    empty = Swiftlet('start: y "a" y\\ny: "(" y ")" |', algorithm=algorithm, keep_all_tokens=False)
    tree_with_empty = empty.parse("(" * depth + ")" * depth + "a")
    assert (tree_with_empty.get_start(), tree_with_empty.get_end()) == (0, 2 * depth + 1)
    by_hand = Tree("a", [])
    for _ in range(depth):
        by_hand = Tree("a", [by_hand])
    try:
        by_hand.get_end()
    except RuntimeError:
        pass
    else:
        raise AssertionError("there is no token")
    del tree_with_empty, by_hand
    assert not tree.contains_tree("missing")
    assert len(str(tree)) > depth and len(repr(tree)) > depth
    assert [token.get_start() for token in tree.find_token("X")] == [depth]
    del tree
    done.append(algorithm)

done = []
for algorithm in ("earley", "clr", "lalr"):
    run(algorithm)
    # Threads have a smaller stack.
    thread = threading.Thread(target=run, args=(algorithm,))
    thread.start()
    thread.join()
assert len(done) == 6
"""
        result = subprocess.run([sys.executable, "-c", code], capture_output=True, text=True)
        self.assertEqual(result.returncode, 0, result.stderr)

    def test_threads_can_share_a_parser(self) -> None:
        grammar = 'start: item ("," item)*\nitem: INT | "(" start ")"\n%import (INT)'
        texts = [",".join([str(n), f"({n},{n + 1})"] * 50) for n in range(8)]
        for algorithm in ALGORITHMS:
            with self.subTest(algorithm=algorithm):
                expected = [str(Swiftlet(grammar, algorithm=algorithm).parse(t)) for t in texts]
                # Not used before the threads start, so that they also race to set it up.
                parser = Swiftlet(grammar, algorithm=algorithm)
                barrier = Barrier(len(texts))

                def run(text: str) -> set[str]:
                    barrier.wait(timeout=30)
                    results = set()
                    for _ in range(20):
                        results.add(str(parser.parse(text)))
                        with self.assertRaises(ValueError):
                            parser.parse(text + ",")
                    return results

                with ThreadPoolExecutor(len(texts)) as pool:
                    results = list(pool.map(run, texts))
                self.assertEqual(results, [{tree} for tree in expected])

    def test_parsed_tokens_equal_constructed_ones(self) -> None:
        parsed = Swiftlet('start: "é" B\nB: "b"').parse("éb").get_children()[1]
        same = Token("b", 1, 2, 0, "B")
        self.assertEqual(parsed, same)
        self.assertEqual(hash(parsed), hash(same))
        self.assertEqual((str(parsed), repr(parsed)), (str(same), repr(same)))
        for other in (
            Token("c", 1, 2, 0, "B"),
            Token("b", 0, 2, 0, "B"),
            Token("b", 1, 3, 0, "B"),
            Token("b", 1, 2, 1, "B"),
            Token("b", 1, 2, 0, "C"),
            "b",
            None,
        ):
            with self.subTest(other=other):
                self.assertNotEqual(parsed, other)

    def test_tokens_outlive_their_tree_and_parser(self) -> None:
        for algorithm in ALGORITHMS:
            with self.subTest(algorithm=algorithm):
                parser = Swiftlet("start: WORD\n%import WORD", algorithm=algorithm)
                tree = parser.parse("hello")
                token = tree.get_children()[0]
                del parser, tree
                self.assertEqual((token.get_word(), token.get_terminal()), ("hello", "WORD"))

    def test_iter_subtree_is_breadth_first(self) -> None:
        leaf = Token("x", 0, 1, 0, "X")
        tree = Tree("a", [Tree("b", [Tree("d", [leaf])]), leaf, Tree("c", [])])
        names = [node.get_name() for node in tree.iter_subtree()]
        self.assertEqual(names, ["a", "b", "c", "d"])

    def test_searches_find_the_same_nodes_in_order(self) -> None:
        x, y, z = (Token(word, i, i + 1, 0, "XYX"[i]) for i, word in enumerate("xyz"))
        inner = Tree("b", [y])
        tree = Tree("a", [Tree("c", [x, inner]), z, Tree("b", [])])
        self.assertEqual(list(tree.scan_values(lambda _: True)), [x, y, z])
        self.assertEqual(list(tree.scan_values(pred=lambda t: t.get_word() != "y")), [x, z])
        self.assertEqual(list(tree.find_token("X")), [x, z])
        self.assertEqual([node.get_children() for node in tree.find_data("b")], [[], [y]])
        self.assertEqual(list(tree.find_data("missing")), [])
        self.assertIs(list(tree.find_data("b"))[1], inner)
        self.assertEqual(list(tree.find_pred(lambda node: len(node) == 2)), [tree.get_children()[0]])

        found = tree.find_token("X")
        self.assertIs(iter(found), found)
        self.assertEqual([next(found), next(found), next(found, None)], [x, z, None])

    def test_trees_can_change_during_a_search(self) -> None:
        tree = Tree("a", [Tree("b", [Tree("c", [])])])
        names = []
        for node in tree.iter_subtree():
            names.append(node.get_name())
            if node.get_name() == "b":
                node.set_children([Tree("d", []), Tree("e", [])])
        self.assertEqual(names, ["a", "b", "d", "e"])

    def test_searches_with_other_values_in_the_tree(self) -> None:
        token = Token("x", 0, 1, 0, "X")
        tree = Tree("a", [1, token, None])
        self.assertEqual(list(tree.scan_values(lambda _: True)), [1, token, None])
        self.assertEqual(list(tree.iter_subtree()), [tree])
        found = tree.find_token("X")
        with self.assertRaises(AttributeError):
            next(found)
        # It ends with the error, as a generator does.
        self.assertEqual(list(found), [])

        def fail(_):
            raise KeyError("no")

        found = tree.scan_values(fail)
        with self.assertRaises(KeyError):
            next(found)
        self.assertEqual(list(found), [])

    def test_precedence_directives(self) -> None:
        def grouping(node) -> str:
            if isinstance(node, Token):
                return node.get_word()
            parts = [grouping(child) for child in node.get_children()]
            return parts[0] if len(parts) == 1 else f"({''.join(parts)})"

        grammar = """
        start: e
        e: e "+" e | e "-" e | e "*" e | e "^" e | INT
        %left "+" "-"
        %left "*"
        %right "^"
        %import INT
        """
        for algorithm in ALGORITHMS:
            parser = Swiftlet(grammar, algorithm=algorithm)
            for text, expected in (
                ("1+2*3", "(1+(2*3))"),
                ("8-3-2", "((8-3)-2)"),
                ("2^3^2", "(2^(3^2))"),
            ):
                with self.subTest(algorithm=algorithm, text=text):
                    self.assertEqual(grouping(parser.parse(text)), expected)

    def test_missing_start_rule_raises(self) -> None:
        for algorithm in ALGORITHMS:
            with self.assertRaises(ValueError):
                Swiftlet('start: "a"', start="nope", algorithm=algorithm)


if __name__ == "__main__":
    unittest.main()
