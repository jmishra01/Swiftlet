use crate::Ambiguity;
use crate::grammar::Algorithm;
use crate::lexer::TerminalDef;

/// The options of a parser. Users set them on [`ParserBuilder`](crate::ParserBuilder); only the
/// code that `grammar!` generates names this type, through [`compiled`](crate::compiled).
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
        }
    }
}

impl ParserConfig {
    /// Returns the default configuration.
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

    /// Returns whether tokens of `terminal` are left out of the tree by `keep_all_tokens`.
    pub(crate) fn drops(&self, terminal: &TerminalDef) -> bool {
        !self.keep_all_tokens && terminal.is_in_rule
    }
}
