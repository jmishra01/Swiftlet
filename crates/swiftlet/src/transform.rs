use crate::ast::{ALIAS_SEPARATOR, Ast, is_hidden_name};
use crate::error::{GrammarError, SwiftletError};
use crate::grammar::{Associativity, KeptStrings, Precedence, Rule, RuleMeta};
use crate::imports::Origins;
use crate::lexer::{RegexFlag, Symbol, TerminalDef};
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Arc;

/// Upper bound on the number of productions a single sequence may be multiplied out into.
///
/// Optional items are normally expanded in place (`a? b` becomes `a b | b`), which keeps LR
/// tables free of avoidable conflicts. The count doubles with every optional, so past this
/// limit an optional is moved to a nullable helper rule instead.
const MAX_INLINE_ALTERNATIVES: usize = 256;

/// Largest count that `~` accepts in a rule. Every count is written out as its own production,
/// so their total length grows with the square of the largest one.
const MAX_RULE_REPEAT: usize = 256;

/// Largest number of rules that templates may expand into. A template that uses itself with ever
/// larger arguments would otherwise expand forever.
const MAX_TEMPLATE_RULES: usize = 1000;

type Result<T> = std::result::Result<T, SwiftletError>;
/// One production body.
#[derive(Clone, Debug, Default, Eq, Hash, PartialEq)]
struct Alternative {
    symbols: Vec<Arc<Symbol>>,
    /// See [`Rule::missing`].
    missing: Vec<usize>,
}

impl Alternative {
    fn new(symbols: Vec<Arc<Symbol>>) -> Self {
        Self {
            symbols,
            missing: Vec::new(),
        }
    }

    /// Returns what stands for a part that is not there and would have added `count` nodes.
    fn missing(count: usize) -> Self {
        Self {
            symbols: Vec::new(),
            missing: vec![0; count],
        }
    }

    fn is_empty(&self) -> bool {
        self.symbols.is_empty()
    }

    fn followed_by(&self, next: &Self) -> Self {
        let before = self.symbols.len();
        let moved = next.missing.iter().map(|place| place + before);
        Self {
            symbols: [self.symbols.as_slice(), &next.symbols].concat(),
            missing: self.missing.iter().copied().chain(moved).collect(),
        }
    }
}

/// Keeps one of the alternatives with the same symbols, because `a? a?` yields `a` twice. Where
/// parts are missing, it is the one with the symbols as far left as possible.
fn distinct(alternatives: Vec<Alternative>) -> Vec<Alternative> {
    let mut known: HashMap<Vec<Arc<Symbol>>, usize> = HashMap::new();
    let mut result: Vec<Alternative> = Vec::new();
    for alternative in alternatives {
        match known.get(&alternative.symbols) {
            Some(index) => {
                let missing = &mut result[*index].missing;
                if alternative.missing > *missing {
                    *missing = alternative.missing;
                }
            }
            None => {
                known.insert(alternative.symbols.clone(), result.len());
                result.push(alternative);
            }
        }
    }
    result
}

/// Takes the alternatives that match nothing out of the list, and returns one of them.
fn take_empty(alternatives: &mut Vec<Alternative>) -> Option<Alternative> {
    let empty = alternatives
        .iter()
        .filter(|alternative| alternative.is_empty());
    let empty = empty
        .max_by_key(|alternative| alternative.missing.len())
        .cloned();
    alternatives.retain(|alternative| !alternative.is_empty());
    empty
}

pub(crate) fn grammar_error<T>(message: impl Into<String>) -> Result<T> {
    Err(GrammarError::Parse(message.into()).into())
}

fn misplaced_modifier<T>(name: &str) -> Result<T> {
    grammar_error(format!(
        "'{name}' cannot be used here. '!' only belongs before the name of a rule's definition."
    ))
}

/// Returns the text of the first token below `ast`.
pub(crate) fn leaf_text(ast: &Ast) -> &str {
    ast.tokens().next().map(|token| token.word()).unwrap_or("")
}

/// Returns the child nodes of `ast`, or an empty slice for a token.
pub(crate) fn children(ast: &Ast) -> &[Ast] {
    ast.children().unwrap_or_default()
}

/// Recursively collects all leaf token values from an AST subtree.
///
/// Double-quoted strings have their surrounding quotes stripped; bare tokens are
/// returned as-is. Used to extract imported terminal names from grammar directives.
pub(crate) fn fetch_terminals(ast: &Ast) -> Vec<String> {
    ast.tokens()
        .map(|token| token.word().trim_matches('"').to_string())
        .collect()
}

/// Splits a grammar string literal into its unescaped text and case-insensitivity flag.
pub(crate) fn parse_literal(literal: &str) -> (String, bool) {
    let (body, ignore_case) = match literal.strip_suffix("\"i") {
        // `"i` is a flag only when another quote opens the literal.
        Some(body) if body.starts_with('"') => (body, true),
        _ => (literal.strip_suffix('"').unwrap_or(literal), false),
    };
    (
        unescape(body.strip_prefix('"').unwrap_or(body)),
        ignore_case,
    )
}

/// Resolves backslash escapes; unknown escapes are kept verbatim.
fn unescape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(pos) = rest.find('\\') {
        out.push_str(&rest[..pos]);
        rest = &rest[pos + 1..];
        let hex = |digits: usize| {
            rest.get(1..1 + digits)
                .filter(|code| code.bytes().all(|b| b.is_ascii_hexdigit()))
                .and_then(|code| u32::from_str_radix(code, 16).ok())
                .and_then(char::from_u32)
                .map(|ch| (ch, 1 + digits))
        };
        let resolved = match rest.chars().next() {
            Some('n') => Some(('\n', 1)),
            Some('r') => Some(('\r', 1)),
            Some('t') => Some(('\t', 1)),
            Some('f') => Some(('\u{c}', 1)),
            Some('v') => Some(('\u{b}', 1)),
            Some(ch @ ('\\' | '"' | '\'')) => Some((ch, 1)),
            Some('x') => hex(2),
            Some('u') => hex(4),
            _ => None,
        };
        match resolved {
            Some((ch, width)) => {
                out.push(ch);
                rest = &rest[width..];
            }
            None => out.push('\\'),
        }
    }
    out.push_str(rest);
    out
}

