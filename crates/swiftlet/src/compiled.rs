//! Parsers that were built when the program was compiled. This is for the code that `grammar!`
//! from `swiftlet-macros` generates, and may change in any version.
//!
//! [`encode`] writes everything that a parser needs into bytes: the rules, the terminals and the
//! tables. Earley also uses tables if the grammar has no conflicts. [`decode`] reads them back, which
//! is much faster than loading the grammar.
//!
//! [`describe`] returns what `grammar!` needs to know to write a [`Lexer`] for the same parser.

use crate::engine::ParserEngine;
use crate::error::SwiftletError;
use crate::grammar::{Algorithm, Precedence, Rule};
use crate::indent::Indent;
use crate::lexer::{LexerConf, Symbol, TerminalDef};
use crate::parser::earley::Prepared;
use crate::parser::lr::LrParser;
use crate::parser::lr_table::LrTable;
use crate::parser_frontends::{GrammarRules, GrammarRuntime};
use crate::{Parser, ParserConfig, Swiftlet, imports};
use indexmap::IndexSet;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// Data from another version is not read, because its format or meaning may differ.
const VERSION: &str = env!("CARGO_PKG_VERSION");

/// Writes values one after another. Small numbers take one byte.
#[derive(Default)]
#[cfg_attr(test, derive(PartialEq))]
pub(crate) struct Writer(Vec<u8>);

impl Writer {
    /// Reads what was written so far.
    #[cfg(test)]
    pub(crate) fn with_reader<T>(&self, read: impl FnOnce(&mut Reader) -> T) -> T {
        read(&mut Reader(&self.0))
    }

    pub(crate) fn number(&mut self, mut number: u64) {
        while number >= 0x80 {
            self.0.push(number as u8 | 0x80);
            number >>= 7;
        }
        self.0.push(number as u8);
    }

    pub(crate) fn index(&mut self, index: usize) {
        // The largest value stands for "no limit", also where `usize` is smaller.
        self.number(if index == usize::MAX {
            u64::MAX
        } else {
            index as u64
        });
    }

    pub(crate) fn signed(&mut self, number: i64) {
        self.number((number << 1 ^ number >> 63) as u64);
    }

    pub(crate) fn flag(&mut self, flag: bool) {
        self.0.push(u8::from(flag));
    }

    pub(crate) fn text(&mut self, text: &str) {
        self.index(text.len());
        self.0.extend(text.as_bytes());
    }

    pub(crate) fn list<T>(
        &mut self,
        items: impl ExactSizeIterator<Item = T>,
        mut write: impl FnMut(&mut Self, T),
    ) {
        self.index(items.len());
        items.for_each(|item| write(self, item));
    }

    pub(crate) fn option<T>(&mut self, value: Option<T>, write: impl FnOnce(&mut Self, T)) {
        self.flag(value.is_some());
        if let Some(value) = value {
            write(self, value);
        }
    }

    /// Writes numbers that are mostly 0, such as the cells of a table.
    pub(crate) fn sparse(&mut self, numbers: &[u32]) {
        self.index(numbers.len());
        let mut rest = numbers;
        while let Some(first) = rest.first() {
            self.number(u64::from(*first));
            rest = &rest[1..];
            if *first == 0 {
                let zeros = rest.iter().take_while(|number| **number == 0).count();
                self.index(zeros);
                rest = &rest[zeros..];
            }
        }
    }
}

