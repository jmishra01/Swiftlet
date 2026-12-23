use crate::error::{ParseError, SwiftletError};
use crate::lexer::TokenMatch;
use crate::{
    ParserConfig,
    ast::{Ast, drop_all},
    grammar::{Rule, RuleMeta},
    lexer::{Symbol, Token, Tokenizer},
    non_terms,
    parser::ParserBackend,
    parser::utils::{ROOT_RULE, dot_state, seq_in_rule_alias},
    parser_frontends::GrammarRuntime,
    terms,
};
use indexmap::IndexSet;
use rustc_hash::{FxHashMap, FxHashSet};
use std::fmt::Display;
use std::iter::Iterator;
use std::sync::Arc;

// Type Alias
pub(crate) type SymbolSet = IndexSet<Arc<Symbol>>;
pub(crate) type SymbolMap = FxHashMap<Arc<Symbol>, Vec<(usize, Arc<Rule>)>>;
pub(crate) type ItemSet = FxHashSet<Arc<ClrItem>>;
pub(crate) type VecItemSet = Vec<ItemSet>;
pub(crate) type StateSymbol = FxHashMap<usize, FxHashSet<Arc<Symbol>>>;
pub(crate) type Action = FxHashMap<(usize, Arc<Symbol>), IndexSet<ParseAction>>;
pub(crate) type GoTo = FxHashMap<(usize, Arc<Symbol>), usize>;
pub(crate) type First = FxHashMap<Arc<Symbol>, SymbolSet>;
type ItemSetKey = Vec<(usize, usize, bool, String)>;

/// Describes a parser table action for the CLR automaton (internal use only).
#[derive(Debug, Hash, PartialEq, Eq, Clone)]
pub(crate) enum ParseAction {
    Shift(usize),
    Reduce(usize),
    Accepted,
}

impl ParseAction {
    /// Returns action kind label.
    fn name(&self) -> &'static str {
        match self {
            ParseAction::Shift(_) => "Shift",
            ParseAction::Reduce(_) => "Reduce",
            ParseAction::Accepted => "Accepted",
        }
    }
}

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

/// Returns special end-of-input terminal symbol.
pub(crate) fn get_last_symbol() -> Arc<Symbol> {
    terms!("$END")
}

