//! Words that a terminal never matches, because `%reserve` keeps them for the grammar's keywords.

use crate::ast::Ast;
use crate::compiled::{Reader, Writer};
use crate::error::SwiftletError;
use crate::grammar::Rule;
use crate::lexer::{Symbol, TerminalDef};
use crate::transform::{children, grammar_error, leaf_text, parse_literal, undefined_terminal};
use rustc_hash::FxHashMap;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

/// A terminal such as `("a" | "b") ("a" | "b") ...` stands for a lot of words.
const MAX_WORDS: usize = 10_000;

/// A keyword in parts, each with whether it ignores upper and lower case. Parts next to each other
/// differ in that.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
struct Word(Vec<(String, bool)>);

impl Word {
    fn new(text: String, ignore_case: bool) -> Self {
        Self(vec![(text, ignore_case)])
    }

    fn join(&self, other: &Self) -> Self {
        let mut parts = self.0.clone();
        for (text, ignore_case) in &other.0 {
            match parts.last_mut() {
                Some((last, flag)) if flag == ignore_case => last.push_str(text),
                _ => parts.push((text.clone(), *ignore_case)),
            }
        }
        Self(parts)
    }

    fn lower(&self) -> String {
        self.0.iter().map(|(text, _)| lower(text)).collect()
    }

    /// Returns whether `text`, which is the same in lower case, is this word.
    fn matches(&self, text: &str) -> bool {
        if let [(part, ignore_case)] = self.0.as_slice() {
            return *ignore_case || part == text;
        }
        let mut rest = text;
        self.0.iter().all(|(part, ignore_case)| {
            let found = if *ignore_case {
                let end = rest.char_indices().nth(part.chars().count());
                let (start, after) = rest.split_at(end.map_or(rest.len(), |(index, _)| index));
                (lower(start) == lower(part)).then_some(after)
            } else {
                rest.strip_prefix(part.as_str())
            };
            rest = found.unwrap_or(rest);
            found.is_some()
        })
    }

    /// Writes the word as in a grammar.
    fn display(&self) -> String {
        let parts = self.0.iter().map(|(text, ignore_case)| {
            let flag = if *ignore_case { "i" } else { "" };
            format!("{text:?}{flag}")
        });
        parts.collect::<Vec<_>>().join(" ")
    }
}

fn lower(text: &str) -> String {
    text.chars().flat_map(char::to_lowercase).collect()
}

/// The words that a terminal does not match.
#[derive(Debug, Clone)]
pub(crate) struct Reserved {
    /// The words by their text in lower case.
    words: FxHashMap<String, Vec<Word>>,
    /// Length of the longest text in `words`.
    max_length: usize,
    /// The lengths of the words that start with a letter, as bits. Most names need no more than this.
    /// The index is the same for a letter in upper and in lower case.
    lengths: [u64; 32],
}

/// Longer words take the slow way. Every length below has a bit.
const BUFFER: usize = 64;

impl Reserved {
    fn new(all: impl IntoIterator<Item = Word>) -> Self {
        let mut words: FxHashMap<String, Vec<Word>> = FxHashMap::default();
        for word in all {
            words.entry(word.lower()).or_default().push(word);
        }
        let mut lengths = [0; 32];
        for word in words.keys().filter(|word| word.len() < BUFFER) {
            if let Some(first) = word.bytes().next() {
                lengths[usize::from(first & 31)] |= 1 << word.len();
            }
        }
        Self {
            max_length: words.keys().map(String::len).max().unwrap_or(0),
            words,
            lengths,
        }
    }

    #[inline]
    pub(crate) fn contains(&self, text: &str) -> bool {
        if text.is_ascii() && self.max_length < BUFFER {
            let first = text.bytes().next().unwrap_or(0);
            let lengths = self.lengths[usize::from(first & 31)];
            if text.len() >= BUFFER || lengths >> text.len() & 1 == 0 {
                return false;
            }
        }
        self.find(text)
    }

    fn find(&self, text: &str) -> bool {
        let words = if !text.is_ascii() || text.len() >= BUFFER {
            self.words.get(&lower(text))
        } else {
            let mut buffer = [0; BUFFER];
            let lower = &mut buffer[..text.len()];
            lower.copy_from_slice(text.as_bytes());
            lower.make_ascii_lowercase();
            std::str::from_utf8(lower)
                .ok()
                .and_then(|lower| self.words.get(lower))
        };
        words.is_some_and(|words| words.iter().any(|word| word.matches(text)))
    }

