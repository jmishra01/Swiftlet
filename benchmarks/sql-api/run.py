"""Checks and measures the two services. Uses only the standard library, and `oha` for the load.

    python3 run.py check    # both services give the same answers
    python3 run.py bench    # requests per second, latency and memory (about 90 seconds)
"""

import http.client
import json
import os
import socket
import statistics
import subprocess
import sys
import tempfile
import time
from contextlib import contextmanager
from pathlib import Path

HERE = Path(__file__).parent.resolve()
QUERIES = sorted((HERE / "queries").glob("*.sql"))
PORTS = {"Rust": 8001, "Python": 8002}
ROUNDS = 3
SECONDS = 1


def command(language: str, workers: int) -> list[str]:
    if language == "Rust":
        return [str(HERE / "rust/target/release/sql-api")]
    return [
        str(HERE / "python/.venv/bin/uvicorn"), "app:app", "--port", str(PORTS["Python"]),
        "--workers", str(workers), "--log-level", "warning", "--no-access-log",
    ]


@contextmanager
def services(workers: int):
    """Run both services, and stop them at the end."""
    for port in PORTS.values():
        with socket.socket() as probe:
            if probe.connect_ex(("127.0.0.1", port)) == 0:
                sys.exit(f"port {port} is in use")
    running = {}
    try:
        for language, port in PORTS.items():
            env = os.environ | {"PORT": str(port), "WORKERS": str(workers)}
            running[language] = subprocess.Popen(command(language, workers), env=env, cwd=HERE / "python")
        for language, port in PORTS.items():
            wait_until_ready(port, running[language])
        yield running
    finally:
        for process in running.values():
            process.terminate()
        for process in running.values():
            process.wait()


def wait_until_ready(port: int, process: subprocess.Popen) -> None:
    for _ in range(200):
        if process.poll() is not None:
            sys.exit(f"the service on port {port} stopped")
        try:
            connection = http.client.HTTPConnection("127.0.0.1", port, timeout=1)
            connection.request("GET", "/health")
            if connection.getresponse().status == 200:
                return
        except OSError:
            time.sleep(0.05)
    sys.exit(f"the service on port {port} did not start")


def post(language: str, sql: str) -> tuple[int, dict]:
    connection = http.client.HTTPConnection("127.0.0.1", PORTS[language], timeout=10)
    connection.request("POST", "/inspect", json.dumps({"query": sql}), {"Content-Type": "application/json"})
    response = connection.getresponse()
    return response.status, json.loads(response.read())


# (query, status, some of the fields that the report must have)
CASES = [
    ("select 1", 200, {"statement": "select", "outputs": ["1"], "tables": [], "columns": []}),
    ("SELECT order_id, inner_name FROM ordering", 200, {"columns": ["order_id", "inner_name"]}),
    ("SELECT * FROM a, b x CROSS JOIN c", 200, {
        "tables": [{"name": "a", "alias": None}, {"name": "b", "alias": "x"}, {"name": "c", "alias": None}],
        "joins": [{"kind": "cross", "source": "c", "on": None}],
        "warnings": ["SELECT * returns every column"],
    }),
    ("SELECT a FROM t WHERE city = 'Zürich 🚲' AND x NOT BETWEEN 1 AND 2 AND y IS NOT NULL", 200, {
        "filters": [
            {"left": "city", "operator": "=", "right": "'Zürich 🚲'"},
            {"left": "x", "operator": "NOT BETWEEN", "right": "1 AND 2"},
            {"left": "y", "operator": "IS NOT NULL", "right": None},
        ],
    }),
    ("SELECT a FROM t WHERE b LIKE '%x' -- comment", 200, {"warnings": ["LIKE with a leading % cannot use an index"]}),
    ("SELECT a FROM t UNION ALL SELECT b FROM u ORDER BY a LIMIT 5", 200, {"limit": "5", "subqueries": 0}),
    ("INSERT INTO t (a) SELECT b FROM u", 200, {"statement": "insert", "read_only": False, "subqueries": 0}),
    ("UPDATE t SET a = 1", 200, {"warnings": ["UPDATE without WHERE changes every row"]}),
    ("SELECT x FROM (SELECT a AS x FROM t) AS d WHERE x > :low", 200, {"subqueries": 1, "parameters": [":low"]}),
    ("SELECT " + "(" * 20_000 + "a" + ")" * 20_000, 200, {"columns": ["a"]}),
    ("SELECT a FROM", 400, {}),
    ("DELETE FROM t WHERE", 400, {}),
    ("DROP TABLE users", 400, {}),
    ("SELECT a FROM t WHERE b = 'open", 400, {}),
    ("", 400, {}),
    ("SELECT '" + "a" * 65_536 + "'", 400, {}),
]

# What the reports of the query files must contain.
EXPECTED = {
    "1_lookup": {"outputs": ["id", "email", "full_name"], "parameters": ["$1"],
                 "filters": [{"left": "id", "operator": "=", "right": "$1"}]},
    "2_order_list": {"limit": "50", "offset": "100", "functions": ["SUM"],
                     "order_by": [{"expression": "total", "direction": "desc"},
                                  {"expression": "o.created_at", "direction": "asc"}]},
    "3_sales_report": {"ctes": ["paid_orders", "category_revenue", "refunds"], "subqueries": 2,
                       "functions": ["SUM", "COALESCE", "COUNT", "RANK"],
                       "parameters": [":start_date", ":end_date"]},
    "4_unsafe_delete": {"read_only": False, "warnings": ["DELETE without WHERE removes every row"]},
    "5_update": {"tables": [{"name": "products", "alias": "p"}]},
    "6_insert": {"tables": [{"name": "audit.events", "alias": None}],
                 "columns": ["user_id", "action", "payload"]},
}


