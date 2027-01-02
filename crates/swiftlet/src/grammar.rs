use crate::ast::is_hidden_name;
use crate::compiled::{Reader, Symbols, Writer, read_symbol};
use crate::lexer::{Symbol, get_symbol};
use rustc_hash::{FxHashMap, FxHashSet};
use std::cmp::Ordering;
use std::collections::HashMap;
use std::fmt::{Debug, Display};
use std::hash::Hash;
use std::sync::Arc;

/// Selects the parsing algorithm used to build the parser.
#[non_exhaustive]
#[derive(Clone, Debug)]
pub enum Algorithm {
    Earley,
    CLR,
    LALR,
}

impl Display for Algorithm {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Algorithm::Earley => write!(f, "Earley"),
            Algorithm::CLR => write!(f, "CLR"),
            Algorithm::LALR => write!(f, "LALR"),
        }
    }
}

/// Which strings a rule keeps in the tree although the parser leaves strings out.
#[derive(Debug, Clone, Hash, Eq, PartialEq, Default)]
pub(crate) enum KeptStrings {
    #[default]
    None,
    /// Those of a `!rule`.
    All,
    /// Those that a `!rule` passes to a template.
    Only(Vec<Arc<Symbol>>),
}

impl KeptStrings {
    /// Returns whether a token of `terminal` is kept. Those named `_TERMINAL` never are.
    pub(crate) fn keeps(&self, terminal: &Symbol) -> bool {
        let is_listed = match self {
            Self::None => false,
            Self::All => true,
            Self::Only(strings) => strings.iter().any(|string| **string == *terminal),
        };
        is_listed && !is_hidden_name(terminal.as_str())
    }
}

/// Returns the terminals that some rule keeps, by itself or in the helper rules it uses.
pub(crate) fn kept_terminals<'r>(
    rules: impl Iterator<Item = &'r Arc<Rule>> + Clone,
) -> FxHashSet<Arc<Symbol>> {
    let mut kept = FxHashSet::default();
    if rules
        .clone()
        .all(|rule| rule.rule_option.kept_strings == KeptStrings::None)
    {
        return kept;
    }
    let mut helpers: FxHashMap<&Symbol, Vec<&Rule>> = FxHashMap::default();
    for rule in rules.clone().filter(|rule| rule.rule_option.is_helper) {
        helpers.entry(&*rule.origin).or_default().push(rule);
    }
    for rule in rules {
        let strings = &rule.rule_option.kept_strings;
        if *strings == KeptStrings::None {
            continue;
        }
        let mut seen: FxHashSet<&Symbol> = FxHashSet::default();
        let mut pending: Vec<&Rule> = vec![rule];
        while let Some(rule) = pending.pop() {
            for symbol in &rule.expansion {
                if symbol.is_terminal() {
                    if strings.keeps(symbol) {
                        kept.insert(symbol.clone());
                    }
                } else if seen.insert(symbol) {
                    pending.extend(helpers.get(&**symbol).into_iter().flatten());
                }
            }
        }
    }
    kept
}

#[derive(Debug, Clone, Hash, Eq, PartialEq, Default)]
pub(crate) struct RuleMeta {
    expand: bool,
    priority: usize,
    /// More than `priority` only for a helper that rules with different priorities use.
    highest_priority: usize,
    alias_rule: Option<Vec<String>>,
    is_alias: bool,
    is_helper: bool,
    /// Always `None` for a helper: the rule that uses it decides, so that rules can share it.
    kept_strings: KeptStrings,
}

impl RuleMeta {
    /// Creates rule metadata with expand flag and precedence priority.
    pub(crate) fn new(expand: bool, priority: usize, alias_rule: Option<Vec<String>>) -> Self {
        Self {
            expand,
            priority,
            highest_priority: priority,
            alias_rule,
            ..Default::default()
        }
    }

    /// Sets which strings the rule keeps.
    pub(crate) fn keep(mut self, strings: KeptStrings) -> Self {
        self.kept_strings = strings;
        self
    }

    pub(crate) fn kept_strings(&self) -> &KeptStrings {
        &self.kept_strings
    }

