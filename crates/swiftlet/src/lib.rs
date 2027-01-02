//! *Swiftlet* is a high-performance text-parsing library for Rust, inspired by Python's [Lark](https://lark-parser.readthedocs.io/en/stable/index.html).
//!
//! # Example
//! ```
//! use swiftlet::preclude::*;
//!
//!
//! fn calculate(ast: &Ast) -> i32 {
//!     match ast {
//!         Ast::Token(token) => {
//!             token.word().parse::<i32>().unwrap()
//!         }
//!         Ast::Tree(tree, children) => {
//!             match tree.as_str() {
//!                 "start" | "expr" => calculate(&children[0]),
//!                 "add" => calculate(&children[0]) + calculate(&children[2]),
//!                 "sub" => calculate(&children[0]) - calculate(&children[2]),
//!                 _ => {
//!                     panic!("unexpected tree: {}", tree);
//!                 }
//!             }
//!         }
//!         // Only parsers with `maybe_placeholders` return anything else.
//!         _ => unreachable!(),
//!     }
//! }
//!
//! fn main() {
//!     let grammar = r#"
//!         start: expr
//!         expr: expr "+" INT -> add
//!             | expr "-" INT -> sub
//!             | INT
//!         %import (WS, INT)
//!         %ignore WS
//!         "#;
//!
//!     let swiftlet = Swiftlet::from_str(grammar).expect("failed to load grammar");
//!     let parser = swiftlet.parser(ParserConfig::default());
//!     let text = "10 - 2 + 5 - 2";
//!
//!     match parser.parse(text) {
//!         Ok(tree) => {
//!             print!("AST: "); tree.print();
//!             println!("Total: {}", calculate(&tree));
//!         }
//!         Err(e) => println!("Error: {}", e),
//!     }
//! }
//! ```
pub mod actions;
pub mod ast;
mod common;
#[doc(hidden)]
pub mod compiled;
mod engine;
pub mod error;
pub mod grammar;
mod imports;
mod indent;
mod lexer;
#[doc(hidden)]
pub mod load_grammar;
mod lookahead;
mod macros;
mod node_names;
mod parser;
mod parser_frontends;
pub mod preclude;
mod recover;
mod reserved;
mod scanner;
mod span;
mod transform;

pub use crate::ast::Ast;
pub use crate::grammar::Algorithm;
pub use crate::lexer::Token;
pub use crate::span::line_column;

use crate::actions::Actions;
use crate::engine::ParserEngine;
use crate::imports::{Merged, Source, find_file, unknown_grammar};
use crate::lexer::TerminalDef;
use crate::load_grammar::{compile_grammar, parse_grammar};
use crate::parser_frontends::GrammarRuntime;
use error::SwiftletError;
use std::fmt::{Display, Formatter};
use std::path::Path;
use std::sync::{Arc, OnceLock};

/// Controls how the Earley parser handles ambiguous grammars.
#[non_exhaustive]
#[derive(Clone, Debug)]
pub enum Ambiguity {
    /// Resolve - return the first derivation found and discard the rest.
    Resolve,
    /// Explicit - return all derivations nested under an '_ambiguity' tree node.
    Explicit,
}

impl Display for Ambiguity {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        match self {
            Ambiguity::Resolve => write!(f, "resolve"),
            Ambiguity::Explicit => write!(f, "explicit"),
        }
    }
}

/// Configures parser construction and runtime behavior.
#[derive(Debug, Clone)]
pub struct ParserConfig {
    pub(crate) start: String,
    pub(crate) algorithm: Algorithm,
    pub(crate) ambiguity: Ambiguity,
    pub(crate) debug: bool,
    /// About how many bytes one call to [`Parser::parse`] may use, or `None` for no limit.
    ///
    /// A parse that needs more fails with [`MemoryLimit`](error::ParseError::MemoryLimit). Set
    /// this if you do not trust the text or the grammar: with [`Ambiguity::Explicit`], a text of
    /// 40 characters can have billions of trees. This is an estimate of the parser's own data and
    /// of the tree, so leave some room. It does not limit the time that a parse takes.
    pub(crate) max_memory: Option<usize>,
    /// Whether strings written in a rule, such as `"+"`, are part of the tree.
    ///
    /// With `false`, they are left out, as Lark does by default. Named terminals and regexes stay.
    /// So does `"if"` if the grammar defines `IF: "if"`, because both are the same terminal. A
    /// `?rule` counts its children without the strings, so `"(" expr ")"` becomes just the `expr`.
    pub(crate) keep_all_tokens: bool,
    /// Whether a `[...]` that is missing in the text leaves something in the tree: one
    /// [`Ast::Missing`] for each symbol in it that would be there otherwise.
    ///
    /// The children after it then always have the same position. Strings only count if they are part
    /// of the tree. Of `[A | B C]`, the longest alternative counts. `x?` and `x*` leave nothing.
    pub(crate) maybe_placeholders: bool,
}

