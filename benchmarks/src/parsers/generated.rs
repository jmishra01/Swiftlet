//! lalrpop and lrpar, whose build scripts write complete parsers.

use crate::value::Borrowed;
use lrlex::{DefaultLexerTypes, LRNonStreamingLexerDef, lrlex_mod};
use lrpar::lrpar_mod;

lalrpop_util::lalrpop_mod!(
    #[allow(clippy::all)]
    json,
    "/grammars/json.rs"
);
lrlex_mod!("grammars/json.l");
lrpar_mod!("grammars/json.y");

pub use json::ValueParser as LalrpopParser;

pub type LrparLexer = LRNonStreamingLexerDef<DefaultLexerTypes<u32>>;

pub fn lrpar_lexer() -> LrparLexer {
    json_l::lexerdef()
}

pub fn lrpar(lexer: &LrparLexer, text: &'static str) -> Borrowed {
    let (value, errors) = json_y::parse(&lexer.lexer(text));
    assert!(errors.is_empty());
    value.unwrap()
}