    /// Creates metadata for the rule behind an `expansion -> name` alias in a rule with this
    /// priority.
    pub(crate) fn alias(priority: usize) -> Self {
        Self {
            priority,
            highest_priority: priority,
            is_alias: true,
            ..Default::default()
        }
    }

    /// Creates metadata for a rule that stands for part of an expression, such as `(a | b)`.
    pub(crate) fn helper() -> Self {
        Self {
            is_helper: true,
            ..Default::default()
        }
    }

    /// Creates metadata for a helper that rules with these priorities use.
    pub(crate) fn helper_with_priorities(lowest: usize, highest: usize) -> Self {
        Self {
            priority: lowest,
            highest_priority: highest,
            ..Self::helper()
        }
    }

    /// Returns whether the rule was generated and its name means nothing to the user.
    pub(crate) fn is_helper(&self) -> bool {
        self.is_helper
    }

    /// Returns whether this is the rule behind an `expansion -> name` alias.
    pub(crate) fn is_alias(&self) -> bool {
        self.is_alias
    }

    /// Returns what this rule adds to the priority of a tree. An alias adds nothing, because the
    /// rule that it belongs to is in the tree too.
    pub(crate) fn declared_priority(&self) -> usize {
        if self.is_alias { 0 } else { self.priority }
    }

    /// Returns whether this rule should be expanded (flattened) in tree building.
    pub(crate) fn is_expand(&self) -> bool {
        self.expand
    }

    /// Returns rule priority used for conflict resolution. An alias has the one of its rule, and a
    /// helper the lowest of the rules that use it.
    pub(crate) fn priority(&self) -> usize {
        self.priority
    }

    /// Returns the lowest and the highest priority that this rule may stand for.
    pub(crate) fn priorities(&self) -> (usize, usize) {
        (self.priority, self.highest_priority)
    }

    // Returns the list of alias names attached to this rule, or `None` if no aliases were declared.
    pub(crate) fn alias_rule(&self) -> Option<&[String]> {
        self.alias_rule.as_deref()
    }
}

/// Which way operators of the same precedence group.
#[derive(Debug, Clone, Copy, Hash, Eq, PartialEq)]
pub(crate) enum Associativity {
    /// `a - b - c` is `(a - b) - c`.
    Left,
    /// `a ^ b ^ c` is `a ^ (b ^ c)`.
    Right,
}

/// What a `%left` or `%right` line gives its terminals, and the rules that contain them.
#[derive(Debug, Clone, Copy, Hash, Eq, PartialEq)]
pub(crate) struct Precedence {
    /// Position of the line among all of them; higher levels bind tighter.
    pub(crate) level: usize,
    pub(crate) associativity: Associativity,
}

impl Precedence {
    pub(crate) fn write(self, writer: &mut Writer) {
        writer.index(self.level);
        writer.flag(self.associativity == Associativity::Left);
    }

    pub(crate) fn read(reader: &mut Reader) -> Option<Self> {
        Some(Self {
            level: reader.index()?,
            associativity: if reader.flag()? {
                Associativity::Left
            } else {
                Associativity::Right
            },
        })
    }

    /// Returns whether a finished rule with this precedence is reduced when a terminal with the
    /// precedence `next` follows. Otherwise the terminal is shifted.
    pub(crate) fn reduces_before(self, next: Precedence) -> bool {
        match self.level.cmp(&next.level) {
            Ordering::Greater => true,
            Ordering::Less => false,
            Ordering::Equal => self.associativity == Associativity::Left,
        }
    }
}

/// Represents a single grammar production.
#[derive(Clone, Debug, Hash, Eq, PartialEq)]
pub struct Rule {
    pub(crate) origin: Arc<Symbol>,
    pub(crate) expansion: Vec<Arc<Symbol>>,
    pub(crate) rule_option: Arc<RuleMeta>,
    pub(crate) order: usize,
    /// Precomputed: origin name starts with `_` (hidden node -- children are inline).
    pub(crate) is_hidden: bool,
    /// Precomputed: rule should be expanded (flattened) in the AST.
    pub(crate) expand: bool,
    /// Precedence of the rule's last terminal, if `%left` or `%right` gives it one.
    pub(crate) precedence: Option<Precedence>,
    /// For each `None` that this rule puts in the tree, how many symbols come before it. Sorted, and
    /// empty without [`ParserConfig::maybe_placeholders`](crate::ParserConfig::maybe_placeholders).
    pub(crate) missing: Vec<usize>,
}

