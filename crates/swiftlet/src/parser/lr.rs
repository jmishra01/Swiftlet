//! Table-driven LR parsing shared by the CLR and LALR backends, which only differ in how they
//! build the ACTION and GOTO tables.

use crate::actions::{Actions, BuildError, Children, Lexeme, Tagged};
use crate::compiled::{Found, Lexer};
use crate::error::{Details, Indentation, ParseError, SwiftletError};
use crate::indent::{Change, Indent, Lines, Place};
use crate::lexer::{TokenProbe, count_newlines};
use crate::parser::labels::Labels;
use crate::parser::lr_grammar::{END, LrGrammar, LrState, UNEXPECTED};
use crate::parser::lr_priorities;
use crate::parser::lr_table::{Cell, Expected, LrTable};
use crate::{
    ParserConfig,
    ast::{ALIAS_SEPARATOR, Ast, NodeName, drop_all, is_hidden_name, without_alias_suffix},
    grammar::{Algorithm, Rule, RuleMeta, kept_terminals},
    lexer::{Symbol, TerminalDef, Token, Tokenizer},
    non_terms,
    parser::ParserBackend,
    parser::lalr_conflicts::SplitConflicts,
    parser::lost_texts::{LostTexts, Preference},
    parser::memory::{self, Memory},
    parser::utils::{ROOT_RULE, seq_in_rule_alias},
    parser_frontends::GrammarRuntime,
    span::Span,
    terms,
};
use indexmap::IndexSet;
use rustc_hash::{FxHashMap, FxHashSet};
use std::iter::Iterator;
use std::sync::{Arc, OnceLock};
use thread_local::ThreadLocal;

mod recovery;

pub(crate) type SymbolMap = FxHashMap<Arc<Symbol>, Vec<(usize, Arc<Rule>)>>;

/// Describes a parser table action for an LR automaton (internal use only).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ParseAction {
    Shift(usize),
    Reduce(usize),
    Accepted,
}

/// Returns special end-of-input terminal symbol.
pub(crate) fn get_last_symbol() -> Arc<Symbol> {
    terms!("$END")
}

/// Returns the terminal standing for input that no expected terminal matches.
pub(crate) fn unexpected_symbol() -> Arc<Symbol> {
    terms!("$UNEXPECTED")
}

#[inline]
/// Collects grammar rules and constructs a symbol-to-rule index map.
pub(crate) fn setup(
    parser_frontend: Arc<GrammarRuntime>,
    start: Arc<Symbol>,
    use_priorities: bool,
) -> (Vec<Arc<Rule>>, SymbolMap) {
    let mut rules = parser_frontend.get_parser().get_all_expansion().to_vec();
    if use_priorities {
        lr_priorities::pass_on(&mut rules);
    }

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

/// Computes the non-terminals that can match nothing.
pub(crate) fn nullable_set(rules: &[Arc<Rule>]) -> FxHashSet<Arc<Symbol>> {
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

/// Builds what [`LrParser::run`] returns.
pub(crate) trait Builder {
    type Node;
    type Error: From<SwiftletError>;

    /// About how many bytes a token and a rule take up.
    const TOKEN_BYTES: usize;
    const RULE_BYTES: usize;

    fn token(
        &mut self,
        parser: &LrParser,
        tokenizer: &Tokenizer,
        lookahead: &Lookahead,
    ) -> Result<Self::Node, Self::Error>;

    /// Builds the node of the rule with this number.
    fn rule(
        &mut self,
        parser: &LrParser,
        rule: usize,
        nodes: &mut Vec<Self::Node>,
        first: usize,
        span: Span,
    ) -> Result<Self::Node, Self::Error>;

    /// Builds the node for a symbol of a `[...]` that the text left out.
    fn missing(&mut self) -> Result<Self::Node, Self::Error>;

    /// Builds the root for a hidden start rule, which gets no node otherwise.
    fn root(
        &mut self,
        name: &str,
        children: Vec<Self::Node>,
        span: Span,
    ) -> Result<Self::Node, Self::Error>;

    /// Returns whether `children` is just the node of an alias of `rule`.
    fn is_alias(&self, parser: &LrParser, rule: &Rule, children: &[Self::Node]) -> bool;

    /// Returns whether the text did not parse with the tokens so far.
    fn is_rejection(error: &Self::Error) -> bool;

    /// Drops the nodes of a failed parse.
    fn discard(nodes: Vec<Self::Node>) {
        drop(nodes);
    }
}

fn is_rejection(error: &SwiftletError) -> bool {
    matches!(
        error,
        SwiftletError::Parse(ParseError::FailedToParse { .. })
    )
}

/// Builds the tree.
pub(crate) struct TreeBuilder<'p> {
    /// The names of this thread. Finding them takes too long to do it for every node.
    labels: &'p Labels,
}

impl Builder for TreeBuilder<'_> {
    type Node = Ast;
    type Error = SwiftletError;

    const TOKEN_BYTES: usize = memory::LEAF;
    const RULE_BYTES: usize = memory::TREE;

    #[inline]
    fn token(
        &mut self,
        parser: &LrParser,
        tokenizer: &Tokenizer,
        lookahead: &Lookahead,
    ) -> Result<Ast, SwiftletError> {
        Ok(Ast::Token(parser.token(tokenizer, lookahead, self.labels)))
    }

    #[inline]
    fn rule(
        &mut self,
        _: &LrParser,
        rule: usize,
        nodes: &mut Vec<Ast>,
        first: usize,
        span: Span,
    ) -> Result<Ast, SwiftletError> {
        let name = self.labels.rules[rule].at(span);
        // Copies the children as one block. `split_off(0)` would hand over the whole stack.
        let list = if first == 0 {
            let mut list = Vec::with_capacity(nodes.len());
            list.append(nodes);
            list
        } else {
            nodes.split_off(first)
        };
        Ok(Ast::Tree(name, list))
    }

    fn missing(&mut self) -> Result<Ast, SwiftletError> {
        Ok(Ast::Missing)
    }

    fn root(&mut self, name: &str, children: Vec<Ast>, span: Span) -> Result<Ast, SwiftletError> {
        Ok(Ast::Tree(NodeName::from(name).at(span), children))
    }

    fn is_alias(&self, _: &LrParser, rule: &Rule, children: &[Ast]) -> bool {
        seq_in_rule_alias(rule, children)
    }

    fn is_rejection(error: &SwiftletError) -> bool {
        is_rejection(error)
    }

    fn discard(nodes: Vec<Ast>) {
        // They may be deeply nested.
        drop_all(nodes);
    }
}

/// Runs the user's actions instead of building a tree.
pub(crate) struct ActionBuilder<'t, 'a, A> {
    /// The text that is parsed. The tokenizer has a copy of its own.
    pub(crate) text: &'t str,
    pub(crate) actions: &'a mut A,
}

impl<'t, A: Actions<'t>> Builder for ActionBuilder<'t, '_, A> {
    type Node = Tagged<A::Value>;
    type Error = BuildError<A::Error>;

    const TOKEN_BYTES: usize = size_of::<Tagged<A::Value>>();
    const RULE_BYTES: usize = size_of::<Tagged<A::Value>>();

    #[inline]
    fn token(
        &mut self,
        parser: &LrParser,
        _: &Tokenizer,
        lookahead: &Lookahead,
    ) -> Result<Self::Node, Self::Error> {
        let Lookahead { terminal, probe } = lookahead;
        let lexeme = Lexeme::new(self.text, probe.start, probe.next_start, probe.line);
        self.actions
            .token(parser.table.symbol(*terminal).as_str(), lexeme)
            .map(|value| Tagged { value, rule: None })
            .map_err(BuildError::Action)
    }

    #[inline]
    fn rule(
        &mut self,
        parser: &LrParser,
        rule: usize,
        nodes: &mut Vec<Self::Node>,
        first: usize,
        span: Span,
    ) -> Result<Self::Node, Self::Error> {
        let children = nodes.drain(first..);
        let name = parser.names[rule].as_str();
        let children = Children::new(children, span);
        let value = if parser.is_generated {
            self.actions.numbered_rule(rule, name, children)
        } else {
            self.actions.rule(name, children)
        };
        value
            .map(|value| Tagged {
                value,
                rule: Some(rule as u32),
            })
            .map_err(BuildError::Action)
    }

    fn missing(&mut self) -> Result<Self::Node, Self::Error> {
        self.actions
            .missing()
            .map(|value| Tagged { value, rule: None })
            .map_err(BuildError::Action)
    }

    fn root(
        &mut self,
        name: &str,
        mut children: Vec<Self::Node>,
        span: Span,
    ) -> Result<Self::Node, Self::Error> {
        self.actions
            .rule(name, Children::new(children.drain(..), span))
            .map(|value| Tagged { value, rule: None })
            .map_err(BuildError::Action)
    }

    fn is_alias(&self, parser: &LrParser, rule: &Rule, children: &[Self::Node]) -> bool {
        if let [
            Tagged {
                rule: Some(child), ..
            },
        ] = children
            && let Some(aliases) = rule.rule_option.alias_rule()
        {
            let name = parser.rules[*child as usize].origin.as_str();
            return aliases.iter().any(|alias| alias == name);
        }
        false
    }

    fn is_rejection(error: &Self::Error) -> bool {
        matches!(error, BuildError::Parser(error) if is_rejection(error))
    }
}

/// A conflict between reductions: the symbols that lead there, each with the state after it, the
/// next terminal and the possible actions.
type PriorityConflict<'p> = (Vec<(Arc<Symbol>, usize)>, usize, &'p [ParseAction]);

