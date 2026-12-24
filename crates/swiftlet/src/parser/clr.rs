use crate::error::SwiftletError;
use crate::{
    ParserConfig,
    ast::Ast,
    grammar::Rule,
    lexer::{Symbol, Tokenizer},
    non_terms,
    parser::ParserBackend,
    parser::lr::{
        Action, GoTo, LrParser, ParseAction, SymbolMap, get_last_symbol, nullable_set, setup,
    },
    parser::utils::{ROOT_RULE, dot_state},
    parser_frontends::GrammarRuntime,
};
use indexmap::IndexSet;
use rustc_hash::{FxHashMap, FxHashSet};
use std::fmt::Display;
use std::iter::Iterator;
use std::sync::Arc;

// Type Alias
pub(crate) type SymbolSet = IndexSet<Arc<Symbol>>;
pub(crate) type ItemSet = FxHashSet<Arc<ClrItem>>;
pub(crate) type VecItemSet = Vec<ItemSet>;
pub(crate) type First = FxHashMap<Arc<Symbol>, SymbolSet>;
type ItemSetKey = Vec<(usize, usize, bool, String)>;

/// Represents a CLR item with a lookahead symbol.
#[derive(Eq, Hash, PartialEq, Debug)]
pub(crate) struct ClrItem {
    pub(crate) rule_id: usize,
    pub(crate) dot: usize,
    pub(crate) rule: Arc<Rule>,
    pub(crate) lookahead: Arc<Symbol>,
}

impl ClrItem {
    /// Creates an LR item with lookahead.
    fn new(rule_id: usize, dot: usize, rule: Arc<Rule>, lookahead: Arc<Symbol>) -> ClrItem {
        ClrItem {
            rule_id,
            dot,
            rule,
            lookahead,
        }
    }

    /// Returns whether dot is at rule end.
    pub(crate) fn is_complete(&self) -> bool {
        self.dot == self.rule.len()
    }

    /// Returns whether `symbol` is the next expected symbol.
    pub(crate) fn is_next_symbol(&self, symbol: &Arc<Symbol>) -> bool {
        if self.is_complete() {
            return false;
        }
        self.rule.expansion[self.dot] == *symbol
    }

    /// Returns next symbol after dot.
    pub(crate) fn next_symbol(&self) -> Option<&Arc<Symbol>> {
        if self.is_complete() {
            return None;
        }
        Some(&self.rule.expansion[self.dot])
    }

    /// Returns a new item with dot advanced by one.
    fn move_dot(&self) -> Option<Self> {
        if self.is_complete() {
            return None;
        }
        Some(ClrItem::new(
            self.rule_id,
            self.dot + 1,
            self.rule.clone(),
            self.lookahead.clone(),
        ))
    }
}

impl Display for ClrItem {
    /// Formats item as `rule_id; A -> alpha ● beta ; lookahead`.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let (rule, before_dot, after_dot) = dot_state(&self.rule, self.dot);
        write!(
            f,
            "{:>3}; {} -> {} ● {} ; {}",
            self.rule_id,
            rule,
            before_dot,
            after_dot,
            self.lookahead.as_ref().as_str()
        )
    }
}

/// Creates a stable comparison key for an item set.
fn item_set_key(items: &ItemSet) -> ItemSetKey {
    let mut key = items
        .iter()
        .map(|item| {
            (
                item.rule_id,
                item.dot,
                item.lookahead.is_terminal(),
                item.lookahead.as_ref().as_str().to_string(),
            )
        })
        .collect::<Vec<_>>();
    key.sort_unstable();
    key
}

/// What the construction of canonical LR(1) item sets needs to know about the grammar.
pub(crate) struct ClrGrammar {
    rules: Vec<Arc<Rule>>,
    mapped: SymbolMap,
    first: First,
    nullable: FxHashSet<Arc<Symbol>>,
}

impl ClrGrammar {
    pub(crate) fn new(parser_frontend: Arc<GrammarRuntime>, start: Arc<Symbol>) -> Self {
        let (rules, mapped) = setup(parser_frontend, start);
        let nullable = nullable_set(&rules);
        let first = first_set(&rules, &nullable);
        Self {
            rules,
            mapped,
            first,
            nullable,
        }
    }
}

/// Canonical LR parser with precomputed ACTION and GOTO tables.
pub struct ClrParser {
    lr: LrParser,
}