impl Default for ParserConfig {
    fn default() -> Self {
        Self {
            start: "start".to_string(),
            algorithm: Algorithm::Earley,
            ambiguity: Ambiguity::Resolve,
            debug: false,
            max_memory: None,
            keep_all_tokens: true,
            maybe_placeholders: false,
        }
    }
}

impl ParserConfig {
    /// Returns the default configuration. Change it with the setter methods, for example
    /// `ParserConfig::new().algorithm(Algorithm::CLR).debug(true)`.
    pub fn new() -> Self {
        Self::default()
    }

    /// Sets the rule to start parsing from. The default is `start`.
    pub fn start(mut self, start: impl Into<String>) -> Self {
        self.start = start.into();
        self
    }

    /// Sets the parsing algorithm. The default is [`Algorithm::Earley`].
    pub fn algorithm(mut self, algorithm: Algorithm) -> Self {
        self.algorithm = algorithm;
        self
    }

    /// Sets how the Earley parser handles ambiguity. The default is [`Ambiguity::Resolve`].
    pub fn ambiguity(mut self, ambiguity: Ambiguity) -> Self {
        self.ambiguity = ambiguity;
        self
    }

    /// Turns on printing of each parser step. The default is `false`.
    pub fn debug(mut self, debug: bool) -> Self {
        self.debug = debug;
        self
    }

    /// Limits the memory of one parse, in bytes; pass `None` for no limit (the default).
    /// Accepts a plain number or an `Option`, so `max_memory(64 << 20)` and
    /// `max_memory(None)` both work. See the field documentation for what counts.
    pub fn max_memory(mut self, max_memory: impl Into<Option<usize>>) -> Self {
        self.max_memory = max_memory.into();
        self
    }

    /// Whether strings in rules, such as `"+"`, are kept in the tree. The default is `true`.
    pub fn keep_all_tokens(mut self, keep_all_tokens: bool) -> Self {
        self.keep_all_tokens = keep_all_tokens;
        self
    }

    /// Whether a `[...]` that is missing in the text leaves an [`Ast::Missing`] in the tree for each
    /// symbol in it, as Lark does by default. The default is `false`.
    ///
    /// ```
    /// use swiftlet::preclude::*;
    ///
    /// let grammar = Swiftlet::from_str(
    ///     r#"
    ///     start: NAME [":" TYPE] "=" VALUE
    ///     TYPE: "int" | "str"
    ///     NAME: /[a-z]+/
    ///     VALUE: /[0-9]+/
    ///     "#,
    /// )
    /// .unwrap();
    /// let config = ParserConfig::new()
    ///     .keep_all_tokens(false)
    ///     .maybe_placeholders(true);
    /// let tree = grammar.parser(config).parse("x=5").unwrap();
    /// // Name, type and value, as for "x:int=5".
    /// let children = tree.children().unwrap();
    /// assert_eq!(children.len(), 3);
    /// assert_eq!(children[1], Ast::Missing);
    /// ```
    pub fn maybe_placeholders(mut self, maybe_placeholders: bool) -> Self {
        self.maybe_placeholders = maybe_placeholders;
        self
    }

    /// Returns whether tokens of `terminal` are left out of the tree by `keep_all_tokens`.
    pub(crate) fn drops(&self, terminal: &TerminalDef) -> bool {
        !self.keep_all_tokens && terminal.is_in_rule
    }
}

