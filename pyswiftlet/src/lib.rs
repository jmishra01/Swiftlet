use pyo3::exceptions::{PyIndexError, PyRuntimeError, PyUserWarning, PyValueError};
use pyo3::prelude::*;
use pyo3::types::{PyList, PyString};
use std::collections::HashMap;
use std::ffi::CString;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Arc, Mutex};
use swiftlet::{
    Ambiguity as RustAmbiguity, Parser as RustParser, ParserConfig, Swiftlet as RustSwiftlet,
    ast::Ast,
    error::{ParseError, SwiftletError},
    grammar::Algorithm as RustAlgorithm,
    lexer::Token as RustToken,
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
) -> PyResult<Arc<ParserConfig>> {
    Ok(Arc::new(ParserConfig {
        start: start.to_string(),
        algorithm: parse_algorithm(algorithm)?,
        ambiguity: parse_ambiguity(ambiguity)?,
        debug,
    }))
}

/// Builds a parser and checks its grammar. A conflict is only a warning, because the parser
/// still works for every text that avoids it.
fn build_parser(
    py: Python<'_>,
    make: impl FnOnce(Arc<ParserConfig>) -> Result<RustParser, SwiftletError> + std::panic::UnwindSafe,
    start: &str,
    algorithm: &str,
    ambiguity: &str,
    debug: bool,
) -> PyResult<RustParser> {
    let config = build_parser_config(start, algorithm, ambiguity, debug)?;
    let parser = catch_unwind(|| make(config))
        .map_err(|p| PyRuntimeError::new_err(panic_payload_to_string(p)))?
        .map_err(|e| PyValueError::new_err(e.to_string()))?;
    match parser.check() {
        Ok(()) => {}
        Err(SwiftletError::Parse(ParseError::Conflict { description })) => {
            let algorithm = algorithm.to_ascii_uppercase();
            let message = format!(
                "{algorithm} conflict: {description}. Text that runs into it will not parse; use a rule \
                 priority or algorithm='earley'."
            );
            let message = CString::new(message.replace('\0', " "))?;
            PyErr::warn(py, &py.get_type::<PyUserWarning>(), &message, 1)?;
        }
        Err(error) => return Err(PyValueError::new_err(error.to_string())),
    }
    Ok(parser)
}

// ---------------------------------------------------------------------------
// Token
// ---------------------------------------------------------------------------

/// The text of a token.
enum Word {
    /// Borrowed from the parsed text, which the token keeps alive.
    Parsed(Arc<RustToken>),
    Owned(String),
}

impl Word {
    fn as_str(&self) -> &str {
        match self {
            Word::Parsed(token) => token.word(),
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
}

#[pymethods]
impl Tree {
    #[new]
    #[pyo3(signature = (name, children))]
    pub fn new(py: Python<'_>, name: String, children: Vec<Py<PyAny>>) -> Self {
        Self {
            name: PyString::new(py, &name).unbind(),
            children,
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

    /// Returns the start offset, in characters, of the first descendant token.
    fn get_start(&self, py: Python<'_>) -> PyResult<usize> {
        self.edge_token(py, |children| children.first())
            .map(|token| token.get().start)
    }

    /// Returns the end offset, in characters, of the last descendant token.
    fn get_end(&self, py: Python<'_>) -> PyResult<usize> {
        self.edge_token(py, |children| children.last())
            .map(|token| token.get().end)
    }

    fn __len__(&self) -> usize {
        self.children.len()
    }

    fn __iter__(slf: PyRef<'_, Self>) -> PyResult<Py<PyAny>> {
        let py = slf.py();
        let refs: Vec<Py<PyAny>> = slf.children.iter().map(|c| c.clone_ref(py)).collect();
        Ok(PyList::new(py, refs)?.call_method0("__iter__")?.unbind())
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

    /// Follows the child that `pick` chooses at every level down to a token.
    fn edge_token<'py>(
        &self,
        py: Python<'py>,
        pick: impl Fn(&[Py<PyAny>]) -> Option<&Py<PyAny>>,
    ) -> PyResult<Bound<'py, Token>> {
        let choose = |tree: &Tree| match pick(&tree.children) {
            Some(child) => Ok(child.clone_ref(py).into_bound(py)),
            None => Err(PyRuntimeError::new_err("Tree has no children")),
        };
        let mut node = choose(self)?;
        while let Ok(tree) = node.cast::<Tree>() {
            let next = choose(&tree.borrow())?;
            node = next;
        }
        node.cast_into::<Token>()
            .map_err(|_| PyRuntimeError::new_err("expected Tree or Token child"))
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
                if child.get_refcnt(py) == 1
                    && let Ok(tree) = child.bind(py).cast::<Tree>()
                    && let Ok(mut tree) = tree.try_borrow_mut()
                {
                    pending.append(&mut tree.children);
                }
            }
        });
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
}

/// Python strings for the rule and terminal names of one tree, each created only once.
#[derive(Default)]
struct Names<'a>(HashMap<&'a str, Py<PyString>>);

