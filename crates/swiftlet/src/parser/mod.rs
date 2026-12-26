use crate::ast::Ast;
use crate::error::SwiftletError;
use crate::lexer::Tokenizer;
use crate::parser_frontends::GrammarRuntime;
use std::sync::Arc;

pub mod clr;
pub mod earley;
mod earley_chart;
mod earley_steps;
pub mod lalr;
pub(crate) mod lr;
mod lr_grammar;
pub(crate) mod lr_table;
mod memory;
mod utils;

/// Common interface implemented by concrete parser backends.
pub trait ParserBackend {
    /// Returns a reference to the parser frontend (avoids Arc clone at call site).
    fn get_parser_frontend(&self) -> &Arc<GrammarRuntime>;

    /// Returns an error if the grammar does not suit this backend.
    fn check(&self) -> Result<(), SwiftletError> {
        Ok(())
    }

    /// Parses token stream into AST.
    fn parse(&self, token: &mut Tokenizer) -> Result<Ast, SwiftletError>;
}
