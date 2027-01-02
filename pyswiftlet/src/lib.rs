use pyo3::create_exception;
use pyo3::exceptions::{PyIndexError, PyRuntimeError, PyTypeError, PyUserWarning, PyValueError};
use pyo3::prelude::*;
use pyo3::sync::PyOnceLock;
use pyo3::types::{PyDict, PyFloat, PyInt, PyList, PyMapping, PyString, PyTuple, PyType};
use rustc_hash::FxHashMap;
use std::collections::{HashMap, VecDeque};
use std::ffi::CString;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::ops::Range;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Arc, OnceLock};
use swiftlet::{
    Ambiguity as RustAmbiguity, Parser as RustParser, ParserConfig, Swiftlet as RustSwiftlet,
    Token as RustToken,
    ast::{Ast, NodeName},
    error::{GrammarError, LexerError, ParseError as RustParseError, SwiftletError},
    grammar::Algorithm as RustAlgorithm,
};

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

fn parse_algorithm(value: &str) -> PyResult<RustAlgorithm> {
    match value.to_ascii_lowercase().as_str() {
        "earley" => Ok(RustAlgorithm::Earley),
        "clr" => Ok(RustAlgorithm::CLR),
        "lalr" => Ok(RustAlgorithm::LALR),
        _ => Err(PyValueError::new_err(format!(
            "invalid algorithm '{value}', expected 'earley', 'clr' or 'lalr'"
        ))),
    }
}

fn parse_ambiguity(value: &str) -> PyResult<RustAmbiguity> {
    match value.to_ascii_lowercase().as_str() {
        "resolve" => Ok(RustAmbiguity::Resolve),
        "explicit" => Ok(RustAmbiguity::Explicit),
        _ => Err(PyValueError::new_err(format!(
            "invalid ambiguity '{value}', expected 'resolve' or 'explicit'"
        ))),
    }
}

fn panic_payload_to_string(payload: Box<dyn std::any::Any + Send>) -> String {
    if let Some(s) = payload.downcast_ref::<String>() {
        return s.clone();
    }
    if let Some(s) = payload.downcast_ref::<&str>() {
        return (*s).to_string();
    }
    "swiftlet panicked".to_string()
}

fn build_parser_config(
    start: &str,
    algorithm: &str,
    ambiguity: &str,
    debug: bool,
    max_memory: Option<usize>,
    keep_all_tokens: bool,
    maybe_placeholders: bool,
) -> PyResult<Arc<ParserConfig>> {
    Ok(Arc::new(
        ParserConfig::default()
            .start(start.to_string())
            .algorithm(parse_algorithm(algorithm)?)
            .ambiguity(parse_ambiguity(ambiguity)?)
            .debug(debug)
            .max_memory(max_memory)
            .keep_all_tokens(keep_all_tokens)
            .maybe_placeholders(maybe_placeholders),
    ))
}

create_exception!(
    swiftlet,
    ParseError,
    PyValueError,
    "A text that does not match the grammar.\n\n\
     ``line`` and ``column`` start at 1. ``position`` is the offset in characters and starts at 0, \
     like ``Token.get_start()``.\n\
     ``unexpected`` is the word or character that does not fit, or ``None`` at the end of the text\n\
     or if a line goes back to an indentation that does not exist.\n\
     ``expected`` lists what could have come next, and is empty if the text should have ended.\n\
     ``hint`` is a suggestion for a fix, or ``None``."
);

/// Turns an error of a parse into a Python exception. Only an error in the text has a place.
fn to_py_err(py: Python<'_>, error: &SwiftletError, text: &str) -> PyErr {
    let (SwiftletError::Parse(RustParseError::FailedToParse {
        location,
        line,
        column,
        ..
    })
    | SwiftletError::Parse(RustParseError::Unindent {
        location,
        line,
        column,
        ..
    })
    | SwiftletError::Lexer(LexerError::Tokenization {
        location,
        line,
        column,
        ..
    })) = error
    else {
        return PyValueError::new_err(error.to_string());
    };
    let position = text[..*location].chars().count();
    let mut expected = error.expected_names().to_vec();
    expected.sort_unstable();
    expected.dedup();
    // Rust counts the position in bytes.
    let message = error.to_string().replacen(
        &format!("at position {location} "),
        &format!("at position {position} "),
        1,
    );

    let exception = ParseError::new_err(message);
    let value = exception.value(py);
    let attributes = || {
        value.setattr("position", position)?;
        value.setattr("line", line)?;
        value.setattr("column", column)?;
        value.setattr("unexpected", error.unexpected())?;
        value.setattr("expected", expected)?;
        value.setattr("hint", error.hint())
    };
    match attributes() {
        Ok(()) => exception,
        Err(error) => error,
    }
}

