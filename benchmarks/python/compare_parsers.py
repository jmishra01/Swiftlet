"""Compare Swiftlet with other Python parsing libraries.

    pip install ./pyswiftlet -r benchmarks/python/requirements-parsers.txt
    python benchmarks/python/compare_parsers.py

ANTLR4 also needs Java and its tool jar, https://www.antlr.org/download/antlr-4.13.2-complete.jar.
Set ANTLR_JAR to the path of the jar.

Every library does the same work: text in, Python value out. JSON must equal what `json.loads`
returns, and arithmetic must equal the value computed by the text generator. Each result is checked
before anything is timed. Libraries that are not installed, or that fail, are reported and skipped.
"""

import argparse
import atexit
import functools
import importlib
import json
import operator
import os
import platform
import random
import shutil
import statistics
import subprocess
import sys
import tempfile
import time
from importlib.metadata import version
from types import SimpleNamespace

from compare_lark import arithmetic_text, json_text

OPS = {"+": operator.add, "-": operator.sub, "*": operator.mul, "/": operator.truediv}


def number(text):
    return float(text) if "." in text or "e" in text or "E" in text else int(text)


def unquote(text):
    return text[1:-1]


def fold(items):
    """Apply `[value, operator, value, ...]` from left to right."""
    result = items[0]
    for i in range(1, len(items), 2):
        result = OPS[items[i]](result, items[i + 1])
    return result


def arithmetic_value(text):
    """The expected value, without any parsing library: `*` and `/` bind tighter."""
    parts = text.split()
    terms, signs = [int(parts[0])], []
    for op, word in zip(parts[1::2], parts[2::2]):
        if op in "*/":
            terms[-1] = OPS[op](terms[-1], int(word))
        else:
            signs.append(op)
            terms.append(int(word))
    result = terms[0]
    for op, term in zip(signs, terms[1:]):
        result = OPS[op](result, term)
    return result


STRING_RE = r'"(?:[^"\\]|\\.)*"'
NUMBER_RE = r"-?[0-9]+(?:\.[0-9]+)?(?:[eE][+-]?[0-9]+)?"


# ---------------------------------------------------------------------------- Swiftlet and Lark

LR_JSON = r"""
start: value
?value: object | array | string | number
    | "true" -> true
    | "false" -> false
    | "null" -> null
object: "{" pair ("," pair)* "}" | "{" "}"
array: "[" value ("," value)* "]" | "[" "]"
pair: string ":" value
string: STRING
number: NUMBER
STRING: /"(?:[^"\\]|\\.)*"/
NUMBER: /-?[0-9]+(?:\.[0-9]+)?(?:[eE][+-]?[0-9]+)?/
WS: /[ \t\r\n]+/
%ignore WS
"""

LR_ARITHMETIC = r"""
start: expr
?expr: expr "+" term -> add
    | expr "-" term -> sub
    | term
?term: term "*" atom -> mul
    | term "/" atom -> div
    | atom
atom: INT
INT: /[0-9]+/
WS: /[ \t\r\n]+/
%ignore WS
"""


def rule_methods():
    """The actions of Swiftlet and Lark. Both get the children of a rule as a list."""
    return {
        "start": lambda self, c: c[0],
        "string": lambda self, c: c[0],
        "number": lambda self, c: c[0],
        "atom": lambda self, c: c[0],
        "true": lambda self, c: True,
        "false": lambda self, c: False,
        "null": lambda self, c: None,
        "object": lambda self, c: dict(c),
        "array": lambda self, c: c,
        "pair": lambda self, c: (c[0], c[1]),
        "add": lambda self, c: c[0] + c[1],
        "sub": lambda self, c: c[0] - c[1],
        "mul": lambda self, c: c[0] * c[1],
        "div": lambda self, c: c[0] / c[1],
    }


def swiftlet_parser(grammar, algorithm):
    import swiftlet

    actions = type("Actions", (swiftlet.Transformer,), rule_methods())(
        token_callback={"STRING": unquote, "NUMBER": number, "INT": int}
    )
    parser = swiftlet.Swiftlet(grammar, algorithm=algorithm, keep_all_tokens=False)
    return lambda text: parser.parse(text, transformer=actions)


def lark_parser(grammar, algorithm, cython=False):
    import lark

    value = (lambda t: t.value) if cython else str
    methods = rule_methods()
    methods["string"] = lambda self, c: value(c[0])[1:-1]
    methods["number"] = lambda self, c: number(value(c[0]))
    methods["atom"] = lambda self, c: int(value(c[0]))
    # The tree of a long sum is deep, so the Earley tree needs the transformer that does not recurse.
    base = lark.Transformer if algorithm == "lalr" else lark.visitors.Transformer_NonRecursive
    actions = type("Actions", (base,), methods)()

    options = {}
    if cython:
        import lark_cython

        options["_plugins"] = lark_cython.plugins
    if algorithm == "lalr":
        # The transformer runs during parsing, so no tree is built.
        parser = lark.Lark(grammar, parser="lalr", transformer=actions, **options)
        return parser.parse
    parser = lark.Lark(grammar, parser="earley")
    return lambda text: actions.transform(parser.parse(text))


# ---------------------------------------------------------------------------- PLY, SLY, rply


