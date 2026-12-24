//! Estimates how much memory a parse uses, to stop it at `ParserConfig::max_memory`.

use crate::ast::{Ast, drop_all};
use crate::error::{ParseError, SwiftletError};
use crate::lexer::Token;
use std::cell::Cell;
use std::mem::{size_of, take};
use std::rc::Rc;

/// What the allocator may add to a list of nodes.
const ALLOCATION: usize = 16;

/// A list of nodes that is an element of another list.
const LIST: usize = size_of::<Vec<Ast>>() + ALLOCATION;

/// A token that is shared by reference, with its two counters.
pub(crate) const TOKEN: usize = size_of::<Token>() + 2 * size_of::<usize>();

/// A place in a list of nodes. This is all that a token of the chart takes up in a tree.
pub(crate) const LEAF: usize = size_of::<Ast>();

/// Returns the size of a tree node without its children.
pub(crate) fn tree(name: &str) -> usize {
    LEAF + ALLOCATION + name.len().next_multiple_of(16)
}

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

/// Node sequences that count as used memory for as long as they exist.
pub(crate) struct Sequences<'m> {
    list: Vec<Vec<Ast>>,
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
            list: vec![Vec::new()],
            bytes: LIST,
            memory,
        })
    }

    pub(crate) fn len(&self) -> usize {
        self.list.len()
    }

    pub(crate) fn into_list(mut self) -> Vec<Vec<Ast>> {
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

    /// Appends `node` to every sequence.
    pub(crate) fn push(&mut self, node: &Ast) -> Result<(), SwiftletError> {
        self.grow(LEAF.saturating_mul(self.len()))?;
        for seq in &mut self.list {
            seq.push(node.clone());
        }
        Ok(())
    }

    /// Turns every sequence that `is_inlined` rejects into a tree called `name`.
    pub(crate) fn wrap(
        &mut self,
        name: &str,
        is_inlined: impl Fn(&[Ast]) -> bool,
    ) -> Result<(), SwiftletError> {
        let wrapped = self.list.iter().filter(|seq| !is_inlined(seq)).count();
        self.grow(tree(name).saturating_mul(wrapped))?;
        for seq in &mut self.list {
            if !is_inlined(seq) {
                let children = take(seq);
                seq.push(Ast::Tree(name.to_string(), children));
            }
        }
        Ok(())
    }

    /// Adds the sequences of `other` to these.
    pub(crate) fn merge(&mut self, mut other: Self) {
        self.list.append(&mut other.list);
        self.bytes += take(&mut other.bytes);
    }

    /// Returns every sequence of `heads` followed by every one of `tails`.
    pub(crate) fn join(heads: Rc<Self>, mut tails: Self) -> Result<Self, SwiftletError> {
        if let ([_], [tail]) = (heads.list.as_slice(), tails.list.as_mut_slice()) {
            let mut heads = Self::owned(heads)?;
            heads.list[0].append(tail);
            heads.bytes += take(&mut tails.bytes);
            return Ok(heads);
        }
        // This is where memory explodes, so it is counted before anything is copied.
        let (left, right) = (heads.len(), tails.len());
        let count = left.saturating_mul(right);
        let nodes = |part: &Self, copies: usize| {
            (part.bytes.saturating_sub(LIST * part.len())).saturating_mul(copies)
        };
        let mut joined = Self::none(tails.memory);
        joined.grow(
            LIST.saturating_mul(count)
                .saturating_add(nodes(&heads, right))
                .saturating_add(nodes(&tails, left)),
        )?;
        joined.list.reserve_exact(count);
        for head in &heads.list {
            for tail in &tails.list {
                let seq = head.iter().chain(tail).cloned().collect();
                joined.list.push(seq);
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
            take(&mut self.list).into_iter().for_each(drop_all);
        }
    }
}
