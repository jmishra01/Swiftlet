//! The other Earley parsers, earlgrey and santiago. Their tokens own their text.

use crate::value::{Owned, Value, scalar, unquote};

/// What a rule or token evaluates to.
#[derive(Clone, Debug)]
enum Node {
    Token(String),
    Value(Owned),
    Items(Vec<Owned>),
    Pair(String, Owned),
    Pairs(Vec<(String, Owned)>),
}

impl Node {
    fn token(self) -> String {
        let Node::Token(text) = self else {
            panic!("{self:?}")
        };
        text
    }

    fn value(self) -> Owned {
        let Node::Value(value) = self else {
            panic!("{self:?}")
        };
        value
    }

    fn items(self) -> Vec<Owned> {
        let Node::Items(items) = self else {
            panic!("{self:?}")
        };
        items
    }

    fn pair(self) -> (String, Owned) {
        let Node::Pair(key, value) = self else {
            panic!("{self:?}")
        };
        (key, value)
    }

    fn pairs(self) -> Vec<(String, Owned)> {
        let Node::Pairs(pairs) = self else {
            panic!("{self:?}")
        };
        pairs
    }
}

type Action = fn(Vec<Node>) -> Node;

fn first(mut nodes: Vec<Node>) -> Node {
    nodes.swap_remove(0)
}

fn second(mut nodes: Vec<Node>) -> Node {
    nodes.swap_remove(1)
}

fn last(nodes: &mut Vec<Node>) -> Node {
    nodes.pop().unwrap()
}

const SCALAR: Action = |nodes| Node::Value(scalar_owned(&first(nodes).token()));

fn scalar_owned(token: &str) -> Owned {
    scalar(token)
}

/// The grammar as `(rule, expansion, action)`. Names in capitals are tokens.
const RULES: &[(&str, &[&str], Action)] = &[
    ("value", &["STRING"], SCALAR),
    ("value", &["NUMBER"], SCALAR),
    ("value", &["TRUE"], SCALAR),
    ("value", &["FALSE"], SCALAR),
    ("value", &["NULL"], SCALAR),
    ("value", &["object"], first),
    ("value", &["array"], first),
    ("array", &["[", "]"], |_| Node::Value(Value::Arr(vec![]))),
    ("array", &["[", "items", "]"], |nodes| {
        Node::Value(Value::Arr(second(nodes).items()))
    }),
    ("object", &["{", "}"], |_| Node::Value(Value::Obj(vec![]))),
    ("object", &["{", "pairs", "}"], |nodes| {
        Node::Value(Value::Obj(second(nodes).pairs()))
    }),
    ("items", &["value"], |nodes| {
        Node::Items(vec![first(nodes).value()])
    }),
    ("items", &["items", ",", "value"], |mut nodes| {
        let item = last(&mut nodes).value();
        let mut items = first(nodes).items();
        items.push(item);
        Node::Items(items)
    }),
    ("pairs", &["pair"], |nodes| {
        Node::Pairs(vec![first(nodes).pair()])
    }),
    ("pairs", &["pairs", ",", "pair"], |mut nodes| {
        let pair = last(&mut nodes).pair();
        let mut pairs = first(nodes).pairs();
        pairs.push(pair);
        Node::Pairs(pairs)
    }),
    ("pair", &["STRING", ":", "value"], |mut nodes| {
        let value = last(&mut nodes).value();
        Node::Pair(unquote(&first(nodes).token()).to_string(), value)
    }),
];

const PUNCTUATION: [&str; 6] = ["{", "}", "[", "]", ",", ":"];

pub mod with_earlgrey {
    use super::*;
    use earlgrey::{EarleyForest, EarleyParser, GrammarBuilder};

    pub struct Parser {
        parser: EarleyParser,
        actions: EarleyForest<'static, Node>,
    }

    pub fn new() -> Parser {
        let mut grammar = GrammarBuilder::default();
        for rule in ["value", "object", "array", "items", "pairs", "pair"] {
            grammar = grammar.nonterm(rule);
        }
        for text in PUNCTUATION {
            grammar = grammar.terminal(text, move |token| token == text);
        }
        grammar = grammar
            .terminal("STRING", |token| token.starts_with('"'))
            .terminal("NUMBER", |token| {
                token.starts_with(|ch: char| ch == '-' || ch.is_ascii_digit())
            })
            .terminal("TRUE", |token| token == "true")
            .terminal("FALSE", |token| token == "false")
            .terminal("NULL", |token| token == "null");
        let mut actions = EarleyForest::new(|_, token| Node::Token(token.to_string()));
        for (rule, expansion, action) in RULES {
            grammar = grammar.rule(rule, expansion);
            actions.action(&format!("{rule} -> {}", expansion.join(" ")), action);
        }
        Parser {
            parser: EarleyParser::new(grammar.into_grammar("value").unwrap()),
            actions,
        }
    }

