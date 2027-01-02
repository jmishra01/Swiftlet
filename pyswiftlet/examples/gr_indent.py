"""Grammar with indented blocks, using the Swiftlet Python bindings."""

from swiftlet import ParseError, Swiftlet


GRAMMAR = r"""
start: _statement+
_statement: assign | if
assign: NAME "=" NUMBER _NL
if: "if" NAME ":" _NL _INDENT _statement+ _DEDENT

NAME: /[a-z]+/
NUMBER: /[0-9]+/
_NL: /(\r?\n[\t ]*)+/

%reserve NAME
%indent _NL _INDENT _DEDENT
%import WS_INLINE
%ignore WS_INLINE
"""

TEXT = """\
if a:
    b = 1

    if c:
        d = 2
e = 3
"""


def main() -> None:
    parser = Swiftlet(GRAMMAR, algorithm="lalr")
    parser.parse(TEXT).pretty_print()
    try:
        parser.parse("if a:\n    b = 1\n  c = 2\n")
    except ParseError as error:
        print(error)


if __name__ == "__main__":
    main()
