//! Compares the speed of swiftlet with other Rust parser crates on JSON.
//!
//! Every parser has to build the same value, which is checked before anything is timed.
//! See README.md for how to run it.

mod data;
mod parsers;
mod value;

use ::chumsky::Parser as _;
use ::swiftlet::grammar::Algorithm;
use parsers::{chumsky, earley, generated, nom, peg, pest, rustemo, swiftlet, tree_sitter, winnow};
use std::hint::black_box;
use std::time::{Duration, Instant};
use value::{Owned, Value};

const TEXTS: [(&str, usize); 3] = [("2 KB", 2_000), ("100 KB", 100_000), ("1 MB", 1_000_000)];

/// All parsers take turns this many times, so that a busy moment does not hit just one.
const ROUNDS: usize = 3;
const TIME_PER_ROUND: Duration = Duration::from_millis(350);
const MIN_RUNS_PER_ROUND: usize = 3;

struct Entry {
    name: &'static str,
    /// Longer texts are skipped, for parsers that would take minutes.
    max_len: usize,
    /// Parses the text. Returns the value only if asked to, since copying it takes time.
    run: Box<dyn FnMut(&'static str, bool) -> Option<Owned>>,
}

fn entry<S: AsRef<str>>(
    name: &'static str,
    mut parse: impl FnMut(&'static str) -> Value<S> + 'static,
) -> Entry {
    Entry {
        name,
        max_len: usize::MAX,
        run: Box::new(move |text, keep| {
            let value = black_box(parse(text));
            keep.then(|| value.to_owned_value())
        }),
    }
}

fn entries() -> Vec<Entry> {
    let lalr = swiftlet::new(Algorithm::LALR);
    let clr = swiftlet::new(Algorithm::CLR);
    let earley = swiftlet::new(Algorithm::Earley);
    let lalrpop = generated::LalrpopParser::new();
    let lrpar = generated::lrpar_lexer();
    let chumsky = chumsky::new();
    let mut tree_sitter = tree_sitter::new();
    let earlgrey = earley::with_earlgrey::new();
    let santiago = earley::with_santiago::new();
    vec![
        entry("swiftlet LALR", move |text| swiftlet::parse(&lalr, text)),
        entry("swiftlet CLR", move |text| swiftlet::parse(&clr, text)),
        entry("swiftlet Earley", move |text| {
            swiftlet::parse(&earley, text)
        }),
        entry("winnow", winnow::parse),
        entry("nom", nom::parse),
        entry("peg", |text| peg::json::file(text).unwrap()),
        entry("chumsky", move |text| chumsky.parse(text).unwrap()),
        entry("lalrpop", move |text| lalrpop.parse(text).unwrap()),
        entry("pest", pest::parse),
        entry("lrpar", move |text| generated::lrpar(&lrpar, text)),
        entry("tree-sitter", move |text| {
            tree_sitter::parse(&mut tree_sitter, text)
        }),
        entry("rustemo LR", rustemo::lr),
        Entry {
            max_len: 200_000,
            ..entry("rustemo GLR", rustemo::glr)
        },
        entry("santiago", move |text| santiago.parse(text)),
        entry("earlgrey", move |text| earlgrey.parse(text)),
    ]
}

/// Returns the median time each parser takes for `text`, or `None` if it was skipped.
fn measure(entries: &mut [Entry], text: &'static str) -> Vec<Option<Duration>> {
    let mut times = vec![Vec::new(); entries.len()];
    for _ in 0..ROUNDS {
        for (entry, times) in entries.iter_mut().zip(&mut times) {
            if text.len() > entry.max_len {
                continue;
            }
            let round = Instant::now();
            let mut runs = 0;
            while runs < MIN_RUNS_PER_ROUND || round.elapsed() < TIME_PER_ROUND {
                let start = Instant::now();
                (entry.run)(text, false);
                times.push(start.elapsed());
                runs += 1;
            }
        }
    }
    times
        .into_iter()
        .map(|mut times| {
            times.sort();
            times.get(times.len() / 2).copied()
        })
        .collect()
}

fn run() {
    let filter = std::env::args().nth(1).unwrap_or_default();
    let mut entries = entries();
    entries.retain(|entry| entry.name.contains(&filter));

    let mut columns = Vec::new();
    for (name, size) in TEXTS {
        let text: &'static str = data::json(size).leak();
        let expected = peg::json::file(text).unwrap().to_owned_value();
        for entry in &mut entries {
            if text.len() <= entry.max_len {
                let value = (entry.run)(text, true).unwrap();
                assert!(value == expected, "{} is wrong for {name}", entry.name);
            }
        }
        eprintln!("{name}: all values match, measuring...");
        columns.push((name, text.len(), measure(&mut entries, text)));
    }

    print!("| Parser |");
    for (name, ..) in &columns {
        print!(" {name} |");
    }
    println!(" Speed at 1 MB |\n|---|---|---|---|---|");
    for (index, entry) in entries.iter().enumerate() {
        print!("| {} |", entry.name);
        for (_, _, times) in &columns {
            match times[index] {
                Some(time) => print!(" {:.3} ms |", time.as_secs_f64() * 1e3),
                None => print!(" - |"),
            }
        }
        let (_, len, times) = columns.last().unwrap();
        match times[index] {
            Some(time) => println!(" {:.1} MB/s |", *len as f64 / time.as_secs_f64() / 1e6),
            None => println!(" - |"),
        }
    }
}

fn main() {
    // Some of the parsers recurse deeply.
    let thread = std::thread::Builder::new().stack_size(256 << 20);
    thread.spawn(run).unwrap().join().unwrap();
}
