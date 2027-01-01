use crate::ast::Ast;
use crate::error::SwiftletError;
use crate::lexer::Tokenizer;

pub mod clr;
pub mod earley;
mod earley_chart;
mod earley_steps;
mod labels;
pub mod lalr;
mod lalr_conflicts;
mod lost_texts;
pub(crate) mod lr;
mod lr_grammar;
mod lr_priorities;
pub(crate) mod lr_table;
mod memory;
mod utils;

/// Common interface implemented by concrete parser backends.
pub trait ParserBackend {
    /// Returns an error if the grammar does not suit this backend.
    fn check(&self) -> Result<(), SwiftletError> {
        Ok(())
    }

    /// Parses token stream into AST.
    fn parse(&self, token: &mut Tokenizer) -> Result<Ast, SwiftletError>;
}