impl Rule {
    /// Creates a grammar rule with a cached `is_hidden` and `expand` flags
    pub(crate) fn new(
        origin: Arc<Symbol>,
        expansion: Vec<Arc<Symbol>>,
        rule_option: Arc<RuleMeta>,
        order: usize,
    ) -> Self {
        let is_hidden = origin.as_str().starts_with('_');
        let expand = rule_option.expand;
        Self {
            origin,
            expansion,
            rule_option,
            order,
            is_hidden,
            expand,
            precedence: None,
            missing: Vec::new(),
        }
    }

    /// Sets where parts are missing.
    pub(crate) fn with_missing(mut self, missing: Vec<usize>) -> Self {
        self.missing = missing;
        self
    }

    /// Returns whether this rule should be expanded (flattened) in the resulting AST.
    #[inline(always)]
    pub fn is_expand(&self) -> bool {
        self.expand
    }

    /// Returns the non-terminal symbol this rule reduces to (the left-hand side).
    pub fn origin(&self) -> &Symbol {
        &self.origin
    }

    // Returns the right-hand side symbols of this production.
    pub fn expansion(&self) -> &[Arc<Symbol>] {
        &self.expansion
    }

    /// Returns the rule priority used for conflict resolution
    pub fn priority(&self) -> usize {
        self.rule_option.priority()
    }

    /// Writes all but the precedence, which tables have taken into account already.
    pub(crate) fn write(&self, writer: &mut Writer, symbols: &mut Symbols) {
        let RuleMeta {
            expand,
            priority,
            highest_priority,
            alias_rule,
            is_alias,
            is_helper,
            kept_strings,
        } = self.rule_option.as_ref();
        symbols.write(writer, &self.origin);
        writer.list(self.expansion.iter(), |writer, symbol| {
            symbols.write(writer, symbol);
        });
        writer.index(self.order);
        writer.list(self.missing.iter(), |writer, place| writer.index(*place));
        writer.flag(*expand);
        writer.index(*priority);
        writer.index(*highest_priority);
        writer.option(alias_rule.as_ref(), |writer, aliases| {
            writer.list(aliases.iter(), |writer, alias| writer.text(alias));
        });
        writer.flag(*is_alias);
        writer.flag(*is_helper);
        writer.flag(*kept_strings == KeptStrings::All);
        let listed = match kept_strings {
            KeptStrings::Only(strings) => strings.as_slice(),
            KeptStrings::None | KeptStrings::All => &[],
        };
        writer.list(listed.iter(), |writer, symbol| {
            symbols.write(writer, symbol);
        });
    }

    pub(crate) fn read(reader: &mut Reader, symbols: &[Arc<Symbol>]) -> Option<Self> {
        let origin = read_symbol(reader, symbols)?;
        let expansion = reader.list(|reader| read_symbol(reader, symbols))?;
        let order = reader.index()?;
        let missing = reader.list(|reader| reader.index())?;
        if missing.iter().any(|place| *place > expansion.len()) {
            return None;
        }
        let meta = RuleMeta {
            expand: reader.flag()?,
            priority: reader.index()?,
            highest_priority: reader.index()?,
            alias_rule: reader
                .option(|reader| reader.list(|reader| Some(reader.text()?.to_string())))?,
            is_alias: reader.flag()?,
            is_helper: reader.flag()?,
            kept_strings: {
                let keeps_all = reader.flag()?;
                let listed = reader.list(|reader| read_symbol(reader, symbols))?;
                match (keeps_all, listed.is_empty()) {
                    (true, _) => KeptStrings::All,
                    (false, true) => KeptStrings::None,
                    (false, false) => KeptStrings::Only(listed),
                }
            },
        };
        Some(Self::new(origin, expansion, Arc::new(meta), order).with_missing(missing))
    }

    /// Returns the expansion length.
    pub(crate) const fn len(&self) -> usize {
        self.expansion.len()
    }
}

impl Display for Rule {
    /// Formats rule as `origin -> expansion...`.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} ->", self.origin.as_ref().as_str())?;
        for sym in &self.expansion {
            write!(f, " {}", sym.as_ref().as_str())?;
        }
        Ok(())
    }
}

