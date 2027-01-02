//! Languages whose blocks are indented: the `%indent` directive, and how lines are followed while
//! a text is parsed.
//!
//! The terminals for the start and the end of a block match no text of their own. Instead, the
//! indentation of each line is compared with that of the lines before it.

use crate::ast::Ast;
use crate::compiled::{Reader, Symbols, Writer, read_symbol};
use crate::error::SwiftletError;
use crate::grammar::Rule;
use crate::lexer::{FirstBytes, LexerConf, RegexFlag, Symbol, TerminalDef, ThreadKey};
use crate::transform::{RuleCompiler, children, grammar_error, leaf_text, undefined_terminal};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

/// A tab goes on to the next multiple of this many columns.
const TAB: usize = 8;

/// The `%indent` line of a grammar.
#[derive(Clone, Debug)]
pub(crate) struct Indent {
    /// Ends a line.
    pub(crate) newline: Arc<Symbol>,
    /// Starts a block.
    pub(crate) indent: Arc<Symbol>,
    /// Ends a block.
    pub(crate) dedent: Arc<Symbol>,
    /// Pairs of terminals. Line breaks between them have no meaning.
    pub(crate) brackets: Vec<(Arc<Symbol>, Arc<Symbol>)>,
}

impl Indent {
    /// Reads the `%indent` line, if there is one, and adds the terminals that it defines.
    pub(crate) fn declare(
        declarations: &[&Ast],
        terminals: &mut Vec<Arc<TerminalDef>>,
    ) -> Result<Option<Self>, SwiftletError> {
        let declaration = match declarations {
            [] => return Ok(None),
            [declaration] => declaration,
            _ => return grammar_error("A grammar can have only one `%indent` line.".to_string()),
        };
        let names: Vec<&str> = children(declaration)
            .iter()
            .take(3)
            .map(leaf_text)
            .collect();
        let [newline, indent, dedent] = names[..] else {
            return grammar_error("`%indent` needs the names of three terminals.".to_string());
        };
        if newline == indent || newline == dedent || indent == dedent {
            return grammar_error(
                "`%indent` needs three different terminals: one for line breaks, one for the \
start of a block and one for its end."
                    .to_string(),
            );
        }
        let Some(line_break) = terminals.iter().find(|def| def.name.as_str() == newline) else {
            return grammar_error(undefined_terminal(newline));
        };
        if !line_break.may_have_newlines() {
            return grammar_error(format!(
                "'{newline}' comes first in `%indent`, so it has to match line breaks."
            ));
        }
        for name in [indent, dedent] {
            if terminals.iter().any(|def| def.name.as_str() == name) {
                return grammar_error(format!(
                    "`%indent` already defines '{name}', so it cannot have another definition."
                ));
            }
            // Matches nothing, not even the empty text.
            let mut def = TerminalDef::with_regex(name, r"[^\s\S]", RegexFlag::default(), 0);
            def.value = name.to_string();
            terminals.push(Arc::new(def));
        }
        let symbol = |name: &str| Arc::new(Symbol::Terminal(name.to_string()));
        Ok(Some(Self {
            newline: symbol(newline),
            indent: symbol(indent),
            dedent: symbol(dedent),
            brackets: Vec::new(),
        }))
    }

    /// Reads the brackets of the `%indent` line.
    pub(crate) fn add_brackets(
        &mut self,
        declaration: &Ast,
        compiler: &mut RuleCompiler,
    ) -> Result<(), SwiftletError> {
        let mut symbols = Vec::new();
        for bracket in children(declaration).iter().skip(3) {
            let symbol = match bracket.tree_name() {
                Some("string") => compiler.anonymous_terminal(bracket)?,
                _ => Some(Arc::new(Symbol::Terminal(leaf_text(bracket).to_string()))),
            };
            let Some(symbol) = symbol else {
                return grammar_error("`%indent` needs brackets that match text.".to_string());
            };
            symbols.push(symbol);
        }
        let (pairs, rest) = symbols.as_chunks();
        if !rest.is_empty() {
            return grammar_error(
                "`%indent` needs brackets in pairs: one that opens, then the one that closes."
                    .to_string(),
            );
        }
        self.brackets = pairs
            .iter()
            .map(|[open, close]| (open.clone(), close.clone()))
            .collect();
        if let Some((open, _)) = self.brackets.iter().find(|(open, close)| open == close) {
            return grammar_error(format!(
                "`%indent` has a pair of brackets that are both {}. They must be different.",
                written(open, compiler)
            ));
        }
        Ok(())
    }

