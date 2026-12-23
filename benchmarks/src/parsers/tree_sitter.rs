use crate::value::{Borrowed, Value, scalar, unquote};
use tree_sitter::{Node, Parser};

pub fn new() -> Parser {
    let mut parser = Parser::new();
    parser
        .set_language(&tree_sitter_json::LANGUAGE.into())
        .unwrap();
    parser
}

pub fn parse(parser: &mut Parser, text: &'static str) -> Borrowed {
    let tree = parser.parse(text, None).unwrap();
    assert!(!tree.root_node().has_error());
    convert(tree.root_node(), text)
}

fn convert(node: Node, text: &'static str) -> Borrowed {
    let child = |node: Node<'_>, index| node.named_child(index).unwrap().byte_range();
    let mut cursor = node.walk();
    match node.kind() {
        "document" => convert(node.named_child(0).unwrap(), text),
        "array" => Value::Arr(
            node.named_children(&mut cursor)
                .map(|item| convert(item, text))
                .collect(),
        ),
        "object" => Value::Obj(
            node.named_children(&mut cursor)
                .map(|pair| {
                    let value = pair.named_child(1).unwrap();
                    (unquote(&text[child(pair, 0)]), convert(value, text))
                })
                .collect(),
        ),
        _ => scalar(&text[node.byte_range()]),
    }
}