/// Reads what a [`Writer`] has written. Everything returns `None` if the data does not fit.
pub(crate) struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn byte(&mut self) -> Option<u8> {
        let (first, rest) = self.0.split_first()?;
        self.0 = rest;
        Some(*first)
    }

    pub(crate) fn number(&mut self) -> Option<u64> {
        let mut number = 0;
        for shift in (0..64).step_by(7) {
            let byte = self.byte()?;
            number |= u64::from(byte & 0x7F) << shift;
            if byte < 0x80 {
                return Some(number);
            }
        }
        None
    }

    pub(crate) fn small(&mut self) -> Option<u32> {
        self.number()?.try_into().ok()
    }

    pub(crate) fn index(&mut self) -> Option<usize> {
        match self.number()? {
            u64::MAX => Some(usize::MAX),
            number => number.try_into().ok(),
        }
    }

    pub(crate) fn signed(&mut self) -> Option<i64> {
        let number = self.number()?;
        Some((number >> 1) as i64 ^ -((number & 1) as i64))
    }

    pub(crate) fn flag(&mut self) -> Option<bool> {
        match self.byte()? {
            0 => Some(false),
            1 => Some(true),
            _ => None,
        }
    }

    pub(crate) fn text(&mut self) -> Option<&'a str> {
        let length = self.index()?;
        let (text, rest) = self.0.split_at_checked(length)?;
        self.0 = rest;
        std::str::from_utf8(text).ok()
    }

    pub(crate) fn list<T>(
        &mut self,
        mut read: impl FnMut(&mut Self) -> Option<T>,
    ) -> Option<Vec<T>> {
        let length = self.index()?;
        // Every item takes at least a byte, so wrong data cannot ask for too much memory.
        let mut items = Vec::with_capacity(length.min(self.0.len()));
        for _ in 0..length {
            items.push(read(self)?);
        }
        Some(items)
    }

    pub(crate) fn option<T>(
        &mut self,
        read: impl FnOnce(&mut Self) -> Option<T>,
    ) -> Option<Option<T>> {
        Some(if self.flag()? {
            Some(read(self)?)
        } else {
            None
        })
    }

    /// Reads `length` numbers, or returns `None` if there are more or fewer.
    pub(crate) fn sparse(&mut self, length: usize) -> Option<Vec<u32>> {
        if self.index()? != length {
            return None;
        }
        let mut numbers = Vec::new();
        while numbers.len() < length {
            let number = self.small()?;
            numbers.push(number);
            if number == 0 {
                let end = numbers.len().checked_add(self.index()?)?;
                if end > length {
                    return None;
                }
                numbers.resize(end, 0);
            }
        }
        Some(numbers)
    }
}

/// Numbers the symbols, whose names are only written once.
#[derive(Default)]
pub(crate) struct Symbols(IndexSet<Arc<Symbol>>);

impl Symbols {
    pub(crate) fn write(&mut self, writer: &mut Writer, symbol: &Arc<Symbol>) {
        writer.index(self.0.insert_full(symbol.clone()).0);
    }
}

pub(crate) fn read_symbol(reader: &mut Reader, symbols: &[Arc<Symbol>]) -> Option<Arc<Symbol>> {
    symbols.get(reader.index()?).cloned()
}

/// A token that a [`Lexer`] has found.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Found {
    /// Number of the terminal.
    pub terminal: usize,
    pub start: usize,
    pub end: usize,
}

/// Generated code that looks for the next token in a text, from an offset on. The first argument is
/// the number of the set of terminals that are expected.
///
/// Returns `None` if there is no token, or if it cannot tell. The tables decide then.
pub type Lexer = fn(usize, &str, usize) -> Option<Found>;

/// What a terminal matches.
#[derive(Clone, Debug)]
pub enum Pattern<'a> {
    Text(&'a str),
    /// A regex for the start of the remaining text.
    Regex {
        source: &'a str,
        ignore_case: bool,
        multi_line: bool,
        dot_matches_new_line: bool,
        unicode: bool,
        verbose: bool,
    },
}

/// A terminal that a parser expects.
#[derive(Clone, Debug)]
pub struct Terminal<'a> {
    pub number: usize,
    pub priority: isize,
    pub pattern: Pattern<'a>,
    /// Words in lower case that may be reserved. If the terminal matches one, the tables decide.
    pub reserved: Vec<&'a str>,
}

/// What the generated code for a parser depends on.
#[derive(Clone, Debug)]
pub struct Description<'a> {
    /// The different sets of terminals that are expected in some state. If several match, the
    /// one with the highest priority is used, then the longest, then the first of the list.
    pub expected: Vec<Vec<Terminal<'a>>>,
    pub ignored: Vec<Pattern<'a>>,
    /// The names of the nodes that the rules build, by the number of the rule.
    pub rules: Vec<&'a str>,
}

