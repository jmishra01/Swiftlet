//! Parses log lines such as
//! `2026-12-26 10:15:02 ERROR [auth] "Login failed" user_id=42`
//! into records, and reports the lines that do not match.
//!
//! Splitting at spaces would break quoted messages apart. The grammar keeps them together.
//!
//! Run it with `cargo run -p swiftlet --example log_parser`.

use std::collections::HashMap;
use swiftlet::preclude::*;

const GRAMMAR: &str = r#"
    start: DATE TIME LEVEL "[" NAME "]" STRING pair*
    pair: NAME "=" value
    ?value: INT | STRING | NAME

    DATE: /\d{4}-\d{2}-\d{2}/
    TIME: /\d{2}:\d{2}:\d{2}/
    LEVEL: "INFO" | "WARN" | "ERROR"
    NAME: /[a-z_]+/

    %import (INT, STRING, WS)
    %ignore WS
"#;

const LOG: &str = r#"2026-12-26 10:14:58 INFO [web] "Request served" status=200 ms=12
2026-12-26 10:15:02 ERROR [auth] "Login failed for bob smith" user_id=42 reason="bad password"
2026-12-26 10:15:07 WARN [web] "Slow request" status=200 ms=1840
2026-12-26 10:15:09 ERROR [db] connection lost
"#;

#[derive(Debug)]
struct Record {
    time: String,
    level: String,
    service: String,
    message: String,
    fields: HashMap<String, String>,
}

/// Returns the text of a token without the quotes around a string.
fn text(node: &Ast) -> Option<&str> {
    let word = node.as_token()?.word();
    Some(
        word.strip_prefix('"')
            .and_then(|rest| rest.strip_suffix('"'))
            .unwrap_or(word),
    )
}

fn to_record(tree: &Ast) -> Option<Record> {
    let [date, time, level, service, message, pairs @ ..] = tree.children()? else {
        return None;
    };
    let fields = pairs
        .iter()
        .map(|pair| {
            let [key, value] = pair.children()? else {
                return None;
            };
            Some((text(key)?.to_string(), text(value)?.to_string()))
        })
        .collect::<Option<_>>()?;

    Some(Record {
        time: format!("{} {}", text(date)?, text(time)?),
        level: text(level)?.to_string(),
        service: text(service)?.to_string(),
        message: text(message)?.to_string(),
        fields,
    })
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let config = ParserConfig {
        algorithm: Algorithm::LALR,
        keep_all_tokens: false,
        ..Default::default()
    };
    let parser = Swiftlet::from_str(GRAMMAR)?.parser(config);

    // One line at a time, so that a broken line does not stop the others.
    let mut records = Vec::new();
    for (number, line) in LOG.lines().enumerate() {
        match parser.parse(line) {
            Ok(tree) => records.extend(to_record(&tree)),
            Err(error) => println!("line {}: {error}", number + 1),
        }
    }

    println!("\nErrors:");
    for record in records.iter().filter(|r| r.level == "ERROR") {
        println!(
            "  {} [{}] {} {:?}",
            record.time, record.service, record.message, record.fields
        );
    }

    println!("\nSlower than 1000 ms:");
    let is_slow = |r: &&Record| {
        r.fields
            .get("ms")
            .and_then(|ms| ms.parse::<u64>().ok())
            .is_some_and(|ms| ms > 1000)
    };
    for record in records.iter().filter(is_slow) {
        println!("  {} [{}] {}", record.time, record.service, record.message);
    }

    Ok(())
}