    /// Returns the words in lower case, in a fixed order.
    pub(crate) fn in_lower_case(&self) -> Vec<&str> {
        let mut words: Vec<&str> = self.words.keys().map(String::as_str).collect();
        words.sort_unstable();
        words
    }

    pub(crate) fn write(&self, writer: &mut Writer) {
        let mut words: Vec<&Word> = self.words.values().flatten().collect();
        words.sort_unstable();
        writer.list(words.into_iter(), |writer, word| {
            writer.list(word.0.iter(), |writer, (text, ignore_case)| {
                writer.text(text);
                writer.flag(*ignore_case);
            });
        });
    }

    pub(crate) fn read(reader: &mut Reader) -> Option<Self> {
        let words = reader.list(|reader| {
            let parts = reader.list(|reader| Some((reader.text()?.to_string(), reader.flag()?)))?;
            Some(Word(parts))
        })?;
        Some(Self::new(words))
    }
}

/// Finds the words of terminals that are made only of strings.
struct Words<'a> {
    definitions: HashMap<&'a str, &'a Ast>,
}

impl<'a> Words<'a> {
    /// Returns the words of a terminal, or `None` if it can match anything else. Terminals must not
    /// refer to themselves.
    fn of_terminal(&self, name: &str) -> Result<Option<Vec<Word>>, SwiftletError> {
        let Some(definition) = self.definitions.get(name) else {
            return Ok(None);
        };
        let Some(pattern) = children(definition).last() else {
            return Ok(None);
        };
        let words = self.of(pattern)?;
        if words.as_ref().is_some_and(|words| words.len() > MAX_WORDS) {
            return grammar_error(format!(
                "Terminal '{name}' stands for too many words to reserve them."
            ));
        }
        Ok(words)
    }

    fn of(&self, ast: &Ast) -> Result<Option<Vec<Word>>, SwiftletError> {
        let nodes = children(ast);
        match ast.tree_name().unwrap_or_default() {
            "terminal" => self.of_terminal(leaf_text(ast)),
            "string" => {
                let (text, ignore_case) = parse_literal(leaf_text(ast));
                Ok(Some(vec![Word::new(text, ignore_case)]))
            }
            "or_expansion" => {
                let mut all = Vec::new();
                for node in nodes {
                    let Some(words) = self.of(node)? else {
                        return Ok(None);
                    };
                    all.extend(words);
                }
                Ok(Some(all))
            }
            "expansion" => {
                let mut all = vec![Word::default()];
                for node in nodes {
                    let Some(words) = self.of(node)? else {
                        return Ok(None);
                    };
                    let pairs = all
                        .iter()
                        .flat_map(|start| words.iter().map(|end| start.join(end)));
                    // One more than the limit is enough to notice it.
                    all = pairs.take(MAX_WORDS + 1).collect();
                }
                Ok(Some(all))
            }
            _ => Ok(None),
        }
    }
}

