//! Reads, checks and expands the input of `grammar!`.

use proc_macro2::{Span, TokenStream};
use quote::quote;
use swiftlet::error::{ParseError, SwiftletError};
use swiftlet::grammar::Algorithm;
use swiftlet::{Ambiguity, ParserConfig, Swiftlet};
use syn::parse::{Parse, ParseStream};
use syn::{Attribute, Error, Expr, Ident, LitBool, LitStr, Result, Token, Visibility};

struct Grammar {
    attributes: Vec<Attribute>,
    visibility: Visibility,
    name: Ident,
    options: Options,
    text: LitStr,
}

#[derive(Default)]
struct Options {
    algorithm: Option<Ident>,
    start: Option<LitStr>,
    ambiguity: Option<Ident>,
    keep_all_tokens: Option<LitBool>,
    max_memory: Option<Expr>,
}

impl Parse for Grammar {
    fn parse(input: ParseStream) -> Result<Self> {
        let attributes = input.call(Attribute::parse_outer)?;
        let visibility = input.parse()?;
        let name = input.parse()?;
        input.parse::<Token![,]>()?;

        let mut options = Options::default();
        while input.peek(Ident) {
            options.parse_one(input)?;
            input.parse::<Token![,]>()?;
        }

        let text = input.parse()?;
        input.parse::<Option<Token![,]>>()?;
        Ok(Self {
            attributes,
            visibility,
            name,
            options,
            text,
        })
    }
}

impl Options {
    fn parse_one(&mut self, input: ParseStream) -> Result<()> {
        let name: Ident = input.parse()?;
        input.parse::<Token![=]>()?;
        match name.to_string().as_str() {
            "algorithm" => set(&mut self.algorithm, &name, input),
            "start" => set(&mut self.start, &name, input),
            "ambiguity" => set(&mut self.ambiguity, &name, input),
            "keep_all_tokens" => set(&mut self.keep_all_tokens, &name, input),
            "max_memory" => set(&mut self.max_memory, &name, input),
            _ => Err(Error::new(
                name.span(),
                format!(
                    "unknown option `{name}`, expected `algorithm`, `start`, `ambiguity`, \
                     `keep_all_tokens` or `max_memory`"
                ),
            )),
        }
    }

    /// Returns the options that decide whether the grammar is valid.
    fn config(&self) -> Result<ParserConfig> {
        let mut config = ParserConfig::default();
        if let Some(algorithm) = &self.algorithm {
            config.algorithm = match algorithm.to_string().as_str() {
                "Earley" => Algorithm::Earley,
                "CLR" => Algorithm::CLR,
                "LALR" => Algorithm::LALR,
                _ => {
                    return Err(Error::new(
                        algorithm.span(),
                        "expected `Earley`, `CLR` or `LALR`",
                    ));
                }
            };
        }
        if let Some(ambiguity) = &self.ambiguity {
            config.ambiguity = match ambiguity.to_string().as_str() {
                "Resolve" => Ambiguity::Resolve,
                "Explicit" => Ambiguity::Explicit,
                _ => {
                    return Err(Error::new(
                        ambiguity.span(),
                        "expected `Resolve` or `Explicit`",
                    ));
                }
            };
        }
        if let Some(start) = &self.start {
            config.start = start.value();
        }
        Ok(config)
    }

    /// Returns the fields of the `ParserConfig` that the generated code creates.
    fn fields(&self) -> TokenStream {
        let algorithm = self.algorithm.iter();
        let start = self.start.iter();
        let ambiguity = self.ambiguity.iter();
        let keep_all_tokens = self.keep_all_tokens.iter();
        let max_memory = self.max_memory.iter();
        quote! {
            #(algorithm: ::swiftlet::grammar::Algorithm::#algorithm,)*
            #(start: ::std::string::String::from(#start),)*
            #(ambiguity: ::swiftlet::Ambiguity::#ambiguity,)*
            #(keep_all_tokens: #keep_all_tokens,)*
            #(max_memory: ::std::option::Option::Some(#max_memory),)*
        }
    }
}

fn set<T: Parse>(option: &mut Option<T>, name: &Ident, input: ParseStream) -> Result<()> {
    if option.replace(input.parse()?).is_some() {
        return Err(Error::new(
            name.span(),
            format!("option `{name}` is given twice"),
        ));
    }
    Ok(())
}

