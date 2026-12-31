//! Times the steps of a request without HTTP. Prints JSON: query -> step -> microseconds.

use serde_json::{Map, Value, json};
use sql_api::{build_parser, inspect};
use std::hint::black_box;
use std::time::Instant;

/// Returns the lowest average time of a call over several rounds, in microseconds.
fn time(mut call: impl FnMut()) -> f64 {
    let started = Instant::now();
    let mut calls = 0u32;
    while started.elapsed().as_millis() < 50 {
        call();
        calls += 1;
    }
    (0..20)
        .map(|_| {
            let started = Instant::now();
            for _ in 0..calls {
                call();
            }
            started.elapsed().as_secs_f64() * 1e6 / f64::from(calls)
        })
        .fold(f64::INFINITY, f64::min)
}

fn main() {
    let parser = build_parser();
    let mut results = Map::new();
    for path in std::env::args().skip(1) {
        let sql = std::fs::read_to_string(&path).expect("the query file exists");
        let ast = parser.parse(&sql).expect("the query is valid");
        let report = inspect(&sql, &ast);
        results.insert(
            path,
            json!({
                "parse": time(|| { black_box(parser.parse(black_box(&sql)).unwrap()); }),
                "inspect": time(|| { black_box(inspect(black_box(&sql), &ast)); }),
                "to_json": time(|| { black_box(serde_json::to_vec(black_box(&report)).unwrap()); }),
            }),
        );
    }
    println!("{}", Value::Object(results));
}