/// Returns the terminal standing for input that no expected terminal matches.
fn unexpected_symbol() -> Arc<Symbol> {
    terms!("$UNEXPECTED")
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

#[inline]
/// Collects grammar rules and constructs a symbol-to-rule index map.
pub(crate) fn setup(
    parser_frontend: Arc<GrammarRuntime>,
    start: Arc<Symbol>,
) -> (Vec<Arc<Rule>>, SymbolMap) {
    let mut rules = parser_frontend.get_parser().get_all_expansion().to_vec();

    let mut mapped: SymbolMap = FxHashMap::default();

    for (index, rule) in rules.iter().enumerate() {
        mapped
            .entry(rule.origin.clone())
            .or_default()
            .push((index, rule.clone()));
    }

    let augmented_grammar = Arc::new(Rule::new(
        non_terms!(ROOT_RULE),
        vec![start],
        Arc::new(RuleMeta::default()),
        0,
    ));
    rules.push(augmented_grammar);
    (rules, mapped)
}

/// Canonical LR parser with precomputed ACTION and GOTO tables.
pub struct ClrParser {
    parser_frontend: Arc<GrammarRuntime>,
    #[allow(dead_code)]
    parser_conf: Arc<ParserConfig>,
    pub(crate) rules: Vec<Arc<Rule>>,
    pub(crate) mapped: SymbolMap,
    pub(crate) first: First,
    nullable: FxHashSet<Arc<Symbol>>,
    action: Action,
    goto: GoTo,
    #[allow(dead_code)]
    state_symbol: StateSymbol,
    /// Terminals expected per state, sorted by priority, then literals before
    /// patterns, then definition order.
    /// Precomputed at construction so `get_lookahead` never re-sorts at parse time.
    state_terminals: FxHashMap<usize, Vec<Arc<Symbol>>>,
}

impl ClrParser {
    /// Creates a CLR parser and builds canonical items plus ACTION/GOTO tables.
    pub(crate) fn new(
        parser_frontend: Arc<GrammarRuntime>,
        parser_conf: Arc<ParserConfig>,
    ) -> ClrParser {
        let (rules, mapped) = setup(parser_frontend.clone(), non_terms!(parser_conf.start));

        let nullable = nullable_set(&rules);
        let first = first_set(&rules, &nullable);

        #[cfg(feature = "debug")]
        if parser_conf.debug {
            debug_first_set(&first);
        }

        let mut clr = ClrParser {
            parser_frontend,
            parser_conf,
            rules,
            mapped,
            first,
            nullable,
            action: FxHashMap::default(),
            goto: FxHashMap::default(),
            state_symbol: FxHashMap::default(),
            state_terminals: FxHashMap::default(),
        };
        let (canonical_items, transitions) = canonical_items(&mut clr);

        #[cfg(feature = "debug")]
        if clr.parser_conf.debug {
            debug_canonical_and_transtion_sets(&canonical_items, &transitions);
        }

        let (action, goto, state_symbol, state_terminals) =
            clr.build_action_and_goto_table(&canonical_items, &transitions);

        #[cfg(feature = "debug")]
        if clr.parser_conf.debug {
            println!("\nState Symbol Mapping");
            println!("====================");

            let _len = state_symbol.len();

            for i in 0.._len {
                let _state_symbols = state_symbol.get(&i).unwrap();
                println!(
                    "\t{} -> {:?}",
                    i,
                    _state_symbols
                        .iter()
                        .map(|sym| sym.as_str())
                        .collect::<Vec<_>>()
                        .join(", ")
                );
            }

            let action_table = "Action Table";
            println!("\n{}", action_table);
            println!("{}", "=".repeat(action_table.len()));

            let max_symbol_len = |symbols: &mut dyn Iterator<Item = &Arc<Symbol>>| {
                let mut max_len = 0;
                for symbol in symbols {
                    max_len = max_len.max(symbol.get_value().len());
                }
                max_len
            };

            let mut _action = action
                .iter()
                .map(|((index, symbol), v)| (index, symbol.clone(), v.clone()))
                .collect::<Vec<_>>();
            _action.sort_unstable_by(|a, b| a.0.cmp(b.0));

            let _symbol_max_len = max_symbol_len(&mut _action.iter().map(|(_, symbol, _)| symbol));

            _action.iter().for_each(|(index, symbol, v)| {
                let _symbol_value = symbol.get_value();
                println!(
                    "\t{} | {}{}-> {:?}",
                    index,
                    symbol.get_value(),
                    " ".repeat(_symbol_max_len + 2 - _symbol_value.len()),
                    v
                );
            });

            let goto_table = "Goto Table";
            println!("\n{}", goto_table);
            println!("{}", "-".repeat(goto_table.len()));

            let mut _goto = goto
                .iter()
                .map(|((index, symbol), next_index)| (index, symbol.clone(), next_index))
                .collect::<Vec<_>>();
            _goto.sort_unstable_by(|a, b| a.0.cmp(b.0));

            let _goto_max_len = max_symbol_len(&mut _goto.iter().map(|(_, symbol, _)| symbol));

            _goto.iter().for_each(|(index, symbol, next_index)| {
                let _symbol_value = symbol.get_value();
                println!(
                    "\t{} | {}{}-> {}",
                    index,
                    _symbol_value,
                    " ".repeat(_goto_max_len + 2 - _symbol_value.len()),
                    next_index
                );
            });
        }
        clr.action = action;
        clr.goto = goto;
        clr.state_symbol = state_symbol;
        clr.state_terminals = state_terminals;

        clr
    }

    /// Returns ordered rule list used by parser tables.
    fn get_rules(&self) -> &Vec<Arc<Rule>> {
        &self.rules
    }

    #[inline]
    /// Returns FIRST set for a symbol.
    fn get_first(&self, seq: &Arc<Symbol>) -> Option<&SymbolSet> {
        self.first.get(seq)
    }

    #[inline]
    /// Builds ACTION and GOTO tables from canonical items and transitions.
    /// Also precomputes per-state terminal lists in matching order so
    /// `get_lookahead` never needs to sort or allocate at parse time.
    fn build_action_and_goto_table(
        &self,
        canonical_items: &VecItemSet,
        transition: &GoTo,
    ) -> (
        Action,
        GoTo,
        StateSymbol,
        FxHashMap<usize, Vec<Arc<Symbol>>>,
    ) {
        let mut action: Action = FxHashMap::default();
        let mut goto: GoTo = FxHashMap::default();
        let mut state_symbol: StateSymbol = FxHashMap::default();

        for (index, item) in canonical_items.iter().enumerate() {
            for it in item.iter() {
                if it.is_complete() {
                    if it.rule.origin == non_terms!(ROOT_RULE) {
                        action
                            .entry((index, get_last_symbol()))
                            .or_default()
                            .insert(ParseAction::Accepted);
                        state_symbol
                            .entry(index)
                            .or_default()
                            .insert(get_last_symbol());
                    } else {
                        action
                            .entry((index, it.lookahead.clone()))
                            .or_default()
                            .insert(ParseAction::Reduce(it.rule_id));

                        state_symbol
                            .entry(index)
                            .or_default()
                            .insert(it.lookahead.clone());
                    }
                } else if let Some(next_symbol) = it.next_symbol()
                    && let Some(transition_index) = transition.get(&(index, next_symbol.clone()))
                {
                    if next_symbol.is_terminal() {
                        action
                            .entry((index, next_symbol.clone()))
                            .or_default()
                            .insert(ParseAction::Shift(*transition_index));
                        state_symbol
                            .entry(index)
                            .or_default()
                            .insert(next_symbol.clone());
                    } else {
                        goto.insert((index, next_symbol.clone()), *transition_index);
                    }
                }
            }
        }

        let lexer = self.parser_frontend.get_lexer();
        let mut state_terminals: FxHashMap<usize, Vec<Arc<Symbol>>> =
            FxHashMap::with_capacity_and_hasher(state_symbol.len(), Default::default());
        for (idx, symbols) in &state_symbol {
            let mut sorted: Vec<Arc<Symbol>> = symbols
                .iter()
                .filter(|sym| lexer.get_terminal_def(sym).is_some())
                .cloned()
                .collect();
            sorted.sort_by(|a, b| {
                let da = lexer.get_terminal_def(a).unwrap();
                let db = lexer.get_terminal_def(b).unwrap();
                db.priority
                    .cmp(&da.priority)
                    .then(da.tie_break().cmp(&db.tie_break()))
            });
            state_terminals.insert(*idx, sorted);
        }

        (action, goto, state_symbol, state_terminals)
    }

    /// Resolves a parser action from a possible conflict set using priorities.
    fn get_next_action<'a>(
        &self,
        lr_table: &'a IndexSet<ParseAction>,
    ) -> Result<&'a ParseAction, SwiftletError> {
        if lr_table.len() == 1 {
            return Ok(lr_table.first().unwrap());
        }
        let conflict_label = || {
            lr_table
                .iter()
                .map(|x| x.name())
                .collect::<Vec<_>>()
                .join("-")
        };
        let mut best_action = None;
        let mut best_priority = 0usize;

        for action in lr_table.iter() {
            let priority = match action {
                ParseAction::Reduce(n) => {
                    self.rules.get(*n).map(|rule| rule.rule_option.priority())
                }
                ParseAction::Accepted => self.rules.first().map(|rule| rule.rule_option.priority()),
                ParseAction::Shift(_) => None,
            };

            let Some(priority) = priority else {
                return Err(ParseError::Conflict {
                    description: format!("Shift-Reduce conflict [{}]", conflict_label()),
                }
                .into());
            };

            for other in lr_table.iter() {
                if std::ptr::eq(action, other) {
                    continue;
                }

                let other_priority = match other {
                    ParseAction::Reduce(n) => {
                        self.rules.get(*n).map(|rule| rule.rule_option.priority())
                    }
                    ParseAction::Accepted => {
                        self.rules.first().map(|rule| rule.rule_option.priority())
                    }
                    ParseAction::Shift(_) => None,
                };

                if other_priority == Some(priority) {
                    return Err(ParseError::Conflict {
                        description: format!("Shift-Reduce conflict [{}]", conflict_label()),
                    }
                    .into());
                }
            }

            if best_action.is_none() || priority > best_priority {
                best_action = Some(action);
                best_priority = priority;
            }
        }

        if let Some(best_action) = best_action {
            Ok(best_action)
        } else {
            Err(ParseError::Conflict {
                description: format!("unresolved conflict [{}]", conflict_label()),
            }
            .into())
        }
    }

    #[inline]
    /// Executes reduce action and performs goto transition.
    fn reduce_action(
        &self,
        pos: usize,
        stack_states: &mut Vec<usize>,
        stack_symbols: &mut Vec<Ast>,
    ) -> Result<bool, SwiftletError> {
        let rule = self.rules.get(pos).unwrap();

        let mut children = Vec::with_capacity(rule.expansion.len());
        for _ in 0..rule.expansion.len() {
            stack_states.pop();
            let ast = stack_symbols.pop().unwrap();
            if ast.is_suppressed() {
                match ast {
                    Ast::Tree(_, child) => children.extend(child.into_iter().rev()),
                    Ast::Token(_) => continue,
                }
            } else {
                children.push(ast);
            }
        }

        if (rule.rule_option.is_expand() && children.len() == 1)
            || seq_in_rule_alias(rule, &children)
        {
            stack_symbols.push(children.pop().unwrap());
        } else {
            children.reverse();
            stack_symbols.push(Ast::Tree(rule.origin.get_value(), children));
        }

        if let Some(index) = stack_states.last()
            && let Some(goto_state) = self.goto.get(&(*index, rule.origin.clone()))
        {
            stack_states.push(*goto_state);
        } else {
            return Err(ParseError::Transition(rule.origin.as_str().to_string()).into());
        }
        Ok(true)
    }

    /// Scans for the next token in `state` by probing all terminals expected there,
    /// returning the highest-priority match. When nothing matches, returns the `$END` sentinel if
    /// the input is used up, and otherwise a sentinel that has no action and so fails the parse.
    ///
    /// Among matches of equal priority the longest wins; the order of the list breaks ties.
    /// A zero-width match is only used when no other terminal matches and the input cannot end.
    ///
    /// The terminal list is pre-sorted at construction time so no allocation occurs here.
    fn get_lookahead(
        &self,
        tokenizer: &mut Tokenizer,
        state: usize,
    ) -> Result<TokenMatch, SwiftletError> {
        // A state has no terminals when it only waits for a rule that can never be completed.
        let terminals = self
            .state_terminals
            .get(&state)
            .map(Vec::as_slice)
            .unwrap_or_default();

        #[cfg(feature = "debug")]
        if self.parser_conf.debug {
            println!();
            println!("state: {}", state);
            println!("terminal_def: ");
            for sym in terminals {
                if let Some(td) = tokenizer.get_terminal_def(sym) {
                    println!("\t{:?}", td);
                }
            }
        }

        let mut empty_match = None;
        let mut best: Option<(isize, TokenMatch)> = None;
        for sym in terminals {
            let priority = tokenizer
                .get_terminal_def(sym)
                .map_or(0, |terminal| terminal.priority);
            if best.as_ref().is_some_and(|(found, _)| *found > priority) {
                break;
            }
            if let Some(lookahead) = tokenizer.peek_token_with_next_symbol(sym)? {
                if lookahead.token.start() == lookahead.token.end() {
                    empty_match.get_or_insert(lookahead);
                    continue;
                }
                if best
                    .as_ref()
                    .is_none_or(|(_, found)| lookahead.next_start > found.next_start)
                {
                    best = Some((priority, lookahead));
                }
            }
        }
        if let Some((_, lookahead)) = best {
            #[cfg(feature = "debug")]
            if self.parser_conf.debug {
                println!("lookahead: {:?}", lookahead);
            }
            tokenizer.commit_token_match(&lookahead);
            return Ok(lookahead);
        }

        let symbol = if tokenizer.at_end() {
            get_last_symbol()
        } else {
            unexpected_symbol()
        };
        let max_empty = self.parser_frontend.get_parser().max_empty_matches();
        if let Some(lookahead) = empty_match
            && tokenizer.empty_matches() < max_empty
            && !self.action.contains_key(&(state, symbol.clone()))
        {
            tokenizer.commit_token_match(&lookahead);
            return Ok(lookahead);
        }

        Ok(sentinel(symbol))
    }
}