/// Splits `/pattern/flags` into its pattern and flags.
fn split_regex(literal: &str) -> (&str, &str) {
    let body = literal.strip_prefix('/').unwrap_or(literal);
    body.rsplit_once('/').unwrap_or((body, ""))
}

/// Builds the character class matched by a `"a".."z"` range node.
fn range_pattern(node: &Ast) -> Result<String> {
    let bounds: Vec<(String, bool)> = node
        .tokens()
        .map(|token| parse_literal(token.word()))
        .collect();
    let single = |text: &str| {
        let mut chars = text.chars();
        chars.next().filter(|_| chars.next().is_none())
    };
    let [(first, first_ci), (last, last_ci)] = bounds.as_slice() else {
        return grammar_error("a range needs a start and an end");
    };
    let (Some(start), Some(end)) = (single(first), single(last)) else {
        return grammar_error(format!(
            "range \"{first}\"..\"{last}\" must have a single character on each side"
        ));
    };
    if start > end {
        return grammar_error(format!("range \"{first}\"..\"{last}\" is reversed"));
    }
    let escape = |ch: char| {
        if ch.is_ascii_punctuation() {
            format!("\\{ch}")
        } else {
            ch.to_string()
        }
    };
    let class = format!("[{}-{}]", escape(start), escape(end));
    Ok(if *first_ci || *last_ci {
        format!("(?i:{class})")
    } else {
        class
    })
}

/// Parses the optional priority of a `rule` or `term` node (`NAME.10: ...`).
fn parse_priority(node: &Ast) -> Result<isize> {
    let Some(priority) = children(node)
        .iter()
        .find(|child| child.tree_name() == Some("priority"))
    else {
        return Ok(0);
    };
    let text = leaf_text(priority);
    match text.parse() {
        Ok(priority) => Ok(priority),
        Err(_) => grammar_error(format!("priority '{text}' is out of range")),
    }
}

/// Reads the bounds of a `repeat` node: `x~3` or `x~1..3`.
fn repeat_bounds(node: &Ast) -> Result<(usize, usize)> {
    let bounds = children(node)
        .iter()
        .skip(1)
        .map(|number| {
            let text = leaf_text(number);
            text.parse().or_else(|_| {
                grammar_error(format!(
                    "repeat count '{text}' must be a non-negative integer"
                ))
            })
        })
        .collect::<Result<Vec<usize>>>()?;
    match *bounds.as_slice() {
        [count] => Ok((count, count)),
        [min, max] if min <= max => Ok((min, max)),
        [min, max] => grammar_error(format!("repeat ~{min}..{max} is reversed")),
        _ => grammar_error("a repeat needs a count"),
    }
}

/// Returns the priority of a `rule` node, which cannot be negative.
fn rule_priority(node: &Ast) -> Result<usize> {
    usize::try_from(parse_priority(node)?).or_else(|_| {
        grammar_error(format!(
            "Rule '{}' cannot have a negative priority.",
            leaf_text(node)
        ))
    })
}

/// Returns the parameters of a `rule` node if it declares a template.
pub(crate) fn parameters(node: &Ast) -> Option<&[Ast]> {
    children(node)
        .iter()
        .find(|child| child.tree_name() == Some("params"))
        .map(children)
}

/// Splits the name in a rule's definition from the `?` and `!` before it.
pub(crate) fn split_modifiers(written: &str) -> (&str, &str) {
    let name = written.trim_start_matches(['?', '!']);
    (&written[..written.len() - name.len()], name)
}

/// Returns the name as the grammar writes it, without the number that makes it unique.
fn written_name(name: &str) -> &str {
    name.split(ALIAS_SEPARATOR).next().unwrap_or(name)
}

/// Compiles terminal AST nodes from a grammar parse tree into [`TerminalDef`] instances.
///
/// References between terminals are resolved on demand, so declaration order does not matter.
/// Built-in terminals supplied via `known_terminals` are available for lookup but not re-emitted.
pub struct TerminalCompiler<'a> {
    terminals: Vec<(&'a str, &'a Ast)>,
    known: HashMap<String, Arc<TerminalDef>>,
    patterns: HashMap<&'a str, String>,
    in_progress: Vec<&'a str>,
    origins: Origins,
}

impl<'a> TerminalCompiler<'a> {
    /// Creates a new compiler with the grammar's terminal AST nodes and any pre-resolved built-in
    /// terminals that may be referenced by the grammar's patterns.
    pub fn new(terminals: Vec<&'a Ast>, known: HashMap<String, Arc<TerminalDef>>) -> Self {
        Self {
            terminals: terminals
                .into_iter()
                .map(|term| (leaf_text(term), term))
                .collect(),
            known,
            patterns: HashMap::new(),
            in_progress: Vec::new(),
            origins: Origins::default(),
        }
    }

    /// Sets which grammars the imported terminals come from, for errors.
    pub(crate) fn with_origins(mut self, origins: Origins) -> Self {
        self.origins = origins;
        self
    }

    /// Compiles every terminal, returning the definitions in declaration order.
    pub fn compile(mut self) -> Result<Vec<Arc<TerminalDef>>> {
        let mut seen = HashSet::new();
        for (name, _) in &self.terminals {
            if !seen.insert(*name) || self.known.contains_key(*name) {
                return grammar_error(format!("Terminal '{name}' is defined more than once."))
                    .map_err(|error| self.origins.locate(name, error));
            }
        }

        let mut compiled = Vec::with_capacity(self.terminals.len());
        for (name, term) in self.terminals.clone() {
            let pattern = self.resolve(name)?;
            let mut terminal = parse_priority(term)
                .and_then(|priority| {
                    TerminalDef::try_with_regex(name, &pattern, RegexFlag::default(), priority)
                })
                .map_err(|error| self.origins.locate(name, error))?;
            terminal.is_literal = is_literal(children(term).last().unwrap_or(term));
            compiled.push(Arc::new(terminal));
        }
        Ok(compiled)
    }

