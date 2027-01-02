//! The chart of the Earley parser. Symbols and rules are numbered, and items refer to each other
//! by position, so that completing an item needs no search.

use crate::ast::NodeName;
use crate::grammar::Rule;
use crate::lexer::{LexerConf, LookAhead, Symbol, TerminalDef, Token, Tokenizer};
use crate::parser::labels::Labels;
#[cfg(any(feature = "debug", test))]
use crate::parser::utils::dot_state;
use rustc_hash::FxHashMap;
use std::ops::{Index, IndexMut};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use thread_local::ThreadLocal;

/// Marks a missing item or entry.
const NONE: u32 = u32::MAX;

/// Most columns are so small that searching them is faster than filling a hash table.
const SMALL: usize = 8;

/// Marks an entry whose rules were added to its column.
const PREDICTED: u32 = NONE - 1;

/// Waiting lists that are longer than this are split into `Run`s.
const LONG: u32 = 16;

/// If more items than this were advanced in one column, the chart starts to leave out completed
/// rules that nothing can follow. Working out which ones takes longer than parsing a short text,
/// and is only worth it if every column completes many rules. The same goes for looking past the
/// next token, see `Chart::leads_nowhere`. The texts in unit tests are too short for that.
const CROWDED: usize = if cfg!(test) { 0 } else { 32 };

/// What comes after the dot of an item.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Step {
    /// Nothing, the rule is complete.
    Complete,
    NonTerminal(u32),
    Terminal(u32),
}

/// The rules of a grammar, with a number for every place that a dot can be in.
///
/// The places in one rule have consecutive numbers, so moving the dot is adding one.
pub(crate) struct DottedRules {
    steps: Vec<Step>,
    /// Index in `rules` of the rule that each place belongs to.
    rule_of: Vec<u32>,
    rules: Vec<Arc<Rule>>,
    /// The non-terminal that each of `rules` belongs to.
    origins: Vec<u32>,
    /// Places at the start of the rules of each non-terminal.
    starts: Vec<Vec<u32>>,
    /// Terminals with their definition, if they have one.
    terminals: Vec<(Arc<Symbol>, Option<Arc<TerminalDef>>)>,
    live: LivePlaces,
    /// Whether some rule puts nodes in the tree for what is missing in the text.
    has_missing: bool,
    /// With the names of `rules` and `terminals`.
    labels: ThreadLocal<Labels>,
}

/// Tells which places are live, given how the text goes on. An item at any other place cannot be
/// part of a tree, since neither the rest of its rule nor what follows the rule can start there.
///
/// All items that such an item leads to are at places that are not live either. So leaving them
/// out does not even change the order in which the others are found, which decides between trees.
///
/// The end of a rule always counts as live at first, see `CROWDED`. In a right-recursive list,
/// every element could then complete all lists that are open, which takes quadratic time. But if a
/// comma comes next, and no list can be followed by one, all of these can be left out.
///
/// This is worked out for a byte when a text first goes on with it. Doing so for all bytes takes
/// longer than parsing a short text.
struct LivePlaces {
    /// A bit for each place, for each byte that the text can go on with and for the end of the
    /// text. The second half is for charts that check what can follow a rule.
    rows: Box<[OnceLock<Arc<[u64]>>]>,
    /// The rows so far by what can come next. Most bytes can start the same terminals as some
    /// other byte.
    known: Mutex<FxHashMap<Next, Arc<[u64]>>>,
}

/// What can come next in a text.
#[derive(Eq, Hash, PartialEq)]
struct Next {
    /// Whether each terminal can.
    terminals: Vec<bool>,
    /// Whether the end of the text can. `None` if it does not matter what can follow a rule.
    end: Option<bool>,
}

impl LivePlaces {
    /// Number of different next bytes, and one for the end of the text.
    const NEXT: usize = 257;

    fn new() -> Self {
        Self {
            rows: (0..2 * Self::NEXT).map(|_| OnceLock::new()).collect(),
            known: Mutex::default(),
        }
    }

    /// Returns the live places if the text goes on with `byte`, or ends if it is `None`.
    fn get(&self, rules: &DottedRules, byte: Option<u8>, checks_follow: bool) -> &[u64] {
        let row = byte.map_or(256, usize::from) + usize::from(checks_follow) * Self::NEXT;
        self.rows[row].get_or_init(|| {
            let can_start = |(_, def): &(_, Option<Arc<TerminalDef>>)| {
                def.as_ref().is_some_and(|def| def.can_start_with(byte))
            };
            let next = Next {
                terminals: rules.terminals.iter().map(can_start).collect(),
                end: checks_follow.then_some(byte.is_none()),
            };
            let mut known = self.known.lock().unwrap_or_else(PoisonError::into_inner);
            if let Some(row) = known.get(&next) {
                return row.clone();
            }
            let row: Arc<[u64]> = Self::row(rules, &next).into();
            known.insert(next, row.clone());
            row
        })
    }