/// Builds a rule map from `(origin, expansions)` tuples.
///
/// Rule names prefixed with `?` are marked as expandable. An empty expansion matches nothing.
pub fn create_rules<S, T>(arr: T) -> HashMap<Arc<Symbol>, Vec<Arc<Rule>>>
where
    S: AsRef<str>,
    T: IntoIterator<Item = (S, Vec<S>)>,
{
    let rules: HashMap<Arc<Symbol>, Vec<Arc<Rule>>> =
        HashMap::from_iter(arr.into_iter().map(|(name, expansions)| {
            let name = name.as_ref();
            let is_expand = name.starts_with("?");
            let rule_option = Arc::new(RuleMeta::new(is_expand, 0, None));
            let clean_name = if is_expand {
                name.strip_prefix("?").unwrap().to_string()
            } else {
                name.to_string()
            };

            (
                get_symbol(clean_name.as_str()),
                expansions
                    .iter()
                    .enumerate()
                    .map(|(order, expansion)| {
                        Arc::new(Rule::new(
                            Arc::new(Symbol::NonTerminal(clean_name.as_str().into())),
                            expansion
                                .as_ref()
                                .split_whitespace()
                                .map(get_symbol)
                                .collect(),
                            rule_option.clone(),
                            order,
                        ))
                    })
                    .collect(),
            )
        }));
    rules
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rule_option_new_and_accessors_work() {
        let opts = RuleMeta::new(true, 7, None);
        assert!(opts.is_expand());
        assert_eq!(opts.priority(), 7);
    }

    #[test]
    fn rule_new_len_debug_and_expand_work() {
        let rule = Rule::new(
            Arc::new(Symbol::NonTerminal("start".into())),
            vec![
                Arc::new(Symbol::NonTerminal("expr".into())),
                Arc::new(Symbol::Terminal("INT".to_string())),
            ],
            Arc::new(RuleMeta::new(false, 0, None)),
            1,
        );

        assert_eq!(rule.len(), 2);
        assert!(!rule.is_expand());
        assert_eq!(format!("{rule}"), "start -> expr INT");
    }

    #[test]
    fn create_rules_builds_non_terminals_and_expansions() {
        let rules = create_rules([
            ("start", vec!["expr"]),
            ("?expr", vec!["INT", "expr PLUS INT"]),
        ]);

        let start = Arc::new(Symbol::NonTerminal("start".into()));
        let expr = Arc::new(Symbol::NonTerminal("expr".into()));

        assert!(rules.contains_key(&start));
        assert!(rules.contains_key(&expr));
        assert_eq!(rules[&start].len(), 1);
        assert_eq!(rules[&expr].len(), 2);
        assert!(rules[&expr][0].is_expand());
    }

    #[test]
    fn algorithm_display_works_for_all_variants() {
        assert_eq!(format!("{}", Algorithm::Earley), "Earley");
        assert_eq!(format!("{}", Algorithm::CLR), "CLR");
        assert_eq!(format!("{}", Algorithm::LALR), "LALR");
    }

    #[test]
    fn rule_origin_expansion_and_priority_accessors_work() {
        let origin = Arc::new(Symbol::NonTerminal("start".into()));
        let sym = Arc::new(Symbol::Terminal("INT".to_string()));
        let rule = Rule::new(
            origin.clone(),
            vec![sym.clone()],
            Arc::new(RuleMeta::new(false, 5, None)),
            0,
        );

        assert_eq!(rule.origin().as_str(), "start");
        assert_eq!(rule.expansion().len(), 1);
        assert_eq!(rule.expansion()[0].as_str(), "INT");
        assert_eq!(rule.priority(), 5);
    }

    #[test]
    fn rule_meta_alias_rule_accessor_works() {
        let aliases = vec!["add".to_string(), "sub".to_string()];
        let meta = RuleMeta::new(false, 0, Some(aliases.clone()));
        assert_eq!(meta.alias_rule(), Some(aliases.as_slice()));

        let no_alias = RuleMeta::new(false, 0, None);
        assert_eq!(no_alias.alias_rule(), None);
    }
}