    /// Returns the regex source of the terminal called `name`.
    fn resolve(&mut self, name: &str) -> Result<String> {
        if let Some(terminal) = self.known.get(name) {
            return Ok(terminal.value.clone());
        }
        if let Some(pattern) = self.patterns.get(name) {
            return Ok(pattern.clone());
        }
        let Some(&(name, term)) = self.terminals.iter().find(|(other, _)| *other == name) else {
            return grammar_error(undefined_terminal(name));
        };
        if self.in_progress.contains(&name) {
            return grammar_error(format!(
                "Terminal '{name}' refers to itself; use a rule for recursion."
            ));
        }
        self.in_progress.push(name);
        let pattern = self
            .pattern(children(term).last().unwrap_or(term))
            .map_err(|error| self.origins.locate(name, error))?;
        self.in_progress.pop();
        self.patterns.insert(name, pattern.clone());
        Ok(pattern)
    }

    /// Joins the patterns of `nodes` as alternatives.
    fn alternation<'n>(&mut self, nodes: impl IntoIterator<Item = &'n Ast>) -> Result<String> {
        let patterns = nodes
            .into_iter()
            .map(|node| self.pattern(node))
            .collect::<Result<Vec<_>>>()?;
        Ok(match patterns.as_slice() {
            [pattern] => pattern.clone(),
            _ => format!("(?:{})", patterns.join("|")),
        })
    }

    /// Translates one grammar expression into regex source.
    fn pattern(&mut self, ast: &Ast) -> Result<String> {
        let nodes = children(ast);
        match ast.tree_name().unwrap_or_default() {
            "terminal" => self.resolve(leaf_text(ast)),
            "string" => {
                let (text, ignore_case) = parse_literal(leaf_text(ast));
                let text = fancy_regex::escape(&text);
                Ok(if ignore_case {
                    format!("(?i:{text})")
                } else {
                    text.into_owned()
                })
            }
            "regex" => {
                let (pattern, flags) = split_regex(leaf_text(ast));
                let mut pattern = pattern.to_string();
                if flags.contains('m') {
                    pattern = format!("(?m:^(?:{pattern}))");
                }
                let inline: String = "isux".chars().filter(|f| flags.contains(*f)).collect();
                if !inline.is_empty() {
                    // The newline ends a trailing `# comment` in a verbose pattern.
                    let end = if inline.contains('x') { "\n" } else { "" };
                    pattern = format!("(?{inline}:{pattern}{end})");
                }
                Ok(pattern)
            }
            "range" => range_pattern(ast),
            "or_expansion" => {
                // An empty alternative comes last, so that the others are tried first, as in `"a"?`.
                let (empty, others): (Vec<&Ast>, Vec<&Ast>) = nodes
                    .iter()
                    .partition(|node| node.tree_name() == Some("empty"));
                match (empty.as_slice(), others.as_slice()) {
                    (_, []) => Ok(String::new()),
                    ([], _) => self.alternation(others),
                    _ => Ok(format!("(?:{})?", self.alternation(others)?)),
                }
            }
            "expansion" => nodes
                .iter()
                .map(|node| Ok(isolate(self.pattern(node)?)))
                .collect(),
            "maybe" => Ok(format!("(?:{})?", self.alternation(nodes)?)),
            "op_expansion" => {
                let operand = quantifiable(self.pattern(&nodes[0])?);
                Ok(format!("{operand}{}", leaf_text(&nodes[1])))
            }
            "repeat" => {
                let (min, max) = repeat_bounds(ast)?;
                let operand = quantifiable(self.pattern(&nodes[0])?);
                Ok(format!("{operand}{{{min},{max}}}"))
            }
            "non_terminal" | "template_use" => grammar_error(format!(
                "Rule '{}' cannot be used inside a terminal.",
                leaf_text(ast)
            )),
            "alias" => grammar_error("Aliases cannot be used inside a terminal."),
            other => grammar_error(format!("'{other}' cannot be used inside a terminal.")),
        }
    }
}

/// Returns whether a terminal's definition consists of string literals only.
fn is_literal(definition: &Ast) -> bool {
    [
        "regex",
        "range",
        "terminal",
        "maybe",
        "op_expansion",
        "repeat",
        "empty",
    ]
    .iter()
    .all(|kind| definition.iter_trees(kind).next().is_none())
}

/// Wraps a pattern whose alternation or inline flags would leak into its neighbours.
fn isolate(pattern: String) -> String {
    if pattern.contains('|') || pattern.contains("(?") {
        format!("(?:{pattern})")
    } else {
        pattern
    }
}

/// Wraps a pattern so that a following `+`, `*` or `?` applies to all of it.
fn quantifiable(pattern: String) -> String {
    let mut chars = pattern.chars();
    let single = match (chars.next(), chars.next(), chars.next()) {
        (Some(_), None, _) | (Some('\\'), Some(_), None) => true,
        (Some('['), ..) => pattern.find(']') == Some(pattern.len() - 1),
        _ => false,
    };
    if single {
        pattern
    } else {
        format!("(?:{pattern})")
    }
}

/// Error text for a terminal that has no definition.
pub(crate) fn undefined_terminal(name: &str) -> String {
    format!(
        "Terminal '{name}' is used, but it is not defined. \
Define it, or import it with %import if it is built in."
    )
}

/// A rule with parameters, such as `_sep{x, s}: x (s x)*`.
struct Template {
    parameters: Vec<String>,
    body: Ast,
    expand: bool,
    keeps_strings: bool,
    priority: usize,
}

/// What each parameter of a template stands for. `None` is the empty literal `""`.
type Arguments = HashMap<String, Option<Arc<Symbol>>>;

/// A template's name and arguments, and which of them stay in the tree as strings of a `!rule`.
type TemplateUse = (String, Vec<Option<Arc<Symbol>>>, KeptStrings);

/// A rule to be made from a template.
struct Instance {
    symbol: Arc<Symbol>,
    template: String,
    arguments: Vec<Option<Arc<Symbol>>>,
    kept_strings: KeptStrings,
}