/// Runs an LR automaton described by ACTION and GOTO tables. State 0 is the initial state.
pub(crate) struct LrParser {
    parser_frontend: Arc<GrammarRuntime>,
    parser_conf: Arc<ParserConfig>,
    rules: Vec<Arc<Rule>>,
    table: LrTable,
    /// Whether tokens are left out of the tree, for each terminal of the table.
    is_hidden: Vec<bool>,
    /// Whether some rules keep hidden tokens, for each terminal of the table.
    is_undecided: Vec<bool>,
    /// The name that the tree node of each rule ends up with.
    names: Vec<NodeName>,
    shapes: Vec<Shape>,
    /// Whether tokens can contain a line break, for each terminal of the table.
    may_have_newlines: Vec<bool>,
    /// Whether generated code knows the numbers of the rules.
    is_generated: bool,
    lexer: Option<Lexer>,
    /// The terminals of `%indent`.
    indent: Option<IndentTerminals>,
    labels: ThreadLocal<Labels>,
    /// What CLR does where these LALR tables have conflicts, once a hint needed it. It is `None`
    /// inside if that would take too long.
    split_conflicts: OnceLock<Option<SplitConflicts>>,
    /// The rule whose priority counts for each rule, once a hint needed it. It is `None` for a part
    /// that several rules share.
    priority_owners: OnceLock<Vec<Option<Arc<Symbol>>>>,
}

/// The numbers of the terminals in `%indent`.
struct IndentTerminals {
    newline: usize,
    indent: usize,
    dedent: usize,
    opening: Vec<usize>,
    closing: Vec<usize>,
}

impl IndentTerminals {
    /// Returns `None` if the table does not have all of them, so that no text can use them.
    fn new(indent: &Indent, table: &LrTable) -> Option<Self> {
        let number = |symbol: &Arc<Symbol>| table.terminals().iter().position(|it| it == symbol);
        let (opening, closing): (Vec<_>, Vec<_>) = indent.brackets.iter().cloned().unzip();
        let numbers = |symbols: &[Arc<Symbol>]| -> Option<Vec<usize>> {
            symbols.iter().map(number).collect()
        };
        Some(Self {
            newline: number(&indent.newline)?,
            indent: number(&indent.indent)?,
            dedent: number(&indent.dedent)?,
            opening: numbers(&opening)?,
            closing: numbers(&closing)?,
        })
    }
}

/// What reducing by a rule does, without having to look at the rule itself.
#[derive(Clone, Copy)]
struct Shape {
    /// Number of symbols of the rule.
    len: u32,
    node: NodeKind,
}

/// When a rule gets a node of its own.
#[derive(Clone, Copy, Eq, PartialEq)]
enum NodeKind {
    Never,
    /// Unless there is a single child.
    UnlessOne,
    /// Unless the only child is the node of an alias.
    UnlessAlias,
    Always,
}

impl Shape {
    fn new(rule: &Rule) -> Self {
        let meta = &rule.rule_option;
        Self {
            len: rule.expansion.len() as u32,
            node: if is_hidden_name(rule.origin.as_str()) {
                NodeKind::Never
            } else if meta.is_expand() {
                NodeKind::UnlessOne
            } else if meta.alias_rule().is_some_and(|aliases| !aliases.is_empty()) {
                NodeKind::UnlessAlias
            } else {
                NodeKind::Always
            },
        }
    }
}

impl LrParser {
    /// Creates a parser from the states of an automaton for `grammar`.
    ///
    /// Without `use_priorities`, conflicts between reductions stay conflicts.
    pub(crate) fn new(
        parser_frontend: Arc<GrammarRuntime>,
        parser_conf: Arc<ParserConfig>,
        grammar: LrGrammar,
        states: &[LrState],
        use_priorities: bool,
    ) -> Self {
        let table = LrTable::new(&parser_frontend, &grammar, states, use_priorities);

        #[cfg(feature = "debug")]
        if parser_conf.debug {
            table.debug(&grammar.rules);
        }

        Self::from_table(parser_frontend, parser_conf, grammar.rules, table)
    }

    /// Creates a parser from a table in its final form.
    pub(crate) fn from_table(
        parser_frontend: Arc<GrammarRuntime>,
        parser_conf: Arc<ParserConfig>,
        rules: Vec<Arc<Rule>>,
        table: LrTable,
    ) -> Self {
        let lexer = parser_frontend.get_lexer();
        let is_dropped = |symbol: &Arc<Symbol>| {
            lexer
                .get_terminal_def(symbol)
                .is_some_and(|def| parser_conf.drops(def))
        };
        let is_hidden = table
            .terminals()
            .iter()
            .map(|symbol| is_hidden_name(symbol.as_str()) || is_dropped(symbol))
            .collect();
        let kept = kept_terminals(rules.iter());
        let is_undecided = table
            .terminals()
            .iter()
            .map(|symbol| kept.contains(symbol) && is_dropped(symbol))
            .collect();

        let names = rules
            .iter()
            .map(|rule| {
                let name = rule.origin.node_name();
                match name.find(ALIAS_SEPARATOR) {
                    Some(end) => name[..end].into(),
                    None => name,
                }
            })
            .collect();

        let may_have_newlines = table
            .terminals()
            .iter()
            .map(|symbol| {
                lexer
                    .get_terminal_def(symbol)
                    .is_some_and(|def| def.may_have_newlines())
            })
            .collect();

        let indent = parser_frontend.get_parser().indent();
        let indent = indent.and_then(|indent| IndentTerminals::new(indent, &table));

        Self {
            shapes: rules.iter().map(|rule| Shape::new(rule)).collect(),
            parser_frontend,
            parser_conf,
            rules,
            table,
            is_hidden,
            is_undecided,
            names,
            may_have_newlines,
            is_generated: false,
            lexer: None,
            indent,
            labels: ThreadLocal::new(),
            split_conflicts: OnceLock::new(),
            priority_owners: OnceLock::new(),
        }
    }