def ply_lexer(name):
    """Build a lexer from the `t_` names of the caller. PLY's check of those names looks at the
    whole file, which has two lexers, so it is turned off."""
    import ply.lex

    caller = sys._getframe(1)
    with tempfile.TemporaryDirectory() as directory:
        return ply.lex.lex(module=SimpleNamespace(__module__=__name__, **caller.f_locals), optimize=True,
                           lextab=f"lextab_{name}_{time.monotonic_ns()}", outputdir=directory)


def ply_json():
    import ply.lex
    import ply.yacc

    tokens = ("STRING", "NUMBER", "TRUE", "FALSE", "NULL")
    literals = "{}[]:,"
    t_ignore = " \t\r\n"

    def t_STRING(t):
        r'"(?:[^"\\]|\\.)*"'
        t.value = t.value[1:-1]
        return t

    def t_NUMBER(t):
        r"-?[0-9]+(?:\.[0-9]+)?(?:[eE][+-]?[0-9]+)?"
        t.value = number(t.value)
        return t

    def t_TRUE(t):
        r"true"
        t.value = True
        return t

    def t_FALSE(t):
        r"false"
        t.value = False
        return t

    def t_NULL(t):
        r"null"
        t.value = None
        return t

    def t_error(t):
        raise SyntaxError(t.value[:20])

    def p_value(p):
        """value : STRING
                 | NUMBER
                 | TRUE
                 | FALSE
                 | NULL
                 | object
                 | array"""
        p[0] = p[1]

    def p_object(p):
        """object : '{' '}'
                  | '{' pairs '}'"""
        p[0] = dict(p[2]) if len(p) == 4 else {}

    def p_array(p):
        """array : '[' ']'
                 | '[' values ']'"""
        p[0] = p[2] if len(p) == 4 else []

    def p_pairs(p):
        """pairs : pair
                 | pairs ',' pair"""
        if len(p) == 2:
            p[0] = [p[1]]
        else:
            p[1].append(p[3])
            p[0] = p[1]

    def p_values(p):
        """values : value
                  | values ',' value"""
        if len(p) == 2:
            p[0] = [p[1]]
        else:
            p[1].append(p[3])
            p[0] = p[1]

    def p_pair(p):
        """pair : STRING ':' value"""
        p[0] = (p[1], p[3])

    def p_error(p):
        raise SyntaxError(repr(p))

    lexer = ply_lexer("json")
    parser = ply.yacc.yacc(start="value", write_tables=False, debug=False,
                           errorlog=ply.yacc.NullLogger())
    return lambda text: parser.parse(text, lexer=lexer.clone())


def ply_arithmetic():
    import ply.lex
    import ply.yacc

    tokens = ("INT",)
    literals = "+-*/"
    t_ignore = " \t\r\n"

    def t_INT(t):
        r"[0-9]+"
        t.value = int(t.value)
        return t

    def t_error(t):
        raise SyntaxError(t.value[:20])

    def p_expr(p):
        """expr : expr '+' term
                | expr '-' term
                | term"""
        p[0] = p[1] if len(p) == 2 else OPS[p[2]](p[1], p[3])

    def p_term(p):
        """term : term '*' INT
                | term '/' INT
                | INT"""
        p[0] = p[1] if len(p) == 2 else OPS[p[2]](p[1], p[3])

    def p_error(p):
        raise SyntaxError(repr(p))

    lexer = ply_lexer("arithmetic")
    parser = ply.yacc.yacc(start="expr", write_tables=False, debug=False,
                           errorlog=ply.yacc.NullLogger())
    return lambda text: parser.parse(text, lexer=lexer.clone())


def sly_json():
    from sly import Lexer, Parser

    class JsonLexer(Lexer):
        tokens = {STRING, NUMBER, TRUE, FALSE, NULL}  # noqa: F821
        literals = {"{", "}", "[", "]", ":", ","}
        ignore = " \t\r\n"
        STRING = r'"(?:[^"\\]|\\.)*"'
        NUMBER = r"-?[0-9]+(?:\.[0-9]+)?(?:[eE][+-]?[0-9]+)?"
        TRUE = "true"
        FALSE = "false"
        NULL = "null"

    class JsonParser(Parser):
        tokens = JsonLexer.tokens
        start = "value"

        @_("STRING")  # noqa: F821
        def value(self, p):
            return p[0][1:-1]

        @_("NUMBER")  # noqa: F821
        def value(self, p):  # noqa: F811
            return number(p[0])

        @_("TRUE")  # noqa: F821
        def value(self, p):  # noqa: F811
            return True

        @_("FALSE")  # noqa: F821
        def value(self, p):  # noqa: F811
            return False

        @_("NULL")  # noqa: F821
        def value(self, p):  # noqa: F811
            return None

        @_("object", "array")  # noqa: F821
        def value(self, p):  # noqa: F811
            return p[0]

        @_('"{" "}"')  # noqa: F821
        def object(self, p):
            return {}

        @_('"{" pairs "}"')  # noqa: F821
        def object(self, p):  # noqa: F811
            return dict(p[1])

        @_('"[" "]"')  # noqa: F821
        def array(self, p):
            return []

        @_('"[" values "]"')  # noqa: F821
        def array(self, p):  # noqa: F811
            return p[1]

        @_("pair")  # noqa: F821
        def pairs(self, p):
            return [p[0]]

        @_('pairs "," pair')  # noqa: F821
        def pairs(self, p):  # noqa: F811
            p[0].append(p[2])
            return p[0]

        @_("value")  # noqa: F821
        def values(self, p):
            return [p[0]]

        @_('values "," value')  # noqa: F821
        def values(self, p):  # noqa: F811
            p[0].append(p[2])
            return p[0]

        @_('STRING ":" value')  # noqa: F821
        def pair(self, p):
            return (p[0][1:-1], p[2])

    lexer, parser = JsonLexer(), JsonParser()
    return lambda text: parser.parse(lexer.tokenize(text))


