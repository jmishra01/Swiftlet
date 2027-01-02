//! Takes rules and terminals from other grammars, as in `%import numbers (INT, expr)`.
//!
//! This happens before anything is compiled: the definitions are added to the tree of the grammar,
//! with everything that they use. The result is the same as if all were written in one grammar.

use crate::ast::Ast;
use crate::common::get_common_terminals;
use crate::error::{GrammarError, SwiftletError};
use crate::lexer::Token;
use crate::transform::{
    children, fetch_terminals, grammar_error, leaf_text, parameters, split_modifiers,
    undefined_terminal,
};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

type Result<T> = std::result::Result<T, SwiftletError>;

/// Returns the text of the grammar with this name.
pub(crate) type Source<'s> = dyn FnMut(&str) -> Result<String> + 's;

/// The name of the node for `%import` with the name of a grammar.
const IMPORT: &str = "grammar_import";

/// The grammar that imports from the others has no name.
const MAIN: &str = "";

/// What a name stands for, however it is written in the grammar that uses it.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
enum Origin {
    BuiltIn(String),
    /// The name of a grammar, and a name that it defines.
    Grammar(String, String),
}

struct Grammar {
    items: Vec<Ast>,
    /// Whether the grammar defines a rule or a terminal with this name.
    defined: HashSet<String>,
    /// What the names stand for that the grammar imports.
    imported: HashMap<String, Origin>,
    /// The same in the order of the `%import` lines.
    order: Vec<Origin>,
}

/// A grammar with everything that it imports.
#[derive(Clone, Debug)]
pub(crate) struct Merged {
    pub(crate) tree: Ast,
    /// The grammar that each imported name comes from.
    pub(crate) origins: Origins,
}

/// The grammar that each imported name comes from, by the name that it has in the result.
#[derive(Clone, Debug, Default)]
pub(crate) struct Origins(HashMap<String, String>);

impl Origins {
    /// Says which grammar an error is about, if the definition of `name` was imported.
    pub(crate) fn locate(&self, name: &str, error: SwiftletError) -> SwiftletError {
        match self.0.get(name) {
            Some(grammar) => in_grammar(grammar, error),
            None => error,
        }
    }
}

/// Starts the message of an error in an imported grammar.
fn start_of_message(grammar: &str) -> String {
    format!("In the imported grammar '{grammar}': ")
}

fn in_grammar(grammar: &str, error: SwiftletError) -> SwiftletError {
    let message = match error {
        SwiftletError::Grammar(GrammarError::Parse(message)) => message,
        other => other.to_string(),
    };
    // A terminal can use one of another grammar, where the error is.
    if message.starts_with("In the imported grammar '") {
        return GrammarError::Parse(message).into();
    }
    GrammarError::Parse(start_of_message(grammar) + &message).into()
}

/// Adds what `tree` imports from other grammars to it. `parse` returns the tree of a grammar.
pub(crate) fn merge(
    tree: Ast,
    source: &mut Source,
    parse: &dyn Fn(&str) -> Result<Ast>,
) -> Result<Merged> {
    if !children(&tree).iter().any(is_import) {
        return Ok(Merged {
            tree,
            origins: Origins::default(),
        });
    }
    let mut grammars = Grammars {
        source,
        parse,
        loaded: HashMap::new(),
        order: Vec::new(),
        path: Vec::new(),
    };
    grammars.add(MAIN, tree)?;
    grammars.merge()
}

fn is_import(item: &Ast) -> bool {
    item.tree_name() == Some(IMPORT)
}

fn is_definition(item: &Ast) -> bool {
    matches!(item.tree_name(), Some("rule" | "term"))
}

/// Returns the name that a rule or terminal is defined with.
fn defined_name(item: &Ast) -> &str {
    split_modifiers(leaf_text(item)).1
}

/// Calls `f` with each name that `node` uses and whether it is the name of a terminal.
fn for_each_use(
    node: &Ast,
    parameters: &[&str],
    f: &mut impl FnMut(&str, bool) -> Result<()>,
) -> Result<()> {
    map_uses(node, parameters, &mut |name, is_terminal| {
        f(name, is_terminal).map(|()| None)
    })
    .map(|_| ())
}

