//! Finds where the parser steps of two derivations differ, without going through all of them.

use crate::parser::earley_chart::{Backpointer, Chart, DottedRules, to_id};
use crate::parser_frontends::GrammarRules;

/// The list without steps, which all others start with.
const EMPTY: u32 = 0;

/// A shift or reduction of an LR parser, or all steps that build one tree.
#[derive(Clone, Copy)]
enum Step {
    /// Shifts a token of the chart.
    Shift(u32),
    /// Reduces the rule that ends at a place.
    Reduce(u32),
    /// Builds the tree whose steps are this list.
    Tree(u32),
}

/// A list of steps: those of `prev`, and one more.
#[derive(Clone, Copy)]
struct Node {
    prev: u32,
    /// A list further back. Following these takes a logarithmic number of moves to any earlier
    /// list. How far back it is only depends on `len`.
    jump: u32,
    len: u32,
    /// The list that `start` last found from here.
    recent: u32,
    step: Step,
}

/// The two trees that a comparison came to, the lower number first, and whether that swapped them.
type Pair = (u32, u32, bool);

/// The steps with which an LR parser would build each finished item.
///
/// Lists share their beginning. A tree continues the list of its first child, so a tree and
/// everything on its left edge are one list. Any other child is a single `Step::Tree`. A tree that
/// several items use has just one list, since it belongs to one completed item. So equal lists
/// nearly always have the same number. The exception are unfinished rules: `x "+" y` and
/// `x "+" z` have separate lists for `x "+"`.
pub(crate) struct Steps<'g> {
    rules: &'g DottedRules,
    grammar: &'g GrammarRules,
    nodes: Vec<Node>,
    /// The list of each finished item, by rank.
    items: Vec<u32>,
    /// Results for pairs of trees, at a position given by their numbers. A newer one replaces an
    /// older one. Without them, comparing trees that are nested on their right side would take
    /// time for every level.
    known: Vec<(u32, u32, Option<bool>)>,
    /// Buffer for `compare`.
    pairs: Vec<Pair>,
}

impl<'g> Steps<'g> {
    pub(crate) fn new(rules: &'g DottedRules, grammar: &'g GrammarRules) -> Self {
        Self {
            rules,
            grammar,
            nodes: vec![Node {
                prev: EMPTY,
                jump: EMPTY,
                len: 0,
                recent: EMPTY,
                step: Step::Tree(EMPTY),
            }],
            items: Vec::new(),
            known: Vec::new(),
            pairs: Vec::new(),
        }
    }

    /// Estimates how many bytes this uses.
    pub(crate) fn bytes(&self) -> usize {
        self.nodes.len() * size_of::<Node>()
            + self.items.len() * size_of::<u32>()
            + self.known.len() * size_of::<(u32, u32, Option<bool>)>()
    }

    /// Adds the item that gets the next rank. `reduced` is its place if its rule is complete.
    pub(crate) fn finish(&mut self, ranks: &[u32], best: &Backpointer, reduced: Option<u32>) {
        let (mut list, step) = self.derivation(ranks, best);
        if let Some(step) = step {
            list = self.push(list, step);
        }
        if let Some(place) = reduced {
            list = self.push(list, Step::Reduce(place));
        }
        self.items.push(list);
    }

    /// Returns whether `%left` and `%right` prefer the derivation `new` of an item to `best`, or
    /// `None` if they do not decide. Everything below both must be finished.
    pub(crate) fn prefers(
        &mut self,
        chart: &Chart,
        ranks: &[u32],
        new: &Backpointer,
        best: &Backpointer,
    ) -> Option<bool> {
        let (new, best) = (self.derivation(ranks, new), self.derivation(ranks, best));
        let result = self.decide(chart, new, best);
        #[cfg(test)]
        assert_eq!(result, self.decide_plainly(chart, new, best));
        result
    }

    fn decide(
        &mut self,
        chart: &Chart,
        (new, new_step): (u32, Option<Step>),
        (best, best_step): (u32, Option<Step>),
    ) -> Option<bool> {
        // The lists before the last step often decide, and the same two come up again for other
        // places where the item can end.
        let pair = (new.min(best), new.max(best), new > best);
        if let Some(result) = self.recall(pair) {
            return result;
        }
        let kept = to_id(self.nodes.len());
        let left = new_step.map_or(new, |step| self.push(new, step));
        let right = best_step.map_or(best, |step| self.push(best, step));
        let (result, is_early) = self.compare(chart, left, right, kept);
        // Most derivations are not kept, so neither are their lists.
        self.nodes.truncate(kept as usize);
        if is_early {
            self.remember(pair, result);
        }
        result
    }