impl ParserBackend for ClrParser {
    /// Returns a reference to the parser frontend (no Arc clone).
    fn get_parser_frontend(&self) -> &Arc<GrammarRuntime> {
        &self.parser_frontend
    }

    /// Reports the first conflict that rule priorities do not settle.
    fn check(&self) -> Result<(), SwiftletError> {
        let conflict = self
            .action
            .iter()
            .filter(|(_, actions)| self.get_next_action(actions).is_err())
            .min_by_key(|((state, terminal), _)| (*state, terminal.as_str()));
        let Some(((_, terminal), actions)) = conflict else {
            return Ok(());
        };
        let mut choices: Vec<String> = actions
            .iter()
            .map(|action| match action {
                ParseAction::Reduce(rule) => format!("reduce by `{}`", self.rules[*rule]),
                ParseAction::Shift(_) => "shift".to_string(),
                ParseAction::Accepted => "accept".to_string(),
            })
            .collect();
        choices.sort();
        Err(ParseError::Conflict {
            description: format!("{} before {}", choices.join(" or "), terminal.as_str()),
        }
        .into())
    }

    /// Drives the CLR shift/reduce loop to completion, returning the root [`Ast`] node.
    ///
    /// Processes tokens one at a time using the precomputed ACTION and GOTO tables.
    /// Returns an error if a shift-reduce conflict can't be resolved by priority, if a
    /// required GOTO entry is missing, or if the input does not conform to the grammar.
    ///
    /// The preferred token is used at every position. Only if the text does not parse that way
    /// are the other matching tokens tried.
    fn parse(&self, tokenizer: &mut Tokenizer) -> Result<Ast, SwiftletError> {
        let result = self.run(tokenizer, |tokenizer, state| {
            self.get_lookahead(tokenizer, state)
        });
        if matches!(
            result,
            Err(SwiftletError::Parse(ParseError::FailedToParse { .. }))
        ) && let Some(tokens) = self.find_tokens(tokenizer)
        {
            let mut tokens = tokens.into_iter();
            return self.run(tokenizer, |_, _| {
                Ok(tokens.next().unwrap_or_else(|| sentinel(get_last_symbol())))
            });
        }
        result
    }
}