def sly_arithmetic():
    from sly import Lexer, Parser

    class ArithmeticLexer(Lexer):
        tokens = {INT}  # noqa: F821
        literals = {"+", "-", "*", "/"}
        ignore = " \t\r\n"
        INT = r"[0-9]+"

    class ArithmeticParser(Parser):
        tokens = ArithmeticLexer.tokens
        start = "expr"

        @_('expr "+" term', 'expr "-" term')  # noqa: F821
        def expr(self, p):
            return OPS[p[1]](p[0], p[2])

        @_("term")  # noqa: F821
        def expr(self, p):  # noqa: F811
            return p[0]

        @_('term "*" INT', 'term "/" INT')  # noqa: F821
        def term(self, p):
            return OPS[p[1]](p[0], int(p[2]))

        @_("INT")  # noqa: F821
        def term(self, p):  # noqa: F811
            return int(p[0])

    lexer, parser = ArithmeticLexer(), ArithmeticParser()
    return lambda text: parser.parse(lexer.tokenize(text))


def rply_json():
    from rply import LexerGenerator, ParserGenerator

    lg = LexerGenerator()
    tokens = [("STRING", STRING_RE), ("NUMBER", NUMBER_RE), ("TRUE", "true"), ("FALSE", "false"),
              ("NULL", "null"), ("{", r"\{"), ("}", r"\}"), ("[", r"\["), ("]", r"\]"),
              (":", ":"), (",", ",")]
    for name, pattern in tokens:
        lg.add(name, pattern)
    lg.ignore(r"[ \t\r\n]+")
    pg = ParserGenerator([name for name, _ in tokens])

    @pg.production("value : STRING")
    def string(p):
        return p[0].value[1:-1]

    @pg.production("value : NUMBER")
    def num(p):
        return number(p[0].value)

    @pg.production("value : TRUE")
    def true(p):
        return True

    @pg.production("value : FALSE")
    def false(p):
        return False

    @pg.production("value : NULL")
    def null(p):
        return None

    @pg.production("value : object")
    @pg.production("value : array")
    def compound(p):
        return p[0]

    @pg.production("object : { }")
    def empty_object(p):
        return {}

    @pg.production("object : { pairs }")
    def obj(p):
        return dict(p[1])

    @pg.production("array : [ ]")
    def empty_array(p):
        return []

    @pg.production("array : [ values ]")
    def array(p):
        return p[1]

    @pg.production("pairs : pair")
    @pg.production("values : value")
    def first(p):
        return [p[0]]

    @pg.production("pairs : pairs , pair")
    @pg.production("values : values , value")
    def rest(p):
        p[0].append(p[2])
        return p[0]

    @pg.production("pair : STRING : value")
    def pair(p):
        return (p[0].value[1:-1], p[2])

    lexer, parser = lg.build(), pg.build()
    return lambda text: parser.parse(lexer.lex(text))


def rply_arithmetic():
    from rply import LexerGenerator, ParserGenerator

    lg = LexerGenerator()
    tokens = [("INT", r"[0-9]+"), ("+", r"\+"), ("-", "-"), ("*", r"\*"), ("/", "/")]
    for name, pattern in tokens:
        lg.add(name, pattern)
    lg.ignore(r"[ \t\r\n]+")
    pg = ParserGenerator([name for name, _ in tokens])

    @pg.production("expr : expr + term")
    @pg.production("expr : expr - term")
    def expr(p):
        return OPS[p[1].value](p[0], p[2])

    @pg.production("expr : term")
    def single(p):
        return p[0]

    @pg.production("term : term * INT")
    @pg.production("term : term / INT")
    def term(p):
        return OPS[p[1].value](p[0], int(p[2].value))

    @pg.production("term : INT")
    def integer(p):
        return int(p[0].value)

    lexer, parser = lg.build(), pg.build()
    return lambda text: parser.parse(lexer.lex(text))


# ---------------------------------------------------------------------------- pyparsing


