use swiftlet::preclude::*;

fn main() {
    // let g = r#"
    // s: C
    // A: D "a" "b"
    // C: "c" A
    // D: "d"
    // "#;

    // let g = r#"
    // s: A "fe"
    // A: ("1" "2") C*
    // C: /\w+/ /\d+/
    // "#;

    let g = r#"
    s: A
    A: (X | "a")+ B
    B: "b"
    X: "x"
    "#;

    let parser = Swiftlet::from_str(g)
        .map(|grammar| grammar.parser().start("s".to_string()).debug(true).build())
        .expect("failed to build parser");

    let parsed = parser.parse("xaxb").expect("Failed to parse a text");
    parsed.pretty_print();
}