/// Outcome of offering a terminal to a parser stack.
enum Advance {
    Accepted,
    /// The terminal was shifted, giving this stack.
    Shifted(usize),
    Failed,
}

/// Limits the search for another way to split a text into tokens, whose cost could otherwise
/// grow exponentially: this many steps, plus as many again per 100 bytes of text.
const TOKEN_SEARCH_STEPS: usize = 10_000;

/// How often rules may be reduced in a row, besides once per rule for every stack entry. Rules
/// that match nothing can otherwise be reduced forever if a priority hides their conflict.
const MAX_REDUCTIONS: usize = 10_000;

/// Creates a token that stands for the end of the input or for unexpected text.
fn sentinel(symbol: Arc<Symbol>) -> TokenMatch {
    TokenMatch {
        token: Arc::new(Token::new("", 0, 0, 0, symbol)),
        next_start: 0,
        next_line: 0,
    }
}

/// A parser stack stored as links to the stack below, so that stacks can share their entries
/// and be compared by index.
struct SharedStacks {
    /// `(stack below, state)`; the entry at 0 is the initial stack.
    entries: IndexSet<(usize, usize)>,
}

impl SharedStacks {
    fn new() -> Self {
        Self {
            entries: IndexSet::from_iter([(0, 0)]),
        }
    }