def pyparsing_json():
    import pyparsing as pp

    value = pp.Forward()
    string = pp.Regex(STRING_RE).set_parse_action(lambda t: t[0][1:-1])
    num = pp.Regex(NUMBER_RE).set_parse_action(lambda t: number(t[0]))
    true = pp.Literal("true").set_parse_action(pp.replace_with(True))
    false = pp.Literal("false").set_parse_action(pp.replace_with(False))
    null = pp.Literal("null").set_parse_action(pp.replace_with(None))
    lb, rb, lk, rk, colon = map(pp.Suppress, "{}[]:")
    pair = (string + colon + value).set_parse_action(lambda t: [(t[0], t[1])])
    obj = lb + pp.Optional(pp.DelimitedList(pair)) + rb
    obj.set_parse_action(lambda t: [dict(t.as_list())])
    array = lk + pp.Optional(pp.DelimitedList(value)) + rk
    array.set_parse_action(lambda t: [t.as_list()])
    value <<= string | num | obj | array | true | false | null
    return lambda text: value.parse_string(text, parse_all=True)[0]


def pyparsing_arithmetic():
    import pyparsing as pp

    integer = pp.Regex(r"[0-9]+").set_parse_action(lambda t: int(t[0]))
    term = integer + pp.ZeroOrMore(pp.one_of("* /") + integer)
    term.set_parse_action(lambda t: fold(t))
    expr = term + pp.ZeroOrMore(pp.one_of("+ -") + term)
    expr.set_parse_action(lambda t: fold(t))
    return lambda text: expr.parse_string(text, parse_all=True)[0]


# ---------------------------------------------------------------------------- parsy, funcparserlib


def parsy_json():
    from parsy import forward_declaration, regex, string

    space = regex(r"[ \t\r\n]*")

    def lexeme(parser):
        return parser << space

    lb, rb, lk, rk, colon, comma = (lexeme(string(c)) for c in "{}[]:,")
    value = forward_declaration()
    quoted = lexeme(regex(STRING_RE)).map(unquote)
    num = lexeme(regex(NUMBER_RE)).map(number)
    true = lexeme(string("true")).result(True)
    false = lexeme(string("false")).result(False)
    null = lexeme(string("null")).result(None)
    pair = (quoted << colon).bind(lambda key: value.map(lambda item: (key, item)))
    obj = (lb >> pair.sep_by(comma) << rb).map(dict)
    array = lk >> value.sep_by(comma) << rk
    value.become(quoted | num | obj | array | true | false | null)
    return (space >> value).parse


def parsy_arithmetic():
    from parsy import regex, seq

    space = regex(r"[ \t\r\n]*")
    integer = regex(r"[0-9]+").map(int) << space

    def chain(item, ops):
        rest = seq(regex(ops) << space, item).many()
        return seq(item, rest).combine(
            lambda first, pairs: fold([first, *(x for pair in pairs for x in pair)])
        )

    return (space >> chain(chain(integer, r"[*/]"), r"[+-]")).parse


def funcparserlib_json():
    from funcparserlib.lexer import TokenSpec, make_tokenizer
    from funcparserlib.parser import finished, forward_decl, many, maybe, tok

    tokenize = make_tokenizer(
        [
            TokenSpec("space", r"[ \t\r\n]+"),
            TokenSpec("string", STRING_RE),
            TokenSpec("number", NUMBER_RE),
            TokenSpec("name", r"true|false|null"),
            TokenSpec("op", r"[{}\[\]:,]"),
        ]
    )

    def op(c):
        return -tok("op", c)

    def items(first_and_rest):
        if first_and_rest is None:
            return []
        first, rest = first_and_rest
        return [first, *rest]

    value = forward_decl()
    string = tok("string") >> unquote
    pair = string + op(":") + value >> tuple
    obj = op("{") + maybe(pair + many(op(",") + pair)) + op("}") >> (lambda x: dict(items(x)))
    array = op("[") + maybe(value + many(op(",") + value)) + op("]") >> items
    value.define(
        string
        | (tok("number") >> number)
        | obj
        | array
        | (tok("name", "true") >> (lambda _: True))
        | (tok("name", "false") >> (lambda _: False))
        | (tok("name", "null") >> (lambda _: None))
    )
    document = value + -finished
    return lambda text: document.parse([t for t in tokenize(text) if t.type != "space"])


def funcparserlib_arithmetic():
    from funcparserlib.lexer import TokenSpec, make_tokenizer
    from funcparserlib.parser import finished, many, tok

    tokenize = make_tokenizer(
        [
            TokenSpec("space", r"[ \t\r\n]+"),
            TokenSpec("int", r"[0-9]+"),
            TokenSpec("op", r"[-+*/]"),
        ]
    )

    def chain(item, ops):
        sign = tok("op", ops[0]) | tok("op", ops[1])
        return item + many(sign + item) >> (
            lambda x: fold([x[0], *(y for pair in x[1] for y in pair)])
        )

    integer = tok("int") >> int
    document = chain(chain(integer, "*/"), "+-") + -finished
    return lambda text: document.parse([t for t in tokenize(text) if t.type != "space"])


# ---------------------------------------------------------------------------- PEG libraries


