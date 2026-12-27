use swiftlet::Swiftlet;
use swiftlet::grammar::Algorithm;

fn main() {
    let text = r#"
        start: expr
        expr: expr "+" _v | _v
        _v: /\w+-\d+/
        %import WS
        %ignore WS
        "#;

    let text_parser = Swiftlet::from_str(text)
        .map(|grammar| {
            grammar
                .parser()
                .algorithm(Algorithm::CLR)
                .debug(false)
                .build()
        })
        .expect("failed to build parser");

    match text_parser.parse("abc-123 + efg-456") {
        Ok(res) => {
            res.pretty_print();
        }
        Err(e) => {
            eprintln!("{}", e);
        }
    }
}