    fn state(&self, stack: usize) -> usize {
        self.entries[stack].1
    }

    fn push(&mut self, stack: usize, state: usize) -> usize {
        self.entries.insert_full((stack, state)).0
    }

    fn pop(&self, stack: usize, count: usize) -> usize {
        (0..count).fold(stack, |stack, _| self.entries[stack].0)
    }
}

/// A point the token search can continue from.
struct SearchState {
    stack: usize,
    start: usize,
    line: usize,
    /// How many tokens in a row matched nothing.
    empty: usize,
    /// Index of the last token shifted.
    last_token: Option<usize>,
}

impl ClrParser {
    /// Searches for a sequence of tokens that parses, preferred tokens first.
    ///
    /// Only parser states are tracked; the caller builds the tree from the result.
    fn find_tokens(&self, tokenizer: &mut Tokenizer) -> Option<Vec<TokenMatch>> {
        let (end_start, end_line) = tokenizer.position();
        tokenizer.commit_position(0, 0);
        let found = self.search_tokens(tokenizer);
        tokenizer.commit_position(end_start, end_line);
        found
    }

    fn search_tokens(&self, tokenizer: &mut Tokenizer) -> Option<Vec<TokenMatch>> {
        let max_empty = self.parser_frontend.get_parser().max_empty_matches();
        let max_steps = TOKEN_SEARCH_STEPS * (1 + tokenizer.get_text().len() / 100);
        let mut stacks = SharedStacks::new();
        // Shifted tokens, each linked to the one before it.
        let mut tokens: Vec<(Option<usize>, TokenMatch)> = Vec::new();
        let mut visited: FxHashSet<(usize, usize)> = FxHashSet::from_iter([(0, 0)]);
        let mut pending = vec![SearchState {
            stack: 0,
            start: 0,
            line: 0,
            empty: 0,
            last_token: None,
        }];
        let mut steps = 0;

        while let Some(current) = pending.pop() {
            tokenizer.commit_position(current.start, current.line);
            let mut next = Vec::new();
            for lookahead in self.matching_tokens(tokenizer, stacks.state(current.stack)) {
                if steps > max_steps {
                    return None;
                }
                let is_empty = lookahead.token.start() == lookahead.token.end();
                let terminal = &lookahead.token.terminal;
                match self.advance(&mut stacks, current.stack, terminal, max_steps, &mut steps) {
                    Advance::Accepted => {
                        let mut found = Vec::new();
                        let mut link = current.last_token;
                        while let Some(index) = link {
                            let (previous, token) = &tokens[index];
                            found.push(token.clone());
                            link = *previous;
                        }
                        found.reverse();
                        return Some(found);
                    }
                    Advance::Shifted(stack) => {
                        let empty = if is_empty { current.empty + 1 } else { 0 };
                        if empty <= max_empty && visited.insert((stack, lookahead.next_start)) {
                            next.push(SearchState {
                                stack,
                                start: lookahead.next_start,
                                line: lookahead.next_line,
                                empty,
                                last_token: Some(tokens.len()),
                            });
                            tokens.push((current.last_token, lookahead));
                        }
                    }
                    Advance::Failed => {}
                }
            }
            // The last one pushed is tried first.
            pending.extend(next.into_iter().rev());
        }
        None
    }