def parsimonious_json():
    from parsimonious import Grammar, NodeVisitor

    grammar = Grammar(r"""
        start    = ws value
        value    = (string / number / object / array / true / false / null) ws
        object   = "{" ws (pair (comma pair)*)? "}"
        array    = "[" ws (value (comma value)*)? "]"
        pair     = string ws ":" ws value
        comma    = "," ws
        string   = ~'"(?:[^"\\\\]|\\\\.)*"'
        number   = ~"-?[0-9]+(?:[.][0-9]+)?(?:[eE][+-]?[0-9]+)?"
        true     = "true"
        false    = "false"
        null     = "null"
        ws       = ~"[ \t\r\n]*"
    """)

    def items(optional):
        if not isinstance(optional, list):
            return []
        first, rest = optional[0]
        more = [pair[1] for pair in rest] if isinstance(rest, list) else []
        return [first, *more]

    class Visitor(NodeVisitor):
        def visit_start(self, node, c):
            return c[1]

        def visit_value(self, node, c):
            return c[0][0]

        def visit_object(self, node, c):
            return dict(items(c[2]))

        def visit_array(self, node, c):
            return items(c[2])

        def visit_pair(self, node, c):
            return (c[0], c[4])

        def visit_string(self, node, c):
            return node.text[1:-1]

        def visit_number(self, node, c):
            return number(node.text)

        def visit_true(self, node, c):
            return True

        def visit_false(self, node, c):
            return False

        def visit_null(self, node, c):
            return None

        def generic_visit(self, node, c):
            return c or node

    visitor = Visitor()
    return lambda text: visitor.visit(grammar.parse(text))


def parsimonious_arithmetic():
    from parsimonious import Grammar, NodeVisitor

    grammar = Grammar(r"""
        start   = ws expr
        expr    = term (addop term)*
        term    = integer (mulop integer)*
        addop   = ~"[+-]" ws
        mulop   = ~"[*/]" ws
        integer = ~"[0-9]+" ws
        ws      = ~"[ \t\r\n]*"
    """)

    class Visitor(NodeVisitor):
        def visit_start(self, node, c):
            return c[1]

        def visit_expr(self, node, c):
            first, rest = c
            pairs = rest if isinstance(rest, list) else []
            return fold([first, *(x for pair in pairs for x in pair)])

        visit_term = visit_expr

        def visit_addop(self, node, c):
            return node.text[0]

        visit_mulop = visit_addop

        def visit_integer(self, node, c):
            return int(node.text)

        def generic_visit(self, node, c):
            return c or node

    visitor = Visitor()
    return lambda text: visitor.visit(grammar.parse(text))


def pe_json():
    import pe
    from pe.actions import Constant, Pack

    parser = pe.compile(
        r"""
        Start  <- Spacing Value !.
        Value  <- Object / Array / String / Number / True / False / Null
        Object <- "{" Spacing (Pair ("," Spacing Pair)*)? "}" Spacing
        Pair   <- String ":" Spacing Value
        Array  <- "[" Spacing (Value ("," Spacing Value)*)? "]" Spacing
        String <- ["] ~( ("\\" . / ![\\"] .)* ) ["] Spacing
        Number <- ~( "-"? [0-9]+ ("." [0-9]+)? ([eE] [-+]? [0-9]+)? ) Spacing
        True   <- "true" Spacing
        False  <- "false" Spacing
        Null   <- "null" Spacing
        Spacing <- [ \t\r\n]*
        """,
        actions={
            "Object": lambda *pairs: dict(pairs),
            "Pair": lambda key, item: (key, item),
            "Array": Pack(list),
            "Number": number,
            "True": Constant(True),
            "False": Constant(False),
            "Null": Constant(None),
        },
        flags=pe.OPTIMIZE,
    )
    return lambda text: parser.match(text, flags=pe.STRICT | pe.MEMOIZE).value()


def pe_arithmetic():
    import pe

    parser = pe.compile(
        r"""
        Start   <- Spacing Expr !.
        Expr    <- Term (AddOp Term)*
        Term    <- Integer (MulOp Integer)*
        AddOp   <- ~[-+] Spacing
        MulOp   <- ~[*/] Spacing
        Integer <- ~([0-9]+) Spacing
        Spacing <- [ \t\r\n]*
        """,
        actions={
            "Expr": lambda *items: fold(items),
            "Term": lambda *items: fold(items),
            "Integer": int,
        },
        flags=pe.OPTIMIZE,
    )
    return lambda text: parser.match(text, flags=pe.STRICT | pe.MEMOIZE).value()


def arpeggio_json():
    from arpeggio import (EOF, Optional, ParserPython, PTNodeVisitor, RegExMatch, ZeroOrMore,
                          visit_parse_tree)

    def string():
        return RegExMatch(STRING_RE)

    def num():
        return RegExMatch(NUMBER_RE)

    def true():
        return "true"

    def false():
        return "false"

    def null():
        return "null"

    def value():
        return [string, num, obj, array, true, false, null]

    def pair():
        return string, ":", value

    def obj():
        return "{", Optional(pair, ZeroOrMore(",", pair)), "}"

    def array():
        return "[", Optional(value, ZeroOrMore(",", value)), "]"

    def document():
        return value, EOF

    class Visitor(PTNodeVisitor):
        def visit_string(self, node, c):
            return node.value[1:-1]

        def visit_num(self, node, c):
            return number(node.value)

        def visit_true(self, node, c):
            return True

        def visit_false(self, node, c):
            return False

        def visit_null(self, node, c):
            # Arpeggio drops children that are `None`, so a marker stands in for it.
            return NULL

        def visit_value(self, node, c):
            return c[0]

        def visit_pair(self, node, c):
            return (c[0], None if c[1] is NULL else c[1])

        def visit_obj(self, node, c):
            return dict(list(c))

        def visit_array(self, node, c):
            return [None if x is NULL else x for x in c]

        def visit_document(self, node, c):
            return c[0]

    NULL = object()
    parser = ParserPython(document)
    visitor = Visitor()
    return lambda text: visit_parse_tree(parser.parse(text), visitor)


