use swiftlet::{Ambiguity, Swiftlet};
fn main() {
    let grammar = r#"
    s: e
    e: e? t
    t: t? DIGIT
    DIGIT: "0" .. "9"
    "#;

    let parser = Swiftlet::from_str(grammar)
        .map(|grammar| {
            grammar
                .parser()
                .start("s".to_string())
                .ambiguity(Ambiguity::Explicit)
                .build()
        })
        .expect("failed to build parser");
    match parser.parse("12") {
        Ok(ast) => ast.pretty_print(),
        Err(e) => panic!("{}", e),
    }
}