    /// Returns every token that matches in `state`, in order of preference. The end of the input
    /// comes after tokens with text and before tokens without any.
    fn matching_tokens(&self, tokenizer: &Tokenizer, state: usize) -> Vec<TokenMatch> {
        let mut matches: Vec<(bool, isize, TokenMatch)> = Vec::new();
        for symbol in self.state_terminals.get(&state).into_iter().flatten() {
            if let Some(probe) = tokenizer.peek_probe(symbol) {
                let token = TokenMatch {
                    token: tokenizer.build_token(probe.start, probe.next_start, probe.line, symbol),
                    next_start: probe.next_start,
                    next_line: probe.next_line,
                };
                matches.push((probe.is_empty(), probe.priority, token));
            }
        }
        // Stable, so that equal matches keep the order of `state_terminals`.
        matches.sort_by(|a, b| {
            a.0.cmp(&b.0)
                .then(b.1.cmp(&a.1))
                .then(b.2.next_start.cmp(&a.2.next_start))
        });
        let first_empty = matches.partition_point(|(is_empty, ..)| !is_empty);
        let mut tokens: Vec<TokenMatch> = matches.into_iter().map(|(.., token)| token).collect();
        if tokenizer.at_end() {
            tokens.insert(first_empty, sentinel(get_last_symbol()));
        }
        tokens
    }

