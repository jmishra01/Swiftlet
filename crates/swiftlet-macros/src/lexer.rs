//! Writes the code that finds the next token of a text.

use crate::automaton::{ASCII, Machine, Other, State};
use proc_macro2::{Ident, Literal, TokenStream};
use quote::{format_ident, quote};
use std::collections::BTreeMap;
use swiftlet::compiled::{Description, Terminal};

/// Limits the size of the code. The sets with the fewest states come first.
const MAX_STATES: usize = 1_500;

/// Bytes that a state can read without leaving it, as tables with a bit for each such state.
#[derive(Default)]
struct Loops {
    classes: Vec<[bool; 256]>,
}

impl Loops {
    /// Returns the table and the bit for the class of bytes.
    fn add(&mut self, class: [bool; 256]) -> (Ident, u8) {
        let known = self.classes.iter().position(|other| *other == class);
        let index = known.unwrap_or_else(|| {
            self.classes.push(class);
            self.classes.len() - 1
        });
        (Self::table(index / 8), 1 << (index % 8))
    }

    fn table(index: usize) -> Ident {
        format_ident!("LOOPS_{index}")
    }

    fn expand(&self) -> TokenStream {
        let tables = self.classes.chunks(8).enumerate().map(|(index, classes)| {
            let name = Self::table(index);
            let bytes: Vec<u8> = (0..256)
                .map(|byte| {
                    let bits = classes.iter().enumerate();
                    bits.fold(0, |all, (bit, class)| all | u8::from(class[byte]) << bit)
                })
                .collect();
            let bytes = Literal::byte_string(&bytes);
            quote!(static #name: &[u8; 256] = #bytes;)
        });
        tables.collect()
    }
}

/// Returns the function `next_token`, or `None` if ignored text is too complex.
pub(crate) fn expand(description: &Description) -> Option<TokenStream> {
    let ignored: Vec<Terminal> = description
        .ignored
        .iter()
        .map(|pattern| Terminal {
            number: 0,
            priority: 0,
            pattern: pattern.clone(),
            reserved: Vec::new(),
        })
        .collect();
    let ignored = Machine::new(&ignored)?;

    let mut machines: Vec<(usize, Machine)> = description
        .expected
        .iter()
        .enumerate()
        .filter_map(|(set, terminals)| Some((set, Machine::new(terminals)?)))
        // Otherwise a token could start where text is ignored as well.
        .filter(|(_, machine)| !machine.overlaps(&ignored))
        .collect();
    machines.sort_by_key(|(set, machine)| (machine.states.len(), *set));
    let mut total = 0;
    machines.retain(|(_, machine)| {
        total += machine.states.len();
        total <= MAX_STATES
    });
    if machines.is_empty() {
        return None;
    }
    machines.sort_by_key(|(set, _)| *set);

    let mut loops = Loops::default();
    let skip_ignored = (!ignored.states[0].is_final()).then(|| {
        let function = expand_machine(&format_ident!("ignored"), &ignored, &mut loops);
        quote! {
            #function
            while let ::std::option::Option::Some((terminal, end)) = ignored(bytes, start) {
                if terminal == UNCLEAR {
                    return ::std::option::Option::None;
                }
                start = end;
            }
        }
    });
    let sets: Vec<usize> = machines.iter().map(|(set, _)| *set).collect();
    let names: Vec<Ident> = sets.iter().map(|set| format_ident!("set_{set}")).collect();
    let functions: Vec<TokenStream> = machines
        .iter()
        .zip(&names)
        .map(|((_, machine), name)| expand_machine(name, machine, &mut loops))
        .collect();
    let tables = loops.expand();
    let is_reserved = expand_reserved(description);
    Some(quote! {
        #[allow(clippy::all, clippy::pedantic, unused)]
        fn next_token(
            set: usize,
            text: &str,
            mut start: usize,
        ) -> ::std::option::Option<::swiftlet::compiled::Found> {
            /// Stands for a terminal if the tables have to decide.
            const UNCLEAR: usize = usize::MAX;
            #tables
            #(#functions)*

            /// Returns the number of bytes of a character outside ASCII.
            #[inline(always)]
            fn length(first: u8) -> usize {
                if first < 0xE0 { 2 } else if first < 0xF0 { 3 } else { 4 }
            }

            let find: fn(&[u8], usize) -> ::std::option::Option<(usize, usize)> = match set {
                #(#sets => #names,)*
                _ => return ::std::option::Option::None,
            };
            let bytes = text.as_bytes();
            #is_reserved
            #skip_ignored
            match find(bytes, start) {
                ::std::option::Option::Some((terminal, end))
                    if terminal != UNCLEAR && !is_reserved(terminal, &text[start..end]) =>
                {
                    ::std::option::Option::Some(::swiftlet::compiled::Found {
                        terminal,
                        start,
                        end,
                    })
                }
                _ => ::std::option::Option::None,
            }
        }
    })
}

/// Returns the function `is_reserved`, which finds the matches that may be reserved words.
fn expand_reserved(description: &Description) -> TokenStream {
    let terminals: BTreeMap<usize, &[&str]> = description
        .expected
        .iter()
        .flatten()
        .filter(|terminal| !terminal.reserved.is_empty())
        .map(|terminal| (terminal.number, terminal.reserved.as_slice()))
        .collect();
    if terminals.is_empty() {
        return quote! {
            #[inline(always)]
            fn is_reserved(_: usize, _: &str) -> bool {
                false
            }
        };
    }
    let lengths = terminals.values().flat_map(|words| words.iter());
    let longest = lengths.map(|word| word.len()).max().unwrap_or(0);
    let numbers: Vec<usize> = terminals.keys().copied().collect();
    let arms = terminals.iter().map(|(number, words)| {
        let words = words
            .iter()
            .map(|word| Literal::byte_string(word.as_bytes()));
        quote!(#number => ::std::matches!(lower, #(#words)|*),)
    });
    quote! {
        fn is_reserved(terminal: usize, word: &str) -> bool {
            if !::std::matches!(terminal, #(#numbers)|*) {
                return false;
            }
            let mut buffer = [0u8; #longest];
            let other: ::std::string::String;
            let lower: &[u8] = if !word.is_ascii() {
                other = word.chars().flat_map(char::to_lowercase).collect();
                other.as_bytes()
            } else if word.len() > #longest {
                return false;
            } else {
                let lower = &mut buffer[..word.len()];
                lower.copy_from_slice(word.as_bytes());
                lower.make_ascii_lowercase();
                lower
            };
            match terminal {
                #(#arms)*
                _ => false,
            }
        }
    }
}

/// Returns a function that runs `machine` from an offset on. It returns the terminal and the end of
/// the best match.
fn expand_machine(name: &Ident, machine: &Machine, loops: &mut Loops) -> TokenStream {
    let states = machine
        .states
        .iter()
        .enumerate()
        // These are left out below, as nothing is to be done in them.
        .filter(|(index, state)| *index == 0 || !state.is_final())
        .map(|(index, state)| {
            let number = Literal::usize_unsuffixed(index);
            let code = expand_state(index, state, machine, loops);
            quote!(#number => { #code })
        });
    quote! {
        fn #name(bytes: &[u8], mut at: usize) -> ::std::option::Option<(usize, usize)> {
            let mut found = ::std::option::Option::None;
            let mut state = 0u32;
            loop {
                match state {
                    #(#states)*
                    _ => return found,
                }
            }
        }
    }
}

fn expand_state(index: usize, state: &State, machine: &Machine, loops: &mut Loops) -> TokenStream {
    let mut stays = [false; 256];
    for (byte, next) in state.next.iter().enumerate() {
        stays[byte] = *next == Some(index);
    }
    // All bytes of such a character are outside ASCII, so they can be read one by one.
    stays[ASCII..].fill(state.other == Other::To(index));
    let run = stays.contains(&true).then(|| {
        let (table, bit) = loops.add(stays);
        quote! {
            while at < bytes.len() && #table[bytes[at] as usize] & #bit != 0 {
                at += 1;
            }
        }
    });
    let accept = state
        .accepts
        .map(|terminal| quote!(found = ::std::option::Option::Some((#terminal, at));));

    let go = |next: usize, length: TokenStream| match &machine.states[next] {
        State {
            accepts: Some(terminal),
            ..
        } if machine.states[next].is_final() => {
            quote!(return ::std::option::Option::Some((#terminal, at + #length)))
        }
        _ => {
            let next = Literal::usize_unsuffixed(next);
            quote!({ at += #length; state = #next; })
        }
    };
    let mut targets: Vec<usize> = state
        .next
        .iter()
        .flatten()
        .copied()
        .filter(|next| *next != index)
        .collect();
    targets.sort_unstable();
    targets.dedup();
    let arms = targets.into_iter().map(|target| {
        let ranges = ranges(&state.next, target);
        let go = go(target, quote!(1));
        quote!(#(#ranges)|* => #go,)
    });
    let other = match state.other {
        Other::To(next) if next != index => {
            let go = go(next, quote!(length(byte)));
            Some(quote!(0x80..=0xFF => #go,))
        }
        Other::Unclear => Some(quote! {
            0x80..=0xFF => return ::std::option::Option::Some((UNCLEAR, at)),
        }),
        _ => None,
    };
    quote! {
        #run
        #accept
        if at >= bytes.len() {
            return found;
        }
        let byte = bytes[at];
        match byte {
            #(#arms)*
            #other
            _ => return found,
        }
    }
}

/// Returns patterns for the bytes that lead to `target`.
fn ranges(next: &[Option<usize>], target: usize) -> Vec<TokenStream> {
    let mut ranges = Vec::new();
    let mut byte = 0;
    while byte < next.len() {
        let length = next[byte..]
            .iter()
            .take_while(|next| **next == Some(target))
            .count();
        if length > 0 {
            let literal = |byte: usize| Literal::byte_character(byte as u8);
            let (first, last) = (literal(byte), literal(byte + length - 1));
            ranges.push(if length == 1 {
                quote!(#first)
            } else {
                quote!(#first..=#last)
            });
        }
        byte += length.max(1);
    }
    ranges
}