/// Converts grammar-parser AST nodes into parser rules and anonymous terminal definitions.
pub struct RuleCompiler {
    /// Anonymous terminals created for literals, regexes and ranges written inside rules.
    terminals: Vec<Arc<TerminalDef>>,
    /// Name given to each distinct `(pattern, flags)` pair.
    anonymous: HashMap<(String, String), Arc<Symbol>>,
    /// Pattern of every named terminal; anonymous terminals must not reuse these names.
    named: HashMap<String, String>,
    /// Rule names that are taken, by declared rules or by aliases.
    rule_names: HashSet<String>,
    /// Names of the rules that the grammar declares.
    declared: HashSet<String>,
    /// Names of the alias rules created for the rule being compiled.
    aliases: Vec<String>,
    count: usize,
    /// Write the alternatives of a group out in place, so that each has a precedence of its own.
    inline_choices: bool,
    helpers: HashMap<(&'static str, Vec<Alternative>), Arc<Symbol>>,
    rules: HashMap<Arc<Symbol>, Vec<Arc<Rule>>>,
    templates: HashMap<String, Arc<Template>>,
    /// The rule for each template and arguments used so far, so that each is made only once.
    instances: HashMap<TemplateUse, Arc<Symbol>>,
    /// Rules that still have to be made from their templates.
    pending: VecDeque<Instance>,
    /// Arguments of the template being compiled; empty outside templates.
    arguments: Arguments,
    /// The strings that the rule being compiled keeps in the tree.
    kept_strings: KeptStrings,
    /// Priority of the rule being compiled.
    priority: usize,
    /// For parsers with `maybe_placeholders`, whether they keep all tokens.
    placeholders: Option<bool>,
    origins: Origins,
}

impl RuleCompiler {
    /// Creates a compiler aware of the grammar's named terminals.
    pub fn new(named_terminals: &[Arc<TerminalDef>]) -> Self {
        Self {
            terminals: Vec::new(),
            anonymous: HashMap::new(),
            named: named_terminals
                .iter()
                .map(|terminal| (terminal.name.get_value(), terminal.value.clone()))
                .collect(),
            rule_names: HashSet::new(),
            declared: HashSet::new(),
            aliases: Vec::new(),
            count: 0,
            inline_choices: false,
            helpers: HashMap::new(),
            rules: HashMap::new(),
            templates: HashMap::new(),
            instances: HashMap::new(),
            pending: VecDeque::new(),
            arguments: HashMap::new(),
            kept_strings: KeptStrings::None,
            priority: 0,
            placeholders: None,
            origins: Origins::default(),
        }
    }

    /// Compiles for parsers with `maybe_placeholders`. The value tells whether they keep all tokens.
    pub(crate) fn with_placeholders(mut self, placeholders: Option<bool>) -> Self {
        self.placeholders = placeholders;
        self
    }

    /// Sets which grammars the imported rules come from, for errors.
    pub(crate) fn with_origins(mut self, origins: Origins) -> Self {
        self.origins = origins;
        self
    }

    /// Says which grammar an error in the definition `rule` is about.
    fn locate(&self, rule: &Ast, error: SwiftletError) -> SwiftletError {
        self.origins
            .locate(split_modifiers(leaf_text(rule)).1, error)
    }

    /// Prepares for rules whose operators have a precedence. Must be called before `compile`.
    pub(crate) fn expect_precedence(&mut self) {
        self.inline_choices = true;
    }

    /// Returns the compiled rules after checking that every referenced rule exists
    /// and that every rule can match some text.
    pub fn get_grammar(&self) -> Result<HashMap<Arc<Symbol>, Vec<Arc<Rule>>>> {
        for rule in self.rules.values().flatten() {
            for symbol in &rule.expansion {
                if !symbol.is_terminal() && !self.rules.contains_key(symbol) {
                    return Err(GrammarError::RuleProductionNotFound(symbol.get_value()).into());
                }
            }
        }
        if let Some(name) = self.non_productive_rule() {
            return Err(GrammarError::NonProductiveRule(name).into());
        }
        Ok(self.rules.clone())
    }

    /// Returns a rule whose recursion never ends, if the grammar has one.
    ///
    /// Every referenced rule must exist.
    fn non_productive_rule(&self) -> Option<String> {
        // A rule is productive once one alternative has only terminals and productive rules.
        let mut productive: HashSet<&Arc<Symbol>> = HashSet::new();
        loop {
            let before = productive.len();
            for (name, rules) in &self.rules {
                if rules.iter().any(|rule| {
                    rule.expansion
                        .iter()
                        .all(|symbol| symbol.is_terminal() || productive.contains(symbol))
                }) {
                    productive.insert(name);
                }
            }
            if productive.len() == before {
                break;
            }
        }

        // A rule such as `start: expr` fails only because of another one. Report a rule of
        // the recursion itself: every failing rule that it leads to leads back to it.
        let reachable: HashMap<&Arc<Symbol>, HashSet<&Arc<Symbol>>> = self
            .rules
            .keys()
            .filter(|name| !productive.contains(name))
            .map(|name| {
                let mut seen = HashSet::new();
                let mut pending = vec![name];
                while let Some(current) = pending.pop() {
                    for rule in &self.rules[current] {
                        for symbol in &rule.expansion {
                            if !symbol.is_terminal()
                                && !productive.contains(symbol)
                                && seen.insert(symbol)
                            {
                                pending.push(symbol);
                            }
                        }
                    }
                }
                (name, seen)
            })
            .collect();
        // Helper and alias rules have names that the grammar's author did not write.
        reachable
            .iter()
            .filter(|(name, seen)| {
                self.declared.contains(written_name(name.as_str()))
                    && seen.iter().all(|other| reachable[other].contains(*name))
            })
            .map(|(name, _)| written_name(name.as_str()).to_string())
            .min()
    }

    /// Returns the strings written in rules and directives: their terminals, their text and whether
    /// they ignore upper and lower case.
    pub(crate) fn strings(&self) -> impl Iterator<Item = (&Arc<Symbol>, &str, bool)> {
        self.anonymous
            .iter()
            .filter(|((_, flags), _)| flags.starts_with('"'))
            .map(|((text, flags), symbol)| (symbol, text.as_str(), flags.ends_with('i')))
    }

    /// Returns generated terminals.
    pub fn get_terminal(&self) -> Vec<Arc<TerminalDef>> {
        self.terminals.clone()
    }

