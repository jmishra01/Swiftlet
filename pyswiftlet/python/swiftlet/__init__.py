from functools import update_wrapper
from inspect import getattr_static
from typing import Any, Callable, Dict, TypeVar
from abc import ABC
from collections import deque

from ._swiftlet import ParseError, Swiftlet, Token, Tree, __version__, _transform

# ---------------------------------------------------------------------------------------------------------
# ---------------------------
# Tree Class
# ---------------------------
# Add few function in Tree class
# ---------------------------------------------------------------------------------------------------------

def _iter_subtree(self):
    """Yield this tree and all descendant `Tree` nodes in breadth-first order."""
    pending = deque([self])
    while pending:
        item = pending.popleft()
        yield item
        for tree in item.get_children():
            if isinstance(tree, Tree):
                pending.append(tree)

def _find_pred(self, pred: Callable):
    """Return an iterator over subtree nodes that satisfy `pred`."""
    return filter(pred, self.iter_subtree())


def _find_data(self, data: str):
    """Return an iterator over subtree nodes whose name matches `data`."""
    return self.find_pred(lambda x: x.get_name() == data)


def _scan_values(self, pred: Callable):
    """Yield descendant tokens for which `pred` returns `True`."""
    pending = [self]
    while pending:
        node = pending.pop()
        if isinstance(node, Tree):
            pending.extend(reversed(node.get_children()))
        elif pred(node):
            yield node


def _find_token(self, token_type: str):
    """Yield descendant tokens whose terminal matches `token_type`."""
    yield from self.scan_values(lambda t: t.get_terminal() == token_type)


def _pretty_print(self, space: str = ""):
    """Print the tree recursively using indentation for child nodes."""
    if len(self.get_children()) == 1 and not hasattr(self.get_children()[0], "get_children"):
        print(space, self.get_name(), "  ", end="")
        c = self.get_children()[0]
        if isinstance(c, Token):
            print(c.get_word())
        else:
            print(c)
        return

    print(space, self.get_name())
    space += '  '
    for child in self.get_children():
        if isinstance(child, Token):
            print(space, child.get_word())
        else:
            child.pretty_print(space)

Tree.pretty_print = _pretty_print
Tree.iter_subtree = _iter_subtree
Tree.find_pred = _find_pred
Tree.find_data = _find_data
Tree.scan_values = _scan_values
Tree.find_token = _find_token

# ---------------------------------------------------------------------------------------------------------

class ExceptionTreeType(Exception):
    """Raised when a transformer or visitor receives a non-`Tree` value."""
    pass

_T = TypeVar("_T")


class _DiscardType:
    """The type of `Discard`."""

    def __repr__(self) -> str:
        return "Discard"


#: A `Transformer` method returns this to leave its node out of the parent.
Discard = _DiscardType()


class _VArgs:
    """A method with the arguments that `v_args` chose. Calling it directly changes nothing."""

    def __init__(self, function: Any, inline: bool, tree: bool):
        update_wrapper(self, function)
        self.function = function
        self.inline = inline
        self.tree = tree

    def __get__(self, instance: Any, owner: Any = None) -> "_VArgs":
        bind = getattr(type(self.function), "__get__", None)
        # Classes and built-in functions are not bound to the transformer.
        function = self.function if bind is None else bind(self.function, instance, owner)
        return _VArgs(function, self.inline, self.tree)

    def __call__(self, *args: Any, **kwargs: Any) -> Any:
        return self.function(*args, **kwargs)


def v_args(inline: bool = False, tree: bool = False) -> Callable[[_T], _T]:
    """
    Choose what the methods of a `Transformer` are called with.

    Use it on a method, or on a class for all of its methods. A method with its own `v_args`
    keeps it. Without an option, a method gets a list of the children.

    - `inline=True`: each child is an argument, as in `def add(self, left, right)`.
    - `tree=True`: one `Tree`, with the children that were transformed already.

    Methods for terminals always get the text of the token.
    """
    if inline and tree:
        raise ValueError("v_args takes either inline or tree, not both")

    def decorate(target: Any) -> Any:
        if not (isinstance(target, type) and issubclass(target, Transformer)):
            return _VArgs(target, inline, tree)
        for name in dir(target):
            if name.startswith("_") or hasattr(Transformer, name):
                continue
            method = getattr_static(target, name)
            is_method = callable(method) or isinstance(method, classmethod)
            if is_method and not isinstance(method, _VArgs):
                setattr(target, name, _VArgs(method, inline, tree))
        return target

    return decorate


class Transformer(ABC):
    """
    Transform a parse tree by mapping rule names to instance methods.

    Subclasses can implement methods whose names match grammar rule names.
    Each method receives a list of transformed children and should return the
    replacement value for that node, or `Discard` to leave it out. `v_args`
    changes what the methods receive.

    Methods whose names match a terminal, such as `INT`, receive the text of each
    token. A callback for the same terminal is used instead of the method.

    Call the transformer with a tree, or pass it to `Swiftlet.parse`, which is faster.
    """
    def __init__(self, token_callback: Dict[str, Callable] | None = None):
        """Create a transformer with optional token conversion callbacks."""
        self.token_callback: Dict[str, Callable] = {'INT': int, 'DECIMAL': float}
        if token_callback is not None and isinstance(token_callback, dict):
            self.token_callback.update(token_callback)

    def __call__(self, tree: Tree):
        """Return what the methods make of `tree`. The tree itself is not changed."""
        if not isinstance(tree, Tree):
            raise ExceptionTreeType("argument type is not Tree. It's type is {}".format(type(tree)))
        return _transform(tree, self)

class Visitor(ABC):
    """
    Visit each parse-tree node from top to bottom.

    Subclasses can implement methods whose names match grammar rule names.
    When present, those methods are called with the current `Tree` node.
    """
    def __call__(self, tree: Tree):
        """Traverse `tree` and invoke matching visitor methods."""
        if not isinstance(tree, Tree):
            raise ExceptionTreeType("argument type is not Tree. It's type is {}".format(type(tree)))
        self._visit_tree(tree)

    def _visit_tree(self, tree: Tree) -> None:
        """Recursively visit a node and all of its children."""
        if not isinstance(tree, Tree):
            return
        method = getattr(self, tree.get_name(), None)
        if method is not None:
            method(tree)
        for child in tree.get_children():
            self._visit_tree(child)


__all__ = [
    "Discard",
    "Swiftlet",
    "Tree",
    "Token",
    "Transformer",
    "Visitor",
    "ExceptionTreeType",
    "ParseError",
    "__version__",
    "v_args",
]
