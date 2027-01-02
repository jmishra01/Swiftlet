//! The `%recover` directive: tokens that end a part of a text, so that parsing can go on behind
//! them after an error.

use crate::ast::Ast;
use crate::error::SwiftletError;
use crate::grammar::Rule;
use crate::indent::written;
use crate::lexer::{Symbol, TerminalDef};
use crate::transform::{RuleCompiler, children, grammar_error, leaf_text, undefined_terminal};
use std::collections::HashMap;
use std::sync::Arc;

/// Returns the terminals of all `%recover` lines.
pub(crate) fn read(
    declarations: &[&Ast],
    compiler: &mut RuleCompiler,
) -> Result<Vec<Arc<Symbol>>, SwiftletError> {
    let mut symbols: Vec<Arc<Symbol>> = Vec::new();
    for item in declarations.iter().flat_map(|line| children(line)) {
        let symbol = match item.tree_name() {
            Some("string") => compiler.anonymous_terminal(item)?,
            _ => Some(Arc::new(Symbol::Terminal(leaf_text(item).to_string()))),
        };
        let Some(symbol) = symbol else {
            return grammar_error("`%recover` needs terminals that match text.".to_string());
        };
        if !symbols.contains(&symbol) {
            symbols.push(symbol);
        }
    }
    Ok(symbols)
}

/// Rejects terminals that no rule uses, which is likely a mistake.
pub(crate) fn check(
    symbols: &[Arc<Symbol>],
    rules: &HashMap<Arc<Symbol>, Vec<Arc<Rule>>>,
    terminals: &[Arc<TerminalDef>],
    compiler: &RuleCompiler,
) -> Result<(), SwiftletError> {
    for symbol in symbols {
        let mut rules = rules.values().flatten();
        if rules.any(|rule| rule.expansion.contains(symbol)) {
            continue;
        }
        return grammar_error(if terminals.iter().any(|def| def.name == *symbol) {
            format!(
                "`%recover` has {}, but no rule uses it.",
                written(symbol, compiler)
            )
        } else {
            undefined_terminal(symbol.as_str())
        });
    }
    Ok(())
}