/// Python reads `\"` in an ordinary string as `"`, so a grammar written there can lose the
/// backslashes of its strings. A syntax error on such a line says how to keep them.
fn hint_raw_string(error: SwiftletError) -> SwiftletError {
    match error {
        SwiftletError::Grammar(GrammarError::Parse(message))
            if message
                .lines()
                .nth(1)
                .is_some_and(|line| line.contains(r#"""""#)) =>
        {
            GrammarError::Parse(format!(
                "{message}\nHint: Python removes the backslash from \\\" in an ordinary string. \
                 Write the grammar as a raw string: r\"\"\"...\"\"\""
            ))
            .into()
        }
        error => error,
    }
}

/// Builds a parser and checks its grammar. A conflict is only a warning, because the parser
/// still works for every text that avoids it.
#[allow(clippy::too_many_arguments)]
fn build_parser(
    py: Python<'_>,
    make: impl FnOnce(Arc<ParserConfig>) -> Result<RustParser, SwiftletError> + std::panic::UnwindSafe,
    start: &str,
    algorithm: &str,
    ambiguity: &str,
    debug: bool,
    max_memory: Option<usize>,
    keep_all_tokens: bool,
    maybe_placeholders: bool,
) -> PyResult<RustParser> {
    let config = build_parser_config(
        start,
        algorithm,
        ambiguity,
        debug,
        max_memory,
        keep_all_tokens,
        maybe_placeholders,
    )?;
    let parser = catch_unwind(|| make(config))
        .map_err(|p| PyRuntimeError::new_err(panic_payload_to_string(p)))?
        .map_err(|e| PyValueError::new_err(e.to_string()))?;
    match parser.check() {
        Ok(()) => {}
        Err(SwiftletError::Parse(RustParseError::Conflict {
            description, hint, ..
        })) => {
            let algorithm = algorithm.to_ascii_uppercase();
            let message = format!(
                "{algorithm} conflict: {description}. Text that runs into it will not parse.\n\
                 Hint: {hint}"
            );
            let message = CString::new(message.replace('\0', " "))?;
            PyErr::warn(py, &py.get_type::<PyUserWarning>(), &message, 1)?;
        }
        Err(error) => return Err(PyValueError::new_err(error.to_string())),
    }
    Ok(parser)
}

// ---------------------------------------------------------------------------
// Source
// ---------------------------------------------------------------------------

/// A parsed text, which its tokens and trees keep alive.
struct Source {
    text: String,
    /// The offset of each line in characters. Most programs never ask for a column.
    lines: OnceLock<Vec<usize>>,
}

impl Source {
    fn new(text: &str) -> Self {
        Self {
            text: text.to_string(),
            lines: OnceLock::new(),
        }
    }

    /// Returns the line and the column of an offset in characters, both counted from 0.
    fn line_column(&self, offset: usize) -> (usize, usize) {
        let lines = self.lines.get_or_init(|| {
            let breaks = self.text.chars().enumerate().filter(|(_, ch)| *ch == '\n');
            std::iter::once(0)
                .chain(breaks.map(|(at, _)| at + 1))
                .collect()
        });
        let line = lines.partition_point(|start| *start <= offset) - 1;
        (line, offset - lines[line])
    }
}

// ---------------------------------------------------------------------------
// Token
// ---------------------------------------------------------------------------

/// The text of a token.
enum Word {
    /// These bytes of the parsed text.
    Parsed(Arc<Source>, Range<usize>),
    Owned(String),
}

impl Word {
    fn as_str(&self) -> &str {
        match self {
            Word::Parsed(source, range) => &source.text[range.clone()],
            Word::Owned(word) => word,
        }
    }
}

/// A matched terminal token with its source span.
///
/// Attributes:
///     word (str):      Matched text.
///     start (int):     Start offset in the source, in characters.
///     end (int):       End offset in the source, in characters.
///     line (int):      Zero-based source line.
///     terminal (str):  Terminal name from the grammar.
#[pyclass(frozen, module = "swiftlet._core", skip_from_py_object)]
pub struct Token {
    word: Word,
    start: usize,
    end: usize,
    line: usize,
    /// Shared by all tokens of a parse that have the same terminal.
    terminal: Py<PyString>,
}

#[pymethods]
impl Token {
    #[new]
    #[pyo3(signature = (word, start, end, line, terminal))]
    fn new(
        py: Python<'_>,
        word: String,
        start: usize,
        end: usize,
        line: usize,
        terminal: String,
    ) -> Self {
        Self {
            word: Word::Owned(word),
            start,
            end,
            line,
            terminal: PyString::new(py, &terminal).unbind(),
        }
    }

    fn get_word(&self) -> &str {
        self.word.as_str()
    }

    fn get_terminal(&self, py: Python<'_>) -> Py<PyString> {
        self.terminal.clone_ref(py)
    }

    fn get_start(&self) -> usize {
        self.start
    }

    fn get_end(&self) -> usize {
        self.end
    }

    fn get_line(&self) -> usize {
        self.line
    }

    /// Returns the column in characters, counted from 0 like the line.
    ///
    /// Raises a `RuntimeError` if no parser created the token, since it does not know its text.
    fn get_column(&self) -> PyResult<usize> {
        match &self.word {
            Word::Parsed(source, _) => Ok(source.line_column(self.start).1),
            Word::Owned(_) => Err(PyRuntimeError::new_err(
                "only tokens from a parser have a column",
            )),
        }
    }

    fn __len__(&self) -> usize {
        self.word.as_str().chars().count()
    }

    fn __eq__(&self, py: Python<'_>, other: &Self) -> PyResult<bool> {
        Ok(self.start == other.start
            && self.end == other.end
            && self.line == other.line
            && self.word.as_str() == other.word.as_str()
            && self.terminal.to_str(py)? == other.terminal.to_str(py)?)
    }

    fn __hash__(&self, py: Python<'_>) -> PyResult<u64> {
        let mut hasher = DefaultHasher::new();
        self.word.as_str().hash(&mut hasher);
        self.start.hash(&mut hasher);
        self.end.hash(&mut hasher);
        self.line.hash(&mut hasher);
        self.terminal.to_str(py)?.hash(&mut hasher);
        Ok(hasher.finish())
    }

    fn __str__(&self, py: Python<'_>) -> PyResult<String> {
        let (word, terminal) = (self.word.as_str(), self.terminal.to_str(py)?);
        Ok(if terminal.starts_with("__") {
            word.to_string()
        } else {
            format!("Token({terminal}, \"{word}\")")
        })
    }

    fn __repr__(&self, py: Python<'_>) -> PyResult<String> {
        let (word, terminal) = (self.word.as_str(), self.terminal.to_str(py)?);
        Ok(if terminal.starts_with("__") {
            word.to_string()
        } else {
            format!(
                "Token(Type: {terminal}, Word: \"{word}\", Start: {}, End: {}, Line: {})",
                self.start, self.end, self.line
            )
        })
    }
}

// ---------------------------------------------------------------------------
// Tree
// ---------------------------------------------------------------------------

/// A parse-tree node produced by a grammar rule.
///
/// Attributes:
///     name (str):      Grammar rule name.
///     children (list): Child ``Tree`` / ``Token`` nodes.
#[pyclass(module = "swiftlet._core")]
pub struct Tree {
    /// Shared by all trees of a parse that have the same name.
    name: Py<PyString>,
    children: Vec<Py<PyAny>>,
    /// Where a parser found it. `None` for other trees, which go by the tokens in them.
    place: Option<Place>,
}

/// What the rule of a tree matched.
#[derive(Clone)]
struct Place {
    source: Arc<Source>,
    /// In characters, or `None` if the rule matched no token.
    range: Option<(usize, usize)>,
}

#[pymethods]
impl Tree {
    #[new]
    #[pyo3(signature = (name, children))]
    pub fn new(py: Python<'_>, name: String, children: Vec<Py<PyAny>>) -> Self {
        Self {
            name: PyString::new(py, &name).unbind(),
            children,
            place: None,
        }
    }

    fn get_children(&self) -> &Vec<Py<PyAny>> {
        &self.children
    }

    fn set_children(&mut self, children: Vec<Py<PyAny>>) {
        self.children = children;
    }

    fn get_name(&self, py: Python<'_>) -> Py<PyString> {
        self.name.clone_ref(py)
    }

    /// Returns `True` if this node is suppressed (``_name`` but not ``__name``).
    fn is_suppressed(&self, py: Python<'_>) -> PyResult<bool> {
        let name = self.name.to_str(py)?;
        Ok(name.starts_with('_') && !name.starts_with("__"))
    }

    /// Returns `True` if this is a raw/anonymous terminal (``__name`` prefix).
    fn is_anonymous(&self, py: Python<'_>) -> PyResult<bool> {
        Ok(self.name.to_str(py)?.starts_with("__"))
    }

    /// Returns `True` if any descendant tree node has the given name.
    fn contains_tree(slf: PyRef<'_, Self>, tree_name: &str) -> PyResult<bool> {
        let py = slf.py();
        Self::descend(slf, |tree| match tree.is_named(py, tree_name) {
            Ok(false) => None,
            found => Some(found),
        })
        .unwrap_or(Ok(false))
    }

    /// Returns the first descendant tree with the given name (depth-first).
    fn find_tree(slf: PyRef<'_, Self>, tree_name: &str) -> PyResult<Option<Py<PyAny>>> {
        let py = slf.py();
        Self::descend(slf, |tree| match tree.is_named(py, tree_name) {
            Ok(false) => None,
            Ok(true) => Some(tree.copy(py)),
            Err(error) => Some(Err(error)),
        })
        .transpose()
    }

    /// Returns all descendant trees with the given name (depth-first).
    fn find_all_trees(slf: PyRef<'_, Self>, tree_name: &str) -> PyResult<Vec<Py<PyAny>>> {
        let py = slf.py();
        let mut results = Vec::new();
        Self::descend(slf, |tree| {
            match tree.is_named(py, tree_name) {
                Ok(false) => {}
                Ok(true) => results.push(tree.copy(py)),
                Err(error) => results.push(Err(error)),
            }
            None::<()>
        });
        results.into_iter().collect()
    }

    /// Returns the last child node, or `None` if the tree is empty.
    fn last_child(&self, py: Python<'_>) -> Option<Py<PyAny>> {
        self.children.last().map(|c| c.clone_ref(py))
    }

    /// Returns where the text that the rule matched starts, in characters. This includes strings
    /// that were left out of the tree.
    ///
    /// Raises a `RuntimeError` if the rule matched no token. A tree that no parser built starts
    /// where the first tree or token in it does.
    fn get_start(&self, py: Python<'_>) -> PyResult<usize> {
        self.edge(py, true).map(|edge| edge.offset())
    }

    /// Returns where the text that the rule matched ends, in characters. See `get_start`.
    fn get_end(&self, py: Python<'_>) -> PyResult<usize> {
        self.edge(py, false).map(|edge| edge.offset())
    }

    /// Returns the line where the tree starts, counted from 0. See `get_start`.
    fn get_line(&self, py: Python<'_>) -> PyResult<usize> {
        Ok(match self.edge(py, true)? {
            Edge::Tree(source, start) => source.line_column(start).0,
            Edge::Token(token, _) => token.get().line,
        })
    }

    /// Returns the column where the tree starts, in characters and counted from 0. See `get_start`.
    fn get_column(&self, py: Python<'_>) -> PyResult<usize> {
        match self.edge(py, true)? {
            Edge::Tree(source, start) => Ok(source.line_column(start).1),
            Edge::Token(token, _) => token.get().get_column(),
        }
    }

    /// Yield this tree and all descendant `Tree` nodes in breadth-first order.
    fn iter_subtree(slf: Bound<'_, Self>) -> Nodes {
        Nodes::new(slf, Wanted::Trees)
    }

    /// Return an iterator over subtree nodes whose name matches `data`.
    fn find_data(slf: Bound<'_, Self>, data: Py<PyAny>) -> Nodes {
        Nodes::new(slf, Wanted::Named(data))
    }

    /// Yield descendant tokens for which `pred` returns `True`.
    fn scan_values(slf: Bound<'_, Self>, pred: Py<PyAny>) -> Nodes {
        Nodes::new(slf, Wanted::Leaves(pred))
    }

    /// Yield descendant tokens whose terminal matches `token_type`.
    fn find_token(slf: Bound<'_, Self>, token_type: Py<PyAny>) -> Nodes {
        Nodes::new(slf, Wanted::Tokens(token_type))
    }

    fn __len__(&self) -> usize {
        self.children.len()
    }

    fn __iter__(slf: PyRef<'_, Self>) -> PyResult<Py<PyAny>> {
        let py = slf.py();
        let children = PyList::new(py, &slf.children)?;
        Ok(children.try_iter()?.into_any().unbind())
    }

    fn __getitem__(&self, py: Python<'_>, index: isize) -> PyResult<Py<PyAny>> {
        let len = self.children.len() as isize;
        let idx = if index < 0 { len + index } else { index };
        if idx < 0 || idx >= len {
            return Err(PyIndexError::new_err("index out of range"));
        }
        Ok(self.children[idx as usize].clone_ref(py))
    }

    fn __str__(&self, py: Python<'_>) -> PyResult<String> {
        self.text(py, |node| Ok(node.str()?.to_string()))
    }

    fn __repr__(&self, py: Python<'_>) -> PyResult<String> {
        self.text(py, |node| Ok(node.repr()?.to_string()))
    }
}

/// Where a tree starts or ends.
enum Edge<'py> {
    /// At this offset, as the parser found out.
    Tree(Arc<Source>, usize),
    /// At this end of a token in the tree.
    Token(Bound<'py, Token>, bool),
}

impl Edge<'_> {
    fn offset(&self) -> usize {
        match self {
            Edge::Tree(_, offset) => *offset,
            Edge::Token(token, true) => token.get().start,
            Edge::Token(token, false) => token.get().end,
        }
    }
}

// Trees can be nested deeper than the stack allows recursion for, so none of this recurses.
impl Tree {
    fn is_named(&self, py: Python<'_>, name: &str) -> PyResult<bool> {
        Ok(self.name.to_str(py)? == name)
    }

    /// Returns a new tree with the same name and children.
    fn copy(&self, py: Python<'_>) -> PyResult<Py<PyAny>> {
        let tree = Tree {
            name: self.name.clone_ref(py),
            children: self.children.iter().map(|c| c.clone_ref(py)).collect(),
            place: self.place.clone(),
        };
        Ok(Py::new(py, tree)?.into_any())
    }

    /// Calls `visit` on `root` and the trees below it, depth-first, until it returns a value.
    fn descend<T>(root: PyRef<'_, Self>, mut visit: impl FnMut(&Tree) -> Option<T>) -> Option<T> {
        let py = root.py();
        let mut pending = vec![root];
        while let Some(tree) = pending.pop() {
            if let Some(found) = visit(&tree) {
                return Some(found);
            }
            for child in tree.children.iter().rev() {
                if let Ok(child) = child.bind(py).cast::<Tree>() {
                    pending.push(child.borrow());
                }
            }
        }
        None
    }

    /// Returns where this tree starts or ends. A tree that no parser built goes by the first or
    /// last child that has a position.
    fn edge<'py>(&self, py: Python<'py>, is_first: bool) -> PyResult<Edge<'py>> {
        let no_position =
            || PyRuntimeError::new_err("the tree has no tokens, so it has no position");
        let edge_of = |place: &Place| {
            let (start, end) = place.range?;
            let offset = if is_first { start } else { end };
            Some(Edge::Tree(place.source.clone(), offset))
        };
        if let Some(place) = &self.place {
            return edge_of(place).ok_or_else(no_position);
        }
        let child_at = |children: &[Py<PyAny>], index: usize| {
            let child = if is_first {
                children.get(index)
            } else {
                children.iter().rev().nth(index)
            };
            child.map(|child| child.clone_ref(py).into_bound(py))
        };
        // The trees being searched below this one, each with the number of children seen so far.
        let mut open: Vec<(Bound<'py, Tree>, usize)> = Vec::new();
        let mut seen = 0;
        loop {
            let child = match open.last_mut() {
                Some((tree, seen)) => {
                    *seen += 1;
                    child_at(&tree.borrow().children, *seen - 1)
                }
                None => {
                    seen += 1;
                    child_at(&self.children, seen - 1)
                }
            };
            match child {
                // A part that is missing in the text, see `maybe_placeholders`.
                Some(child) if child.is_none() => {}
                Some(child) => match child.cast_into::<Tree>() {
                    Ok(tree) => {
                        let place = tree.borrow().place.clone();
                        match place {
                            None => open.push((tree, 0)),
                            Some(place) => {
                                if let Some(edge) = edge_of(&place) {
                                    return Ok(edge);
                                }
                            }
                        }
                    }
                    Err(other) => {
                        return other
                            .into_inner()
                            .cast_into::<Token>()
                            .map(|token| Edge::Token(token, is_first))
                            .map_err(|_| PyRuntimeError::new_err("expected Tree or Token child"));
                    }
                },
                None if open.pop().is_none() => {
                    return Err(no_position());
                }
                None => {}
            }
        }
    }

    /// Formats the tree, using `leaf` for everything in it that is not a tree.
    fn text(
        &self,
        py: Python<'_>,
        leaf: impl Fn(&Bound<'_, PyAny>) -> PyResult<String>,
    ) -> PyResult<String> {
        enum Part {
            Node(Py<PyAny>),
            Text(&'static str),
        }

        fn open(
            tree: &Tree,
            py: Python<'_>,
            text: &mut String,
            pending: &mut Vec<Part>,
        ) -> PyResult<()> {
            text.push_str("Tree(");
            text.push_str(tree.name.to_str(py)?);
            text.push_str(", [");
            pending.push(Part::Text("])"));
            for (i, child) in tree.children.iter().enumerate().rev() {
                pending.push(Part::Node(child.clone_ref(py)));
                if i > 0 {
                    pending.push(Part::Text(", "));
                }
            }
            Ok(())
        }

        let mut text = String::new();
        let mut pending = Vec::new();
        open(self, py, &mut text, &mut pending)?;
        while let Some(part) = pending.pop() {
            match part {
                Part::Text(part) => text.push_str(part),
                Part::Node(node) => match node.bind(py).cast::<Tree>() {
                    Ok(tree) => open(&tree.borrow(), py, &mut text, &mut pending)?,
                    Err(_) => text.push_str(&leaf(node.bind(py))?),
                },
            }
        }
        Ok(text)
    }
}

impl Drop for Tree {
    /// Takes trees that are only used here apart, so that they are not freed recursively.
    fn drop(&mut self) {
        if self.children.is_empty() {
            return;
        }
        Python::attach(|py| {
            let mut pending = std::mem::take(&mut self.children);
            while let Some(child) = pending.pop() {
                // Freeing a `Bound` is faster than freeing a `Py`.
                let child = child.into_bound(py);
                // SAFETY: `child` is a live object and the interpreter is attached.
                if unsafe { pyo3::ffi::Py_REFCNT(child.as_ptr()) } == 1
                    && let Ok(tree) = child.cast::<Tree>()
                    && let Ok(mut tree) = tree.try_borrow_mut()
                {
                    pending.append(&mut tree.children);
                }
            }
        });
    }
}

// ---------------------------------------------------------------------------
// Searching a tree
// ---------------------------------------------------------------------------

/// What [`Nodes`] looks for.
enum Wanted {
    /// All trees, level by level.
    Trees,
    /// The trees with this name, level by level.
    Named(Py<PyAny>),
    /// Everything that is not a tree and that this function accepts, in the order of the text.
    Leaves(Py<PyAny>),
    /// The tokens of this terminal, in the order of the text.
    Tokens(Py<PyAny>),
}

/// Goes through a tree while Python asks for the next result.
#[pyclass(module = "swiftlet._core")]
struct Nodes {
    wanted: Wanted,
    /// The nodes still to look at. The next one is at the front.
    pending: VecDeque<Py<PyAny>>,
    /// The last tree that was returned, if its children are still to be added.
    opened: Option<Py<Tree>>,
}

impl Nodes {
    fn new(tree: Bound<'_, Tree>, wanted: Wanted) -> Self {
        Self {
            wanted,
            pending: VecDeque::from([tree.into_any().unbind()]),
            opened: None,
        }
    }

    /// Returns the next node to look at, and whether it is a tree.
    fn advance<'py>(slf: &Bound<'py, Self>) -> Option<(Bound<'py, PyAny>, bool)> {
        let py = slf.py();
        let mut nodes = slf.borrow_mut();
        // Python may have changed the children of this tree since it got it.
        if let Some(tree) = nodes.opened.take() {
            let tree = tree.bind(py).borrow();
            let children = tree.children.iter();
            let trees = children.filter(|child| child.bind(py).is_instance_of::<Tree>());
            nodes.pending.extend(trees.map(|child| child.clone_ref(py)));
        }
        let node = nodes.pending.pop_front()?.into_bound(py);
        let Ok(tree) = node.cast::<Tree>() else {
            return Some((node, false));
        };
        if matches!(nodes.wanted, Wanted::Trees | Wanted::Named(_)) {
            nodes.opened = Some(tree.clone().unbind());
        } else {
            for child in tree.borrow().children.iter().rev() {
                nodes.pending.push_front(child.clone_ref(py));
            }
        }
        Some((node, true))
    }

    /// Returns whether Python gets this node. This can run any code, so nothing is borrowed.
    fn is_wanted(slf: &Bound<'_, Self>, node: &Bound<'_, PyAny>, is_tree: bool) -> PyResult<bool> {
        let py = slf.py();
        let (value, calls) = match &slf.borrow().wanted {
            Wanted::Trees => return Ok(is_tree),
            Wanted::Named(name) => (name.clone_ref(py), false),
            _ if is_tree => return Ok(false),
            Wanted::Leaves(accepts) => (accepts.clone_ref(py), true),
            // A part that is missing in the text, see `maybe_placeholders`.
            Wanted::Tokens(_) if node.is_none() => return Ok(false),
            Wanted::Tokens(terminal) => (terminal.clone_ref(py), false),
        };
        let value = value.bind(py);
        if calls {
            return value.call1((node,))?.is_truthy();
        }
        if let Ok(tree) = node.cast::<Tree>() {
            let name = tree.borrow().name.clone_ref(py);
            return name.bind(py).as_any().eq(value);
        }
        match node.cast::<Token>() {
            Ok(token) => token.get().terminal.bind(py).as_any().eq(value),
            // Trees can hold other values, which may look like a token.
            Err(_) => node.call_method0("get_terminal")?.eq(value),
        }
    }
}

#[pymethods]
impl Nodes {
    fn __iter__(slf: Bound<'_, Self>) -> Bound<'_, Self> {
        slf
    }

    fn __next__(slf: Bound<'_, Self>) -> PyResult<Option<Py<PyAny>>> {
        while let Some((node, is_tree)) = Self::advance(&slf) {
            match Self::is_wanted(&slf, &node, is_tree) {
                Ok(true) => return Ok(Some(node.unbind())),
                Ok(false) => {}
                Err(error) => {
                    // Like a generator, this ends with an error.
                    let mut nodes = slf.borrow_mut();
                    let rest = (std::mem::take(&mut nodes.pending), nodes.opened.take());
                    drop(nodes);
                    drop(rest);
                    return Err(error);
                }
            }
        }
        Ok(None)
    }
}

// ---------------------------------------------------------------------------
// AST conversion
// ---------------------------------------------------------------------------

/// Converts byte offsets to the character offsets that Python strings use.
struct CharOffsets {
    /// Character offset for every byte of the text; empty if the two are the same.
    by_byte: Vec<usize>,
}

impl CharOffsets {
    fn new(text: &str) -> Self {
        let mut by_byte = Vec::new();
        if !text.is_ascii() {
            by_byte.reserve(text.len() + 1);
            for (index, ch) in text.chars().enumerate() {
                by_byte.extend(std::iter::repeat_n(index, ch.len_utf8()));
            }
            by_byte.push(text.chars().count());
        }
        Self { by_byte }
    }

    fn get(&self, byte: usize) -> usize {
        self.by_byte.get(byte).copied().unwrap_or(byte)
    }

    /// Returns where the node with this name is.
    fn place(&self, source: &Arc<Source>, name: &NodeName) -> Place {
        Place {
            source: source.clone(),
            range: name
                .span()
                .map(|span| (self.get(span.start), self.get(span.end))),
        }
    }
}

/// Python strings for the rule and terminal names of one tree, each created only once.
#[derive(Default)]
struct Names(FxHashMap<*const u8, (Owner, Py<PyString>)>);

/// Keeps a name in memory, so that no other name can get its address. All nodes of a rule or
/// terminal share the text of its name.
#[expect(dead_code, reason = "only held")]
enum Owner {
    Rule(NodeName),
    Terminal(RustToken),
}

impl Names {
    fn of_rule(&mut self, py: Python<'_>, name: &NodeName) -> Py<PyString> {
        self.get(py, name.as_str(), || Owner::Rule(name.clone()))
    }

    fn of_terminal(&mut self, py: Python<'_>, token: &RustToken) -> Py<PyString> {
        self.get(py, token.terminal(), || Owner::Terminal(token.clone()))
    }

    fn get(&mut self, py: Python<'_>, name: &str, owner: impl FnOnce() -> Owner) -> Py<PyString> {
        let entry = self.0.entry(name.as_ptr());
        let (_, text) = entry.or_insert_with(|| (owner(), PyString::new(py, name).unbind()));
        text.clone_ref(py)
    }
}

/// Creates the Python objects for the nodes of a parse result, or `None` to leave a node out.
trait Builder {
    fn token(&mut self, py: Python<'_>, token: RustToken) -> PyResult<Option<Py<PyAny>>>;

    fn tree(
        &mut self,
        py: Python<'_>,
        name: &NodeName,
        children: Vec<Py<PyAny>>,
    ) -> PyResult<Option<Py<PyAny>>>;
}

/// Builds `Tree` and `Token` objects.
struct TreeBuilder {
    source: Arc<Source>,
    offsets: CharOffsets,
    names: Names,
}

impl Builder for TreeBuilder {
    fn token(&mut self, py: Python<'_>, token: RustToken) -> PyResult<Option<Py<PyAny>>> {
        let token = Token {
            start: self.offsets.get(token.start()),
            end: self.offsets.get(token.end()),
            line: token.line(),
            terminal: self.names.of_terminal(py, &token),
            word: Word::Parsed(self.source.clone(), token.start()..token.end()),
        };
        Ok(Some(Py::new(py, token)?.into_any()))
    }

    fn tree(
        &mut self,
        py: Python<'_>,
        name: &NodeName,
        children: Vec<Py<PyAny>>,
    ) -> PyResult<Option<Py<PyAny>>> {
        let tree = Tree {
            place: Some(self.offsets.place(&self.source, name)),
            name: self.names.of_rule(py, name),
            children,
        };
        Ok(Some(Py::new(py, tree)?.into_any()))
    }
}

/// Builds `ast` children first, and returns what `builder` made of its root. This is `None` in
/// Python if the root was left out. Nodes are freed on the way, so that this does not take another
/// walk through the tree.
fn convert_to_py(py: Python<'_>, ast: Ast, mut builder: impl Builder) -> PyResult<Py<PyAny>> {
    /// A tree whose children are being built.
    struct Frame {
        name: NodeName,
        children: std::vec::IntoIter<Ast>,
        /// Where the nodes of its children start.
        first_node: usize,
    }

    /// Frees the rest of the tree without recursion if building it fails.
    struct Frames(Vec<Frame>);

    impl Drop for Frames {
        fn drop(&mut self) {
            for frame in self.0.drain(..) {
                frame.children.for_each(Ast::drop_deep);
            }
        }
    }

    let mut frames = Frames(Vec::new());
    let mut nodes: Vec<Py<PyAny>> = Vec::new();
    let mut next = Some(ast);
    loop {
        match next {
            Some(Ast::Token(token)) => nodes.extend(builder.token(py, token)?),
            Some(Ast::Missing) => nodes.push(py.None()),
            Some(Ast::Tree(name, children)) => frames.0.push(Frame {
                name,
                children: children.into_iter(),
                first_node: nodes.len(),
            }),
            None => {
                let Some(frame) = frames.0.pop() else { break };
                let children = nodes.split_off(frame.first_node);
                nodes.extend(builder.tree(py, &frame.name, children)?);
            }
        }
        next = frames.0.last_mut().and_then(|frame| frame.children.next());
    }
    Ok(nodes.pop().unwrap_or_else(|| py.None()))
}

// ---------------------------------------------------------------------------
// Transformer
// ---------------------------------------------------------------------------

/// What a method for a rule is called with. `v_args` in Python chooses it.
#[derive(Clone, Copy)]
enum Arguments {
    /// One list of the children.
    List,
    /// Each child as an argument.
    Inline,
    /// A `Tree` with the children.
    Tree,
}

/// Takes the function out of what `v_args` made of it, if it was used.
fn unwrap_v_args<'py>(method: Bound<'py, PyAny>) -> PyResult<(Bound<'py, PyAny>, Arguments)> {
    static WRAPPER: PyOnceLock<Py<PyType>> = PyOnceLock::new();
    let class = WRAPPER.import(method.py(), "swiftlet", "_VArgs")?;
    if !method.get_type().is(class) {
        return Ok((method, Arguments::List));
    }
    let arguments = if method.getattr("inline")?.is_truthy()? {
        Arguments::Inline
    } else if method.getattr("tree")?.is_truthy()? {
        Arguments::Tree
    } else {
        Arguments::List
    };
    Ok((method.getattr("function")?, arguments))
}

/// Returns an attribute, or `None` if there is none or if it is `None`.
///
/// Like `getattr_opt`, which creates an exception for each attribute that does not exist. The
/// function from Python does not need one, and most rules of a grammar often have no method.
fn find_attribute<'py>(
    object: &Bound<'py, PyAny>,
    name: &Bound<'py, PyString>,
) -> PyResult<Option<Bound<'py, PyAny>>> {
    static GETATTR: PyOnceLock<Py<PyAny>> = PyOnceLock::new();
    let py = object.py();
    let getattr = GETATTR.import(py, "builtins", "getattr")?;
    let value = getattr.call1((object, name, py.None()))?;
    Ok((!value.is_none()).then_some(value))
}

