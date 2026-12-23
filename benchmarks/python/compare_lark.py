"""Compare Swiftlet with Lark, on the same grammars and the same generated texts.

    pip install swiftlet -r benchmarks/python/requirements.txt
    python benchmarks/python/compare_lark.py

Before anything is timed, the trees of both libraries are checked to be equal.
Prints Markdown tables. See benchmarks/README.md for what is measured.
"""

import argparse
import json
import platform
import random
import statistics
import time

import lark
import swiftlet

# Both libraries read these exact strings. They define their own terminals, because the two
# libraries import common ones in different ways.
ARITHMETIC = r"""
start: expr
expr: expr "+" term -> add
    | expr "-" term -> sub
    | term
term: term "*" INT -> mul
    | term "/" INT -> div
    | INT
INT: /[0-9]+/
WS: /[ \t\r\n]+/
%ignore WS
"""

JSON = r"""
start: value
value: object | array | STRING | NUMBER
    | "true" -> true
    | "false" -> false
    | "null" -> null
object: "{" pair ("," pair)* "}" | "{" "}"
array: "[" value ("," value)* "]" | "[" "]"
pair: STRING ":" value
STRING: /"(?:[^"\\]|\\.)*"/
NUMBER: /-?[0-9]+(?:\.[0-9]+)?(?:[eE][+-]?[0-9]+)?/
WS: /[ \t\r\n]+/
%ignore WS
"""

SQL = r"""
start: query (";" query)*
query: "SELECT" columns "FROM" NAME where?
columns: NAME ("," NAME)*
where: "WHERE" condition
condition: condition "OR" conjunction | conjunction
conjunction: conjunction "AND" comparison | comparison
comparison: NAME OPERATOR literal | "(" condition ")"
literal: NUMBER | STRING
OPERATOR: /<=|>=|!=|=|<|>/
NAME: /[a-z_][a-z0-9_]*/
NUMBER: /[0-9]+(?:\.[0-9]+)?/
STRING: /'[^']*'/
WS: /[ \t\r\n]+/
%ignore WS
"""


def arithmetic_text(rng: random.Random, size: int) -> str:
    parts = [str(rng.randint(1, 9999))]
    length = len(parts[0])
    while length < size:
        part = f" {rng.choice('+-*/')} {rng.randint(1, 9999)}"
        parts.append(part)
        length += len(part)
    return "".join(parts)


def json_text(rng: random.Random, size: int) -> str:
    records = []
    length = 0
    while length < size:
        number = len(records)
        records.append(
            {
                "id": number,
                "name": f"user {rng.randint(1, 9999)}",
                "score": round(rng.uniform(-100, 100), 3),
                "active": rng.random() < 0.5,
                "manager": None,
                "tags": [f"tag{rng.randint(1, 99)}" for _ in range(rng.randint(0, 4))],
                "address": {"city": "Pune", "zip": str(rng.randint(10000, 99999))},
            }
        )
        length += len(json.dumps(records[-1])) + 2
    return json.dumps(records)


def sql_text(rng: random.Random, size: int) -> str:
    names = ["id", "name", "salary", "city", "created_at", "manager_id"]

    def comparison():
        literal = rng.choice([str(rng.randint(1, 9999)), f"'{rng.choice(names)} x'"])
        return f"{rng.choice(names)} {rng.choice(['=', '!=', '<', '>='])} {literal}"

    queries = []
    length = 0
    while length < size:
        columns = ", ".join(rng.sample(names, rng.randint(1, 5)))
        where = f"{comparison()} AND ({comparison()} OR {comparison()})"
        queries.append(f"SELECT {columns} FROM employees WHERE {where}")
        length += len(queries[-1]) + 2
    return "; ".join(queries)


WORKLOADS = {
    "Arithmetic": (ARITHMETIC, arithmetic_text),
    "JSON": (JSON, json_text),
    "SQL": (SQL, sql_text),
}

# Name of the comparison, Swiftlet's algorithm, Lark's options, size of the texts.
MODES = [
    ("LALR", "lalr", {"parser": "lalr"}, [100, 25_000]),
    ("Earley", "earley", {"parser": "earley"}, [100, 4_000]),
    ("Earley, basic lexer in Lark", "earley", {"parser": "earley", "lexer": "basic"}, [100, 4_000]),
]


def swiftlet_shape(tree) -> list:
    """List every node from top to bottom. This is a loop, because the trees can be very deep."""
    shape, pending = [], [tree]
    while pending:
        node = pending.pop()
        if isinstance(node, swiftlet.Token):
            shape.append(node.get_word())
        else:
            children = node.get_children()
            shape.append((node.get_name(), len(children)))
            pending.extend(reversed(children))
    return shape


def lark_shape(tree) -> list:
    """Same as `swiftlet_shape`, for a tree of Lark."""
    shape, pending = [], [tree]
    while pending:
        node = pending.pop()
        if isinstance(node, lark.Token):
            shape.append(str(node))
        else:
            shape.append((str(node.data), len(node.children)))
            pending.extend(reversed(node.children))
    return shape


def measure(function, seconds: float) -> float:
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


def ratio(swiftlet_time: float, lark_time: float) -> str:
    if lark_time >= swiftlet_time:
        return f"{lark_time / swiftlet_time:.1f}x faster"
    return f"{swiftlet_time / lark_time:.1f}x slower"


def main() -> None:
    arguments = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    arguments.add_argument("--seconds", type=float, default=0.7, help="time spent on each number")
    seconds = arguments.parse_args().seconds

    print(
        f"Swiftlet {swiftlet.__version__}, Lark {lark.__version__}, "
        f"{platform.python_implementation()} {platform.python_version()}, "
        f"{platform.system()} {platform.machine()}"
    )
    for title, algorithm, options, sizes in MODES:
        print(f"\n### {title}\n")
        print("| Grammar | Task | Swiftlet (ms) | Lark (ms) | Swiftlet is |")
        print("|---|---|--:|--:|--:|")
        for name, (grammar, generate) in WORKLOADS.items():

            def make_swiftlet():
                return swiftlet.Swiftlet(grammar, algorithm=algorithm)

            def make_lark():
                return lark.Lark(grammar, keep_all_tokens=True, **options)

            ours, theirs = make_swiftlet(), make_lark()
            tasks = [("create the parser", make_swiftlet, make_lark)]
            for size in sizes:
                text = generate(random.Random(size), size)
                if swiftlet_shape(ours.parse(text)) != lark_shape(theirs.parse(text)):
                    raise SystemExit(f"{title}, {name}: the trees differ")
                tasks.append(
                    (
                        f"parse {len(text):,} characters",
                        lambda text=text: ours.parse(text),
                        lambda text=text: theirs.parse(text),
                    )
                )
            for task, run_swiftlet, run_lark in tasks:
                a, b = measure(run_swiftlet, seconds), measure(run_lark, seconds)
                print(f"| {name} | {task} | {a:.3f} | {b:.3f} | {ratio(a, b)} |", flush=True)


if __name__ == "__main__":
    main()
