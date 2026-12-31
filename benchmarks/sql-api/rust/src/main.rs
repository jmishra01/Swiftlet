//! `POST /inspect` with `{"query": "SELECT ..."}` returns the details of the query.
//!
//! Settings: `PORT` (default 8001) and `WORKERS`, the number of threads (default: all cores).

use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, State};
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::Deserialize;
use sql_api::{MAX_QUERY_BYTES, build_parser, inspect};
use std::sync::Arc;
use swiftlet::Parser;

#[derive(Deserialize)]
struct InspectRequest {
    query: String,
}

fn error(message: String) -> Response {
    (
        StatusCode::BAD_REQUEST,
        Json(serde_json::json!({ "error": message })),
    )
        .into_response()
}

async fn inspect_query(
    State(parser): State<Arc<Parser>>,
    Json(request): Json<InspectRequest>,
) -> Response {
    let sql = request.query;
    if sql.len() > MAX_QUERY_BYTES {
        return error(format!("the query is longer than {MAX_QUERY_BYTES} bytes"));
    }
    let ast = match parser.parse(&sql) {
        Ok(ast) => ast,
        Err(problem) => return error(problem.to_string()),
    };
    let body = serde_json::to_vec(&inspect(&sql, &ast)).expect("a report is valid JSON");
    // A query can be nested deeper than the stack of a worker thread allows for a normal drop.
    ast.drop_deep();
    (
        [(header::CONTENT_TYPE, "application/json")],
        Bytes::from(body),
    )
        .into_response()
}

/// Does no parsing, so the benchmark can tell what HTTP and JSON cost on their own.
async fn echo(Json(request): Json<InspectRequest>) -> Response {
    Json(serde_json::json!({ "length": request.query.chars().count() })).into_response()
}

fn setting(name: &str, default: usize) -> usize {
    std::env::var(name).map_or(default, |value| {
        value.parse().expect("the setting is a number")
    })
}

fn main() {
    let port = setting("PORT", 8001);
    let cores = std::thread::available_parallelism().map_or(1, |cores| cores.get());
    let app = Router::new()
        .route("/inspect", post(inspect_query))
        .route("/echo", post(echo))
        .route("/health", get(|| async { "ok" }))
        .layer(DefaultBodyLimit::max(4 * MAX_QUERY_BYTES))
        .with_state(Arc::new(build_parser()));

    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(setting("WORKERS", cores))
        .enable_all()
        .build()
        .expect("the runtime starts")
        .block_on(async {
            let listener = tokio::net::TcpListener::bind(("127.0.0.1", port as u16))
                .await
                .expect("the port is free");
            axum::serve(listener, app).await.expect("the server runs");
        });
}