    /// Returns a builder for trees, to be used on this thread.
    pub(crate) fn tree_builder(&self) -> TreeBuilder<'_> {
        TreeBuilder {
            labels: self
                .labels
                .get_or(|| Labels::new(&self.rules, self.table.terminals())),
        }
    }

    /// Marks a parser whose numbers of rules and terminals are known to generated code.
    pub(crate) fn with_generated(self, lexer: Option<Lexer>) -> Self {
        Self {
            is_generated: true,
            lexer,
            ..self
        }
    }

    pub(crate) fn names(&self) -> &[NodeName] {
        &self.names
    }

    pub(crate) fn rules(&self) -> &[Arc<Rule>] {
        &self.rules
    }

    pub(crate) fn table(&self) -> &LrTable {
        &self.table
    }

    /// Parses with the preferred token at every position, without trying the others.
    pub(crate) fn run_preferred<B: Builder>(
        &self,
        tokenizer: &mut Tokenizer,
        builder: &mut B,
    ) -> Result<B::Node, B::Error> {
        self.run(tokenizer, builder, |tokenizer, state| {
            self.any_lookahead(tokenizer, state)
        })
    }

    /// Like `run_preferred`, but fails if several tokens are equally good somewhere, or if a
    /// token matches nothing. Without conflicts in the tables, a tree that this returns is the
    /// only one that an Earley parser can find with its preferred tokens.
    pub(crate) fn parse_unique(&self, tokenizer: &mut Tokenizer) -> Result<Ast, SwiftletError> {
        self.run_unique(tokenizer, &mut self.tree_builder())
    }

    /// Like `parse_unique`, for any builder.
    pub(crate) fn run_unique<B: Builder>(
        &self,
        tokenizer: &mut Tokenizer,
        builder: &mut B,
    ) -> Result<B::Node, B::Error> {
        self.run(tokenizer, builder, |tokenizer, state| {
            self.next_token::<true>(tokenizer, state, self.table.expected_in(state))
        })
    }

    /// Like `run_unique`, but also fails if another terminal of the grammar matches as well as the
    /// token, or better, even if it cannot follow. `all` is what `LrTable::expect_all` returns.
    ///
    /// So every tree that an Earley parser can find has the same tokens, even if the tables never
    /// come across the others because of a conflict that `%left` or `%right` settled.
    pub(crate) fn run_certain<B: Builder>(
        &self,
        tokenizer: &mut Tokenizer,
        builder: &mut B,
        all: &Expected,
    ) -> Result<B::Node, B::Error> {
        self.run(tokenizer, builder, |tokenizer, state| {
            self.next_token::<true>(tokenizer, state, all)
        })
    }

    /// Returns whether no action table entry is a conflict.
    pub(crate) fn is_free_of_conflicts(&self) -> bool {
        self.table.first_conflict().is_none()
    }

    /// Returns the error for the conflict in `state` when `terminal` comes next.
    fn conflict(&self, state: usize, terminal: usize) -> SwiftletError {
        let conflict = self.table.conflict(state, terminal);
        // Earley runs into the same conflicts again and again without showing them.
        let (description, hint) = conflict.text.get_or_init(|| {
            let symbol = self.table.symbol(terminal);
            (
                self.describe_conflict(state, symbol, &conflict.actions),
                self.conflict_hint(state, terminal, &conflict.actions),
            )
        });
        ParseError::Conflict {
            description: description.clone(),
            hint: hint.clone(),
        }
        .into()
    }

    /// Describes the conflict between `actions` when `terminal` comes next.
    fn describe_conflict(
        &self,
        state: usize,
        terminal: &Arc<Symbol>,
        actions: &[ParseAction],
    ) -> String {
        let mut choices: Vec<String> = actions
            .iter()
            .map(|action| match action {
                ParseAction::Reduce(rule) => format!("finish {} (reduce)", self.rule_text(*rule)),
                ParseAction::Shift(_) => "read on (shift)".to_string(),
                ParseAction::Accepted => "accept the text".to_string(),
            })
            .collect();
        choices.sort();
        let path = self.table.path_to(state, &self.rules).into_iter();
        let path: Vec<Arc<Symbol>> = path.map(|(symbol, _)| symbol).collect();
        let before = if path.is_empty() {
            "at the start".to_string()
        } else {
            format!("after `{}`", self.path_text(&path))
        };
        let next = if *terminal == get_last_symbol() {
            "at the end of the text".to_string()
        } else {
            format!("before {}", self.symbol_text(terminal))
        };
        format!(
            "{before} and {next}, the parser can {}",
            choices.join(" or ")
        )
    }

    /// Suggests how to settle the conflict between `actions` when `terminal` comes next.
    fn conflict_hint(&self, state: usize, terminal: usize, actions: &[ParseAction]) -> String {
        const EARLEY: &str = "Earley accepts this grammar as it is.";

        let conflict = (state, terminal);
        let terminal = self.table.symbol(terminal);
        let reduced: Vec<&Arc<Rule>> = actions
            .iter()
            .filter_map(|action| match action {
                ParseAction::Reduce(rule) => Some(&self.rules[*rule]),
                _ => None,
            })
            .collect();
        let can_shift = actions
            .iter()
            .any(|action| matches!(action, ParseAction::Shift(_)));
        let next = self.symbol_text(terminal);
        if let [rule] = reduced.as_slice()
            && can_shift
            && let operators = self.operators(rule)
            && let Some(operator) = operators.first()
        {
            let operator = self.symbol_text(operator);
            // A keyword such as `"then"`, but not the name before the nested rule.
            if operator.starts_with('"') && self.is_longer_rule(rule, terminal) {
                return format!(
                    "add `%right {operator} {next}` to the grammar to read on, so that {next} \
belongs to the closest {operator}. {EARLEY}"
                );
            }
            if self.is_operator(rule, terminal) {
                return if operators.contains(&terminal) {
                    let all: Vec<String> = operators
                        .iter()
                        .map(|symbol| self.symbol_text(symbol))
                        .collect();
                    let all = all.join(" ");
                    format!(
                        "add `%left {all}` to the grammar to group from the left, or \
`%right {all}` to group from the right. {EARLEY}"
                    )
                } else {
                    format!(
                        "give {operator} and {next} a precedence with `%left` or `%right` in the \
grammar. Later lines bind tighter. {EARLEY}"
                    )
                };
            }
        }
        let is_lalr = matches!(self.parser_conf.algorithm, Algorithm::LALR);
        // A priority belongs to a rule with a name, not to one of its alternatives. So two
        // alternatives of a rule leave fewer names than actions.
        let mut names: Vec<String> = actions
            .iter()
            .filter_map(|action| match action {
                ParseAction::Reduce(rule) => self.priority_owner(*rule),
                _ => None,
            })
            .map(|owner| self.symbol_text(owner))
            .collect();
        names.sort();
        names.dedup();
        if !can_shift && names.len() == actions.len() {
            return format!(
                "{} {EARLEY}",
                self.priority_hint(conflict, &names, &reduced)
            );
        }
        let clr = if !can_shift && is_lalr {
            "try CLR, which accepts a few more grammars than LALR. Or "
        } else {
            ""
        };
        format!("{clr}change the rules so that the next token decides. {EARLEY}")
    }

    /// Returns the name of the rule whose priority counts for `rule`. For an alias or a part such as
    /// `(a | b)`, it is the rule that contains it.
    fn priority_owner(&self, rule: usize) -> Option<&Arc<Symbol>> {
        let owners = self.priority_owners.get_or_init(|| self.find_owners());
        owners[rule].as_ref()
    }

    fn find_owners(&self) -> Vec<Option<Arc<Symbol>>> {
        let mut owner_of_alias: FxHashMap<&str, &Arc<Symbol>> = FxHashMap::default();
        let mut users: FxHashMap<&Arc<Symbol>, Vec<&Rule>> = FxHashMap::default();
        for rule in &self.rules {
            for alias in rule.rule_option.alias_rule().unwrap_or_default() {
                owner_of_alias.insert(alias, &rule.origin);
            }
            for symbol in rule.expansion.iter().filter(|symbol| !symbol.is_terminal()) {
                users.entry(symbol).or_default().push(rule);
            }
        }
        let owner = |rule: &Arc<Rule>| {
            let (mut found, mut seen) = (None, FxHashSet::default());
            let mut pending: Vec<&Rule> = vec![rule];
            while let Some(rule) = pending.pop() {
                if rule.rule_option.is_helper() {
                    if seen.insert(&rule.origin) {
                        pending.extend(users.get(&rule.origin).into_iter().flatten());
                    }
                    continue;
                }
                let alias_owner = owner_of_alias.get(rule.origin.as_str());
                let owner = match alias_owner {
                    Some(owner) if rule.rule_option.is_alias() => *owner,
                    _ => &rule.origin,
                };
                if found.is_some_and(|found| found != owner) {
                    return None;
                }
                found = Some(owner);
            }
            found.cloned()
        };
        self.rules.iter().map(owner).collect()
    }

    /// Returns whether the priority of the rule `name` counts for `rule`.
    fn is_owned_by(&self, rule: usize, name: &str) -> bool {
        let owner = self.priority_owner(rule);
        owner.is_some_and(|owner| owner.as_str() == name)
    }

    /// Suggests how to settle a conflict between the `reduced` rules, which could all get a
    /// priority. `names` has their names.
    ///
    /// LALR can have the conflict only because it merges states. A priority then makes it reject
    /// valid texts. With both algorithms, it also does if only a later token decides.
    fn priority_hint(
        &self,
        (state, terminal): (usize, usize),
        names: &[String],
        reduced: &[&Arc<Rule>],
    ) -> String {
        match self.parser_conf.algorithm {
            Algorithm::LALR => {}
            Algorithm::CLR => {
                return self.safe_priority_hint((state, terminal), names, reduced, names);
            }
            // It never shows a hint.
            Algorithm::Earley => return String::new(),
        }
        let split = self.split_conflicts.get_or_init(|| {
            let start = non_terms!(self.parser_conf.start);
            SplitConflicts::new(&self.parser_frontend, start, &self.table)
        });
        let Some(split) = split else {
            return format!(
                "try CLR, which accepts a few more grammars than LALR. If CLR has this conflict \
too, {} there.",
                Self::priorities(&names[0], false, names, reduced)
            );
        };
        if !split.is_in_clr(state, terminal) {
            return "try CLR, which does not have this conflict.".to_string();
        }
        let can_prefer =
            |name: &&String| split.can_prefer(&self.table, |rule| self.is_owned_by(rule, name));
        let in_lalr: Vec<String> = names.iter().filter(can_prefer).cloned().collect();
        self.safe_priority_hint((state, terminal), names, reduced, &in_lalr)
    }

    /// Suggests a priority for one of the rules in `names` that loses no texts because of a later
    /// token. Those in `in_lalr` lose none with LALR either, and CLR has all of them there.
    fn safe_priority_hint(
        &self,
        (state, terminal): (usize, usize),
        names: &[String],
        reduced: &[&Arc<Rule>],
        in_lalr: &[String],
    ) -> String {
        let mut search = LostTexts::new(&self.table, &self.rules);
        let conflicts = self.priority_conflicts((state, terminal));
        let mut safe: Vec<&String> = Vec::new();
        let mut lost = None;
        let mut is_sure = true;
        for name in names {
            let mut is_safe = true;
            for (index, (path, terminal, actions)) in conflicts.iter().enumerate() {
                let rule = actions.iter().find_map(|action| match action {
                    ParseAction::Reduce(rule) if self.is_owned_by(*rule, name) => Some(*rule),
                    _ => None,
                });
                let Some(rule) = rule else { continue };
                let states = path.iter().map(|(_, state)| *state);
                match search.prefer(states, *terminal, rule) {
                    Preference::Loses(text) => {
                        lost = lost.or_else(|| Some((name, self.lost_text(path, &text))));
                        is_safe = false;
                        break;
                    }
                    // The hint is about the first one.
                    Preference::Unknown => is_sure &= index > 0,
                    Preference::Fine => {}
                }
            }
            if is_safe {
                safe.push(name);
            }
        }
        let Some(best) = safe
            .iter()
            .find(|name| in_lalr.contains(name))
            .or(safe.first())
        else {
            let reason = lost.map_or(String::new(), |(name, lost)| {
                format!(" A priority for `{name}` would reject {lost}.")
            });
            return format!("change the rules so that the next token decides.{reason}");
        };
        // Whether one of the others would be as good.
        let is_only = lost.is_some() || (in_lalr.contains(best) && in_lalr.len() < names.len());
        let one = Self::priorities(best, is_only, names, reduced);
        let hint = if !in_lalr.contains(best) {
            format!("use CLR and {one}. With LALR, a priority would reject valid texts.")
        } else if let Some((name, lost)) = lost {
            format!("{one}. Preferring `{name}` would reject {lost}.")
        } else if in_lalr.len() < names.len() {
            format!(
                "{one}. With LALR, preferring another rule here would reject \
valid texts."
            )
        } else {
            format!("{one}.")
        };
        if is_sure {
            hint
        } else {
            format!("{hint} This is only right if all of these rules fit the same texts.")
        }
    }

    /// Returns the conflicts that priorities settle, starting with `first`: the fewest symbols that
    /// lead there, the next terminal and the possible actions. Large grammars can have thousands of
    /// them, so this is not always all of them.
    fn priority_conflicts(&self, first: (usize, usize)) -> Vec<PriorityConflict<'_>> {
        const MAX_CONFLICTS: usize = 50;

        let is_shift = |action: &ParseAction| matches!(action, ParseAction::Shift(_));
        let conflicts = self.table.conflicts().iter();
        let mut places: Vec<(usize, usize)> = conflicts
            .filter(|(place, conflict)| **place != first && !conflict.actions.iter().any(is_shift))
            .map(|(place, _)| *place)
            .collect();
        // The same grammar always gets the same hint.
        places.sort_unstable();
        std::iter::once(first)
            .chain(places)
            .take(MAX_CONFLICTS)
            .map(|(state, terminal)| {
                let path = self.table.path_to(state, &self.rules);
                let actions = self.table.conflict(state, terminal).actions.as_slice();
                (path, terminal, actions)
            })
            .collect()
    }

    /// Describes the texts that go on with the terminals in `text` after `path`.
    fn lost_text(&self, path: &[(Arc<Symbol>, usize)], text: &[usize]) -> String {
        let kind = if text.last() == Some(&END) {
            "the valid text"
        } else {
            "valid texts that start with"
        };
        let text = text.iter().filter(|terminal| **terminal != END);
        let text = text.map(|terminal| self.table.symbol(*terminal));
        let symbols = path.iter().map(|(symbol, _)| symbol).chain(text);
        let symbols: Vec<Arc<Symbol>> = symbols.cloned().collect();
        format!("{kind} `{}`", self.path_text(&symbols))
    }

    /// Tells which priorities make `best` win against the other rules in `names`. They only count
    /// if they all differ. Without `is_only`, `best` is just an example.
    fn priorities(
        best: &String,
        is_only: bool,
        names: &[String],
        reduced: &[&Arc<Rule>],
    ) -> String {
        if names.len() == 2 {
            let highest = reduced
                .iter()
                .map(|rule| rule.rule_option.priorities().1)
                .max();
            let priority = highest.map_or(2, |highest| (highest + 1).max(2));
            return if is_only {
                format!("give `{best}` a priority, as in `{best}.{priority}: …`")
            } else {
                format!("give the rule to prefer a priority, such as `{best}.{priority}: …`")
            };
        }
        let others = names.iter().filter(|name| *name != best);
        let all = std::iter::once(best).chain(others).enumerate();
        let all: Vec<String> = all
            .map(|(index, name)| format!("`{name}.{}: …`", names.len() - index))
            .collect();
        let winner = if is_only {
            format!("`{best}`")
        } else {
            "the one to prefer".to_string()
        };
        format!(
            "give each of the rules a different priority, with the highest for {winner}, such as {}",
            all.join(", ")
        )
    }

    /// Returns whether `rule` ends with an operand that the operator `next` can also follow, as in
    /// `e: e "+" e`.
    fn is_operator(&self, rule: &Rule, next: &Arc<Symbol>) -> bool {
        let Some(operand) = rule.expansion.last() else {
            return false;
        };
        self.stands_for(operand, &rule.origin)
            && self.rules.iter().any(|other| {
                other.expansion.first() == Some(operand)
                    && self.has_choice(other.expansion.get(1), next)
                    && self.stands_for(operand, &other.origin)
            })
    }

    /// Returns whether another rule starts like all of `rule` and goes on with `next`, as in
    /// `"if" e "then" s` and `"if" e "then" s "else" s`.
    fn is_longer_rule(&self, rule: &Rule, next: &Arc<Symbol>) -> bool {
        let length = rule.expansion.len();
        let ends_open = rule.expansion.last();
        ends_open.is_some_and(|last| self.stands_for(last, &rule.origin))
            && self.rules.iter().any(|other| {
                other.expansion.starts_with(&rule.expansion)
                    && self.has_choice(other.expansion.get(length), next)
            })
    }

    /// Returns whether `symbol` can be just a `part`, through rules with a single symbol.
    fn stands_for(&self, symbol: &Arc<Symbol>, part: &Arc<Symbol>) -> bool {
        let mut users = vec![part];
        let mut index = 0;
        while let Some(part) = users.get(index).copied() {
            if part == symbol {
                return true;
            }
            for rule in &self.rules {
                if rule.expansion.as_slice() == std::slice::from_ref(part)
                    && !users.contains(&&rule.origin)
                {
                    users.push(&rule.origin);
                }
            }
            index += 1;
        }
        false
    }

    fn has_choice(&self, symbol: Option<&Arc<Symbol>>, terminal: &Arc<Symbol>) -> bool {
        symbol.is_some_and(|symbol| self.choices_of(symbol).contains(&terminal))
    }

    /// Returns the terminals that the precedence of `rule` can come from.
    fn operators<'a>(&'a self, rule: &'a Rule) -> Vec<&'a Arc<Symbol>> {
        let mut operators = rule.expansion.iter().rev();
        operators
            .find_map(|symbol| Some(self.choices_of(symbol)).filter(|found| !found.is_empty()))
            .unwrap_or_default()
    }

    /// Returns a terminal, or the terminals of a group such as `("+" | "-")`.
    fn choices_of<'a>(&'a self, symbol: &'a Arc<Symbol>) -> Vec<&'a Arc<Symbol>> {
        if symbol.is_terminal() {
            return vec![symbol];
        }
        if !self.is_helper(symbol) {
            return Vec::new();
        }
        self.rules
            .iter()
            .filter(|rule| rule.origin == *symbol && rule.expansion.len() == 1)
            .map(|rule| &rule.expansion[0])
            .filter(|symbol| symbol.is_terminal())
            .collect()
    }

    /// Writes a rule the way the grammar does. A generated rule is named by where it is used.
    fn rule_text(&self, index: usize) -> String {
        let rule = &self.rules[index];
        let expansion = self.expansion_text(&rule.expansion);
        let mut origin = &rule.origin;
        let mut is_whole_rule = true;
        while self.is_helper(origin) {
            let Some(user) = self
                .rules
                .iter()
                .find(|rule| rule.origin != *origin && rule.expansion.contains(origin))
            else {
                break;
            };
            is_whole_rule &= user.expansion.len() == 1 && !self.is_repetition(origin);
            origin = &user.origin;
        }
        let origin = self.symbol_text(origin);
        if is_whole_rule {
            format!("`{origin} -> {expansion}`")
        } else {
            format!("`{expansion}` in `{origin}`")
        }
    }

    /// Writes the last symbols of a text. The others do not matter.
    fn path_text(&self, path: &[Arc<Symbol>]) -> String {
        const MAX_SYMBOLS: usize = 10;

        let skipped = path.len().saturating_sub(MAX_SYMBOLS);
        let dots = if skipped > 0 { "… " } else { "" };
        format!("{dots}{}", self.expansion_text(&path[skipped..]))
    }

    fn expansion_text(&self, expansion: &[Arc<Symbol>]) -> String {
        if expansion.is_empty() {
            return "(nothing)".to_string();
        }
        let symbols: Vec<String> = expansion.iter().map(|sym| self.symbol_text(sym)).collect();
        symbols.join(" ")
    }

    /// Writes a symbol the way the grammar does, instead of by a generated name.
    fn symbol_text(&self, symbol: &Arc<Symbol>) -> String {
        /// Longer choices would bury the rest of the message.
        const MAX_CHOICES: usize = 4;

        if symbol.is_terminal() {
            let terminal = self.parser_frontend.get_lexer().get_terminal_def(symbol);
            return terminal.map_or_else(
                || symbol.as_str().to_string(),
                |terminal| terminal.display_name(),
            );
        }
        if !self.is_helper(symbol) {
            return without_alias_suffix(symbol.as_str()).to_string();
        }
        let choices: Vec<&Arc<Rule>> = self
            .rules
            .iter()
            .filter(|rule| rule.origin == *symbol)
            .filter(|rule| rule.expansion.first().is_none_or(|first| first != symbol))
            .collect();
        let repeat = if self.is_repetition(symbol) { "+" } else { "" };
        match choices.as_slice() {
            [rule] if rule.len() == 1 => {
                format!("{}{repeat}", self.symbol_text(&rule.expansion[0]))
            }
            choices if choices.len() > MAX_CHOICES => format!("(…){repeat}"),
            choices => {
                let choices: Vec<String> = choices
                    .iter()
                    .map(|rule| self.expansion_text(&rule.expansion))
                    .collect();
                format!("({}){repeat}", choices.join(" | "))
            }
        }
    }

    fn is_helper(&self, symbol: &Arc<Symbol>) -> bool {
        self.rules
            .iter()
            .any(|rule| rule.origin == *symbol && rule.rule_option.is_helper())
    }

    /// Returns whether a helper stands for `x+`, which refers to itself.
    fn is_repetition(&self, symbol: &Arc<Symbol>) -> bool {
        self.rules.iter().any(|rule| {
            rule.origin == *symbol && rule.expansion.first().is_some_and(|sym| sym == symbol)
        })
    }

    #[inline]
    /// Executes reduce action and performs goto transition. `missing` is the number of nodes that
    /// `fill` added for this rule.
    fn reduce_action<B: Builder>(
        &self,
        pos: usize,
        missing: usize,
        stack: &mut Vec<StackEntry>,
        nodes: &mut Vec<B::Node>,
        memory: &Memory,
        builder: &mut B,
    ) -> Result<(), B::Error> {
        let shape = self.shapes[pos];
        let below = stack.len() - shape.len as usize;
        let first_node = stack
            .get(below)
            .map_or(nodes.len() - missing, |entry| entry.first_node);

        // The nodes of a hidden rule, and the only node of an expanded or aliased one, already
        // are where the rule that uses them looks for its children.
        let children = &nodes[first_node..];
        let is_inlined = match shape.node {
            NodeKind::Never => true,
            NodeKind::UnlessOne => children.len() == 1,
            NodeKind::UnlessAlias => builder.is_alias(self, &self.rules[pos], children),
            NodeKind::Always => false,
        };
        // A single symbol keeps its span, and most of these rules get no node that needs it.
        let span = if shape.len == 1 && is_inlined {
            Span::NONE
        } else {
            Self::span(&stack[below..])
        };
        if !is_inlined {
            let node = builder.rule(self, pos, nodes, first_node, span)?;
            nodes.push(node);
            memory.add(B::RULE_BYTES)?;
        }

        // The entry at the bottom is never part of a rule.
        let Some(state) = self.table.goto(stack[below - 1].state, pos) else {
            let name = self.rules[pos].origin.get_value();
            return Err(SwiftletError::from(ParseError::Transition(name)).into());
        };
        if shape.len == 1 {
            // Just one symbol takes the place of another.
            stack[below].state = state;
        } else {
            stack.truncate(below);
            stack.push(StackEntry {
                state,
                first_node,
                span,
            });
        }
        Ok(())
    }

    /// Returns what the symbols of a rule matched together.
    #[inline]
    fn span(symbols: &[StackEntry]) -> Span {
        let [first, rest @ ..] = symbols else {
            return Span::NONE;
        };
        let Some(last) = rest.last() else {
            return first.span;
        };
        if !first.span.is_none() && !last.span.is_none() {
            return first.span.until(last.span);
        }
        let spans = symbols.iter().map(|entry| entry.span);
        spans.fold(Span::NONE, Span::join)
    }

    /// Adds the nodes for what is missing in rule `pos` before it is reduced.
    fn fill<B: Builder>(
        &self,
        pos: usize,
        stack: &[StackEntry],
        undecided: &mut [Undecided],
        nodes: &mut Vec<B::Node>,
        builder: &mut B,
    ) -> Result<(), B::Error> {
        let below = stack.len() - self.shapes[pos].len as usize;
        // From the last one on, so that the places of the others stay right.
        for before in self.rules[pos].missing.iter().rev() {
            let place = below + before;
            let index = stack.get(place).map_or(nodes.len(), |next| next.first_node);
            nodes.insert(index, builder.missing()?);
            let later = undecided.iter_mut().rev();
            later
                .take_while(|token| token.place >= place)
                .for_each(|token| token.next_node += 1);
        }
        Ok(())
    }

    /// Settles which undecided tokens stay in the tree before rule `pos` is reduced, adds them to
    /// `nodes` and returns how many there are. A helper rule leaves that to the rule that uses it.
    fn settle<B: Builder>(
        &self,
        pos: usize,
        height: usize,
        undecided: &mut Vec<Undecided>,
        tokenizer: &Tokenizer,
        nodes: &mut Vec<B::Node>,
        builder: &mut B,
    ) -> Result<usize, B::Error> {
        let meta = &self.rules[pos].rule_option;
        let below = height - self.shapes[pos].len as usize;
        if meta.is_helper() {
            // From now on, they are part of the helper's own symbol.
            let moved = undecided
                .iter_mut()
                .rev()
                .take_while(|token| token.place > below);
            moved.for_each(|token| token.place = below);
            return Ok(0);
        }
        let first = undecided.partition_point(|token| token.place < below);
        let mut tokens = Vec::new();
        for token in undecided.drain(first..) {
            let symbol = self.table.symbol(token.lookahead.terminal);
            if meta.kept_strings().keeps(symbol) {
                let node = builder.token(self, tokenizer, &token.lookahead)?;
                tokens.push((token.next_node, node));
            }
        }
        let added = tokens.len();
        insert_tokens(nodes, tokens);
        Ok(added)
    }

    /// Returns the next token, which can also be one that `%indent` adds.
    #[inline]
    fn any_lookahead(&self, tokenizer: &mut Tokenizer, state: usize) -> Lookahead {
        match &self.indent {
            None => self.get_lookahead(tokenizer, state),
            Some(terminals) => self.next_in_lines(terminals, tokenizer, state),
        }
    }

    /// Does the work of `any_lookahead` for grammars with `%indent`.
    #[inline(never)]
    fn next_in_lines(
        &self,
        terminals: &IndentTerminals,
        tokenizer: &mut Tokenizer,
        state: usize,
    ) -> Lookahead {
        if let Some(lookahead) = self.next_change(terminals, tokenizer) {
            return lookahead;
        }
        loop {
            let lookahead = self.get_lookahead(tokenizer, state);
            if lookahead.probe.is_empty() {
                let mut at_end = self.tokens_at_end(terminals, tokenizer, state);
                if !at_end.is_empty() {
                    let (lookahead, lines) = at_end.swap_remove(0);
                    tokenizer.set_lines(lines);
                    return lookahead;
                }
            } else if lookahead.terminal == terminals.newline
                && tokenizer.lines().is_some_and(|lines| lines.brackets > 0)
            {
                continue;
            }
            Self::follow_line(terminals, tokenizer, &lookahead);
            return lookahead;
        }
    }

    /// Goes to the next line if one has ended. Returns the terminal for the change of its
    /// indentation if there is one, or one that fails the parse if the change is wrong.
    fn next_change(
        &self,
        terminals: &IndentTerminals,
        tokenizer: &mut Tokenizer,
    ) -> Option<Lookahead> {
        tokenizer.start_line();
        let (start, line) = tokenizer.position();
        let lines = tokenizer.lines_mut()?;
        let line_end = lines.line_end;
        Some(match lines.compare()? {
            Change::Deeper => Lookahead::between(terminals.indent, (start, line)),
            // The block must not reach into the line that follows it.
            Change::Back => Lookahead::between(terminals.dedent, line_end),
            Change::NoSuchLevel => self.sentinel(UNEXPECTED),
        })
    }

    /// Returns the tokens that `%indent` adds at the end of the text, in order of preference, each
    /// with the state of the lines after it. There are none before the end, between brackets, or if
    /// the text can just end.
    fn tokens_at_end(
        &self,
        terminals: &IndentTerminals,
        tokenizer: &Tokenizer,
        state: usize,
    ) -> Vec<(Lookahead, Option<Box<Lines>>)> {
        let mut tokens = Vec::new();
        let Some(lines) = tokenizer.lines() else {
            return tokens;
        };
        if lines.brackets > 0 || !tokenizer.at_end() {
            return tokens;
        }
        let accepts = |terminal| self.table.action(state, terminal) != Cell::Error;
        let cursor = tokenizer.position();
        let is_line_open = lines.place == Place::Inside;
        if lines.has_block() && (accepts(terminals.dedent) || accepts(END)) {
            let mut next = lines.clone();
            next.end_block();
            let end = if is_line_open { cursor } else { lines.line_end };
            let token = Lookahead::between(terminals.dedent, end);
            tokens.push((token, Some(Box::new(next))));
        }
        // The last line can end without a line break.
        if is_line_open && accepts(terminals.newline) && (lines.has_block() || !accepts(END)) {
            let mut next = lines.clone();
            next.place = Place::After;
            next.line_end = cursor;
            let token = Lookahead::between(terminals.newline, cursor);
            tokens.push((token, Some(Box::new(next))));
        }
        tokens
    }

    /// Updates the state of the lines for a token of the text.
    fn follow_line(terminals: &IndentTerminals, tokenizer: &mut Tokenizer, lookahead: &Lookahead) {
        let Lookahead { terminal, probe } = lookahead;
        let break_at = (*terminal == terminals.newline)
            .then(|| tokenizer.get_text()[probe.start..probe.next_start].rfind('\n'));
        let Some(lines) = tokenizer.lines_mut() else {
            return;
        };
        let brackets = lines.brackets;
        if let Some(at) = break_at {
            lines.place = at.map_or(Place::After, |at| Place::Start(probe.start + at + 1));
            lines.line_end = (probe.next_start, probe.next_line);
        } else if *terminal != END && *terminal != UNEXPECTED {
            lines.place = Place::Inside;
            if terminals.opening.contains(terminal) {
                tokenizer.set_brackets(brackets + 1);
            } else if terminals.closing.contains(terminal) {
                tokenizer.set_brackets(brackets.saturating_sub(1));
            }
        }
    }

    /// Scans for the next token in `state` by probing all terminals expected there,
    /// returning the highest-priority match. When nothing matches, returns the `$END` sentinel if
    /// the input is used up, and otherwise a sentinel that has no action and so fails the parse.
    ///
    /// Among matches of equal priority the first to start wins, so that a token is not skipped as
    /// ignored text, then the longest; the order of the list breaks ties.
    /// A zero-width match is only used when no other terminal matches and the input cannot end.
    ///
    /// The terminal list is pre-sorted at construction time so no allocation occurs here. Only
    /// terminals that can start with the next character are probed.
    #[inline]
    fn get_lookahead(&self, tokenizer: &mut Tokenizer, state: usize) -> Lookahead {
        if let Some(lexer) = self.lexer
            && let Some(lookahead) = self.generated_lookahead(lexer, tokenizer, state)
        {
            return lookahead;
        }
        self.next_token::<false>(tokenizer, state, self.table.expected_in(state))
    }

    /// Lets generated code look for the next token. It finds the same one as `next_token`, or none.
    #[inline]
    fn generated_lookahead(
        &self,
        lexer: Lexer,
        tokenizer: &mut Tokenizer,
        state: usize,
    ) -> Option<Lookahead> {
        let (from, line) = tokenizer.position();
        let text = tokenizer.get_text();
        let Found {
            terminal,
            start,
            end,
        } = lexer(self.table.expected_set(state), text, from)?;
        let line = if from == start {
            line
        } else {
            line + count_newlines(&text[from..start])
        };
        let next_line = if self.may_have_newlines[terminal] {
            line + count_newlines(&text[start..end])
        } else {
            line
        };
        tokenizer.commit_position(end, next_line);
        Some(Lookahead {
            terminal,
            probe: TokenProbe {
                start,
                line,
                next_start: end,
                next_line,
                // There is no other match to compare it with.
                priority: 0,
            },
        })
    }

    /// Does the work of `get_lookahead`, looking for the terminals in `expected`. With `UNIQUE`, it returns the sentinel that fails the
    /// parse if another token is as good as the best one, or if only an empty one matches.
    #[inline]
    fn next_token<const UNIQUE: bool>(
        &self,
        tokenizer: &mut Tokenizer,
        state: usize,
        expected: &Expected,
    ) -> Lookahead {
        #[cfg(feature = "debug")]
        if self.parser_conf.debug {
            println!();
            println!("state: {}", state);
            println!("terminal_def: ");
            for (_, def) in self.table.expected(state) {
                println!("\t{:?}", def);
            }
        }

        let mut empty_match = None;
        // Whether the best match is a string in a rule, and whether another one equals it.
        let (mut is_in_rule, mut is_tied) = (false, false);
        let can_start = |byte| expected.has(byte);
        let only_terminal = |byte| expected.only(byte);
        // With a single candidate there is nothing to compare.
        let mut best = tokenizer.probe_only(can_start, only_terminal);
        if best.is_none() {
            tokenizer.look_ahead(|ahead| {
                for (terminal, def) in expected.matching(ahead) {
                    if best
                        .as_ref()
                        .is_some_and(|(_, found)| found.priority > def.priority)
                    {
                        break;
                    }
                    if let Some(probe) = ahead.probe(def) {
                        if probe.is_empty() {
                            empty_match.get_or_insert((*terminal, probe));
                            continue;
                        }
                        if best.as_ref().is_none_or(|(_, found)| {
                            (found.start, probe.next_start) > (probe.start, found.next_start)
                        }) {
                            best = Some((*terminal, probe));
                            (is_in_rule, is_tied) = (def.is_in_rule, false);
                        } else if UNIQUE
                            && def.is_in_rule == is_in_rule
                            && best.as_ref().is_some_and(|(_, found)| {
                                (found.start, found.next_start) == (probe.start, probe.next_start)
                            })
                        {
                            is_tied = true;
                        }
                    }
                }
            });
        }
        if UNIQUE && (is_tied || (best.is_none() && empty_match.is_some())) {
            return self.sentinel(UNEXPECTED);
        }
        if let Some((terminal, probe)) = best {
            let lookahead = Lookahead { terminal, probe };
            #[cfg(feature = "debug")]
            if self.parser_conf.debug {
                println!(
                    "lookahead: {:?}",
                    self.token(tokenizer, &lookahead, self.tree_builder().labels)
                );
            }
            tokenizer.commit_position(probe.next_start, probe.next_line);
            return lookahead;
        }

        let terminal = if tokenizer.at_end() { END } else { UNEXPECTED };
        let max_empty = self.parser_frontend.get_parser().max_empty_matches();
        if let Some((empty, probe)) = empty_match
            && tokenizer.empty_matches() < max_empty
            && self.table.action(state, terminal) == Cell::Error
        {
            tokenizer.commit_position(probe.next_start, probe.next_line);
            return Lookahead {
                terminal: empty,
                probe,
            };
        }

        self.sentinel(terminal)
    }

    /// Creates the token that `lookahead` stands for. It is part of the tree.
    fn token(&self, tokenizer: &Tokenizer, lookahead: &Lookahead, labels: &Labels) -> Token {
        let Lookahead { terminal, probe } = lookahead;
        tokenizer.build_token(
            probe.start,
            probe.next_start,
            probe.line,
            &labels.terminals[*terminal],
            false,
        )
    }

    /// Stands for the end of the input or for unexpected text.
    fn sentinel(&self, terminal: usize) -> Lookahead {
        Lookahead {
            terminal,
            probe: TokenProbe {
                start: 0,
                line: 0,
                next_start: 0,
                next_line: 0,
                priority: 0,
            },
        }
    }
}