/// Looks up what a Python `Transformer` does with rules and tokens.
struct Handlers<'t, 'py> {
    transformer: &'t Bound<'py, PyAny>,
    token_callbacks: Bound<'py, PyDict>,
    /// The callback or method for each terminal seen so far, or `None` if there is none.
    token_handlers: Bound<'py, PyDict>,
    /// The method for each rule name seen so far, or `None` if there is none.
    methods: FxHashMap<String, Option<(Bound<'py, PyAny>, Arguments)>>,
    /// What a method returns to leave its node out.
    discard: &'py Bound<'py, PyAny>,
}

impl<'t, 'py> Handlers<'t, 'py> {
    fn new(transformer: &'t Bound<'py, PyAny>) -> PyResult<Self> {
        static DISCARD: PyOnceLock<Py<PyAny>> = PyOnceLock::new();
        let py = transformer.py();
        let token_callbacks = PyDict::new(py);
        let callbacks = transformer.getattr("token_callback")?;
        if !callbacks.is_none() {
            token_callbacks.update(callbacks.cast::<PyMapping>()?)?;
        }
        Ok(Self {
            transformer,
            token_callbacks,
            token_handlers: PyDict::new(py),
            methods: FxHashMap::default(),
            discard: DISCARD.import(py, "swiftlet", "Discard")?,
        })
    }

