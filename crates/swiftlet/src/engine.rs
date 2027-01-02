use crate::ParserConfig;
use crate::actions::{Actions, BuildError};
use crate::ast::{ALIAS_SEPARATOR, Ast};
use crate::error::{ParseError, SwiftletError};
use crate::grammar::Algorithm;
use crate::lexer::{Symbol, Tokenizer};
use crate::node_names::node_names;
use crate::parser::lr::{ActionBuilder, LrParser};
use crate::parser::{
    ParserBackend,
    clr::ClrParser,
    earley::{EarleyParser, Prepared},
    lalr::LalrParser,
};
use crate::parser_frontends::GrammarRuntime;
use crate::transform::grammar_error;
use std::sync::Arc;

/// The parser for each algorithm.
enum Backend {
    Earley(Box<EarleyParser>),
    Clr(ClrParser),
    Lalr(LalrParser),
}

impl Backend {
    fn as_parser(&self) -> &dyn ParserBackend {
        match self {
            Self::Earley(parser) => parser.as_ref(),
            Self::Clr(parser) => parser,
            Self::Lalr(parser) => parser,
        }
    }
}

/// Builds and executes the concrete parser selected by [`ParserConfig`].
pub struct ParserEngine {
    frontend: Arc<GrammarRuntime>,
    /// `None` when the configured start rule does not exist.
    parser: Option<Backend>,
    config: Arc<ParserConfig>,
    /// Whether some alias rules carry a suffix that must not show up in the tree.
    has_alias_suffixes: bool,
}

impl ParserEngine {
    /// Creates a parser engine backed by the parser selected in `parser_conf`.
    pub(crate) fn new(
        parser_frontend: Arc<GrammarRuntime>,
        parser_conf: Arc<ParserConfig>,
    ) -> Self {
        let frontend = parser_frontend.clone();
        let config = parser_conf.clone();
        let has_start = frontend
            .get_parser()
            .contains_rule(&Arc::new(Symbol::NonTerminal(config.start.as_str().into())));
        let parser = has_start.then(|| match parser_conf.algorithm {
            Algorithm::Earley => {
                Backend::Earley(Box::new(EarleyParser::new(parser_frontend, parser_conf)))
            }
            Algorithm::CLR => Backend::Clr(ClrParser::new(parser_frontend, parser_conf)),
            Algorithm::LALR => Backend::Lalr(LalrParser::new(parser_frontend, parser_conf)),
        });
        let has_alias_suffixes = Self::has_alias_suffixes(&frontend);
        Self {
            frontend,
            parser,
            config,
            has_alias_suffixes,
        }
    }

    /// Creates a parser engine from finished tables.
    pub(crate) fn from_tables(
        frontend: Arc<GrammarRuntime>,
        config: Arc<ParserConfig>,
        tables: LrParser,
    ) -> Self {
        let parser = match config.algorithm {
            Algorithm::CLR => Backend::Clr(ClrParser::from_tables(tables)),
            _ => Backend::Lalr(LalrParser::from_tables(tables)),
        };
        Self {
            has_alias_suffixes: Self::has_alias_suffixes(&frontend),
            frontend,
            parser: Some(parser),
            config,
        }
    }

    /// Creates an engine for Earley with what is known about its tables.
    pub(crate) fn from_prepared(
        frontend: Arc<GrammarRuntime>,
        config: Arc<ParserConfig>,
        prepared: Prepared,
    ) -> Self {
        let parser = EarleyParser::with_prepared(frontend.clone(), config.clone(), prepared);
        Self {
            has_alias_suffixes: Self::has_alias_suffixes(&frontend),
            frontend,
            parser: Some(Backend::Earley(Box::new(parser))),
            config,
        }
    }

    fn has_alias_suffixes(frontend: &GrammarRuntime) -> bool {
        frontend
            .get_parser()
            .rules
            .keys()
            .any(|name| name.as_str().contains(ALIAS_SEPARATOR))
    }

    pub(crate) fn frontend(&self) -> &GrammarRuntime {
        &self.frontend
    }

    pub(crate) fn config(&self) -> &ParserConfig {
        &self.config
    }

    /// Returns the tables of a CLR or LALR parser.
    pub(crate) fn tables(&self) -> Option<&LrParser> {
        match self.parser.as_ref()? {
            Backend::Earley(_) => None,
            Backend::Clr(parser) => Some(parser.tables()),
            Backend::Lalr(parser) => Some(parser.tables()),
        }
    }

    /// Returns the parser if it is one for Earley.
    pub(crate) fn earley(&self) -> Option<&EarleyParser> {
        match self.parser.as_ref()? {
            Backend::Earley(parser) => Some(parser),
            Backend::Clr(_) | Backend::Lalr(_) => None,
        }
    }