    /// Compiles grammar rule AST nodes, populating the internal rule and terminal maps.
    ///
    /// Call [`get_grammar`](Self::get_grammar) and [`get_terminal`](Self::get_terminal)
    /// afterward to retrieve the results.
    pub fn compile(&mut self, rules: &[&Ast]) -> Result<()> {
        self.declared.extend(
            rules
                .iter()
                .map(|rule| split_modifiers(leaf_text(rule)).1.to_string()),
        );
        self.rule_names.extend(self.declared.iter().cloned());

        // Templates come first, so that rules can use those declared after them.
        let (templates, plain): (Vec<&Ast>, Vec<&Ast>) =
            rules.iter().partition(|rule| parameters(rule).is_some());
        for rule in templates {
            self.template(rule)
                .map_err(|error| self.locate(rule, error))?;
        }
        for rule in &plain {
            let (_, name) = split_modifiers(leaf_text(rule));
            if self.templates.contains_key(name) {
                return grammar_error(format!("'{name}' is defined as a rule and as a template."));
            }
        }
        for rule in plain {
            self.rule(rule).map_err(|error| self.locate(rule, error))?;
        }

        // Compiling one instance can ask for more.
        while let Some(instance) = self.pending.pop_front() {
            let template = instance.template.clone();
            self.instance(instance)
                .map_err(|error| self.origins.locate(&template, error))?;
        }
        Ok(())
    }

    /// Records a template. It becomes rules when it is used.
    fn template(&mut self, node: &Ast) -> Result<()> {
        let (modifiers, name) = split_modifiers(leaf_text(node));
        let mut names = Vec::new();
        for parameter in parameters(node).unwrap_or_default() {
            let parameter = leaf_text(parameter);
            if let Some(modifier) = split_modifiers(parameter).0.chars().next() {
                return grammar_error(format!(
                    "Parameter '{parameter}' cannot start with '{modifier}'."
                ));
            }
            if names.iter().any(|other| other == parameter) {
                return grammar_error(format!(
                    "Template '{name}' has the parameter '{parameter}' twice."
                ));
            }
            names.push(parameter.to_string());
        }
        let template = Template {
            parameters: names,
            body: children(node).last().unwrap_or(node).clone(),
            expand: modifiers.contains('?'),
            keeps_strings: modifiers.contains('!'),
            priority: rule_priority(node)?,
        };
        if self
            .templates
            .insert(name.to_string(), Arc::new(template))
            .is_some()
        {
            return grammar_error(format!("Template '{name}' is defined more than once."));
        }
        Ok(())
    }

    /// Returns the rule for a use of a template, such as `_sep{NUMBER, ","}`.
    fn template_use(&mut self, nodes: &[Ast]) -> Result<Vec<Alternative>> {
        let Some((name, values)) = nodes.split_first() else {
            return grammar_error("a template use needs a name");
        };
        let name = leaf_text(name);
        let Some(template) = self.templates.get(name).cloned() else {
            return grammar_error(format!("'{name}' is not a template."));
        };
        let expected = template.parameters.len();
        if values.len() != expected {
            return grammar_error(format!(
                "Template '{name}' takes {expected} argument(s), but got {}.",
                values.len()
            ));
        }
        let mut arguments = Vec::with_capacity(expected);
        for value in values {
            // A value is one symbol, or nothing for `""`.
            let alternatives = self.alternatives(value)?;
            let mut symbols = alternatives.into_iter().flat_map(|value| value.symbols);
            arguments.push(symbols.next());
        }

        let strings: Vec<_> = arguments
            .iter()
            .flatten()
            .filter(|symbol| self.keeps(symbol))
            .cloned()
            .collect();
        let kept_strings = if strings.is_empty() || template.keeps_strings {
            KeptStrings::None
        } else {
            KeptStrings::Only(strings)
        };

        let key = (name.to_string(), arguments, kept_strings);
        if let Some(symbol) = self.instances.get(&key) {
            return Ok(vec![Alternative::new(vec![symbol.clone()])]);
        }
        if self.instances.len() == MAX_TEMPLATE_RULES {
            return grammar_error(format!(
                "Templates expand into more than {MAX_TEMPLATE_RULES} rules. \
Check that '{name}' does not use itself with ever larger arguments."
            ));
        }
        // `Ast::strip_alias_suffixes` turns the name back into the template's in the tree.
        let unique = self.unique_name(name, 1);
        let symbol = Arc::new(Symbol::NonTerminal(unique.as_str().into()));
        self.instances.insert(key.clone(), symbol.clone());
        self.pending.push_back(Instance {
            symbol: symbol.clone(),
            template: key.0,
            arguments: key.1,
            kept_strings: key.2,
        });
        Ok(vec![Alternative::new(vec![symbol])])
    }

    /// Returns how many nodes the symbols of an alternative leave, as far as the grammar tells. Hidden
    /// rules and repetitions can leave any number, so they do not count, as in Lark.
    fn nodes(&self, alternative: &Alternative) -> usize {
        let nodes = alternative.symbols.iter().map(|symbol| {
            let name = symbol.as_str();
            if symbol.is_terminal() {
                let is_string = |terminal: &Arc<TerminalDef>| {
                    terminal.is_in_rule && terminal.name.as_str() == name
                };
                let is_dropped =
                    self.placeholders == Some(false) && self.terminals.iter().any(is_string);
                return usize::from(!is_hidden_name(name) && (!is_dropped || self.keeps(symbol)));
            }
            let rules = self.rules.get(symbol).map_or(&[][..], Vec::as_slice);
            if !rules.iter().any(|rule| rule.rule_option.is_helper()) {
                return usize::from(!is_hidden_name(name));
            }
            if rules.iter().any(|rule| rule.expansion.contains(symbol)) {
                return 0;
            }
            let choices = rules.iter().map(|rule| {
                self.nodes(&Alternative {
                    symbols: rule.expansion.clone(),
                    missing: rule.missing.clone(),
                })
            });
            choices.max().unwrap_or(0)
        });
        alternative.missing.len() + nodes.sum::<usize>()
    }

    /// Returns whether `symbol` is a string that the rule being compiled keeps in the tree.
    fn keeps(&self, symbol: &Symbol) -> bool {
        self.kept_strings.keeps(symbol)
            && self
                .terminals
                .iter()
                .any(|terminal| terminal.is_in_rule && *terminal.name == *symbol)
    }