    /// Applies reductions until `terminal` is shifted, accepted or rejected, or `max_steps` is
    /// reached.
    fn advance(
        &self,
        stacks: &mut SharedStacks,
        mut stack: usize,
        terminal: &Arc<Symbol>,
        max_steps: usize,
        steps: &mut usize,
    ) -> Advance {
        while *steps <= max_steps {
            *steps += 1;
            let state = stacks.state(stack);
            let Some(Ok(action)) = self
                .action
                .get(&(state, terminal.clone()))
                .map(|actions| self.get_next_action(actions))
            else {
                return Advance::Failed;
            };
            match action {
                ParseAction::Accepted => return Advance::Accepted,
                ParseAction::Shift(state) => return Advance::Shifted(stacks.push(stack, *state)),
                ParseAction::Reduce(rule) => {
                    let rule = &self.rules[*rule];
                    let below = stacks.pop(stack, rule.expansion.len());
                    let Some(state) = self.goto.get(&(stacks.state(below), rule.origin.clone()))
                    else {
                        return Advance::Failed;
                    };
                    stack = stacks.push(below, *state);
                }
            }
        }
        Advance::Failed
    }

    /// Runs the shift/reduce loop on the tokens that `next_token` returns for each state.
    fn run(
        &self,
        tokenizer: &mut Tokenizer,
        mut next_token: impl FnMut(&mut Tokenizer, usize) -> Result<TokenMatch, SwiftletError>,
    ) -> Result<Ast, SwiftletError> {
        let mut stack_states = vec![0usize];
        let mut stack_symbols = Vec::new();
        let mut lookahead = next_token(tokenizer, 0)?;
        let mut reductions = 0;
        let mut max_reductions = MAX_REDUCTIONS;

        loop {
            let state = *stack_states.last().unwrap();
            if reductions <= max_reductions
                && let Some(lr_table) = self.action.get(&(state, lookahead.token.terminal.clone()))
            {
                #[cfg(feature = "debug")]
                if self.parser_conf.debug {
                    println!("\nstate: {:?} | lookahead: {:?}", state, lookahead);
                    println!("lr_table: {:?}", lr_table);
                }
                // Check SR & RR conflict
                match self.get_next_action(lr_table) {
                    Ok(action) => match action {
                        ParseAction::Accepted => break,
                        ParseAction::Shift(pos) => {
                            stack_states.push(*pos);
                            stack_symbols.push(Ast::Token(lookahead.token.clone()));
                            reductions = 0;
                            max_reductions = MAX_REDUCTIONS + stack_states.len() * self.rules.len();
                            lookahead = next_token(tokenizer, *pos)?;
                        }
                        ParseAction::Reduce(pos) => {
                            reductions += 1;
                            self.reduce_action(*pos, &mut stack_states, &mut stack_symbols)?;
                        }
                    },
                    Err(message) => {
                        return Err(message);
                    }
                }
            } else {
                let (line, column) = tokenizer.get_line_column();
                let location = tokenizer.get_start();
                let expected = self
                    .state_terminals
                    .get(&state)
                    .map(|sym| {
                        sym.iter()
                            .filter_map(|s| tokenizer.get_terminal_def(s))
                            .map(|td| td.value.clone())
                            .collect()
                    })
                    .unwrap_or_default();
                let text = tokenizer.get_text().to_string();
                let caret = tokenizer.caret();
                // The nodes built so far may be deeply nested.
                drop_all(std::mem::take(&mut stack_symbols));
                return Err(ParseError::FailedToParse {
                    location,
                    line,
                    column,
                    expected,
                    text,
                    caret,
                }
                .into());
            }
        }
        if let Some(ast) = stack_symbols.pop() {
            return Ok(ast);
        }
        let (line, column) = tokenizer.get_line_column();
        let location = tokenizer.get_start();
        let text = tokenizer.get_text().to_string();
        let caret = tokenizer.caret();
        Err(ParseError::FailedToParse {
            location,
            line,
            column,
            expected: vec![],
            text,
            caret,
        }
        .into())
    }
}