    /// Rejects what cannot work, which is likely a mistake.
    pub(crate) fn check(
        &self,
        rules: &HashMap<Arc<Symbol>, Vec<Arc<Rule>>>,
        ignores: &[String],
        terminals: &[Arc<TerminalDef>],
        compiler: &RuleCompiler,
    ) -> Result<(), SwiftletError> {
        let used: HashSet<&Arc<Symbol>> = rules
            .values()
            .flatten()
            .flat_map(|rule| &rule.expansion)
            .collect();
        let brackets = self.brackets.iter().flat_map(|(open, close)| [open, close]);
        for symbol in [&self.newline, &self.indent, &self.dedent]
            .into_iter()
            .chain(brackets)
        {
            if !used.contains(symbol) {
                let is_defined = terminals.iter().any(|def| def.name == *symbol);
                return grammar_error(if is_defined {
                    format!(
                        "`%indent` has {}, but no rule uses it.",
                        written(symbol, compiler)
                    )
                } else {
                    undefined_terminal(symbol.as_str())
                });
            }
        }
        let thread = ThreadKey::current();
        for name in ignores {
            let Some(def) = terminals.iter().find(|def| def.name.as_str() == name) else {
                continue;
            };
            let skips = |text: &str| {
                let found = def.capture(text, thread);
                found.is_some_and(|(length, _)| text[..length].contains('\n'))
            };
            if skips("\n") || skips(" \n") || skips("\r\n") {
                let hint = if name == "WS" {
                    " Use WS_INLINE instead, which has only spaces and tabs."
                } else {
                    ""
                };
                return grammar_error(format!(
                    "`%ignore {name}` also skips the line breaks that `%indent` needs.{hint}"
                ));
            }
        }
        Ok(())
    }

    pub(crate) fn write(&self, writer: &mut Writer, symbols: &mut Symbols) {
        for symbol in [&self.newline, &self.indent, &self.dedent] {
            symbols.write(writer, symbol);
        }
        writer.list(self.brackets.iter(), |writer, (open, close)| {
            symbols.write(writer, open);
            symbols.write(writer, close);
        });
    }

    pub(crate) fn read(reader: &mut Reader, symbols: &[Arc<Symbol>]) -> Option<Self> {
        Some(Self {
            newline: read_symbol(reader, symbols)?,
            indent: read_symbol(reader, symbols)?,
            dedent: read_symbol(reader, symbols)?,
            brackets: reader.list(|reader| {
                Some((read_symbol(reader, symbols)?, read_symbol(reader, symbols)?))
            })?,
        })
    }
}

/// Returns a terminal as the grammar writes it.
pub(crate) fn written(symbol: &Arc<Symbol>, compiler: &RuleCompiler) -> String {
    let mut strings = compiler.strings();
    let text = strings.find(|(name, ..)| *name == symbol);
    text.map_or_else(
        || format!("'{}'", symbol.as_str()),
        |(_, text, _)| format!("{text:?}"),
    )
}

/// Terminals to skip, with the bytes that they can start with. Those are `None` if unknown.
#[derive(Clone, Debug)]
pub(crate) struct Ignored {
    pub(crate) terminals: Arc<[Arc<TerminalDef>]>,
    pub(crate) bytes: Option<FirstBytes>,
}

impl Ignored {
    pub(crate) fn new(terminals: Arc<[Arc<TerminalDef>]>) -> Self {
        let bytes = terminals
            .iter()
            .try_fold(FirstBytes::default(), |bytes, terminal| {
                Some(bytes.union(terminal.first_byte_set()?))
            });
        Self { terminals, bytes }
    }
}

/// What is needed to follow the lines of a text.
#[derive(Debug)]
pub(crate) struct LineRules {
    pub(crate) newline: Arc<TerminalDef>,
    pub(crate) outside: Ignored,
    /// Between brackets, line breaks are skipped as well.
    pub(crate) in_brackets: Ignored,
}

