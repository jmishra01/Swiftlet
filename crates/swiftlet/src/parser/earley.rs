use crate::ast::Ast;
use crate::error::{LexerError, SwiftletError};
use crate::grammar::{Rule, RuleMeta};
use crate::lexer::{Symbol, Token, TokenProbe, Tokenizer};
use crate::parser::ParserBackend;
use crate::parser::utils::{ROOT_RULE, dot_state, seq_in_rule_alias};
use crate::parser_frontends::GrammarRuntime;
use crate::{Ambiguity, ParserConfig, non_terms};
use rustc_hash::{FxHashMap, FxHashSet};
use std::collections::BTreeMap;
use std::fmt::{Display, Formatter};
use std::hash::Hash;
use std::iter::Iterator;
use std::rc::Rc;
use std::sync::Arc;

/// Deduplication key for the items of a column, whose end is always the column itself.
/// All grammar `Arc<Rule>`s are interned, so a rule is known by its address.
#[derive(Debug, Clone, Copy, Eq, PartialEq, Hash)]
struct StateCore {
    rule: *const Rule,
    dot: usize,
    start: usize,
}

/// Records how an Earley item are derived; used to reconstruct the AST after parsing.
///
/// This replaces the eager `children: Vec<Ast>` on each item. During parsing, we only
/// store lightweight pointers; the full parse tree is built in one pass at the end.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
enum Backpointer<'a> {
    /// Seed or prediction item (dot = 0).
    Init,
    /// Produced by scanning a terminal; parent item is at `(parent_col, parent_item)`.
    Scan {
        parent_col: usize,
        parent_item: usize,
        token: Arc<Token>,
    },
    /// Produced by completing a non-terminal.
    Complete {
        parent_col: usize,
        parent_item: usize,
        completer_col: usize,
        completer_item: usize,
    },
    /// Produced by a Leo transition: a deterministic right-recursive completion chain was
    /// collapsed into a single step. The skipped intermediate items are reconstructed during
    /// tree building by walking the Leo chain in `chain[leo_col].leo[leo_sym]`.
    Leo {
        /// Column whose Leo map holds the transition for `leo_sym` (= completer's origin).
        leo_col: usize,
        /// Transition symbol (= the completed non-terminal).
        leo_sym: &'a Arc<Symbol>,
        /// The completed item that bottoms out the collapsed chain.
        completer_col: usize,
        completer_item: usize,
    },
}

/// A memoized Leo transition for one `(column, symbol)`.
///
/// `top_*` identifies the single item added to the chart when a completion uses this
/// transition (the topmost item of the collapsed right-recursive chain). `penult_*`
/// locates this level's penult item `[B -> β.A, k]`, which the reconstruction pass uses to
/// rebuild the skipped derivation. Every Leo item in one chain shares the same `top_*`.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
struct LeoItem<'a> {
    top_rule: &'a Arc<Rule>,
    top_origin: usize,
    penult_col: usize,
    penult_item: usize,
}

/// An Earley item with backpointers for deferred AST construction.
///
/// Children are **not** accumulated during parsing. Instead, `backpointers` records
/// how this item was reached, and the full tree is reconstructed in a single
/// post-parse pass -- eliminating the O(n2) child-cloning cascade of the eager approach.
#[derive(Clone, Debug, Eq, PartialEq)]
struct EarleyItem<'a> {
    rule: &'a Arc<Rule>,
    dot: usize,
    start: usize,
    backpointers: Backpointers<'a>,
}

/// The derivations of an item. Nearly every item has just one, which needs no allocation.
#[derive(Clone, Debug, Eq, PartialEq)]
struct Backpointers<'a> {
    first: Backpointer<'a>,
    more: Vec<Backpointer<'a>>,
}

impl<'a> Backpointers<'a> {
    fn new(first: Backpointer<'a>) -> Self {
        Self {
            first,
            more: Vec::new(),
        }
    }

    fn get(&self, index: usize) -> Option<&Backpointer<'a>> {
        match index {
            0 => Some(&self.first),
            _ => self.more.get(index - 1),
        }
    }

    fn iter(&self) -> impl DoubleEndedIterator<Item = &Backpointer<'a>> {
        std::iter::once(&self.first).chain(&self.more)
    }

    /// Makes the derivation at `index` the first one.
    fn prefer(&mut self, index: usize) {
        if index > 0 {
            std::mem::swap(&mut self.first, &mut self.more[index - 1]);
        }
    }
}

struct SymbolTokenState<'a> {
    symbol: &'a Arc<Symbol>,
    probe: TokenProbe,
    state_index: usize,
    priority: isize,
}

/// How completions are recorded.
#[derive(Clone, Copy)]
struct Mode {
    /// Keep only the first derivation of each item.
    resolve: bool,
    /// Allow Leo transitions (they also need `resolve`).
    leo: bool,
}

/// One step of rebuilding the tree from backpointers.
///
/// Steps work on a stack of values: node sequences, or lists of them in explicit mode.
enum BuildTask<'c> {
    /// Push the sequence of the item at `(column, index)`.
    Item(usize, usize),
    /// Push an empty sequence.
    Empty,
    /// Append a token to the top value.
    Token(Arc<Token>),
    /// Take the top two values: the children of `parent` so far, and those of the completed
    /// `rule`, which are added to them. `swapped` means that `parent` is on top.
    Attach {
        rule: &'c Rule,
        parent: &'c Rule,
        swapped: bool,
    },
    /// Add the derivations in the top value to the value below (explicit mode).
    Merge,
    /// Mark an item as finished (explicit mode).
    Leave(usize, usize),
}

