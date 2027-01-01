//! Estimates how much memory a parse uses, to stop it at `ParserConfig::max_memory`.

use crate::ast::{Ast, NodeName, drop_all};
use crate::error::{ParseError, SwiftletError};
use crate::grammar::KeptStrings;
use crate::span::Span;
use std::cell::Cell;
use std::mem::{size_of, take};
use std::rc::Rc;

/// What the allocator may add to a list of nodes.
const ALLOCATION: usize = 16;

/// A list of nodes that is an element of another list.
const LIST: usize = size_of::<Sequence>() + ALLOCATION;

/// A place in a list of nodes, which is all that a token takes up in a tree.
pub(crate) const LEAF: usize = size_of::<Ast>();

/// A tree node without its children. Its name is shared with the rule.
pub(crate) const TREE: usize = LEAF + ALLOCATION;

/// The memory that a parse uses, and how much it may use.
pub(crate) struct Memory {
    used: Cell<usize>,
    limit: usize,
    /// Whether the limit stopped the parse.
    is_exceeded: Cell<bool>,
}

impl Memory {
    pub(crate) fn new(limit: Option<usize>) -> Self {
        Self {
            used: Cell::new(0),
            limit: limit.unwrap_or(usize::MAX),
            is_exceeded: Cell::new(false),
        }
    }

    /// Fails if `bytes` more would exceed the limit.
    pub(crate) fn check(&self, bytes: usize) -> Result<(), SwiftletError> {
        if self.used.get().saturating_add(bytes) > self.limit {
            self.is_exceeded.set(true);
            return Err(ParseError::MemoryLimit { limit: self.limit }.into());
        }
        Ok(())
    }

    /// Counts `bytes` as used, or fails if that would exceed the limit.
    pub(crate) fn add(&self, bytes: usize) -> Result<(), SwiftletError> {
        self.check(bytes)?;
        self.used.set(self.used.get().saturating_add(bytes));
        Ok(())
    }
}

/// Removes the hidden tokens that `kept` does not keep, and shows the others.
pub(crate) fn settle(nodes: &mut Vec<Ast>, kept: &KeptStrings) {
    nodes.retain_mut(|node| match node {
        Ast::Token(token) if token.terminal_is_hidden => {
            token.terminal_is_hidden = !kept.keeps(&token.terminal);
            !token.terminal_is_hidden
        }
        _ => true,
    });
}

/// The nodes of one derivation, and what it matched, including tokens that are left out.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Sequence {
    pub(crate) nodes: Vec<Ast>,
    pub(crate) span: Span,
}

impl Default for Sequence {
    fn default() -> Self {
        Self {
            nodes: Vec::new(),
            span: Span::NONE,
        }
    }
}

#[cfg(test)]
impl Sequence {
    /// Returns a copy of both.
    pub(crate) fn followed_by(&self, next: &Self) -> Self {
        Self {
            nodes: [&self.nodes[..], &next.nodes].concat(),
            span: self.span.join(next.span),
        }
    }
}

/// Node sequences that count as used memory for as long as they exist.
pub(crate) struct Sequences<'m> {
    list: Vec<Sequence>,
    bytes: usize,
    memory: &'m Memory,
}

impl<'m> Sequences<'m> {
    /// Returns no sequences.
    pub(crate) fn none(memory: &'m Memory) -> Self {
        Self {
            list: Vec::new(),
            bytes: 0,
            memory,
        }
    }

    /// Returns one sequence without nodes.
    pub(crate) fn empty(memory: &'m Memory) -> Result<Self, SwiftletError> {
        memory.add(LIST)?;
        Ok(Self {
            list: vec![Sequence::default()],
            bytes: LIST,
            memory,
        })
    }

    pub(crate) fn len(&self) -> usize {
        self.list.len()
    }

    pub(crate) fn into_list(mut self) -> Vec<Sequence> {
        take(&mut self.list)
    }

