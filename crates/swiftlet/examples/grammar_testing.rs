use swiftlet::Swiftlet;
use swiftlet::grammar::Algorithm;
fn main() {
    let grammar = r#"
    s: "A" _NL "B"
    _NL: /(\r?\n)+/
    "#;

    let texts = [
        r#"A
B"#, "A\nB",
    ];

    let text_parser = Swiftlet::from_str(grammar)
        .map(|grammar| {
            grammar
                .parser()
                .algorithm(Algorithm::Earley)
                .debug(true)
                .start("s".to_string())
                .build()
        })
        .expect("failed to build parser");
    for text in texts {
        let ast = text_parser.parse(text);
        ast.unwrap().pretty_print();
    }
}
