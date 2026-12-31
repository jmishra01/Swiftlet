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

Measured on 31 December 2026 on an Apple M1 Pro (8 cores) with swiftlet 0.10.2 (branch `faster-lexing`), CPython 3.14
and FastAPI 0.170. Each number is the median of three runs of one second. `run.py bench` also writes its numbers to
`results.json`.

These tables are from before threads could share a parser well (see [below](#what-this-showed-about-swiftlet)), when the
Rust service had one parser for each thread. It now shares one. Later runs, on a busier machine, gave 16,527 and 17,574
requests per second for the sales report with 4 workers.

Requests per second:

| Query | 1 worker: Rust | Python | Rust is | 4 workers: Rust | Python | Rust is |
|---|--:|--:|--:|--:|--:|--:|
| No parsing (`/echo`) | 44,462 | 11,116 | 4.0x | 61,925 * | 36,690 | 1.7x * |
| Lookup, 57 bytes | 34,469 | 8,117 | 4.2x | 58,975 * | 28,287 | 2.1x * |
| Order list, 446 bytes | 16,779 | 4,636 | 3.6x | 45,957 | 16,979 | 2.7x |
| Sales report, 2,032 bytes | 6,355 | 2,130 | 3.0x | 19,113 | 7,752 | 2.5x |

\* Probably limited by the load generator, which runs on the same machine. Rust may be faster than this.

Latency of one request at a time, and memory:

| | Rust | Python |
|---|--:|--:|
| Lookup, p50 / p99 | 0.07 / 0.10 ms | 0.16 / 0.25 ms |
| Order list, p50 / p99 | 0.10 / 0.14 ms | 0.26 / 0.36 ms |
| Sales report, p50 / p99 | 0.19 / 0.27 ms | 0.54 / 0.66 ms |
| Memory, 1 / 4 workers | 8 / 16 MB | 72 / 352 MB |

Time without HTTP, in microseconds:

| Query | Service | Parse | Inspect the tree | Write JSON | Total |
|---|---|--:|--:|--:|--:|
| Lookup | Rust | 4.3 | 0.7 | 0.4 | 5.4 |
| | Python | 9.0 | 9.3 | 3.3 | 21.6 |
| Order list | Rust | 29.1 | 3.5 | 1.1 | 33.7 |
| | Python | 52.8 | 41.7 | 7.4 | 101.9 |
| Sales report | Rust | 108.0 | 13.2 | 2.5 | 123.8 |
| | Python | 192.3 | 138.7 | 16.7 | 347.7 |

- Parsing from Python takes about 1.8 times as long as from Rust. The parser is the same. The rest is mostly the cost of
  turning the tree into Python objects.
- Reading the tree is where Python loses most: it is about 10 times slower.
- For short queries, most of the time goes to HTTP, not to swiftlet.

## What this showed about swiftlet

- **Threads that shared a `Parser` slowed each other down.** They waited for the caches of the same regexes, and counted
  references to the same names. This is fixed for LALR and CLR: each thread now has its own copies.
  `rust/target/release/scaling queries/3_sales_report.sql` measures it, in parses per second for all threads together:

  | Threads with one parser | Before | After (four runs) |
  |---|--:|--:|
  | 1 | 8,711 | 7,072 to 8,762 |
  | 4 | 14,619 | 20,535 to 23,583 |
  | 6 | 18,573 | 30,206 to 35,942 |

- **Keywords have to be excluded from names.** swiftlet tries a keyword as a `NAME` if the text does not parse
  otherwise, so `DELETE FROM t WHERE` was valid, with `WHERE` as an alias. The lookahead in `NAME` prevents that, but
  parsing in Rust takes 50% to 70% longer with it.

## What to keep in mind

- The load generator runs on the same machine, and other programs were running too. The two services take turns, so
  that this affects both.
- `run.py check` sends 22 queries to both services and compares the answers, so both do the same work.
- The Python service reads the tree in plain Python. A `Transformer` might be faster; that was not measured.
