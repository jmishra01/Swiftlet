"""Uses the rules of one grammar in two others.

``arithmetic.lark`` describes calculations. ``settings.lark`` imports them from that file, and so does a
grammar in a string.
"""

from pathlib import Path

from swiftlet import Swiftlet, Transformer, v_args

FOLDER = Path(__file__).parent

PRINT = r"""
start: "print" sum
%import arithmetic (sum)
%import WS
%ignore WS
"""


@v_args(inline=True)
class Calculate(Transformer):
    """Calculates imported rules. Names after ``->`` are the same as in ``arithmetic.lark``."""

    def number(self, text):
        return float(text)

    def add(self, left, right):
        return left + right

    def sub(self, left, right):
        return left - right

    def mul(self, left, right):
        return left * right

    def setting(self, name, value):
        return name, value

    def start(self, *children):
        return children


def main() -> None:
    # A grammar in a file finds the other one in its own folder.
    settings = Swiftlet.from_file(
        str(FOLDER / "settings.lark"), algorithm="lalr", keep_all_tokens=False
    )
    text = "width = 2 * (3 + 4); height = 12 - 1.5;"
    for name, value in settings.parse(text, transformer=Calculate()):
        print(f"{name} = {value:g}")

    # A grammar in a string gets the others by name.
    arithmetic = (FOLDER / "arithmetic.lark").read_text(encoding="utf-8")
    printer = Swiftlet(
        PRINT,
        algorithm="lalr",
        keep_all_tokens=False,
        imports={"arithmetic": arithmetic},
    )
    (value,) = printer.parse("print 1 + 2 * 3", transformer=Calculate())
    print(f"{value:g}")


if __name__ == "__main__":
    main()
