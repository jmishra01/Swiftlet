import tempfile
import unittest
from pathlib import Path

from swiftlet import Swiftlet


class ErrorTests(unittest.TestCase):
    def test_grammar_that_lost_its_backslashes_suggests_a_raw_string(self) -> None:
        # Not a raw string, so Swiftlet receives QUOTE: """""
        grammar = """
        start: QUOTE
        QUOTE: "\"\"\""
        """
        with self.assertRaisesRegex(ValueError, "Hint: .*raw string"):
            Swiftlet(grammar)

    def test_raw_string_grammar_keeps_escaped_quotes(self) -> None:
        grammar = r"""
        start: QUOTE
        QUOTE: "\"\"\""
        """
        self.assertIsNotNone(Swiftlet(grammar).parse('"""'))

    def test_other_grammar_errors_have_no_hint(self) -> None:
        with self.assertRaises(ValueError) as caught:
            Swiftlet("start: (")
        self.assertNotIn("Hint:", str(caught.exception))

    def test_clr_returns_conflict_for_ambiguous_grammar(self) -> None:
        grammar = r"""
        start: expr
        expr: expr "+" expr
            | INT
        %import (WS, INT)
        %ignore WS
        """
        with self.assertWarnsRegex(UserWarning, "conflict"):
            parser = Swiftlet(grammar, algorithm="clr")

        self.assertIsNotNone(parser.parse("1 + 2"))
        with self.assertRaisesRegex(ValueError, "conflict"):
            parser.parse("1 + 2 + 3")

    def test_clr_returns_parse_location_for_unknown_start_token(self) -> None:
        grammar = r"""
        start: expr
        expr: INT
        %import (WS, INT)
        %ignore WS
        """
        parser = Swiftlet(grammar, algorithm="clr")

        with self.assertRaisesRegex(ValueError, "Failed to parse at position"):
            parser.parse("abc")

    def test_clr_returns_parse_location_for_incomplete_expression(self) -> None:
        grammar = r"""
        start: expr
        expr: INT "+" INT
        %import (WS, INT)
        %ignore WS
        """
        parser = Swiftlet(grammar, algorithm="clr")

        with self.assertRaisesRegex(ValueError, "Failed to parse at position"):
            parser.parse("42 +")

    def test_from_file_returns_error_for_missing_grammar_file(self) -> None:
        missing_path = Path(tempfile.gettempdir()) / "swiftlet_missing_grammar_file.lark"

        with self.assertRaisesRegex(ValueError, "Failed to read grammar file"):
            Swiftlet.from_file(str(missing_path), algorithm="clr")

    def test_max_memory_stops_a_parse(self) -> None:
        grammar = 'start: e\ne: e "-" e | "1"'
        parser = Swiftlet(grammar, ambiguity="explicit", max_memory=2**24)

        with self.assertRaisesRegex(ValueError, "limit of 16777216 bytes"):
            parser.parse("-".join("1" * 20))
        self.assertEqual(len(parser.parse("1-1-1").get_children()), 2)