/// Chart column for the deferred Earley parser.
#[derive(Clone, Default)]
struct ChartColumn<'a> {
    items: Vec<EarleyItem<'a>>,
    /// Position of each item, for columns with more than `SMALL` items.
    index: FxHashMap<StateCore, usize>,
    /// What the column knows about each non-terminal.
    symbols: Vec<SymbolEntry<'a>>,
    /// Position of each non-terminal in `symbols`, if there are more than `SMALL`.
    symbol_index: FxHashMap<&'a Arc<Symbol>, usize>,
}

/// Most columns are so small that searching them is faster than filling a hash table.
const SMALL: usize = 8;

/// What a column knows about one non-terminal.
#[derive(Clone)]
struct SymbolEntry<'a> {
    symbol: &'a Arc<Symbol>,
    /// Items waiting for the non-terminal.
    pending: Vec<usize>,
    /// Whether its rules were added already, which is only needed once per column.
    predicted: bool,
    /// Memoized Leo transition. Populated lazily during completion; consulted again during tree
    /// reconstruction.
    leo: Option<LeoItem<'a>>,
    /// Completed items that matched nothing in this column. Items that start waiting for one
    /// later still have to be advanced over it.
    empty: Vec<usize>,
}

impl<'a> EarleyItem<'a> {
    fn core(&self) -> StateCore {
        StateCore {
            rule: Arc::as_ptr(self.rule),
            dot: self.dot,
            start: self.start,
        }
    }

    /// Returns whether the state has consumed the full rule expansion.
    #[inline(always)]
    fn is_complete(&self) -> bool {
        self.dot == self.rule.len()
    }

    /// Returns the next expected symbol, if any.
    #[inline(always)]
    fn next_symbol(&self) -> Option<&'a Arc<Symbol>> {
        self.rule.expansion.get(self.dot)
    }
}

impl Display for EarleyItem<'_> {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        let (rule, before_dot, after_dot) = dot_state(self.rule, self.dot);
        write!(f, "{rule} -> {before_dot} ● {after_dot}")
    }
}

impl<'a> ChartColumn<'a> {
    fn new() -> Self {
        Self::default()
    }

    fn find(&self, core: StateCore) -> Option<usize> {
        if self.items.len() > SMALL {
            return self.index.get(&core).copied();
        }
        self.items.iter().position(|item| item.core() == core)
    }

    fn position(&self, symbol: &Arc<Symbol>) -> Option<usize> {
        if self.symbols.len() > SMALL {
            return self.symbol_index.get(symbol).copied();
        }
        self.symbols.iter().position(|entry| entry.symbol == symbol)
    }

    fn symbol(&self, symbol: &Arc<Symbol>) -> Option<&SymbolEntry<'a>> {
        self.position(symbol).map(|index| &self.symbols[index])
    }

    fn leo(&self, symbol: &Arc<Symbol>) -> Option<&LeoItem<'a>> {
        self.symbol(symbol)?.leo.as_ref()
    }

    /// Returns what is known about `symbol`, adding an entry if there is none.
    fn symbol_mut(&mut self, symbol: &'a Arc<Symbol>) -> &mut SymbolEntry<'a> {
        let index = self.position(symbol).unwrap_or_else(|| {
            let index = self.symbols.len();
            self.symbols.push(SymbolEntry {
                symbol,
                pending: Vec::new(),
                predicted: false,
                leo: None,
                empty: Vec::new(),
            });
            if index == SMALL {
                let known = self.symbols.iter().enumerate();
                self.symbol_index = known.map(|(index, entry)| (entry.symbol, index)).collect();
            } else if index > SMALL {
                self.symbol_index.insert(symbol, index);
            }
            index
        });
        &mut self.symbols[index]
    }

    /// Inserts `item` into this oclumn, deduplicating by `Statecore`.
    ///
    /// - **Resolve mode**: first derivation wins; duplicate `Statecore`s are dropped.
    /// - **Explicit mode**: new backpointers are merged onto the existing item so all
    ///   derivations remain available for tree reconstruction.
    ///
    /// Returns the item's index if a new slot was created, `None` if merged or dopped.
    fn insert(&mut self, item: EarleyItem<'a>, resolve: bool) -> Option<usize> {
        let core = item.core();

        if let Some(existing) = self.find(core) {
            if !resolve {
                let bp = item.backpointers.first;
                let known = &mut self.items[existing].backpointers;
                // Only an empty completion can be found twice: see `ChartColumn::empty`.
                let is_empty = matches!(
                    bp,
                    Backpointer::Complete { parent_col, completer_col, .. }
                        if parent_col == completer_col
                );
                if !is_empty || !known.iter().any(|other| *other == bp) {
                    known.more.push(bp);
                }
            }
            return None;
        }

        let idx = self.items.len();
        if let Some(symbol) = item.next_symbol()
            && !symbol.is_terminal()
        {
            self.symbol_mut(symbol).pending.push(idx);
        }

        self.items.push(item);
        if idx == SMALL {
            let known = self.items.iter().enumerate();
            self.index = known.map(|(idx, item)| (item.core(), idx)).collect();
        } else if idx > SMALL {
            self.index.insert(core, idx);
        }
        Some(idx)
    }
}

/// Earley parser implementation used for general context-free grammars.
pub struct EarleyParser {
    parser_frontend: Arc<GrammarRuntime>,
    parser_config: Arc<ParserConfig>,
    /// Cached augmented start rule (`$root -> <start>`); avoids allocation on each `parse()` call.
    start_rule: Arc<Rule>,
    /// Whether any rule declares a priority. Choosing by priority needs every derivation, so
    /// grammars without one skip that work.
    uses_priorities: bool,
}