impl LineRules {
    pub(crate) fn new(
        indent: &Indent,
        lexer: &LexerConf,
        ignored: &Arc<[Arc<TerminalDef>]>,
    ) -> Option<Self> {
        let newline = lexer.get_terminal_def(&indent.newline)?.clone();
        let both = ignored.iter().chain([&newline]).cloned().collect();
        Some(Self {
            outside: Ignored::new(ignored.clone()),
            in_brackets: Ignored::new(both),
            newline,
        })
    }
}

/// Where a parser is in a line.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Place {
    /// At the start of a line, at this offset.
    Start(usize),
    /// Before the first token of a line, which starts in this column.
    Indented(usize),
    /// After the first token.
    Inside,
    /// After the end of a line, where no other line starts.
    After,
}

/// A change of the indentation.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Change {
    Deeper,
    Back,
    /// Back to where no line that is still open starts.
    NoSuchLevel,
}

/// The state of the lines up to the cursor of a tokenizer.
#[derive(Clone, Debug)]
pub(crate) struct Lines {
    pub(crate) rules: Arc<LineRules>,
    pub(crate) place: Place,
    /// The columns where the open blocks start. Lines outside of them start in column 0.
    levels: Vec<usize>,
    /// How many brackets are open.
    pub(crate) brackets: usize,
    /// The change that the last token stands for.
    pub(crate) change: Option<Change>,
    /// Cursor after the last line break, where blocks end.
    pub(crate) line_end: (usize, usize),
}

impl Lines {
    pub(crate) fn new(rules: Arc<LineRules>) -> Self {
        Self {
            rules,
            place: Place::Start(0),
            levels: Vec::new(),
            brackets: 0,
            change: None,
            line_end: (0, 0),
        }
    }

    /// Returns whether a block is open.
    pub(crate) fn has_block(&self) -> bool {
        !self.levels.is_empty()
    }

    /// Returns what tells apart two states that are at the same place of a text.
    pub(crate) fn depth(&self) -> (usize, usize) {
        (self.brackets, self.levels.len())
    }

    /// Compares the line that has just started with the blocks that are open. To be called again
    /// after each change, since a line can end several blocks.
    pub(crate) fn compare(&mut self) -> Option<Change> {
        let Place::Indented(column) = self.place else {
            self.change = None;
            return None;
        };
        let level = self.levels.last().copied().unwrap_or(0);
        self.change = if column > level {
            self.levels.push(column);
            Some(Change::Deeper)
        } else if column == level {
            None
        } else if column == 0 || self.levels.contains(&column) {
            self.levels.pop();
            Some(Change::Back)
        } else {
            Some(Change::NoSuchLevel)
        };
        if !matches!(self.change, Some(Change::Back | Change::NoSuchLevel)) {
            self.place = Place::Inside;
        }
        self.change
    }

    /// Returns whether the line that has just started is indented more than the one before.
    pub(crate) fn is_deeper(&self) -> bool {
        let level = self.levels.last().copied().unwrap_or(0);
        matches!(self.place, Place::Indented(column) if column > level)
    }

    /// Gives the closest block that the line can belong to its indentation, after
    /// `Change::NoSuchLevel`.
    pub(crate) fn accept_level(&mut self) {
        if let Place::Indented(column) = self.place
            && let Some(level) = self.levels.iter_mut().find(|level| **level > column)
        {
            *level = column;
        }
    }

    /// Ends the last block at the end of the text.
    pub(crate) fn end_block(&mut self) {
        self.levels.pop();
        self.change = Some(Change::Back);
    }
}

/// Returns the column after `blanks`, which are spaces and tabs at the start of a line.
pub(crate) fn column_after(blanks: &str) -> usize {
    blanks.bytes().fold(0, |column, byte| match byte {
        b'\t' => (column / TAB + 1) * TAB,
        _ => column + 1,
    })
}

/// Returns the length of the spaces and tabs that `text` starts with.
pub(crate) fn count_blanks(text: &str) -> usize {
    let blanks = text.bytes().take_while(|byte| matches!(byte, b' ' | b'\t'));
    blanks.count()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tabs_go_on_to_a_multiple_of_eight_columns() {
        let columns = ["", "  ", "\t", "  \t", "        ", "\t ", "       \t\t"].map(column_after);
        assert_eq!(columns, [0, 2, 8, 8, 8, 9, 16]);
    }
}