/// Describes a CLR or LALR parser. Returns `None` for others, and if ignored text depends on reserved
/// words.
pub fn describe(parser: &Parser) -> Option<Description<'_>> {
    let engine = &parser.parser_engine;
    let tables = engine.tables()?;
    let expected = tables.table().expected_sets().map(|terminals| {
        let terminals = terminals.iter().map(|(number, def)| Terminal {
            number: *number,
            priority: def.priority,
            pattern: def.describe(),
            reserved: def
                .reserved
                .as_ref()
                .map_or_else(Vec::new, |reserved| reserved.in_lower_case()),
        });
        terminals.collect()
    });
    let ignored = engine.frontend().ignored_terminals();
    if ignored.iter().any(|def| def.reserved.is_some()) {
        return None;
    }
    Some(Description {
        expected: expected.collect(),
        ignored: ignored.iter().map(|def| def.describe()).collect(),
        rules: tables.names().iter().map(|name| name.as_str()).collect(),
    })
}

/// The number that stands for an algorithm in the data.
fn algorithm_number(algorithm: &Algorithm) -> usize {
    match algorithm {
        Algorithm::LALR => 0,
        Algorithm::CLR => 1,
        Algorithm::Earley => 2,
    }
}

/// Writes the precedence of terminals and rules. Only Earley needs it once the tables exist.
fn write_precedence(
    grammar: &GrammarRules,
    rules: &[Arc<Rule>],
    body: &mut Writer,
    symbols: &mut Symbols,
) {
    let mut precedence: Vec<_> = grammar.get_precedence().iter().collect();
    precedence.sort_by_key(|(symbol, _)| symbol.as_str());
    body.list(precedence.into_iter(), |body, (symbol, precedence)| {
        symbols.write(body, symbol);
        precedence.write(body);
    });
    body.list(rules.iter(), |body, rule| {
        body.option(rule.precedence, |body, precedence| precedence.write(body));
    });
}

/// Writes for each rule where it is listed first. Earley compares rules by their address, so a
/// rule that is listed twice must be the same one again after reading.
fn write_repeated(rules: &[Arc<Rule>], body: &mut Writer) {
    let mut first = HashMap::new();
    body.list(rules.iter().enumerate(), |body, (index, rule)| {
        body.index(*first.entry(Arc::as_ptr(rule)).or_insert(index));
    });
}

/// Returns the data of a parser, or `None` if it has a conflict or no start rule.
///
/// The same grammar always gives the same bytes.
pub fn encode(parser: &Parser) -> Option<Vec<u8>> {
    let engine = &parser.parser_engine;
    let grammar = engine.frontend();
    // `Err` if nothing is known about the tables, and `Ok(None)` if they are of no use.
    let tables = match engine.earley() {
        Some(earley) => earley.prepare(),
        None => Ok(Some(engine.tables()?)),
    };
    let rules = match tables {
        Ok(Some(tables)) => tables.rules(),
        _ => grammar.get_parser().get_all_expansion(),
    };

    let mut symbols = Symbols::default();
    let mut body = Writer::default();
    body.list(grammar.get_lexer().terminals().into_iter(), |body, def| {
        symbols.write(body, &def.name);
        def.write(body);
    });
    let mut ignored: Vec<_> = grammar.get_parser().get_ignore_symbols().iter().collect();
    ignored.sort_by_key(|symbol| symbol.as_str());
    body.list(ignored.into_iter(), |body, symbol| {
        symbols.write(body, symbol)
    });
    body.option(grammar.get_parser().indent(), |body, indent| {
        indent.write(body, &mut symbols);
    });
    body.list(grammar.get_parser().recover().iter(), |body, symbol| {
        symbols.write(body, symbol)
    });
    body.list(rules.iter(), |body, rule| {
        rule.write(body, &mut symbols);
    });
    if engine.earley().is_some() {
        write_precedence(grammar.get_parser(), rules, &mut body, &mut symbols);
        write_repeated(rules, &mut body);
    }
    body.flag(tables.is_ok());
    if let Ok(tables) = tables {
        body.flag(tables.is_some());
        if let Some(tables) = tables {
            tables.table().write(&mut body, &mut symbols)?;
        }
    }

    let mut data = Writer::default();
    data.text(VERSION);
    data.index(algorithm_number(&engine.config().algorithm));
    data.text(&engine.config().start);
    data.list(symbols.0.iter(), |data, symbol| {
        data.flag(symbol.is_terminal());
        data.text(symbol.as_str());
    });
    data.0.extend(body.0);
    Some(data.0)
}