    fn grow(&mut self, bytes: usize) -> Result<(), SwiftletError> {
        self.memory.add(bytes)?;
        self.bytes += bytes;
        Ok(())
    }

    fn copy(&self) -> Result<Self, SwiftletError> {
        self.memory.add(self.bytes)?;
        Ok(Self {
            list: self.list.clone(),
            bytes: self.bytes,
            memory: self.memory,
        })
    }

    /// Takes the sequences out of `shared`, and copies them only if they are used elsewhere.
    pub(crate) fn owned(shared: Rc<Self>) -> Result<Self, SwiftletError> {
        Rc::try_unwrap(shared).or_else(|shared| shared.copy())
    }

    /// Counts `part` as the next piece of text in every sequence.
    pub(crate) fn extend(&mut self, part: Span) {
        for seq in &mut self.list {
            seq.span = seq.span.join(part);
        }
    }

    /// Appends `node` to every sequence.
    pub(crate) fn push(&mut self, node: &Ast) -> Result<(), SwiftletError> {
        self.grow(LEAF.saturating_mul(self.len()))?;
        for seq in &mut self.list {
            seq.nodes.push(node.clone());
        }
        Ok(())
    }

    /// Turns every sequence that `is_inlined` rejects into a tree called `name`.
    pub(crate) fn wrap(
        &mut self,
        name: &NodeName,
        is_inlined: impl Fn(&[Ast]) -> bool,
    ) -> Result<(), SwiftletError> {
        let wrapped = self
            .list
            .iter()
            .filter(|seq| !is_inlined(&seq.nodes))
            .count();
        self.grow(TREE.saturating_mul(wrapped))?;
        for seq in &mut self.list {
            if !is_inlined(&seq.nodes) {
                let children = take(&mut seq.nodes);
                seq.nodes.push(Ast::Tree(name.at(seq.span), children));
            }
        }
        Ok(())
    }

    /// Settles which of the hidden tokens stay, now that the rule they belong to is known.
    pub(crate) fn settle(&mut self, kept: &KeptStrings) {
        let mut dropped = 0;
        for seq in &mut self.list {
            let before = seq.nodes.len();
            settle(&mut seq.nodes, kept);
            dropped += LEAF * (before - seq.nodes.len());
        }
        self.bytes -= dropped;
        let used = &self.memory.used;
        used.set(used.get().saturating_sub(dropped));
    }

    /// Adds the sequences of `other` to these.
    pub(crate) fn merge(&mut self, mut other: Self) {
        self.list.append(&mut other.list);
        self.bytes += take(&mut other.bytes);
    }

    /// Takes the place of `parts`, whose nodes are moved or copied to these sequences. They will
    /// take up `bytes`.
    fn replace(&mut self, parts: [&mut Self; 2], bytes: usize) -> Result<(), SwiftletError> {
        let known = parts.iter().map(|part| part.bytes).sum::<usize>();
        self.memory.add(bytes.saturating_sub(known))?;
        let used = &self.memory.used;
        used.set(used.get().saturating_sub(known.saturating_sub(bytes)));
        parts.into_iter().for_each(|part| part.bytes = 0);
        self.bytes = bytes;
        Ok(())
    }