    /// Returns the value of a token: its text, converted if its terminal has a callback or method.
    fn token(&self, word: &str, terminal: &Bound<'py, PyString>) -> PyResult<Option<Py<PyAny>>> {
        let handler = match self.token_handlers.get_item(terminal)? {
            Some(handler) => handler,
            None => {
                let handler = self.find_token_handler(terminal)?;
                self.token_handlers.set_item(terminal, &handler)?;
                handler.into_pyobject(terminal.py())?
            }
        };
        let word = PyString::new(terminal.py(), word);
        if handler.is_none() {
            return Ok(Some(word.into_any().unbind()));
        }
        Ok(self.keep(handler.call1((word,))?))
    }

    /// A callback wins over a method, except for the conversions that every transformer has.
    fn find_token_handler(
        &self,
        terminal: &Bound<'py, PyString>,
    ) -> PyResult<Option<Bound<'py, PyAny>>> {
        let py = terminal.py();
        let callback = self
            .token_callbacks
            .get_item(terminal)?
            .filter(|callback| !callback.is_none());
        if let Some(callback) = &callback {
            let is_default = match terminal.to_str()? {
                "INT" => callback.is(py.get_type::<PyInt>()),
                "DECIMAL" => callback.is(py.get_type::<PyFloat>()),
                _ => false,
            };
            if !is_default {
                return Ok(Some(callback.clone()));
            }
        }
        match find_attribute(self.transformer, terminal)? {
            // Classes can have constants with such a name.
            Some(method) if method.is_callable() => Ok(Some(unwrap_v_args(method)?.0)),
            _ => Ok(callback),
        }
    }