impl Grammar {
    /// Creates the parser once, to report what is wrong with the grammar.
    fn check(&self) -> Result<()> {
        let config = self.options.config()?;
        let text = self.text.value();
        Swiftlet::from_str(&text)
            .and_then(|grammar| grammar.parser(config).check())
            .map_err(|error| self.describe(&error))
    }

    /// Turns an error of the parser into one at the part of the input that causes it.
    fn describe(&self, error: &SwiftletError) -> Error {
        let Options {
            algorithm, start, ..
        } = &self.options;
        let or_text = |span: Option<Span>| span.unwrap_or_else(|| self.text.span());
        match error {
            SwiftletError::Parse(ParseError::Conflict { description }) => Error::new(
                or_text(algorithm.as_ref().map(Ident::span)),
                format!("the grammar has a conflict: {description}"),
            ),
            SwiftletError::Parse(ParseError::RuleNotFound(rule)) => Error::new(
                or_text(start.as_ref().map(LitStr::span)),
                format!("the grammar has no rule `{rule}` to start with"),
            ),
            error => Error::new(self.text.span(), error),
        }
    }
}

/// Checks the grammar and returns the code that `grammar!` stands for.
pub(crate) fn expand(input: TokenStream) -> Result<TokenStream> {
    let grammar: Grammar = syn::parse2(input)?;
    grammar.check()?;

    let Grammar {
        attributes,
        visibility,
        name,
        options,
        text,
    } = &grammar;
    let fields = options.fields();
    Ok(quote! {
        #(#attributes)*
        #visibility struct #name;

        #[allow(dead_code)]
        impl #name {
            /// The text of the grammar.
            pub const GRAMMAR: &'static str = #text;

            /// Returns the parser. The first call creates it.
            pub fn parser() -> &'static ::swiftlet::Parser {
                static PARSER: ::std::sync::LazyLock<::swiftlet::Parser> =
                    ::std::sync::LazyLock::new(|| {
                        #[allow(clippy::needless_update)]
                        let config = ::swiftlet::ParserConfig {
                            #fields
                            ..::std::default::Default::default()
                        };
                        ::swiftlet::Swiftlet::from_str(#name::GRAMMAR)
                            .expect("the grammar was checked at compile time")
                            .parser(config)
                    });
                &PARSER
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[track_caller]
    fn assert_error(input: TokenStream, expected: &str) {
        let error = expand(input).expect_err("should not expand").to_string();
        assert!(error.contains(expected), "{error}");
    }

    #[test]
    fn valid_grammars_expand() {
        for algorithm in [quote!(Earley), quote!(CLR), quote!(LALR)] {
            let input = quote!(pub(crate) A, algorithm = #algorithm, "start: \"a\"",);
            assert!(expand(input).is_ok());
        }
    }

    #[test]
    fn invalid_grammars_are_reported() {
        assert_error(quote!(A, "start: ("), "Failed to parse grammar");
        assert_error(quote!(A, ""), "Failed to parse grammar");
        assert_error(quote!(A, "start: other"), "'other'");
        assert_error(quote!(A, "start: MISSING"), "MISSING");
        assert_error(quote!(A, "start: /[/"), "Invalid pattern");
    }

    #[test]
    fn missing_start_rules_are_reported() {
        assert_error(quote!(A, "other: \"a\""), "no rule `start`");
        assert_error(quote!(A, start = "x", "start: \"a\""), "no rule `x`");
    }

    #[test]
    fn conflicts_are_reported_unless_the_algorithm_allows_them() {
        let text = "start: start \"+\" start | \"1\"";
        assert_error(quote!(A, algorithm = CLR, #text), "has a conflict");
        assert_error(quote!(A, algorithm = LALR, #text), "has a conflict");
        assert!(expand(quote!(A, algorithm = Earley, #text)).is_ok());
        assert!(expand(quote!(A, #text)).is_ok());
    }

    #[test]
    fn invalid_options_are_reported() {
        let text = "start: \"a\"";
        assert_error(quote!(A, algorithm = GLR, #text), "`CLR` or `LALR`");
        assert_error(quote!(A, ambiguity = None, #text), "`Explicit`");
        assert_error(quote!(A, debug = true, #text), "unknown option `debug`");
        assert_error(quote!(A, start = "a", start = "b", #text), "given twice");
        assert_error(quote!(A, keep_all_tokens = 1, #text), "boolean");
    }
}