impl Display for ParserConfig {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "ParserConfig {{ start: {}, algorithm: {}, ambiguity: {}, debug: {}, max_memory: {:?}, keep_all_tokens: {}, maybe_placeholders: {} }}",
            self.start,
            self.algorithm,
            self.ambiguity,
            self.debug,
            self.max_memory,
            self.keep_all_tokens,
            self.maybe_placeholders
        )
    }
}

fn normalize_grammar(grammar: &str) -> String {
    format!(
        r#"{}
        "#,
        grammar.trim_start_matches('\u{feff}').trim()
    )
}

fn read_file(path: &str) -> Result<String, SwiftletError> {
    std::fs::read_to_string(path).map_err(|source| SwiftletError::GrammarFileReadError {
        path: path.to_string(),
        source,
    })
}

/// Reusable loaded grammar that can build multiple parser instances.
pub struct Swiftlet {
    frontend: Arc<GrammarRuntime>,
    /// The syntax tree of a grammar with a `[...]`. Others do not need it.
    with_optional: Option<Merged>,
    /// The same grammar for parsers with `maybe_placeholders`, without and with `keep_all_tokens`.
    with_placeholders: [OnceLock<Arc<GrammarRuntime>>; 2],
}

impl Swiftlet {
    fn load_from_str(grammar: &str) -> Result<Self, SwiftletError> {
        Self::load_with(grammar, &mut |name| Err(unknown_grammar(name)))
    }

    pub(crate) fn load_with(grammar: &str, source: &mut Source) -> Result<Self, SwiftletError> {
        let grammar = normalize_grammar(grammar);
        let merged = parse_grammar(&grammar, source)?;
        let frontend = compile_grammar(&merged, None)?;
        Ok(Self {
            frontend,
            with_optional: merged.tree.contains_tree("maybe").then_some(merged),
            with_placeholders: Default::default(),
        })
    }

    /// Returns the rules for a parser with this configuration.
    ///
    /// Those for `maybe_placeholders` are different, because rules can then share less: what
    /// `(A [B] | C)` and `(A B? | C)` leave in the tree is not the same anymore.
    fn runtime(&self, config: &ParserConfig) -> &Arc<GrammarRuntime> {
        match &self.with_optional {
            Some(merged) if config.maybe_placeholders => {
                let keeps_all = config.keep_all_tokens;
                self.with_placeholders[usize::from(keeps_all)].get_or_init(|| {
                    compile_grammar(merged, Some(keeps_all))
                        .expect("the grammar is valid without placeholders")
                })
            }
            _ => &self.frontend,
        }
    }

    /// Loads and validates a grammar from inline text.
    #[allow(clippy::should_implement_trait)]
    pub fn from_str(grammar: &str) -> Result<Self, SwiftletError> {
        Self::load_from_str(grammar)
    }

    /// Loads a grammar that imports rules or terminals from other grammars, as in
    /// `%import numbers (INT, expr)`. `imports` has the names and the texts of these grammars.
    ///
    /// ```
    /// use swiftlet::preclude::*;
    ///
    /// let numbers = "sum: INT (\"+\" INT)*\n%import INT";
    /// let grammar = "start: \"print\" sum\n%import numbers (sum)";
    /// let swiftlet = Swiftlet::from_str_with_imports(grammar, [("numbers", numbers)]).unwrap();
    /// assert!(swiftlet.parser(ParserConfig::default()).parse("print1+2").is_ok());
    /// ```
    pub fn from_str_with_imports<N: AsRef<str>, G: AsRef<str>>(
        grammar: &str,
        imports: impl IntoIterator<Item = (N, G)>,
    ) -> Result<Self, SwiftletError> {
        let imports: Vec<(N, G)> = imports.into_iter().collect();
        Self::load_with(grammar, &mut |name| {
            let mut imports = imports.iter();
            let found = imports.find(|(other, _)| other.as_ref() == name);
            let (_, text) = found.ok_or_else(|| unknown_grammar(name))?;
            Ok(text.as_ref().to_string())
        })
    }

    /// Loads and validates a grammar from a file path.
    ///
    /// A grammar that it imports from, as in `%import numbers (INT, expr)`, is read from the file
    /// `numbers.g` or `numbers.gmr` in the same folder. The file at `path` can have any name.
    pub fn from_file(path: &str) -> Result<Self, SwiftletError> {
        let folder = Path::new(path).parent().unwrap_or(Path::new(""));
        Self::load_with(&read_file(path)?, &mut |name| {
            read_file(&find_file(folder, name)?.to_string_lossy())
        })
    }

