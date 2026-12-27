use swiftlet::Swiftlet;
use swiftlet::grammar::Algorithm;

fn main() {
    let grammar = r#"
    start: "select" "selectbar"
    "#;

    let parser = Swiftlet::from_str(grammar)
        .map(|grammar| {
            grammar
                .parser()
                .debug(true)
                .algorithm(Algorithm::CLR)
                .build()
        })
        .expect("failed to build parser");

    let parsed = parser.parse("selectselectbar");

    parsed.unwrap().pretty_print();
}
