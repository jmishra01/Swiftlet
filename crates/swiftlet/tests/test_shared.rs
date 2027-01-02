//! Runs the cases in `tests/grammar`, which the Python and npm packages run as well.

use serde_json::{Value, json};
use std::path::Path;
use swiftlet::error::{ParseError, SwiftletError};
use swiftlet::{Algorithm, Ambiguity, Ast, Parser, ParserConfig, Swiftlet, line_column};

const KEYS: [&str; 11] = [
    "name",
    "grammar",
    "imports",
    "start",
    "ambiguity",
    "keep_all_tokens",
    "maybe_placeholders",
    "algorithms",
    "conflicts",
    "texts",
    "grammar_error",
];

fn run(case: &Value) {
    // A misspelled key would be ignored in silence.
    for key in case.as_object().unwrap().keys() {
        assert!(KEYS.contains(&key.as_str()), "unknown key {key:?}");
    }
    let grammar = lines(&case["grammar"]);
    let algorithms = match &case["algorithms"] {
        Value::Null => vec!["earley", "clr", "lalr"],
        names => strings(names.as_array().unwrap()),
    };
    let conflicts = case["conflicts"]
        .as_array()
        .map_or(Vec::new(), |names| strings(names));

    for name in algorithms {
        let parser = create(&grammar, name, case);
        if let Some(message) = case["grammar_error"].as_str() {
            let error = parser.err().expect("the grammar should be rejected");
            assert!(error.to_string().contains(message), "{name}: {error}");
            continue;
        }
        let parser = parser.unwrap();
        let has_conflict = matches!(
            parser.check(),
            Err(SwiftletError::Parse(ParseError::Conflict { .. }))
        );
        assert_eq!(has_conflict, conflicts.contains(&name), "{name}: conflict");
        if has_conflict {
            continue;
        }
        for text in case["texts"].as_array().unwrap() {
            check_text(&parser, name, text);
        }
    }
}

/// Returns a grammar that is written as a string or as a list of lines.
fn lines(grammar: &Value) -> String {
    match grammar {
        Value::Array(lines) => strings(lines).join("\n"),
        grammar => grammar.as_str().unwrap().to_string(),
    }
}

fn strings(values: &[Value]) -> Vec<&str> {
    values.iter().map(|value| value.as_str().unwrap()).collect()
}

fn create(grammar: &str, algorithm: &str, case: &Value) -> Result<Parser, SwiftletError> {
    let mut config = ParserConfig::default().algorithm(match algorithm {
        "earley" => Algorithm::Earley,
        "clr" => Algorithm::CLR,
        "lalr" => Algorithm::LALR,
        _ => panic!("unknown algorithm {algorithm:?}"),
    });
    if let Some(start) = case["start"].as_str() {
        config = config.start(start.to_string());
    }
    if let Some(ambiguity) = case["ambiguity"].as_str() {
        assert_eq!(ambiguity, "explicit");
        config = config.ambiguity(Ambiguity::Explicit);
    }
    if let Some(keeps) = case["keep_all_tokens"].as_bool() {
        config = config.keep_all_tokens(keeps);
    }
    if let Some(placeholders) = case["maybe_placeholders"].as_bool() {
        config = config.maybe_placeholders(placeholders);
    }
    let imports = case["imports"].as_object().into_iter().flatten();
    let imports = imports.map(|(name, grammar)| (name, lines(grammar)));
    let parser = Swiftlet::from_str_with_imports(grammar, imports)?.parser(config);
    match parser.check() {
        // The texts that avoid it still parse.
        Ok(()) | Err(SwiftletError::Parse(ParseError::Conflict { .. })) => Ok(parser),
        Err(error) => Err(error),
    }
}

fn check_text(parser: &Parser, algorithm: &str, case: &Value) {
    let text = case["text"].as_str().unwrap();
    let place = format!("{algorithm}, {text:?}");
    if let Some(expected) = case["errors"].as_array() {
        let (tree, errors) = parser.parse_all_errors(text, 100).unwrap();
        assert_eq!(to_json(&tree, text), case["tree"], "{place}");
        if let Some(expected) = case.get("positions") {
            assert_eq!(&positions(&tree, text), expected, "{place}");
        }
        assert_eq!(errors.len(), expected.len(), "{place}: {errors:#?}");
        for (error, expected) in errors.iter().zip(expected) {
            check_error(error, expected, &place);
        }
        return;
    }
    match (parser.parse(text), &case["error"]) {
        (Ok(ast), Value::Null) => {
            assert_eq!(to_json(&ast, text), case["tree"], "{place}");
            if let Some(expected) = case.get("positions") {
                assert_eq!(&positions(&ast, text), expected, "{place}");
            }
            if algorithm != "earley" {
                let (tree, errors) = parser.parse_all_errors(text, 100).unwrap();
                assert_eq!((tree, errors.len()), (ast, 0), "{place}");
            }
        }
        (Err(error), expected @ Value::Object(_)) => check_error(&error, expected, &place),
        (Ok(ast), _) => panic!("{place} should not parse: {ast:?}"),
        (Err(error), _) => panic!("{place}: {error}"),
    }
}

fn check_error(error: &SwiftletError, expected: &Value, place: &str) {
    let message = error.to_string();
    let problem = match expected.get("problem") {
        Some(problem) => problem.as_str().unwrap().to_string(),
        None => format!(
            "unexpected {}. Expected {}",
            expected["unexpected"].as_str().unwrap(),
            expected["expected"].as_str().unwrap()
        ),
    };
    let wanted = format!(
        "(line {}, column {}): {problem}.\n",
        expected["line"], expected["column"],
    );
    assert!(message.contains(&wanted), "{place}: {message}");
    let hint = expected.get("hint").and_then(Value::as_str);
    assert_eq!(error.hint().as_deref(), hint, "{place}");
}

fn positions(ast: &Ast, text: &str) -> Value {
    let trees = ast
        .iter_all()
        .filter_map(|node| Some((node.tree_name()?, node.span())));
    trees
        .map(|(name, span)| match span {
            Some(span) => {
                let (line, column) = line_column(text, span.start);
                json!([name, text[span], line, column])
            }
            None => json!([name, null]),
        })
        .collect()
}

fn to_json(ast: &Ast, text: &str) -> Value {
    match ast {
        Ast::Token(token) => {
            assert_eq!(&text[token.start()..token.end()], token.word());
            assert_eq!(text[..token.start()].matches('\n').count(), token.line());
            json!({ token.terminal(): token.word() })
        }
        Ast::Missing => Value::Null,
        Ast::Tree(name, children) => {
            let children = children.iter().map(|child| to_json(child, text));
            std::iter::once(json!(name.as_str()))
                .chain(children)
                .collect()
        }
    }
}

#[test]
fn shared_cases() {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/grammar");
    let mut failures = Vec::new();
    let mut count = 0;
    for entry in std::fs::read_dir(folder).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().is_none_or(|extension| extension != "json") {
            continue;
        }
        let cases = std::fs::read_to_string(&path).unwrap();
        let cases: Vec<Value> = serde_json::from_str(&cases).unwrap();
        for case in &cases {
            count += 1;
            if std::panic::catch_unwind(|| run(case)).is_err() {
                let file = path.file_name().unwrap().to_string_lossy();
                failures.push(format!("{file}: {}", case["name"]));
            }
        }
    }
    assert!(count > 0, "no cases found");
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