/// Copies `node` with the names that `f` returns in place of those that it uses.
fn map_uses(
    node: &Ast,
    parameters: &[&str],
    f: &mut impl FnMut(&str, bool) -> Result<Option<String>>,
) -> Result<Ast> {
    let Ast::Tree(kind, nodes) = node else {
        return Ok(node.clone());
    };
    let is_terminal = &**kind == "terminal";
    if is_terminal || &**kind == "non_terminal" {
        let name = leaf_text(node);
        if parameters.contains(&name) {
            return Ok(node.clone());
        }
        let new = f(name, is_terminal)?;
        return Ok(new.map_or_else(|| node.clone(), |new| renamed(node, new)));
    }
    let mut mapped = Vec::with_capacity(nodes.len());
    for (index, child) in nodes.iter().enumerate() {
        // The last child of an alias is the name that it gives.
        let is_use = &**kind != "alias" || index + 1 < nodes.len();
        mapped.push(if is_use {
            map_uses(child, parameters, f)?
        } else {
            child.clone()
        });
    }
    Ok(Ast::Tree(kind.clone(), mapped))
}

/// Returns a `terminal` or `non_terminal` node with another name.
fn renamed(node: &Ast, name: String) -> Ast {
    let nodes = children(node).iter().map(|child| match child {
        Ast::Token(token) => {
            let end = name.len();
            let terminal = token.terminal.clone();
            Ast::Token(Token::new(name.as_str(), 0, end, token.line(), terminal))
        }
        tree => tree.clone(),
    });
    let kind = node.tree_name().unwrap_or_default();
    Ast::Tree(kind.into(), nodes.collect())
}

/// Returns the name for something that comes along without being listed. A `_` stays in front,
/// because it leaves the name out of the tree.
fn prefixed(grammar: &str, name: &str) -> String {
    match name.strip_prefix('_') {
        Some(rest) => format!("_{grammar}__{rest}"),
        None => format!("{grammar}__{name}"),
    }
}

/// Splits a definition into the part with its name and the rest, and returns its parameters.
fn split_definition(item: &Ast) -> (&Ast, &[Ast], Vec<&str>) {
    let names = parameters(item).unwrap_or_default();
    let nodes = children(item);
    (
        &nodes[0],
        &nodes[1..],
        names.iter().map(leaf_text).collect(),
    )
}

struct Grammars<'g, 's> {
    source: &'g mut Source<'s>,
    parse: &'g dyn Fn(&str) -> Result<Ast>,
    loaded: HashMap<String, Grammar>,
    /// The names of the grammars, each after those that it imports from, `MAIN` last.
    order: Vec<String>,
    /// The grammars that are being loaded, each imported by the one before it.
    path: Vec<String>,
}

impl Grammars<'_, '_> {
    /// Loads the grammar `name`, and those that it imports from.
    fn load(&mut self, name: &str) -> Result<()> {
        if self.path.iter().any(|other| other == name) {
            let start = self.path.iter().position(|other| other == name);
            let circle = self.path[start.unwrap_or(0)..].iter();
            let circle: Vec<String> = circle.map(|name| format!("'{name}'")).collect();
            return grammar_error(format!(
                "Grammars cannot import each other in a circle: {} imports '{name}'.",
                circle.join(" imports ")
            ));
        }
        if self.loaded.contains_key(name) {
            return Ok(());
        }
        let text = (self.source)(name)?;
        let tree = (self.parse)(&text).map_err(|error| in_grammar(name, error))?;
        self.path.push(name.to_string());
        self.add(name, tree)?;
        self.path.pop();
        Ok(())
    }