    /// Returns the list for a derivation without its last step, and that step. If the list is a
    /// tree, it is whole already. The reduction of the item itself is left out.
    fn derivation(&self, ranks: &[u32], backpointer: &Backpointer) -> (u32, Option<Step>) {
        let list = |item: u32| self.items[ranks[item as usize] as usize - 1];
        match *backpointer {
            // Leo items only exist if no item has several derivations, and finished items have
            // just the best one.
            Backpointer::Init | Backpointer::Leo { .. } | Backpointer::Several(_) => (EMPTY, None),
            Backpointer::Scan { parent, token } => (list(parent), Some(Step::Shift(token))),
            Backpointer::Complete { parent, completer } => match (list(parent), list(completer)) {
                (EMPTY, tree) => (tree, None),
                (before, tree) => (before, Some(Step::Tree(tree))),
            },
        }
    }

    fn push(&mut self, prev: u32, step: Step) -> u32 {
        let before = self.node(prev);
        let jump = self.node(before.jump);
        // Two jumps of the same length become one, as when counting in skew binary numbers.
        let is_even = before.len - jump.len == jump.len - self.node(jump.jump).len;
        self.nodes.push(Node {
            prev,
            jump: if is_even { jump.jump } else { prev },
            len: before.len + 1,
            recent: to_id(self.nodes.len()),
            step,
        });
        to_id(self.nodes.len() - 1)
    }

    fn node(&self, list: u32) -> Node {
        self.nodes[list as usize]
    }

    /// Returns the first `len` steps of `list`.
    ///
    /// Successive calls for one list are mostly for places close to each other: a comparison goes
    /// forward by a few steps, and the next one starts a bit before the last. So this starts at
    /// the last place, if that is not too early, and stops at a place just after the right one.
    fn start(&mut self, list: u32, len: u32) -> u32 {
        const AHEAD: u32 = 2;
        let node = self.node(list);
        if node.len <= len {
            return list;
        }
        // `prefers` adds a step to a list that stays the same. That one remembers the place.
        let list = node.prev;
        let recent = self.node(list).recent;
        let is_usable = self.node(recent).len >= len;
        let mut found = if is_usable { recent } else { list };
        loop {
            let node = self.node(found);
            if node.len <= len + AHEAD {
                break;
            }
            found = if self.node(node.jump).len >= len + AHEAD {
                node.jump
            } else {
                node.prev
            };
        }
        self.nodes[list as usize].recent = found;
        while self.node(found).len > len {
            found = self.node(found).prev;
        }
        found
    }

    /// Returns the part of `list` up to the step after `start`, if there is one.
    fn next(&mut self, start: u32, list: u32) -> Option<u32> {
        (start != list).then(|| self.start(list, self.node(start).len + 1))
    }

    /// Returns the parts of both lists up to the first step that they do not share, or `None` for
    /// a list that ends before.
    fn split(&mut self, left: u32, right: u32) -> (Option<u32>, Option<u32>) {
        let len = self.node(left).len.min(self.node(right).len);
        let (mut a, mut b) = (self.start(left, len), self.start(right, len));
        if a == b {
            return (self.next(a, left), self.next(b, right));
        }
        loop {
            let (left, right) = (self.node(a), self.node(b));
            if left.prev == right.prev {
                return (Some(a), Some(b));
            }
            (a, b) = if left.jump == right.jump {
                (left.prev, right.prev)
            } else {
                (left.jump, right.jump)
            };
        }
    }