    /// Returns what the method for `rule` makes of its children, or a tree if there is no method.
    fn tree(
        &mut self,
        rule: &str,
        children: Vec<Py<PyAny>>,
        label: impl FnOnce() -> (Py<PyString>, Option<Place>),
    ) -> PyResult<Option<Py<PyAny>>> {
        let py = self.transformer.py();
        let method = match self.methods.get(rule) {
            Some(method) => method,
            None => {
                let method = find_attribute(self.transformer, &PyString::new(py, rule))?;
                let method = method.map(unwrap_v_args).transpose()?;
                self.methods.entry(rule.to_string()).or_insert(method)
            }
        };
        let new_tree = |children| {
            let (name, place) = label();
            let tree = Tree {
                name,
                children,
                place,
            };
            Py::new(py, tree)
        };
        let Some((method, arguments)) = method else {
            return Ok(Some(new_tree(children)?.into_any()));
        };
        let value = match arguments {
            Arguments::List => method.call1((PyList::new(py, children)?,)),
            Arguments::Inline => method.call1(PyTuple::new(py, children)?),
            Arguments::Tree => method.call1((new_tree(children)?,)),
        };
        Ok(self.keep(value?))
    }

    fn keep(&self, value: Bound<'py, PyAny>) -> Option<Py<PyAny>> {
        (!value.is(self.discard)).then(|| value.unbind())
    }
}