    /// Builds a parser instance for the given configuration.
    ///
    /// Accepts `ParserConfig` by value, by reference clone, or as `Arc<ParserConfig>`
    /// ```ignore
    /// swiftlet.parser(ParserConfig::default())            // by value
    /// swiftlet.parser(Arc::new(ParserConfig::default()))   // existing Arc
    /// ```
    pub fn parser(&self, config: impl Into<Arc<ParserConfig>>) -> Parser {
        let config = config.into();
        let frontend = self.runtime(&config);
        #[cfg(feature = "debug")]
        if config.debug {
            println!("\nBNF Grammar");
            println!("===========");
            let rules = frontend.get_parser().rules.clone();

            for v in rules.values() {
                for rule in v {
                    println!("{}", rule);
                }
            }
        }

        Parser {
            parser_engine: ParserEngine::new(frontend.clone(), config),
        }
    }
}

impl std::str::FromStr for Swiftlet {
    type Err = SwiftletError;

    fn from_str(grammar: &str) -> Result<Self, Self::Err> {
        Self::load_from_str(grammar)
    }
}

/// Parser instance built from a validated Swiftlet grammar plus configuration.
pub struct Parser {
    parser_engine: ParserEngine,
}

impl Parser {
    /// Parses the provided input text and returns the generated AST.
    pub fn parse(&self, text: &str) -> Result<Ast, SwiftletError> {
        self.parser_engine.parse(text)
    }

    /// Parses `text` and goes on after an error, to find all of them. Returns the tree and the
    /// errors in the order of the text, at most `max_errors` of them.
    ///
    /// The grammar lists the tokens that end a part, such as `%recover ";"`. After an error, the
    /// parser skips to the next one. The tree has a node `_error` for each part that is wrong, with
    /// the tokens of this part. Without `%recover`, there is at most one error.
    ///
    /// For a text without errors, this returns the same tree as [`parse`](Self::parse). It fails
    /// only if something else is wrong: the parser uses Earley, the text runs into a conflict of
    /// the grammar, or the parse needs too much memory.
    ///
    /// ```
    /// use swiftlet::preclude::*;
    ///
    /// let grammar = Swiftlet::from_str(
    ///     r#"start: statement+
    ///        statement: NAME "=" NUMBER ";"
    ///        NAME: /[a-z]+/
    ///        NUMBER: /[0-9]+/
    ///        %recover ";"
    ///        %import WS
    ///        %ignore WS"#,
    /// ).unwrap();
    /// let parser = grammar.parser(ParserConfig::default().algorithm(Algorithm::LALR));
    ///
    /// let text = "a = 1; b = ; c = 3; d 4;";
    /// let (tree, errors) = parser.parse_all_errors(text, 100).unwrap();
    /// assert_eq!(errors.len(), 2);
    /// let names: Vec<_> = tree.children().unwrap().iter().filter_map(Ast::tree_name).collect();
    /// assert_eq!(names, ["statement", "_error", "statement", "_error"]);
    /// ```
    pub fn parse_all_errors(
        &self,
        text: &str,
        max_errors: usize,
    ) -> Result<(Ast, Vec<SwiftletError>), SwiftletError> {
        self.parser_engine.parse_all_errors(text, max_errors)
    }