def arpeggio_arithmetic():
    from arpeggio import (EOF, ParserPython, PTNodeVisitor, RegExMatch, ZeroOrMore,
                          visit_parse_tree)

    def integer():
        return RegExMatch(r"[0-9]+")

    def addop():
        return RegExMatch(r"[+-]")

    def mulop():
        return RegExMatch(r"[*/]")

    def term():
        return integer, ZeroOrMore(mulop, integer)

    def expr():
        return term, ZeroOrMore(addop, term)

    def document():
        return expr, EOF

    class Visitor(PTNodeVisitor):
        def visit_integer(self, node, c):
            return int(node.value)

        def visit_addop(self, node, c):
            return node.value

        visit_mulop = visit_addop

        def visit_term(self, node, c):
            return fold(c)

        visit_expr = visit_term

        def visit_document(self, node, c):
            return c[0]

    parser = ParserPython(document)
    visitor = Visitor()
    return lambda text: visit_parse_tree(parser.parse(text), visitor)


def textx_json():
    from textx import metamodel_from_str

    model = metamodel_from_str(r"""
        Document: value=Value;
        Value: Obj | Arr | Str | Num | TrueLit | FalseLit | NullLit;
        Obj: '{' pairs*=Pair[','] '}';
        Arr: '[' values*=Value[','] ']';
        Pair: key=Str ':' value=Value;
        Str: /"(?:[^"\\]|\\.)*"/;
        Num: /-?[0-9]+(?:\.[0-9]+)?(?:[eE][+-]?[0-9]+)?/;
        TrueLit: 'true';
        FalseLit: 'false';
        NullLit: 'null';
    """)

    def convert(node):
        if isinstance(node, str):
            if node[0] == '"':
                return node[1:-1]
            if node == "true":
                return True
            if node == "false":
                return False
            if node == "null":
                return None
            return number(node)
        if type(node).__name__ == "Obj":
            return {pair.key[1:-1]: convert(pair.value) for pair in node.pairs}
        return [convert(item) for item in node.values]

    return lambda text: convert(model.model_from_str(text).value)


def textx_arithmetic():
    from textx import metamodel_from_str

    model = metamodel_from_str(r"""
        Expr: items=Term (items=AddOp items=Term)*;
        Term: items=INT (items=MulOp items=INT)*;
        AddOp: '+' | '-';
        MulOp: '*' | '/';
    """)

    def convert(node):
        return fold([x if isinstance(x, (int, str)) else convert(x) for x in node.items])

    return lambda text: convert(model.model_from_str(text))


def tatsu_json():
    import tatsu

    model = tatsu.compile(r"""
        @@grammar::Json
        start  = value $ ;
        value  = string | number | object | array | true | false | null ;
        object = '{' @:','.{pair} '}' ;
        array  = '[' @:','.{value} ']' ;
        pair   = string ':' value ;
        string = /"(?:[^"\\]|\\.)*"/ ;
        number = /-?[0-9]+(?:\.[0-9]+)?(?:[eE][+-]?[0-9]+)?/ ;
        true   = 'true' ;
        false  = 'false' ;
        null   = 'null' ;
    """)

    class Actions:
        def start(self, ast):
            return ast

        def string(self, ast):
            return ast[1:-1]

        def number(self, ast):
            return number(ast)

        def true(self, ast):
            return True

        def false(self, ast):
            return False

        def null(self, ast):
            return None

        def object(self, ast):
            return dict(ast)

        def array(self, ast):
            return list(ast)

        def pair(self, ast):
            return (ast[0], ast[2])

    actions = Actions()
    return lambda text: model.parse(text, semantics=actions)


def tatsu_arithmetic():
    import tatsu

    model = tatsu.compile(r"""
        @@grammar::Arithmetic
        start  = expr $ ;
        expr   = term {addop term} ;
        term   = number {mulop number} ;
        addop  = '+' | '-' ;
        mulop  = '*' | '/' ;
        number = /[0-9]+/ ;
    """)

    def chain(ast):
        first, rest = ast
        return fold([first, *(x for pair in rest for x in pair)])

    class Actions:
        def number(self, ast):
            return int(ast)

        def expr(self, ast):
            return chain(ast)

        def term(self, ast):
            return chain(ast)

    actions = Actions()
    return lambda text: model.parse(text, semantics=actions)


# ---------------------------------------------------------------------------- ANTLR4

ANTLR_JSON = r"""
grammar AntlrJson;
document: value EOF;
value: obj | arr | STRING | NUMBER | 'true' | 'false' | 'null';
obj: '{' (pair (',' pair)*)? '}';
arr: '[' (value (',' value)*)? ']';
pair: STRING ':' value;
STRING: '"' (~["\\] | '\\' .)* '"';
NUMBER: '-'? [0-9]+ ('.' [0-9]+)? ([eE] [+\-]? [0-9]+)?;
WS: [ \t\r\n]+ -> skip;
"""

