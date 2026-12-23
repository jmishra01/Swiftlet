//! Generates the parsers of the crates that work ahead of time.

use cfgrammar::yacc::YaccKind;
use rustemo_compiler::{BuilderType, ParserAlgo, Settings};
use std::path::Path;

fn main() {
    let grammars = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/grammars");
    let rustemo = || {
        Settings::new()
            .builder_type(BuilderType::Generic)
            .actions(false)
    };
    rustemo()
        .process_grammar(&grammars.join("rustemo_lr.rustemo"))
        .unwrap();
    rustemo()
        .parser_algo(ParserAlgo::GLR)
        .process_grammar(&grammars.join("rustemo_glr.rustemo"))
        .unwrap();

    lalrpop::process_src().unwrap();

    lrlex::CTLexerBuilder::new()
        .lrpar_config(|parser| {
            parser
                .yacckind(YaccKind::Grmtools)
                .grammar_in_src_dir("grammars/json.y")
                .unwrap()
        })
        .lexer_in_src_dir("grammars/json.l")
        .unwrap()
        .build()
        .unwrap();
}