    /// Marks the live places if just what `next` says can come next.
    fn row(rules: &DottedRules, next: &Next) -> Vec<u64> {
        let count = rules.starts.len();
        // A non-terminal is live if a rule of it is live at its start.
        let mut live = vec![false; count];
        // Whether a live place can follow the non-terminal, which makes the ends of its rules
        // live. The root comes first, and the end of the text follows it.
        let mut followed = vec![next.end.is_none(); count];
        followed[0] = next.end.unwrap_or(true);

        let is_live = |place: usize, live: &[bool], followed: &[bool]| match rules.steps[place] {
            Step::Complete => followed[rules.origins[rules.rule_of[place] as usize] as usize],
            Step::NonTerminal(id) => live[id as usize],
            Step::Terminal(id) => next.terminals[id as usize],
        };
        let mut has_changed = true;
        while has_changed {
            has_changed = false;
            // Most rules use rules with higher numbers, so these orders need few rounds.
            for (id, starts) in rules.starts.iter().enumerate().rev() {
                let is_start_live = |&at: &u32| is_live(at as usize, &live, &followed);
                if !live[id] && starts.iter().any(is_start_live) {
                    live[id] = true;
                    has_changed = true;
                }
            }
            if next.end.is_some() {
                for (place, step) in rules.steps.iter().enumerate() {
                    if let Step::NonTerminal(id) = *step
                        && !followed[id as usize]
                        && is_live(place + 1, &live, &followed)
                    {
                        followed[id as usize] = true;
                        has_changed = true;
                    }
                }
            }
        }
        let mut row = vec![0; rules.words()];
        for place in 0..rules.steps.len() {
            if is_live(place, &live, &followed) {
                row[place / 64] |= 1 << (place % 64);
            }
        }
        row
    }
}

impl DottedRules {
    /// Numbers `rules`, where `root` comes first.
    pub(crate) fn new<'r>(
        root: &'r Arc<Rule>,
        rules: impl IntoIterator<Item = &'r Arc<Rule>>,
        lexer: &LexerConf,
    ) -> Self {
        let mut dotted = Self {
            steps: Vec::new(),
            rule_of: Vec::new(),
            rules: Vec::new(),
            origins: Vec::new(),
            starts: Vec::new(),
            terminals: Vec::new(),
            live: LivePlaces::new(),
            has_missing: false,
            labels: ThreadLocal::new(),
        };
        let mut ids: FxHashMap<&'r Arc<Symbol>, Step> = FxHashMap::default();
        for rule in std::iter::once(root).chain(rules) {
            let Step::NonTerminal(origin) = dotted.number(&mut ids, &rule.origin, lexer) else {
                continue;
            };
            // Listing a rule twice does not make a text ambiguous.
            let known = &dotted.starts[origin as usize];
            if known.iter().any(|&at| Arc::ptr_eq(dotted.rule(at), rule)) {
                continue;
            }
            dotted.starts[origin as usize].push(to_id(dotted.steps.len()));
            for symbol in &rule.expansion {
                let step = dotted.number(&mut ids, symbol, lexer);
                dotted.steps.push(step);
            }
            dotted.steps.push(Step::Complete);
            let id = to_id(dotted.rules.len());
            dotted.rule_of.resize(dotted.steps.len(), id);
            dotted.has_missing |= !rule.missing.is_empty();
            dotted.rules.push(rule.clone());
            dotted.origins.push(origin);
        }
        dotted
    }

    fn number<'r>(
        &mut self,
        ids: &mut FxHashMap<&'r Arc<Symbol>, Step>,
        symbol: &'r Arc<Symbol>,
        lexer: &LexerConf,
    ) -> Step {
        *ids.entry(symbol).or_insert_with(|| {
            if symbol.is_terminal() {
                let def = lexer.get_terminal_def(symbol).cloned();
                self.terminals.push((symbol.clone(), def));
                Step::Terminal(to_id(self.terminals.len() - 1))
            } else {
                self.starts.push(Vec::new());
                Step::NonTerminal(to_id(self.starts.len() - 1))
            }
        })
    }

    /// Returns the number of places.
    pub(crate) fn len(&self) -> usize {
        self.steps.len()
    }

    /// Returns how many words hold a bit for each place.
    fn words(&self) -> usize {
        self.steps.len().div_ceil(64)
    }

    pub(crate) fn step(&self, place: u32) -> Step {
        self.steps[place as usize]
    }

    /// Returns the rule that `place` belongs to.
    pub(crate) fn rule(&self, place: u32) -> &Arc<Rule> {
        &self.rules[self.rule_of[place as usize] as usize]
    }

    /// Returns how many parts are missing at `place`.
    fn missing_at(&self, place: u32) -> usize {
        if !self.has_missing {
            return 0;
        }
        let rule = self.rule(place);
        let steps = &self.steps[place as usize..];
        let left = steps
            .iter()
            .take_while(|step| !matches!(step, Step::Complete));
        let dot = rule.len() - left.count();
        rule.missing.iter().filter(|before| **before == dot).count()
    }

    fn labels(&self) -> &Labels {
        self.labels.get_or(|| {
            let terminals = self.terminals.iter().map(|(symbol, _)| symbol);
            Labels::new(&self.rules, terminals)
        })
    }

    /// Returns the symbol after `place`, or `None` at the end of a rule.
    fn symbol_after(&self, place: u32) -> Option<&Arc<Symbol>> {
        let rule = self.rule_of[place as usize];
        let start = self.rule_of.partition_point(|other| *other < rule);
        self.rule(place).expansion.get(place as usize - start)
    }

    pub(crate) fn terminal(&self, id: u32) -> &(Arc<Symbol>, Option<Arc<TerminalDef>>) {
        &self.terminals[id as usize]
    }

    /// Describes `place` as its rule with a dot.
    #[cfg(any(feature = "debug", test))]
    pub(crate) fn describe(&self, place: u32) -> String {
        let dot = self.steps[..place as usize]
            .iter()
            .rev()
            .take_while(|step| **step != Step::Complete)
            .count();
        let (rule, before_dot, after_dot) = dot_state(self.rule(place), dot);
        format!("{rule} -> {before_dot} ● {after_dot}")
    }
}

