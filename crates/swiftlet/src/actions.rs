//! Parsing without a tree: user code turns tokens and rules directly into its own values.

use crate::ast::{Ast, NodeName, drop_all};
use crate::error::{ParseError, SwiftletError};
use crate::span::Span;
use std::iter::FusedIterator;
use std::ops::Range;
use std::vec::Drain;

/// The text of a token and where it is.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Lexeme<'t> {
    text: &'t str,
    start: usize,
    line: usize,
}

impl<'t> Lexeme<'t> {
    pub(crate) fn new(text: &'t str, start: usize, end: usize, line: usize) -> Self {
        Self {
            text: &text[start..end],
            start,
            line,
        }
    }

    /// Returns the text of the token, which borrows from the parsed text.
    pub fn text(&self) -> &'t str {
        self.text
    }

    /// Returns the byte offset where the token starts.
    pub fn start(&self) -> usize {
        self.start
    }

    /// Returns the byte offset where the token ends.
    pub fn end(&self) -> usize {
        self.start + self.text.len()
    }

    /// Returns the zero-based line where the token starts.
    pub fn line(&self) -> usize {
        self.line
    }
}

/// Builds values while [`Parser::parse_with`](crate::Parser::parse_with) parses.
///
/// The methods are called for the nodes that the tree of [`Parser::parse`](crate::Parser::parse)
/// would have, children first and from left to right. Only a string that stays in the tree because of
/// a `!rule` may come later: then `token` is called right before the rule that the string is in.
///
/// If a text can be split into tokens in several ways, the parser may give up on a way after it
/// has called some methods, and start again. Their values are dropped, but not what they changed
/// in `self`. So keep results in the values, and use `self` only for things like caches.
pub trait Actions<'t> {
    /// What a token or a rule is turned into.
    type Value;
    /// What the actions fail with. An error stops the parse.
    type Error: From<SwiftletError>;

    /// Turns a token into a value.
    fn token(&mut self, terminal: &str, token: Lexeme<'t>) -> Result<Self::Value, Self::Error>;

    /// Turns a rule into a value. `rule` is the name that its tree node would have.
    fn rule(
        &mut self,
        rule: &str,
        children: Children<'_, Self::Value>,
    ) -> Result<Self::Value, Self::Error>;

    /// Returns the value for a symbol of a `[...]` that the text left out, such as `None`. Only
    /// parsers with [`maybe_placeholders`](crate::ParserConfig::maybe_placeholders) need it.
    ///
    /// Unless it is overridden, it fails with [`ParseError::NoValueForMissing`].
    fn missing(&mut self) -> Result<Self::Value, Self::Error> {
        Err(SwiftletError::from(ParseError::NoValueForMissing).into())
    }

    /// Like `rule`, but also gets the number of the rule, which is faster to compare. Only code
    /// that `grammar!` generates knows these numbers.
    #[doc(hidden)]
    #[inline]
    fn numbered_rule(
        &mut self,
        _number: usize,
        rule: &str,
        children: Children<'_, Self::Value>,
    ) -> Result<Self::Value, Self::Error> {
        self.rule(rule, children)
    }
}

/// The values of the children of a rule, from left to right.
pub struct Children<'a, V> {
    values: Drain<'a, Tagged<V>>,
    span: Span,
}

impl<'a, V> Children<'a, V> {
    pub(crate) fn new(values: Drain<'a, Tagged<V>>, span: Span) -> Self {
        Self { values, span }
    }

    /// Returns the bytes of the text that the rule matched, or `None` if it matched no token. See
    /// [`Ast::span`].
    pub fn span(&self) -> Option<Range<usize>> {
        self.span.range()
    }
}

impl<V> Iterator for Children<'_, V> {
    type Item = V;

    #[inline]
    fn next(&mut self) -> Option<V> {
        self.values.next().map(|child| child.value)
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        self.values.size_hint()
    }
}

impl<V> DoubleEndedIterator for Children<'_, V> {
    #[inline]
    fn next_back(&mut self) -> Option<V> {
        self.values.next_back().map(|child| child.value)
    }
}

impl<V> ExactSizeIterator for Children<'_, V> {}
impl<V> FusedIterator for Children<'_, V> {}

/// A value, and the number of the rule that it comes from.
pub(crate) struct Tagged<V> {
    pub(crate) value: V,
    /// `None` for a token.
    pub(crate) rule: Option<u32>,
}

/// Tells an error of the parser, which may try other tokens, from one of the user's actions.
pub(crate) enum BuildError<E> {
    Parser(SwiftletError),
    Action(E),
}

impl<E> From<SwiftletError> for BuildError<E> {
    fn from(error: SwiftletError) -> Self {
        Self::Parser(error)
    }
}

impl<E: From<SwiftletError>> BuildError<E> {
    pub(crate) fn into_error(self) -> E {
        match self {
            Self::Parser(error) => error.into(),
            Self::Action(error) => error,
        }
    }
}

/// Runs `actions` on a finished tree of `text`, without recursion.
pub(crate) fn run_on_tree<'t, A: Actions<'t>>(
    ast: Ast,
    text: &'t str,
    actions: &mut A,
) -> Result<A::Value, A::Error> {
    enum Task<'a> {
        Visit(&'a Ast),
        /// Build a rule from the values since this index.
        Build(&'a NodeName, usize),
    }

    let mut run = || {
        let mut tasks = vec![Task::Visit(&ast)];
        let mut values: Vec<Tagged<A::Value>> = Vec::new();
        while let Some(task) = tasks.pop() {
            let value = match task {
                Task::Visit(Ast::Token(token)) => {
                    let lexeme = Lexeme::new(text, token.start(), token.end(), token.line());
                    actions.token(token.terminal(), lexeme)?
                }
                Task::Visit(Ast::Tree(name, children)) => {
                    // The values of earlier siblings are all there by now.
                    tasks.push(Task::Build(name, values.len()));
                    tasks.extend(children.iter().rev().map(Task::Visit));
                    continue;
                }
                Task::Visit(Ast::Missing) => actions.missing()?,
                Task::Build(name, first) => {
                    actions.rule(name, Children::new(values.drain(first..), name.span))?
                }
            };
            values.push(Tagged { value, rule: None });
        }
        match values.pop() {
            Some(root) => Ok(root.value),
            None => Err(SwiftletError::from(ParseError::Transition("start".to_string())).into()),
        }
    };
    let result = run();
    drop_all(vec![ast]);
    result
}