impl ParserBackend for LrParser {
    /// Reports the first conflict that precedence and rule priorities do not settle.
    fn check(&self) -> Result<(), SwiftletError> {
        match self.table.first_conflict() {
            Some((state, terminal)) => Err(self.conflict(state, terminal)),
            None => Ok(()),
        }
    }

    /// Drives the shift/reduce loop to completion, returning the root [`Ast`] node.
    ///
    /// Processes tokens one at a time using the precomputed ACTION and GOTO tables.
    /// Returns an error if a conflict can't be resolved by precedence or priority, if a
    /// required GOTO entry is missing, or if the input does not conform to the grammar.
    ///
    /// The preferred token is used at every position. Only if the text does not parse that way
    /// are the other matching tokens tried.
    fn parse(&self, tokenizer: &mut Tokenizer) -> Result<Ast, SwiftletError> {
        self.parse_with(tokenizer, &mut self.tree_builder())
    }
}

/// An entry of the parser stack: a state, and the symbol that led to it.
///
/// The nodes of all symbols are in one list, so that a symbol can stand for any number of them
/// without a list of its own.
struct StackEntry {
    state: usize,
    /// Index of the symbol's first node. Its nodes end where those of the next symbol start.
    first_node: usize,
    /// Where the symbol is in the text.
    span: Span,
}