pub(crate) fn to_id(index: usize) -> u32 {
    u32::try_from(index)
        .ok()
        .filter(|id| *id != NONE)
        .expect("too many Earley items")
}

/// A growing list in blocks of a fixed size.
///
/// A `Vec` would have to move everything each time it runs full. It would also be one large
/// allocation, and macOS holds on to many of those after they are freed.
pub(crate) struct Blocks<T> {
    /// All blocks but the last one are full.
    blocks: Vec<Vec<T>>,
}

impl<T> Blocks<T> {
    const SIZE: usize = 1024;

    fn new() -> Self {
        Self {
            blocks: vec![Vec::new()],
        }
    }

    pub(crate) fn len(&self) -> usize {
        let last = self.blocks.len() - 1;
        last * Self::SIZE + self.blocks[last].len()
    }

    fn push(&mut self, value: T) {
        let last = self.blocks.len() - 1;
        if self.blocks[last].len() < Self::SIZE {
            self.blocks[last].push(value);
        } else {
            let mut block = Vec::with_capacity(Self::SIZE);
            block.push(value);
            self.blocks.push(block);
        }
    }
}

impl<T> Index<u32> for Blocks<T> {
    type Output = T;

    fn index(&self, index: u32) -> &T {
        let index = index as usize;
        &self.blocks[index / Self::SIZE][index % Self::SIZE]
    }
}

impl<T> IndexMut<u32> for Blocks<T> {
    fn index_mut(&mut self, index: u32) -> &mut T {
        let index = index as usize;
        &mut self.blocks[index / Self::SIZE][index % Self::SIZE]
    }
}

/// Records how an item is derived; used to build the tree after parsing.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Backpointer {
    /// Start or prediction item (dot = 0).
    Init,
    /// Produced by scanning a terminal in the item `parent`. `token` is an index in
    /// `Chart::tokens`.
    Scan { parent: u32, token: u32 },
    /// Produced by completing the non-terminal that `parent` waits for with the item `completer`.
    Complete { parent: u32, completer: u32 },
    /// Produced by a Leo transition: a deterministic right-recursive completion chain was
    /// collapsed into a single step. The skipped items are found again while building the tree,
    /// starting from the transition of `entry`. `completer` is at the bottom of the chain.
    Leo { entry: u32, completer: u32 },
    /// The item has several derivations. This is the first one in `Chart::more`.
    Several(u32),
}

/// One of the derivations of an item: an index in `Chart::more`, or `ONLY` if there are no others.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct Choice(u32);

impl Choice {
    const ONLY: Self = Self(NONE);
}

/// A rule with a dot that marks how much of it has been matched.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Item {
    /// The rule and its dot; see `DottedRules`.
    pub(crate) place: u32,
    /// Entry for the rule's origin in the column where the item starts. This stands for that
    /// column, and leads to the items that wait for this one.
    pub(crate) entry: u32,
    /// Next item in the `List` that this item is in.
    next: u32,
    /// The derivation, or where to find them if there are several.
    pub(crate) backpointer: Backpointer,
}

impl Item {
    /// Returns the item with the dot moved over one symbol.
    fn advance(&self, backpointer: Backpointer) -> Self {
        Self {
            place: self.place + 1,
            entry: self.entry,
            next: NONE,
            backpointer,
        }
    }
}

/// Items linked through `Item::next`. An item is in at most one list: it either waits for a
/// non-terminal or is complete.
#[derive(Clone, Copy)]
struct List {
    first: u32,
    last: u32,
}

impl List {
    const EMPTY: Self = Self {
        first: NONE,
        last: NONE,
    };

    fn push(&mut self, items: &mut Blocks<Item>, item: u32) {
        if self.first == NONE {
            self.first = item;
        } else {
            items[self.last].next = item;
        }
        self.last = item;
    }

    /// Returns the item after `item`, up to the end that the list had when it was copied.
    fn after(&self, items: &Blocks<Item>, item: u32) -> u32 {
        if item == self.last {
            NONE
        } else {
            items[item].next
        }
    }
}

/// What a column knows about one non-terminal.
struct Entry {
    non_terminal: u32,
    /// Items waiting for the non-terminal.
    waiting: List,
    /// Completed items that matched nothing in this column. Items that start waiting for one
    /// later still have to be advanced over it.
    empty: List,
    /// `NONE` until its rules are added, which is only needed once per column, and `PREDICTED`
    /// from then on. If `waiting` is split, this is the index of its runs in `Chart::runs`.
    runs: u32,
    leo: Leo,
}

/// Up to 64 items at the same place, whose entries have numbers next to each other: the place,
/// `entry / 64`, and a bit for each item.
type Block = ((u32, u32), u64);

/// Returns the block that contains just one item.
fn block_of(place: u32, entry: u32) -> Block {
    ((place, entry / 64), 1 << (entry % 64))
}

/// Successive items of a waiting list that are in one block after they are advanced. So it takes
/// one look at the last column to find that it has all of them.
#[derive(Clone, Copy)]
struct Run {
    items: List,
    block: Block,
}

/// A memoized Leo transition.
#[derive(Clone, Copy)]
enum Leo {
    /// Not looked up yet, or there is none.
    Unknown,
    /// Part of the chain that is being followed.
    Visiting,
    Known(LeoItem),
}

/// `top_*` identifies the single item added to the chart when a completion uses the transition
/// (the topmost item of the collapsed right-recursive chain). `penult` is this level's item
/// `[B -> β.A, k]`, which is needed to rebuild the skipped derivation. Every transition in one
/// chain shares the same `top_*`.
#[derive(Clone, Copy)]
struct LeoItem {
    top_place: u32,
    top_entry: u32,
    penult: u32,
}