/// Computes closure for an item set and collects next transition symbols.
pub(crate) fn closure(
    lr_parser: &ClrParser,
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
            && let Some(productions) = lr_parser.mapped.get(next_symbol)
        {
            // FIRST of everything after the symbol; the item's own lookahead shows through when
            // all of it can be empty.
            let mut lookahead = SymbolSet::new();
            let mut rest_is_nullable = true;
            for symbol in &item.rule.expansion[item.dot + 1..] {
                if let Some(first) = lr_parser.get_first(symbol) {
                    lookahead.extend(first.iter().cloned());
                }
                if !lr_parser.nullable.contains(symbol) {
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
    lr_parser: &mut ClrParser,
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
                closure(lr_parser, moved_items.into_iter());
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
pub(crate) fn canonical_items(lr_parser: &mut ClrParser) -> (VecItemSet, GoTo) {
    // Augmented grammar
    let first_items = [Arc::new(ClrItem::new(
        lr_parser.get_rules().len() - 1,
        0,
        lr_parser.get_rules().iter().last().unwrap().clone(),
        get_last_symbol(),
    ))];

    let (first_items, list_of_next_symbols) = closure(lr_parser, first_items.iter().cloned());

    let mut canonical_items: VecItemSet = Vec::from([first_items.clone()]);
    let mut canonical_index: FxHashMap<ItemSetKey, usize> =
        FxHashMap::from_iter([(item_set_key(&first_items), 0usize)]);
    let mut next_symbols_by_index = vec![list_of_next_symbols];
    let mut transitions: GoTo = FxHashMap::default();

    find_canonical_items(
        lr_parser,
        &mut canonical_items,
        &mut canonical_index,
        &mut next_symbols_by_index,
        &mut transitions,
    );

    (canonical_items, transitions)
}

/// Computes the non-terminals that can match nothing.
fn nullable_set(rules: &[Arc<Rule>]) -> FxHashSet<Arc<Symbol>> {
    let mut nullable: FxHashSet<Arc<Symbol>> = FxHashSet::default();
    loop {
        let known = nullable.len();
        for rule in rules {
            if rule.expansion.iter().all(|sym| nullable.contains(sym)) {
                nullable.insert(rule.origin.clone());
            }
        }
        if nullable.len() == known {
            return nullable;
        }
    }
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
