//! Parsers that were built when the program was compiled. This is for the code that `grammar!`
//! from `swiftlet-macros` generates, and may change in any version.
//!
//! [`encode`] writes everything that a CLR or LALR parser needs into bytes: the rules, the terminals
//! and the tables. [`decode`] reads them back, which is much faster than loading the grammar.

use crate::engine::ParserEngine;
use crate::grammar::{Algorithm, Rule};
use crate::lexer::{LexerConf, Symbol, TerminalDef};
use crate::parser::lr::LrParser;
use crate::parser::lr_table::LrTable;
use crate::parser_frontends::{GrammarRules, GrammarRuntime};
use crate::{Parser, ParserConfig, Swiftlet};
use indexmap::IndexSet;
use std::sync::Arc;

/// Data from another version is not read, because its format or meaning may differ.
const VERSION: &str = env!("CARGO_PKG_VERSION");

/// Writes values one after another. Small numbers take one byte.
#[derive(Default)]
pub(crate) struct Writer(Vec<u8>);

impl Writer {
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

/// Returns the data of a CLR or LALR parser without conflicts, and `None` for others.
///
/// The same grammar always gives the same bytes.
pub fn encode(parser: &Parser) -> Option<Vec<u8>> {
    let engine = &parser.parser_engine;
    let tables = engine.tables()?;
    let grammar = engine.frontend();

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
    body.list(tables.rules().iter(), |body, rule| {
        rule.write(body, &mut symbols);
    });
    tables.table().write(&mut body, &mut symbols)?;

    let mut data = Writer::default();
    data.text(VERSION);
    data.flag(matches!(engine.config().algorithm, Algorithm::CLR));
    data.text(&engine.config().start);
    data.list(symbols.0.iter(), |data, symbol| {
        data.flag(symbol.is_terminal());
        data.text(symbol.as_str());
    });
    data.0.extend(body.0);
    Some(data.0)
}

/// Creates the parser that `data` describes, or returns `None` if the data is from another version
/// of this crate or for another start rule or algorithm.
pub fn decode(data: &[u8], config: ParserConfig) -> Option<Parser> {
    let mut reader = Reader(data);
    let is_clr = match config.algorithm {
        Algorithm::Earley => return None,
        Algorithm::CLR => true,
        Algorithm::LALR => false,
    };
    if reader.text()? != VERSION || reader.flag()? != is_clr || reader.text()? != config.start {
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
    let rules = reader.list(|reader| Rule::read(reader, &symbols).map(Arc::new))?;

    let lexer = LexerConf::new(terminals);
    let table = LrTable::read(&mut reader, &symbols, &lexer, &rules)?;
    if !reader.0.is_empty() {
        return None;
    }
    // The last rule is the one that the tables add to those of the grammar.
    let (_, grammar_rules) = rules.split_last()?;
    let grammar = GrammarRules::from_list(grammar_rules.to_vec(), ignored);
    let frontend = Arc::new(GrammarRuntime::new(Arc::new(lexer), Arc::new(grammar)));
    let config = Arc::new(config);
    let tables = LrParser::from_table(frontend.clone(), config.clone(), rules, table);
    Some(Parser {
        parser_engine: ParserEngine::from_tables(frontend, config, tables),
    })
}

/// Creates the parser that `data` describes, or else the one for the same `grammar`.
///
/// # Panics
///
/// Panics if the data cannot be used and the grammar is invalid.
pub fn parser(data: &[u8], grammar: &str, config: ParserConfig) -> Parser {
    decode(data, config.clone()).unwrap_or_else(|| {
        Swiftlet::from_str(grammar)
            .expect("the grammar was checked at compile time")
            .parser(config)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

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
        let config = ParserConfig {
            algorithm: Algorithm::LALR,
            ..ParserConfig::default()
        };
        let original = Swiftlet::from_str(grammar).unwrap().parser(config.clone());
        let mut data = encode(&original).unwrap();
        assert!(decode(&data, config.clone()).is_some());
        // The text starts after its length.
        data[1] = b'x';
        assert!(decode(&data, config.clone()).is_none());
        assert!(parser(&data, grammar, config).parse("a").is_ok());
    }
}
