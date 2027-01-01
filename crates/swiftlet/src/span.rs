//! Where the nodes of a tree are in the text.

use std::ops::Range;

/// The bytes that a rule matched, from its first token to its last one. This includes tokens that
/// are left out of the tree.
///
/// Every tree node has one, so it is kept small. A range that ends after 4 GiB gets lost.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Span {
    start: u32,
    /// Less than `start` if there was no token.
    end: u32,
}

impl Span {
    pub(crate) const NONE: Self = Self {
        start: u32::MAX,
        end: 0,
    };

    #[inline]
    pub(crate) fn new(start: usize, end: usize) -> Self {
        match u32::try_from(end) {
            // The start is never after the end, so it fits too.
            Ok(end) => Self {
                start: start as u32,
                end,
            },
            Err(_) => Self::NONE,
        }
    }

    /// Returns the span of this and of what follows it.
    #[inline]
    pub(crate) fn join(self, next: Self) -> Self {
        Self {
            start: self.start.min(next.start),
            end: self.end.max(next.end),
        }
    }

    #[inline]
    pub(crate) fn is_none(self) -> bool {
        self.start > self.end
    }

    /// Returns the span from the start of this to the end of `last`. Neither may be `NONE`.
    #[inline]
    pub(crate) fn until(self, last: Self) -> Self {
        Self {
            start: self.start,
            end: last.end,
        }
    }

    pub(crate) fn range(self) -> Option<Range<usize>> {
        (!self.is_none()).then_some(self.start as usize..self.end as usize)
    }
}

/// Returns the line and the column of a byte offset in `text`, both counted from 1. The column
/// counts characters.
///
/// Together with [`Ast::span`](crate::Ast::span), this tells where a part of a tree is:
///
/// ```
/// use swiftlet::{ParserConfig, Swiftlet, line_column};
///
/// let grammar = Swiftlet::from_str("start: pair+\npair: /[a-z]+/ \"=\" /[0-9]+/\n%import WS\n%ignore WS")?;
/// let text = "a = 1\n  b = 2";
/// let ast = grammar.parser(ParserConfig::default()).parse(text)?;
///
/// let pair = ast.iter_trees("pair").last().and_then(|pair| pair.span()).unwrap();
/// assert_eq!(&text[pair.clone()], "b = 2");
/// assert_eq!(line_column(text, pair.start), (2, 3));
/// # Ok::<(), swiftlet::error::SwiftletError>(())
/// ```
///
/// # Panics
///
/// If `offset` is after the end of `text`, or inside a character.
pub fn line_column(text: &str, offset: usize) -> (usize, usize) {
    let before = &text[..offset];
    let line_start = before.rfind('\n').map_or(0, |end| end + 1);
    let line = before.bytes().filter(|byte| *byte == b'\n').count() + 1;
    (line, before[line_start..].chars().count() + 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn joining_leaves_out_empty_parts() {
        let (first, last) = (Span::new(0, 2), Span::new(3, 3));
        assert_eq!(Span::NONE.range(), None);
        assert_eq!(Span::NONE.join(Span::NONE), Span::NONE);
        assert_eq!(first.join(Span::NONE), first);
        assert_eq!(Span::NONE.join(last).range(), Some(3..3));
        assert_eq!(first.join(last).range(), Some(0..3));
        assert_eq!(first.until(last), first.join(last));
    }

    #[test]
    #[cfg(target_pointer_width = "64")]
    fn positions_after_4_gib_are_left_out() {
        let limit = u32::MAX as usize;
        assert_eq!(Span::new(limit - 1, limit).range(), Some(limit - 1..limit));
        assert_eq!(Span::new(limit, limit + 1), Span::NONE);
    }
}
