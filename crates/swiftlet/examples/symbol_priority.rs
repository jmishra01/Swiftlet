use swiftlet::Swiftlet;
use swiftlet::grammar::Algorithm;
fn main() {
    let text = r#"
        e: e "+" t | t
        ?t: t "*" f | f
        f: "(" e ")" | "id"
        %import WS
        %ignore WS
        "#;
    let text_parser = Swiftlet::from_str(text)
        .map(|grammar| {
            grammar
                .parser()
                .algorithm(Algorithm::CLR)
                .start("e".to_string())
                .build()
        })
        .expect("failed to build parser");
    let ast = text_parser.parse("id*id+id");
    ast.unwrap().pretty_print();
}
