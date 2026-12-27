use swiftlet::Swiftlet;
use swiftlet::grammar::Algorithm;

fn main() {
    let text = r#"
        start: expr
        expr: expr (M | N) | N
        M: "A"
        N: "B"
        %import WS
        %import INT
        %ignore WS
        "#;

    let text_parser = Swiftlet::from_str(text)
        .map(|grammar| {
            grammar
                .parser()
                .algorithm(Algorithm::CLR)
                .debug(true)
                .build()
        })
        .expect("failed to build parser");
    match text_parser.parse("BABBAABA") {
        Ok(result) => result.pretty_print(),
        Err(err) => {
            panic!("{}", err)
        }
    }
}
