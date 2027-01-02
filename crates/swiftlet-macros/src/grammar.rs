//! Reads, checks and expands the input of `grammar!`.

extern crate proc_macro;

use crate::lexer;
use proc_macro2::{Literal, Span, TokenStream};
use quote::quote;
use std::path::Path;
use swiftlet::compiled;
use swiftlet::error::{GrammarError, ParseError, SwiftletError};
use swiftlet::grammar::Algorithm;
use swiftlet::{Ambiguity, Parser, ParserConfig};
use syn::parse::{Parse, ParseStream};
use syn::{Attribute, Error, Expr, Ident, LitBool, LitStr, Result, Token, Visibility};

/// A grammar in a file that another one imports from.
struct Import {
    name: String,
    /// The absolute path, so that `include_str!` finds it from everywhere.
    path: String,
}

impl Import {
    /// Reads the grammar `name` from the folder of the Rust file `source`.
    fn read(
        name: &str,
        source: Option<&Path>,
    ) -> std::result::Result<(Self, String), SwiftletError> {
        let folder = source.and_then(Path::parent).ok_or_else(|| {
            GrammarError::Parse(format!(
                "cannot import from '{name}', because the folder of this file is not known"
            ))
        })?;
        let path = compiled::find_file(folder, name)?;
        let failed = |source| SwiftletError::GrammarFileReadError {
            path: path.display().to_string(),
            source,
        };
        let text = std::fs::read_to_string(&path).map_err(failed)?;
        let absolute = std::path::absolute(&path).map_err(failed)?;
        let import = Self {
            name: name.to_string(),
            path: absolute.to_string_lossy().into_owned(),
        };
        Ok((import, text))
    }
}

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
    maybe_placeholders: Option<LitBool>,
    max_memory: Option<Expr>,
    /// Name of the trait to generate.
    actions: Option<Ident>,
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
            "maybe_placeholders" => set(&mut self.maybe_placeholders, &name, input),
            "max_memory" => set(&mut self.max_memory, &name, input),
            "actions" => set(&mut self.actions, &name, input),
            _ => Err(Error::new(
                name.span(),
                format!(
                    "unknown option `{name}`, expected `algorithm`, `start`, `ambiguity`, \
                     `keep_all_tokens`, `maybe_placeholders`, `max_memory` or `actions`"
                ),
            )),
        }
    }

    /// Returns the options that matter at compile time: all but `max_memory`.
    fn config(&self) -> Result<ParserConfig> {
        let mut config = ParserConfig::default();
        if let Some(algorithm) = &self.algorithm {
            let algorithm = match algorithm.to_string().as_str() {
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
            config = config.algorithm(algorithm);
        }
        if let Some(ambiguity) = &self.ambiguity {
            let ambiguity = match ambiguity.to_string().as_str() {
                "Resolve" => Ambiguity::Resolve,
                "Explicit" => Ambiguity::Explicit,
                _ => {
                    return Err(Error::new(
                        ambiguity.span(),
                        "expected `Resolve` or `Explicit`",
                    ));
                }
            };
            config = config.ambiguity(ambiguity);
        }
        if let Some(start) = &self.start {
            config = config.start(start.value());
        }
        if let Some(keep_all_tokens) = &self.keep_all_tokens {
            config = config.keep_all_tokens(keep_all_tokens.value);
        }
        config = config.maybe_placeholders(self.has_placeholders());
        Ok(config)
    }

    fn has_placeholders(&self) -> bool {
        self.maybe_placeholders
            .as_ref()
            .is_some_and(|option| option.value)
    }

    /// Returns the setter calls that the generated code makes on `ParserConfig::default()`.
    fn setters(&self) -> TokenStream {
        let algorithm = self.algorithm.iter();
        let start = self.start.iter();
        let ambiguity = self.ambiguity.iter();
        let keep_all_tokens = self.keep_all_tokens.iter();
        let maybe_placeholders = self.maybe_placeholders.iter();
        let max_memory = self.max_memory.iter();
        quote! {
            #(.algorithm(::swiftlet::grammar::Algorithm::#algorithm))*
            #(.start(::std::string::String::from(#start)))*
            #(.ambiguity(::swiftlet::Ambiguity::#ambiguity))*
            #(.keep_all_tokens(#keep_all_tokens))*
            #(.maybe_placeholders(#maybe_placeholders))*
            #(.max_memory(::std::option::Option::Some(#max_memory)))*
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
    /// Creates the parser once, to report what is wrong with the grammar. Also returns the other
    /// grammars that it imports from.
    fn check(&self) -> Result<(Parser, Vec<Import>)> {
        let config = self.options.config()?;
        let text = self.text.value();
        let mut imports = Vec::new();
        // Only the compiler knows the file, so there is none in tests of this crate.
        let source = proc_macro::is_available()
            .then(|| self.text.span().unwrap().local_file())
            .flatten();
        compiled::load(&text, &mut |name| {
            let (import, text) = Import::read(name, source.as_deref())?;
            imports.push(import);
            Ok(text)
        })
        .and_then(|grammar| {
            let parser = grammar.parser(config);
            parser.check().map(|()| parser)
        })
        .map_err(|error| self.describe(&error))
        .map(|parser| (parser, imports))
    }

    /// Turns an error of the parser into one at the part of the input that causes it.
    fn describe(&self, error: &SwiftletError) -> Error {
        let Options {
            algorithm, start, ..
        } = &self.options;
        let or_text = |span: Option<Span>| span.unwrap_or_else(|| self.text.span());
        match error {
            SwiftletError::Parse(ParseError::Conflict {
                description, hint, ..
            }) => Error::new(
                or_text(algorithm.as_ref().map(Ident::span)),
                format!("the grammar has a conflict: {description}\nhint: {hint}"),
            ),
            SwiftletError::Parse(ParseError::RuleNotFound(rule)) => Error::new(
                or_text(start.as_ref().map(LitStr::span)),
                format!("the grammar has no rule `{rule}` to start with"),
            ),
            error => Error::new(self.text.span(), error),
        }
    }
}

/// Name of the method for tokens in the generated trait.
const TOKEN_METHOD: &str = "token";

/// Name of the method for what is missing in a text. It only exists with `maybe_placeholders`.
const MISSING_METHOD: &str = "missing";

/// Returns the trait called `actions` with a method for each rule that can have a node, and the function of the
/// type called `name` that parses with it.
fn expand_actions(
    visibility: &Visibility,
    name: &Ident,
    actions: &Ident,
    parser: &Parser,
    has_placeholders: bool,
) -> Result<TokenStream> {
    let rules = parser.node_names();
    let methods = rules
        .iter()
        .map(|rule| {
            if rule == TOKEN_METHOD {
                return Err(Error::new(
                    actions.span(),
                    "the rule `token` needs another name, because the trait has a method `token` \
                     for tokens",
                ));
            }
            if has_placeholders && rule == MISSING_METHOD {
                return Err(Error::new(
                    actions.span(),
                    "the rule `missing` needs another name, because the trait has a method \
                     `missing` for `maybe_placeholders`",
                ));
            }
            // Raw, because a rule can be named like a keyword.
            syn::parse_str::<Ident>(&format!("r#{rule}")).map_err(|_| {
                Error::new(
                    actions.span(),
                    format!("the rule `{rule}` needs another name, because no method can have it"),
                )
            })
        })
        .collect::<Result<Vec<Ident>>>()?;
    // The numbers of the rules behind each method.
    let numbers = compiled::describe(parser).map(|description| {
        let numbers = rules.iter().zip(&methods).filter_map(|(rule, method)| {
            let names = description.rules.iter().enumerate();
            let numbers: Vec<usize> = names
                .filter(|(_, name)| *name == rule)
                .map(|(number, _)| number)
                .collect();
            // A hidden start rule can also get a node as the root, which has no number.
            (!numbers.is_empty())
                .then(|| quote!(#(#numbers)|* => <A as #actions<'t>>::#method(self.0, children),))
        });
        quote! {
            #[inline]
            fn numbered_rule(
                &mut self,
                number: usize,
                rule: &str,
                children: ::swiftlet::actions::Children<'_, A::Value>,
            ) -> ::std::result::Result<A::Value, A::Error> {
                match number {
                    #(#numbers)*
                    _ => self.rule(rule, children),
                }
            }
        }
    });
    let (missing, call_missing) = if has_placeholders {
        (
            quote! {
                /// Returns the value for a symbol of a `[...]` that the text left out.
                fn missing(&mut self) -> ::std::result::Result<Self::Value, Self::Error>;
            },
            quote! {
                fn missing(&mut self) -> ::std::result::Result<A::Value, A::Error> {
                    <A as #actions<'t>>::missing(self.0)
                }
            },
        )
    } else {
        (TokenStream::new(), TokenStream::new())
    };
    let rule_docs = rules
        .iter()
        .map(|rule| format!("Turns a `{rule}` into a value."));
    let trait_doc = format!(
        "Builds values while [`{name}::parse_with`] parses.\n\n\
         There is a method for each rule and alias that the tree can have a node for. They are \
         called for children first, from left to right. See [`swiftlet::actions::Actions`] for \
         when a value may be dropped again."
    );
    Ok(quote! {
        #[doc = #trait_doc]
        #[allow(dead_code)]
        #visibility trait #actions<'t> {
            /// What a token or a rule is turned into.
            type Value;
            /// What the actions fail with. An error stops the parse.
            type Error: ::std::convert::From<::swiftlet::error::SwiftletError>;

            /// Turns a token into a value.
            fn token(
                &mut self,
                terminal: &str,
                token: ::swiftlet::actions::Lexeme<'t>,
            ) -> ::std::result::Result<Self::Value, Self::Error>;

            #missing

            #(
                #[doc = #rule_docs]
                fn #methods(
                    &mut self,
                    children: ::swiftlet::actions::Children<'_, Self::Value>,
                ) -> ::std::result::Result<Self::Value, Self::Error>;
            )*
        }

        #[allow(dead_code)]
        impl #name {
            /// Parses `text` into the value that `actions` builds, without a tree in between if
            /// possible.
            pub fn parse_with<'t, A: #actions<'t>>(
                text: &'t str,
                actions: &mut A,
            ) -> ::std::result::Result<A::Value, A::Error> {
                struct ByName<'a, A>(&'a mut A);

                impl<'t, A: #actions<'t>> ::swiftlet::actions::Actions<'t> for ByName<'_, A> {
                    type Value = A::Value;
                    type Error = A::Error;

                    fn token(
                        &mut self,
                        terminal: &str,
                        token: ::swiftlet::actions::Lexeme<'t>,
                    ) -> ::std::result::Result<A::Value, A::Error> {
                        <A as #actions<'t>>::token(self.0, terminal, token)
                    }

                    fn rule(
                        &mut self,
                        rule: &str,
                        children: ::swiftlet::actions::Children<'_, A::Value>,
                    ) -> ::std::result::Result<A::Value, A::Error> {
                        match rule {
                            #(#rules => <A as #actions<'t>>::#methods(self.0, children),)*
                            _ => ::std::unreachable!("no tree has a node for the rule `{rule}`"),
                        }
                    }

                    #call_missing

                    #numbers
                }

                Self::parser().parse_with(text, &mut ByName(actions))
            }
        }
    })
}