impl EarleyParser {
    pub fn new(parser_frontend: Arc<GrammarRuntime>, parser_config: Arc<ParserConfig>) -> Self {
        let start_rule = Arc::new(Rule::new(
            Arc::new(Symbol::NonTerminal(ROOT_RULE.to_string())),
            vec![non_terms!(parser_config.start)],
            Arc::new(RuleMeta::default()),
            0,
        ));
        let uses_priorities = parser_frontend
            .get_parser()
            .get_all_expansion()
            .iter()
            .any(|rule| rule.rule_option.declared_priority() > 0);
        Self {
            parser_frontend,
            parser_config,
            start_rule,
            uses_priorities,
        }
    }

    /// Prediction: for each rule of `next_symbol`, add a dot-0 item into column `i`.
    ///
    /// Guarded by `ChartColumn::predicted` so each non-terminal is expanded at most once
    /// per column -- subsequent items expecting the same symbol skip rule iteration entirely.
    #[inline(always)]
    fn prediction<'a>(
        &'a self,
        chart: &mut [ChartColumn<'a>],
        next_symbol: &'a Arc<Symbol>,
        i: usize,
        resolve: bool,
    ) {
        // Item 1: skip if this non-terminal was already predicted in this column;
        if std::mem::replace(&mut chart[i].symbol_mut(next_symbol).predicted, true) {
            return;
        }

        // item 3: iterate the grammar rules directly -- no intermediate Vec allocation.
        // `self.parser_frontend` and `chart` are separate memory, so the immutable
        // iterator borrow and the mutable chart borrow can coexist.
        for rule in self
            .parser_frontend
            .get_parser()
            .next_expansion(next_symbol)
        {
            chart[i].insert(
                EarleyItem {
                    rule,
                    dot: 0,
                    start: i,
                    backpointers: Backpointers::new(Backpointer::Init),
                },
                resolve,
            );
        }
    }

