//! Gives the priority of a rule to its parts, such as the group in `x.2: ("a" | "b") "c"`.
//!
//! Such a part is a helper rule, and all rules with the same part share it. CLR and LALR finish the
//! helper before they know which of these rules follows, so it stands for the priorities of all of
//! them. Helpers stay shared, because finishing different ones at the same place would be a
//! conflict, also where a later token decides. Only a helper that is all of a rule, as in
//! `x.2: "a" | "b"`, can be split safely: whoever finishes it finishes the rule too.

use crate::grammar::{Rule, RuleMeta};
use crate::lexer::Symbol;
use rustc_hash::{FxHashMap, FxHashSet};
use std::sync::Arc;

type Helpers = FxHashMap<Arc<Symbol>, Vec<Arc<Rule>>>;

/// Sets the priorities of all helpers in `rules`.
pub(crate) fn pass_on(rules: &mut Vec<Arc<Rule>>) {
    if rules.iter().all(|rule| rule.priority() == 0) {
        return;
    }
    set_priorities(rules);
    if split(rules) {
        set_priorities(rules);
    }
}

fn helpers(rules: &[Arc<Rule>]) -> Helpers {
    let mut helpers = Helpers::default();
    for rule in rules.iter().filter(|rule| rule.rule_option.is_helper()) {
        let productions = helpers.entry(rule.origin.clone()).or_default();
        productions.push(rule.clone());
    }
    helpers
}

/// Gives every helper the lowest and the highest priority of the rules that use it, directly or in
/// other helpers.
fn set_priorities(rules: &mut [Arc<Rule>]) {
    let helpers = helpers(rules);
    let mut found: FxHashMap<&Arc<Symbol>, (usize, usize)> = FxHashMap::default();
    for user in rules.iter().filter(|rule| !rule.rule_option.is_helper()) {
        let priority = user.priority();
        let mut pending = vec![user];
        while let Some(rule) = pending.pop() {
            for symbol in &rule.expansion {
                let Some((symbol, productions)) = helpers.get_key_value(symbol) else {
                    continue;
                };
                let known = found.get(symbol).copied();
                let (lowest, highest) = known.unwrap_or((priority, priority));
                let wider = (lowest.min(priority), highest.max(priority));
                // Otherwise, the helpers in this one have been through the same.
                if known != Some(wider) {
                    found.insert(symbol, wider);
                    pending.extend(productions);
                }
            }
        }
    }
    let metas: FxHashMap<Arc<Symbol>, Arc<RuleMeta>> = found
        .into_iter()
        .map(|(symbol, (lowest, highest))| {
            let meta = RuleMeta::helper_with_priorities(lowest, highest);
            (symbol.clone(), Arc::new(meta))
        })
        .collect();
    for rule in rules {
        if let Some(meta) = metas.get(&rule.origin) {
            Arc::make_mut(rule).rule_option = meta.clone();
        }
    }
}

/// Gives rules whose whole right side is a helper a copy of their own, if rules with different
/// priorities share it. Returns whether there are any.
fn split(rules: &mut Vec<Arc<Rule>>) -> bool {
    let mut helpers = helpers(rules);
    helpers.retain(|helper, productions| {
        let (lowest, highest) = productions[0].rule_option.priorities();
        // A list that repeats itself is not finished together with the rule.
        let mut symbols = productions.iter().flat_map(|rule| &rule.expansion);
        lowest < highest && symbols.all(|symbol| symbol != helper)
    });
    let mut copies = Vec::new();
    let mut known = FxHashSet::default();
    for rule in rules.iter_mut() {
        if rule.rule_option.is_helper() {
            continue;
        }
        let owner = rule.origin.clone();
        let mut pending = Vec::new();
        use_copy(rule, &owner, &helpers, &mut pending);
        while let Some((helper, copy)) = pending.pop() {
            if !known.insert(copy.clone()) {
                continue;
            }
            for production in &helpers[&helper] {
                let mut production = production.clone();
                Arc::make_mut(&mut production).origin = copy.clone();
                use_copy(&mut production, &owner, &helpers, &mut pending);
                copies.push(production);
            }
        }
    }
    let has_copies = !copies.is_empty();
    rules.append(&mut copies);
    has_copies
}

/// Makes `rule` use the copy for `owner`, if it is nothing but one of `helpers`.
fn use_copy(
    rule: &mut Arc<Rule>,
    owner: &Symbol,
    helpers: &Helpers,
    pending: &mut Vec<(Arc<Symbol>, Arc<Symbol>)>,
) {
    let [helper] = rule.expansion.as_slice() else {
        return;
    };
    if !helpers.contains_key(helper) {
        return;
    }
    let helper = helper.clone();
    // No rule in a grammar can have a name with `@`.
    let name = format!("{}@{}", helper.as_str(), owner.as_str());
    let copy = Arc::new(Symbol::NonTerminal(name.as_str().into()));
    Arc::make_mut(rule).expansion = vec![copy.clone()];
    pending.push((helper, copy));
}
