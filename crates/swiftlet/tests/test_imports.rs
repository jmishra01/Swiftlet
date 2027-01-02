//! Imports from other grammars, as in `%import numbers (INT, expr)`. What needs no files is in
//! `tests/grammar/grammar_imports.json`, for all languages.

use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;
use swiftlet::error::SwiftletError;
use swiftlet::{Algorithm, ParserConfig, Swiftlet};

/// A new folder with these files, which is removed again at the end.
struct Folder(PathBuf);

impl Folder {
    fn new(name: &str, files: &[(&str, &str)]) -> Self {
        let folder = std::env::temp_dir().join(format!("swiftlet_{name}_{}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        for (file, text) in files {
            fs::write(folder.join(file), text).unwrap();
        }
        Self(folder)
    }

    fn load(&self, file: &str) -> Result<Swiftlet, SwiftletError> {
        Swiftlet::from_file(self.0.join(file).to_str().unwrap())
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn message(result: Result<Swiftlet, SwiftletError>) -> String {
    result.err().expect("should be an error").to_string()
}

#[test]
fn files_are_found_next_to_the_grammar() {
    let folder = Folder::new(
        "found",
        &[
            ("main.txt", "start: \"print\" sum\n%import numbers (sum)"),
            (
                "numbers.gmr",
                "\u{feff}\n\nsum: n (\"+\" n)*\r\n%import digits (n)\r\n",
            ),
            ("digits.g", "n: INT // the last line\n%import INT"),
        ],
    );
    let swiftlet = folder.load("main.txt").unwrap();
    let tree = swiftlet.parser(ParserConfig::default()).parse("print1+22");
    let tree = tree.unwrap();
    let names: Vec<_> = tree.iter_trees("digits__n").collect();
    assert_eq!(names.len(), 2);
}

#[test]
fn both_extensions_are_found_but_not_at_once() {
    let main = ("main.txt", "start: x\n%import other (x)");
    for (name, file) in [("short", "other.g"), ("long", "other.gmr")] {
        let folder = Folder::new(name, &[main, (file, "x: \"a\"")]);
        assert!(folder.load("main.txt").is_ok());
    }
    let folder = Folder::new(
        "both",
        &[main, ("other.g", "x: \"a\""), ("other.gmr", "x: \"b\"")],
    );
    let error = message(folder.load("main.txt"));
    assert!(error.contains("there are two files for it"), "{error}");
}

#[test]
fn missing_files_are_reported_with_their_path() {
    let main = ("main.gmr", "start: x\n%import other (x)");
    let folder = Folder::new("missing", &[main]);
    let error = message(folder.load("main.gmr"));
    for part in ["there is no file", "other.g`", "other.gmr`"] {
        assert!(error.contains(part), "{error}");
    }
    assert!(!error.contains("Rename"), "{error}");
    // Lark has another extension.
    let folder = Folder::new("lark", &[main, ("other.lark", "x: \"a\"")]);
    let error = message(folder.load("main.gmr"));
    assert!(error.contains("other.lark` to use it."), "{error}");
    let folder = Folder::new(
        "common",
        &[("main.gmr", "start: INT\n%import common (INT)")],
    );
    assert!(message(folder.load("main.gmr")).contains("`%import (INT, WS)`"));
}

#[test]
fn a_file_that_imports_itself_is_a_circle() {
    let folder = Folder::new(
        "circle",
        &[("main.gmr", "start: x\nx: \"a\"\n%import main (x)")],
    );
    let expected = "Grammars cannot import each other in a circle: 'main' imports 'main'.";
    assert!(message(folder.load("main.gmr")).contains(expected));
}

#[test]
fn from_str_finds_no_files() {
    let error = message(Swiftlet::from_str("start: x\n%import other (x)"));
    assert!(error.contains("it was not given"), "{error}");
}

#[test]
fn imports_can_come_in_a_map() {
    let imports = HashMap::from([("other".to_string(), "x: \"a\"".to_string())]);
    let grammar = "start: x\n%import other (x)";
    assert!(Swiftlet::from_str_with_imports(grammar, &imports).is_ok());
}

/// Small deterministic generator (xorshift), so the tests need no extra dependency.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }

    fn pick<'a>(&mut self, items: &[&'a str]) -> &'a str {
        items[self.below(items.len())]
    }
}

const MAIN: &str = "";

