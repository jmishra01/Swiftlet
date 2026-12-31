//! Parses one query on several threads, with one parser for all threads and with one for each.

use sql_api::build_parser;
use std::hint::black_box;
use std::sync::{Arc, Barrier};
use std::time::{Duration, Instant};
use swiftlet::Parser;

/// Returns how many times per second all threads together parse `sql`.
fn parses_per_second(parsers: Vec<Arc<Parser>>, sql: &str) -> f64 {
    let barrier = Barrier::new(parsers.len());
    std::thread::scope(|scope| {
        let threads: Vec<_> = parsers
            .iter()
            .map(|parser| {
                scope.spawn(|| {
                    barrier.wait();
                    let started = Instant::now();
                    let mut calls = 0u32;
                    while started.elapsed() < Duration::from_millis(300) {
                        black_box(parser.parse(black_box(sql)).unwrap());
                        calls += 1;
                    }
                    f64::from(calls) / started.elapsed().as_secs_f64()
                })
            })
            .collect();
        threads
            .into_iter()
            .map(|thread| thread.join().unwrap())
            .sum()
    })
}

fn best(parsers: impl Fn() -> Vec<Arc<Parser>>, sql: &str) -> f64 {
    (0..5)
        .map(|_| parses_per_second(parsers(), sql))
        .fold(0.0, f64::max)
}

fn main() {
    let path = std::env::args().nth(1).expect("pass a query file");
    let sql = std::fs::read_to_string(path).expect("the query file exists");
    println!("threads  one shared parser  one parser per thread  (parses per second)");
    for threads in [1, 2, 4, 6] {
        let parser = Arc::new(build_parser());
        let shared = best(|| vec![parser.clone(); threads], &sql);
        let separate = best(
            || (0..threads).map(|_| Arc::new(build_parser())).collect(),
            &sql,
        );
        println!("{threads:>7}  {shared:>17.0}  {separate:>21.0}");
    }
}