# Repetition and not left recursion, so the tree of a long sum stays flat.
ANTLR_ARITHMETIC = r"""
grammar AntlrArithmetic;
document: expr EOF;
expr: term (ADDOP term)*;
term: INT (MULOP INT)*;
ADDOP: [+\-];
MULOP: [*/];
INT: [0-9]+;
WS: [ \t\r\n]+ -> skip;
"""


@functools.cache
def antlr_generate(grammar):
    """Run the ANTLR tool, which is a build step, and import the Python code that it writes."""
    jar = os.environ.get("ANTLR_JAR")
    if not jar:
        raise RuntimeError("set ANTLR_JAR to the path of the ANTLR tool jar")
    name = grammar.split("grammar ", 1)[1].split(";", 1)[0]
    directory = tempfile.mkdtemp(prefix="antlr-")
    atexit.register(shutil.rmtree, directory, ignore_errors=True)
    with open(os.path.join(directory, f"{name}.g4"), "w") as file:
        file.write(grammar)
    subprocess.run(
        ["java", "-jar", os.path.abspath(jar), "-Dlanguage=Python3", "-visitor", "-no-listener",
         f"{name}.g4"],
        cwd=directory, check=True,
    )
    sys.path.append(directory)
    return tuple(
        getattr(importlib.import_module(f"{name}{kind}"), f"{name}{kind}")
        for kind in ("Lexer", "Parser", "Visitor")
    )


def antlr_parser(lexer_class, parser_class, visitor):
    from antlr4 import CommonTokenStream, InputStream
    from antlr4.error.ErrorStrategy import BailErrorStrategy

    def parse(text):
        parser = parser_class(CommonTokenStream(lexer_class(InputStream(text))))
        parser._errHandler = BailErrorStrategy()
        return visitor.visit(parser.document())

    return parse


def antlr_json():
    from antlr4 import TerminalNode

    lexer_class, parser_class, base = antlr_generate(ANTLR_JSON)

    class Visitor(base):
        def visitDocument(self, ctx):
            return self.visit(ctx.value())

        def visitValue(self, ctx):
            child = ctx.getChild(0)
            if not isinstance(child, TerminalNode):
                return self.visit(child)
            text = child.symbol.text
            if text[0] == '"':
                return text[1:-1]
            if text == "true":
                return True
            if text == "false":
                return False
            if text == "null":
                return None
            return number(text)

        def visitObj(self, ctx):
            return dict(self.visit(pair) for pair in ctx.pair())

        def visitArr(self, ctx):
            return [self.visit(item) for item in ctx.value()]

        def visitPair(self, ctx):
            return (ctx.STRING().symbol.text[1:-1], self.visit(ctx.value()))

    return antlr_parser(lexer_class, parser_class, Visitor())


def antlr_arithmetic():
    from antlr4 import TerminalNode

    lexer_class, parser_class, base = antlr_generate(ANTLR_ARITHMETIC)

    class Visitor(base):
        def visitDocument(self, ctx):
            return self.visit(ctx.expr())

        def visitExpr(self, ctx):
            return fold([
                child.symbol.text if isinstance(child, TerminalNode) else self.visit(child)
                for child in ctx.children
            ])

        def visitTerm(self, ctx):
            words = [child.symbol.text for child in ctx.children]
            words[::2] = map(int, words[::2])
            return fold(words)

    return antlr_parser(lexer_class, parser_class, Visitor())


# ---------------------------------------------------------------------------- tree-sitter


def tree_sitter_json():
    import tree_sitter
    import tree_sitter_json as grammar

    parser = tree_sitter.Parser(tree_sitter.Language(grammar.language()))

    def convert(node):
        kind = node.type
        if kind == "object":
            return {
                convert(pair.child_by_field_name("key")): convert(pair.child_by_field_name("value"))
                for pair in node.named_children
            }
        if kind == "array":
            return [convert(child) for child in node.named_children]
        if kind == "string":
            return node.text[1:-1].decode()
        if kind == "number":
            return number(node.text.decode())
        return {"true": True, "false": False, "null": None}[kind]

    def parse(text):
        root = parser.parse(text.encode()).root_node
        if root.has_error:
            raise SyntaxError("tree-sitter error")
        return convert(root.named_children[0])

    return parse


# ---------------------------------------------------------------------------- the benchmark