    /// Returns every sequence of `heads` followed by every one of `tails`.
    ///
    /// Each part is moved to the last sequence that it is in, and copied for the others. So if
    /// there is just one head or one tail, all nodes of the other part are only moved. A copy
    /// includes everything below a node, which may be most of the tree.
    pub(crate) fn join(heads: Rc<Self>, mut tails: Self) -> Result<Self, SwiftletError> {
        if let [head] = heads.list.as_slice()
            && *head == Sequence::default()
        {
            return Ok(tails);
        }
        let mut heads = Self::owned(heads)?;
        if let ([head], [tail]) = (heads.list.as_mut_slice(), tails.list.as_mut_slice()) {
            head.nodes.append(&mut tail.nodes);
            head.span = head.span.join(tail.span);
            // One list is left of the two, and `tails` gives back what it still counts.
            heads.bytes += tails.bytes.saturating_sub(LIST);
            tails.bytes = tails.bytes.min(LIST);
            return Ok(heads);
        }
        // This is where memory explodes, so it is counted before anything is copied.
        let (left, right) = (heads.len(), tails.len());
        let count = left.saturating_mul(right);
        let nodes = |part: &Self, copies: usize| {
            (part.bytes.saturating_sub(LIST * part.len())).saturating_mul(copies)
        };
        let bytes = LIST
            .saturating_mul(count)
            .saturating_add(nodes(&heads, right))
            .saturating_add(nodes(&tails, left));
        let mut joined = Self::none(tails.memory);
        joined.replace([&mut heads, &mut tails], bytes)?;
        joined.list.reserve_exact(count);
        for (head_index, head) in heads.list.iter_mut().enumerate() {
            for (tail_index, tail) in tails.list.iter_mut().enumerate() {
                let mut nodes = if tail_index + 1 == right {
                    take(&mut head.nodes)
                } else {
                    let mut nodes = Vec::with_capacity(head.nodes.len() + tail.nodes.len());
                    nodes.extend_from_slice(&head.nodes);
                    nodes
                };
                if head_index + 1 == left {
                    nodes.append(&mut tail.nodes);
                } else {
                    nodes.extend_from_slice(&tail.nodes);
                }
                let span = head.span.join(tail.span);
                joined.list.push(Sequence { nodes, span });
            }
        }
        Ok(joined)
    }
}

impl Drop for Sequences<'_> {
    fn drop(&mut self) {
        let used = &self.memory.used;
        used.set(used.get().saturating_sub(self.bytes));
        // Trees may be deeply nested. Usually they are part of the result by now, but not if the
        // limit stopped the parse.
        if self.memory.is_exceeded.get() {
            take(&mut self.list)
                .into_iter()
                .for_each(|seq| drop_all(seq.nodes));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Returns `count` sequences of `length` nodes with different names.
    fn sequences<'m>(memory: &'m Memory, name: &str, count: usize, length: usize) -> Sequences<'m> {
        let node = |at: usize| Ast::Tree(format!("{name}{at}").as_str().into(), Vec::new());
        let list = |seq: usize| Sequence {
            nodes: (0..length).map(|at| node(seq * length + at)).collect(),
            span: Span::NONE,
        };
        let mut all = Sequences::none(memory);
        all.list = (0..count).map(list).collect();
        all.grow(count * (LIST + length * TREE)).unwrap();
        all
    }

    #[test]
    fn joining_keeps_the_order_and_counts_all_nodes() {
        for (left, right) in (0..4).flat_map(|left| (0..4).map(move |right| (left, right))) {
            for (head, tail, is_shared) in
                [(0, 2, false), (2, 0, true), (1, 3, false), (3, 1, true)]
            {
                let memory = Memory::new(None);
                let heads = Rc::new(sequences(&memory, "head", left, head));
                let tails = sequences(&memory, "tail", right, tail);
                let expected: Vec<Sequence> = heads
                    .list
                    .iter()
                    .flat_map(|head| tails.list.iter().map(|tail| head.followed_by(tail)))
                    .collect();
                let other_use = is_shared.then(|| heads.clone());

                let joined = Sequences::join(heads, tails).unwrap();
                assert_eq!(joined.list, expected);
                let bytes = left * right * (LIST + (head + tail) * TREE);
                assert_eq!(joined.bytes, bytes);
                if let Some(heads) = other_use {
                    assert_eq!(heads.list, sequences(&memory, "head", left, head).list);
                }
                assert_eq!(memory.used.get(), bytes);
                drop(joined);
                assert_eq!(memory.used.get(), 0);
            }
        }
    }
}
