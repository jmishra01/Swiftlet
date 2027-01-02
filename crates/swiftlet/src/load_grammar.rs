use std::collections::{HashMap, HashSet};
use std::sync::{Arc, LazyLock};

use crate::common::get_common_terminals;
use crate::engine::ParserEngine;
use crate::error::{GrammarError, LexerError, ParseError, SwiftletError, source_line};
use crate::grammar::{Algorithm, Precedence, Rule, create_rules};
use crate::imports::{Merged, Source, merge, unknown_built_in, unknown_grammar};
use crate::indent::Indent;
use crate::lexer::{LexerConf, RegexFlag, Symbol, TerminalDef};
use crate::parser_frontends::GrammarRules;
use crate::parser_frontends::GrammarRuntime;
use crate::recover;
use crate::reserved::reserve;
use crate::transform::{RuleCompiler, TerminalCompiler, fetch_terminals, undefined_terminal};
use crate::{ParserConfig, normalize_grammar, terminal_def};

pub(crate) static PARSER: LazyLock<Arc<GrammarRuntime>> = LazyLock::new(grammar_runtime);

pub static GRAMMAR_PARSER: LazyLock<ParserEngine> = LazyLock::new(|| {
    let tp_conf = Arc::new(ParserConfig::default().algorithm(Algorithm::CLR));
    ParserEngine::new(PARSER.clone(), tp_conf)
});

const _RE_FLAGS: &str = "imsux";

/// Ends a name or a flag only where no letter, digit or `_` follows, so that `abC` is an error
/// instead of the names `ab` and `C`.
const WORD_END: &str = "(?![_a-zA-Z0-9])";

