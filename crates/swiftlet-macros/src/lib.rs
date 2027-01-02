//! Checks [Swiftlet](https://docs.rs/swiftlet) grammars at compile time.
//!
//! See [`grammar!`]. A crate that uses it also needs `swiftlet` itself as a dependency.

mod automaton;
mod grammar;
mod lexer;

/// Declares a type for a grammar, and reports mistakes in the grammar as compiler errors.
///
/// ```
/// use swiftlet_macros::grammar;
///
/// grammar! {
///     /// Adds numbers.
///     pub Sum, algorithm = LALR, r#"
///         start: INT ("+" INT)*
///         %import (WS, INT)
///         %ignore WS
///     "#
/// }
///
/// assert!(Sum::parser().parse("1 + 2").is_ok());
/// ```
///
/// The type has
/// * `parser()`, which returns a `&'static swiftlet::Parser`. The first call creates the parser,
///   and later calls return the same one.
/// * `GRAMMAR`, the text of the grammar.
///
/// The macro puts the finished parser into the program, including its tables, so that creating it
/// is much faster than loading the grammar. Earley, the default, has tables if the grammar has no
/// conflicts. It uses them from the first text on, and not only after it has parsed some text.
///
/// With CLR and LALR, the macro also writes code that finds the next token, which makes parsing
/// faster. It leaves some terminals to the regexes that are used without the macro: those with
/// look-around, `\b` or `$`, those that can match nothing, and those that can start with the same
/// character as ignored text. The results are the same either way.
///
/// # Options
///
/// They go between the name and the grammar, in any order. All but `actions` have the names and
/// the defaults of the fields of [`ParserConfig`](swiftlet::ParserConfig):
///
/// | Option | Value |
/// |---|---|
/// | `algorithm` | `Earley`, `CLR` or `LALR` |
/// | `start` | the name of a rule, as a string |
/// | `ambiguity` | `Resolve` or `Explicit` |
/// | `keep_all_tokens` | `true` or `false` |
/// | `maybe_placeholders` | `true` or `false` |
/// | `max_memory` | a constant expression: the number of bytes |
/// | `actions` | the name of a trait to generate, see below |
///
/// # Importing from other grammars
///
/// `%import numbers (INT, expr)` reads the file `numbers.g` or `numbers.gmr` in the folder of the
/// Rust file when the program is compiled, and again when it changes. The program does not need the
/// file later on.
///
/// What `expr` uses comes along. With `actions`, these rules have methods too, such as
/// `numbers__value` for the rule `value`, which is not in the list.
///
/// # Actions
///
/// `actions` generates a trait like [`Actions`](swiftlet::actions::Actions), but with a method for
/// every rule and alias, and a function `parse_with` that uses it. If the grammar and the methods
/// do not fit together, for example after a rule was renamed, the code does not compile.
///
/// ```
/// use swiftlet::actions::{Children, Lexeme};
/// use swiftlet::error::SwiftletError;
/// use swiftlet_macros::grammar;
///
/// grammar! {
///     Calc, algorithm = LALR, keep_all_tokens = false, actions = CalcActions, r#"
///         start: sum
///         ?sum: sum "+" INT -> add | sum "-" INT -> sub | INT
///         %import INT
///     "#
/// }
///
/// struct Calculator;
///
/// impl<'t> CalcActions<'t> for Calculator {
///     type Value = i64;
///     type Error = SwiftletError;
///
///     fn token(&mut self, _terminal: &str, token: Lexeme<'t>) -> Result<i64, SwiftletError> {
///         Ok(token.text().parse().unwrap_or(i64::MAX))
///     }
///
///     fn start(&mut self, children: Children<i64>) -> Result<i64, SwiftletError> {
///         Ok(children.sum())
///     }
///
///     fn add(&mut self, children: Children<i64>) -> Result<i64, SwiftletError> {
///         Ok(children.sum())
///     }
///
///     fn sub(&mut self, children: Children<i64>) -> Result<i64, SwiftletError> {
///         Ok(children.reduce(|a, b| a - b).unwrap_or_default())
///     }
/// }
///
/// assert_eq!(Calc::parse_with("10-2+5", &mut Calculator).unwrap(), 13);
/// ```
///
/// Rules that never get a node in the tree have no method, such as `?sum` above, which always has
/// one child. This depends on `keep_all_tokens`, because strings count as children if they are
/// kept. All tokens go to the method `token`, so no rule with a node can be named `token`.
///
/// With `maybe_placeholders = true`, the trait also has a method `missing`. It returns the value for
/// each symbol of a `[...]` that the text left out, such as `None`. No rule with a node can be named
/// `missing` then.
///
/// # Errors
///
/// The code does not compile if the grammar is invalid, if the start rule does not exist, or if CLR
/// or LALR has a conflict that it cannot settle:
///
/// ```compile_fail
/// swiftlet_macros::grammar! {
///     Ambiguous, algorithm = LALR, r#"
///         start: start "+" start | "1"
///     "#
/// }
/// ```
///
/// Earley accepts ambiguous grammars, so it has no conflicts to report. Line numbers in messages
/// count from the first line of the grammar that is not blank.
#[proc_macro]
pub fn grammar(input: proc_macro::TokenStream) -> proc_macro::TokenStream {
    grammar::expand(input.into())
        .unwrap_or_else(syn::Error::into_compile_error)
        .into()
}