impl ClrParser {
    /// Creates a CLR parser and builds canonical items plus ACTION/GOTO tables.
    pub(crate) fn new(
        parser_frontend: Arc<GrammarRuntime>,
        parser_conf: Arc<ParserConfig>,
    ) -> ClrParser {
        let grammar = ClrGrammar::new(parser_frontend.clone(), non_terms!(parser_conf.start));

        #[cfg(feature = "debug")]
        if parser_conf.debug {
            debug_first_set(&grammar.first);
        }

        let (canonical_items, transitions) = canonical_items(&grammar);

        #[cfg(feature = "debug")]
        if parser_conf.debug {
            debug_canonical_and_transtion_sets(&canonical_items, &transitions);
        }

        let (action, goto) = action_and_goto_tables(&canonical_items, &transitions);
        ClrParser {
            lr: LrParser::new(
                parser_frontend,
                parser_conf,
                grammar.rules,
                action,
                goto,
                true,
            ),
        }
    }
}

impl ClrParser {
    /// Creates the parser from finished tables.
    pub(crate) fn from_tables(lr: LrParser) -> Self {
        Self { lr }
    }

    /// Returns the table-driven parser.
    pub(crate) fn tables(&self) -> &LrParser {
        &self.lr
    }
}

impl ParserBackend for ClrParser {
    fn get_parser_frontend(&self) -> &Arc<GrammarRuntime> {
        self.lr.get_parser_frontend()
    }

    fn check(&self) -> Result<(), SwiftletError> {
        self.lr.check()
    }

    fn parse(&self, tokenizer: &mut Tokenizer) -> Result<Ast, SwiftletError> {
        self.lr.parse(tokenizer)
    }
}

/// Builds ACTION and GOTO tables from canonical items and transitions.
fn action_and_goto_tables(canonical_items: &VecItemSet, transition: &GoTo) -> (Action, GoTo) {
    let mut action: Action = FxHashMap::default();
    let mut goto: GoTo = FxHashMap::default();

    for (index, item) in canonical_items.iter().enumerate() {
        for it in item.iter() {
            if it.is_complete() {
                if it.rule.origin == non_terms!(ROOT_RULE) {
                    action
                        .entry((index, get_last_symbol()))
                        .or_default()
                        .insert(ParseAction::Accepted);
                } else {
                    action
                        .entry((index, it.lookahead.clone()))
                        .or_default()
                        .insert(ParseAction::Reduce(it.rule_id));
                }
            } else if let Some(next_symbol) = it.next_symbol()
                && let Some(transition_index) = transition.get(&(index, next_symbol.clone()))
            {
                if next_symbol.is_terminal() {
                    action
                        .entry((index, next_symbol.clone()))
                        .or_default()
                        .insert(ParseAction::Shift(*transition_index));
                } else {
                    goto.insert((index, next_symbol.clone()), *transition_index);
                }
            }
        }
    }

    (action, goto)
}

/// Computes closure for an item set and collects next transition symbols.
pub(crate) fn closure(
    grammar: &ClrGrammar,
    it_item: impl Iterator<Item = Arc<ClrItem>>,
) -> (ItemSet, SymbolSet) {
    let mut next_symbols: SymbolSet = IndexSet::new();
    let mut items: ItemSet = FxHashSet::default();
    let mut worklist = Vec::new();

    for item in it_item {
        if items.insert(item.clone()) {
            worklist.push(item);
        }
    }

    while let Some(item) = worklist.pop() {
        if item.is_complete() {
            continue;
        }

        let next_symbol = item.next_symbol().unwrap();
        next_symbols.insert(next_symbol.clone());

        if !next_symbol.is_terminal()
            && let Some(productions) = grammar.mapped.get(next_symbol)
        {
            // FIRST of everything after the symbol; the item's own lookahead shows through when
            // all of it can be empty.
            let mut lookahead = SymbolSet::new();
            let mut rest_is_nullable = true;
            for symbol in &item.rule.expansion[item.dot + 1..] {
                if let Some(first) = grammar.first.get(symbol) {
                    lookahead.extend(first.iter().cloned());
                }
                if !grammar.nullable.contains(symbol) {
                    rest_is_nullable = false;
                    break;
                }
            }
            if rest_is_nullable {
                lookahead.insert(item.lookahead.clone());
            }

            for (index, rule) in productions.iter() {
                for lh in lookahead.iter() {
                    let next_item = Arc::new(ClrItem::new(*index, 0, rule.clone(), lh.clone()));
                    if items.insert(next_item.clone()) {
                        worklist.push(next_item);
                    }
                }
            }
        }
    }
    (items, next_symbols)
}

