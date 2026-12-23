"""Operator precedence example using the Swiftlet Python bindings."""

from swiftlet import Swiftlet


# Later lines bind tighter.
GRAMMAR = r"""
start: expr
?expr: expr "+" expr -> add
    | expr "*" expr -> mul
    | expr "^" expr -> pow
    | INT
%left "+"
%left "*"
%right "^"
%import (WS, INT)
%ignore WS
"""


def main() -> None:
    parser = Swiftlet(GRAMMAR, algorithm="lalr")
    for text in ("1 + 2 * 3", "2 ^ 3 ^ 2"):
        print(text)
        parser.parse(text).pretty_print()


if __name__ == "__main__":
    main()