    /// Goes to the first step where the two lists differ, and decides by it. Also returns whether
    /// that needed none of the lists from `kept` on.
    ///
    /// This only ever goes into trees, not back out of them. If the steps so far are the same, the
    /// parser has the same trees on its stack. The two lists then have a different use for the
    /// last of them: one of them adds it to a rule that started earlier, and the other starts a
    /// rule with it. So they differ at the latest when either rule is reduced.
    fn compare(
        &mut self,
        chart: &Chart,
        mut left: u32,
        mut right: u32,
        kept: u32,
    ) -> (Option<bool>, bool) {
        let (rules, grammar) = (self.rules, self.grammar);
        let prefers_reduce = |place: u32, token: u32| {
            grammar.prefers_reduce(rules.rule(place), &chart.tokens[token].terminal)
        };
        let mut pairs = std::mem::take(&mut self.pairs);
        let mut next = self.split(left, right);
        let whole = (left, right);
        let mut is_early = true;
        let result = loop {
            let (Some(a), Some(b)) = next else {
                is_early = false;
                // Only a whole derivation can end first: the other one may go on with rules that
                // match nothing more.
                debug_assert!(pairs.is_empty());
                debug_assert!(
                    (next.0.is_none() && left == whole.0) || (next.1.is_none() && right == whole.1)
                );
                break None;
            };
            is_early &= a < kept && b < kept;
            let is_same = match (self.node(a).step, self.node(b).step) {
                (Step::Tree(a), Step::Tree(b)) if a == b => true,
                (Step::Tree(tree), Step::Tree(other)) => {
                    let after = self.split(tree, other);
                    next = match after {
                        (None, None) => (self.next(a, left), self.next(b, right)),
                        (None, _) => {
                            right = other;
                            (self.next(a, left), after.1)
                        }
                        (_, None) => {
                            left = tree;
                            (after.0, self.next(b, right))
                        }
                        _ => {
                            let pair = (tree.min(other), tree.max(other), tree > other);
                            if let Some(result) = self.recall(pair) {
                                break result;
                            }
                            pairs.push(pair);
                            (left, right) = (tree, other);
                            after
                        }
                    };
                    continue;
                }
                (Step::Tree(tree), _) => {
                    left = tree;
                    next.0 = Some(self.start(tree, 1));
                    continue;
                }
                (_, Step::Tree(tree)) => {
                    right = tree;
                    next.1 = Some(self.start(tree, 1));
                    continue;
                }
                (Step::Reduce(place), Step::Shift(token)) => {
                    break prefers_reduce(place, token);
                }
                (Step::Shift(token), Step::Reduce(place)) => {
                    break prefers_reduce(place, token).map(|reduce| !reduce);
                }
                (Step::Shift(a), Step::Shift(b)) => {
                    a == b || chart.tokens[a].terminal == chart.tokens[b].terminal
                }
                (Step::Reduce(a), Step::Reduce(b)) => a == b,
            };
            if !is_same {
                break None;
            }
            next = (self.next(a, left), self.next(b, right));
        };
        for pair in pairs.drain(..) {
            self.remember(pair, result);
        }
        self.pairs = pairs;
        (result, is_early)
    }

    fn slot(&self, (a, b, _): Pair) -> usize {
        let hash = (u64::from(a) << 32 | u64::from(b)).wrapping_mul(0x9e37_79b9_7f4a_7c15);
        (hash >> 32) as usize & (self.known.len() - 1)
    }

    fn recall(&self, pair: Pair) -> Option<Option<bool>> {
        if self.known.is_empty() {
            return None;
        }
        let (a, b, result) = self.known[self.slot(pair)];
        ((a, b) == (pair.0, pair.1)).then(|| result.map(|is_first| is_first != pair.2))
    }

    fn remember(&mut self, pair: Pair, result: Option<bool>) {
        // Starting again from time to time costs little, as most results are used soon.
        let size = (self.nodes.len() / 2).next_power_of_two();
        if self.known.len() < size {
            self.known = vec![(EMPTY, EMPTY, None); size];
        }
        let slot = self.slot(pair);
        self.known[slot] = (pair.0, pair.1, result.map(|is_first| is_first != pair.2));
    }

    /// Does the same as `decide` by going through all steps.
    #[cfg(test)]
    fn decide_plainly(
        &self,
        chart: &Chart,
        new: (u32, Option<Step>),
        best: (u32, Option<Step>),
    ) -> Option<bool> {
        let steps = |(list, last): (u32, Option<Step>)| {
            let (mut steps, mut lists) = (Vec::new(), vec![list]);
            match last {
                Some(Step::Tree(tree)) => lists.push(tree),
                last => steps.extend(last),
            }
            while let Some(list) = lists.pop() {
                if list == EMPTY {
                    continue;
                }
                let node = self.node(list);
                lists.push(node.prev);
                match node.step {
                    Step::Tree(tree) => lists.push(tree),
                    step => steps.push(step),
                }
            }
            steps.into_iter().rev()
        };
        let terminal = |token: u32| &chart.tokens[token].terminal;
        let rule = |place: u32| self.rules.rule(place);
        for steps in steps(new).zip(steps(best)) {
            match steps {
                (Step::Shift(a), Step::Shift(b)) if terminal(a) == terminal(b) => {}
                (Step::Reduce(a), Step::Reduce(b)) if std::ptr::eq(rule(a), rule(b)) => {}
                (Step::Reduce(place), Step::Shift(token)) => {
                    return self.grammar.prefers_reduce(rule(place), terminal(token));
                }
                (Step::Shift(token), Step::Reduce(place)) => {
                    let reduce = self.grammar.prefers_reduce(rule(place), terminal(token));
                    return reduce.map(|reduce| !reduce);
                }
                _ => return None,
            }
        }
        None
    }
}
