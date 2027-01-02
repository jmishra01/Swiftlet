import pickle
import tempfile
import unittest
from pathlib import Path

from helpers import ALGORITHMS
from swiftlet import ParseError, Swiftlet, Transformer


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
        with self.assertWarnsRegex(UserWarning, '(?s)CLR conflict: after .*Hint: add `%left "[+]"`'):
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

    def test_parse_errors_name_terminals_and_suggest_a_fix(self) -> None:
        for algorithm in ("earley", "clr", "lalr"):
            parser = Swiftlet('start: "let" NAME\nNAME: /[a-z]+/\n%import WS\n%ignore WS', algorithm=algorithm)
            with self.assertRaisesRegex(ValueError, 'unexpected "1". Expected NAME.'):
                parser.parse("let 1")
            with self.assertRaisesRegex(ValueError, 'Hint: did you mean "let"[?]'):
                parser.parse("lte x")

    def test_parse_errors_have_details(self) -> None:
        grammar = 'start: ("let" NAME)+\nNAME: /[a-zé🙂]+/\n%import WS\n%ignore WS'
        # position, line, column, unexpected, expected, hint
        cases = {
            "let a\nlte b": (6, 2, 1, "lte", ['"let"'], 'did you mean "let"?'),
            "let é🙂 1": (7, 1, 8, "1", ['"let"'], None),
            "let é🙂\nlet 1": (11, 2, 5, "1", ["NAME"], None),
            "let": (3, 1, 4, None, ["NAME"], None),
            "": (0, 1, 1, None, ['"let"'], None),
        }
        for algorithm in ALGORITHMS:
            parser = Swiftlet(grammar, algorithm=algorithm)
            for text, details in cases.items():
                for transformer in (None, Transformer()):
                    with self.subTest(algorithm=algorithm, text=text, transformer=transformer):
                        with self.assertRaises(ParseError) as caught:
                            parser.parse(text, transformer)
                        error = caught.exception
                        self.assertEqual(self.details(error), details)
                        self.assertIn(f"position {error.position} (line {error.line}, column {error.column})", str(error))

    def test_leftover_text_expects_nothing(self) -> None:
        for algorithm in ALGORITHMS:
            with self.assertRaises(ParseError) as caught:
                Swiftlet('start: "a"', algorithm=algorithm).parse("ab")
            self.assertEqual(self.details(caught.exception), (1, 1, 2, "b", [], None))

    def test_parse_error_can_be_pickled(self) -> None:
        with self.assertRaises(ParseError) as caught:
            Swiftlet('start: "a"').parse("b")
        error = caught.exception
        copy = pickle.loads(pickle.dumps(error))
        self.assertIsInstance(copy, ParseError)
        self.assertEqual((str(copy), self.details(copy)), (str(error), self.details(error)))

    def test_only_errors_in_a_text_are_parse_errors(self) -> None:
        self.assertTrue(issubclass(ParseError, ValueError))
        with self.assertRaises(ValueError) as caught:
            Swiftlet("start: (")
        self.assertNotIsInstance(caught.exception, ParseError)
        with self.assertRaises(ValueError) as caught:
            Swiftlet('start: e\ne: e "-" e | "1"', ambiguity="explicit", max_memory=2**20).parse("-".join("1" * 20))
        self.assertNotIsInstance(caught.exception, ParseError)

    def test_all_errors_of_a_text(self) -> None:
        grammar = r"""
        start: assign+
        assign: NAME "=" NUMBER ";"
        NAME: /\w+/
        NUMBER: /[0-9]+/
        %recover ";"
        %import WS
        %ignore WS
        """
        parser = Swiftlet(grammar, algorithm="lalr")
        # Positions count characters, also behind letters that need more than one byte.
        tree, errors = parser.parse_all_errors("é = 1;\nü = ;\nc = 3;\nd 4;")
        self.assertEqual([child.get_name() for child in tree], ["assign", "_error", "assign", "_error"])
        self.assertEqual([(child.get_start(), child.get_end()) for child in tree], [(0, 6), (7, 12), (13, 19), (20, 24)])
        self.assertTrue(all(isinstance(error, ParseError) for error in errors))
        found = [self.details(error) for error in errors]
        self.assertEqual(found, [(11, 2, 5, ";", ["NUMBER"], None), (22, 4, 3, "4", ['"="'], None)])

        self.assertEqual(len(parser.parse_all_errors("a; " * 200)[1]), 100)
        self.assertEqual(len(parser.parse_all_errors("a; " * 200, max_errors=3)[1]), 3)
        with self.assertRaisesRegex(ValueError, "at least 1"):
            parser.parse_all_errors("a", max_errors=0)
        with self.assertRaisesRegex(ValueError, "needs the algorithm CLR or LALR") as caught:
            Swiftlet(grammar).parse_all_errors("a")
        self.assertNotIsInstance(caught.exception, ParseError)

    def details(self, error: ParseError) -> tuple[object, ...]:
        return error.position, error.line, error.column, error.unexpected, error.expected, error.hint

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