/// Creates the parser that `data` describes, or returns `None` if the data is from another version
/// of this crate or for another start rule or algorithm. `lexer` must be made for the same data.
pub fn decode(data: &[u8], config: ParserConfig, lexer: Option<Lexer>) -> Option<Parser> {
    let mut reader = Reader(data);
    if reader.text()? != VERSION
        || reader.index()? != algorithm_number(&config.algorithm)
        || reader.text()? != config.start
    {
        return None;
    }

    let symbols = reader.list(|reader| {
        let is_terminal = reader.flag()?;
        let name = reader.text()?;
        Some(Arc::new(if is_terminal {
            Symbol::Terminal(name.to_string())
        } else {
            Symbol::NonTerminal(name.into())
        }))
    })?;
    let terminals = reader.list(|reader| {
        let name = read_symbol(reader, &symbols)?;
        TerminalDef::read(reader, name).map(Arc::new)
    })?;
    let ignored = reader.list(|reader| Some(read_symbol(reader, &symbols)?.get_value()))?;
    let indent = reader.option(|reader| Indent::read(reader, &symbols))?;
    let recover = reader.list(|reader| read_symbol(reader, &symbols))?;
    let mut rules = reader.list(|reader| Rule::read(reader, &symbols))?;
    let is_earley = matches!(config.algorithm, Algorithm::Earley);
    let mut precedence = HashMap::new();
    if is_earley {
        let terminals = reader.list(|reader| {
            let symbol = read_symbol(reader, &symbols)?;
            Some((symbol, Precedence::read(reader)?))
        })?;
        precedence.extend(terminals);
        let of_rules = reader.list(|reader| reader.option(Precedence::read))?;
        if of_rules.len() != rules.len() {
            return None;
        }
        for (rule, precedence) in rules.iter_mut().zip(of_rules) {
            rule.precedence = precedence;
        }
    }
    let mut rules: Vec<Arc<Rule>> = rules.into_iter().map(Arc::new).collect();
    if is_earley {
        let first = reader.list(Reader::index)?;
        if first.len() != rules.len() {
            return None;
        }
        for (index, first) in first.into_iter().enumerate() {
            if first != index {
                rules[index] = rules.get(first)?.clone();
            }
        }
    }

    let lexer_conf = LexerConf::new(terminals);
    let is_known = reader.flag()?;
    let table = if is_known && reader.flag()? {
        Some(LrTable::read(&mut reader, &symbols, &lexer_conf, &rules)?)
    } else {
        None
    };
    if !reader.0.is_empty() {
        return None;
    }
    let grammar_rules = match table {
        // The last rule is the one that the tables add to those of the grammar.
        Some(_) => rules.split_last()?.1,
        None => &rules,
    };
    let grammar = GrammarRules::from_list(grammar_rules.to_vec(), ignored)
        .with_precedence(precedence)
        .with_indent(indent)
        .with_recover(recover);
    let frontend = Arc::new(GrammarRuntime::new(Arc::new(lexer_conf), Arc::new(grammar)));
    let config = Arc::new(config);
    let tables =
        table.map(|table| LrParser::from_table(frontend.clone(), config.clone(), rules, table));
    let parser_engine = if is_earley {
        let prepared = match tables {
            Some(tables) => Prepared::Tables(Box::new(tables)),
            None if is_known => Prepared::Conflicts,
            None => Prepared::Nothing,
        };
        ParserEngine::from_prepared(frontend, config, prepared)
    } else {
        ParserEngine::from_tables(frontend, config, tables?.with_generated(lexer))
    };
    Some(Parser { parser_engine })
}