    fn add(&mut self, name: &str, tree: Ast) -> Result<()> {
        let locate = |error| match name {
            MAIN => error,
            _ => in_grammar(name, error),
        };
        let Ast::Tree(_, items) = tree else {
            return grammar_error("a grammar needs rules");
        };
        if name != MAIN
            && items
                .iter()
                .any(|item| item.tree_name() == Some("precedence"))
        {
            return grammar_error(
                start_of_message(name)
                    + "%left and %right only count for the grammar that they are in. \
Move them to the one that imports from it.",
            );
        }
        if name != MAIN && items.iter().any(|item| item.tree_name() == Some("indent")) {
            return grammar_error(
                start_of_message(name)
                    + "%indent only counts for the grammar that it is in. \
Move it, and the rules for blocks, to the one that imports from it.",
            );
        }
        for target in items.iter().filter(|item| is_import(item)).map(leaf_text) {
            if target.starts_with(['?', '!']) {
                let message = format!("'{target}' is not the name of a grammar.");
                return grammar_error(message).map_err(locate);
            }
            self.load(target)?;
        }
        let grammar = self.read(items).map_err(locate)?;
        self.loaded.insert(name.to_string(), grammar);
        self.order.push(name.to_string());
        Ok(())
    }

    /// Finds out what a grammar defines and imports. Those that it imports from must be loaded.
    fn read(&self, items: Vec<Ast>) -> Result<Grammar> {
        let defined: HashSet<String> = items
            .iter()
            .filter(|item| is_definition(item))
            .map(|item| defined_name(item).to_string())
            .collect();
        let mut imported: HashMap<String, Origin> = HashMap::new();
        let mut order = Vec::new();
        for item in items
            .iter()
            .filter(|item| item.tree_name() == Some("import"))
        {
            for name in fetch_terminals(item) {
                if !get_common_terminals().contains_key(&name) {
                    return Err(unknown_built_in(&name));
                }
                imported.insert(name.clone(), Origin::BuiltIn(name));
            }
        }
        for item in items.iter().filter(|item| is_import(item)) {
            let target = leaf_text(item);
            for name in children(item)[1..].iter().map(leaf_text) {
                let Some(origin) = self.loaded[target].meaning(target, name) else {
                    return grammar_error(format!(
                        "'{name}' is not defined in '{target}', so it cannot be imported."
                    ));
                };
                if defined.contains(name) {
                    return grammar_error(format!(
                        "'{name}' is defined here and imported from '{target}'."
                    ));
                }
                let other = imported.insert(name.to_string(), origin.clone());
                if let Some(other) = other
                    && other != origin
                {
                    return grammar_error(match other {
                        Origin::BuiltIn(_) => format!(
                            "'{name}' is imported from '{target}', and is also a built-in \
terminal that is imported."
                        ),
                        Origin::Grammar(other, _) if other == target => {
                            format!("'{name}' is imported from '{target}' twice.")
                        }
                        Origin::Grammar(other, _) => format!(
                            "'{name}' is imported from two grammars: '{other}' and '{target}'."
                        ),
                    });
                }
                order.push(origin);
            }
        }
        Ok(Grammar {
            items,
            defined,
            imported,
            order,
        })
    }

    /// Returns what a definition uses. Names that stand for nothing are an error.
    fn uses(&self, grammar: &str, item: &Ast) -> Result<Vec<Origin>> {
        let (_, rest, parameters) = split_definition(item);
        let mut found = Vec::new();
        for node in rest
            .iter()
            .filter(|node| node.tree_name() != Some("params"))
        {
            for_each_use(node, &parameters, &mut |name, is_terminal| {
                match self.loaded[grammar].meaning(grammar, name) {
                    Some(origin) => found.push(origin),
                    // Reported when the definition is compiled.
                    None if name.starts_with(['?', '!']) => {}
                    None if is_terminal => return grammar_error(undefined_terminal(name)),
                    None => {
                        return grammar_error(format!(
                            "Rule '{name}' is used, but it is not defined."
                        ));
                    }
                }
                Ok(())
            })
            .map_err(|error| in_grammar(grammar, error))?;
        }
        Ok(found)
    }

    /// Returns everything that the main grammar imports, and what that uses.
    fn needed(&self) -> Result<HashSet<Origin>> {
        let mut definitions: HashMap<(&str, &str), Vec<&Ast>> = HashMap::new();
        for (name, grammar) in &self.loaded {
            for item in grammar.items.iter().filter(|item| is_definition(item)) {
                let key = (name.as_str(), defined_name(item));
                definitions.entry(key).or_default().push(item);
            }
        }
        let mut pending = self.loaded[MAIN].order.clone();
        let mut needed: HashSet<Origin> = pending.iter().cloned().collect();
        while let Some(origin) = pending.pop() {
            let Origin::Grammar(grammar, name) = &origin else {
                continue;
            };
            for item in &definitions[&(grammar.as_str(), name.as_str())] {
                for other in self.uses(grammar, item)? {
                    if needed.insert(other.clone()) {
                        pending.push(other);
                    }
                }
            }
        }
        Ok(needed)
    }