    /// Parses `text` into the value that `actions` builds, without a tree in between.
    ///
    /// The actions run while the text is parsed. For grammars with conflicts, Earley runs them
    /// once it knows how the whole text parses. Only an ambiguous text with
    /// [`Ambiguity::Explicit`] takes a tree first. Set `keep_all_tokens` to `false` to leave out
    /// strings written in rules.
    ///
    /// [`max_memory`](ParserConfig::max_memory) does not count what the values allocate.
    ///
    /// ```
    /// use swiftlet::actions::{Actions, Children, Lexeme};
    /// use swiftlet::error::SwiftletError;
    /// use swiftlet::grammar::Algorithm;
    /// use swiftlet::{ParserConfig, Swiftlet};
    ///
    /// struct Sum;
    ///
    /// impl<'t> Actions<'t> for Sum {
    ///     type Value = i64;
    ///     type Error = SwiftletError;
    ///
    ///     fn token(&mut self, _: &str, token: Lexeme<'t>) -> Result<i64, SwiftletError> {
    ///         Ok(token.text().parse().unwrap_or(i64::MAX))
    ///     }
    ///
    ///     fn rule(&mut self, _: &str, children: Children<i64>) -> Result<i64, SwiftletError> {
    ///         Ok(children.sum())
    ///     }
    /// }
    ///
    /// let grammar = Swiftlet::from_str("start: INT (\"+\" INT)*\n%import INT").unwrap();
    /// let config = ParserConfig::new().algorithm(Algorithm::LALR).keep_all_tokens(false);
    /// let parser = grammar.parser(config);
    /// assert_eq!(parser.parse_with("1+2+39", &mut Sum).unwrap(), 42);
    /// ```
    pub fn parse_with<'t, A: Actions<'t>>(
        &self,
        text: &'t str,
        actions: &mut A,
    ) -> Result<A::Value, A::Error> {
        self.parser_engine.parse_with(text, actions)
    }

    /// Returns the names that the nodes of a tree can have, sorted.
    ///
    /// These are also the names that [`Actions::rule`] can be called with. Rules that never get a
    /// node are left out, such as a `?rule` that always has a single child. So is `_error`, which
    /// only [`parse_all_errors`](Self::parse_all_errors) uses.
    ///
    /// ```
    /// use swiftlet::{ParserConfig, Swiftlet};
    ///
    /// let grammar = Swiftlet::from_str(
    ///     "start: sum\n?sum: sum \"+\" INT -> add | INT\n%import INT",
    /// ).unwrap();
    /// let parser = grammar.parser(ParserConfig::default());
    /// assert_eq!(parser.node_names(), ["add", "start"]);
    /// ```
    pub fn node_names(&self) -> Vec<String> {
        self.parser_engine.node_names()
    }

    /// Reports problems with the grammar that parsing only shows if the text runs into them.
    ///
    /// Returns [`RuleNotFound`](error::ParseError::RuleNotFound) if the start rule does not
    /// exist, and [`Conflict`](error::ParseError::Conflict) if the grammar has a conflict that
    /// CLR or LALR cannot settle. A parser with a conflict still parses every text that avoids it.
    pub fn check(&self) -> Result<(), SwiftletError> {
        self.parser_engine.check()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ambiguity_display_works_for_both_variants() {
        assert_eq!(format!("{}", Ambiguity::Resolve), "resolve");
        assert_eq!(format!("{}", Ambiguity::Explicit), "explicit");
    }

    #[test]
    fn parser_config_display_contains_all_fields() {
        let config = ParserConfig::default();
        let s = format!("{}", config);
        assert!(s.contains("start"));
        assert!(s.contains("Earley"));
        assert!(s.contains("resolve"));
        assert!(s.contains("false"));
    }

    #[test]
    fn parser_config_debug_is_derivable() {
        let config = ParserConfig::default();
        let debug_str = format!("{:?}", config);
        assert!(debug_str.contains("ParserConfig"));
    }

    #[test]
    fn from_file_returns_error_for_missing_path() {
        let path = std::env::temp_dir()
            .join("swiftlet_nonexistent_test_grammar.lark")
            .to_string_lossy()
            .into_owned();
        let err = match Swiftlet::from_file(&path) {
            Ok(_) => panic!("expected error for missing file"),
            Err(e) => e,
        };
        assert!(matches!(
            err,
            error::SwiftletError::GrammarFileReadError { .. }
        ));
    }

    #[test]
    fn from_file_loads_valid_grammar_file() {
        use std::io::Write;
        let grammar = "start: WORD\nWORD: /\\w+/\n";
        let path = std::env::temp_dir().join("swiftlet_test_grammar_valid.lark");
        let mut f = std::fs::File::create(&path).unwrap();
        f.write_all(grammar.as_bytes()).unwrap();

        let swiftlet =
            Swiftlet::from_file(path.to_str().unwrap()).expect("valid grammar file should load");
        let result = swiftlet.parser(ParserConfig::default()).parse("hello");
        assert!(result.is_ok());
        std::fs::remove_file(path).ok();
    }
}