    /// Compiles one template with its arguments.
    fn instance(&mut self, instance: Instance) -> Result<()> {
        let template = self.templates[&instance.template].clone();
        self.arguments = template
            .parameters
            .iter()
            .cloned()
            .zip(instance.arguments)
            .collect();
        self.kept_strings = if template.keeps_strings {
            KeptStrings::All
        } else {
            instance.kept_strings
        };
        self.priority = template.priority;
        let alternatives = self.alternatives(&template.body)?;
        self.arguments.clear();
        let aliases = std::mem::take(&mut self.aliases);
        let meta = RuleMeta::new(template.expand, template.priority, Some(aliases))
            .keep(std::mem::take(&mut self.kept_strings));
        self.insert_rules(instance.symbol.as_str(), alternatives, meta);
        Ok(())
    }

    /// Takes a rule name starting with `name` that nothing else has.
    fn unique_name(&mut self, name: &str, mut suffix: usize) -> String {
        loop {
            let unique = format!("{name}{ALIAS_SEPARATOR}{suffix}");
            if self.rule_names.insert(unique.clone()) {
                return unique;
            }
            suffix += 1;
        }
    }

    /// Compiles one rule declaration. Repeated declarations add alternatives.
    fn rule(&mut self, node: &Ast) -> Result<()> {
        let (modifiers, name) = split_modifiers(leaf_text(node));
        let body = children(node).last().unwrap_or(node);
        self.priority = rule_priority(node)?;

        if modifiers.contains('!') {
            self.kept_strings = KeptStrings::All;
        }
        let alternatives = self.alternatives(body)?;
        let aliases = std::mem::take(&mut self.aliases);
        let meta = RuleMeta::new(modifiers.contains('?'), self.priority, Some(aliases))
            .keep(std::mem::take(&mut self.kept_strings));
        self.insert_rules(name, alternatives, meta);
        Ok(())
    }

    /// Adds productions for `name` and returns its symbol.
    fn insert_rules(
        &mut self,
        name: &str,
        alternatives: Vec<Alternative>,
        meta: RuleMeta,
    ) -> Arc<Symbol> {
        let origin = Arc::new(Symbol::NonTerminal(name.into()));
        let meta = Arc::new(meta);
        let rules = self.rules.entry(origin.clone()).or_default();
        for Alternative { symbols, missing } in alternatives {
            let order = rules.len();
            let rule = Rule::new(origin.clone(), symbols, meta.clone(), order);
            rules.push(Arc::new(rule.with_missing(missing)));
        }
        origin
    }

    /// Returns a hidden helper rule matching `alternatives`, reusing an equivalent one.
    fn helper(&mut self, kind: &'static str, alternatives: Vec<Alternative>) -> Arc<Symbol> {
        let key = (kind, alternatives);
        if let Some(symbol) = self.helpers.get(&key) {
            return symbol.clone();
        }
        self.count += 1;
        let name = format!("{kind}_{}", self.count);
        let mut productions = Vec::new();
        for alternative in &key.1 {
            if kind == "_expr_+" {
                let list = Arc::new(Symbol::NonTerminal(name.as_str().into()));
                productions.push(Alternative::new(vec![list]).followed_by(alternative));
            }
            productions.push(alternative.clone());
        }
        let symbol = self.insert_rules(&name, productions, RuleMeta::helper());
        self.helpers.insert(key, symbol.clone());
        symbol
    }

    /// Expands a grammar expression into the productions it stands for.
    ///
    /// An empty production means that the expression can match nothing.
    fn alternatives(&mut self, ast: &Ast) -> Result<Vec<Alternative>> {
        let nodes = children(ast);
        match ast.tree_name().unwrap_or_default() {
            "terminal" => {
                let symbol = Symbol::Terminal(leaf_text(ast).to_string());
                Ok(vec![Alternative::new(vec![Arc::new(symbol)])])
            }
            "non_terminal" => {
                let name = leaf_text(ast);
                if name.contains('!') {
                    return misplaced_modifier(name);
                }
                if let Some(argument) = self.arguments.get(name) {
                    return Ok(vec![Alternative::new(argument.iter().cloned().collect())]);
                }
                if self.templates.contains_key(name) {
                    return grammar_error(format!(
                        "'{name}' is a template, so it needs arguments: {name}{{...}}"
                    ));
                }
                let symbol = Symbol::NonTerminal(name.into());
                Ok(vec![Alternative::new(vec![Arc::new(symbol)])])
            }
            "template_use" => self.template_use(nodes),
            "string" | "regex" | "range" => {
                let symbol = self.anonymous_terminal(ast)?;
                Ok(vec![Alternative::new(symbol.into_iter().collect())])
            }
            "expansion" => self.sequence(nodes),
            "empty" => Ok(vec![Alternative::default()]),
            "or_expansion" => self.choice(nodes),
            "maybe" => {
                let mut alternatives = self.union(nodes)?;
                let missing = match self.placeholders {
                    Some(_) => alternatives.iter().map(|choice| self.nodes(choice)).max(),
                    None => None,
                };
                take_empty(&mut alternatives);
                alternatives.push(Alternative::missing(missing.unwrap_or(0)));
                Ok(alternatives)
            }
            "op_expansion" => self.repetition(&nodes[0], leaf_text(&nodes[1])),
            "repeat" => {
                let (min, max) = repeat_bounds(ast)?;
                self.counted(&nodes[0], min, max)
            }
            "alias" => self.alias(nodes),
            other => grammar_error(format!("'{other}' cannot be used inside a rule.")),
        }
    }

    /// Collects the alternatives of every node.
    fn union(&mut self, nodes: &[Ast]) -> Result<Vec<Alternative>> {
        let mut result = Vec::new();
        for node in nodes {
            result.extend(self.alternatives(node)?);
        }
        Ok(result)
    }

    /// Expands concatenated expressions into every combination of their alternatives.
    fn sequence(&mut self, nodes: &[Ast]) -> Result<Vec<Alternative>> {
        let mut result = vec![Alternative::default()];
        for node in nodes {
            let mut alternatives = self.alternatives(node)?;
            if alternatives.len() > 1 && result.len() * alternatives.len() > MAX_INLINE_ALTERNATIVES
            {
                let helper = self.helper("_optional", alternatives);
                alternatives = vec![Alternative::new(vec![helper])];
            }
            result = alternatives
                .iter()
                .flat_map(|tail| result.iter().map(move |head| head.followed_by(tail)))
                .collect();
        }
        Ok(distinct(result))
    }