    fn merge(mut self) -> Result<Merged> {
        let needed = self.needed()?;
        let names = self.names(&needed)?;
        self.check_unlisted(&names)?;

        let mut origins = HashMap::new();
        let mut added = Vec::new();
        for grammar in self.order.iter().filter(|name| *name != MAIN) {
            for item in &self.loaded[grammar].items {
                let origin = Origin::Grammar(grammar.clone(), defined_name(item).to_string());
                if !is_definition(item) || !needed.contains(&origin) {
                    continue;
                }
                origins.insert(names[&origin].clone(), grammar.clone());
                added.push(self.rename(grammar, item, &names)?);
            }
        }
        let main = &self.loaded[MAIN].imported;
        let mut built_in: Vec<Ast> = needed
            .iter()
            .filter_map(|origin| match origin {
                Origin::BuiltIn(name) if main.get(name) != Some(origin) => Some(name),
                Origin::BuiltIn(name) if self.loaded[MAIN].order.contains(origin) => Some(name),
                _ => None,
            })
            .map(|name| built_in_import(name))
            .collect();
        // So that the same grammar always gives the same result.
        built_in.sort_by(|a, b| leaf_text(a).cmp(leaf_text(b)));

        let main = self.loaded.remove(MAIN);
        let mut items = main.map(|grammar| grammar.items).unwrap_or_default();
        items.retain(|item| !is_import(item));
        items.extend(added);
        items.extend(built_in);
        Ok(Merged {
            tree: Ast::Tree("start".into(), items),
            origins: Origins(origins),
        })
    }

    /// Returns the name in the result for everything that is imported.
    fn names(&self, needed: &HashSet<Origin>) -> Result<HashMap<Origin, String>> {
        let main = &self.loaded[MAIN];
        let listed: HashMap<&Origin, &String> = main
            .imported
            .iter()
            .map(|(name, origin)| (origin, name))
            .collect();
        let mut names = HashMap::new();
        let mut taken: HashMap<String, &Origin> = HashMap::new();
        let mut sorted: Vec<&Origin> = needed.iter().collect();
        // So that the message is the same on every run.
        sorted.sort_by_key(|origin| match origin {
            Origin::BuiltIn(name) => (MAIN, name),
            Origin::Grammar(grammar, name) => (grammar.as_str(), name),
        });
        for origin in sorted {
            let name = match (listed.get(origin), origin) {
                (Some(name), _) => (*name).clone(),
                (None, Origin::BuiltIn(name)) => name.clone(),
                (None, Origin::Grammar(grammar, name)) => prefixed(grammar, name),
            };
            let in_main = main.imported.get(&name);
            let is_other = in_main.is_some_and(|other| other != origin);
            if main.defined.contains(&name) || is_other || taken.contains_key(&name) {
                return grammar_error(match origin {
                    Origin::BuiltIn(_) => format!(
                        "An imported grammar uses the built-in terminal '{name}', so nothing \
else can have this name."
                    ),
                    Origin::Grammar(grammar, short) => format!(
                        "'{short}' of the imported grammar '{grammar}' gets the name '{name}', so \
nothing else can have it."
                    ),
                });
            }
            taken.insert(name.clone(), origin);
            names.insert(origin.clone(), name);
        }
        Ok(names)
    }

