use std::sync::Arc;
use swiftlet::grammar::Algorithm;
use swiftlet::{ParserConfig, Swiftlet};

fn main() {
    let text = r#"
        start: expr
        expr: expr M | N
        M: "A"
        N: "B"
        O: "C"
        %import (WS, INT)
        %ignore WS
        "#;
    let conf = Arc::new(ParserConfig::default().algorithm(Algorithm::CLR));
    let text_parser = Swiftlet::from_str(text)
        .map(|grammar| grammar.parser(conf))
        .expect("failed to build parser");
    // `C` cannot follow `B`, so this shows what an error contains.
    match text_parser.parse("BCA") {
        Ok(_) => panic!("\"BCA\" should not parse"),
        Err(e) => {
            println!("{:?}", e)
        }
    }
}