    /// Completion: advance all items in `chart[state_start]` that were waiting on the
    /// non-terminal completed by `chart[i].items[item_idx]`.
    #[inline(always)]
    fn complete<'a>(&self, chart: &mut [ChartColumn<'a>], item_idx: usize, i: usize, mode: Mode) {
        let resolve = mode.resolve;
        let state_start = chart[i].items[item_idx].start;
        let completed = chart[i].items[item_idx].rule;
        let rule_origin = &completed.origin;

        // --- Leo fast path -------------------------------------------------------
        // Only in resolve mode (Explicit keeeps every derivation via normal completion),
        // and only for a non-nullable comppleter (`state_start < i`), which guarantees the chain
        // columns are full build and avoids same-column (nullable) hazards.
        //
        // When a deterministic right-recursive chain exists, jump straight to its topmost
        // item in one step instead of walking 0(chain) intermediate completions.
        if mode.leo
            && resolve
            && state_start < i
            && self.ensure_leo(chart, state_start, rule_origin)
            && let Some(leo) = chart[state_start].leo(rule_origin)
        {
            let top_rule = leo.top_rule;
            let top_origin = leo.top_origin;
            let dot = top_rule.len();
            chart[i].insert(
                EarleyItem {
                    rule: top_rule,
                    dot,
                    start: top_origin,
                    backpointers: Backpointers::new(Backpointer::Leo {
                        leo_col: state_start,
                        leo_sym: rule_origin,
                        completer_col: i,
                        completer_item: item_idx,
                    }),
                },
                resolve,
            );
            return;
        }

        if state_start == i {
            chart[i].symbol_mut(rule_origin).empty.push(item_idx);
        }

        let advance = |parent_item: usize, parent: &EarleyItem<'a>| EarleyItem {
            rule: parent.rule,
            dot: parent.dot + 1,
            start: parent.start,
            backpointers: Backpointers::new(Backpointer::Complete {
                parent_col: state_start,
                parent_item,
                completer_col: i,
                completer_item: item_idx,
            }),
        };
        if let Ok([from, column]) = chart.get_disjoint_mut([state_start, i]) {
            for &parent in from
                .symbol(rule_origin)
                .map_or(&[][..], |entry| &entry.pending)
            {
                column.insert(advance(parent, &from.items[parent]), resolve);
            }
        } else {
            // The items are added to the column that they come from.
            let column = &mut chart[i];
            let parents = column
                .symbol(rule_origin)
                .map(|entry| entry.pending.clone());
            for parent in parents.into_iter().flatten() {
                column.insert(advance(parent, &column.items[parent]), resolve);
            }
        }
    }

    /// Advances item `item_idx` over completions of `symbol` that matched nothing and were
    /// processed before the item was added.
    fn skip_empty<'a>(
        &self,
        chart: &mut [ChartColumn<'a>],
        item_idx: usize,
        symbol: &Arc<Symbol>,
        i: usize,
        resolve: bool,
    ) {
        let Some(completers) = chart[i].symbol(symbol).map(|entry| entry.empty.clone()) else {
            return;
        };
        for completer_item in completers {
            let parent = &chart[i].items[item_idx];
            let advanced = EarleyItem {
                rule: parent.rule,
                dot: parent.dot + 1,
                start: parent.start,
                backpointers: Backpointers::new(Backpointer::Complete {
                    parent_col: i,
                    parent_item: item_idx,
                    completer_col: i,
                    completer_item,
                }),
            };
            chart[i].insert(advanced, resolve);
        }
    }

    /// Ensures a Leo transition for `(j, a)` is computed and memoized, returning whether one exists. A Leo transition
    /// exists only for a *deterministic right recursion*: at each level there must be exactly one
    /// item waiting on the transition symbol, and that item must be a penult (`A` is its final symbol,
    /// so advancing completes it).
    ///
    /// Implemented iteratively (no recursion) so arbitrarily deep right-recursive chains
    /// cannot overflow the stack. Every level walked shares the same topmost item, so the
    /// whole deterministic chain is memoized in one pass -- giving amortized O(n) total.
    fn ensure_leo<'a>(&self, chart: &mut [ChartColumn<'a>], j: usize, a: &'a Arc<Symbol>) -> bool {
        if chart[j].leo(a).is_some() {
            return true;
        }

        // Walk up the deterministic penult chain, recording each level to memoize.
        let mut path: Vec<(usize, &'a Arc<Symbol>, usize)> = Vec::new();
        let mut visited: FxHashSet<(usize, &Arc<Symbol>)> = FxHashSet::default();
        let mut cur_col = j;
        let mut cur_sym = a;

        // The topmost item, set either by inheriting an existing Leo item (Some) or, when the
        // chain ends at an undetermined level, by advancing the last collected penult (None).
        let inherited: Option<(&'a Arc<Rule>, usize)> = loop {
            if let Some(leo) = chart[cur_col].leo(cur_sym) {
                break Some((leo.top_rule, leo.top_origin));
            }

            if !visited.insert((cur_col, cur_sym)) {
                // Unit-production cycle -- stop to avoid looping; chain ends here.
                break None;
            }
            // Unique item waiting on `cur_sym` in this column?
            let pi = match chart[cur_col].symbol(cur_sym) {
                Some(entry) if entry.pending.len() == 1 => entry.pending[0],
                _ => break None,
            };
            let (dot, len, start, origin) = {
                let it = &chart[cur_col].items[pi];
                (it.dot, it.rule.len(), it.start, &it.rule.origin)
            };
            // Penult check: The transition symbol must be the rule's final symbol.
            if dot + 1 != len {
                break None;
            }
            path.push((cur_col, cur_sym, pi));
            cur_col = start;
            cur_sym = origin;
        };

        if path.is_empty() {
            return false;
        }

        // Resolve the shared topmost item.
        let (top_rule, top_origin) = match inherited {
            Some(top) => top,
            None => {
                let (lc, _, lpi) = path.last().unwrap();
                let it = &chart[*lc].items[*lpi];
                (it.rule, it.start)
            }
        };

        for (col, sym, pi) in path {
            chart[col].symbol_mut(sym).leo = Some(LeoItem {
                top_rule,
                top_origin,
                penult_col: col,
                penult_item: pi,
            });
        }
        true
    }

    /// Scan: advance the item waiting for `candidate` in column `col` into column `target`.
    #[inline(always)]
    fn scan<'a>(
        &self,
        chart: &mut [ChartColumn<'a>],
        tokenizer: &Tokenizer,
        candidate: &SymbolTokenState<'a>,
        col: usize,
        target: usize,
        resolve: bool,
    ) {
        let probe = candidate.probe;
        let parent = &chart[col].items[candidate.state_index];
        let advanced = EarleyItem {
            rule: parent.rule,
            dot: parent.dot + 1,
            start: parent.start,
            backpointers: Backpointers::new(Backpointer::Scan {
                parent_col: col,
                parent_item: candidate.state_index,
                token: tokenizer.build_token(
                    probe.start,
                    probe.next_start,
                    probe.line,
                    candidate.symbol,
                ),
            }),
        };
        chart[target].insert(advanced, resolve);
    }

    // -- Tree reconstruction --------------------------------------------------------

    /// Returns the sequence of AST nodes for `rule.expansion[0..dot]` of an item,
    /// following the **first** backpointer (used in resolve / single-derivation mode).
    ///
    /// Works through an explicit task stack, so deeply nested input cannot overflow the
    /// call stack.
    fn build_sequence<'c>(
        &self,
        chart: &'c [ChartColumn<'c>],
        col: usize,
        item_idx: usize,
    ) -> Vec<Ast> {
        let mut tasks = vec![BuildTask::Item(col, item_idx)];
        let mut values: Vec<Vec<Ast>> = Vec::new();

        while let Some(task) = tasks.pop() {
            match task {
                BuildTask::Item(col, item_idx) => {
                    let backpointers = &chart[col].items[item_idx].backpointers;
                    self.expand(chart, &backpointers.first, &mut tasks);
                }
                BuildTask::Empty => values.push(vec![]),
                BuildTask::Token(token) => {
                    if let Some(seq) = values.last_mut() {
                        seq.push(Ast::Token(token));
                    }
                }
                BuildTask::Attach {
                    rule,
                    parent,
                    swapped,
                } => {
                    let second = values.pop().unwrap_or_default();
                    let first = values.pop().unwrap_or_default();
                    let (mut head, seq) = if swapped {
                        (second, first)
                    } else {
                        (first, second)
                    };
                    self.attach(&mut head, rule, seq, parent);
                    values.push(head);
                }
                BuildTask::Merge | BuildTask::Leave(..) => {}
            }
        }
        values.pop().unwrap_or_default()
    }

    /// Queues the tasks that rebuild one derivation. Tasks run last-in, first-out.
    fn expand<'c>(
        &self,
        chart: &'c [ChartColumn<'c>],
        backpointer: &Backpointer<'c>,
        tasks: &mut Vec<BuildTask<'c>>,
    ) {
        match backpointer {
            Backpointer::Init => tasks.push(BuildTask::Empty),
            Backpointer::Scan {
                parent_col,
                parent_item,
                token,
            } => {
                // Precomputed flag avoids two starts_with calls per token.
                if !token.terminal_is_hidden {
                    tasks.push(BuildTask::Token(token.clone()));
                }
                tasks.push(BuildTask::Item(*parent_col, *parent_item));
            }
            Backpointer::Complete {
                parent_col,
                parent_item,
                completer_col,
                completer_item,
            } => {
                tasks.push(BuildTask::Attach {
                    rule: chart[*completer_col].items[*completer_item].rule,
                    parent: chart[*parent_col].items[*parent_item].rule,
                    swapped: false,
                });
                tasks.push(BuildTask::Item(*completer_col, *completer_item));
                tasks.push(BuildTask::Item(*parent_col, *parent_item));
            }
            Backpointer::Leo {
                leo_col,
                leo_sym,
                completer_col,
                completer_item,
            } => {
                // Rebuild the skipped completions bottom-up: each level wraps the one below as
                // its trailing child.
                let start = tasks.len();
                let mut rule = chart[*completer_col].items[*completer_item].rule;
                tasks.push(BuildTask::Item(*completer_col, *completer_item));
                for (col, item) in Self::leo_chain(chart, *leo_col, leo_sym) {
                    let parent = chart[col].items[item].rule;
                    tasks.push(BuildTask::Item(col, item));
                    tasks.push(BuildTask::Attach {
                        rule,
                        parent,
                        swapped: true,
                    });
                    rule = parent;
                }
                tasks[start..].reverse();
            }
        }
    }

    /// Collects the penult items of a Leo chain bottom->top, following the same links as
    /// `ensure_leo`.
    fn leo_chain(
        chart: &[ChartColumn],
        leo_col: usize,
        leo_sym: &Arc<Symbol>,
    ) -> Vec<(usize, usize)> {
        let mut chain: Vec<(usize, usize)> = Vec::new();
        let mut next = chart[leo_col].leo(leo_sym);
        while let Some(leo) = next {
            chain.push((leo.penult_col, leo.penult_item));
            let penult = &chart[leo.penult_col].items[leo.penult_item];
            next = chart[penult.start].leo(&penult.rule.origin);
        }
        chain
    }

    /// Adds what a completed `rule` with the children `seq` contributes to the children of
    /// `parent`: a node, or only `seq` if the rule is hidden, expanded or aliased.
    fn attach(&self, children: &mut Vec<Ast>, rule: &Rule, seq: Vec<Ast>, parent: &Rule) {
        let is_inlined = rule.is_hidden
            || (parent.expand && rule.origin == parent.origin)
            || (seq.len() == 1 && rule.expand)
            || seq_in_rule_alias(rule, &seq);
        if !is_inlined {
            children.push(Ast::Tree(rule.origin.get_value(), seq));
        } else if children.is_empty() {
            *children = seq;
        } else {
            children.extend(seq);
        }
    }

    /// Counts how often each item below `root` is used by the derivations of other items.
    fn count_uses(chart: &[ChartColumn], root: (usize, usize)) -> FxHashMap<(usize, usize), usize> {
        let mut uses = FxHashMap::from_iter([(root, 1)]);
        let mut pending = vec![root];
        while let Some((col, item)) = pending.pop() {
            for backpointer in chart[col].items[item].backpointers.iter() {
                let parts = match backpointer {
                    // Leo items only exist when a single derivation is kept.
                    Backpointer::Init | Backpointer::Leo { .. } => [None, None],
                    Backpointer::Scan {
                        parent_col,
                        parent_item,
                        ..
                    } => [Some((*parent_col, *parent_item)), None],
                    Backpointer::Complete {
                        parent_col,
                        parent_item,
                        completer_col,
                        completer_item,
                    } => [
                        Some((*parent_col, *parent_item)),
                        Some((*completer_col, *completer_item)),
                    ],
                };
                for part in parts.into_iter().flatten() {
                    let count = uses.entry(part).or_insert(0);
                    *count += 1;
                    if *count == 1 {
                        pending.push(part);
                    }
                }
            }
        }
        uses
    }

    /// Like `build_sequence` but returns **every** derivation (for `Ambiguity::Explicit`).
    ///
    /// A cyclic grammar such as `start: start | "x"` has infinitely many derivations. A
    /// derivation that contains itself is left out, which keeps the result finite.
    ///
    /// The derivations of an item that is used more than once are built once and then shared.
    fn build_all_sequence<'c>(
        &self,
        chart: &'c [ChartColumn<'c>],
        col: usize,
        item_idx: usize,
    ) -> Vec<Vec<Ast>> {
        let mut tasks = vec![BuildTask::Item(col, item_idx)];
        let mut values: Vec<Rc<Vec<Vec<Ast>>>> = Vec::new();
        let mut uses = Self::count_uses(chart, (col, item_idx));
        let mut finished: FxHashMap<(usize, usize), Rc<Vec<Vec<Ast>>>> = FxHashMap::default();
        // Items being built, with the value of `cycles` when they were started.
        let mut active: FxHashMap<(usize, usize), usize> = FxHashMap::default();
        // Number of derivations left out so far for containing themselves.
        let mut cycles = 0_usize;

        while let Some(task) = tasks.pop() {
            match task {
                BuildTask::Item(col, item_idx) => {
                    let key = (col, item_idx);
                    let left = uses.get_mut(&key).map_or(0, |left| {
                        *left = left.saturating_sub(1);
                        *left
                    });
                    // Taking it out on the last use saves a copy.
                    let shared = if left == 0 {
                        finished.remove(&key)
                    } else {
                        finished.get(&key).cloned()
                    };
                    if let Some(shared) = shared {
                        values.push(shared);
                        continue;
                    }
                    values.push(Rc::default());
                    if active.contains_key(&key) {
                        cycles += 1;
                        continue;
                    }
                    active.insert(key, cycles);
                    tasks.push(BuildTask::Leave(col, item_idx));
                    for backpointer in chart[col].items[item_idx].backpointers.iter().rev() {
                        tasks.push(BuildTask::Merge);
                        self.expand(chart, backpointer, &mut tasks);
                    }
                }
                BuildTask::Leave(col, item_idx) => {
                    let key = (col, item_idx);
                    // If something was left out, the result depends on where the item is used.
                    if active.remove(&key) == Some(cycles)
                        && uses.get(&key).is_some_and(|left| *left > 0)
                        && let Some(value) = values.last()
                    {
                        finished.insert(key, value.clone());
                    }
                }
                BuildTask::Empty => values.push(Rc::new(vec![vec![]])),
                BuildTask::Merge => {
                    let derivations = values.pop().unwrap_or_default();
                    if let Some(all) = values.last_mut() {
                        if all.is_empty() {
                            *all = derivations;
                        } else {
                            Rc::make_mut(all).extend(Rc::unwrap_or_clone(derivations));
                        }
                    }
                }
                BuildTask::Token(token) => {
                    if let Some(all) = values.last_mut() {
                        for seq in Rc::make_mut(all) {
                            seq.push(Ast::Token(token.clone()));
                        }
                    }
                }
                BuildTask::Attach {
                    rule,
                    parent,
                    swapped,
                } => {
                    let second = values.pop().unwrap_or_default();
                    let first = values.pop().unwrap_or_default();
                    let (heads, seqs) = if swapped {
                        (second, first)
                    } else {
                        (first, second)
                    };
                    let tails: Vec<Vec<Ast>> = Rc::unwrap_or_clone(seqs)
                        .into_iter()
                        .map(|seq| {
                            let mut tail = Vec::new();
                            self.attach(&mut tail, rule, seq, parent);
                            tail
                        })
                        .collect();
                    let joined = if heads.len() == 1 && tails.len() == 1 {
                        let mut heads = Rc::unwrap_or_clone(heads);
                        heads[0].extend(tails.into_iter().flatten());
                        heads
                    } else {
                        let mut joined = Vec::with_capacity(heads.len() * tails.len());
                        for head in heads.iter() {
                            for tail in tails.iter() {
                                joined.push(head.iter().chain(tail).cloned().collect());
                            }
                        }
                        joined
                    };
                    values.push(Rc::new(joined));
                }
            }
        }
        Rc::unwrap_or_clone(values.pop().unwrap_or_default())
    }

    /// Turns the start rule's contribution into the root node.
    fn root(&self, mut seq: Vec<Ast>) -> Ast {
        if seq.len() == 1 {
            seq.remove(0)
        } else {
            Ast::Tree(self.parser_config.start.clone(), seq)
        }
    }
}

