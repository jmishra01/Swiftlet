"""`POST /inspect` with `{"query": "SELECT ..."}` returns the details of the query.

Run it with `uvicorn app:app --port 8002 --workers 1`.
"""

from fastapi import FastAPI
from fastapi.responses import JSONResponse, PlainTextResponse
from pydantic import BaseModel

from inspector import MAX_QUERY_BYTES, build_parser, inspect

app = FastAPI()
parser = build_parser()


class InspectRequest(BaseModel):
    query: str


def error(message: str) -> JSONResponse:
    return JSONResponse({"error": message}, status_code=400)


# These are `async` because a query takes well under a millisecond. Handing it to FastAPI's
# thread pool, as for a plain `def`, would cost more than the work itself.
@app.post("/inspect")
async def inspect_query(request: InspectRequest) -> JSONResponse:
    sql = request.query
    if len(sql.encode()) > MAX_QUERY_BYTES:
        return error(f"the query is longer than {MAX_QUERY_BYTES} bytes")
    try:
        tree = parser.parse(sql)
    except ValueError as problem:
        return error(str(problem))
    return JSONResponse(inspect(sql, tree))


@app.post("/echo")
async def echo(request: InspectRequest) -> JSONResponse:
    """Do no parsing, so the benchmark can tell what HTTP and JSON cost on their own."""
    return JSONResponse({"length": len(request.query)})


@app.get("/health")
async def health() -> PlainTextResponse:
    return PlainTextResponse("ok")