# Label, distribution on PyPI, factory for JSON, factory for arithmetic (None if not supported).
LIBRARIES = [
    ("Swiftlet LALR", "swiftlet",
     lambda: swiftlet_parser(LR_JSON, "lalr"), lambda: swiftlet_parser(LR_ARITHMETIC, "lalr")),
    ("Swiftlet Earley", "swiftlet",
     lambda: swiftlet_parser(LR_JSON, "earley"), lambda: swiftlet_parser(LR_ARITHMETIC, "earley")),
    ("Lark LALR", "lark",
     lambda: lark_parser(LR_JSON, "lalr"), lambda: lark_parser(LR_ARITHMETIC, "lalr")),
    ("Lark LALR + lark-cython", "lark-cython",
     lambda: lark_parser(LR_JSON, "lalr", True), lambda: lark_parser(LR_ARITHMETIC, "lalr", True)),
    ("Lark Earley", "lark",
     lambda: lark_parser(LR_JSON, "earley"), lambda: lark_parser(LR_ARITHMETIC, "earley")),
    ("pe", "pe", pe_json, pe_arithmetic),
    ("PLY", "ply", ply_json, ply_arithmetic),
    ("SLY", "sly", sly_json, sly_arithmetic),
    ("rply", "rply", rply_json, rply_arithmetic),
    ("funcparserlib", "funcparserlib", funcparserlib_json, funcparserlib_arithmetic),
    ("parsy", "parsy", parsy_json, parsy_arithmetic),
    ("pyparsing", "pyparsing", pyparsing_json, pyparsing_arithmetic),
    ("parsimonious", "parsimonious", parsimonious_json, parsimonious_arithmetic),
    ("Arpeggio", "arpeggio", arpeggio_json, arpeggio_arithmetic),
    ("textX", "textX", textx_json, textx_arithmetic),
    ("TatSu", "tatsu", tatsu_json, tatsu_arithmetic),
    ("ANTLR4", "antlr4-python3-runtime", antlr_json, antlr_arithmetic),
    ("tree-sitter (C, JSON only)", "tree-sitter", tree_sitter_json, None),
    ("json.loads (C, JSON only)", None, lambda: json.loads, None),
]


def measure(function, seconds):
    """Return the median time of a call, in milliseconds. The garbage collector stays on."""
    function()
    start = time.perf_counter()
    function()
    calls = max(1, int(0.01 / max(time.perf_counter() - start, 1e-9)))
    samples = []
    end = time.perf_counter() + seconds
    while len(samples) < 5 or time.perf_counter() < end:
        start = time.perf_counter()
        for _ in range(calls):
            function()
        samples.append((time.perf_counter() - start) / calls)
    return 1000 * statistics.median(samples)


def main():
    arguments = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    arguments.add_argument("--seconds", type=float, default=0.3, help="time spent on each number")
    arguments.add_argument("--rounds", type=int, default=3, help="keep the lowest of this many runs")
    arguments.add_argument("--json", help="also write the numbers to this file")
    options = arguments.parse_args()

    workloads = {}
    for name, generate, expected in (
        ("JSON", json_text, json.loads),
        ("Arithmetic", arithmetic_text, arithmetic_value),
    ):
        texts = [generate(random.Random(size), size) for size in (100, 25_000)]
        workloads[name] = [(text, expected(text)) for text in texts]

    parsers, factories, failures = {}, {}, []
    for label, _, make_json, make_arithmetic in LIBRARIES:
        for workload, make in (("JSON", make_json), ("Arithmetic", make_arithmetic)):
            if make is None:
                continue
            try:
                parse = make()
                for text, expected in workloads[workload]:
                    if parse(text) != expected:
                        raise ValueError("wrong result")
            except Exception as error:
                failures.append(f"{label}, {workload}: {type(error).__name__}: {str(error)[:300]}")
                continue
            parsers[label, workload] = parse
            factories[label, workload] = make

    results = {}
    for round_number in range(options.rounds):
        for (label, workload), parse in parsers.items():
            times = [
                measure(lambda text=text: parse(text), options.seconds)
                for text, _ in workloads[workload]
            ]
            # ANTLR writes its parser ahead of time, so there is nothing to time here.
            create = 0.0 if label == "ANTLR4" else measure(
                factories[label, workload], options.seconds / 3
            )
            times.append(create)
            old = results.get((label, workload), times)
            results[label, workload] = [min(a, b) for a, b in zip(old, times)]
        print(f"round {round_number + 1} of {options.rounds} done", flush=True)

    versions = {label: version(dist) if dist else "stdlib" for label, dist, _, _ in LIBRARIES
                if any(key[0] == label for key in results)}
    print(f"\n{platform.python_implementation()} {platform.python_version()}, "
          f"{platform.system()} {platform.machine()}")
    for workload, texts in workloads.items():
        small, large = (len(text) for text, _ in texts)
        print(f"\n### {workload}\n")
        print(f"| Library | Version | {small:,} chars (ms) | {large:,} chars (ms) | "
              "Swiftlet LALR is, on the large text | Create parser (ms) |")
        print("|---|---|--:|--:|--:|--:|")
        base = results["Swiftlet LALR", workload][1]
        rows = sorted((v[1], label, v) for (label, w), v in results.items() if w == workload)
        for _, label, (a, b, create) in rows:
            factor = f"{b / base:.1f}x faster" if b >= base else f"{base / b:.1f}x slower"
            if label == "Swiftlet LALR":
                factor = "-"
            made = "-" if label.startswith(("json.loads", "ANTLR4")) else f"{create:.3f}"
            print(f"| {label} | {versions[label]} | {a:.4f} | {b:.3f} | {factor} | {made} |")

    print("\nFailures:", *failures, sep="\n  ") if failures else print("\nNo failures.")
    if options.json:
        with open(options.json, "w") as file:
            json.dump([{"library": label, "workload": w, "small_ms": v[0], "large_ms": v[1],
                        "create_ms": v[2]} for (label, w), v in results.items()], file, indent=1)


if __name__ == "__main__":
    main()