    impl Parser {
        pub fn parse(&self, text: &str) -> Owned {
            let trees = self.parser.parse(Tokens(text)).unwrap();
            self.actions.eval(&trees).unwrap().value()
        }
    }

    /// Splits a text into tokens, which earlgrey leaves to its users.
    struct Tokens<'a>(&'a str);

    impl Iterator for Tokens<'_> {
        type Item = String;

        fn next(&mut self) -> Option<String> {
            let text = self.0.trim_ascii_start();
            let bytes = text.as_bytes();
            let end = match bytes.first()? {
                b'"' => {
                    let mut end = 1;
                    while bytes[end] != b'"' {
                        end += if bytes[end] == b'\\' { 2 } else { 1 };
                    }
                    end + 1
                }
                b'{' | b'}' | b'[' | b']' | b',' | b':' => 1,
                _ => text
                    .find([',', ']', '}', ' ', '\t', '\r', '\n'])
                    .unwrap_or(text.len()),
            };
            let (token, rest) = text.split_at(end);
            self.0 = rest;
            Some(token.to_string())
        }
    }
}

pub mod with_santiago {
    use super::*;
    use santiago::grammar::{Grammar, GrammarBuilder};
    use santiago::lexer::{LexerRules, lex};
    use santiago::parser::parse;

    pub struct Parser {
        lexer: LexerRules,
        grammar: Grammar<Node>,
    }

    pub fn new() -> Parser {
        let lexer = santiago::lexer_rules!(
            "DEFAULT" | "STRING" = pattern r#""([^"\\]|\\.)*""# => |lexer| lexer.take();
            "DEFAULT" | "NUMBER" = pattern r"-?[0-9]+(\.[0-9]+)?([eE][+-]?[0-9]+)?" => |lexer| lexer.take();
            "DEFAULT" | "TRUE" = string "true" => |lexer| lexer.take();
            "DEFAULT" | "FALSE" = string "false" => |lexer| lexer.take();
            "DEFAULT" | "NULL" = string "null" => |lexer| lexer.take();
            "DEFAULT" | "{" = string "{" => |lexer| lexer.take();
            "DEFAULT" | "}" = string "}" => |lexer| lexer.take();
            "DEFAULT" | "[" = string "[" => |lexer| lexer.take();
            "DEFAULT" | "]" = string "]" => |lexer| lexer.take();
            "DEFAULT" | "," = string "," => |lexer| lexer.take();
            "DEFAULT" | ":" = string ":" => |lexer| lexer.take();
            "DEFAULT" | "WS" = pattern r"[ \t\r\n]+" => |lexer| lexer.skip();
        );

        // An expansion holds either rules or tokens, so every token gets a rule of its own.
        let is_token = |name: &str| !name.starts_with(|ch: char| ch.is_ascii_lowercase());
        let mut grammar = GrammarBuilder::new();
        grammar.rule_to_rules("start", &["value"], first);
        for token in ["STRING", "NUMBER", "TRUE", "FALSE", "NULL"]
            .into_iter()
            .chain(PUNCTUATION)
        {
            grammar.rule_to_lexemes(&format!("token {token}"), &[token], |lexemes| {
                Node::Token(lexemes[0].raw.clone())
            });
        }
        for (rule, expansion, action) in RULES {
            let expansion: Vec<String> = expansion
                .iter()
                .map(|name| match is_token(name) {
                    true => format!("token {name}"),
                    false => name.to_string(),
                })
                .collect();
            let expansion: Vec<&str> = expansion.iter().map(String::as_str).collect();
            grammar.rule_to_rules(rule, &expansion, action);
        }
        Parser {
            lexer,
            grammar: grammar.finish(),
        }
    }

    impl Parser {
        pub fn parse(&self, text: &str) -> Owned {
            let lexemes = lex(&self.lexer, text).unwrap();
            let trees = parse(&self.grammar, &lexemes).unwrap();
            trees[0].as_abstract_syntax_tree().value()
        }
    }
}