/// A string that only some rules keep in the tree, before it is known which rule it belongs to.
struct Undecided {
    lookahead: Lookahead,
    /// Index of the stack entry of its symbol.
    place: usize,
    /// Index of the node that comes after it.
    next_node: usize,
}

/// Adds the nodes of `tokens` to `nodes`, each in its place.
fn insert_tokens<N>(nodes: &mut Vec<N>, tokens: Vec<(usize, N)>) {
    let Some(&(first, _)) = tokens.first() else {
        return;
    };
    let mut rest = nodes.split_off(first).into_iter();
    let mut taken = first;
    for (next, token) in tokens {
        nodes.extend(rest.by_ref().take(next - taken));
        taken = next;
        nodes.push(token);
    }
    nodes.extend(rest);
}

/// The next token, with the number of its terminal in the table. It only becomes a [`Token`] if
/// it ends up in the tree, so that the others need no allocation.
#[derive(Clone, Copy)]
pub(crate) struct Lookahead {
    terminal: usize,
    probe: TokenProbe,
}

impl Lookahead {
    /// Creates a token without any text at a cursor of the tokenizer.
    fn between(terminal: usize, (start, line): (usize, usize)) -> Self {
        Self {
            terminal,
            probe: TokenProbe {
                start,
                line,
                next_start: start,
                next_line: line,
                priority: 0,
            },
        }
    }
}

