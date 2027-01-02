"""Report all syntax errors of a text at once, using the Swiftlet Python bindings."""

from swiftlet import Swiftlet


GRAMMAR = r"""
start: set+
set: NAME "=" NUMBER ";"

NAME: /[a-z]+/
NUMBER: /[0-9]+/
%import WS
%ignore WS
%recover ";"
"""

TEXT = """\
a = 1;
b = ;
c = 3;
d 4;
"""


def main() -> None:
    parser = Swiftlet(GRAMMAR, algorithm="lalr")
    tree, errors = parser.parse_all_errors(TEXT)
    for error in errors:
        print(f"Line {error.line}, column {error.column}: expected {' or '.join(error.expected)}")

    # The parts without a mistake are in the tree as usual.
    for node in tree:
        state = "wrong" if node.get_name() == "_error" else "correct"
        print(f"{state}: {TEXT[node.get_start():node.get_end()]}")


if __name__ == "__main__":
    main()
