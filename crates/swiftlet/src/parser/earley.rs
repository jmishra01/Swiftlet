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
use std::hash::{Hash, Hasher};
use std::iter::Iterator;
use std::rc::Rc;
use std::sync::Arc;

/// Wraps an `Arc<T>` and uses pointer identity for `Hash` and `Eq`.
///
/// Safe to use for `Rule` because all grammar `Arc<Rule>`s are interned
/// (the same logical rule always shares the same allocation).
#[derive(Debug, Clone)]
struct ArcPtr<T>(Arc<T>);

impl<T> Hash for ArcPtr<T> {
    #[inline(always)]
    fn hash<H: Hasher>(&self, state: &mut H) {
        Arc::as_ptr(&self.0).hash(state);
    }
}

impl<T> PartialEq for ArcPtr<T> {
    #[inline(always)]
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl<T> Eq for ArcPtr<T> {}

/// Deduplication key for Earley items (ignores child trees / backpointers).
/// Uses pointer-based hashing for `rule` since all grammar `Arc<Rule>`s are interned.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
struct StateCore {
    rule: ArcPtr<Rule>,
    dot: usize,
    start: usize,
    end: usize,
}

/// Records how an Earley item are derived; used to reconstruct the AST after parsing.
///
/// This replaces the eager `children: Vec<Ast>` on each item. During parsing, we only
/// store lightweight pointers; the full parse tree is built in one pass at the end.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub enum Backpointer {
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
        leo_sym: Arc<Symbol>,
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
struct LeoItem {
    top_rule: Arc<Rule>,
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
pub struct EarleyItem {
    pub rule: Arc<Rule>,
    pub dot: usize,
    pub start: usize,
    pub end: usize,
    /// Derivation records; always >= 1 entry after insertion.
    pub backpointers: Vec<Backpointer>,
}

pub(crate) struct SymbolTokenState {
    symbol: Arc<Symbol>,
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
    /// Turn the top value, built by `rule`, into what it contributes to `parent`.
    Wrap { rule: &'c Rule, parent: &'c Rule },
    /// Concatenate the top two values; `swapped` puts the top one first.
    Join { swapped: bool },
    /// Add the derivations in the top value to the value below (explicit mode).
    Merge,
    /// Mark an item as finished (explicit mode).
    Leave(usize, usize),
}

/// Chart column for the deferred Earley parser.
#[derive(Clone, Default)]
struct ChartColumn {
    items: Vec<EarleyItem>,
    /// Maps `StateCore` -> index in ìtems`; provides O(1) deduplication.
    index: FxHashMap<StateCore, usize>,
    /// Maps each expected non-terminal -> indices of items waiting on it.
    pending_by_symbol: FxHashMap<Arc<Symbol>, Vec<usize>>,
    /// Non-terminals already predicted in this column; prevents redundant rule iteration.
    predicted: FxHashSet<Arc<Symbol>>,
    /// Memoized Leo transitions, keyed by the completed non-terminal. Populated lazily
    /// during completion; consulted again during tree reconstruction.
    leo: FxHashMap<Arc<Symbol>, LeoItem>,
    /// Completed items that matched nothing in this column, by non-terminal. Items that start
    /// waiting for one later still have to be advanced over it.
    empty: FxHashMap<Arc<Symbol>, Vec<usize>>,
}

impl EarleyItem {
    /// Creates an Earley state.
    pub fn new(rule: Arc<Rule>, dot: usize, start: usize, end: usize) -> Self {
        Self {
            rule,
            dot,
            start,
            end,
            backpointers: Vec::new(),
        }
    }

    /// Returns whether the state has consumed the full rule expansion.
    #[inline(always)]
    pub fn is_complete(&self) -> bool {
        self.dot == self.rule.len()
    }

    /// Returns the next expected symbol, if any.
    #[inline(always)]
    pub fn next_symbol(&self) -> Option<&Arc<Symbol>> {
        self.rule.expansion.get(self.dot)
    }
}

impl Display for EarleyItem {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        let (rule, before_dot, after_dot) = dot_state(&self.rule, self.dot);
        write!(f, "{rule} -> {before_dot} ● {after_dot}")
    }
}

impl ChartColumn {
    fn new() -> Self {
        Self {
            items: Vec::new(),
            index: FxHashMap::default(),
            pending_by_symbol: FxHashMap::default(),
            predicted: FxHashSet::default(),
            leo: FxHashMap::default(),
            empty: FxHashMap::default(),
        }
    }