/// Loads a grammar that can import from others. `read` returns the text of the one with a name, or
/// says why there is none.
pub fn load(
    grammar: &str,
    read: &mut dyn FnMut(&str) -> Result<String, SwiftletError>,
) -> Result<Swiftlet, SwiftletError> {
    Swiftlet::load_with(grammar, read)
}

/// Finds the file of a grammar that is imported by one in this folder.
pub fn find_file(folder: &Path, name: &str) -> Result<PathBuf, SwiftletError> {
    imports::find_file(folder, name)
}

/// Like `parser`, for a grammar that imports from others. `imports` has their names and texts.
pub fn parser_with_imports(
    data: &[u8],
    grammar: &str,
    imports: &[(&str, &str)],
    config: ParserConfig,
    lexer: Option<Lexer>,
) -> Parser {
    decode(data, config.clone(), lexer).unwrap_or_else(|| {
        Swiftlet::from_str_with_imports(grammar, imports.iter().copied())
            .expect("the grammar was checked at compile time")
            .parser(config)
    })
}

/// Creates the parser that `data` describes, or else the one for the same `grammar`.
///
/// # Panics
///
/// Panics if the data cannot be used and the grammar is invalid.
pub fn parser(data: &[u8], grammar: &str, config: ParserConfig, lexer: Option<Lexer>) -> Parser {
    decode(data, config.clone(), lexer).unwrap_or_else(|| {
        Swiftlet::from_str(grammar)
            .expect("the grammar was checked at compile time")
            .parser(config)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scanner_is_the_same_after_writing_and_reading_it() {
        let hir = regex_syntax::parse(r"-?\d+(\.\d+)?([eE][+-]?\d+)?").unwrap();
        let built = crate::scanner::Scanner::new(&hir).unwrap();
        let mut writer = Writer::default();
        built.write(&mut writer);
        let read = crate::scanner::Scanner::read(&mut Reader(&writer.0)).unwrap();
        assert_eq!(format!("{read:?}"), format!("{built:?}"));
    }

    #[test]
    fn values_are_read_back() {
        let numbers = [0, 1, 127, 128, 300, u64::from(u32::MAX), u64::MAX];
        let signed = [0, 1, -1, 64, -65, i64::MAX, i64::MIN];
        let sparse = [0, 0, 5, 0, 7, 7, 0, 0, 0];
        let mut writer = Writer::default();
        numbers.iter().for_each(|number| writer.number(*number));
        signed.iter().for_each(|number| writer.signed(*number));
        writer.index(usize::MAX);
        writer.text("é");
        writer.sparse(&sparse);
        writer.sparse(&[]);
        writer.option(Some(3), Writer::number);
        writer.option(None, Writer::number);

        let mut reader = Reader(&writer.0);
        for number in numbers {
            assert_eq!(reader.number(), Some(number));
        }
        for number in signed {
            assert_eq!(reader.signed(), Some(number));
        }
        assert_eq!(reader.index(), Some(usize::MAX));
        assert_eq!(reader.text(), Some("é"));
        assert_eq!(reader.sparse(sparse.len()).unwrap(), sparse);
        assert!(reader.sparse(0).unwrap().is_empty());
        assert_eq!(reader.option(Reader::number), Some(Some(3)));
        assert_eq!(reader.option(Reader::number), Some(None));
        assert!(reader.0.is_empty());
        assert_eq!(reader.number(), None);
    }

    #[test]
    fn data_of_another_version_is_not_used() {
        let grammar = "start: \"a\"";
        let config = ParserConfig::default().algorithm(Algorithm::LALR);
        let original = Swiftlet::from_str(grammar).unwrap().parser(config.clone());
        let mut data = encode(&original).unwrap();
        assert!(decode(&data, config.clone(), None).is_some());
        // The text starts after its length.
        data[1] = b'x';
        assert!(decode(&data, config.clone(), None).is_none());
        assert!(parser(&data, grammar, config, None).parse("a").is_ok());
    }
}
