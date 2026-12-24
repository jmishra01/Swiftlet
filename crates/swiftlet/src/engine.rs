use crate::ParserConfig;
use crate::ast::{ALIAS_SEPARATOR, Ast};
use crate::error::{ParseError, SwiftletError};
use crate::grammar::Algorithm;
use crate::lexer::{Symbol, Tokenizer};
use crate::parser::{ParserBackend, clr::ClrParser, earley::EarleyParser, lalr::LalrParser};
use crate::parser_frontends::GrammarRuntime;
use std::sync::Arc;

/// Builds and executes the concrete parser selected by [`ParserConfig`].
pub struct ParserEngine {
    frontend: Arc<GrammarRuntime>,
    /// `None` when the configured start rule does not exist.
    parser: Option<Box<dyn ParserBackend + Send + Sync>>,
    start: String,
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
        let start = parser_conf.start.clone();
        let has_start = frontend
            .get_parser()
            .contains_rule(&Arc::new(Symbol::NonTerminal(start.as_str().into())));
        let parser = has_start.then(|| -> Box<dyn ParserBackend + Send + Sync> {
            match parser_conf.algorithm {
                Algorithm::Earley => Box::new(EarleyParser::new(parser_frontend, parser_conf)),
                Algorithm::CLR => Box::new(ClrParser::new(parser_frontend, parser_conf)),
                Algorithm::LALR => Box::new(LalrParser::new(parser_frontend, parser_conf)),
            }
        });
        let has_alias_suffixes = frontend
            .get_parser()
            .rules
            .keys()
            .any(|name| name.as_str().contains(ALIAS_SEPARATOR));
        Self {
            frontend,
            parser,
            start,
            has_alias_suffixes,
        }
    }

    /// Reports a missing start rule, or a grammar that does not suit the algorithm.
    pub(crate) fn check(&self) -> Result<(), SwiftletError> {
        match &self.parser {
            Some(parser) => parser.check(),
            None => Err(ParseError::RuleNotFound(self.start.clone()).into()),
        }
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
            return Err(ParseError::RuleNotFound(self.start.clone()).into());
        };
        let mut tokens = self.tokenize(text);
        let mut ast = parser.parse(&mut tokens)?;
        if self.has_alias_suffixes {
            ast.strip_alias_suffixes();
        }
        Ok(ast)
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
        let parser_opt = Arc::new(ParserConfig {
            algorithm: Algorithm::CLR,
            ..ParserConfig::default()
        });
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