impl ParserBackend for EarleyParser {
    fn get_parser_frontend(&self) -> &Arc<GrammarRuntime> {
        &self.parser_frontend
    }

    /// Parses with the preferred token at every position, which is fast and usually right.
    ///
    /// If that fails although other tokens could have been chosen, the text is parsed again
    /// following all of them.
    fn parse(&self, token_iter: &mut Tokenizer) -> Result<Ast, SwiftletError> {
        let mut has_alternatives = false;
        let result = self.parse_preferred(token_iter, &mut has_alternatives);
        if result.is_err() && has_alternatives {
            return self.parse_all_tokens(token_iter);
        }
        result
    }
}

impl EarleyParser {
    /// Creates a chart holding the start item.
    fn new_chart(&self) -> Vec<ChartColumn<'_>> {
        let mut column = ChartColumn::new();
        column.insert(
            EarleyItem {
                rule: &self.start_rule,
                dot: 0,
                start: 0,
                backpointers: Backpointers::new(Backpointer::Init),
            },
            true,
        );
        vec![column]
    }

    /// Predicts and completes the items of column `i` from index `from` on, including those
    /// added on the way, and returns the matching tokens in order of preference.
    fn process_column<'a>(
        &'a self,
        chart: &mut [ChartColumn<'a>],
        i: usize,
        from: usize,
        mode: Mode,
        tokenizer: &Tokenizer,
    ) -> Vec<SymbolTokenState<'a>> {
        let mut candidates: Vec<SymbolTokenState<'a>> = Vec::new();
        let mut wi = from;
        while wi < chart[i].items.len() {
            let is_complete = chart[i].items[wi].is_complete();
            let next_sym = chart[i].items[wi].next_symbol();

            if is_complete {
                self.complete(chart, wi, i, mode);
            } else if let Some(next_sym) = next_sym {
                // Item 2: O(1) enum check replaces a HashMap lookup.
                if !next_sym.is_terminal() {
                    self.prediction(chart, next_sym, i, mode.resolve);
                    self.skip_empty(chart, wi, next_sym, i, mode.resolve);
                } else if let Some(probe) = tokenizer.peek_probe(next_sym) {
                    // Allocation-free probe; the Token is built only if this candidate is used.
                    let priority = probe.priority;
                    candidates.push(SymbolTokenState {
                        symbol: next_sym,
                        probe,
                        state_index: wi,
                        priority,
                    });
                }
            }
            wi += 1;
        }

        // A token that consumes nothing is the last resort.
        candidates.sort_by(|a, b| {
            a.probe
                .is_empty()
                .cmp(&b.probe.is_empty())
                .then_with(|| b.priority.cmp(&a.priority))
                .then_with(|| b.probe.next_start.cmp(&a.probe.next_start))
                .then_with(|| {
                    let rank = |c: &SymbolTokenState| {
                        tokenizer
                            .get_terminal_def(c.symbol)
                            .map(|def| def.tie_break())
                    };
                    rank(a).cmp(&rank(b))
                })
        });
        candidates
    }

    /// Runs the Earley algorithm, committing to the best token at each position.
    ///
    /// Sets `has_alternatives` if another token was possible somewhere.
    fn parse_preferred(
        &self,
        tokenizer: &mut Tokenizer,
        has_alternatives: &mut bool,
    ) -> Result<Ast, SwiftletError> {
        let resolve = self.keeps_one_derivation();
        let mode = Mode { resolve, leo: true };
        let max_empty = self.parser_frontend.get_parser().max_empty_matches();
        let mut chart = self.new_chart();
        let mut i = 0_usize;

        #[cfg(feature = "debug")]
        if self.parser_config.debug {
            println!("\nEarley Parser (deferred tree building)");
            println!("======================================");
        }

        // Each scanned token adds a column.
        while i < chart.len() {
            let mut candidates = self.process_column(&mut chart, i, 0, mode, tokenizer);

            // Stop at the end rather than append empty tokens to a finished parse, and give up
            // on a terminal that keeps matching nothing.
            if candidates.first().is_some_and(|best| best.probe.is_empty())
                && (tokenizer.empty_matches() >= max_empty
                    || (tokenizer.at_end() && Self::accepted_item(&chart[i]).is_some()))
            {
                candidates.clear();
            }

            if let Some(best) = candidates.first() {
                let used = candidates
                    .iter()
                    .take_while(|other| {
                        other.priority == best.priority
                            && other.probe.next_start == best.probe.next_start
                    })
                    .count();
                *has_alternatives |= used < candidates.len();

                chart.push(ChartColumn::new());
                for candidate in &candidates[..used] {
                    self.scan(&mut chart, tokenizer, candidate, i, i + 1, resolve);
                }
                tokenizer.commit_position(best.probe.next_start, best.probe.next_line);
            }

            #[cfg(feature = "debug")]
            if self.parser_config.debug {
                println!("Index: {}", i);
                for item in &chart[i].items {
                    println!("\tState: {}", item);
                }
            }
            i += 1;
        }

        if tokenizer.at_end()
            && let Some(ast) = self.accept(&mut chart, i - 1)
        {
            return Ok(ast);
        }
        self.unexpected(chart.last(), tokenizer)
    }

    /// Runs the Earley algorithm following every token that matches at each position.
    ///
    /// Columns stand for positions in the text, and are processed from left to right.
    fn parse_all_tokens(&self, tokenizer: &mut Tokenizer) -> Result<Ast, SwiftletError> {
        let resolve = self.keeps_one_derivation();
        // Leo items assume that columns are numbered in processing order, which is not so here.
        let mode = Mode {
            resolve,
            leo: false,
        };
        let mut chart = self.new_chart();
        // Position in the text -> its line and column.
        let mut pending = BTreeMap::from([(0_usize, (0_usize, 0_usize))]);
        let mut last = 0;

        while let Some((position, (line, i))) = pending.pop_first() {
            tokenizer.commit_position(position, line);
            last = i;

            // A token that consumes nothing adds items to this same column.
            let mut processed = 0;
            while processed < chart[i].items.len() {
                let candidates = self.process_column(&mut chart, i, processed, mode, tokenizer);
                processed = chart[i].items.len();
                for candidate in &candidates {
                    let probe = candidate.probe;
                    let target = if probe.next_start == position {
                        i
                    } else {
                        let next = chart.len();
                        let (_, target) = *pending
                            .entry(probe.next_start)
                            .or_insert((probe.next_line, next));
                        if target == next {
                            chart.push(ChartColumn::new());
                        }
                        target
                    };
                    self.scan(&mut chart, tokenizer, candidate, i, target, resolve);
                }
            }

            if tokenizer.at_end()
                && let Some(ast) = self.accept(&mut chart, i)
            {
                return Ok(ast);
            }
        }
        self.unexpected(chart.get(last), tokenizer)
    }

    /// Returns whether one derivation per item is enough to build the result.
    fn keeps_one_derivation(&self) -> bool {
        matches!(self.parser_config.ambiguity, Ambiguity::Resolve) && !self.uses_priorities
    }

    /// Returns the index of the completed start item in `column`.
    fn accepted_item(column: &ChartColumn) -> Option<usize> {
        column
            .items
            .iter()
            .position(|item| item.is_complete() && item.rule.origin.as_str() == ROOT_RULE)
    }

    /// Builds the tree if the start rule is complete in column `col`.
    fn accept(&self, chart: &mut [ChartColumn], col: usize) -> Option<Ast> {
        let item = Self::accepted_item(&chart[col])?;
        match self.parser_config.ambiguity {
            Ambiguity::Resolve => {
                if self.uses_priorities {
                    Self::prefer_priorities(chart, col, item);
                }
                Some(self.root(self.build_sequence(chart, col, item)))
            }
            Ambiguity::Explicit => {
                let mut trees: Vec<Ast> = self
                    .build_all_sequence(chart, col, item)
                    .into_iter()
                    .map(|seq| self.root(seq))
                    .collect();
                match trees.len() {
                    0 => None,
                    1 => trees.pop(),
                    _ => Some(Ast::Tree("_ambiguity".to_string(), trees)),
                }
            }
        }
    }

    /// Moves the best derivation of every item below `root` to the front, where
    /// `build_sequence` looks for it.
    ///
    /// The best derivation has the highest sum of rule priorities; on a tie the first one found
    /// stays. Derivations that contain themselves are skipped.
    fn prefer_priorities(chart: &mut [ChartColumn], col: usize, root: usize) {
        /// An item being evaluated: the derivation to look at next, and the best one so far.
        struct Frame {
            item: (usize, usize),
            next: usize,
            best: Option<(usize, usize)>,
        }
        let frame = |item| Frame {
            item,
            next: 0,
            best: None,
        };

        let mut scores: FxHashMap<(usize, usize), usize> = FxHashMap::default();
        let mut active: FxHashSet<(usize, usize)> = FxHashSet::from_iter([(col, root)]);
        let mut stack = vec![frame((col, root))];

        while let Some(top) = stack.last_mut() {
            let (col, index) = top.item;
            let Some(backpointer) = chart[col].items[index].backpointers.get(top.next) else {
                // Without a result the item only led back to one being evaluated. It gets no
                // score, so that it is tried again when reached some other way.
                if let Some((score, best)) = top.best {
                    chart[col].items[index].backpointers.prefer(best);
                    scores.insert((col, index), score);
                }
                active.remove(&(col, index));
                let failed = top.best.is_none();
                stack.pop();
                if failed && let Some(parent) = stack.last_mut() {
                    parent.next += 1;
                }
                continue;
            };

            let mut score = 0_usize;
            let mut parts = [None, None];
            match backpointer {
                // Leo items only exist when a single derivation is kept.
                Backpointer::Init | Backpointer::Leo { .. } => {}
                Backpointer::Scan {
                    parent_col,
                    parent_item,
                    ..
                } => parts[0] = Some((*parent_col, *parent_item)),
                Backpointer::Complete {
                    parent_col,
                    parent_item,
                    completer_col,
                    completer_item,
                } => {
                    let rule = chart[*completer_col].items[*completer_item].rule;
                    score = rule.rule_option.declared_priority();
                    parts = [
                        Some((*parent_col, *parent_item)),
                        Some((*completer_col, *completer_item)),
                    ];
                }
            }

            let mut missing = None;
            for part in parts.into_iter().flatten() {
                match scores.get(&part) {
                    Some(part_score) => score = score.saturating_add(*part_score),
                    None => {
                        missing = Some(part);
                        break;
                    }
                }
            }
            match missing {
                Some(part) if active.insert(part) => stack.push(frame(part)),
                Some(_) => top.next += 1,
                None => {
                    if top.best.is_none_or(|(best, _)| score > best) {
                        top.best = Some((score, top.next));
                    }
                    top.next += 1;
                }
            }
        }
    }

    /// Reports that no expected terminal of `column` matches at the current position.
    fn unexpected(
        &self,
        column: Option<&ChartColumn>,
        tokenizer: &Tokenizer,
    ) -> Result<Ast, SwiftletError> {
        let mut symbols: Vec<&Arc<Symbol>> = Vec::new();
        for item in column.iter().flat_map(|column| &column.items) {
            if let Some(symbol) = item.next_symbol()
                && symbol.is_terminal()
                && !symbols.contains(&symbol)
            {
                symbols.push(symbol);
            }
        }
        let (line, column) = tokenizer.get_line_column();
        Err(LexerError::Tokenization {
            location: tokenizer.get_start(),
            line,
            column,
            expected: symbols
                .into_iter()
                .filter_map(|symbol| tokenizer.get_terminal_def(symbol))
                .map(|def| def.value.clone())
                .collect(),
            text: tokenizer.get_text().to_string(),
            caret: tokenizer.caret(),
        }
        .into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::grammar::Algorithm;
    use crate::load_grammar::load_grammar;

    fn normalize_grammar(grammar: &str) -> String {
        let mut normalized = grammar
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .collect::<Vec<_>>()
            .join("\n");
        normalized.push('\n');
        normalized
    }

    fn test_frontend(grammar: &str, _parser_opt: Arc<ParserConfig>) -> Arc<GrammarRuntime> {
        load_grammar(&normalize_grammar(grammar)).expect("failed to load grammar")
    }

    #[test]
    fn state_core_methods_and_display_work() {
        let rule = Arc::new(Rule::new(
            Arc::new(Symbol::NonTerminal("expr".to_string())),
            vec![
                Arc::new(Symbol::NonTerminal("expr".to_string())),
                Arc::new(Symbol::Terminal("INT".to_string())),
            ],
            Arc::new(RuleMeta::default()),
            0,
        ));
        let item = |dot| EarleyItem {
            rule: &rule,
            dot,
            start: 0,
            backpointers: Backpointers::new(Backpointer::Init),
        };
        let s0 = item(0);
        let s2 = item(2);

        assert!(!s0.is_complete());
        assert_eq!(s0.next_symbol().unwrap().as_str(), "expr");
        assert!(s2.is_complete());
        assert!(s2.next_symbol().is_none());
        assert!(format!("{s0}").contains("expr ->"));
    }

    #[test]
    fn earley_parser_parses_and_explicit_ambiguity_returns_tree() {
        let grammar = r#"
        start: a
        a: "x" | "x"
        "#;
        let parser_opt = Arc::new(ParserConfig::default());
        let pf = test_frontend(grammar, parser_opt.clone());
        let earley = EarleyParser::new(pf.clone(), parser_opt);
        let mut tk = pf.tokenizer("x");
        assert!(earley.parse(&mut tk).is_ok());

        let explicit_opt = Arc::new(ParserConfig {
            algorithm: Algorithm::Earley,
            ambiguity: Ambiguity::Explicit,
            ..ParserConfig::default()
        });
        let explicit_pf = test_frontend(grammar, explicit_opt.clone());
        let explicit = EarleyParser::new(explicit_pf.clone(), explicit_opt);
        let mut tk = explicit_pf.tokenizer("x");
        let ast = explicit.parse(&mut tk).unwrap();
        assert_eq!(ast.tree_name(), Some("_ambiguity"));
    }

    #[test]
    fn earley_handles_contextual_terminals() {
        let grammar = r#"
        start: "select" NAME
        NAME: /[a-z]+/
        %import WS
        %ignore WS
        "#;

        let _opt = Arc::new(ParserConfig {
            ..ParserConfig::default()
        });
        let _pf = test_frontend(grammar, _opt.clone());
        let parser = EarleyParser::new(_pf.clone(), _opt);
        let mut tk = _pf.tokenizer("select users");
        assert!(parser.parse(&mut tk).is_ok());
    }

    #[test]
    fn earley_prefers_longer_same_priority_match_when_shorter_branch_cannot_finish() {
        let grammar = r#"
        start: AB C | A B
        AB: "ab"
        A: "a"
        B: "b"
        C: "c"
        "#;

        let parser_opt = Arc::new(ParserConfig::default());
        let pf = test_frontend(grammar, parser_opt.clone());
        let parser = EarleyParser::new(pf.clone(), parser_opt);
        let mut tk = pf.tokenizer("abc");
        assert!(parser.parse(&mut tk).is_ok());
    }
}