/// Builds the values that a Python `Transformer` returns, without the trees in between.
struct ValueBuilder<'t, 'py> {
    handlers: Handlers<'t, 'py>,
    names: Names,
    source: Arc<Source>,
    /// Only needed if the transformer gets trees.
    offsets: Option<CharOffsets>,
}

impl Builder for ValueBuilder<'_, '_> {
    fn token(&mut self, _: Python<'_>, token: RustToken) -> PyResult<Option<Py<PyAny>>> {
        let py = self.handlers.transformer.py();
        let terminal = self.names.of_terminal(py, &token);
        self.handlers.token(token.word(), terminal.bind(py))
    }

    fn tree(
        &mut self,
        py: Python<'_>,
        name: &NodeName,
        children: Vec<Py<PyAny>>,
    ) -> PyResult<Option<Py<PyAny>>> {
        let Self {
            handlers,
            names,
            source,
            offsets,
        } = self;
        handlers.tree(name.as_str(), children, || {
            let offsets = offsets.get_or_insert_with(|| CharOffsets::new(&source.text));
            (names.of_rule(py, name), Some(offsets.place(source, name)))
        })
    }
}

/// Returns whether `transformer` still has the `__call__` of the `Transformer` class, or an error
/// if it is not a `Transformer`.
fn has_default_call(transformer: &Bound<'_, PyAny>) -> PyResult<bool> {
    static TRANSFORMER: PyOnceLock<Py<PyType>> = PyOnceLock::new();
    let class = TRANSFORMER.import(transformer.py(), "swiftlet", "Transformer")?;
    if !transformer.is_instance(class)? {
        return Err(PyTypeError::new_err(format!(
            "transformer must be a Transformer, not {}",
            transformer.get_type().name()?
        )));
    }
    let call = transformer.get_type().getattr("__call__")?;
    Ok(call.is(&class.getattr("__call__")?))
}

