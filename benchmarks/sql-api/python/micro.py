"""Times the steps of a request without HTTP. Prints JSON: query -> step -> microseconds."""

import json
import sys
from pathlib import Path
from time import perf_counter

from fastapi.responses import JSONResponse

from inspector import build_parser, inspect


def time(call) -> float:
    """Return the lowest average time of a call over several rounds, in microseconds."""
    calls = 0
    started = perf_counter()
    while perf_counter() - started < 0.05:
        call()
        calls += 1
    best = float("inf")
    for _ in range(20):
        started = perf_counter()
        for _ in range(calls):
            call()
        best = min(best, (perf_counter() - started) / calls)
    return best * 1e6


def main() -> None:
    parser = build_parser()
    render = JSONResponse(None).render
    results = {}
    for path in sys.argv[1:]:
        sql = Path(path).read_text()
        tree = parser.parse(sql)
        report = inspect(sql, tree)
        results[path] = {
            "parse": time(lambda: parser.parse(sql)),
            "inspect": time(lambda: inspect(sql, tree)),
            "to_json": time(lambda: render(report)),
        }
    print(json.dumps(results))


main()