fn clear<T>(table: &mut FxHashMap<(u32, u32), T>) {
    // Clearing takes time for the whole capacity, which one large column can blow up.
    if table.capacity() > 16 * table.len().max(SMALL) {
        *table = FxHashMap::default();
    } else {
        table.clear();
    }
}

/// All items found so far. Columns are filled one after the other, so each one is a range of
/// `items` and of `entries`, and only the last one can grow.
pub(crate) struct Chart<'g> {
    rules: &'g DottedRules,
    labels: &'g Labels,
    /// Keep only the first derivation of each item.
    resolve: bool,
    pub(crate) items: Blocks<Item>,
    entries: Blocks<Entry>,
    pub(crate) tokens: Blocks<Token>,
    /// The derivations of the items that have several, each with the next one of the same item or
    /// `NONE`.
    more: Blocks<(Backpointer, u32)>,
    /// The last one in `more` for each item of the last column, or `NONE`. Items at the end that
    /// have just one derivation may be missing.
    last_more: Vec<u32>,
    /// Where the last column starts in `items` and in `entries`.
    first_item: u32,
    first_entry: u32,
    /// The latest entry of each non-terminal, which may be in an earlier column.
    latest: Vec<u32>,
    /// Items of the last column by place and entry, without the predicted ones. Those cannot be
    /// found twice, since the rules of a non-terminal are only added once per column.
    advanced: Vec<((u32, u32), u32)>,
    /// The same as `advanced`, if that has more than `SMALL` items and further derivations are
    /// kept.
    index: FxHashMap<(u32, u32), u32>,
    /// The same as `advanced`, if that has more than `SMALL` items and one derivation is enough.
    blocks: FxHashMap<(u32, u32), u64>,
    /// The runs of each long waiting list that was needed several times.
    runs: Vec<Box<[Run]>>,
    /// Number of runs in `runs`.
    run_count: usize,
    /// Whether to leave out items that cannot advance.
    skips_dead: bool,
    /// Whether Leo transitions are allowed, see `complete`.
    allows_leo: bool,
    /// Whether an item was added with a Leo transition.
    used_leo: bool,
    /// Whether to also leave out completed rules that nothing can follow. Set from the first
    /// `CROWDED` column on.
    checks_follow: bool,
    /// Whether to look past the next token as well, see `leads_nowhere`.
    looks_past: bool,
    /// Number of `CROWDED` columns to wait for before looking past the next token again, and how
    /// many it was the last time.
    pause: u32,
    last_pause: u32,
    /// The live places of the last column, as bits.
    live: Vec<u64>,
    /// Whether an item at each of these places leads nowhere in the last column, see
    /// `is_dead_end`.
    dead_ends: Vec<(u32, bool)>,
    /// End of the items that the last column was started with.
    first_added: u32,
    /// Buffer for `find_leo`.
    leo_path: Vec<(u32, u32)>,
}

impl<'g> Chart<'g> {
    /// Creates a chart with the start item in its first column.
    pub(crate) fn new(rules: &'g DottedRules, resolve: bool, skips_dead: bool) -> Self {
        let mut chart = Self {
            rules,
            labels: rules.labels(),
            resolve,
            items: Blocks::new(),
            entries: Blocks::new(),
            tokens: Blocks::new(),
            more: Blocks::new(),
            last_more: Vec::new(),
            first_item: 0,
            first_entry: 0,
            latest: vec![NONE; rules.starts.len()],
            advanced: Vec::new(),
            index: FxHashMap::default(),
            blocks: FxHashMap::default(),
            runs: Vec::new(),
            run_count: 0,
            skips_dead,
            // The debug output is about the plain algorithm.
            allows_leo: resolve || skips_dead,
            used_leo: false,
            checks_follow: false,
            looks_past: false,
            pause: 0,
            last_pause: 0,
            live: vec![u64::MAX; rules.words()],
            dead_ends: Vec::new(),
            first_added: 0,
            leo_path: Vec::new(),
        };
        chart.predict_root();
        chart
    }

    fn predict_root(&mut self) {
        let entry = self.entry(0);
        self.predict(entry);
    }

    /// Has to be called after the last column got the items that it starts with. From now on, only
    /// items that can advance over what comes next are added to it.
    pub(crate) fn look_ahead(&mut self, ahead: LookAhead) {
        self.first_added = self.end();
        self.dead_ends.clear();
        if self.skips_dead {
            let rules = self.rules;
            self.live.fill(0);
            for byte in ahead.next_bytes() {
                for (live, bits) in
                    self.live
                        .iter_mut()
                        .zip(rules.live.get(rules, byte, self.checks_follow))
                {
                    *live |= bits;
                }
            }
        }
    }

    /// Returns whether `item` of the last column can be part of a tree. Only the items that the
    /// column was started with may be unable to.
    pub(crate) fn can_advance(&self, item: u32) -> bool {
        item >= self.first_added || self.is_live(self.items[item].place)
    }

    /// Returns whether an item at `place` in the last column can be part of a tree.
    fn is_live(&self, place: u32) -> bool {
        self.live[place as usize / 64] & (1 << (place % 64)) != 0
    }

    /// Replaces the last column by one that starts with the same items, and stops leaving out
    /// items that cannot advance. Error messages need them.
    pub(crate) fn restart_column_with_all_items(&mut self) {
        let start = (self.first_item..self.first_added).map(|item| self.items[item]);
        let start: Vec<Item> = start.collect();
        self.start_column();
        for item in start {
            if item.place == 0 {
                self.predict_root();
            } else {
                self.insert(item);
            }
        }
        self.skips_dead = false;
        self.looks_past = false;
    }