    /// Reports a missing start rule, or a grammar that does not suit the algorithm.
    pub(crate) fn check(&self) -> Result<(), SwiftletError> {
        match &self.parser {
            Some(parser) => {
                self.check_indent()?;
                parser.as_parser().check()
            }
            None => Err(ParseError::RuleNotFound(self.config.start.clone()).into()),
        }
    }

    /// Returns an error if the grammar uses `%indent`, which only the tables support, with Earley.
    fn check_indent(&self) -> Result<(), SwiftletError> {
        if self.frontend.get_parser().indent().is_some() && self.earley().is_some() {
            return grammar_error(
                "`%indent` needs the algorithm CLR or LALR, but this parser uses Earley.",
            );
        }
        Ok(())
    }

    /// Returns the names that the nodes of a tree can have, sorted.
    pub(crate) fn node_names(&self) -> Vec<String> {
        node_names(&self.frontend, &self.config)
            .into_iter()
            .collect()
    }

    /// Tokenizes input text using the parser frontend's cached ignore symbols.
    pub(crate) fn tokenize(&self, text: &str) -> Tokenizer {
        self.frontend.tokenizer(text)
    }

    /// Parses input text into an AST by tokenizing then invoking the selected parser.
    ///
    /// Returns [`ParseError::RuleNotFound`] when the grammar has no rule named like the
    /// configured start rule.
    pub fn parse(&self, text: &str) -> Result<Ast, SwiftletError> {
        let Some(parser) = &self.parser else {
            return Err(ParseError::RuleNotFound(self.config.start.clone()).into());
        };
        self.check_indent()?;
        let mut tokens = self.tokenize(text);
        let mut ast = parser.as_parser().parse(&mut tokens)?;
        if self.has_alias_suffixes {
            ast.strip_alias_suffixes();
        }
        Ok(ast)
    }

    /// Parses a text, and goes on after errors. Returns them with the tree.
    pub(crate) fn parse_all_errors(
        &self,
        text: &str,
        max_errors: usize,
    ) -> Result<(Ast, Vec<SwiftletError>), SwiftletError> {
        if self.parser.is_none() {
            return Err(ParseError::RuleNotFound(self.config.start.clone()).into());
        }
        let Some(tables) = self.tables() else {
            return grammar_error(
                "Finding all syntax errors needs the algorithm CLR or LALR, but this parser uses \
Earley.",
            );
        };
        let (mut ast, errors) = tables.parse_all_errors(&mut self.tokenize(text), max_errors)?;
        if self.has_alias_suffixes {
            ast.strip_alias_suffixes();
        }
        Ok((ast, errors))
    }

    /// Parses input text into the value that `actions` builds.
    pub(crate) fn parse_with<'t, A: Actions<'t>>(
        &self,
        text: &'t str,
        actions: &mut A,
    ) -> Result<A::Value, A::Error> {
        let Some(parser) = &self.parser else {
            return Err(
                SwiftletError::from(ParseError::RuleNotFound(self.config.start.clone())).into(),
            );
        };
        let tables = match parser {
            Backend::Clr(parser) => parser.tables(),
            Backend::Lalr(parser) => parser.tables(),
            Backend::Earley(parser) => {
                self.check_indent()?;
                return parser.parse_with(text, actions);
            }
        };
        let mut tokens = self.tokenize(text);
        tables
            .parse_with(&mut tokens, &mut ActionBuilder { text, actions })
            .map(|root| root.value)
            .map_err(BuildError::into_error)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::LexerError;
    use crate::load_grammar::load_grammar;
    use std::sync::Arc;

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

    fn grammar_text() -> &'static str {
        r#"
        start: expr
        expr: INT
        %import (WS, INT)
        %ignore WS
        "#
    }

    #[test]
    fn builder_parse_with_clr() {
        let parser_opt = Arc::new(ParserConfig::default().algorithm(Algorithm::CLR));
        let parser_frontend = test_frontend(grammar_text(), parser_opt.clone());
        let builder = ParserEngine::new(parser_frontend, parser_opt);

        assert!(builder.parse("42").is_ok());
    }

    #[test]
    fn builder_parse_returns_tokenization_error() {
        let parser_opt = Arc::new(ParserConfig::default());
        let parser_frontend = test_frontend(grammar_text(), parser_opt.clone());
        let builder = ParserEngine::new(parser_frontend, parser_opt);

        let err = builder.parse("abc").expect_err("tokenization should fail");
        assert!(matches!(
            err,
            SwiftletError::Lexer(LexerError::Tokenization { .. })
        ));
    }
}
