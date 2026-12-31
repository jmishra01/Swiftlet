use crate::ast::NodeName;
use crate::grammar::Rule;
use crate::lexer::Symbol;
use std::sync::{Arc, Mutex};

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
        // If threads create their names at the same time, names of different threads end up next to
        // each other in memory. Counting references to them then slows the other threads down too.
        static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());
        let _guard = ONE_AT_A_TIME.lock();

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
