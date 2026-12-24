//! Compares a parser from `grammar!`, which has its tables and its lexer in the program, with one
//! that is created from the same grammar while the program runs.
//!
//! Run it with `--release`, or the times mean little.

use std::time::Instant;
use swiftlet::preclude::*;
use swiftlet_macros::grammar;

grammar! {
    Json, algorithm = LALR, keep_all_tokens = false, r#"
        start: value
        ?value: object | array | STRING | NUMBER | "true" | "false" | "null"
        object: "{" [pair ("," pair)*] "}"
        pair: STRING ":" value
        array: "[" [value ("," value)*] "]"
        STRING: /"([^"\\]|\\.)*"/
        NUMBER: /-?\d+(\.\d+)?([eE][+-]?\d+)?/
        WS: /[ \t\r\n]+/
        %ignore WS
    "#
}

/// Returns the fastest of several runs in milliseconds.
fn fastest(mut run: impl FnMut()) -> f64 {
    let times = (0..20).map(|_| {
        let start = Instant::now();
        run();
        start.elapsed().as_secs_f64() * 1e3
    });
    times.fold(f64::INFINITY, f64::min)
}

fn main() {
    let start = Instant::now();
    let compiled = Json::parser();
    println!(
        "create, grammar!:    {:8.3} ms",
        start.elapsed().as_secs_f64() * 1e3
    );

    let start = Instant::now();
    let runtime = Swiftlet::from_str(Json::GRAMMAR)
        .expect("the macro has checked the grammar")
        .parser(ParserConfig {
            algorithm: Algorithm::LALR,
            keep_all_tokens: false,
            ..ParserConfig::default()
        });
    println!(
        "create, at runtime:  {:8.3} ms",
        start.elapsed().as_secs_f64() * 1e3
    );

    let record = r#"{"id": 17, "name": "Ada", "tags": ["a", "b"], "score": -1.5e3, "ok": true}"#;
    let text = format!("[{}]", vec![record; 5_000].join(", "));
    println!(
        "parse {} KB, grammar!:   {:.3} ms",
        text.len() / 1000,
        fastest(|| {
            compiled.parse(&text).expect("the text is valid");
        })
    );
    println!(
        "parse {} KB, at runtime: {:.3} ms",
        text.len() / 1000,
        fastest(|| {
            runtime.parse(&text).expect("the text is valid");
        })
    );

    let trees = [compiled.parse(record), runtime.parse(record)].map(|tree| tree.expect("valid"));
    println!("same tree: {}", trees[0] == trees[1]);
}