/// Applies the `%reserve` lines of a grammar to its terminals.
///
/// `definitions` are the terminals as the grammar defines them, and `strings` those written in rules,
/// with their text and whether they ignore case.
pub(crate) fn reserve<'a>(
    declarations: &[&Ast],
    definitions: &[&Ast],
    strings: impl Iterator<Item = (&'a Arc<Symbol>, &'a str, bool)>,
    rules: &HashMap<Arc<Symbol>, Vec<Arc<Rule>>>,
    terminals: &mut [Arc<TerminalDef>],
) -> Result<(), SwiftletError> {
    if declarations.is_empty() {
        return Ok(());
    }
    let used: HashSet<&str> = rules
        .values()
        .flatten()
        .flat_map(|rule| &rule.expansion)
        .filter(|symbol| symbol.is_terminal())
        .map(|symbol| symbol.as_str())
        .collect();

    // The words of each keyword that a rule uses.
    let mut keywords: HashMap<&str, Vec<Word>> = HashMap::new();
    for (symbol, text, ignore_case) in strings {
        if used.contains(symbol.as_str()) {
            let words = keywords.entry(symbol.as_str()).or_default();
            words.push(Word::new(text.to_string(), ignore_case));
        }
    }
    let words = Words {
        definitions: definitions
            .iter()
            .map(|term| (leaf_text(term), *term))
            .collect(),
    };
    for name in words.definitions.keys().filter(|name| used.contains(*name)) {
        if let Some(words) = words.of_terminal(name)? {
            keywords.entry(name).or_default().extend(words);
        }
    }

    let mut seen = HashSet::new();
    for declaration in declarations {
        let [target, exceptions @ ..] = children(declaration) else {
            continue;
        };
        let name = leaf_text(target);
        let Some(terminal) = terminals.iter_mut().find(|def| def.name.as_str() == name) else {
            return grammar_error(undefined_terminal(name));
        };
        if !used.contains(name) {
            return grammar_error(format!(
                "`%reserve {name}` has no effect, because no rule uses '{name}'."
            ));
        }
        if !seen.insert(name) {
            return grammar_error(format!("'{name}' has more than one `%reserve` line."));
        }

        let mut reserved: HashSet<Word> = keywords
            .iter()
            .filter(|(keyword, _)| **keyword != name)
            .flat_map(|(_, words)| words.iter().cloned())
            .collect();
        let allowed = exceptions
            .iter()
            .map(|exception| exception_words(exception, name, &keywords, &reserved))
            .collect::<Result<Vec<_>, _>>()?;
        for word in allowed.iter().flatten() {
            reserved.remove(word);
        }
        // Most operators cannot start a name.
        reserved.retain(|word| terminal.may_start(&word.lower()));
        if !reserved.is_empty() {
            Arc::make_mut(terminal).reserved = Some(Arc::new(Reserved::new(reserved)));
        }
    }
    Ok(())
}

/// Returns the words that `exception` allows `name` to match.
fn exception_words(
    exception: &Ast,
    name: &str,
    keywords: &HashMap<&str, Vec<Word>>,
    reserved: &HashSet<Word>,
) -> Result<Vec<Word>, SwiftletError> {
    let written = leaf_text(exception);
    if exception.tree_name() != Some("string") {
        return match keywords.get(written) {
            Some(words) if written != name => Ok(words.clone()),
            _ => grammar_error(format!(
                "`%reserve {name}` has the exception {written}, which is not a keyword. \
Keywords are terminals made only of strings, and some rule must use them."
            )),
        };
    }
    let (text, ignore_case) = parse_literal(written);
    let word = Word::new(text, ignore_case);
    if reserved.contains(&word) {
        return Ok(vec![word]);
    }
    let lower = word.lower();
    // The smallest one keeps the message the same on every run.
    let similar = reserved.iter().filter(|word| word.lower() == lower).min();
    let hint = similar.map_or_else(
        || "No rule uses it.".to_string(),
        |word| format!("Write it as the grammar does: {}.", word.display()),
    );
    grammar_error(format!(
        "`%reserve {name}` has the exception {written}, which is not a keyword. {hint}"
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reserved(words: &[(&str, bool)]) -> Reserved {
        Reserved::new(
            words
                .iter()
                .map(|(text, ignore_case)| Word::new(text.to_string(), *ignore_case)),
        )
    }

    #[test]
    fn words_of_every_length_are_found() {
        for length in [1, 2, 62, 63, 64, 65, 200] {
            let word = "a".repeat(length);
            let all = reserved(&[(&word, true), ("other", false)]);
            assert!(all.contains(&word), "{length}");
            assert!(all.contains(&word.to_uppercase()), "{length}");
            assert!(!all.contains(&format!("{word}a")), "{length}");
            assert!(!all.contains(&word[1..]), "{length}");
            assert!(all.contains("other") && !all.contains("Other"), "{length}");
        }
    }

    #[test]
    fn parts_can_differ_in_case() {
        let word = Word::new("né".into(), true)
            .join(&Word::new("x".into(), false))
            .join(&Word::new("y".into(), false));
        let all = Reserved::new([word]);
        assert!(all.contains("NÉxy") && all.contains("néxy"));
        assert!(!all.contains("néXy") && !all.contains("nexy") && !all.contains("éxy"));
    }

    #[test]
    fn words_are_the_same_after_writing_and_reading_them() {
        let all = reserved(&[("If", false), ("or", true), ("für", true)]);
        let mut writer = Writer::default();
        all.write(&mut writer);
        let mut again = Writer::default();
        writer.with_reader(|reader| Reserved::read(reader).unwrap().write(&mut again));
        assert!(writer == again);
    }
}
