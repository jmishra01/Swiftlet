use crate::grammar::{Precedence, Rule};
use crate::indent::{Indent, LineRules};
use crate::lexer::{LexerConf, Symbol, TerminalDef, Tokenizer};
use rustc_hash::{FxHashMap, FxHashSet};
use std::collections::HashMap;
use std::sync::Arc;

/// Stores grammar rules, ignore directives, and cached rule expansions.
#[derive(Debug)]
pub struct GrammarRules {
    pub(crate) rules: FxHashMap<Arc<Symbol>, Vec<Arc<Rule>>>,
    ignore_symbols: Arc<FxHashSet<Arc<Symbol>>>,
    all_expansions: Vec<Arc<Rule>>,
    /// Terminals listed by `%left` and `%right`.
    precedence: HashMap<Arc<Symbol>, Precedence>,
    indent: Option<Indent>,
    /// Terminals behind which parsing can go on after an error.
    recover: Vec<Arc<Symbol>>,
}

impl GrammarRules {
    /// Creates parser configuration with rule table and ignored terminal names.
    pub fn new(rules: HashMap<Arc<Symbol>, Vec<Arc<Rule>>>, ignores: Vec<String>) -> Self {
        let ignore_symbols = ignores
            .iter()
            .map(|name| Arc::new(Symbol::Terminal(name.clone())))
            .collect::<FxHashSet<_>>();
        // Sorted, so that the same grammar always leads to the same tables.
        let mut names: Vec<_> = rules.keys().collect();
        names.sort_unstable_by_key(|name| name.as_str());
        let all_expansions = names
            .into_iter()
            .flat_map(|name| rules[name].iter().cloned())
            .collect();
        Self {
            rules: rules.into_iter().collect(),
            ignore_symbols: Arc::new(ignore_symbols),
            all_expansions,
            precedence: HashMap::new(),
            indent: None,
            recover: Vec::new(),
        }
    }

    /// Creates the configuration from all rules in the order that tables number them.
    pub(crate) fn from_list(all_expansions: Vec<Arc<Rule>>, ignores: Vec<String>) -> Self {
        let mut rules: FxHashMap<Arc<Symbol>, Vec<Arc<Rule>>> = FxHashMap::default();
        for rule in &all_expansions {
            rules
                .entry(rule.origin.clone())
                .or_default()
                .push(rule.clone());
        }
        Self {
            rules,
            all_expansions,
            ..Self::new(HashMap::new(), ignores)
        }
    }

    /// Sets the precedence of terminals. The rules must have theirs already.
    pub(crate) fn with_precedence(mut self, precedence: HashMap<Arc<Symbol>, Precedence>) -> Self {
        self.precedence = precedence;
        self
    }

    /// Sets what the `%indent` line says.
    pub(crate) fn with_indent(mut self, indent: Option<Indent>) -> Self {
        self.indent = indent;
        self
    }

    /// Returns what the `%indent` line says, if there is one.
    pub(crate) fn indent(&self) -> Option<&Indent> {
        self.indent.as_ref()
    }

    /// Sets the terminals of `%recover`.
    pub(crate) fn with_recover(mut self, recover: Vec<Arc<Symbol>>) -> Self {
        self.recover = recover;
        self
    }

    /// Returns the terminals behind which parsing can go on after an error.
    pub(crate) fn recover(&self) -> &[Arc<Symbol>] {
        &self.recover
    }

    /// Returns the precedence of every terminal that has one.
    pub(crate) fn get_precedence(&self) -> &HashMap<Arc<Symbol>, Precedence> {
        &self.precedence
    }

    /// Returns whether the grammar uses `%left` or `%right`.
    pub(crate) fn uses_precedence(&self) -> bool {
        !self.precedence.is_empty()
    }

    /// Decides between reducing the finished `rule` and shifting the terminal `next`: `true` means
    /// reduce. Returns `None` unless `%left` or `%right` covers both.
    pub(crate) fn prefers_reduce(&self, rule: &Rule, next: &Arc<Symbol>) -> Option<bool> {
        let next = self.precedence.get(next)?;
        Some(rule.precedence?.reduces_before(*next))
    }

    /// Returns cached ignored terminal symbols.
    pub(crate) fn get_ignore_symbols(&self) -> &Arc<FxHashSet<Arc<Symbol>>> {
        &self.ignore_symbols
    }

    /// Checks whether a non-terminal has at least one rule.
    pub fn contains_rule(&self, name: &Arc<Symbol>) -> bool {
        self.rules.contains_key(name)
    }