/// Runs a Python `Transformer` on a tree, children first, and leaves the tree as it was. Does not
/// recurse, so the depth of the tree is not limited.
#[pyfunction]
fn _transform<'py>(tree: Bound<'py, Tree>, transformer: &Bound<'py, PyAny>) -> PyResult<Py<PyAny>> {
    /// A tree whose children are being transformed.
    struct Frame {
        name: Py<PyString>,
        children: std::vec::IntoIter<Py<PyAny>>,
        /// Where the values of its children start.
        first_value: usize,
        place: Option<Place>,
    }

    let py = tree.py();
    let open = |tree: Bound<'py, Tree>, first_value| {
        let tree = tree.borrow();
        let children: Vec<_> = tree.children.iter().map(|c| c.clone_ref(py)).collect();
        Frame {
            name: tree.name.clone_ref(py),
            children: children.into_iter(),
            first_value,
            place: tree.place.clone(),
        }
    };
    let mut handlers = Handlers::new(transformer)?;
    let mut values: Vec<Py<PyAny>> = Vec::new();
    let mut frames = vec![open(tree, 0)];
    while let Some(frame) = frames.last_mut() {
        if let Some(child) = frame.children.next() {
            let child = child.into_bound(py);
            if let Ok(token) = child.cast::<Token>() {
                let token = token.get();
                values.extend(handlers.token(token.word.as_str(), token.terminal.bind(py))?);
            } else {
                match child.cast_into::<Tree>() {
                    Ok(tree) => frames.push(open(tree, values.len())),
                    // Anything else, such as a value an earlier transformer returned, is kept.
                    Err(other) => values.push(other.into_inner().unbind()),
                }
            }
            continue;
        }
        let Some(Frame {
            name,
            first_value,
            place,
            ..
        }) = frames.pop()
        else {
            break;
        };
        let children = values.split_off(first_value);
        values.extend(handlers.tree(name.to_str(py)?, children, || (name.clone_ref(py), place))?);
    }
    Ok(values.pop().unwrap_or_else(|| py.None()))
}

// ---------------------------------------------------------------------------
// Swiftlet
// ---------------------------------------------------------------------------

/// Error variants returned across the `Python::detach` boundary (no Python objects).
enum ParseErr {
    Panic(String),
    Parse(SwiftletError),
}

/// Compiled grammar and parser.  Thread-safe; the GIL is released while parsing.
///
/// Args:
///     grammar (str):    EBNF grammar definition.
///     start (str):      Start rule name (default: ``"start"``).
///     algorithm (str):  ``"earley"`` (any CFG, default), ``"clr"``
///                       (LR(1) — faster for unambiguous grammars) or ``"lalr"``
///                       (like ``"clr"`` with much smaller tables, for slightly
///                       fewer grammars).
///     ambiguity (str):  ``"resolve"`` (default) or ``"explicit"``.
///     debug (bool):     Print internal parse tables (default: ``False``).
///     max_memory (int): About how many bytes one parse may use. A parse that
///                       needs more raises ``ValueError`` (default: no limit).
///     keep_all_tokens (bool): Whether strings written in a rule, such as ``"+"``,
///                       are part of the tree (default: ``True``).
#[pyclass(frozen, module = "swiftlet._core")]
pub struct Swiftlet {
    inner: RustParser,
}

