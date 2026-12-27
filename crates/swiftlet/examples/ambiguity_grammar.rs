use std::sync::Arc;
use swiftlet::grammar::Algorithm;
use swiftlet::{Ambiguity, ParserConfig, Swiftlet};

fn main() {
    // Shows the two derivations of `id + id - id` under one `_ambiguity` node.
    // The test `explicit_ambiguity_is_the_same_on_every_run` checks that this output is stable.
    let text = r#"
        e: t
        x: t "+" t
        y: t "-" t
        t: x | y | i
        i: "id"
        %import WS
        %ignore WS
        "#;

    let conf = Arc::new(
        ParserConfig::default()
            .start("e".to_string())
            .algorithm(Algorithm::Earley)
            .ambiguity(Ambiguity::Explicit)
            .debug(true),
    );

    let text_parser = Swiftlet::from_str(text)
        .map(|grammar| grammar.parser(conf))
        .expect("failed to build parser");

    match text_parser.parse("id + id - id") {
        Ok(res) => res.pretty_print(),
        Err(e) => {
            eprintln!("{e}");
        }
    }
}
