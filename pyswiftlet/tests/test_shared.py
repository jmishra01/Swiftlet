"""Runs the cases in ``tests/grammar``, which the Rust crate and the npm package run as well."""

import json
import unittest
import warnings
from pathlib import Path
from typing import Any

from helpers import ALGORITHMS
from swiftlet import ParseError, Swiftlet, Token, Tree

FOLDER = Path(__file__).parents[2] / "tests" / "grammar"
OPTIONS = ("start", "ambiguity", "keep_all_tokens", "maybe_placeholders")


class SharedTests(unittest.TestCase):
    def test_shared_cases(self) -> None:
        files = sorted(FOLDER.glob("*.json"))
        self.assertTrue(files, "no cases found")
        for file in files:
            for case in json.loads(file.read_text(encoding="utf-8")):
                for algorithm in case.get("algorithms", ALGORITHMS):
                    with self.subTest(file=file.name, case=case["name"], algorithm=algorithm):
                        self.run_case(case, algorithm)

    def run_case(self, case: dict[str, Any], algorithm: str) -> None:
        grammar = case["grammar"]
        if isinstance(grammar, list):
            grammar = "\n".join(grammar)
        options = {key: case[key] for key in OPTIONS if key in case}
        if "imports" in case:
            options["imports"] = {
                name: text if isinstance(text, str) else "\n".join(text)
                for name, text in case["imports"].items()
            }

        if "grammar_error" in case:
            with self.assertRaises(ValueError) as caught:
                Swiftlet(grammar, algorithm=algorithm, **options)
            self.assertIn(case["grammar_error"], str(caught.exception))
            return

        with warnings.catch_warnings(record=True) as caught_warnings:
            warnings.simplefilter("always")
            parser = Swiftlet(grammar, algorithm=algorithm, **options)
        conflicts = [str(warning.message) for warning in caught_warnings]
        if algorithm in case.get("conflicts", ()):
            self.assertEqual(len(conflicts), 1)
            self.assertIn("conflict", conflicts[0])
            return
        self.assertEqual(conflicts, [])

        for text in case["texts"]:
            with self.subTest(text=text["text"]):
                self.check_text(parser, text)

    def check_text(self, parser: Swiftlet, case: dict[str, Any]) -> None:
        text = case["text"]
        if "errors" in case:
            tree, errors = parser.parse_all_errors(text)
            self.assertEqual(self.to_json(tree, text), case["tree"])
            if "positions" in case:
                self.assertEqual(self.positions(tree, text), case["positions"])
            self.assertEqual(len(errors), len(case["errors"]), errors)
            for found, expected in zip(errors, case["errors"]):
                self.check_error(found, expected)
            return
        if "tree" in case:
            tree = parser.parse(text)
            self.assertEqual(self.to_json(tree, text), case["tree"])
            if "positions" in case:
                self.assertEqual(self.positions(tree, text), case["positions"])
            return
        with self.assertRaises(ParseError) as caught:
            parser.parse(text)
        self.check_error(caught.exception, case["error"])

    def check_error(self, raised: ParseError, error: dict[str, Any]) -> None:
        message, _, hint = str(raised).partition("\nHint: ")
        problem = error.get("problem")
        if problem is None:
            problem = f"unexpected {error['unexpected']}. Expected {error['expected']}"
        place = f"(line {error['line']}, column {error['column']})"
        self.assertIn(f"{place}: {problem}.\n", message)
        self.assertEqual(hint, error.get("hint", ""))
        self.assertEqual((raised.line, raised.column), (error["line"], error["column"]))
        self.assertEqual(raised.hint, error.get("hint"))

    def positions(self, node: Tree | Token | None, text: str) -> list[Any]:
        if node is None or isinstance(node, Token):
            return []
        try:
            matched = text[node.get_start() : node.get_end()]
            found = [node.get_name(), matched, node.get_line() + 1, node.get_column() + 1]
        except RuntimeError:
            found = [node.get_name(), None]
        return [found, *(tree for child in node for tree in self.positions(child, text))]

    def to_json(self, node: Tree | Token | None, text: str) -> Any:
        if node is None:
            return None
        if isinstance(node, Tree):
            return [node.get_name(), *(self.to_json(child, text) for child in node)]
        start = node.get_start()
        self.assertEqual(text[start : node.get_end()], node.get_word())
        self.assertEqual(text.count("\n", 0, start), node.get_line())
        self.assertEqual(start - (text.rfind("\n", 0, start) + 1), node.get_column())
        return {node.get_terminal(): node.get_word()}


if __name__ == "__main__":
    unittest.main()