/// Expands canonical LR item sets recursively and records transitions.
fn find_canonical_items(
    grammar: &ClrGrammar,
    canonical_items: &mut VecItemSet,
    canonical_index: &mut FxHashMap<ItemSetKey, usize>,
    next_symbols_by_index: &mut Vec<SymbolSet>,
    transitions: &mut GoTo,
) {
    let mut pending = vec![0usize];

    while let Some(item_index) = pending.pop() {
        let symbols: Vec<Arc<Symbol>> = next_symbols_by_index[item_index].iter().cloned().collect();

        for symbol in &symbols {
            let moved_items: Vec<Arc<ClrItem>> = canonical_items[item_index]
                .iter()
                .filter(|x1| x1.is_next_symbol(symbol))
                .map(|x2| Arc::new(x2.move_dot().unwrap()))
                .collect();

            let (next_canonical_item, next_list_of_next_symbols) =
                closure(grammar, moved_items.into_iter());
            if next_canonical_item.is_empty() {
                continue;
            }

            let key = item_set_key(&next_canonical_item);
            let next_item_index = if let Some(existing_index) = canonical_index.get(&key) {
                *existing_index
            } else {
                let next_item_index = canonical_items.len();
                canonical_items.push(next_canonical_item);
                next_symbols_by_index.push(next_list_of_next_symbols);
                canonical_index.insert(key, next_item_index);
                pending.push(next_item_index);
                next_item_index
            };
            transitions.insert((item_index, symbol.clone()), next_item_index);
        }
    }
}

/// Builds canonical collection of LR(1) item sets and transition graph.
pub(crate) fn canonical_items(grammar: &ClrGrammar) -> (VecItemSet, GoTo) {
    // Augmented grammar
    let first_items = [Arc::new(ClrItem::new(
        grammar.rules.len() - 1,
        0,
        grammar.rules.iter().last().unwrap().clone(),
        get_last_symbol(),
    ))];

    let (first_items, list_of_next_symbols) = closure(grammar, first_items.iter().cloned());

    let mut canonical_items: VecItemSet = Vec::from([first_items.clone()]);
    let mut canonical_index: FxHashMap<ItemSetKey, usize> =
        FxHashMap::from_iter([(item_set_key(&first_items), 0usize)]);
    let mut next_symbols_by_index = vec![list_of_next_symbols];
    let mut transitions: GoTo = FxHashMap::default();

    find_canonical_items(
        grammar,
        &mut canonical_items,
        &mut canonical_index,
        &mut next_symbols_by_index,
        &mut transitions,
    );

    (canonical_items, transitions)
}

/// Computes FIRST sets used during CLR closure expansion.
pub(crate) fn first_set(rules: &[Arc<Rule>], nullable: &FxHashSet<Arc<Symbol>>) -> First {
    let mut first: First = FxHashMap::default();
    for rule in rules {
        first.entry(rule.origin.clone()).or_default();
        for terminal in rule.expansion.iter().filter(|sym| sym.is_terminal()) {
            first
                .entry(terminal.clone())
                .or_default()
                .insert(terminal.clone());
        }
    }

    let mut added = true;
    while added {
        added = false;
        for rule in rules {
            for symbol in &rule.expansion {
                // Collected first because `symbol` and the origin may be the same key.
                let symbols: Vec<Arc<Symbol>> =
                    first.get(symbol).into_iter().flatten().cloned().collect();
                let origin = first.entry(rule.origin.clone()).or_default();
                let known = origin.len();
                origin.extend(symbols);
                added |= origin.len() > known;
                if !nullable.contains(symbol) {
                    break;
                }
            }
        }
    }
    first
}

// ---------------- CLR Debug ---------------- //
#[cfg(feature = "debug")]
#[inline]
/// Prints FIRST sets for debug tracing.
fn debug_first_set(first: &First) {
    println!("First Set");
    println!("=========");
    for (k, v) in first.iter() {
        println!(
            "\t{:?} => {:?}",
            k.as_ref().as_str(),
            v.iter()
                .map(|x| { x.as_ref().as_str().to_string() })
                .collect::<Vec<String>>()
        );
    }
    println!();
}

/// Prints canonical items and transitions for debug tracing.
#[cfg(feature = "debug")]
#[inline]
fn debug_canonical_and_transtion_sets(canonical_items: &VecItemSet, transitions: &GoTo) {
    println!("Canonical Items:");
    println!("================");
    for (index, items) in canonical_items.iter().enumerate() {
        println!("I-{}:", index);
        for item in items.iter() {
            println!("\t{}", item);
        }
    }
    println!();

    println!("Transitions:");
    println!("============");

    let mut trans = transitions
        .iter()
        .map(|((k1, k2), v)| (k1, k2, v))
        .collect::<Vec<_>>();
    trans.sort_by(|a, b| a.0.cmp(b.0));

    for (index, sym, transition) in trans.iter() {
        println!(
            "\t(I-{:<2}, {}): I-{}",
            index,
            sym.as_ref().as_str(),
            transition
        );
    }
}
// ----------------------------------------------- //
