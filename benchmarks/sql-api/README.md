# SQL inspector: one REST API in Rust and in Python

A data team lets analysts run their own SQL. Before a query reaches the database, a gateway wants to know what it does:
which tables and columns it reads, how it filters, and whether it is dangerous, such as a `DELETE` without `WHERE`.

This API answers that. It is written twice, with the same grammar ([`sql.grammar`](sql.grammar), parsed with LALR):

| | Rust | Python |
|---|---|---|
| Web framework | axum, tokio | FastAPI, uvicorn with uvloop |
| Parser | `swiftlet` crate | `swiftlet` package |
| Code | [`rust/src`](rust/src) | [`python`](python) |

```bash
curl -s localhost:8001/inspect -H 'Content-Type: application/json' \
  -d '{"query": "DELETE FROM sessions"}'
```

```json
{"statement":"delete","read_only":false,"tables":[{"name":"sessions","alias":null}],"columns":[],"outputs":[],
 "joins":[],"filters":[],"group_by":[],"order_by":[],"limit":null,"offset":null,"ctes":[],"functions":[],
 "parameters":[],"subqueries":0,"warnings":["DELETE without WHERE removes every row"]}
```

A query that does not parse gets status 400 and the error from swiftlet. The grammar covers `SELECT` (joins, `WITH`,
subqueries, `UNION`, `CASE`, window functions), `INSERT`, `UPDATE` and `DELETE`. It is not a full SQL dialect.

## Run it

You need Rust, [uv](https://docs.astral.sh/uv/), maturin and [oha](https://github.com/hatoo/oha). From this folder:

```bash
(cd rust && cargo build --release)
(cd ../../pyswiftlet && maturin build --release -o ../target/wheels)
uv venv --python 3.14 python/.venv
VIRTUAL_ENV=python/.venv uv pip install -r python/requirements.txt ../../target/wheels/swiftlet-*.whl
python3 run.py check
python3 run.py bench
```

To start a single service, on port 8001 or 8002:

```bash
WORKERS=4 rust/target/release/sql-api
cd python && .venv/bin/uvicorn app:app --port 8002 --workers 4
```

## Results

Measured on 1 January 2027 on an Apple M1 Pro (8 cores) with swiftlet 0.10.2 and the changes after it that let threads
share a parser, CPython 3.14 and FastAPI 0.170. Each number is the median of three runs of one second. `run.py bench`
also writes its numbers to `results.json`.

Requests per second:

| Query | 1 worker: Rust | Python | Rust is | 4 workers: Rust | Python | Rust is |
|---|--:|--:|--:|--:|--:|--:|
| No parsing (`/echo`) | 56,145 | 12,154 | 4.6x | 101,273 * | 40,833 | 2.5x * |
| Lookup, 57 bytes | 38,969 | 8,611 | 4.5x | 87,715 * | 30,315 | 2.9x * |
| Order list, 446 bytes | 17,557 | 4,868 | 3.6x | 49,308 | 17,486 | 2.8x |
| Sales report, 2,032 bytes | 6,208 | 2,098 | 3.0x | 19,627 | 7,851 | 2.5x |

\* Probably limited by the load generator, which runs on the same machine. Rust may be faster than this.

Latency of one request at a time, and memory:

| | Rust | Python |
|---|--:|--:|
| Lookup, p50 / p99 | 0.06 / 0.12 ms | 0.15 / 0.27 ms |
| Order list, p50 / p99 | 0.09 / 0.14 ms | 0.25 / 0.44 ms |
| Sales report, p50 / p99 | 0.19 / 0.30 ms | 0.54 / 0.92 ms |
| Memory, 1 / 4 workers | 9 / 13 MB | 72 / 350 MB |

Time without HTTP, in microseconds:

| Query | Service | Parse | Inspect the tree | Write JSON | Total |
|---|---|--:|--:|--:|--:|
| Lookup | Rust | 4.4 | 0.8 | 0.4 | 5.5 |
| | Python | 8.8 | 9.4 | 3.3 | 21.6 |
| Order list | Rust | 29.0 | 3.5 | 1.1 | 33.6 |
| | Python | 51.9 | 41.1 | 7.2 | 100.3 |
| Sales report | Rust | 107.7 | 13.3 | 2.6 | 123.6 |
| | Python | 184.3 | 138.3 | 16.7 | 339.2 |

- Parsing from Python takes 1.7 to 2.0 times as long as from Rust. The parser is the same. The rest is mostly the cost of
  turning the tree into Python objects.
- Reading the tree is where Python loses most: it is 10 to 12 times slower.
- For short queries, most of the time goes to HTTP, not to swiftlet.

## What this showed about swiftlet

- **Threads that shared a `Parser` slowed each other down.** They waited for the caches of the same regexes, and counted
  references to the same names. Each thread now has its own copies, so one shared parser is almost as fast as one parser
  for each thread. `rust/target/release/scaling queries/3_sales_report.sql` measures it, in parses per second for all
  threads together:

  | Threads | One parser, before | One parser, now (four runs) | One for each thread (four runs) |
  |---|--:|--:|--:|
  | 1 | 8,711 | 8,859 to 8,990 | 8,881 to 9,000 |
  | 4 | 14,619 | 26,337 to 27,878 | 26,854 to 29,284 |
  | 6 | 18,573 | 33,452 to 39,236 | 36,638 to 39,897 |

- **Keywords have to be excluded from names.** swiftlet tries a keyword as a `NAME` if the text does not parse
  otherwise, so `DELETE FROM t WHERE` was valid, with `WHERE` as an alias. The lookahead in `NAME` prevents that, but
  parsing the sales report in Rust takes about 70% longer with it.

## What to keep in mind

- The load generator runs on the same machine, and other programs were running too. The two services take turns, so
  that this affects both.
- `run.py check` sends 22 queries to both services and compares the answers, so both do the same work.
- The Python service reads the tree in plain Python. A `Transformer` might be faster; that was not measured.