/// Outcome of offering a terminal to a parser stack.
enum Advance {
    Accepted,
    /// The terminal was shifted, giving this stack.
    Shifted(usize),
    Failed,
}

/// An entry of the stack that `find_failure` works on.
struct Matched<'p> {
    symbol: &'p Arc<Symbol>,
    state: usize,
    /// Cursor of the tokenizer before the text that the symbol matches.
    start: (usize, usize),
    /// Whether the symbol matches no tokens.
    is_empty: bool,
}

/// Where an Earley parser that uses its preferred tokens gets stuck.
pub(crate) struct Failure<'p> {
    /// What the tokens so far were reduced to, without symbols that match nothing: each symbol
    /// with the cursor of the tokenizer before it.
    pub(crate) symbols: Vec<(&'p Arc<Symbol>, (usize, usize))>,
    /// Cursor of the tokenizer after the last token.
    pub(crate) end: (usize, usize),
    /// Whether another token was possible somewhere, or the text could have ended before a token.
    pub(crate) has_alternatives: bool,
}

/// Limits the search for another way to split a text into tokens, whose cost could otherwise
/// grow exponentially: this many steps, plus as many again per 100 bytes of text.
const TOKEN_SEARCH_STEPS: usize = 10_000;

/// How often rules may be reduced in a row, besides once per rule for every stack entry. Rules
/// that match nothing can otherwise be reduced forever if a priority hides their conflict.
const MAX_REDUCTIONS: usize = 10_000;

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

/// Returns the tokens up to `last`, each of which is linked to the one before it.
fn linked(tokens: &[(Option<usize>, Lookahead)], last: Option<usize>) -> Vec<Lookahead> {
    let before = |index: &Option<usize>| index.map(|index| tokens[index].0);
    let links = std::iter::successors(Some(last), before);
    let mut found: Vec<Lookahead> = links.flatten().map(|index| tokens[index].1).collect();
    found.reverse();
    found
}

/// Where the token search starts: behind some tokens, which led to these states.
struct SearchStart {
    states: Vec<usize>,
    cursor: (usize, usize),
    lines: Option<Box<Lines>>,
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
    /// Where this is in the lines, if the grammar uses `%indent`.
    lines: Option<Box<Lines>>,
}

impl LrParser {
    /// Searches for a sequence of tokens that parses, preferred tokens first.
    ///
    /// Only parser states are tracked; the caller builds the tree from the result.
    fn find_tokens(&self, tokenizer: &mut Tokenizer) -> Option<Vec<Lookahead>> {
        let (end_start, end_line) = tokenizer.position();
        let end_lines = tokenizer.lines().cloned().map(Box::new);
        tokenizer.commit_position(0, 0);
        let from = SearchStart {
            states: Vec::new(),
            cursor: (0, 0),
            lines: tokenizer
                .lines()
                .map(|lines| Box::new(Lines::new(lines.rules.clone()))),
        };
        let max_steps = TOKEN_SEARCH_STEPS * (1 + tokenizer.get_text().len() / 100);
        let found = self.search_tokens(tokenizer, from, max_steps, |_| false);
        tokenizer.commit_position(end_start, end_line);
        tokenizer.set_lines(end_lines);
        found
    }

