use crate::ast::NodeName;
use crate::grammar::Rule;
use crate::lexer::Symbol;
use std::sync::Arc;

/// A thread's own copy of the names that go into trees. Threads that count references to the same
/// names slow each other down.
pub(crate) struct Labels {
    /// The name of the node that each rule builds.
    pub(crate) rules: Vec<NodeName>,
    pub(crate) terminals: Vec<Arc<Symbol>>,
}

impl Labels {
    /// Copies the names of `rules` and `terminals`, and keeps their order.
    pub(crate) fn new<'a>(
        rules: &[Arc<Rule>],
        terminals: impl IntoIterator<Item = &'a Arc<Symbol>>,
    ) -> Self {
        Self {
            rules: rules
                .iter()
                .map(|rule| NodeName::from(&*rule.origin.node_name()))
                .collect(),
            terminals: terminals
                .into_iter()
                .map(|symbol| Arc::new(Symbol::clone(symbol)))
                .collect(),
        }
    }
}