    /// Returns whether the last column may lack items that cannot advance.
    pub(crate) fn skips_dead(&self) -> bool {
        self.skips_dead
    }

    /// Ends the last column and starts a new one.
    pub(crate) fn start_column(&mut self) {
        self.first_item = to_id(self.items.len());
        self.first_entry = to_id(self.entries.len());
        clear(&mut self.index);
        clear(&mut self.blocks);
        if self.advanced.len() > CROWDED {
            if self.checks_follow && !self.resolve {
                self.update_looks_past();
            }
            self.checks_follow = true;
        }
        self.advanced.clear();
        self.last_more.clear();
        self.live.fill(u64::MAX);
    }

    /// Decides whether to look past the next token, after a column that got long although it
    /// checked what can follow. Doing so takes time, so if it does not help either, this waits
    /// longer each time before trying again.
    fn update_looks_past(&mut self) {
        // Unit tests try it in every column.
        if !self.looks_past || cfg!(test) {
            self.looks_past = self.pause == 0;
            self.pause = self.pause.saturating_sub(1);
        } else {
            self.looks_past = false;
            self.last_pause = self.last_pause.saturating_mul(2).saturating_add(1);
            self.pause = self.last_pause;
        }
    }

    /// Returns the first item of the last column.
    pub(crate) fn column_start(&self) -> u32 {
        self.first_item
    }

    /// Returns the number of items, which is also the number that the next one gets.
    pub(crate) fn end(&self) -> u32 {
        to_id(self.items.len())
    }

    /// Estimates how many bytes the chart takes up.
    pub(crate) fn bytes(&self) -> usize {
        self.items.len() * size_of::<Item>()
            + self.entries.len() * size_of::<Entry>()
            + self.tokens.len() * size_of::<Token>()
            + self.more.len() * size_of::<(Backpointer, u32)>()
            + self.run_count * size_of::<Run>()
    }

    /// Returns the items of the last column.
    pub(crate) fn column(&self) -> impl Iterator<Item = u32> + use<> {
        self.first_item..self.end()
    }

    /// Returns the entry for `non_terminal` in the last column, adding it if there is none.
    pub(crate) fn entry(&mut self, non_terminal: u32) -> u32 {
        let latest = self.latest[non_terminal as usize];
        if latest != NONE && latest >= self.first_entry {
            return latest;
        }
        let entry = to_id(self.entries.len());
        self.entries.push(Entry {
            non_terminal,
            waiting: List::EMPTY,
            empty: List::EMPTY,
            runs: NONE,
            leo: Leo::Unknown,
        });
        self.latest[non_terminal as usize] = entry;
        entry
    }

    /// Prediction: adds the rules of the non-terminal of `entry` to the last column, once.
    pub(crate) fn predict(&mut self, entry: u32) {
        let known = &mut self.entries[entry];
        if known.runs != NONE {
            return;
        }
        known.runs = PREDICTED;
        let rules = self.rules;
        for &place in &rules.starts[known.non_terminal as usize] {
            if !self.is_live(place) {
                continue;
            }
            self.push(Item {
                place,
                entry,
                next: NONE,
                backpointer: Backpointer::Init,
            });
        }
    }

    /// Adds a new item to the last column.
    fn push(&mut self, item: Item) -> u32 {
        let id = to_id(self.items.len());
        let step = self.rules.step(item.place);
        self.items.push(item);
        if let Step::NonTerminal(symbol) = step {
            let entry = self.entry(symbol);
            self.entries[entry].waiting.push(&mut self.items, id);
        }
        id
    }

    /// Adds `item`, whose dot is not at the start, to the last column.
    ///
    /// If it is there already, the first derivation wins in resolve mode. Otherwise the new one
    /// is kept as well.
    pub(crate) fn insert(&mut self, item: Item) {
        let key = (item.place, item.entry);
        if self.advanced.len() <= SMALL {
            let known = self.advanced.iter().find(|(other, _)| *other == key);
            if let Some(&(_, existing)) = known {
                if !self.resolve {
                    self.add_derivation(existing, item.backpointer);
                }
                return;
            }
        } else if self.resolve {
            let (block, bit) = block_of(item.place, item.entry);
            let known = self.blocks.entry(block).or_default();
            if *known & bit != 0 {
                return;
            }
            *known |= bit;
        } else if let Some(&existing) = self.index.get(&key) {
            self.add_derivation(existing, item.backpointer);
            return;
        }

        let id = self.push(item);
        self.advanced.push((key, id));
        if self.advanced.len() == SMALL + 1 {
            if self.resolve {
                for ((place, entry), _) in &self.advanced {
                    let (block, bit) = block_of(*place, *entry);
                    *self.blocks.entry(block).or_default() |= bit;
                }
            } else {
                self.index.extend(self.advanced.iter().copied());
            }
        } else if self.advanced.len() > SMALL && !self.resolve {
            self.index.insert(key, id);
        }
    }