    /// Appends a rule to the rule table under its origin symbol.
    pub fn add_rules(&mut self, rule: Arc<Rule>) {
        let val = self.rules.entry(rule.origin.clone()).or_default();
        val.push(rule.clone());
        self.all_expansions.push(rule);
    }

    /// Returns an iterator overrule expansions of a symbol.
    ///
    /// Panics if the symbol does not exist in the rule map.
    pub fn next_expansion(&self, name: &Arc<Symbol>) -> impl Iterator<Item = &Arc<Rule>> + '_ {
        self.rules.get(name).unwrap().iter()
    }

    /// Returns all rule expansions from the grammar.
    pub fn get_all_expansion(&self) -> &[Arc<Rule>] {
        &self.all_expansions
    }

    /// Limit on consecutive zero-width tokens, which stops `Z+` from matching nothing forever.
    pub(crate) fn max_empty_matches(&self) -> usize {
        self.all_expansions.iter().map(|rule| rule.len()).sum()
    }

    /// Returns all rules for the specified symbol, if present.
    pub fn get_expansion(&self, key: &Arc<Symbol>) -> Option<&Vec<Arc<Rule>>> {
        self.rules.get(key)
    }
}

/// Bundles lexer and parser configuration for a compiled grammar.
#[derive(Debug)]
pub struct GrammarRuntime {
    lexer: Arc<LexerConf>,
    parser: Arc<GrammarRules>,
    ignore_terminals: Arc<[Arc<TerminalDef>]>,
    /// How to follow the lines of a text, if the grammar uses `%indent`.
    line_rules: Option<Arc<LineRules>>,
}

impl GrammarRuntime {
    /// Creates a parser frontend with lexer and parser configurations.
    pub(crate) fn new(lexer: Arc<LexerConf>, parser: Arc<GrammarRules>) -> Self {
        let ignore_terminals: Arc<[_]> = Arc::from(
            parser
                .get_ignore_symbols()
                .iter()
                .filter_map(|symbol| lexer.get_terminal_def(symbol).cloned())
                .collect::<Vec<_>>(),
        );

        let line_rules = parser
            .indent()
            .and_then(|indent| LineRules::new(indent, &lexer, &ignore_terminals))
            .map(Arc::new);

        Self {
            lexer,
            parser,
            ignore_terminals,
            line_rules,
        }
    }

    /// Returns a tokenizer for `text` using cached ignored terminal symbols.
    pub(crate) fn tokenizer(&self, text: &str) -> Tokenizer {
        let tokenizer = self.lexer.tokenize(text, self.ignore_terminals.clone());
        match &self.line_rules {
            Some(rules) => tokenizer.with_lines(rules),
            None => tokenizer,
        }
    }

    /// Returns a reference to the lexer configuration (avoids Arc clone at call site).
    pub(crate) fn get_lexer(&self) -> &Arc<LexerConf> {
        &self.lexer
    }

    pub(crate) fn ignored_terminals(&self) -> &[Arc<TerminalDef>] {
        &self.ignore_terminals
    }

    /// Returns the parser configuration.
    pub fn get_parser(&self) -> &Arc<GrammarRules> {
        &self.parser
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::grammar::RuleMeta;

    fn sample_rule(origin: &str, expansion: &[&str]) -> Arc<Rule> {
        Arc::new(Rule::new(
            Arc::new(Symbol::NonTerminal(origin.into())),
            expansion
                .iter()
                .map(|x| crate::lexer::get_symbol(x))
                .collect(),
            Arc::new(RuleMeta::default()),
            0,
        ))
    }

    #[test]
    fn parser_conf_crud_and_iteration_work() {
        let start_rule = sample_rule("start", &["expr"]);
        let mut pc = GrammarRules::new(
            HashMap::from([(
                Arc::new(Symbol::NonTerminal("start".into())),
                vec![start_rule],
            )]),
            vec!["WS".to_string()],
        );

        let expr_rule = sample_rule("expr", &["INT"]);
        pc.add_rules(expr_rule.clone());

        let start = Arc::new(Symbol::NonTerminal("start".into()));
        let expr = Arc::new(Symbol::NonTerminal("expr".into()));

        assert!(pc.contains_rule(&start));
        assert!(pc.contains_rule(&expr));
        assert!(
            pc.get_ignore_symbols()
                .contains(&Arc::new(Symbol::Terminal("WS".to_string())))
        );
        assert_eq!(pc.next_expansion(&expr).count(), 1);
        assert_eq!(pc.get_all_expansion().len(), 2);
        assert_eq!(pc.get_expansion(&expr).unwrap().len(), 1);
    }
}