def check() -> None:
    cases = CASES + [(path.read_text(), 200, EXPECTED[path.stem]) for path in QUERIES]
    failures = 0
    with services(workers=1):
        for sql, status, expected in cases:
            rust, python = post("Rust", sql), post("Python", sql)
            problems = []
            if rust != python:
                problems.append(f"the answers differ\n  Rust:   {rust}\n  Python: {python}")
            if rust[0] != status:
                problems.append(f"status {rust[0]} instead of {status}: {rust[1]}")
            for field, value in expected.items():
                if rust[1].get(field) != value:
                    problems.append(f"{field} is {rust[1].get(field)}, not {value}")
            if problems:
                failures += 1
                print(f"FAILED {sql[:70]!r}", *problems, sep="\n  ")
    print(f"{len(cases) - failures} of {len(cases)} cases passed")
    sys.exit(failures > 0)


def load(language: str, route: str, body: Path, connections: int) -> dict:
    url = f"http://127.0.0.1:{PORTS[language]}{route}"
    output = subprocess.run(
        ["oha", "--no-tui", "-j", "-z", f"{SECONDS}s", "-c", str(connections), "-m", "POST",
         "-T", "application/json", "-D", str(body), url],
        check=True, capture_output=True, text=True,
    ).stdout
    result = json.loads(output)
    if set(result["statusCodeDistribution"]) != {"200"}:
        sys.exit(f"{language} {route} failed: {result['statusCodeDistribution']}")
    # Requests that the end of the run cut off are listed as errors. Any other error is real.
    if set(result["errorDistribution"]) - {"aborted due to deadline"}:
        sys.exit(f"{language} {route} failed: {result['errorDistribution']}")
    return {
        "rps": result["statusCodeDistribution"]["200"] / result["summary"]["total"],
        "p50": result["latencyPercentiles"]["p50"] * 1000,
        "p99": result["latencyPercentiles"]["p99"] * 1000,
    }


def memory_mb(process: subprocess.Popen) -> float:
    """Return the resident memory of a service and its worker processes."""
    lines = subprocess.run(["ps", "-axo", "pid=,ppid=,rss="], capture_output=True, text=True).stdout
    rows = [tuple(map(int, line.split())) for line in lines.splitlines()]
    family = {process.pid}
    for _ in range(3):
        family |= {pid for pid, parent, _ in rows if parent in family}
    return sum(rss for pid, _, rss in rows if pid in family) / 1024


def bench() -> None:
    results = {"load_average_before": os.getloadavg()[0], "rounds": ROUNDS, "seconds": SECONDS, "http": []}
    with tempfile.TemporaryDirectory() as folder:
        bodies = {}
        for path in QUERIES[:3]:
            bodies[path.stem] = Path(folder) / f"{path.stem}.json"
            bodies[path.stem].write_text(json.dumps({"query": path.read_text()}))
        targets = [("/echo", "1_lookup")] + [("/inspect", name) for name in bodies]

        for workers, connections in [(1, 1), (1, 16), (4, 32)]:
            print(f"\n{workers} worker(s), {connections} connection(s)")
            print(f"{'request':<26}{'service':<8}{'req/s':>9}{'min-max':>17}{'p50 ms':>9}{'p99 ms':>9}")
            with services(workers) as running:
                runs = {}
                for language in PORTS:  # Warm up.
                    load(language, "/inspect", bodies["2_order_list"], connections)
                # Take turns, so that other programs on the machine disturb both services alike.
                for _ in range(ROUNDS):
                    for route, name in targets:
                        for language in PORTS:
                            runs.setdefault((route, name, language), []).append(
                                load(language, route, bodies[name], connections)
                            )
                for (route, name, language), rounds in runs.items():
                    median = {key: statistics.median(run[key] for run in rounds) for key in rounds[0]}
                    low, high = (pick(run["rps"] for run in rounds) for pick in (min, max))
                    print(f"{route + ' ' + name:<26}{language:<8}{median['rps']:>9,.0f}"
                          f"{f'{low:,.0f}-{high:,.0f}':>17}{median['p50']:>9.3f}{median['p99']:>9.3f}")
                    results["http"].append({
                        "workers": workers, "connections": connections, "route": route, "query": name,
                        "service": language, "rps_min": low, "rps_max": high, **median,
                    })
                memory = {language: memory_mb(process) for language, process in running.items()}
                print("memory:", ", ".join(f"{language} {mb:.0f} MB" for language, mb in memory.items()))
                results.setdefault("memory_mb", {})[workers] = memory

    print("\nWithout HTTP, microseconds per call")
    print(f"{'query':<20}{'service':<8}{'parse':>8}{'inspect':>9}{'to_json':>9}{'total':>8}")
    programs = {
        "Rust": [str(HERE / "rust/target/release/micro")],
        "Python": [str(HERE / "python/.venv/bin/python"), str(HERE / "python/micro.py")],
    }
    results["steps_us"] = {}
    for language, program in programs.items():
        output = subprocess.run(program + [str(path) for path in QUERIES[:3]], check=True, capture_output=True, text=True)
        for path, steps in json.loads(output.stdout).items():
            query = Path(path).stem
            results["steps_us"].setdefault(query, {})[language] = steps
            print(f"{query:<20}{language:<8}{steps['parse']:>8.1f}{steps['inspect']:>9.1f}"
                  f"{steps['to_json']:>9.1f}{sum(steps.values()):>8.1f}")
    (HERE / "results.json").write_text(json.dumps(results, indent=2) + "\n")


if __name__ == "__main__":
    actions = {"check": check, "bench": bench}
    if len(sys.argv) != 2 or sys.argv[1] not in actions:
        sys.exit(__doc__)
    actions[sys.argv[1]]()