    /// Does the work of `find_tokens`, and also stops behind a token that is a goal.
    fn search_tokens(
        &self,
        tokenizer: &mut Tokenizer,
        from: SearchStart,
        max_steps: usize,
        is_goal: impl Fn(&Lookahead) -> bool,
    ) -> Option<Vec<Lookahead>> {
        let max_empty = self.parser_frontend.get_parser().max_empty_matches();
        let mut stacks = SharedStacks::new();
        let states = from.states.into_iter();
        let stack = states.fold(0, |stack, state| stacks.push(stack, state));
        // Shifted tokens, each linked to the one before it.
        let mut tokens: Vec<(Option<usize>, Lookahead)> = Vec::new();
        let depth = from.lines.as_ref().map_or((0, 0), |lines| lines.depth());
        let mut visited: FxHashSet<(usize, usize, (usize, usize))> =
            FxHashSet::from_iter([(stack, from.cursor.0, depth)]);
        let mut pending = vec![SearchState {
            stack,
            start: from.cursor.0,
            line: from.cursor.1,
            empty: 0,
            last_token: None,
            lines: from.lines,
        }];
        let mut steps = 0;

        while let Some(current) = pending.pop() {
            tokenizer.commit_position(current.start, current.line);
            let mut next = Vec::new();
            tokenizer.set_lines(current.lines);
            for (lookahead, lines) in self.choices(tokenizer, stacks.state(current.stack)) {
                if steps > max_steps {
                    return None;
                }
                let Lookahead { terminal, probe } = lookahead;
                match self.advance(&mut stacks, current.stack, terminal, max_steps, &mut steps) {
                    Advance::Accepted => return Some(linked(&tokens, current.last_token)),
                    Advance::Shifted(_) if is_goal(&lookahead) => {
                        let mut found = linked(&tokens, current.last_token);
                        found.push(lookahead);
                        return Some(found);
                    }
                    Advance::Shifted(stack) => {
                        let is_added = self.indent.as_ref().is_some_and(|terminals| {
                            [terminals.newline, terminals.indent, terminals.dedent]
                                .contains(&terminal)
                        });
                        let empty = if !probe.is_empty() {
                            0
                        } else if is_added {
                            current.empty
                        } else {
                            current.empty + 1
                        };
                        let depth = lines.as_ref().map_or((0, 0), |lines| lines.depth());
                        if empty <= max_empty && visited.insert((stack, probe.next_start, depth)) {
                            next.push(SearchState {
                                stack,
                                start: probe.next_start,
                                line: probe.next_line,
                                empty,
                                last_token: Some(tokens.len()),
                                lines,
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

    /// Finds out where an Earley parser that uses its preferred tokens gets stuck in a text that
    /// `parse_unique` rejects. There must be no conflicts in the tables.
    ///
    /// Returns `None` if that is not certain, because the tables chose a token that an Earley
    /// parser would not, several tokens are equally good, or a token matches nothing.
    pub(crate) fn find_failure(&self, tokenizer: &mut Tokenizer) -> Option<Failure<'_>> {
        let mut stack: Vec<Matched> = Vec::new();
        let mut above = Vec::new();
        let mut matches: Vec<(usize, &TerminalDef, TokenProbe)> = Vec::new();
        let mut has_alternatives = false;
        loop {
            let state = stack.last().map_or(0, |entry| entry.state);
            let cursor = tokenizer.position();
            matches.clear();
            let can_start = |byte| self.table.expects(state, byte);
            let only_terminal = |byte| self.table.only_expected(state, byte);
            let only = tokenizer.probe_only(can_start, only_terminal);
            let is_only = only.is_some();
            let next = if let Some((terminal, probe)) = only {
                self.offer(&stack, &mut above, cursor, terminal)
                    .map(|(kept, state)| (terminal, probe, kept, state))
            } else {
                tokenizer.look_ahead(|ahead| {
                    for (terminal, def) in self.table.expected_next(state, ahead) {
                        if let Some(probe) = ahead.probe(def) {
                            matches.push((*terminal, def, probe));
                        }
                    }
                });
                // The tables may expect a terminal that cannot follow. Reducing shows that.
                matches.retain(|(terminal, ..)| {
                    let offered = self.offer(&stack, &mut above, cursor, *terminal);
                    offered.is_some()
                });
                // The same order as in the Earley parser.
                matches.sort_by(|(_, a_def, a), (_, b_def, b)| {
                    a.is_empty()
                        .cmp(&b.is_empty())
                        .then(b.priority.cmp(&a.priority))
                        .then(a.start.cmp(&b.start))
                        .then(b.next_start.cmp(&a.next_start))
                        .then_with(|| a_def.tie_break().cmp(&b_def.tie_break()))
                });
                let mut matches = matches.drain(..);
                if let Some((terminal, def, probe)) = matches.next() {
                    if probe.is_empty() {
                        return None;
                    }
                    if let Some((_, other_def, other)) = matches.next() {
                        if other.priority == probe.priority
                            && other.start == probe.start
                            && other.next_start == probe.next_start
                            && other_def.is_in_rule == def.is_in_rule
                        {
                            return None;
                        }
                        has_alternatives = true;
                    }
                    self.offer(&stack, &mut above, cursor, terminal)
                        .map(|(kept, state)| (terminal, probe, kept, state))
                } else {
                    None
                }
            };

            // A text cannot end where its only terminal matches.
            if !is_only
                && (next.is_none() || !has_alternatives)
                && tokenizer.at_end()
                && self.offer(&stack, &mut Vec::new(), cursor, END).is_some()
            {
                // Otherwise the text parses after all.
                next.as_ref()?;
                has_alternatives = true;
            }

            let Some((terminal, probe, kept, state)) = next else {
                let symbols = stack.iter().filter(|entry| !entry.is_empty);
                return Some(Failure {
                    symbols: symbols.map(|entry| (entry.symbol, entry.start)).collect(),
                    end: cursor,
                    has_alternatives,
                });
            };
            stack.truncate(kept);
            stack.append(&mut above);
            stack.push(Matched {
                symbol: self.table.symbol(terminal),
                state,
                start: cursor,
                is_empty: false,
            });
            tokenizer.commit_position(probe.next_start, probe.next_line);
        }
    }

    /// Applies the reductions that `terminal` leads to, without changing `stack`: the result is
    /// its first entries, as many as returned, followed by those in `above`.
    ///
    /// Also returns the state after shifting `terminal`, or `None` if it cannot follow.
    fn offer<'p>(
        &'p self,
        stack: &[Matched<'p>],
        above: &mut Vec<Matched<'p>>,
        cursor: (usize, usize),
        terminal: usize,
    ) -> Option<(usize, usize)> {
        above.clear();
        let mut kept = stack.len();
        for _ in 0..=MAX_REDUCTIONS + stack.len() * self.rules.len() {
            let top = above.last().or(stack[..kept].last());
            match self
                .table
                .action(top.map_or(0, |entry| entry.state), terminal)
            {
                Cell::Shift(state) => return Some((kept, state as usize)),
                Cell::Accept => return Some((kept, 0)),
                Cell::Reduce(rule) => {
                    let rule = rule as usize;
                    let count = self.rules[rule].expansion.len();
                    let from_above = count.min(above.len());
                    let below = kept - (count - from_above);
                    let children = stack[below..kept]
                        .iter()
                        .chain(&above[above.len() - from_above..]);
                    let start = children.clone().next().map_or(cursor, |entry| entry.start);
                    let is_empty = children.clone().all(|entry| entry.is_empty);
                    above.truncate(above.len() - from_above);
                    kept = below;
                    let top = above.last().or(stack[..kept].last());
                    let state = self.table.goto(top.map_or(0, |entry| entry.state), rule)?;
                    above.push(Matched {
                        symbol: &self.rules[rule].origin,
                        state,
                        start,
                        is_empty,
                    });
                }
                Cell::Conflict | Cell::Error => return None,
            }
        }
        None
    }

    /// Returns every token that can come next in `state`, in order of preference, each with the
    /// state of the lines after it.
    fn choices(
        &self,
        tokenizer: &mut Tokenizer,
        state: usize,
    ) -> Vec<(Lookahead, Option<Box<Lines>>)> {
        let Some(terminals) = &self.indent else {
            let tokens = self.matching_tokens(tokenizer, state);
            return tokens.into_iter().map(|token| (token, None)).collect();
        };
        let current = |tokenizer: &Tokenizer| tokenizer.lines().cloned().map(Box::new);
        if let Some(lookahead) = self.next_change(terminals, tokenizer) {
            return vec![(lookahead, current(tokenizer))];
        }
        let before = current(tokenizer);
        let has_brackets = before.as_ref().is_some_and(|lines| lines.brackets > 0);
        let has_block = before.as_ref().is_some_and(|lines| lines.has_block());
        let mut at_end = self.tokens_at_end(terminals, tokenizer, state);
        let mut choices = Vec::new();
        for token in self.matching_tokens(tokenizer, state) {
            if token.terminal == END && has_block {
                continue;
            }
            if token.probe.is_empty() {
                choices.append(&mut at_end);
            } else if token.terminal == terminals.newline && has_brackets {
                continue;
            }
            Self::follow_line(terminals, tokenizer, &token);
            choices.push((token, current(tokenizer)));
            tokenizer.set_lines(before.clone());
        }
        choices.append(&mut at_end);
        choices
    }

    /// Returns every token that matches in `state`, in order of preference. The end of the input
    /// comes after tokens with text and before tokens without any.
    fn matching_tokens(&self, tokenizer: &Tokenizer, state: usize) -> Vec<Lookahead> {
        let mut matches: Vec<(usize, TokenProbe)> = Vec::new();
        for (terminal, def) in self.table.expected(state) {
            if let Some(probe) = tokenizer.probe(def) {
                matches.push((*terminal, probe));
            }
        }
        // Stable, so that equal matches keep the order of the table.
        matches.sort_by(|(_, a), (_, b)| {
            a.is_empty()
                .cmp(&b.is_empty())
                .then(b.priority.cmp(&a.priority))
                .then(a.start.cmp(&b.start))
                .then(b.next_start.cmp(&a.next_start))
        });
        let first_empty = matches.partition_point(|(_, probe)| !probe.is_empty());
        let mut tokens: Vec<Lookahead> = matches
            .into_iter()
            .map(|(terminal, probe)| Lookahead { terminal, probe })
            .collect();
        if tokenizer.at_end() {
            tokens.insert(first_empty, self.sentinel(END));
        }
        tokens
    }

    /// Applies reductions until `terminal` is shifted, accepted or rejected, or `max_steps` is
    /// reached.
    fn advance(
        &self,
        stacks: &mut SharedStacks,
        mut stack: usize,
        terminal: usize,
        max_steps: usize,
        steps: &mut usize,
    ) -> Advance {
        while *steps <= max_steps {
            *steps += 1;
            let state = stacks.state(stack);
            match self.table.action(state, terminal) {
                Cell::Accept => return Advance::Accepted,
                Cell::Shift(state) => return Advance::Shifted(stacks.push(stack, state as usize)),
                Cell::Reduce(rule) => {
                    let rule = rule as usize;
                    let below = stacks.pop(stack, self.rules[rule].expansion.len());
                    let Some(state) = self.table.goto(stacks.state(below), rule) else {
                        return Advance::Failed;
                    };
                    stack = stacks.push(below, state);
                }
                Cell::Conflict | Cell::Error => return Advance::Failed,
            }
        }
        Advance::Failed
    }

    /// Does the work of `parse`, for any builder.
    pub(crate) fn parse_with<B: Builder>(
        &self,
        tokenizer: &mut Tokenizer,
        builder: &mut B,
    ) -> Result<B::Node, B::Error> {
        let result = self.run_preferred(tokenizer, builder);
        if result.as_ref().is_err_and(B::is_rejection) {
            if let Some(tokens) = self.find_tokens(tokenizer) {
                let mut tokens = tokens.into_iter();
                return self.run(tokenizer, builder, |_, _| {
                    tokens.next().unwrap_or_else(|| self.sentinel(END))
                });
            }
            if let Some(error) = self.explain_rejection(tokenizer.get_text()) {
                return Err(error.into());
            }
        }
        result
    }

    /// Runs the shift/reduce loop on the tokens that `next_token` returns for each state.
    fn run<B: Builder>(
        &self,
        tokenizer: &mut Tokenizer,
        builder: &mut B,
        next_token: impl FnMut(&mut Tokenizer, usize) -> Lookahead,
    ) -> Result<B::Node, B::Error> {
        let has_missing = || self.rules.iter().any(|rule| !rule.missing.is_empty());
        if self.is_undecided.contains(&true) || has_missing() {
            self.run_loop::<true, B>(tokenizer, builder, next_token)
        } else {
            self.run_loop::<false, B>(tokenizer, builder, next_token)
        }
    }

    /// Does the work of `run`. `MARKED` is whether some tokens are undecided, or some parts can be
    /// missing in the tree, so that parsers without a `!rule` or `maybe_placeholders` do not pay for
    /// it.
    fn run_loop<const MARKED: bool, B: Builder>(
        &self,
        tokenizer: &mut Tokenizer,
        builder: &mut B,
        mut next_token: impl FnMut(&mut Tokenizer, usize) -> Lookahead,
    ) -> Result<B::Node, B::Error> {
        let mut stack = vec![StackEntry {
            state: 0,
            first_node: 0,
            span: Span::NONE,
        }];
        let mut nodes = Vec::new();
        let mut undecided = Vec::new();
        let memory = Memory::new(self.parser_conf.max_memory);
        let mut lookahead = next_token(tokenizer, 0);
        let mut reductions = 0;
        let mut max_reductions = MAX_REDUCTIONS;

        loop {
            let state = stack.last().unwrap().state;
            // A rule that keeps matching nothing counts as an error.
            let action = if reductions <= max_reductions {
                self.table.action(state, lookahead.terminal)
            } else {
                Cell::Error
            };
            #[cfg(feature = "debug")]
            if self.parser_conf.debug && action != Cell::Error {
                let token = self.token(tokenizer, &lookahead, self.tree_builder().labels);
                println!("\nstate: {:?} | lookahead: {:?}", state, token);
                println!("action: {:?}", action);
            }
            match action {
                Cell::Accept => break,
                Cell::Shift(next) => {
                    let next = next as usize;
                    stack.push(StackEntry {
                        state: next,
                        first_node: nodes.len(),
                        span: Span::new(lookahead.probe.start, lookahead.probe.next_start),
                    });
                    if !self.is_hidden[lookahead.terminal] {
                        let node = builder.token(self, tokenizer, &lookahead);
                        let counted = node.and_then(|node| {
                            nodes.push(node);
                            Ok(memory.add(B::TOKEN_BYTES)?)
                        });
                        if let Err(error) = counted {
                            B::discard(nodes);
                            return Err(error);
                        }
                    } else if MARKED && self.is_undecided[lookahead.terminal] {
                        undecided.push(Undecided {
                            lookahead,
                            place: stack.len() - 1,
                            next_node: nodes.len(),
                        });
                    }
                    reductions = 0;
                    max_reductions = MAX_REDUCTIONS + stack.len() * self.rules.len();
                    lookahead = next_token(tokenizer, next);
                }
                Cell::Reduce(rule) => {
                    reductions += 1;
                    let rule = rule as usize;
                    let mut missing = 0;
                    if MARKED && !self.rules[rule].missing.is_empty() {
                        missing = self.rules[rule].missing.len();
                        let filled = self
                            .fill(rule, &stack, &mut undecided, &mut nodes, builder)
                            .and_then(|()| Ok(memory.add(missing * B::TOKEN_BYTES)?));
                        if let Err(error) = filled {
                            B::discard(nodes);
                            return Err(error);
                        }
                    }
                    if MARKED && !undecided.is_empty() {
                        let height = stack.len();
                        let counted = self
                            .settle(rule, height, &mut undecided, tokenizer, &mut nodes, builder)
                            .and_then(|added| Ok(memory.add(added * B::TOKEN_BYTES)?));
                        if let Err(error) = counted {
                            B::discard(nodes);
                            return Err(error);
                        }
                    }
                    let reduced =
                        self.reduce_action(rule, missing, &mut stack, &mut nodes, &memory, builder);
                    if let Err(error) = reduced {
                        B::discard(nodes);
                        return Err(error);
                    }
                }
                Cell::Conflict => {
                    return Err(self.conflict(state, lookahead.terminal).into());
                }
                Cell::Error => {
                    B::discard(nodes);
                    let expected = self.table.expected(state).iter();
                    return Err(self
                        .rejection(tokenizer, expected.map(|(_, def)| def))
                        .into());
                }
            }
        }
        // A hidden start rule has no rule above it to take its nodes.
        if is_hidden_name(&self.parser_conf.start) {
            let span = stack.last().map_or(Span::NONE, |entry| entry.span);
            return builder.root(&self.parser_conf.start, nodes, span);
        }
        if let Some(node) = nodes.pop() {
            return Ok(node);
        }
        Err(self.rejection(tokenizer, []).into())
    }

    /// Returns the error for text at the cursor that is none of the `expected` terminals.
    fn rejection<'p>(
        &self,
        tokenizer: &Tokenizer,
        expected: impl IntoIterator<Item = &'p Arc<TerminalDef>>,
    ) -> SwiftletError {
        let (line, column) = tokenizer.get_line_column();
        let change = tokenizer.lines().and_then(|lines| lines.change);
        if change == Some(Change::NoSuchLevel) {
            return ParseError::Unindent {
                location: tokenizer.get_start(),
                line,
                column,
                text: tokenizer.get_text().to_string(),
                caret: tokenizer.caret(),
            }
            .into();
        }
        let expected: Vec<_> = expected.into_iter().collect();
        let indent = self.parser_frontend.get_parser().indent();
        let indentation = indent.and_then(|indent| match change {
            Some(Change::Deeper) => Some(Indentation::Deeper(indent.indent.get_value())),
            Some(_) => Some(Indentation::Back(indent.dedent.get_value())),
            None => {
                let needs_block = |def: &&Arc<TerminalDef>| def.name == indent.indent;
                (!expected.is_empty() && expected.iter().all(needs_block))
                    .then_some(Indentation::Missing)
            }
        });
        let reserved = tokenizer.reserved_word(expected.iter().copied());
        let (expected, expected_names) = expected
            .into_iter()
            .map(|def| (def.value.clone(), def.display_name()))
            .unzip();
        ParseError::FailedToParse {
            location: tokenizer.get_start(),
            line,
            column,
            expected,
            details: Box::new(Details {
                expected_names,
                is_at_end: tokenizer.at_end(),
                reserved,
                indentation,
            }),
            text: tokenizer.get_text().to_string(),
            caret: tokenizer.caret(),
        }
        .into()
    }

    /// Returns the error for a text that does not parse with its preferred tokens.
    ///
    /// The tables can expect a token that cannot follow, because LALR merges states, and because
    /// precedence removes actions. It takes some reductions to notice that, which the parse cannot
    /// undo. So this goes through the text again, and stops before the token that does not fit. It
    /// returns `None` if all tokens fit.
    fn explain_rejection(&self, text: &str) -> Option<SwiftletError> {
        let mut tokenizer = self.parser_frontend.tokenizer(text);
        let mut stack: Vec<Matched> = Vec::new();
        let mut above = Vec::new();
        loop {
            let state = stack.last().map_or(0, |entry| entry.state);
            tokenizer.start_line();
            let cursor = tokenizer.position();
            let lines = tokenizer.lines().cloned();
            let Lookahead { terminal, probe } = self.any_lookahead(&mut tokenizer, state);
            if let Some((kept, next)) = self.offer(&stack, &mut above, cursor, terminal) {
                if terminal == END {
                    return None;
                }
                stack.truncate(kept);
                stack.append(&mut above);
                stack.push(Matched {
                    symbol: self.table.symbol(terminal),
                    state: next,
                    start: cursor,
                    is_empty: probe.is_empty(),
                });
                continue;
            }
            let change = tokenizer.lines().and_then(|lines| lines.change);
            tokenizer.set_lines(lines.map(|mut lines| {
                lines.change = change;
                Box::new(lines)
            }));
            tokenizer.commit_position(cursor.0, cursor.1);
            let expected = self.table.expected(state).iter();
            let fitting =
                expected.filter(|(id, _)| self.offer(&stack, &mut above, cursor, *id).is_some());
            return Some(self.rejection(&tokenizer, fitting.map(|(_, def)| def)));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::load_grammar::load_grammar;
    use crate::parser::lalr::LalrParser;

    /// The hint has to be right for both kinds of conflict if nobody knows which one it is.
    #[test]
    fn hints_for_very_large_grammars_start_with_clr() {
        let frontend = load_grammar("start: x | y\nx: \"a\"\ny: \"a\"\n").unwrap();
        let config = Arc::new(ParserConfig::default().algorithm(Algorithm::LALR));
        let lalr = LalrParser::table_parser(frontend, config, true);
        assert!(lalr.split_conflicts.set(None).is_ok());
        let hint = lalr.check().unwrap_err().hint().unwrap();
        assert!(
            hint.starts_with("try CLR, which accepts a few more grammars than LALR. If CLR has"),
            "{hint}"
        );
    }
}