impl<'a> Names<'a> {
    fn get(&mut self, py: Python<'_>, name: &'a str) -> Py<PyString> {
        self.0
            .entry(name)
            .or_insert_with(|| PyString::new(py, name).unbind())
            .clone_ref(py)
    }
}

fn convert_to_py(py: Python<'_>, ast: &Ast, offsets: &CharOffsets) -> PyResult<Py<PyAny>> {
    enum Task<'a> {
        Visit(&'a Ast),
        /// Build a tree from the last `usize` nodes.
        Build(&'a str, usize),
    }

    let mut tasks = vec![Task::Visit(ast)];
    let mut nodes: Vec<Py<PyAny>> = Vec::new();
    let mut names = Names::default();
    while let Some(task) = tasks.pop() {
        match task {
            Task::Visit(Ast::Token(token)) => {
                let token = Token {
                    word: Word::Parsed(Arc::clone(token)),
                    start: offsets.get(token.start()),
                    end: offsets.get(token.end()),
                    line: token.line(),
                    terminal: names.get(py, token.terminal()),
                };
                nodes.push(Py::new(py, token)?.into_any());
            }
            Task::Visit(Ast::Tree(name, children)) => {
                tasks.push(Task::Build(name, children.len()));
                tasks.extend(children.iter().rev().map(Task::Visit));
            }
            Task::Build(name, count) => {
                let children = nodes.split_off(nodes.len() - count);
                let name = names.get(py, name);
                nodes.push(Py::new(py, Tree { name, children })?.into_any());
            }
        }
    }
    nodes
        .pop()
        .ok_or_else(|| PyRuntimeError::new_err("empty parse result"))
}

// ---------------------------------------------------------------------------
// Swiftlet
// ---------------------------------------------------------------------------

/// Error variants returned across the `allow_threads` boundary (no Python objects).
enum ParseErr {
    Lock,
    Panic(String),
    Parse(String),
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
#[pyclass(frozen, module = "swiftlet._core")]
pub struct Swiftlet {
    inner: Arc<Mutex<RustParser>>,
}

#[pymethods]
impl Swiftlet {
    #[new]
    #[pyo3(signature = (grammar, start="start", algorithm="earley", ambiguity="resolve", debug=false))]
    fn new(
        py: Python<'_>,
        grammar: &str,
        start: &str,
        algorithm: &str,
        ambiguity: &str,
        debug: bool,
    ) -> PyResult<Self> {
        let grammar = grammar.to_string();
        let parser = build_parser(
            py,
            move |cfg| RustSwiftlet::from_str(&grammar).map(|g| g.parser((*cfg).clone())),
            start,
            algorithm,
            ambiguity,
            debug,
        )?;
        Ok(Self {
            inner: Arc::new(Mutex::new(parser)),
        })
    }

    #[staticmethod]
    #[pyo3(signature = (file, start="start", algorithm="earley", ambiguity="resolve", debug=false))]
    /// Constructs a parser from a grammar file path.
    fn from_file(
        py: Python<'_>,
        file: &str,
        start: &str,
        algorithm: &str,
        ambiguity: &str,
        debug: bool,
    ) -> PyResult<Self> {
        let file = file.to_string();
        let parser = build_parser(
            py,
            move |cfg| RustSwiftlet::from_file(&file).map(|g| g.parser((*cfg).clone())),
            start,
            algorithm,
            ambiguity,
            debug,
        )?;
        Ok(Self {
            inner: Arc::new(Mutex::new(parser)),
        })
    }

    /// Parses *text* and returns a ``Tree`` or ``Token``.
    ///
    /// The GIL is released during the Rust parse so other Python threads
    /// can run concurrently.
    fn parse(&self, py: Python<'_>, text: &str) -> PyResult<Py<PyAny>> {
        let inner = Arc::clone(&self.inner);
        let owned_text = text.to_string();

        let result = py.detach(move || -> Result<Ast, ParseErr> {
            let parser = inner.lock().map_err(|_| ParseErr::Lock)?;
            catch_unwind(AssertUnwindSafe(|| parser.parse(&owned_text)))
                .map_err(|p| ParseErr::Panic(panic_payload_to_string(p)))?
                .map_err(|e| ParseErr::Parse(e.to_string()))
        });

        let ast = result.map_err(|e| match e {
            ParseErr::Lock => PyRuntimeError::new_err("failed to acquire parser lock"),
            ParseErr::Panic(s) => PyRuntimeError::new_err(s),
            ParseErr::Parse(s) => PyValueError::new_err(s),
        })?;

        let tree = convert_to_py(py, &ast, &CharOffsets::new(text));
        ast.drop_deep();
        tree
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
    module.add("__version__", env!("CARGO_PKG_VERSION"))?;
    Ok(())
}