    /// Moves `|` alternatives into a helper rule, unless they are written out in place.
    fn choice(&mut self, nodes: &[Ast]) -> Result<Vec<Alternative>> {
        if let [node] = nodes {
            return self.alternatives(node);
        }
        let mut alternatives = self.union(nodes)?;
        let empty = take_empty(&mut alternatives);

        let mut result = match alternatives.len() {
            0 | 1 => alternatives,
            _ if self.inline_choices => alternatives,
            _ => vec![Alternative::new(vec![
                self.helper("_or_expr", alternatives),
            ])],
        };
        result.extend(empty);
        Ok(result)
    }

    /// Expands the postfix operators `?`, `+` and `*`.
    fn repetition(&mut self, operand: &Ast, operator: &str) -> Result<Vec<Alternative>> {
        let mut alternatives = self.alternatives(operand)?;
        let empty = take_empty(&mut alternatives);

        if operator != "?" && !alternatives.is_empty() {
            alternatives = vec![Alternative::new(vec![self.helper("_expr_+", alternatives)])];
        }
        match operator {
            "+" => alternatives.extend(empty),
            "?" => alternatives.push(empty.unwrap_or_default()),
            // No copy at all is not the same as one that is empty.
            _ => alternatives.push(Alternative::default()),
        }
        Ok(alternatives)
    }

    /// Expands `operand~min..max` into one production for every way to write the copies.
    fn counted(&mut self, operand: &Ast, mut min: usize, max: usize) -> Result<Vec<Alternative>> {
        if max > MAX_RULE_REPEAT {
            return grammar_error(format!(
                "repeat count {max} is too large; a rule allows at most {MAX_RULE_REPEAT}"
            ));
        }
        let mut alternatives = self.alternatives(operand)?;
        let needed = min;
        // Copies that may be empty make every smaller count possible.
        let empty = take_empty(&mut alternatives).inspect(|_| min = 0);
        let empty = empty.map_or(0, |copy| copy.missing.len());
        if alternatives.is_empty() {
            return Ok(vec![Alternative::missing(empty * needed)]);
        }

        // Move the operand into a helper rule if writing its copies out would be too much.
        let longest = alternatives
            .iter()
            .map(|copy| copy.symbols.len())
            .max()
            .unwrap_or(0);
        let productions = (min..=max).try_fold(0usize, |sum, count| {
            let ways = alternatives.len().checked_pow(u32::try_from(count).ok()?)?;
            sum.checked_add(ways)
        });
        let small = longest.saturating_mul(max) <= MAX_RULE_REPEAT
            && (alternatives.len() == 1 || productions.is_some_and(|n| n <= MAX_RULE_REPEAT));
        if !small {
            alternatives = vec![Alternative::new(vec![self.helper("_repeat", alternatives)])];
        }

        let mut copies = vec![Alternative::default()];
        let mut result = Vec::new();
        for count in 0..=max {
            if count >= min {
                let rest = Alternative::missing(empty * needed.saturating_sub(count));
                result.extend(copies.iter().map(|copies| copies.followed_by(&rest)));
            }
            if count < max {
                copies = copies
                    .iter()
                    .flat_map(|head| alternatives.iter().map(move |tail| head.followed_by(tail)))
                    .collect();
            }
        }
        Ok(distinct(result))
    }

    /// Compiles `expansion -> name` into its own rule, which appears in the tree as `name`.
    fn alias(&mut self, nodes: &[Ast]) -> Result<Vec<Alternative>> {
        let Some((alias, body)) = nodes.split_last() else {
            return grammar_error("an alias needs an expression and a name");
        };
        let alias = leaf_text(alias);
        if alias.contains('!') {
            return misplaced_modifier(alias);
        }
        let alternatives = self.sequence(body)?;

        // The same alias may be used many times, or match a rule's name, so the rule behind
        // each use gets a name of its own. `Ast::strip_alias_suffixes` restores it in the tree.
        let name = if self.rule_names.insert(alias.to_string()) {
            alias.to_string()
        } else {
            self.unique_name(alias, 2)
        };
        self.aliases.push(name.clone());
        let meta = RuleMeta::alias(self.priority).keep(self.kept_strings.clone());
        let symbol = self.insert_rules(&name, alternatives, meta);
        Ok(vec![Alternative::new(vec![symbol])])
    }

    /// Reads `%left` and `%right` lines, which must come in grammar order, and gives every rule
    /// the precedence of its last terminal. Returns the precedence of the terminals.
    pub(crate) fn precedence(
        &mut self,
        declarations: &[&Ast],
    ) -> Result<HashMap<Arc<Symbol>, Precedence>> {
        let mut terminals = HashMap::new();
        for (level, declaration) in declarations.iter().enumerate() {
            let directive = leaf_text(declaration);
            let precedence = Precedence {
                level,
                associativity: match directive {
                    "%left" => Associativity::Left,
                    _ => Associativity::Right,
                },
            };
            // The first child is the directive itself.
            for operator in children(declaration).iter().skip(1) {
                let text = leaf_text(operator);
                let symbol = match operator.tree_name() {
                    Some("string") => self.anonymous_terminal(operator)?,
                    _ => Some(Arc::new(Symbol::Terminal(text.to_string()))),
                };
                let Some(symbol) = symbol else {
                    return grammar_error(format!("{directive} needs text to match, not {text}."));
                };
                if terminals.insert(symbol, precedence).is_some() {
                    return grammar_error(format!("{text} has more than one precedence."));
                }
            }
        }
        if terminals.is_empty() {
            return Ok(terminals);
        }

        let known = self.rules.clone();
        for rule in self.rules.values_mut().flatten() {
            let last = last_terminal(&rule.expansion, &known, &terminals, &mut Vec::new());
            if let LastTerminal::Found(precedence) = last {
                Arc::make_mut(rule).precedence = precedence;
            }
        }
        Ok(terminals)
    }

