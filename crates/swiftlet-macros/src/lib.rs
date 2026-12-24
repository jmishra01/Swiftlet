//! Checks [Swiftlet](https://docs.rs/swiftlet) grammars at compile time.
//!
//! See [`grammar!`]. A crate that uses it also needs `swiftlet` itself as a dependency.

mod grammar;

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
/// # Options
///
/// They go between the name and the grammar, in any order. They have the names and the defaults of
/// the fields of [`ParserConfig`](swiftlet::ParserConfig):
///
/// | Option | Value |
/// |---|---|
/// | `algorithm` | `Earley`, `CLR` or `LALR` |
/// | `start` | the name of a rule, as a string |
/// | `ambiguity` | `Resolve` or `Explicit` |
/// | `keep_all_tokens` | `true` or `false` |
/// | `max_memory` | a constant expression: the number of bytes |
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