    fn add_derivation(&mut self, item: u32, backpointer: Backpointer) {
        // Only an empty completion can be found twice: see `Entry::empty`.
        let is_empty = matches!(
            backpointer,
            Backpointer::Complete { completer, .. } if self.starts_here(completer)
        );
        if is_empty && self.derivations(item).any(|other| *other == backpointer) {
            return;
        }
        let index = (item - self.first_item) as usize;
        if index >= self.last_more.len() {
            self.last_more.resize(index + 1, NONE);
        }
        if self.last_more[index] == NONE {
            let first = to_id(self.more.len());
            let only = &mut self.items[item].backpointer;
            self.more
                .push((std::mem::replace(only, Backpointer::Several(first)), NONE));
            self.last_more[index] = first;
        }
        let added = to_id(self.more.len());
        self.more.push((backpointer, NONE));
        let last = std::mem::replace(&mut self.last_more[index], added);
        self.more[last].1 = added;
    }

    /// Returns whether `item` starts in the last column.
    fn starts_here(&self, item: u32) -> bool {
        self.items[item].entry >= self.first_entry
    }

    /// Makes the chart find all derivations, even if there are several.
    pub(crate) fn without_leo(mut self) -> Self {
        self.allows_leo = self.resolve;
        self
    }

    /// Returns whether derivations that matter may be missing, since a Leo transition was used
    /// before an item with several derivations was found.
    ///
    /// This finds every text with several trees. If an item that was skipped has another
    /// derivation, that one leads to the topmost item of the same chain, which then has several.
    pub(crate) fn may_miss_derivations(&self) -> bool {
        !self.resolve && self.used_leo && self.has_choices()
    }

    /// Returns whether any item has several derivations.
    pub(crate) fn has_choices(&self) -> bool {
        self.more.len() > 0
    }

    /// Returns whether most derivations are further ones of items that already had one.
    pub(crate) fn is_crowded(&self) -> bool {
        self.more.len() > 256 + 2 * self.items.len()
    }