    /// Inserts `item` into this oclumn, deduplicating by `Statecore`.
    ///
    /// - **Resolve mode**: first derivation wins; duplicate `Statecore`s are dropped.
    /// - **Explicit mode**: new backpointers are merged onto the existing item so all
    ///   derivations remain available for tree reconstruction.
    ///
    /// Returns the item's index if a new slot was created, `None` if merged or dopped.
    fn insert(&mut self, mut item: EarleyItem, resolve: bool) -> Option<usize> {
        let core = StateCore {
            rule: ArcPtr(item.rule.clone()),
            dot: item.dot,
            start: item.start,
            end: item.end,
        };

        if let Some(&existing) = self.index.get(&core) {
            if !resolve && let Some(bp) = item.backpointers.pop() {
                let known = &mut self.items[existing].backpointers;
                // Only an empty completion can be found twice: see `ChartColumn::empty`.
                let is_empty = matches!(
                    bp,
                    Backpointer::Complete { parent_col, completer_col, .. }
                        if parent_col == completer_col
                );
                if !is_empty || !known.contains(&bp) {
                    known.push(bp);
                }
            }
            return None;
        }

        let idx = self.items.len();
        self.index.insert(core, idx);

        if let Some(next_sym) = item.rule.expansion.get(item.dot)
            && !next_sym.is_terminal()
        {
            self.pending_by_symbol
                .entry(next_sym.clone())
                .or_default()
                .push(idx);
        }

        self.items.push(item);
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
    fn prediction(
        &self,
        chart: &mut [ChartColumn],
        next_symbol: &Arc<Symbol>,
        i: usize,
        resolve: bool,
    ) {
        // Item 1: skip if this non-terminal was already predicted in this column;
        if !chart[i].predicted.insert(next_symbol.clone()) {
            return;
        }

        // item 3: iterate the grammar rules directly -- no intermediate Vec allocation.
        // `self.parser_frontend` and `chart` are separate memory, so the immutable
        // iterator borrow and the mutable chart borrow can coexist.
        for rule in self
            .parser_frontend
            .get_parser()
            .next_expansion(next_symbol)
            .cloned()
        {
            chart[i].insert(
                EarleyItem {
                    rule,
                    dot: 0,
                    start: i,
                    end: i,
                    backpointers: vec![Backpointer::Init],
                },
                resolve,
            );
        }
    }

    /// Completion: advance all items in `chart[state_start]` that were waiting on the
    /// non-terminal completed by `chart[i].items[item_idx]`.
    #[inline(always)]
    fn complete(&self, chart: &mut [ChartColumn], item_idx: usize, i: usize, mode: Mode) {
        let resolve = mode.resolve;
        let state_start = chart[i].items[item_idx].start;
        let rule_origin = chart[i].items[item_idx].rule.origin.clone();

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
            && self.ensure_leo(chart, state_start, &rule_origin)
        {
            let leo = &chart[state_start].leo[&rule_origin];
            let top_rule = leo.top_rule.clone();
            let top_origin = leo.top_origin;
            let dot = top_rule.len();
            chart[i].insert(
                EarleyItem {
                    rule: top_rule,
                    dot,
                    start: top_origin,
                    end: i,
                    backpointers: vec![Backpointer::Leo {
                        leo_col: state_start,
                        leo_sym: rule_origin,
                        completer_col: i,
                        completer_item: item_idx,
                    }],
                },
                resolve,
            );
            return;
        }

        if state_start == i {
            chart[i]
                .empty
                .entry(rule_origin.clone())
                .or_default()
                .push(item_idx);
        }

        // Collect parent data before mutating `chart[i]` to satisfy the borrow checker.
        let parent_data: Vec<(usize, Arc<Rule>, usize, usize)> = chart[state_start]
            .pending_by_symbol
            .get(&rule_origin)
            .map(|v| {
                v.iter()
                    .map(|&pi| {
                        let p = &chart[state_start].items[pi];
                        (pi, p.rule.clone(), p.dot, p.start)
                    })
                    .collect()
            })
            .unwrap_or_default();

        for (parent_idx, parent_rule, parent_dot, parent_start) in parent_data {
            chart[i].insert(
                EarleyItem {
                    rule: parent_rule,
                    dot: parent_dot + 1,
                    start: parent_start,
                    end: i,
                    backpointers: vec![Backpointer::Complete {
                        parent_col: state_start,
                        parent_item: parent_idx,
                        completer_col: i,
                        completer_item: item_idx,
                    }],
                },
                resolve,
            );
        }
    }

    /// Advances item `item_idx` over completions of `symbol` that matched nothing and were
    /// processed before the item was added.
    fn skip_empty(
        &self,
        chart: &mut [ChartColumn],
        item_idx: usize,
        symbol: &Arc<Symbol>,
        i: usize,
        resolve: bool,
    ) {
        let Some(completers) = chart[i].empty.get(symbol).cloned() else {
            return;
        };
        for completer_item in completers {
            let parent = &chart[i].items[item_idx];
            let advanced = EarleyItem {
                rule: parent.rule.clone(),
                dot: parent.dot + 1,
                start: parent.start,
                end: i,
                backpointers: vec![Backpointer::Complete {
                    parent_col: i,
                    parent_item: item_idx,
                    completer_col: i,
                    completer_item,
                }],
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
    fn ensure_leo(&self, chart: &mut [ChartColumn], j: usize, a: &Arc<Symbol>) -> bool {
        if chart[j].leo.contains_key(a) {
            return true;
        }

        // Walk up the deterministic penult chain, recording each level to memoize.
        let mut path: Vec<(usize, Arc<Symbol>, usize)> = Vec::new();
        let mut visited: FxHashSet<(usize, Arc<Symbol>)> = FxHashSet::default();
        let mut cur_col = j;
        let mut cur_sym = a.clone();

        // The topmost item, set either by inheriting an existing Leo item (Some) or, when the
        // chain ends at an undetermined level, by advancing the last collected penult (None).
        let inherited: Option<(Arc<Rule>, usize)> = loop {
            if let Some(leo) = chart[cur_col].leo.get(&cur_sym) {
                break Some((leo.top_rule.clone(), leo.top_origin));
            }

            if !visited.insert((cur_col, cur_sym.clone())) {
                // Unit-production cycle -- stop to avoid looping; chain ends here.
                break None;
            }
            // Unique item waiting on `cur_sym` in this column?
            let pi = match chart[cur_col].pending_by_symbol.get(&cur_sym) {
                Some(v) if v.len() == 1 => v[0],
                _ => break None,
            };
            let (dot, len, start, origin) = {
                let it = &chart[cur_col].items[pi];
                (it.dot, it.rule.len(), it.start, it.rule.origin.clone())
            };
            // Penult check: The transition symbol must be the rule's final symbol.
            if dot + 1 != len {
                break None;
            }
            path.push((cur_col, cur_sym.clone(), pi));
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
                (it.rule.clone(), it.start)
            }
        };

        for (col, sym, pi) in path {
            chart[col].leo.insert(
                sym,
                LeoItem {
                    top_rule: top_rule.clone(),
                    top_origin,
                    penult_col: col,
                    penult_item: pi,
                },
            );
        }
        true
    }

    /// Scan: advance the item waiting for `candidate` in column `col` into column `target`.
    #[inline(always)]
    fn scan(
        &self,
        chart: &mut [ChartColumn],
        tokenizer: &Tokenizer,
        candidate: &SymbolTokenState,
        col: usize,
        target: usize,
        resolve: bool,
    ) {
        let probe = candidate.probe;
        let parent = &chart[col].items[candidate.state_index];
        let advanced = EarleyItem {
            rule: parent.rule.clone(),
            dot: parent.dot + 1,
            start: parent.start,
            end: target,
            backpointers: vec![Backpointer::Scan {
                parent_col: col,
                parent_item: candidate.state_index,
                token: tokenizer.build_token(
                    probe.start,
                    probe.next_start,
                    probe.line,
                    &candidate.symbol,
                ),
            }],
        };
        chart[target].insert(advanced, resolve);
    }

    // -- Tree reconstruction --------------------------------------------------------

    /// Returns the sequence of AST nodes for `rule.expansion[0..dot]` of an item,
    /// following the **first** backpointer (used in resolve / single-derivation mode).
    ///
    /// Works through an explicit task stack, so deeply nested input cannot overflow the
    /// call stack.
    fn build_sequence(&self, chart: &[ChartColumn], col: usize, item_idx: usize) -> Vec<Ast> {
        let mut tasks = vec![BuildTask::Item(col, item_idx)];
        let mut values: Vec<Vec<Ast>> = Vec::new();

        while let Some(task) = tasks.pop() {
            match task {
                BuildTask::Item(col, item_idx) => {
                    match chart[col].items[item_idx].backpointers.first() {
                        None => values.push(vec![]),
                        Some(backpointer) => self.expand(chart, backpointer, &mut tasks),
                    }
                }
                BuildTask::Empty => values.push(vec![]),
                BuildTask::Token(token) => {
                    if let Some(seq) = values.last_mut() {
                        seq.push(Ast::Token(token));
                    }
                }
                BuildTask::Wrap { rule, parent } => {
                    let seq = values.pop().unwrap_or_default();
                    values.push(self.wrap_contribution(rule, seq, parent));
                }
                BuildTask::Join { swapped } => {
                    let second = values.pop().unwrap_or_default();
                    let first = values.pop().unwrap_or_default();
                    let (mut head, tail) = if swapped {
                        (second, first)
                    } else {
                        (first, second)
                    };
                    head.extend(tail);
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
        chart: &'c [ChartColumn],
        backpointer: &Backpointer,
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
                tasks.push(BuildTask::Join { swapped: false });
                tasks.push(BuildTask::Wrap {
                    rule: &chart[*completer_col].items[*completer_item].rule,
                    parent: &chart[*parent_col].items[*parent_item].rule,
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
                let mut rule = &chart[*completer_col].items[*completer_item].rule;
                tasks.push(BuildTask::Item(*completer_col, *completer_item));
                for (col, item) in Self::leo_chain(chart, *leo_col, leo_sym) {
                    let parent = &chart[col].items[item].rule;
                    tasks.push(BuildTask::Wrap { rule, parent });
                    tasks.push(BuildTask::Item(col, item));
                    tasks.push(BuildTask::Join { swapped: true });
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
        let mut next = chart[leo_col].leo.get(leo_sym);
        while let Some(leo) = next {
            chain.push((leo.penult_col, leo.penult_item));
            let penult = &chart[leo.penult_col].items[leo.penult_item];
            next = chart[penult.start].leo.get(&penult.rule.origin);
        }
        chain
    }

    /// Applies the hidden / expand / alias tree-transformation rules to a completed rule's
    /// child sequence, yielding the node(s) it contributes to its parent.
    fn wrap_contribution(&self, rule: &Rule, seq: Vec<Ast>, parent: &Rule) -> Vec<Ast> {
        if rule.is_hidden
            || (parent.expand && rule.origin == parent.origin)
            || (seq.len() == 1 && rule.expand)
            || seq_in_rule_alias(rule, &seq)
        {
            seq
        } else {
            vec![Ast::Tree(rule.origin.get_value(), seq)]
        }
    }

    /// Counts how often each item below `root` is used by the derivations of other items.
    fn count_uses(chart: &[ChartColumn], root: (usize, usize)) -> FxHashMap<(usize, usize), usize> {
        let mut uses = FxHashMap::from_iter([(root, 1)]);
        let mut pending = vec![root];
        while let Some((col, item)) = pending.pop() {
            for backpointer in &chart[col].items[item].backpointers {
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
    fn build_all_sequence(
        &self,
        chart: &[ChartColumn],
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
                BuildTask::Wrap { rule, parent } => {
                    let wrapped = Rc::unwrap_or_clone(values.pop().unwrap_or_default())
                        .into_iter()
                        .map(|seq| self.wrap_contribution(rule, seq, parent))
                        .collect();
                    values.push(Rc::new(wrapped));
                }
                BuildTask::Join { swapped } => {
                    let second = values.pop().unwrap_or_default();
                    let first = values.pop().unwrap_or_default();
                    let (heads, tails) = if swapped {
                        (second, first)
                    } else {
                        (first, second)
                    };
                    let joined = if heads.len() == 1 && tails.len() == 1 {
                        let mut heads = Rc::unwrap_or_clone(heads);
                        heads[0].extend(Rc::unwrap_or_clone(tails).into_iter().flatten());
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
    fn new_chart(&self) -> Vec<ChartColumn> {
        let mut column = ChartColumn::new();
        column.insert(
            EarleyItem {
                rule: self.start_rule.clone(),
                dot: 0,
                start: 0,
                end: 0,
                backpointers: vec![Backpointer::Init],
            },
            true,
        );
        vec![column]
    }

    /// Predicts and completes the items of column `i` from index `from` on, including those
    /// added on the way, and returns the matching tokens in order of preference.
    fn process_column(
        &self,
        chart: &mut [ChartColumn],
        i: usize,
        from: usize,
        mode: Mode,
        tokenizer: &Tokenizer,
    ) -> Vec<SymbolTokenState> {
        let mut candidates: Vec<SymbolTokenState> = Vec::new();
        let mut wi = from;
        while wi < chart[i].items.len() {
            let is_complete = chart[i].items[wi].is_complete();
            let next_sym = chart[i].items[wi].next_symbol().cloned();

            if is_complete {
                self.complete(chart, wi, i, mode);
            } else if let Some(next_sym) = next_sym {
                // Item 2: O(1) enum check replaces a HashMap lookup.
                if !next_sym.is_terminal() {
                    self.prediction(chart, &next_sym, i, mode.resolve);
                    self.skip_empty(chart, wi, &next_sym, i, mode.resolve);
                } else if let Some(probe) = tokenizer.peek_probe(&next_sym) {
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
                            .get_terminal_def(&c.symbol)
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
                    chart[col].items[index].backpointers.swap(0, best);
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
                    let rule = &chart[*completer_col].items[*completer_item].rule;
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
        let s0 = EarleyItem::new(rule.clone(), 0, 0, 0);
        let s2 = EarleyItem::new(rule, 2, 0, 1);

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