/// What a random definition contains: text that stays as it is, and names of other definitions.
enum Part {
    Text(&'static str),
    Use(usize),
}

struct Definition {
    grammar: &'static str,
    name: &'static str,
    is_rule: bool,
    alternatives: Vec<Vec<Part>>,
}

/// The name that the result has for definitions that are not listed. A grammar cannot contain
/// terminals such as `first__T`, so a single text has other names for them.
fn in_one_text(definition: &Definition, listed: bool) -> String {
    let Definition { grammar, name, .. } = definition;
    match (listed || *grammar == MAIN, definition.is_rule) {
        (true, _) => name.to_string(),
        (false, true) => format!("{grammar}__{name}"),
        (false, false) => format!("{}__{name}", grammar.to_uppercase()),
    }
}

fn write(definition: &Definition, name: &str, name_of: impl Fn(usize) -> String) -> String {
    let alternatives = definition.alternatives.iter().map(|parts| {
        let parts = parts.iter().map(|part| match part {
            Part::Text(text) => text.to_string(),
            Part::Use(index) => name_of(*index),
        });
        parts.collect::<Vec<_>>().join(" ")
    });
    format!("{name}: {}\n", alternatives.collect::<Vec<_>>().join(" | "))
}

/// Importing gives the same trees and errors as one text with all the definitions in it.
#[test]
fn imports_are_the_same_as_one_grammar() {
    let mut rng = Rng(0x1357_9bdf_0246_8ace);
    let mut texts = vec![String::new()];
    for index in 0..121 {
        texts.extend(["a", "b", "c"].map(|next| format!("{}{next}", texts[index])));
    }
    let (mut grammars, mut parsed, mut hidden) = (0, 0, 0);
    for _ in 0..1500 {
        // `second` imports from `first`, and the main grammar from both.
        let mut definitions: Vec<Definition> = Vec::new();
        for (grammar, name, is_rule) in [
            ("first", "T", false),
            ("first", "x", true),
            ("first", "y", true),
            ("second", "U", false),
            ("second", "x", true),
            ("second", "z", true),
            (MAIN, "w", true),
            (MAIN, "start", true),
        ] {
            let others = definitions.len();
            let alternatives = (0..1 + rng.below(2)).map(|_| {
                let parts = (0..1 + rng.below(2)).map(|_| {
                    let index = if others == 0 { 0 } else { rng.below(others) };
                    if is_rule && rng.below(3) > 0 {
                        Part::Use(index)
                    } else {
                        Part::Text(rng.pick(&["\"a\"", "\"b\"", "\"c\"", "\"a\"?  \"b\""]))
                    }
                });
                parts.collect()
            });
            let alternatives = alternatives.collect();
            definitions.push(Definition {
                grammar,
                name,
                is_rule,
                alternatives,
            });
        }
        // The same name can come from only one grammar, so drop those that use both.
        let uses = |grammar: &str| {
            let users = definitions
                .iter()
                .filter(move |user| user.grammar == grammar);
            let parts = users.flat_map(|user| user.alternatives.iter().flatten());
            let mut used: Vec<usize> = parts
                .filter_map(|part| match part {
                    Part::Use(index) if definitions[*index].grammar != grammar => Some(*index),
                    _ => None,
                })
                .collect();
            used.sort_unstable();
            used.dedup();
            used
        };
        let listed = uses(MAIN);
        let in_second = uses("second");
        let both_x = listed.contains(&1) && listed.contains(&4);
        if listed.is_empty() || both_x || in_second.contains(&1) {
            continue;
        }

        let imports = |used: &[usize]| {
            let mut lines = String::new();
            for grammar in ["first", "second"] {
                let names = used.iter().map(|index| &definitions[*index]);
                let names = names.filter(|other| other.grammar == grammar);
                let names: Vec<_> = names.map(|other| other.name).collect();
                if !names.is_empty() {
                    lines += &format!("%import {grammar} ({})\n", names.join(", "));
                }
            }
            lines
        };
        let text_of = |grammar: &str| {
            let own = definitions.iter().filter(|other| other.grammar == grammar);
            own.map(|other| {
                write(other, other.name, |index| {
                    definitions[index].name.to_string()
                })
            })
            .collect::<String>()
        };
        let main = text_of(MAIN) + &imports(&listed);
        let first = text_of("first");
        let second = text_of("second") + &imports(&in_second);

        // What is needed, found in another way: the definitions only use those before them.
        let mut needed: Vec<bool> = (0..definitions.len()).map(|index| index >= 6).collect();
        for index in (0..definitions.len())
            .rev()
            .filter(|index| *index != usize::MAX)
        {
            if needed[index] {
                for part in definitions[index].alternatives.iter().flatten() {
                    if let Part::Use(other) = part {
                        needed[*other] = true;
                    }
                }
            }
        }
        let name_of = |index: usize| in_one_text(&definitions[index], listed.contains(&index));
        let order = (6..8).chain(0..6).filter(|index| needed[*index]);
        let single: String = order
            .map(|index| write(&definitions[index], &name_of(index), name_of))
            .collect();

        let given = [("first", first.as_str()), ("second", second.as_str())];
        let imported = Swiftlet::from_str_with_imports(&main, given);
        let single_loaded = Swiftlet::from_str(&single);
        let (imported, single_loaded) = match (imported, single_loaded) {
            (Ok(imported), Ok(single)) => (imported, single),
            (Err(_), Err(_)) => continue,
            (imported, single_loaded) => panic!(
                "{:?} {:?}\n{main}\n{first}\n{second}\n{single}",
                imported.err(),
                single_loaded.err()
            ),
        };
        grammars += 1;
        for algorithm in [Algorithm::Earley, Algorithm::CLR, Algorithm::LALR] {
            let config = ParserConfig::default().algorithm(algorithm);
            let parsers = [&imported, &single_loaded].map(|one| one.parser(config.clone()));
            let [is_ok, expected] = [0, 1].map(|index| parsers[index].check().is_ok());
            assert_eq!(is_ok, expected, "{main}\n{first}\n{second}\n{single}");
            for text in &texts {
                let [found, expected] = [0, 1].map(|index| {
                    parsers[index]
                        .parse(text)
                        .ok()
                        .map(|tree| tree.inline_text())
                });
                let found = found.map(|tree| {
                    hidden += usize::from(tree.contains("__"));
                    tree.replace("first__T", "FIRST__T")
                        .replace("second__U", "SECOND__U")
                });
                assert_eq!(
                    found, expected,
                    "{text}\n{main}\n{first}\n{second}\n{single}"
                );
                parsed += usize::from(expected.is_some());
            }
        }
    }
    assert!(
        grammars > 300 && parsed > 3000 && hidden > 1000,
        "{grammars} {parsed} {hidden}"
    );
}
