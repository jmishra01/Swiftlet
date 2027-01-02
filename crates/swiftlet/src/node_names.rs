//! Finds out which names the nodes of a tree can have, without parsing anything.
//!
//! Many rules never get a node: those named `_rule`, a `?rule` that always has one child, and a
//! rule whose only child is the node of one of its aliases.

use crate::ast::{ALIAS_SEPARATOR, is_hidden_name};
use crate::grammar::{Algorithm, KeptStrings, Rule};
use crate::lexer::Symbol;
use crate::parser_frontends::GrammarRuntime;
use crate::{Ambiguity, ParserConfig};
use rustc_hash::{FxHashMap, FxHashSet};
use std::collections::BTreeSet;
use std::sync::Arc;

/// A node that a symbol can leave behind.
#[derive(Clone, Eq, Hash, PartialEq)]
enum Node {
    Token,
    /// What a missing `[...]` leaves.
    Missing,
    /// The node of the rules for this symbol.
    Rule(Arc<Symbol>),
}

/// How many nodes a symbol, or several in a row, can stand for. Nothing is set for a rule that
/// cannot match any text, as far as is known.
#[derive(Clone, Default, Eq, PartialEq)]
struct Outcomes {
    none: bool,
    /// The nodes that can be the only one.
    one: FxHashSet<Node>,
    several: bool,
}

impl Outcomes {
    fn none() -> Self {
        Self {
            none: true,
            ..Self::default()
        }
    }

    fn one(node: Node) -> Self {
        Self {
            one: FxHashSet::from_iter([node]),
            ..Self::default()
        }
    }

    fn has_some(&self) -> bool {
        self.several || !self.one.is_empty()
    }

    fn is_possible(&self) -> bool {
        self.none || self.has_some()
    }

    /// Returns the outcomes of `self` followed by `next`.
    fn then(&self, next: &Self) -> Self {
        if !self.is_possible() || !next.is_possible() {
            return Self::default();
        }
        let mut one = FxHashSet::default();
        if next.none {
            one.extend(self.one.iter().cloned());
        }
        if self.none {
            one.extend(next.one.iter().cloned());
        }
        Self {
            none: self.none && next.none,
            one,
            several: self.several || next.several || (self.has_some() && next.has_some()),
        }
    }

    fn add(&mut self, other: Self) {
        self.none |= other.none;
        self.one.extend(other.one);
        self.several |= other.several;
    }
}

/// Returns what `rule` leaves behind if its symbols have the outcomes `children`.
fn reduce(rule: &Rule, children: Outcomes) -> Outcomes {
    if is_hidden_name(rule.origin.as_str()) {
        return children;
    }
    let aliases = rule.rule_option.alias_rule().unwrap_or_default();
    let is_inlined = |node: &Node| {
        rule.is_expand()
            || matches!(node, Node::Rule(name) if aliases.iter().any(|alias| alias == name.as_str()))
    };
    let mut needs_node = children.none || children.several;
    let mut result = Outcomes::default();
    for node in children.one {
        if is_inlined(&node) {
            result.one.insert(node);
        } else {
            needs_node = true;
        }
    }
    if needs_node {
        result.one.insert(Node::Rule(rule.origin.clone()));
    }
    result
}

/// The symbol of a rule. For a helper, also the strings that the rule using it keeps: they decide
/// what the helper leaves behind.
type Place = (Arc<Symbol>, KeptStrings);

/// Returns the place of `symbol` in a rule that keeps the strings `kept`.
fn place(grammar: &GrammarRuntime, symbol: &Arc<Symbol>, kept: &KeptStrings) -> Place {
    let is_helper = grammar
        .get_parser()
        .get_expansion(symbol)
        .and_then(|rules| rules.first())
        .is_some_and(|rule| rule.rule_option.is_helper());
    let kept = if is_helper { kept } else { &KeptStrings::None };
    (symbol.clone(), kept.clone())
}

/// Returns the strings that `rule` keeps in this place.
fn kept_strings<'r>(rule: &'r Rule, place: &'r Place) -> &'r KeptStrings {
    if rule.rule_option.is_helper() {
        &place.1
    } else {
        rule.rule_option.kept_strings()
    }
}

/// Returns the rules that a text can use, with the places where it can use them.
fn reachable_rules(grammar: &GrammarRuntime, start: Place) -> Vec<(Place, Arc<Rule>)> {
    let mut seen = FxHashSet::from_iter([start.clone()]);
    let mut pending = vec![start];
    let mut found = Vec::new();
    while let Some(origin) = pending.pop() {
        for rule in grammar
            .get_parser()
            .get_expansion(&origin.0)
            .into_iter()
            .flatten()
        {
            let kept = kept_strings(rule, &origin);
            for symbol in rule.expansion.iter().filter(|sym| !sym.is_terminal()) {
                let place = place(grammar, symbol, kept);
                if seen.insert(place.clone()) {
                    pending.push(place);
                }
            }
            found.push((origin.clone(), rule.clone()));
        }
    }
    found
}

/// Returns the names that nodes can have in the trees of a parser with this configuration.
pub(crate) fn node_names(grammar: &GrammarRuntime, config: &ParserConfig) -> BTreeSet<String> {
    let start = Arc::new(Symbol::NonTerminal(config.start.as_str().into()));
    let start = place(grammar, &start, &KeptStrings::None);
    let rules = reachable_rules(grammar, start.clone());
    let leaves_token = |terminal: &Arc<Symbol>, kept: &KeptStrings| {
        !is_hidden_name(terminal.as_str())
            && (kept.keeps(terminal)
                || !grammar
                    .get_lexer()
                    .get_terminal_def(terminal)
                    .is_some_and(|def| config.drops(def)))
    };

    // The outcomes of a rule depend on those of others, so repeat until nothing is added.
    let mut outcomes: FxHashMap<Place, Outcomes> = FxHashMap::default();
    let mut changed = true;
    while changed {
        changed = false;
        for (origin, rule) in &rules {
            let kept = kept_strings(rule, origin);
            let mut children = Outcomes::none();
            for symbol in &rule.expansion {
                let next = if !symbol.is_terminal() {
                    outcomes
                        .get(&place(grammar, symbol, kept))
                        .cloned()
                        .unwrap_or_default()
                } else if leaves_token(symbol, kept) {
                    Outcomes::one(Node::Token)
                } else {
                    Outcomes::none()
                };
                children = children.then(&next);
            }
            for _ in &rule.missing {
                children = children.then(&Outcomes::one(Node::Missing));
            }
            let known = outcomes.entry(origin.clone()).or_default();
            let before = known.clone();
            known.add(reduce(rule, children));
            changed |= *known != before;
        }
    }

    let mut names: BTreeSet<String> = outcomes
        .iter()
        .filter(|((symbol, _), found)| {
            !is_hidden_name(symbol.as_str()) && found.one.contains(&Node::Rule(Arc::clone(symbol)))
        })
        .map(|((symbol, _), _)| {
            let name = symbol.as_str();
            name.split(ALIAS_SEPARATOR)
                .next()
                .unwrap_or(name)
                .to_string()
        })
        .collect();
    let is_earley = matches!(config.algorithm, Algorithm::Earley);
    // A hidden start rule still gets a node if it is needed as the root.
    if let Some(root) = outcomes.get(&start)
        && is_hidden_name(&config.start)
        && (root.none || root.several || (!is_earley && root.is_possible()))
    {
        names.insert(config.start.clone());
    }
    if is_earley && matches!(config.ambiguity, Ambiguity::Explicit) {
        names.insert("_ambiguity".to_string());
    }
    names
}
