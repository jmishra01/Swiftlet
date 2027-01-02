"""Type stubs for the compiled Rust extension, for IDEs and type checkers.

Keep in step with ``src/lib.rs``. The ``Tree`` methods from ``pretty_print`` to
``find_token`` are added in ``__init__.py`` and are listed here too.
"""

from collections.abc import Callable, Iterator, Mapping
from typing import Any, final

from . import Transformer

__version__: str

class ParseError(ValueError):
    """A text that does not match the grammar."""

    position: int
    """The offset in characters, from 0, like ``Token.get_start()``."""
    line: int
    """The line, from 1. ``Token.get_line()`` starts at 0."""
    column: int
    """The column in characters, from 1."""
    unexpected: str | None
    """The word or character that does not fit, or ``None`` at the end of the text."""
    expected: list[str]
    """What could have come next, as the grammar writes it. Empty if the text should have ended."""
    hint: str | None
    """A suggestion for how to fix the text or the grammar, if there is one."""

@final
class Token:
    """A matched terminal token with its source span.

    Offsets are in characters, and ``line`` is zero-based.
    """

    def __new__(cls, word: str, start: int, end: int, line: int, terminal: str) -> Token: ...
    def get_word(self) -> str:
        """Return the matched text."""

    def get_terminal(self) -> str:
        """Return the terminal name from the grammar."""

    def get_start(self) -> int:
        """Return the start offset in the source."""

    def get_end(self) -> int:
        """Return the end offset in the source."""

    def get_line(self) -> int:
        """Return the zero-based source line."""

    def get_column(self) -> int:
        """Return the zero-based column, in characters.

        Raises ``RuntimeError`` if no parser created the token.
        """

    def __len__(self) -> int: ...
    def __eq__(self, other: object) -> bool: ...
    def __hash__(self) -> int: ...

@final
class Tree:
    """A parse-tree node produced by a grammar rule."""

    def __new__(cls, name: str, children: list[Any]) -> Tree: ...
    def get_name(self) -> str:
        """Return the grammar rule name."""

    def get_children(self) -> list[Any]:
        """Return the child ``Tree`` / ``Token`` nodes, or ``None`` for missing parts."""

    def set_children(self, children: list[Any]) -> None:
        """Replace the child nodes."""

    def is_suppressed(self) -> bool:
        """Return ``True`` if the name starts with one underscore."""

    def is_anonymous(self) -> bool:
        """Return ``True`` if the name starts with two underscores."""

    def contains_tree(self, tree_name: str) -> bool:
        """Return ``True`` if this node or a descendant tree has the name."""

    def find_tree(self, tree_name: str) -> Tree | None:
        """Return a copy of the first tree with the name (depth-first)."""

    def find_all_trees(self, tree_name: str) -> list[Tree]:
        """Return copies of all trees with the name (depth-first)."""

    def last_child(self) -> Any:
        """Return the last child node, or ``None`` if there is none."""

    def get_start(self) -> int:
        """Return where the text that the rule matched starts, in characters.

        This includes strings that were left out of the tree. Raises ``RuntimeError`` if the rule
        matched no token. A tree that no parser built starts where the first tree or token in it
        does.
        """

    def get_end(self) -> int:
        """Return where the text that the rule matched ends. See ``get_start``."""

    def get_line(self) -> int:
        """Return the zero-based line where the tree starts. See ``get_start``."""

    def get_column(self) -> int:
        """Return the zero-based column where the tree starts. See ``get_start``."""

    def pretty_print(self, space: str = "") -> None:
        """Print the tree using indentation for child nodes."""

    def iter_subtree(self) -> Iterator[Tree]:
        """Yield this tree and all descendant trees, breadth-first."""

    def find_pred(self, pred: Callable[[Tree], object]) -> Iterator[Tree]:
        """Return the subtree nodes that satisfy ``pred``."""

    def find_data(self, data: str) -> Iterator[Tree]:
        """Return the subtree nodes with the name ``data``."""

    def scan_values(self, pred: Callable[[Token], object]) -> Iterator[Token]:
        """Yield descendant tokens for which ``pred`` is true."""

    def find_token(self, token_type: str) -> Iterator[Token]:
        """Yield descendant tokens of the terminal ``token_type``."""

    def __len__(self) -> int: ...
    def __iter__(self) -> Iterator[Any]: ...
    def __getitem__(self, index: int) -> Any: ...

@final
class Swiftlet:
    """A compiled grammar and parser. Thread-safe.

    Args:
        grammar: EBNF grammar definition.
        start: Start rule name.
        algorithm: ``"earley"`` (any CFG), ``"clr"`` or ``"lalr"``.
        ambiguity: ``"resolve"`` or ``"explicit"``.
        debug: Print internal parse tables.
        max_memory: About how many bytes one parse may use.
        keep_all_tokens: Whether strings written in a rule are part of the tree.
        maybe_placeholders: Whether a ``[...]`` that is missing in the text leaves a
            ``None`` in the tree for each symbol in it.
        imports: The names and texts of the grammars that this one imports from, such as
            ``{"numbers": "..."}`` for ``%import numbers (INT, expr)``.
    """

    def __new__(
        cls,
        grammar: str,
        start: str = "start",
        algorithm: str = "earley",
        ambiguity: str = "resolve",
        debug: bool = False,
        max_memory: int | None = None,
        keep_all_tokens: bool = True,
        maybe_placeholders: bool = False,
        imports: Mapping[str, str] | None = None,
    ) -> Swiftlet: ...
    @staticmethod
    def from_file(
        file: str,
        start: str = "start",
        algorithm: str = "earley",
        ambiguity: str = "resolve",
        debug: bool = False,
        max_memory: int | None = None,
        keep_all_tokens: bool = True,
        maybe_placeholders: bool = False,
    ) -> Swiftlet:
        """Construct a parser from a grammar file path.

        ``%import numbers (INT, expr)`` reads ``numbers.g`` or ``numbers.gmr`` in the
        same folder.
        """

    def parse(self, text: str, transformer: Transformer | None = None) -> Tree | Any:
        """Parse ``text`` and return a ``Tree`` or ``Token``.

        With ``maybe_placeholders``, ``?start: [A]`` returns ``None`` for an empty text.

        With a ``Transformer``, return what it makes of the tree.

        Raise ``ParseError``, a ``ValueError``, if the text does not match the grammar.
        """

    def parse_all_errors(
        self, text: str, max_errors: int = 100
    ) -> tuple[Tree | Any, list[ParseError]]:
        """Parse ``text`` and go on after an error, to find all of them.

        Return the tree and the errors in the order of the text, at most ``max_errors``.
        The grammar lists the tokens that end a part, such as ``%recover ";"``. After an
        error, the parser skips to the next one. The tree has a node ``_error`` with the
        tokens of each part that is wrong. Without ``%recover``, there is at most one error.

        Without errors, the tree is the same as from ``parse``.

        Raise ``ValueError`` for anything that is not an error in the text, such as a parser
        that uses Earley.
        """

def _transform(tree: Tree, transformer: Transformer) -> Any: ...