    /// Returns the terminal for a literal, regex or range written outside a terminal definition.
    ///
    /// Returns `None` for the empty literal `""`, which matches nothing.
    pub(crate) fn anonymous_terminal(&mut self, ast: &Ast) -> Result<Option<Arc<Symbol>>> {
        let text = leaf_text(ast);
        match ast.tree_name().unwrap_or_default() {
            "string" => {
                let (value, ignore_case) = parse_literal(text);
                if value.is_empty() {
                    return Ok(None);
                }
                let flags = if ignore_case { "\"i" } else { "\"" };
                let raw = text.strip_suffix('i').unwrap_or(text);
                let raw = raw.strip_prefix('"').unwrap_or(raw);
                let raw = raw.strip_suffix('"').unwrap_or(raw);
                let candidates = [raw.to_uppercase(), raw.to_string()];
                self.register(value, flags, &candidates, |name, value| {
                    let mut terminal = if ignore_case {
                        let flags = RegexFlag {
                            i: true,
                            ..Default::default()
                        };
                        let pattern = fancy_regex::escape(value);
                        TerminalDef::try_with_regex(name, &pattern, flags, 0)?
                    } else {
                        TerminalDef::with_string(name, value, 0)
                    };
                    terminal.is_literal = true;
                    terminal.is_in_rule = true;
                    Ok(terminal)
                })
                .map(Some)
            }
            kind @ ("regex" | "range") => {
                let (pattern, flags) = if kind == "regex" {
                    let (pattern, flags) = split_regex(text);
                    (pattern.to_string(), flags)
                } else {
                    (range_pattern(ast)?, "")
                };
                let name = format!("__PATTERN__{}__1", pattern.to_uppercase());
                self.register(pattern, flags, &[name], |name, pattern| {
                    let flags = RegexFlag {
                        i: flags.contains('i'),
                        m: flags.contains('m'),
                        s: flags.contains('s'),
                        u: true,
                        x: flags.contains('x'),
                    };
                    TerminalDef::try_with_regex(name, pattern, flags, 0)
                })
                .map(Some)
            }
            other => grammar_error(format!("'{other}' is not a terminal.")),
        }
    }

    /// Reuses or creates the anonymous terminal for `(value, flags)`.
    fn register(
        &mut self,
        value: String,
        flags: &str,
        candidates: &[String],
        build: impl FnOnce(&str, &str) -> Result<TerminalDef>,
    ) -> Result<Arc<Symbol>> {
        let key = (value, flags.to_string());
        if let Some(symbol) = self.anonymous.get(&key) {
            return Ok(symbol.clone());
        }

        // A leading underscore would hide the token.
        let visible: Vec<String> = candidates
            .iter()
            .map(|name| match name.strip_prefix('_') {
                Some(_) if !name.starts_with("__PATTERN__") => format!("__LITERAL__{name}"),
                _ => name.clone(),
            })
            .collect();

        // `"if"` next to `IF: "if"` is the same token, so it shares the named terminal.
        if flags == "\""
            && self.named.get(&candidates[0]).map(String::as_str)
                == Some(fancy_regex::escape(&key.0).as_ref())
        {
            let symbol = Arc::new(Symbol::Terminal(candidates[0].clone()));
            self.anonymous.insert(key, symbol.clone());
            return Ok(symbol);
        }

        let is_free = |name: &String| {
            name != "$END"
                && !self.named.contains_key(name)
                && !self.anonymous.values().any(|used| used.as_str() == name)
        };
        let name = visible
            .iter()
            .cloned()
            .chain((2..).map(|n| format!("{}_{n}", visible[0])))
            .find(is_free)
            .unwrap_or_default();

        let terminal = Arc::new(build(&name, &key.0)?);
        let symbol = terminal.name.clone();
        self.terminals.push(terminal);
        self.anonymous.insert(key, symbol.clone());
        Ok(symbol)
    }
}

/// The last terminal of a production, as far as precedence is concerned.
#[derive(Clone, Copy, PartialEq)]
enum LastTerminal {
    /// There is no terminal.
    Missing,
    /// There is one, with this precedence.
    Found(Option<Precedence>),
}

/// Finds the last terminal of `expansion`. Generated rules, such as the one for `("+" e)+`, count
/// as if they were written in place. Alternatives that disagree give no precedence.
fn last_terminal<'a>(
    expansion: &'a [Arc<Symbol>],
    rules: &'a HashMap<Arc<Symbol>, Vec<Arc<Rule>>>,
    terminals: &HashMap<Arc<Symbol>, Precedence>,
    active: &mut Vec<&'a Arc<Symbol>>,
) -> LastTerminal {
    for symbol in expansion.iter().rev() {
        if symbol.is_terminal() {
            return LastTerminal::Found(terminals.get(symbol).copied());
        }
        // A repetition refers to itself, which adds nothing new.
        let productions = rules.get(symbol).map(Vec::as_slice).unwrap_or_default();
        if active.contains(&symbol) || !productions.iter().any(|rule| rule.rule_option.is_helper())
        {
            continue;
        }
        active.push(symbol);
        let mut found = productions
            .iter()
            .map(|rule| last_terminal(&rule.expansion, rules, terminals, active));
        let first = found.next().unwrap_or(LastTerminal::Missing);
        let agree = found.all(|other| other == first);
        active.pop();
        match first {
            _ if !agree => return LastTerminal::Found(None),
            LastTerminal::Missing => continue,
            found => return found,
        }
    }
    LastTerminal::Missing
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unescape_resolves_known_escapes_and_keeps_the_rest() {
        assert_eq!(unescape(r"a\n\t\\\x41\u00e9"), "a\n\t\\A\u{e9}");
        assert_eq!(unescape(r"\"), "\\");
        assert_eq!(unescape(r"\d\xZZ\é"), r"\d\xZZ\é");
    }

    #[test]
    fn parse_literal_reads_the_case_flag() {
        assert_eq!(parse_literal(r#""ab""#), ("ab".to_string(), false));
        assert_eq!(parse_literal(r#""ab"i"#), ("ab".to_string(), true));
        assert_eq!(parse_literal(r#""\"""#), ("\"".to_string(), false));
    }

    #[test]
    fn quantifiable_wraps_only_when_needed() {
        for pattern in ["a", r"\+", "[a-z]", r"\d"] {
            assert_eq!(quantifiable(pattern.to_string()), pattern);
        }
        assert_eq!(quantifiable("ab".to_string()), "(?:ab)");
        assert_eq!(quantifiable("[a][b]".to_string()), "(?:[a][b])");
    }
}