    /// Returns all derivations of `item`.
    pub(crate) fn derivations(&self, item: u32) -> impl Iterator<Item = &Backpointer> + '_ {
        std::iter::successors(Some(self.first_choice(item)), |choice| {
            self.next_choice(*choice)
        })
        .map(move |choice| self.derivation(item, choice))
    }

    pub(crate) fn derivation(&self, item: u32, choice: Choice) -> &Backpointer {
        match choice {
            Choice::ONLY => &self.items[item].backpointer,
            Choice(index) => &self.more[index].0,
        }
    }

    pub(crate) fn first_choice(&self, item: u32) -> Choice {
        match self.items[item].backpointer {
            Backpointer::Several(first) => Choice(first),
            _ => Choice::ONLY,
        }
    }

    /// Returns the derivation of the same item that comes after `choice`.
    pub(crate) fn next_choice(&self, choice: Choice) -> Option<Choice> {
        let next = match choice {
            Choice::ONLY => NONE,
            Choice(index) => self.more[index].1,
        };
        (next != NONE).then_some(Choice(next))
    }

    /// Makes the derivation `choice` the only one of `item`.
    pub(crate) fn prefer(&mut self, item: u32, choice: Choice) {
        self.items[item].backpointer = *self.derivation(item, choice);
    }

    /// Returns whether the topmost item of a Leo transition cannot be part of a tree. May miss
    /// that.
    ///
    /// In a list whose separator can also follow the whole list, every element could end all lists
    /// that are open. What comes after the separator often tells that it goes on instead.
    #[inline(never)]
    fn leads_nowhere(&mut self, leo: LeoItem, tokenizer: &Tokenizer) -> bool {
        match self.rules.step(leo.top_place) {
            // Several items wait for the whole chain, or it ends in the middle of a rule.
            Step::Complete => self.is_completion_dead_end(leo.top_entry, tokenizer),
            _ => self.is_dead_end(leo.top_place, tokenizer),
        }
    }

    /// Returns whether completing the non-terminal of `entry` in the last column cannot lead to a
    /// tree. May miss that.
    fn is_completion_dead_end(&mut self, entry: u32, tokenizer: &Tokenizer) -> bool {
        let waiting = self.entries[entry].waiting;
        // Nothing waits for the root, whose completion ends the parse.
        if waiting.first == NONE || entry >= self.first_entry {
            return false;
        }
        let mut parent = waiting.first;
        for _ in 0..SMALL {
            let place = self.items[parent].place + 1;
            if !self.is_dead_end(place, tokenizer) {
                return false;
            }
            parent = waiting.after(&self.items, parent);
            if parent == NONE {
                return true;
            }
        }
        false
    }

    /// Returns whether an item at `place` in the last column cannot be part of a tree, given the
    /// next token and what the text goes on with after it. May miss that.
    fn is_dead_end(&mut self, place: u32, tokenizer: &Tokenizer) -> bool {
        if !self.is_live(place) {
            return true;
        }
        let Step::Terminal(id) = self.rules.step(place) else {
            return false;
        };
        let known = self.dead_ends.iter().find(|(other, _)| *other == place);
        if let Some((_, is_dead_end)) = known {
            return *is_dead_end;
        }
        let (rules, next) = (self.rules, place + 1);
        let is_dead_end = rules.terminal(id).1.as_ref().is_some_and(|terminal| {
            let bits = tokenizer.look_past(terminal, |ahead| {
                ahead.union_next_bytes(|byte| rules.live.get(rules, byte, true)[next as usize / 64])
            });
            bits.unwrap_or(0) & (1 << (next % 64)) == 0
        });
        self.dead_ends.push((place, is_dead_end));
        is_dead_end
    }

    /// Completion: advances all items that wait for the non-terminal completed by `completer`,
    /// an item of the last column.
    pub(crate) fn complete(&mut self, completer: u32, use_leo: bool, tokenizer: &Tokenizer) {
        let entry = self.items[completer].entry;
        let is_empty = self.starts_here(completer);

        // When a deterministic right-recursive chain exists, jump straight to its topmost item
        // instead of walking through all completions. This needs the columns of the chain to be
        // finished. It would lose derivations if several are kept, but only matters once there
        // are any: see `may_miss_derivations`.
        let has_leo = self.allows_leo && (self.resolve || !self.has_choices());
        if use_leo
            && (has_leo || self.looks_past)
            && !is_empty
            && let Some(leo) = self.find_leo(entry)
        {
            if !self.is_live(leo.top_place) {
                return;
            }
            // No tree needs the skipped items if the topmost one is in none. They only lead to
            // each other and to that one, which is added since its token may be the best one here
            // even if nothing can follow it. So all others are still found in the same order.
            if has_leo || self.leads_nowhere(leo, tokenizer) {
                if has_leo {
                    self.used_leo = true;
                } else {
                    self.last_pause = 0;
                }
                self.insert(Item {
                    place: leo.top_place,
                    entry: leo.top_entry,
                    next: NONE,
                    backpointer: Backpointer::Leo { entry, completer },
                });
                return;
            }
        }

        if is_empty {
            let known = &mut self.entries[entry];
            known.empty.push(&mut self.items, completer);
        }
        let known = &self.entries[entry];
        // This is a copy, so it does not include items that are added on the way.
        let (waiting, runs) = (known.waiting, known.runs);
        if runs >= PREDICTED {
            let count = self.advance_all(waiting, completer);
            // The debug output is about the plain algorithm.
            if count > LONG && self.resolve && self.skips_dead && !is_empty {
                self.split(entry);
            }
            return;
        }
        // In ambiguous texts, most completions mainly lead to items that are known already.
        for index in 0..self.runs[runs as usize].len() {
            let Run { items, block } = self.runs[runs as usize][index];
            let (key, bits) = block;
            if self.is_live(key.0) && bits & !self.blocks.get(&key).copied().unwrap_or(0) != 0 {
                self.advance_all(items, completer);
            }
        }
    }

    /// Advances all items of a list over the non-terminal that `completer` completed. Returns
    /// their number.
    fn advance_all(&mut self, list: List, completer: u32) -> u32 {
        let mut count = 0;
        let mut parent = list.first;
        while parent != NONE {
            self.advance_over(parent, completer);
            parent = list.after(&self.items, parent);
            count += 1;
        }
        count
    }

    /// Splits the items that wait for `entry`, which is in an earlier column, into runs.
    fn split(&mut self, entry: u32) {
        let waiting = self.entries[entry].waiting;
        let mut runs: Vec<Run> = Vec::new();
        let mut parent = waiting.first;
        while parent != NONE {
            let item = &self.items[parent];
            let (key, bit) = block_of(item.place + 1, item.entry);
            match runs.last_mut() {
                Some(run) if run.block.0 == key => {
                    run.block.1 |= bit;
                    run.items.last = parent;
                }
                _ => runs.push(Run {
                    items: List {
                        first: parent,
                        last: parent,
                    },
                    block: (key, bit),
                }),
            }
            parent = waiting.after(&self.items, parent);
        }
        self.run_count += runs.len();
        self.entries[entry].runs = to_id(self.runs.len());
        self.runs.push(runs.into());
    }

    /// Advances `parent`, which waits for the non-terminal of `entry`, over completions that
    /// matched nothing and were processed before the item was added.
    pub(crate) fn skip_empty(&mut self, parent: u32, entry: u32) {
        let empty = self.entries[entry].empty;
        let mut completer = empty.first;
        while completer != NONE {
            self.advance_over(parent, completer);
            completer = empty.after(&self.items, completer);
        }
    }

    /// Adds `parent` advanced over the non-terminal that `completer` completed.
    fn advance_over(&mut self, parent: u32, completer: u32) {
        let item = &self.items[parent];
        if self.is_live(item.place + 1) {
            let backpointer = Backpointer::Complete { parent, completer };
            self.insert(item.advance(backpointer));
        }
    }

    /// Starts a new column with the items of the last one that wait for `symbol`, advanced over it.
    ///
    /// This skips the columns within a non-terminal. `ahead` is what follows it. The items have no
    /// derivation, so there can be no tree.
    pub(crate) fn start_column_after(&mut self, symbol: &Arc<Symbol>, ahead: LookAhead) {
        let rules = self.rules;
        let waits = |item: &u32| rules.symbol_after(self.items[*item].place) == Some(symbol);
        let waiting: Vec<u32> = self.column().filter(waits).collect();
        self.start_column();
        if !symbol.is_terminal() {
            // Completing the non-terminal would leave out the same items.
            self.look_ahead(ahead);
        }
        for item in waiting {
            let item = &self.items[item];
            if self.is_live(item.place + 1) {
                self.insert(item.advance(Backpointer::Init));
            }
        }
    }

    /// Keeps a token for the items that scan it.
    pub(crate) fn add_token(&mut self, token: Token) -> u32 {
        let id = to_id(self.tokens.len());
        self.tokens.push(token);
        id
    }

    /// Returns `parent` advanced over `token`.
    pub(crate) fn scan(&self, parent: u32, token: u32) -> Item {
        self.items[parent].advance(Backpointer::Scan { parent, token })
    }

    /// Finds the Leo transition for `entry`. One exists only for a *deterministic right
    /// recursion*: at each level there must be exactly one item waiting on the non-terminal, and
    /// that must be the last symbol of its rule, so that advancing completes it.
    ///
    /// Every level walked shares the same topmost item, so the whole chain is memoized in one
    /// pass, which takes linear time in total.
    fn find_leo(&mut self, entry: u32) -> Option<LeoItem> {
        let mut path = std::mem::take(&mut self.leo_path);
        path.clear();
        let leo = self.follow_leo(entry, &mut path);
        self.leo_path = path;
        leo
    }

    /// Does the work of `find_leo`, with an empty buffer for the entries walked and the items that
    /// wait there.
    fn follow_leo(&mut self, entry: u32, path: &mut Vec<(u32, u32)>) -> Option<LeoItem> {
        let mut current = entry;
        let inherited = loop {
            let known = &mut self.entries[current];
            match known.leo {
                Leo::Known(leo) if path.is_empty() => return Some(leo),
                Leo::Known(leo) => break Some((leo.top_place, leo.top_entry)),
                // The rules lead back here without matching anything, so the chain ends.
                Leo::Visiting => break None,
                Leo::Unknown => {}
            }
            let penult = known.waiting.first;
            if penult == NONE || penult != known.waiting.last {
                break None;
            }
            let item = &self.items[penult];
            if self.rules.step(item.place + 1) != Step::Complete {
                break None;
            }
            known.leo = Leo::Visiting;
            path.push((current, penult));
            current = item.entry;
        };

        let &(_, last) = path.last()?;
        let (top_place, top_entry) = inherited.unwrap_or_else(|| {
            let item = &self.items[last];
            (item.place + 1, item.entry)
        });
        for &(entry, penult) in path.iter() {
            self.entries[entry].leo = Leo::Known(LeoItem {
                top_place,
                top_entry,
                penult,
            });
        }
        Some(LeoItem {
            top_place,
            top_entry,
            penult: path[0].1,
        })
    }

    /// Collects the items that the Leo transition of `entry` skipped, from the bottom up.
    pub(crate) fn leo_chain(&self, entry: u32) -> impl Iterator<Item = u32> + '_ {
        let mut next = entry;
        std::iter::from_fn(move || {
            let Leo::Known(leo) = self.entries[next].leo else {
                return None;
            };
            next = self.items[leo.penult].entry;
            Some(leo.penult)
        })
    }

    /// Returns the rule of `item`.
    pub(crate) fn rule(&self, item: u32) -> &'g Rule {
        self.rules.rule(self.items[item].place)
    }

    /// Returns whether the dot of `item` is at the end of its rule.
    pub(crate) fn is_complete(&self, item: u32) -> bool {
        self.rules.step(self.items[item].place) == Step::Complete
    }

    /// Returns how many parts are missing in the rule of `item` where its dot is.
    pub(crate) fn missing(&self, item: u32) -> usize {
        self.rules.missing_at(self.items[item].place)
    }

    /// Returns how many parts are missing at the end of the rule of `item`.
    pub(crate) fn missing_at_end(&self, item: u32) -> usize {
        if !self.rules.has_missing {
            return 0;
        }
        let rule = self.rule(item);
        let end = rule.len();
        rule.missing
            .iter()
            .rev()
            .take_while(|before| **before == end)
            .count()
    }

    /// Returns the name of the node that the rule of `item` builds.
    pub(crate) fn name(&self, item: u32) -> &'g NodeName {
        let rule = self.rules.rule_of[self.items[item].place as usize];
        &self.labels.rules[rule as usize]
    }

    /// Returns the terminal with this number, for tokens.
    pub(crate) fn terminal_name(&self, id: u32) -> &'g Arc<Symbol> {
        &self.labels.terminals[id as usize]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::grammar::RuleMeta;
    use crate::lexer::get_symbol;

    fn rule(origin: &str, expansion: &[&str]) -> Arc<Rule> {
        Arc::new(Rule::new(
            Arc::new(Symbol::NonTerminal(origin.into())),
            expansion.iter().map(|name| get_symbol(name)).collect(),
            Arc::new(RuleMeta::default()),
            0,
        ))
    }

    #[test]
    fn places_are_numbered_rule_by_rule() {
        let root = rule("$root", &["expr"]);
        let expr = rule("expr", &["expr", "INT"]);
        let empty = rule("expr", &[]);
        let rules = DottedRules::new(&root, [&expr, &empty, &expr], &LexerConf::new(vec![]));

        let steps: Vec<Step> = (0..6).map(|place| rules.step(place)).collect();
        assert_eq!(
            steps,
            [
                Step::NonTerminal(1),
                Step::Complete,
                Step::NonTerminal(1),
                Step::Terminal(0),
                Step::Complete,
                Step::Complete,
            ]
        );
        assert_eq!(rules.starts, [vec![0], vec![2, 5]]);
        assert_eq!(rules.rule(4).as_ref(), expr.as_ref());
        assert_eq!(rules.describe(2), "expr ->  ●  expr INT");
        assert_eq!(rules.describe(3), "expr ->  expr ●  INT");
        assert_eq!(rules.describe(4), "expr ->  expr INT ● ");
        assert_eq!(rules.describe(5), "expr ->  ● ");
    }

    #[test]
    fn blocks_keep_the_order() {
        let count = 3 * Blocks::<u32>::SIZE as u32 + 1;
        let mut list = Blocks::new();
        for value in 0..count {
            assert_eq!(list.len(), value as usize);
            list.push(value);
        }
        list[Blocks::<u32>::SIZE as u32] += 1;
        let changed = (0..count).filter(|&index| list[index] != index);
        assert_eq!(changed.collect::<Vec<_>>(), [Blocks::<u32>::SIZE as u32]);
        assert_eq!(list.blocks.len(), 4);
    }

    #[test]
    fn chart_items_stay_small() {
        assert!(size_of::<Item>() <= 24);
    }
}