#[pymethods]
impl Swiftlet {
    #[new]
    #[pyo3(signature = (grammar, start="start", algorithm="earley", ambiguity="resolve", debug=false, max_memory=None, keep_all_tokens=true, maybe_placeholders=false, imports=None))]
    #[allow(clippy::too_many_arguments)]
    fn new(
        py: Python<'_>,
        grammar: &str,
        start: &str,
        algorithm: &str,
        ambiguity: &str,
        debug: bool,
        max_memory: Option<usize>,
        keep_all_tokens: bool,
        maybe_placeholders: bool,
        imports: Option<HashMap<String, String>>,
    ) -> PyResult<Self> {
        let imports = imports.unwrap_or_default();
        let grammar = grammar.to_string();
        let parser = build_parser(
            py,
            move |cfg| {
                RustSwiftlet::from_str_with_imports(&grammar, &imports)
                    .map(|g| g.parser((*cfg).clone()))
                    .map_err(hint_raw_string)
            },
            start,
            algorithm,
            ambiguity,
            debug,
            max_memory,
            keep_all_tokens,
            maybe_placeholders,
        )?;
        Ok(Self { inner: parser })
    }

    #[staticmethod]
    #[pyo3(signature = (file, start="start", algorithm="earley", ambiguity="resolve", debug=false, max_memory=None, keep_all_tokens=true, maybe_placeholders=false))]
    #[allow(clippy::too_many_arguments)]
    /// Constructs a parser from a grammar file path.
    ///
    /// Grammars that it imports from are files in the same folder.
    fn from_file(
        py: Python<'_>,
        file: &str,
        start: &str,
        algorithm: &str,
        ambiguity: &str,
        debug: bool,
        max_memory: Option<usize>,
        keep_all_tokens: bool,
        maybe_placeholders: bool,
    ) -> PyResult<Self> {
        let file = file.to_string();
        let parser = build_parser(
            py,
            move |cfg| RustSwiftlet::from_file(&file).map(|g| g.parser((*cfg).clone())),
            start,
            algorithm,
            ambiguity,
            debug,
            max_memory,
            keep_all_tokens,
            maybe_placeholders,
        )?;
        Ok(Self { inner: parser })
    }

    /// Parses *text* and returns a ``Tree`` or ``Token``.
    ///
    /// Raises ``ParseError``, a ``ValueError``, if the text does not match the grammar.
    ///
    /// The GIL is released during the Rust parse so other Python threads
    /// can run concurrently, also when they parse with the same object.
    ///
    /// With a ``Transformer`` as *transformer*, returns what it makes of the tree. This is faster
    /// than calling it on the result, since no tree is built.
    #[pyo3(signature = (text, transformer=None))]
    fn parse(
        &self,
        py: Python<'_>,
        text: &str,
        transformer: Option<&Bound<'_, PyAny>>,
    ) -> PyResult<Py<PyAny>> {
        let is_direct = transformer.map(has_default_call).transpose()?;
        let parser = &self.inner;
        let source = Arc::new(Source::new(text));
        let parsed = source.clone();

        let result = py.detach(move || -> Result<Ast, ParseErr> {
            catch_unwind(AssertUnwindSafe(|| parser.parse(&parsed.text)))
                .map_err(|p| ParseErr::Panic(panic_payload_to_string(p)))?
                .map_err(ParseErr::Parse)
        });

        let ast = result.map_err(|e| match e {
            ParseErr::Panic(s) => PyRuntimeError::new_err(s),
            ParseErr::Parse(error) => to_py_err(py, &error, text),
        })?;

        let result = match transformer {
            Some(transformer) if is_direct == Some(true) => {
                Handlers::new(transformer).and_then(|handlers| {
                    let names = Names::default();
                    let builder = ValueBuilder {
                        handlers,
                        names,
                        source,
                        offsets: None,
                    };
                    convert_to_py(py, ast, builder)
                })
            }
            _ => {
                let (offsets, names) = (CharOffsets::new(text), Names::default());
                let builder = TreeBuilder {
                    source,
                    offsets,
                    names,
                };
                convert_to_py(py, ast, builder)
            }
        };
        match transformer {
            Some(transformer) if is_direct == Some(false) => {
                Ok(transformer.call1((result?,))?.unbind())
            }
            _ => result,
        }
    }

    /// Parses *text* and goes on after an error, to find all of them.
    ///
    /// Returns the tree and a list of ``ParseError``, at most *max_errors* of them. The grammar
    /// lists the tokens that end a part, such as ``%recover ";"``. After an error, the parser skips
    /// to the next one, and the tree has a node ``_error`` with the tokens of the wrong part.
    ///
    /// Only ``clr`` and ``lalr`` can do this.
    #[pyo3(signature = (text, max_errors=100))]
    fn parse_all_errors<'py>(
        &self,
        py: Python<'py>,
        text: &str,
        max_errors: usize,
    ) -> PyResult<(Py<PyAny>, Vec<Bound<'py, PyAny>>)> {
        if max_errors == 0 {
            return Err(PyValueError::new_err("max_errors must be at least 1"));
        }
        let parser = &self.inner;
        let source = Arc::new(Source::new(text));
        let parsed = source.clone();
        let result = py.detach(move || {
            catch_unwind(AssertUnwindSafe(|| {
                parser.parse_all_errors(&parsed.text, max_errors)
            }))
            .map_err(panic_payload_to_string)
        });
        let (ast, errors) = result
            .map_err(PyRuntimeError::new_err)?
            .map_err(|error| to_py_err(py, &error, text))?;
        let builder = TreeBuilder {
            source,
            offsets: CharOffsets::new(text),
            names: Names::default(),
        };
        let tree = convert_to_py(py, ast, builder)?;
        let errors = errors.iter().map(|error| to_py_err(py, error, text));
        let errors = errors.map(|error| error.into_value(py).into_bound(py).into_any());
        Ok((tree, errors.collect()))
    }
}

// ---------------------------------------------------------------------------
// Module
// ---------------------------------------------------------------------------

#[pymodule]
#[pyo3(name = "_swiftlet")]
fn core(module: &Bound<'_, PyModule>) -> PyResult<()> {
    module.add_class::<Swiftlet>()?;
    module.add_class::<Tree>()?;
    module.add_class::<Token>()?;
    module.add("ParseError", module.py().get_type::<ParseError>())?;
    module.add_function(wrap_pyfunction!(_transform, module)?)?;
    module.add("__version__", env!("CARGO_PKG_VERSION"))?;
    Ok(())
}
