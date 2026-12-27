//! Parses with a time limit, so that a parser that gets stuck fails a test instead of blocking it.

use std::sync::mpsc::{self, RecvTimeoutError};
use std::thread;
use std::time::Duration;
use swiftlet::ast::Ast;
use swiftlet::error::SwiftletError;
use swiftlet::{ParserBuilder, Swiftlet};

/// The parses take milliseconds, so this leaves enough time for a slow or busy machine.
const LIMIT: Duration = Duration::from_secs(2);

/// Returns the result of `run`, or panics if it takes longer than `limit`.
///
/// A thread cannot be stopped, so it goes on until all tests are done.
fn run_within<T: Send + 'static>(limit: Duration, run: impl FnOnce() -> T + Send + 'static) -> T {
    let (sender, receiver) = mpsc::channel();
    thread::spawn(move || sender.send(run()));
    match receiver.recv_timeout(limit) {
        Ok(result) => result,
        Err(RecvTimeoutError::Timeout) => panic!("not finished after {limit:?}"),
        Err(RecvTimeoutError::Disconnected) => panic!("the parser panicked"),
    }
}

/// Parses `text`, or panics if that takes too long.
pub fn parse(
    grammar: &'static str,
    text: &'static str,
    options: impl FnOnce(ParserBuilder) -> ParserBuilder + Send + 'static,
) -> Result<Ast, SwiftletError> {
    run_within(LIMIT, move || {
        let grammar = Swiftlet::from_str(grammar).unwrap();
        options(grammar.parser()).build().parse(text)
    })
}

#[test]
#[should_panic(expected = "not finished after")]
fn a_stuck_parser_fails_the_test() {
    run_within(Duration::from_millis(20), || {
        thread::sleep(Duration::from_secs(60));
    });
}