/// Checks the grammar and returns the code that `grammar!` stands for.
pub(crate) fn expand(input: TokenStream) -> Result<TokenStream> {
    let grammar: Grammar = syn::parse2(input)?;
    let (parser, imports) = grammar.check()?;

    let Grammar {
        attributes,
        visibility,
        name,
        options,
        text,
    } = &grammar;
    let setters = options.setters();
    let tables = compiled::encode(&parser).expect("the parser was checked");
    let tables = Literal::byte_string(&tables);
    // Earley also has to notice tokens that are equally good, which a generated lexer does not tell.
    let lexer = compiled::describe(&parser).and_then(|description| lexer::expand(&description));
    let (lexer, function) = match lexer {
        Some(code) => (code, quote!(::std::option::Option::Some(next_token))),
        None => (TokenStream::new(), quote!(::std::option::Option::None)),
    };
    let actions = match &options.actions {
        Some(actions) => expand_actions(
            visibility,
            name,
            actions,
            &parser,
            options.has_placeholders(),
        )?,
        None => TokenStream::new(),
    };
    let create = if imports.is_empty() {
        quote!(::swiftlet::compiled::parser(TABLES, #name::GRAMMAR, config, #function))
    } else {
        let names = imports.iter().map(|import| &import.name);
        let paths = imports.iter().map(|import| &import.path);
        // The compiler also notices changes of these files this way.
        quote! {
            static IMPORTS: &[(&str, &str)] =
                &[#((#names, ::std::include_str!(#paths)),)*];
            ::swiftlet::compiled::parser_with_imports(
                TABLES,
                #name::GRAMMAR,
                IMPORTS,
                config,
                #function,
            )
        }
    };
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
                        let config = ::swiftlet::ParserConfig::default() #setters;
                        static TABLES: &[u8] = #tables;
                        #lexer
                        #create
                    });
                &PARSER
            }
        }

        #actions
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
        let text = "start: x\n%import other (x)";
        assert_error(quote!(A, #text), "cannot import from 'other'");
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
        let text = "start: a | b\na: \"x\"\nb: \"x\" -> q";
        assert_error(quote!(A, algorithm = CLR, #text), "has a conflict");
        assert_error(quote!(A, algorithm = LALR, #text), "has a conflict");
        assert!(expand(quote!(A, #text)).is_ok());
    }

    #[test]
    fn parsers_are_created_in_advance() {
        for algorithm in ["Earley", "CLR", "LALR"] {
            let algorithm = Ident::new(algorithm, Span::call_site());
            let input = quote!(A, algorithm = #algorithm, "start: \"a\" | /b+/");
            let code = expand(input.clone()).unwrap().to_string();
            assert!(code.contains("TABLES"));
            // Otherwise every build would lead to another program.
            assert_eq!(code, expand(input).unwrap().to_string());
        }
    }

    #[test]
    fn invalid_options_are_reported() {
        let text = "start: \"a\"";
        assert_error(quote!(A, algorithm = GLR, #text), "`CLR` or `LALR`");
        assert_error(quote!(A, ambiguity = None, #text), "`Explicit`");
        assert_error(quote!(A, debug = true, #text), "unknown option `debug`");
        assert_error(quote!(A, start = "a", start = "b", #text), "given twice");
        assert_error(quote!(A, keep_all_tokens = 1, #text), "boolean");
        assert_error(quote!(A, maybe_placeholders = 1, #text), "boolean");
    }

    #[test]
    fn rules_that_cannot_be_methods_are_reported() {
        let actions = |text: &str| expand(quote!(A, actions = B, #text));
        for rule in ["token", "self", "super", "crate"] {
            let error = actions(&format!("start: {rule} \"a\"\n{rule}: \"b\"")).unwrap_err();
            let expected = format!("the rule `{rule}` needs another name");
            assert!(error.to_string().contains(&expected), "{error}");
        }
        let text = "start: missing \"a\"\nmissing: \"b\"";
        let input = quote!(A, maybe_placeholders = true, actions = B, #text);
        assert_error(input, "the rule `missing` needs another name");
        assert!(actions(text).is_ok());
        assert!(actions("start: match \"a\"\nmatch: \"b\"").is_ok());
        // No node is ever made for this one.
        assert!(actions("start: token \"a\"\n?token: \"b\"").is_ok());
    }
}