    /// Makes sure that the main grammar only uses what it lists. Otherwise it could use something
    /// that just happens to come along.
    fn check_unlisted(&self, names: &HashMap<Origin, String>) -> Result<()> {
        let main = &self.loaded[MAIN];
        let origins: HashMap<&str, &Origin> = names
            .iter()
            .map(|(origin, name)| (name.as_str(), origin))
            .collect();
        for item in &main.items {
            let kind = item.tree_name().unwrap_or_default();
            if matches!(kind, IMPORT | "import") {
                continue;
            }
            for_each_use(item, &[], &mut |name, _| {
                if main.meaning(MAIN, name).is_some() {
                    return Ok(());
                }
                match origins.get(name) {
                    // Built-in terminals can be ignored without an import.
                    Some(Origin::BuiltIn(_)) if kind != "ignore" => {
                        grammar_error(undefined_terminal(name))
                    }
                    Some(Origin::Grammar(grammar, short)) => grammar_error(format!(
                        "To use '{short}' of the grammar '{grammar}', list it: \
`%import {grammar} ({short})`."
                    )),
                    _ => Ok(()),
                }
            })?;
        }
        Ok(())
    }

    /// Copies a definition with the names that the result has.
    fn rename(&self, grammar: &str, item: &Ast, names: &HashMap<Origin, String>) -> Result<Ast> {
        let (head, rest, parameters) = split_definition(item);
        let (modifiers, name) = split_modifiers(leaf_text(head));
        let origin = Origin::Grammar(grammar.to_string(), name.to_string());
        let mut nodes = vec![renamed(head, format!("{modifiers}{}", names[&origin]))];
        for node in rest {
            nodes.push(map_uses(node, &parameters, &mut |name, _| {
                let origin = self.loaded[grammar].meaning(grammar, name);
                Ok(origin.and_then(|origin| names.get(&origin).cloned()))
            })?);
        }
        Ok(Ast::Tree(
            item.tree_name().unwrap_or_default().into(),
            nodes,
        ))
    }
}

impl Grammar {
    /// Returns what `name` stands for in this grammar, which is called `grammar`.
    fn meaning(&self, grammar: &str, name: &str) -> Option<Origin> {
        if self.defined.contains(name) {
            return Some(Origin::Grammar(grammar.to_string(), name.to_string()));
        }
        self.imported.get(name).cloned()
    }
}

/// Returns the node for `%import NAME` of a built-in terminal.
fn built_in_import(name: &str) -> Ast {
    let terminal = crate::lexer::Symbol::Terminal("TERMINAL".to_string());
    let token = Token::new(name, 0, name.len(), 0, terminal.into());
    let node = Ast::Tree("terminal".into(), vec![Ast::Token(token)]);
    Ast::Tree("import".into(), vec![node])
}

pub(crate) fn unknown_built_in(name: &str) -> SwiftletError {
    let message = format!("'{name}' is not a built-in terminal, so it cannot be imported.");
    GrammarError::Parse(message).into()
}

/// Finds the file of the grammar `name` in a folder: `name.g` or `name.gmr`.
pub(crate) fn find_file(folder: &Path, name: &str) -> Result<PathBuf> {
    let [short, long] = ["g", "gmr"].map(|extension| folder.join(format!("{name}.{extension}")));
    let message = match (short.exists(), long.exists()) {
        (true, false) => return Ok(short),
        (false, true) => return Ok(long),
        (true, true) => format!(
            "The grammar '{name}' is imported, but there are two files for it: `{}` and `{}`. \
Remove or rename one of them.",
            short.display(),
            long.display()
        ),
        (false, false) if name == "common" => return Err(unknown_grammar(name)),
        (false, false) => {
            let lark = folder.join(format!("{name}.lark"));
            let hint = if lark.exists() {
                format!(" Rename `{}` to use it.", lark.display())
            } else {
                String::new()
            };
            format!(
                "The grammar '{name}' is imported, but there is no file `{}` or `{}`.{hint}",
                short.display(),
                long.display()
            )
        }
    };
    Err(GrammarError::Parse(message).into())
}

/// Says that nobody gave the text of the grammar `name`.
pub(crate) fn unknown_grammar(name: &str) -> SwiftletError {
    let message = if name == "common" {
        "There is no grammar 'common'. Built-in terminals are imported without it: \
`%import (INT, WS)`."
            .to_string()
    } else {
        format!(
            "The grammar '{name}' is imported, but it was not given. A grammar from a file finds it \
next to that file. For a grammar from a string, pass its text as well."
        )
    };
    GrammarError::Parse(message).into()
}