/// Returns terminal definitions used by the grammar-language parser.
pub fn grammar_terminals() -> Vec<Arc<TerminalDef>> {
    // `?` and `!` come before the name in a definition. `?_rule` would have no meaning.
    let rule = format!(r"(\?!?|!\?|!?_?)[a-z][_a-z0-9]*{WORD_END}");
    let terminal = format!("_?[A-Z][_A-Z0-9]*{WORD_END}");
    // An `i` that starts a longer word is not the flag, so `"a"if` is `"a" if`.
    let string = format!(r#""(\\\\|\\"|\\|[^"\n])*?"(i{WORD_END})?"#);
    let regex = format!(r"/(?!/)(\\/|\\\\|[^/])*?/[{_RE_FLAGS}]*{WORD_END}");
    let except = format!("except{WORD_END}");
    let inside = format!("inside{WORD_END}");
    let terminals = vec![
        terminal_def!("_COLON", ":", 27),
        terminal_def!("_OR", r"|", 26),
        terminal_def!("_DOT", r"\.(?!\.)", RegexFlag::default(), 25),
        terminal_def!("_DOT_DOT", r"..", 24),
        terminal_def!("RULE", rule.as_str(), RegexFlag::default(), 23),
        terminal_def!("TERMINAL", terminal.as_str(), RegexFlag::default(), 22),
        terminal_def!("STRING", string.as_str(), RegexFlag::default(), 21),
        terminal_def!("REGEXP", regex.as_str(), RegexFlag::default(), 20),
        // Line breaks absorb the comments and blank lines around them.
        terminal_def!(
            "_NL_OR",
            r"(((//|#)[^\n]*)?\r?\n\s*)+\|",
            RegexFlag::default(),
            19
        ),
        terminal_def!(
            "_NL",
            r"(((//|#)[^\n]*)?\r?\n\s*)+",
            RegexFlag::default(),
            18
        ),
        terminal_def!("WS", r"[ \t]+", RegexFlag::default(), 17),
        terminal_def!("BACKSLASH", r"\\[ \t]*\r?\n", RegexFlag::default(), 16),
        terminal_def!("_TO", "->", 15),
        terminal_def!("_IGNORE", r"%ignore", 14),
        terminal_def!("_IMPORT", r"%import", 13),
        terminal_def!(
            "ASSOCIATIVITY",
            r"%(left|right)(?![a-z])",
            RegexFlag::default(),
            13
        ),
        terminal_def!("_RESERVE", r"%reserve(?![a-z])", RegexFlag::default(), 13),
        terminal_def!("_INDENT", r"%indent(?![a-z])", RegexFlag::default(), 13),
        terminal_def!("_RECOVER", r"%recover(?![a-z])", RegexFlag::default(), 13),
        // Only expected after the names in `%indent`, so it can still be the name of a rule.
        terminal_def!("_INSIDE", inside.as_str(), RegexFlag::default(), 13),
        // Only expected after `%reserve NAME`, so it can still be the name of a rule.
        terminal_def!("_EXCEPT", except.as_str(), RegexFlag::default(), 13),
        terminal_def!("NUMBER", r"[+-]?\d+", RegexFlag::default(), 12),
        terminal_def!("_TILDE", "~", RegexFlag::default(), 11),
        terminal_def!("_COMMA", ",", RegexFlag::default(), 10),
        terminal_def!("_COLON", ":", 9),
        terminal_def!("_OR", r"|", 8),
        terminal_def!("_LPAR", "(", 7),
        terminal_def!("_RPAR", ")", 6),
        terminal_def!("_LBAR", "[", 5),
        terminal_def!("_RBAR", "]", 4),
        terminal_def!("_LBRACE", "{", 3),
        terminal_def!("_RBRACE", "}", 2),
        terminal_def!("OP", r"[+*]|[?](?![a-z_])", RegexFlag::default(), 1),
    ];
    terminals
}

/// Returns grammar-language production rules.
pub fn grammar_rules() -> HashMap<Arc<Symbol>, Vec<Arc<Rule>>> {
    create_rules([
        ("start", vec!["_list", "_NL _list"]),
        ("_list", vec!["_item", "_item _list"]),
        (
            "_item",
            vec![
                "rule",
                "term",
                "ignore",
                "import",
                "grammar_import",
                "precedence",
                "reserve",
                "indent",
                "recover",
            ],
        ),
        (
            "rule",
            vec![
                "non_terminal _COLON expansions _NL",
                "non_terminal priority _COLON expansions _NL",
                "non_terminal params _COLON expansions _NL",
                "non_terminal params priority _COLON expansions _NL",
            ],
        ),
        (
            "term",
            vec![
                "terminal _COLON expansions _NL",
                "terminal priority _COLON expansions _NL",
            ],
        ),
        ("priority", vec!["_DOT NUMBER"]),
        ("params", vec!["_LBRACE _param_list _RBRACE"]),
        (
            "_param_list",
            vec!["non_terminal", "_param_list _COMMA non_terminal"],
        ),
        (
            "template_use",
            vec!["non_terminal _LBRACE _arguments _RBRACE"],
        ),
        ("_arguments", vec!["value", "_arguments _COMMA value"]),
        ("?expansions", vec!["or_expansion"]),
        ("or_expansion", vec!["_or_expansion"]),
        (
            "_or_expansion",
            vec![
                "expansion",
                "_alternatives _OR alternative",
                "_alternatives _NL_OR alternative",
            ],
        ),
        // Only next to a `|` can an alternative be empty, so `x:` is still an error.
        (
            "_alternatives",
            vec![
                "alternative",
                "_alternatives _OR alternative",
                "_alternatives _NL_OR alternative",
            ],
        ),
        ("?alternative", vec!["expansion", "empty"]),
        ("empty", vec![""]),
        ("?expansion", vec!["alias", "_expansion"]),
        (
            "alias",
            vec!["_expansion _TO non_terminal", "_TO non_terminal"],
        ),
        ("_expansion", vec!["_expansion _expr", "_expr"]),
        ("_expr", vec!["atom", "op_expansion", "repeat"]),
        ("op_expansion", vec!["atom OP"]),
        (
            "repeat",
            vec!["atom _TILDE NUMBER", "atom _TILDE NUMBER _DOT_DOT NUMBER"],
        ),
        ("?atom", vec!["pars", "maybe", "value"]),
        (
            "?value",
            vec![
                "terminal",
                "non_terminal",
                "template_use",
                "string",
                "range",
                "regex",
            ],
        ),
        ("?pars", vec!["_LPAR expansions _RPAR"]),
        ("maybe", vec!["_LBAR _or_expansion _RBAR"]),
        ("terminal", vec!["TERMINAL"]),
        ("non_terminal", vec!["RULE"]),
        ("string", vec!["STRING"]),
        ("regex", vec!["REGEXP"]),
        ("range", vec!["STRING _DOT_DOT STRING"]),
        ("_term_str", vec!["terminal", "string"]),
        ("_terminal", vec!["_term_str", "_terminal _COMMA _term_str"]),
        (
            "ignore",
            vec!["_IGNORE value _NL", "_IGNORE _LPAR _terminal _RPAR _NL"],
        ),
        (
            "import",
            vec!["_IMPORT terminal _NL", "_IMPORT _LPAR _terminal _RPAR _NL"],
        ),
        (
            "grammar_import",
            vec!["_IMPORT non_terminal _LPAR _names _RPAR _NL"],
        ),
        ("_name", vec!["terminal", "non_terminal"]),
        ("_names", vec!["_name", "_names _COMMA _name"]),
        ("_operators", vec!["_term_str", "_operators _term_str"]),
        (
            "reserve",
            vec![
                "_RESERVE terminal _NL",
                "_RESERVE terminal _EXCEPT _term_str _NL",
                "_RESERVE terminal _EXCEPT _LPAR _terminal _RPAR _NL",
            ],
        ),
        (
            "indent",
            vec![
                "_INDENT terminal terminal terminal _NL",
                "_INDENT terminal terminal terminal _INSIDE _operators _NL",
                "_INDENT terminal terminal terminal _INSIDE _LPAR _terminal _RPAR _NL",
            ],
        ),
        (
            "recover",
            vec![
                "_RECOVER _operators _NL",
                "_RECOVER _LPAR _terminal _RPAR _NL",
            ],
        ),
        (
            "precedence",
            vec![
                "ASSOCIATIVITY _operators _NL",
                "ASSOCIATIVITY _LPAR _terminal _RPAR _NL",
            ],
        ),
    ])
}

/// Creates the parser frontend used for parsing grammar definitions.
pub(crate) fn grammar_runtime() -> Arc<GrammarRuntime> {
    let parser_conf = Arc::new(GrammarRules::new(
        grammar_rules(),
        Vec::from(["WS".to_string(), "BACKSLASH".to_string()]),
    ));
    let lexer_conf = Arc::new(LexerConf::new(grammar_terminals()));

    Arc::new(GrammarRuntime::new(lexer_conf, parser_conf))
}

/// What syntax errors call each terminal of the grammar language, in the order they are listed.
const TERMINAL_LABELS: &[(&str, &str)] = &[
    ("RULE", "a rule name"),
    ("TERMINAL", "a terminal name"),
    ("STRING", "a string"),
    ("REGEXP", "a regex"),
    ("NUMBER", "a number"),
    ("_COLON", "\":\""),
    ("_DOT", "\".\""),
    ("_DOT_DOT", "\"..\""),
    ("_OR", "\"|\""),
    ("_NL_OR", "\"|\""),
    ("_TO", "\"->\""),
    ("_TILDE", "\"~\""),
    ("OP", "\"+\", \"*\", \"?\""),
    ("_COMMA", "\",\""),
    ("_LPAR", "\"(\""),
    ("_RPAR", "\")\""),
    ("_LBAR", "\"[\""),
    ("_RBAR", "\"]\""),
    ("_LBRACE", "\"{\""),
    ("_RBRACE", "\"}\""),
    ("_IGNORE", "%ignore"),
    ("_IMPORT", "%import"),
    ("_RESERVE", "%reserve"),
    ("_INDENT", "%indent"),
    ("_RECOVER", "%recover"),
    ("ASSOCIATIVITY", "%left, %right"),
    ("_EXCEPT", "`except`"),
    ("_INSIDE", "`inside`"),
    ("_NL", "the end of the line"),
];

/// Names what could have come next, given the patterns of the terminals that were expected.
fn describe_expected(patterns: &[String]) -> String {
    let terminals = grammar_terminals();
    let is_expected = |name: &str| {
        terminals
            .iter()
            .any(|def| def.name.as_str() == name && patterns.contains(&def.value))
    };
    let mut labels: Vec<&str> = Vec::new();
    for (name, label) in TERMINAL_LABELS {
        if is_expected(name) && !labels.contains(label) {
            labels.push(label);
        }
    }
    match labels.split_last() {
        None => "the end of the grammar".to_string(),
        Some((last, [])) => last.to_string(),
        Some((last, others)) => format!("{} or {last}", others.join(", ")),
    }
}

/// Says how to write an import that looks like one of Lark, such as `%import numbers.expr`.
fn import_hint(line: &str) -> Option<String> {
    let import = line.trim_start().strip_prefix("%import")?;
    let import = import.split("//").next()?.split('#').next()?;
    let (import, renamed) = match import.split_once("->") {
        Some((import, _)) => (import.trim(), true),
        None => (import.trim(), false),
    };
    let import = import.strip_prefix('.').unwrap_or(import);
    let is_name = |c: char| c.is_ascii_alphanumeric() || c == '_';
    let (grammar, names) = import.split_at(import.find(|c| !is_name(c))?);
    // Another dot is a path such as `folder.numbers`, which has no equivalent.
    let names = names.trim_start();
    let names = names.strip_prefix('.').unwrap_or(names);
    if !names.chars().all(|c| is_name(c) || " \t(,)".contains(c)) {
        return None;
    }
    let is_path = names
        .find('(')
        .is_some_and(|end| !names[..end].trim().is_empty());
    let names: Vec<&str> = names
        .split(|c| !is_name(c))
        .filter(|name| !name.is_empty())
        .collect();
    if names.is_empty() || is_path || !grammar.starts_with(|c: char| c.is_ascii_lowercase()) {
        return None;
    }
    let names = names.join(", ");
    let hint = if grammar == "common" {
        format!("To import a built-in terminal, write `%import ({names})`.")
    } else {
        format!("To import from another grammar, write `%import {grammar} ({names})`.")
    };
    let rename = if renamed {
        " Imports cannot be renamed."
    } else {
        ""
    };
    Some(format!("\nHint: {hint}{rename}"))
}

/// Words a syntax error in grammar text without the patterns of the grammar language.
fn syntax_error(error: SwiftletError) -> SwiftletError {
    let message = match &error {
        SwiftletError::Parse(ParseError::FailedToParse {
            line,
            column,
            expected,
            text,
            caret,
            ..
        })
        | SwiftletError::Lexer(LexerError::Tokenization {
            line,
            column,
            expected,
            text,
            caret,
            ..
        }) => {
            let source = source_line(text, *line);
            format!(
                "Syntax error at line {line}, column {column}. Expected {}.\n{source}\n{caret}{}",
                describe_expected(expected),
                import_hint(source).unwrap_or_default()
            )
        }
        _ => error.to_string(),
    };
    GrammarError::Parse(message).into()
}

/// Rejects `%left` and `%right` terminals that cannot have an effect, which are likely typos.
fn check_precedence(
    precedence: &HashMap<Arc<Symbol>, Precedence>,
    rules: &HashMap<Arc<Symbol>, Vec<Arc<Rule>>>,
    defined: &HashSet<&Arc<Symbol>>,
) -> Result<(), SwiftletError> {
    let used: HashSet<&Arc<Symbol>> = rules
        .values()
        .flatten()
        .flat_map(|rule| &rule.expansion)
        .collect();
    // The smallest name keeps the message the same on every run.
    let Some(symbol) = precedence
        .keys()
        .filter(|name| !used.contains(name))
        .min_by_key(|name| name.as_str())
    else {
        return Ok(());
    };
    let name = symbol.as_str();
    Err(GrammarError::Parse(if defined.contains(symbol) {
        format!("'{name}' has a precedence, but no rule uses it.")
    } else {
        undefined_terminal(name)
    })
    .into())
}

/// Parses grammar text and transforms it into a runnable parser frontend.
pub fn load_grammar(grammar: &str) -> Result<Arc<GrammarRuntime>, SwiftletError> {
    let merged = parse_grammar(grammar, &mut |name| Err(unknown_grammar(name)))?;
    compile_grammar(&merged, None)
}

/// Returns the syntax tree of a grammar, with what it imports from others. `source` returns their
/// texts.
pub(crate) fn parse_grammar(grammar: &str, source: &mut Source) -> Result<Merged, SwiftletError> {
    let parse = |grammar: &str| GRAMMAR_PARSER.parse(grammar).map_err(syntax_error);
    merge(parse(grammar)?, source, &|grammar| {
        parse(&normalize_grammar(grammar))
    })
}

/// Creates the rules and terminals of a grammar from its syntax tree. `placeholders` is for parsers
/// with `maybe_placeholders`, and tells whether they keep all tokens.
pub(crate) fn compile_grammar(
    Merged { tree, origins }: &Merged,
    placeholders: Option<bool>,
) -> Result<Arc<GrammarRuntime>, SwiftletError> {
    let common_terminals = get_common_terminals();
    let mut known_terminals: HashMap<String, Arc<TerminalDef>> = HashMap::new();
    let mut imported = Vec::new();
    for import in tree.iter_trees("import") {
        for name in fetch_terminals(import) {
            let Some(terminal) = common_terminals.get(&name) else {
                return Err(unknown_built_in(&name));
            };
            if known_terminals.insert(name, terminal.clone()).is_none() {
                imported.push(terminal.clone());
            }
        }
    }

    let terms: Vec<_> = tree.iter_trees("term").collect();
    let mut terminals = TerminalCompiler::new(terms.clone(), known_terminals)
        .with_origins(origins.clone())
        .compile()?;
    terminals.extend(imported);

    // Built-in terminals may be ignored without importing them first.
    for ignored in tree
        .iter_trees("ignore")
        .flat_map(|ignore| ignore.iter_trees("terminal"))
        .flat_map(fetch_terminals)
    {
        if terminals.iter().any(|def| def.name.as_str() == ignored) {
            continue;
        }
        match common_terminals.get(&ignored) {
            Some(terminal) => terminals.push(terminal.clone()),
            None => return Err(GrammarError::Parse(undefined_terminal(&ignored)).into()),
        }
    }

    let indent_lines: Vec<_> = tree.iter_trees("indent").collect();
    let mut indent = Indent::declare(&indent_lines, &mut terminals)?;

    let rules: Vec<_> = tree.iter_trees("rule").collect();
    if rules.is_empty() {
        return Err(GrammarError::Parse(
            "grammar does not contain any rule definitions".to_string(),
        )
        .into());
    }

    let declarations: Vec<_> = tree.iter_trees("precedence").collect();
    let mut compiler = RuleCompiler::new(&terminals)
        .with_origins(origins.clone())
        .with_placeholders(placeholders);
    if !declarations.is_empty() {
        compiler.expect_precedence();
    }
    compiler.compile(&rules)?;

    let mut ignores = Vec::new();
    for ignored in tree
        .iter_trees("ignore")
        .flat_map(|ignore| ignore.children().unwrap_or_default())
    {
        if ignored.tree_name() == Some("terminal") {
            ignores.extend(fetch_terminals(ignored));
        } else if let Some(symbol) = compiler.anonymous_terminal(ignored)? {
            ignores.push(symbol.get_value());
        }
    }

    let precedence = compiler.precedence(&declarations)?;
    if let Some(indent) = &mut indent {
        indent.add_brackets(indent_lines[0], &mut compiler)?;
    }
    let recover_lines: Vec<_> = tree.iter_trees("recover").collect();
    let recover = recover::read(&recover_lines, &mut compiler)?;

    let rules = compiler.get_grammar()?;
    terminals.extend(compiler.get_terminal());
    for (order, terminal) in terminals.iter_mut().enumerate() {
        Arc::make_mut(terminal).order = order;
    }

    let defined: HashSet<&Arc<Symbol>> = terminals.iter().map(|def| def.get_name()).collect();
    for symbol in rules.values().flatten().flat_map(|rule| &rule.expansion) {
        if symbol.is_terminal() && !defined.contains(symbol) {
            return Err(GrammarError::Parse(undefined_terminal(symbol.as_str())).into());
        }
    }

    check_precedence(&precedence, &rules, &defined)?;
    if let Some(indent) = &indent {
        indent.check(&rules, &ignores, &terminals, &compiler)?;
    }
    recover::check(&recover, &rules, &terminals, &compiler)?;

    let declarations: Vec<_> = tree.iter_trees("reserve").collect();
    reserve(
        &declarations,
        &terms,
        compiler.strings(),
        &rules,
        &mut terminals,
    )?;

    terminals.sort_by(|first, second| {
        second
            .priority
            .cmp(&first.priority)
            .then(second.max_width.cmp(&first.max_width))
            .then(second.min_width.cmp(&first.min_width))
            .then(second.value.len().cmp(&first.value.len()))
    });
    terminals.dedup_by(|first, second| {
        first.get_name() == second.get_name()
            && first.value == second.value
            && first.priority == second.priority
            && first.max_width == second.max_width
            && first.min_width == second.min_width
    });

    let parser_conf = GrammarRules::new(rules, ignores)
        .with_precedence(precedence)
        .with_indent(indent)
        .with_recover(recover);
    let parser_conf = Arc::new(parser_conf);
    let lexer_conf = Arc::new(LexerConf::new(terminals));

    Ok(Arc::new(GrammarRuntime::new(lexer_conf, parser_conf)))
}

#[cfg(test)]
mod tests {
    use super::*;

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

    macro_rules! make_test_case {
        ($fn_name:ident, $grammar:expr, $left: expr) => {
            #[test]
            fn $fn_name() {
                let text = normalize_grammar($grammar);
                let left = $left;
                if let Ok(ast) = GRAMMAR_PARSER.parse(&text) {
                    let right = ast.inline_text();
                    assert_eq!(left, right);
                } else {
                    panic!("Failed to generate AST.");
                }
            }
        };
    }

    make_test_case!(
        test_single_word,
        r#"
        start: T
        T: "expr"
        "#,
        r#"Tree("start", [Tree("rule", [Tree("non_terminal", [Token(RULE, "start")]), Tree("or_expansion", [Tree("terminal", [Token(TERMINAL, "T")])])]), Tree("term", [Tree("terminal", [Token(TERMINAL, "T")]), Tree("or_expansion", [Tree("string", [Token(STRING, ""expr"")])])])])"#
    );

    make_test_case!(
        test_string_double_quotes,
        r#"
        start: T
        T: "ex\"pr"
        "#,
        r#"Tree("start", [Tree("rule", [Tree("non_terminal", [Token(RULE, "start")]), Tree("or_expansion", [Tree("terminal", [Token(TERMINAL, "T")])])]), Tree("term", [Tree("terminal", [Token(TERMINAL, "T")]), Tree("or_expansion", [Tree("string", [Token(STRING, ""ex\"pr"")])])])])"#
    );

    make_test_case!(
        test_ws_ignore,
        r#"
        start: T
        T: "a"
        %import WS
        %ignore WS
        "#,
        r#"Tree("start", [Tree("rule", [Tree("non_terminal", [Token(RULE, "start")]), Tree("or_expansion", [Tree("terminal", [Token(TERMINAL, "T")])])]), Tree("term", [Tree("terminal", [Token(TERMINAL, "T")]), Tree("or_expansion", [Tree("string", [Token(STRING, ""a"")])])]), Tree("import", [Tree("terminal", [Token(TERMINAL, "WS")])]), Tree("ignore", [Tree("terminal", [Token(TERMINAL, "WS")])])])"#
    );

    make_test_case!(
        test_abbab,
        r#"
        s: e
        e: e t
            | t
        t: t "a"
            | "b"
        "#,
        r#"Tree("start", [Tree("rule", [Tree("non_terminal", [Token(RULE, "s")]), Tree("or_expansion", [Tree("non_terminal", [Token(RULE, "e")])])]), Tree("rule", [Tree("non_terminal", [Token(RULE, "e")]), Tree("or_expansion", [Tree("expansion", [Tree("non_terminal", [Token(RULE, "e")]), Tree("non_terminal", [Token(RULE, "t")])]), Tree("non_terminal", [Token(RULE, "t")])])]), Tree("rule", [Tree("non_terminal", [Token(RULE, "t")]), Tree("or_expansion", [Tree("expansion", [Tree("non_terminal", [Token(RULE, "t")]), Tree("string", [Token(STRING, ""a"")])]), Tree("string", [Token(STRING, ""b"")])])])])"#
    );

    make_test_case!(
        test_priority,
        r#"
        s: e
        ?e: t
        t: "hello"
        "#,
        r#"Tree("start", [Tree("rule", [Tree("non_terminal", [Token(RULE, "s")]), Tree("or_expansion", [Tree("non_terminal", [Token(RULE, "e")])])]), Tree("rule", [Tree("non_terminal", [Token(RULE, "?e")]), Tree("or_expansion", [Tree("non_terminal", [Token(RULE, "t")])])]), Tree("rule", [Tree("non_terminal", [Token(RULE, "t")]), Tree("or_expansion", [Tree("string", [Token(STRING, ""hello"")])])])])"#
    );

    make_test_case!(
        test_terminal_priority,
        r#"
        start: KEYWORD
        KEYWORD.10: "select"
        "#,
        r#"Tree("start", [Tree("rule", [Tree("non_terminal", [Token(RULE, "start")]), Tree("or_expansion", [Tree("terminal", [Token(TERMINAL, "KEYWORD")])])]), Tree("term", [Tree("terminal", [Token(TERMINAL, "KEYWORD")]), Tree("priority", [Token(NUMBER, "10")]), Tree("or_expansion", [Tree("string", [Token(STRING, ""select"")])])])])"#
    );

    make_test_case!(
        test_addition_range,
        r#"
        s: e
        e: e "+" t
        t: "0".."9"
        "#,
        r#"Tree("start", [Tree("rule", [Tree("non_terminal", [Token(RULE, "s")]), Tree("or_expansion", [Tree("non_terminal", [Token(RULE, "e")])])]), Tree("rule", [Tree("non_terminal", [Token(RULE, "e")]), Tree("or_expansion", [Tree("expansion", [Tree("non_terminal", [Token(RULE, "e")]), Tree("string", [Token(STRING, ""+"")]), Tree("non_terminal", [Token(RULE, "t")])])])]), Tree("rule", [Tree("non_terminal", [Token(RULE, "t")]), Tree("or_expansion", [Tree("range", [Token(STRING, ""0""), Token(STRING, ""9"")])])])])"#
    );

    make_test_case!(
        test_to_add,
        r#"
        s: e
        e: e "+" t -> add
        t: "0".."9"
        "#,
        r#"Tree("start", [Tree("rule", [Tree("non_terminal", [Token(RULE, "s")]), Tree("or_expansion", [Tree("non_terminal", [Token(RULE, "e")])])]), Tree("rule", [Tree("non_terminal", [Token(RULE, "e")]), Tree("or_expansion", [Tree("alias", [Tree("non_terminal", [Token(RULE, "e")]), Tree("string", [Token(STRING, ""+"")]), Tree("non_terminal", [Token(RULE, "t")]), Tree("non_terminal", [Token(RULE, "add")])])])]), Tree("rule", [Tree("non_terminal", [Token(RULE, "t")]), Tree("or_expansion", [Tree("range", [Token(STRING, ""0""), Token(STRING, ""9"")])])])])"#
    );

    make_test_case!(
        test_to_add_sub,
        r#"
        s: e
        e: e "+" t -> add
            | e "-" t -> sub
            | t
        t: "0".."9"
        "#,
        r#"Tree("start", [Tree("rule", [Tree("non_terminal", [Token(RULE, "s")]), Tree("or_expansion", [Tree("non_terminal", [Token(RULE, "e")])])]), Tree("rule", [Tree("non_terminal", [Token(RULE, "e")]), Tree("or_expansion", [Tree("alias", [Tree("non_terminal", [Token(RULE, "e")]), Tree("string", [Token(STRING, ""+"")]), Tree("non_terminal", [Token(RULE, "t")]), Tree("non_terminal", [Token(RULE, "add")])]), Tree("alias", [Tree("non_terminal", [Token(RULE, "e")]), Tree("string", [Token(STRING, ""-"")]), Tree("non_terminal", [Token(RULE, "t")]), Tree("non_terminal", [Token(RULE, "sub")])]), Tree("non_terminal", [Token(RULE, "t")])])]), Tree("rule", [Tree("non_terminal", [Token(RULE, "t")]), Tree("or_expansion", [Tree("range", [Token(STRING, ""0""), Token(STRING, ""9"")])])])])"#
    );

    make_test_case!(
        test_optional_with_or,
        r#"
        s: e
        e: (e ("+" | "-"))? t
        t: "0".."9"
        "#,
        r#"Tree("start", [Tree("rule", [Tree("non_terminal", [Token(RULE, "s")]), Tree("or_expansion", [Tree("non_terminal", [Token(RULE, "e")])])]), Tree("rule", [Tree("non_terminal", [Token(RULE, "e")]), Tree("or_expansion", [Tree("expansion", [Tree("op_expansion", [Tree("or_expansion", [Tree("expansion", [Tree("non_terminal", [Token(RULE, "e")]), Tree("or_expansion", [Tree("string", [Token(STRING, ""+"")]), Tree("string", [Token(STRING, ""-"")])])])]), Token(OP, "?")]), Tree("non_terminal", [Token(RULE, "t")])])])]), Tree("rule", [Tree("non_terminal", [Token(RULE, "t")]), Tree("or_expansion", [Tree("range", [Token(STRING, ""0""), Token(STRING, ""9"")])])])])"#
    );

    make_test_case!(
        test_import_and_comment,
        r#"
        s: e
        e: (e ("+" | "-"))? t
        t: INT
        %import (WS, INT)
        %ignore WS
        "#,
        r#"Tree("start", [Tree("rule", [Tree("non_terminal", [Token(RULE, "s")]), Tree("or_expansion", [Tree("non_terminal", [Token(RULE, "e")])])]), Tree("rule", [Tree("non_terminal", [Token(RULE, "e")]), Tree("or_expansion", [Tree("expansion", [Tree("op_expansion", [Tree("or_expansion", [Tree("expansion", [Tree("non_terminal", [Token(RULE, "e")]), Tree("or_expansion", [Tree("string", [Token(STRING, ""+"")]), Tree("string", [Token(STRING, ""-"")])])])]), Token(OP, "?")]), Tree("non_terminal", [Token(RULE, "t")])])])]), Tree("rule", [Tree("non_terminal", [Token(RULE, "t")]), Tree("or_expansion", [Tree("terminal", [Token(TERMINAL, "INT")])])]), Tree("import", [Tree("terminal", [Token(TERMINAL, "WS")]), Tree("terminal", [Token(TERMINAL, "INT")])]), Tree("ignore", [Tree("terminal", [Token(TERMINAL, "WS")])])])"#
    );

    make_test_case!(
        test_calculate,
        r#"
        s: e
        e: (e ("+" | "-"))? t
        t: (t ("*" | "\"))? d
        d: "(" e ")" | v
        v: INT
        %import (WS, INT)
        %ignore WS
        "#,
        r#"Tree("start", [Tree("rule", [Tree("non_terminal", [Token(RULE, "s")]), Tree("or_expansion", [Tree("non_terminal", [Token(RULE, "e")])])]), Tree("rule", [Tree("non_terminal", [Token(RULE, "e")]), Tree("or_expansion", [Tree("expansion", [Tree("op_expansion", [Tree("or_expansion", [Tree("expansion", [Tree("non_terminal", [Token(RULE, "e")]), Tree("or_expansion", [Tree("string", [Token(STRING, ""+"")]), Tree("string", [Token(STRING, ""-"")])])])]), Token(OP, "?")]), Tree("non_terminal", [Token(RULE, "t")])])])]), Tree("rule", [Tree("non_terminal", [Token(RULE, "t")]), Tree("or_expansion", [Tree("expansion", [Tree("op_expansion", [Tree("or_expansion", [Tree("expansion", [Tree("non_terminal", [Token(RULE, "t")]), Tree("or_expansion", [Tree("string", [Token(STRING, ""*"")]), Tree("string", [Token(STRING, ""\"")])])])]), Token(OP, "?")]), Tree("non_terminal", [Token(RULE, "d")])])])]), Tree("rule", [Tree("non_terminal", [Token(RULE, "d")]), Tree("or_expansion", [Tree("expansion", [Tree("string", [Token(STRING, ""("")]), Tree("non_terminal", [Token(RULE, "e")]), Tree("string", [Token(STRING, "")"")])]), Tree("non_terminal", [Token(RULE, "v")])])]), Tree("rule", [Tree("non_terminal", [Token(RULE, "v")]), Tree("or_expansion", [Tree("terminal", [Token(TERMINAL, "INT")])])]), Tree("import", [Tree("terminal", [Token(TERMINAL, "WS")]), Tree("terminal", [Token(TERMINAL, "INT")])]), Tree("ignore", [Tree("terminal", [Token(TERMINAL, "WS")])])])"#
    );

    #[test]
    fn every_terminal_of_a_syntax_error_has_a_label() {
        for terminal in grammar_terminals() {
            let name = terminal.name.as_str();
            // Ignored text is never expected.
            if name != "WS" && name != "BACKSLASH" {
                assert!(
                    TERMINAL_LABELS.iter().any(|(other, _)| *other == name),
                    "{name} has no label"
                );
            }
        }
    }

    #[test]
    fn imports_written_as_in_lark_get_a_hint() {
        let numbers = "To import from another grammar, write `%import numbers (expr)`.";
        let several = "To import from another grammar, write `%import numbers (expr, INT)`.";
        let built_in = "To import a built-in terminal, write `%import (INT)`.";
        for (import, hint) in [
            ("numbers.expr", numbers),
            (".numbers.expr  // as in Lark", numbers),
            (".numbers (expr)", numbers),
            ("numbers expr", numbers),
            ("numbers.(expr, INT)", several),
            (".numbers (expr, INT)", several),
            ("common.INT", built_in),
        ] {
            let error = load_grammar(&format!("start: expr\n%import {import}\n")).err();
            let error = error.expect("should be an error").to_string();
            assert!(error.ends_with(&format!("^\nHint: {hint}")), "{error}");
        }
        for (import, hint) in [
            ("numbers.expr -> sum", numbers),
            ("common.INT -> NUM", built_in),
        ] {
            let error = load_grammar(&format!("start: expr\n%import {import}")).err();
            let hint = format!("Hint: {hint} Imports cannot be renamed.");
            assert!(
                error
                    .expect("should be an error")
                    .to_string()
                    .ends_with(&hint)
            );
        }
        // There is nothing good to suggest for these.
        for import in [
            "folder.numbers.expr",
            "folder.numbers (expr)",
            "numbers",
            "numbers ()",
            "+",
        ] {
            let error = load_grammar(&format!("start: expr\n%import {import}")).err();
            let error = error.expect("should be an error").to_string();
            assert!(!error.contains("Hint"), "{error}");
        }
    }

    #[test]
    fn syntax_errors_name_what_was_expected() {
        let error = load_grammar("start:\n  \"a\"").err().unwrap();
        assert_eq!(
            error.to_string(),
            "Failed to parse grammar: Syntax error at line 1, column 7. \
Expected a rule name, a terminal name, a string, a regex, \"|\", \"->\", \"(\" or \"[\".\nstart:\n      ^"
        );
    }

    #[test]
    fn text_that_no_terminal_matches_is_a_syntax_error() {
        // No terminal matches `Foo` or `@`.
        for grammar in ["start: Foo", "start: @"] {
            assert_eq!(
                load_grammar(grammar).err().unwrap().to_string(),
                format!(
                    "Failed to parse grammar: Syntax error at line 1, column 8. \
Expected a rule name, a terminal name, a string, a regex, \"|\", \"->\", \"(\" or \"[\".\n{grammar}\n       ^"
                )
            );
        }
    }

    #[test]
    fn load_grammar_returns_error_instead_of_panicking_for_invalid_grammar() {
        let result = load_grammar("start T");
        assert!(matches!(
            result,
            Err(SwiftletError::Grammar(GrammarError::Parse(_)))
        ));
    }
}
