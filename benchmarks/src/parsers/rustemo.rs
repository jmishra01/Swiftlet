use crate::value::{Borrowed, Value, scalar, unquote};
use rustemo::{Parser, TreeBuilder};

#[allow(clippy::all, warnings)]
mod lr_parser {
    include!(concat!(env!("OUT_DIR"), "/src/grammars/rustemo_lr.rs"));
}
#[allow(clippy::all, warnings)]
mod glr_parser {
    include!(concat!(env!("OUT_DIR"), "/src/grammars/rustemo_glr.rs"));
}

/// Both parsers have the same grammar, but each has node types of its own.
macro_rules! converter {
    ($name:ident, $parser:ident) => {
        mod $name {
            use super::$parser::{ProdKind, TokenKind};
            use super::*;
            use rustemo::TreeNode;

            type Node = TreeNode<'static, str, ProdKind, TokenKind>;

            pub fn convert(node: Node) -> Borrowed {
                let (prod, mut children) = match node {
                    TreeNode::TermNode { token, .. } => return scalar(token.value),
                    TreeNode::NonTermNode { prod, children, .. } => (prod, children),
                };
                match prod {
                    ProdKind::ObjectP1 => {
                        Value::Obj(items(children).into_iter().map(convert_pair).collect())
                    }
                    ProdKind::ArrayP1 => {
                        Value::Arr(items(children).into_iter().map(convert).collect())
                    }
                    _ => convert(children.pop().unwrap()),
                }
            }

            fn convert_pair(node: Node) -> (&'static str, Borrowed) {
                let TreeNode::NonTermNode { mut children, .. } = node else {
                    unreachable!()
                };
                let value = children.pop().unwrap();
                let TreeNode::TermNode { token, .. } = &children[0] else {
                    unreachable!()
                };
                (unquote(token.value), convert(value))
            }

            /// Collects what is between the brackets, from nested `list: list "," item` nodes.
            fn items(mut children: Vec<Node>) -> Vec<Node> {
                let mut items = Vec::new();
                if children.len() < 3 {
                    return items;
                }
                let mut rest = children.swap_remove(1);
                loop {
                    match rest {
                        TreeNode::NonTermNode {
                            prod:
                                ProdKind::Pair0P1
                                | ProdKind::Pair0P2
                                | ProdKind::Pair1P1
                                | ProdKind::Pair1P2
                                | ProdKind::Value0P1
                                | ProdKind::Value0P2
                                | ProdKind::Value1P1
                                | ProdKind::Value1P2,
                            mut children,
                            ..
                        } => match children.len() {
                            0 => break,
                            1 => rest = children.pop().unwrap(),
                            _ => {
                                items.push(children.pop().unwrap());
                                rest = children.swap_remove(0);
                            }
                        },
                        item => {
                            items.push(item);
                            break;
                        }
                    }
                }
                items.reverse();
                items
            }
        }
    };
}
converter!(lr_tree, lr_parser);
converter!(glr_tree, glr_parser);

pub fn lr(text: &'static str) -> Borrowed {
    lr_tree::convert(lr_parser::RustemoLrParser::new().parse(text).unwrap())
}

pub fn glr(text: &'static str) -> Borrowed {
    let forest = glr_parser::RustemoGlrParser::new().parse(text).unwrap();
    let tree = forest.get_first_tree().unwrap();
    glr_tree::convert(tree.build::<_, glr_parser::State>(&mut TreeBuilder::new()))
}
