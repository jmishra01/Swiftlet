//! Parsing that goes on after an error, to find all of them.
//!
//! The text is read twice. The first time only follows the states of the parser. Where no token
//! fits, it skips to one that `%recover` lists and decides which part of the text is wrong. The
//! second time builds the tree, with a node `_error` for each such part.

use super::*;

/// The name of the node for a part of the text that is wrong. No rule can build a node with it,
/// since names that start with `_` are hidden.
const ERROR_NODE: &str = "_error";

/// How many steps to look for other tokens that avoid an error.
const MAX_STEPS: usize = 10_000;

/// Brackets that belong together in every grammar.
const PAIRS: [(&str, &str); 3] = [("(", ")"), ("[", "]"), ("{", "}")];

/// An entry of a parser stack, with the index of the one below it. Stacks share their entries.
struct Entry {
    below: usize,
    state: usize,
    /// Where the symbol starts in the text.
    start: usize,
}

/// All entries. The first one is the bottom of every stack.
struct Stacks(Vec<Entry>);

impl Stacks {
    fn push(&mut self, below: usize, state: usize, start: usize) -> usize {
        self.0.push(Entry {
            below,
            state,
            start,
        });
        self.0.len() - 1
    }

    /// Returns the entries of a stack from the top down to the one above the bottom.
    fn above_bottom(&self, stack: usize) -> impl Iterator<Item = (usize, &Entry)> {
        let mut next = stack;
        std::iter::from_fn(move || {
            (next != 0).then(|| {
                let entry = (next, &self.0[next]);
                next = entry.1.below;
                entry
            })
        })
    }

    fn states(&self, stack: usize) -> Vec<usize> {
        let mut states: Vec<usize> = self.above_bottom(stack).map(|(_, it)| it.state).collect();
        states.reverse();
        states
    }

    fn is_same(&self, mut a: usize, mut b: usize) -> bool {
        while a != b {
            if a == 0 || b == 0 || self.0[a].state != self.0[b].state {
                return false;
            }
            (a, b) = (self.0[a].below, self.0[b].below);
        }
        true
    }
}

/// What a terminal does to a stack.
enum Followed {
    Accepted,
    /// The stack before the terminal was shifted, and after that.
    Shifted(usize, usize),
    /// The state with a conflict.
    Conflict(usize),
    Failed,
}

/// What the second reading has to do.
enum Step {
    Token(Lookahead),
    Error(WrongPart),
    /// The text was complete before these tokens.
    Rest(Vec<Lookahead>, Span),
}

/// A part of the text that is wrong. A node `_error` takes the place of what belongs there.
struct WrongPart {
    /// Rules are finished as if this terminal came next, before the rest is done.
    finish: Option<usize>,
    /// How many entries of the stack are left.
    kept: usize,
    /// The state after the node.
    state: usize,
    /// The tokens that were skipped.
    skipped: Vec<Lookahead>,
    /// The text that was skipped, which can also have parts that are not a token.
    span: Span,
}

/// A place to go on at.
struct Place {
    part: WrongPart,
    /// The stack with the node in it.
    stack: usize,
    /// Whether the node ends before the token that was found, which still has to be read.
    is_before: bool,
}

/// The stack at an error, or what it becomes when a terminal that fits finishes some rules.
struct Variant {
    finish: Option<usize>,
    stack: usize,
}

/// Where the tokenizer is.
#[derive(Clone)]
struct Mark {
    cursor: (usize, usize),
    lines: Option<Box<Lines>>,
}

impl Mark {
    fn new(tokenizer: &Tokenizer) -> Self {
        Self {
            cursor: tokenizer.position(),
            lines: tokenizer.lines().cloned().map(Box::new),
        }
    }

    fn restore(&self, tokenizer: &mut Tokenizer) {
        tokenizer.set_lines(self.lines.clone());
        tokenizer.commit_position(self.cursor.0, self.cursor.1);
    }
}

/// A state of the parser from which everything before it is settled.
struct Checkpoint {
    stack: usize,
    steps: usize,
    mark: Mark,
}

/// What is next in a text that is skipped.
enum Next {
    Token(Lookahead),
    /// Text that is no token, between these offsets.
    Unknown(usize, usize),
    End,
}

/// A non-terminal and what is known about its rules.
struct Part {
    /// The number of one of its rules.
    rule: usize,
    is_helper: bool,
    is_start: bool,
    /// The terminals of `%recover` that its rules end with.
    ends_with: FxHashSet<usize>,
    /// The same, including those that the last part of a rule ends with.
    may_end_with: FxHashSet<usize>,
    /// The parts that can be just this one.
    parents: Vec<Parent>,
}

struct Parent {
    part: usize,
    /// Whether the parent is only a choice between parts, so that it always is just one of them.
    is_choice: bool,
}

/// The brackets that are open where parsing stopped, and those opened and closed since then.
#[derive(Clone)]
struct Open {
    /// Brackets on the stack, the last one first.
    on_stack: Vec<usize>,
    /// How many of them were closed.
    closed: usize,
    /// Brackets in the skipped text.
    skipped: Vec<usize>,
}

impl Open {
    /// Returns how many brackets on the stack were closed, if none in the skipped text are open.
    fn level(&self) -> Option<usize> {
        self.skipped.is_empty().then_some(self.closed)
    }

    fn open(&mut self, pair: usize) {
        self.skipped.push(pair);
    }

    /// Closes a bracket. One that does not match what is open has no effect.
    fn close(&mut self, pair: usize) {
        if let Some(at) = self.skipped.iter().rposition(|open| *open == pair) {
            self.skipped.truncate(at);
        } else if self.skipped.is_empty() && self.on_stack.get(self.closed) == Some(&pair) {
            self.closed += 1;
        }
    }
}

/// What it takes to go on after errors with one parser.
struct Recovery<'p> {
    parser: &'p LrParser,
    /// All terminals, to read text that is skipped.
    all: Expected,
    /// Whether the parser can go on at each terminal.
    is_end: Vec<bool>,
    parts: Vec<Part>,
    /// Terminals that open and close a pair.
    pairs: Vec<(usize, usize)>,
    /// The pair that the symbol before a state opens or closes.
    opens: FxHashMap<usize, usize>,
    closes: FxHashMap<usize, usize>,
}

impl<'p> Recovery<'p> {
    fn new(parser: &'p LrParser) -> Self {
        let table = &parser.table;
        let lexer = parser.parser_frontend.get_lexer();
        let grammar = parser.parser_frontend.get_parser();
        let mut is_end: Vec<bool> = table
            .terminals()
            .iter()
            .map(|symbol| grammar.recover().contains(symbol))
            .collect();
        let mut pairs = Vec::new();
        if let Some(terminals) = &parser.indent {
            pairs.push((terminals.indent, terminals.dedent));
            let closing = terminals.closing.iter().copied();
            pairs.extend(terminals.opening.iter().copied().zip(closing));
            // Behind a line, a block can follow that belongs to it.
            is_end[terminals.dedent] |= !grammar.recover().is_empty();
        }
        let number = |text: &str| {
            table.terminals().iter().position(|symbol| {
                let def = lexer.get_terminal_def(symbol);
                def.is_some_and(|def| def.value == text)
            })
        };
        for (open, close) in PAIRS {
            if let (Some(open), Some(close)) = (number(open), number(close))
                && !pairs.contains(&(open, close))
            {
                pairs.push((open, close));
            }
        }
        let (mut opens, mut closes) = (FxHashMap::default(), FxHashMap::default());
        for state in 0..table.states() {
            for (pair, (open, close)) in pairs.iter().enumerate() {
                for (terminal, after) in [(*open, &mut opens), (*close, &mut closes)] {
                    if let Cell::Shift(next) = table.action(state, terminal) {
                        after.insert(next as usize, pair);
                    }
                }
            }
        }
        Self {
            all: table.expect_all(lexer),
            parts: find_parts(parser, &is_end),
            parser,
            is_end,
            pairs,
            opens,
            closes,
        }
    }

    fn goto(&self, state: usize, part: usize) -> Option<usize> {
        self.parser.table.goto(state, self.parts[part].rule)
    }

    /// Applies the reductions that `terminal` leads to, and then shifts it. New symbols without any
    /// text start at `at`.
    fn follow(&self, stacks: &mut Stacks, stack: usize, terminal: usize, at: usize) -> Followed {
        let Self { parser, .. } = self;
        let mut top = stack;
        for _ in 0..=MAX_REDUCTIONS + stacks.0.len() * parser.rules.len() {
            let state = stacks.0[top].state;
            match parser.table.action(state, terminal) {
                Cell::Accept => return Followed::Accepted,
                Cell::Shift(next) => {
                    return Followed::Shifted(top, stacks.push(top, next as usize, at));
                }
                Cell::Reduce(rule) => {
                    let rule = rule as usize;
                    let (mut below, mut start) = (top, at);
                    for _ in 0..parser.shapes[rule].len {
                        (below, start) = (stacks.0[below].below, stacks.0[below].start);
                    }
                    let Some(next) = parser.table.goto(stacks.0[below].state, rule) else {
                        return Followed::Failed;
                    };
                    top = stacks.push(below, next, start);
                }
                Cell::Conflict => return Followed::Conflict(state),
                Cell::Error => return Followed::Failed,
            }
        }
        Followed::Failed
    }

    fn fits(&self, stacks: &mut Stacks, stack: usize, terminal: usize, at: usize) -> bool {
        let count = stacks.0.len();
        let followed = self.follow(stacks, stack, terminal, at);
        stacks.0.truncate(count);
        matches!(followed, Followed::Accepted | Followed::Shifted(..))
    }

    /// Reads the text, and returns what to do with each token and the errors. Stops at a conflict.
    fn read(
        &self,
        tokenizer: &mut Tokenizer,
        max_errors: usize,
        memory: &Memory,
    ) -> Result<(Vec<Step>, Vec<SwiftletError>), SwiftletError> {
        let Self { parser, .. } = self;
        let mut stacks = Stacks(vec![Entry {
            below: 0,
            state: 0,
            start: 0,
        }]);
        let mut stack = 0;
        let mut steps = Vec::new();
        let mut errors = Vec::new();
        let mut last_place = None;
        let mut settled = Checkpoint {
            stack,
            steps: 0,
            mark: Mark::new(tokenizer),
        };
        loop {
            tokenizer.start_line();
            let mark = Mark::new(tokenizer);
            let at = mark.cursor.0;
            let state = stacks.0[stack].state;
            let lookahead = parser.any_lookahead(tokenizer, state);
            let start = lookahead.probe.start.max(at);
            match self.follow(&mut stacks, stack, lookahead.terminal, start) {
                Followed::Accepted => return Ok((steps, errors)),
                Followed::Shifted(_, next) => {
                    stack = next;
                    steps.push(Step::Token(lookahead));
                    if self.is_end[lookahead.terminal] {
                        settled = Checkpoint {
                            stack,
                            steps: steps.len(),
                            mark: Mark::new(tokenizer),
                        };
                    }
                    continue;
                }
                Followed::Conflict(state) => {
                    return Err(parser.conflict(state, lookahead.terminal));
                }
                Followed::Failed => {}
            }

            let change = tokenizer.lines().and_then(|lines| lines.change);
            // Other tokens may avoid the error, as in a text without any.
            if let Some(tokens) = self.find_other_tokens(tokenizer, &stacks, &settled, at) {
                if tokens.is_empty() {
                    // The text can end here.
                    return Ok((steps, errors));
                }
                stack = settled.stack;
                steps.truncate(settled.steps);
                for token in tokens {
                    let followed =
                        self.follow(&mut stacks, stack, token.terminal, token.probe.start);
                    if let Followed::Shifted(_, next) = followed {
                        stack = next;
                        steps.push(Step::Token(token));
                    }
                }
                settled = Checkpoint {
                    stack,
                    steps: steps.len(),
                    mark: Mark::new(tokenizer),
                };
                continue;
            }

            mark.restore(tokenizer);
            if let Some(lines) = tokenizer.lines_mut() {
                lines.change = change;
            }
            let expected = parser.table.expected(state);
            let fitting: Vec<&(usize, Arc<TerminalDef>)> = expected
                .iter()
                .filter(|(terminal, _)| self.fits(&mut stacks, stack, *terminal, at))
                .collect();
            // After a part that is too short, the same token may not fit again.
            let place = tokenizer.get_start();
            if last_place != Some(place) {
                errors.push(parser.rejection(tokenizer, fitting.iter().map(|(_, def)| def)));
                last_place = Some(place);
                // Every error has a copy of the text.
                memory.add(tokenizer.get_text().len())?;
            }
            let is_last = errors.len() >= max_errors;
            if change == Some(Change::NoSuchLevel) && !is_last {
                // The line is still part of the closest block.
                if let Some(lines) = tokenizer.lines_mut() {
                    lines.accept_level();
                }
                continue;
            }

            let fitting: Vec<usize> = fitting.iter().map(|(terminal, _)| *terminal).collect();
            if fitting.is_empty() && self.fits(&mut stacks, stack, END, at) {
                let (rest, span) = self.rest(tokenizer);
                steps.push(Step::Rest(rest, span));
                return Ok((steps, errors));
            }
            let variants = self.variants(&mut stacks, stack, &fitting, at);
            let (place, token) =
                self.find_place(tokenizer, &mut stacks, &variants, &fitting, is_last);
            stack = place.stack;
            steps.push(Step::Error(place.part));
            if place.is_before {
                match self.follow(&mut stacks, stack, token.terminal, token.probe.start) {
                    Followed::Shifted(_, next) => stack = next,
                    _ => return Ok((steps, errors)),
                }
                steps.push(Step::Token(token));
            }
            if let Some(terminals) = &parser.indent {
                let brackets = self.open_brackets(&stacks, stack).into_iter();
                let brackets = brackets.filter(|pair| {
                    let (open, _) = self.pairs[*pair];
                    terminals.opening.contains(&open)
                });
                tokenizer.set_brackets(brackets.count());
            }
            settled = Checkpoint {
                stack,
                steps: steps.len(),
                mark: Mark::new(tokenizer),
            };
        }
    }

    /// Looks for other tokens from `settled` on that lead to a token of `%recover` behind the error
    /// at `at`, or to the end of the text. The tokenizer is behind them then.
    fn find_other_tokens(
        &self,
        tokenizer: &mut Tokenizer,
        stacks: &Stacks,
        settled: &Checkpoint,
        at: usize,
    ) -> Option<Vec<Lookahead>> {
        let from = SearchStart {
            states: stacks.states(settled.stack),
            cursor: settled.mark.cursor,
            lines: settled.mark.lines.clone(),
        };
        let mut tokens = self
            .parser
            .search_tokens(tokenizer, from, MAX_STEPS, |token| {
                self.is_end[token.terminal] && token.probe.start >= at && !token.probe.is_empty()
            })?;
        // Goes through them again, since the search does not leave the tokenizer behind the last one.
        settled.mark.restore(tokenizer);
        for token in &mut tokens {
            self.take(tokenizer, token);
        }
        Some(tokens)
    }

    /// Moves the tokenizer behind a token that is known.
    fn take(&self, tokenizer: &mut Tokenizer, token: &Lookahead) {
        let Some(terminals) = &self.parser.indent else {
            tokenizer.commit_position(token.probe.next_start, token.probe.next_line);
            return;
        };
        if self.parser.next_change(terminals, tokenizer).is_none() {
            tokenizer.commit_position(token.probe.next_start, token.probe.next_line);
            LrParser::follow_line(terminals, tokenizer, token);
        }
    }

    /// Returns the stack at an error, and what it becomes if each terminal that fits finishes the
    /// rules before it. So a part that is complete does not count as wrong because of what follows.
    fn variants(
        &self,
        stacks: &mut Stacks,
        stack: usize,
        fitting: &[usize],
        at: usize,
    ) -> Vec<Variant> {
        let mut variants = vec![Variant {
            finish: None,
            stack,
        }];
        for terminal in fitting {
            let count = stacks.0.len();
            if let Followed::Shifted(before, _) = self.follow(stacks, stack, *terminal, at)
                && !variants.iter().any(|it| stacks.is_same(it.stack, before))
            {
                variants.push(Variant {
                    finish: Some(*terminal),
                    stack: before,
                });
            } else {
                stacks.0.truncate(count);
            }
        }
        variants
    }

    /// Returns the pairs that are open on a stack, the last one first.
    fn open_brackets(&self, stacks: &Stacks, stack: usize) -> Vec<usize> {
        let mut closed = Vec::new();
        let mut open = Vec::new();
        for (_, entry) in stacks.above_bottom(stack) {
            if let Some(pair) = self.closes.get(&entry.state) {
                closed.push(*pair);
            } else if let Some(pair) = self.opens.get(&entry.state)
                && closed.pop().is_none()
            {
                open.push(*pair);
            }
        }
        open
    }

    /// Skips text until the parser can go on, and returns where and the token that it found.
    fn find_place(
        &self,
        tokenizer: &mut Tokenizer,
        stacks: &mut Stacks,
        variants: &[Variant],
        fitting: &[usize],
        is_last: bool,
    ) -> (Place, Lookahead) {
        let mark = Mark::new(tokenizer);
        let is_possible = !is_last && self.is_end.contains(&true);
        if is_possible && let Some(found) = self.before_block(tokenizer, stacks, variants, fitting)
        {
            return found;
        }
        // If a bracket is never closed, the second try does not wait for it.
        for waits in [true, false] {
            if is_possible && let Some(found) = self.skip(tokenizer, stacks, variants, Some(waits))
            {
                return found;
            }
            mark.restore(tokenizer);
            tokenizer.set_brackets(0);
        }
        let found = self.skip(tokenizer, stacks, variants, None);
        found.expect("the start rule can take the whole text")
    }

    /// A line that a block has to follow is a part of its own if there is no block, so nothing has to
    /// be skipped.
    fn before_block(
        &self,
        tokenizer: &Tokenizer,
        stacks: &mut Stacks,
        variants: &[Variant],
        fitting: &[usize],
    ) -> Option<(Place, Lookahead)> {
        let terminals = self.parser.indent.as_ref()?;
        if fitting != [terminals.indent] || !self.is_end[terminals.newline] {
            return None;
        }
        let (at, line) = tokenizer.position();
        let token = Lookahead::between(terminals.newline, (at, line));
        let level = (None, Some(0));
        let place = self.fit(stacks, &variants[..1], &token, at, level, true)?;
        (place.part.kept < self.height(stacks, variants[0].stack)).then_some((place, token))
    }

    fn height(&self, stacks: &Stacks, stack: usize) -> usize {
        stacks.above_bottom(stack).count() + 1
    }

    /// Skips text until the parser can go on at a token of `%recover`. `waits` is whether brackets
    /// have to be closed before that. Without it, skips everything.
    fn skip(
        &self,
        tokenizer: &mut Tokenizer,
        stacks: &mut Stacks,
        variants: &[Variant],
        waits: Option<bool>,
    ) -> Option<(Place, Lookahead)> {
        let from = tokenizer.position().0;
        let mut open = Open {
            on_stack: self.open_brackets(stacks, variants[0].stack),
            closed: 0,
            skipped: Vec::new(),
        };
        let mut skipped = Vec::new();
        let mut span = Span::NONE;
        let mut is_first = true;
        // Where the parser cannot go on stays the same for the same terminal and brackets.
        let mut failed = FxHashSet::default();
        loop {
            let token = match self.next(tokenizer) {
                Next::Token(token) => token,
                Next::Unknown(start, end) => {
                    span = span.join(Span::new(start, end));
                    is_first = false;
                    continue;
                }
                Next::End if waits.is_some() => return None,
                Next::End => {
                    let token = self.parser.sentinel(END);
                    let level = (None, None);
                    let mut place = self.fit(stacks, variants, &token, from, level, false)?;
                    place.part.skipped = skipped;
                    place.part.span = span;
                    return Some((place, token));
                }
            };
            let before = open.level();
            let opened = self.pairs.iter().position(|pair| pair.0 == token.terminal);
            let closed = self.pairs.iter().position(|pair| pair.1 == token.terminal);
            if let Some(pair) = opened {
                open.open(pair);
            } else if let Some(pair) = closed {
                open.close(pair);
            }
            let level = (before, open.level());
            let token_span = Span::new(token.probe.start, token.probe.next_start);
            if let Some(waits) = waits
                && self.is_end[token.terminal]
            {
                let tries = [true, waits && !is_first];
                for is_strict in &tries[usize::from(!waits)..] {
                    if level == (None, None) && *is_strict {
                        break;
                    }
                    let key = (token.terminal, level, *is_strict);
                    if failed.contains(&key) {
                        continue;
                    }
                    let Some(mut place) =
                        self.fit(stacks, variants, &token, from, level, *is_strict)
                    else {
                        failed.insert(key);
                        continue;
                    };
                    if !self.fits_block(tokenizer, stacks, &place, &token) {
                        continue;
                    }
                    if !place.is_before {
                        skipped.push(token);
                        span = span.join(token_span);
                    }
                    place.part.skipped = skipped;
                    place.part.span = span;
                    return Some((place, token));
                }
            }
            skipped.push(token);
            span = span.join(token_span);
            is_first = false;
        }
    }

    /// Returns whether a block can follow, if there is one behind the line that `token` ends.
    /// Otherwise it belongs to what is wrong.
    fn fits_block(
        &self,
        tokenizer: &mut Tokenizer,
        stacks: &mut Stacks,
        place: &Place,
        token: &Lookahead,
    ) -> bool {
        let Some(terminals) = &self.parser.indent else {
            return true;
        };
        tokenizer.start_line();
        if !tokenizer.lines().is_some_and(Lines::is_deeper) {
            return true;
        }
        let at = token.probe.start;
        let mut stack = place.stack;
        if place.is_before {
            match self.follow(stacks, stack, token.terminal, at) {
                Followed::Shifted(_, next) => stack = next,
                _ => return false,
            }
        }
        self.fits(stacks, stack, terminals.indent, at)
    }

    /// Skips everything up to the end of the text.
    fn rest(&self, tokenizer: &mut Tokenizer) -> (Vec<Lookahead>, Span) {
        let (mut tokens, mut span) = (Vec::new(), Span::NONE);
        loop {
            let (start, end) = match self.next(tokenizer) {
                Next::Token(token) => {
                    tokens.push(token);
                    (token.probe.start, token.probe.next_start)
                }
                Next::Unknown(start, end) => (start, end),
                Next::End => return (tokens, span),
            };
            span = span.join(Span::new(start, end));
        }
    }

    /// Returns the next token of the text, whether it fits or not.
    fn next(&self, tokenizer: &mut Tokenizer) -> Next {
        let Self { parser, .. } = self;
        if let Some(terminals) = &parser.indent
            && let Some(change) = parser.next_change(terminals, tokenizer)
        {
            if change.terminal != UNEXPECTED {
                return Next::Token(change);
            }
            if let Some(lines) = tokenizer.lines_mut() {
                lines.accept_level();
            }
            return self.next(tokenizer);
        }
        loop {
            if tokenizer.at_end() {
                return self.next_at_end(tokenizer);
            }
            let token = parser.next_token::<false>(tokenizer, 0, &self.all);
            if token.terminal == UNEXPECTED || token.probe.is_empty() {
                let (from, line) = tokenizer.position();
                let start = tokenizer.get_start();
                let text = tokenizer.get_text();
                let end = start + text[start..].chars().next().map_or(1, char::len_utf8);
                let line = line + count_newlines(&text[from..end]);
                tokenizer.commit_position(end, line);
                if let Some(lines) = tokenizer.lines_mut() {
                    lines.place = crate::indent::Place::Inside;
                }
                return Next::Unknown(start, end);
            }
            if let Some(terminals) = &parser.indent {
                if token.terminal == terminals.newline
                    && tokenizer.lines().is_some_and(|lines| lines.brackets > 0)
                {
                    continue;
                }
                LrParser::follow_line(terminals, tokenizer, &token);
            }
            return Next::Token(token);
        }
    }

    /// Ends the last line and all blocks, one after the other.
    fn next_at_end(&self, tokenizer: &mut Tokenizer) -> Next {
        let cursor = tokenizer.position();
        let (Some(terminals), Some(lines)) = (&self.parser.indent, tokenizer.lines_mut()) else {
            return Next::End;
        };
        if lines.place == crate::indent::Place::Inside {
            lines.place = crate::indent::Place::After;
            lines.line_end = cursor;
            return Next::Token(Lookahead::between(terminals.newline, cursor));
        }
        if lines.has_block() {
            lines.end_block();
            let end = lines.line_end;
            return Next::Token(Lookahead::between(terminals.dedent, end));
        }
        Next::End
    }

    /// Looks for the smallest part that can be wrong so that parsing goes on at `token`: behind it if
    /// the part ends with it, or before it.
    ///
    /// `level` has the number of brackets on the stack that were closed before and after the token, or
    /// `None` if others are still open. A part may only contain whole pairs of brackets. Unless
    /// `is_strict`, some can be open.
    fn fit(
        &self,
        stacks: &mut Stacks,
        variants: &[Variant],
        token: &Lookahead,
        from: usize,
        level: (Option<usize>, Option<usize>),
        is_strict: bool,
    ) -> Option<Place> {
        let is_level = |open: usize, level: Option<usize>| match level {
            Some(level) if is_strict => open == level,
            Some(level) => open >= level,
            None => !is_strict,
        };
        // Starts as late as possible.
        let mut best: Option<(usize, Place)> = None;
        for variant in variants {
            let (mut stack, mut start) = (variant.stack, from);
            let (mut open, mut closed) = (0, 0);
            loop {
                if best.as_ref().is_some_and(|(found, _)| *found >= start) {
                    break;
                }
                let can_be = (is_level(open, level.0), is_level(open, level.1));
                if let Some((part, is_before)) = self.choose(stacks, stack, token, can_be) {
                    let state = self.goto(stacks.0[stack].state, part)?;
                    let place = Place {
                        part: WrongPart {
                            finish: variant.finish,
                            kept: self.height(stacks, stack),
                            state,
                            skipped: Vec::new(),
                            span: Span::NONE,
                        },
                        stack: stacks.push(stack, state, start),
                        is_before,
                    };
                    best = Some((start, place));
                    break;
                }
                if stack == 0 {
                    break;
                }
                let entry = &stacks.0[stack];
                if self.closes.contains_key(&entry.state) {
                    closed += 1;
                } else if self.opens.contains_key(&entry.state) {
                    if closed > 0 {
                        closed -= 1;
                    } else {
                        open += 1;
                    }
                }
                (stack, start) = (entry.below, entry.start);
            }
        }
        best.map(|(_, place)| place)
    }

    /// Chooses what the node `_error` stands for on top of `stack`, and whether it ends before
    /// `token`. `can_be` tells whether it may end before the token, or behind it.
    fn choose(
        &self,
        stacks: &mut Stacks,
        stack: usize,
        token: &Lookahead,
        can_be: (bool, bool),
    ) -> Option<(usize, bool)> {
        let Lookahead { terminal, probe } = *token;
        let state = stacks.0[stack].state;
        let possible: Vec<usize> = (0..self.parts.len())
            .filter(|part| self.goto(state, *part).is_some())
            .collect();
        if possible.is_empty() {
            return None;
        }
        let is_named = |part: &usize| !self.parts[*part].is_helper && !self.parts[*part].is_start;
        let behind = |ends: fn(&Part) -> &FxHashSet<usize>| {
            let mut parts = possible.iter().copied().filter(is_named);
            let found = parts.find(|part| ends(&self.parts[*part]).contains(&terminal))?;
            let is_possible = |part: usize| possible.contains(&part);
            Some((self.outermost(found, true, is_possible), false))
        };
        if can_be.1
            && let Some(found) = behind(|part| &part.ends_with)
        {
            return Some(found);
        }
        if can_be.0 {
            let fitting: Vec<usize> = possible
                .iter()
                .copied()
                .filter(|part| {
                    let Some(next) = self.goto(state, *part) else {
                        return false;
                    };
                    if self.parser.table.action(next, terminal) == Cell::Error {
                        return false;
                    }
                    let count = stacks.0.len();
                    let after = stacks.push(stack, next, probe.start);
                    let fits = self.fits(stacks, after, terminal, probe.start);
                    stacks.0.truncate(count);
                    fits
                })
                .collect();
            if let Some(part) = fitting.iter().copied().find(is_named) {
                let fits = |part: usize| fitting.contains(&part);
                return Some((self.outermost(part, false, fits), true));
            }
            // Behind the start rule, only the text can end.
            let others = fitting.iter().copied();
            let mut others = others.filter(|part| self.parts[*part].is_helper || terminal == END);
            if let Some(part) = others.next() {
                return Some((part, true));
            }
        }
        if !can_be.1 {
            return None;
        }
        let mut helpers = possible.iter().filter(|part| self.parts[**part].is_helper);
        let helper = helpers.find(|part| self.parts[**part].ends_with.contains(&terminal));
        helper
            .map(|part| (*part, false))
            .or_else(|| behind(|part| &part.may_end_with))
    }

    /// Goes from a part to those that are just this part, as far as `can_be` allows, and returns the
    /// last one that is not a helper.
    fn outermost(&self, part: usize, only_choices: bool, can_be: impl Fn(usize) -> bool) -> usize {
        let mut seen = vec![part];
        let mut last = part;
        loop {
            let parents = self.parts[seen[seen.len() - 1]].parents.iter();
            let mut parents = parents.filter(|parent| parent.is_choice || !only_choices);
            let is_new = |parent: &&Parent| {
                let part = parent.part;
                !self.parts[part].is_start && can_be(part) && !seen.contains(&part)
            };
            let Some(next) = parents.find(is_new).map(|parent| parent.part) else {
                return last;
            };
            if !self.parts[next].is_helper {
                last = next;
            }
            seen.push(next);
        }
    }
}

/// Collects what is known about the non-terminals of a grammar.
fn find_parts(parser: &LrParser, is_end: &[bool]) -> Vec<Part> {
    let rules = &parser.rules;
    let terminals = parser.table.terminals().iter().enumerate();
    let ends: FxHashMap<&Arc<Symbol>, usize> = terminals
        .filter(|(id, _)| is_end[*id])
        .map(|(id, symbol)| (symbol, id))
        .collect();
    let nullable = nullable_set(rules);
    let mut ids: FxHashMap<&Arc<Symbol>, usize> = FxHashMap::default();
    let mut parts: Vec<Part> = Vec::new();
    for (rule, it) in rules.iter().enumerate() {
        if it.origin.as_str() == ROOT_RULE || ids.contains_key(&it.origin) {
            continue;
        }
        ids.insert(&it.origin, parts.len());
        parts.push(Part {
            rule,
            is_helper: it.rule_option.is_helper(),
            is_start: it.origin.as_str() == parser.parser_conf.start,
            ends_with: FxHashSet::default(),
            may_end_with: FxHashSet::default(),
            parents: Vec::new(),
        });
    }

    // For each part, the parts that its rules can end with.
    let mut last_parts: Vec<FxHashSet<usize>> = vec![FxHashSet::default(); parts.len()];
    let mut is_choice = vec![true; parts.len()];
    for rule in rules {
        let Some(&id) = ids.get(&rule.origin) else {
            continue;
        };
        is_choice[id] &= matches!(rule.expansion.as_slice(), [only] if ids.contains_key(only));
        for symbol in rule.expansion.iter().rev() {
            if let Some(end) = ends.get(symbol) {
                parts[id].ends_with.insert(*end);
                parts[id].may_end_with.insert(*end);
            }
            if let Some(last) = ids.get(symbol) {
                last_parts[id].insert(*last);
            }
            if !nullable.contains(symbol) {
                break;
            }
        }
    }
    let mut has_changed = true;
    while has_changed {
        has_changed = false;
        for (id, last) in last_parts.iter().enumerate() {
            for last in last {
                let more = parts[*last].may_end_with.clone();
                let count = parts[id].may_end_with.len();
                parts[id].may_end_with.extend(more);
                has_changed |= parts[id].may_end_with.len() > count;
            }
        }
    }
    for rule in rules {
        if let [only] = rule.expansion.as_slice()
            && let (Some(&parent), Some(&part)) = (ids.get(&rule.origin), ids.get(only))
            && parent != part
        {
            let is_alias = rules[parts[part].rule].rule_option.is_alias();
            parts[part].parents.push(Parent {
                part: parent,
                is_choice: is_choice[parent] || is_alias,
            });
        }
    }
    parts
}

impl LrParser {
    /// Parses a text, and goes on after an error if `%recover` tells where. Returns the tree with a
    /// node `_error` for each part that is wrong, and the errors in the order of the text.
    ///
    /// Fails for everything that is not an error in the text.
    pub(crate) fn parse_all_errors(
        &self,
        tokenizer: &mut Tokenizer,
        max_errors: usize,
    ) -> Result<(Ast, Vec<SwiftletError>), SwiftletError> {
        let error = match self.parse(tokenizer) {
            Ok(tree) => return Ok((tree, Vec::new())),
            Err(error) => error,
        };
        if !matches!(
            error,
            SwiftletError::Parse(ParseError::FailedToParse { .. } | ParseError::Unindent { .. })
        ) {
            return Err(error);
        }
        let text = tokenizer.get_text();
        let mut tokenizer = self.parser_frontend.tokenizer(text);
        let memory = Memory::new(self.parser_conf.max_memory);
        let recovery = Recovery::new(self);
        let (steps, errors) = recovery.read(&mut tokenizer, max_errors, &memory)?;
        if errors.is_empty() {
            return Err(error);
        }
        let tree = self.build(&tokenizer, steps, &memory)?;
        Ok((tree, errors))
    }

    /// Builds the tree for a text that was read before.
    fn build(
        &self,
        tokenizer: &Tokenizer,
        steps: Vec<Step>,
        memory: &Memory,
    ) -> Result<Ast, SwiftletError> {
        let mut building = Building {
            parser: self,
            tokenizer,
            memory,
            builder: self.tree_builder(),
            stack: vec![StackEntry {
                state: 0,
                first_node: 0,
                span: Span::NONE,
            }],
            nodes: Vec::new(),
            undecided: Vec::new(),
        };
        let result = building.run(steps);
        let Building {
            mut nodes, stack, ..
        } = building;
        if let Err(error) = result {
            drop_all(nodes);
            return Err(error);
        }
        // The start rule itself can be what is wrong, or hidden.
        let is_root =
            matches!(nodes.as_slice(), [Ast::Tree(name, _)] if *name.as_str() == *ERROR_NODE);
        if nodes.len() == 1 && !is_root && !is_hidden_name(&self.parser_conf.start) {
            return Ok(nodes.remove(0));
        }
        let span = stack.last().map_or(Span::NONE, |entry| entry.span);
        self.tree_builder()
            .root(&self.parser_conf.start, nodes, span)
    }
}

/// The second reading of a text.
struct Building<'b> {
    parser: &'b LrParser,
    tokenizer: &'b Tokenizer,
    memory: &'b Memory,
    builder: TreeBuilder<'b>,
    stack: Vec<StackEntry>,
    nodes: Vec<Ast>,
    undecided: Vec<Undecided>,
}

impl Building<'_> {
    fn run(&mut self, steps: Vec<Step>) -> Result<(), SwiftletError> {
        for step in steps {
            match step {
                Step::Token(token) => {
                    if let Some(state) = self.reduce(token.terminal)? {
                        self.shift(token, state)?;
                    }
                }
                Step::Error(part) => self.add_error(part)?,
                Step::Rest(tokens, span) => self.add_rest(&tokens, span)?,
            }
        }
        self.reduce(END)?;
        Ok(())
    }

    fn state(&self) -> usize {
        self.stack.last().map_or(0, |entry| entry.state)
    }

    /// Finishes the rules before `terminal`, and returns the state behind it. The text has been read
    /// before, so it fits, or the text ends.
    fn reduce(&mut self, terminal: usize) -> Result<Option<usize>, SwiftletError> {
        let Self {
            parser,
            tokenizer,
            memory,
            ..
        } = *self;
        loop {
            let rule = match parser.table.action(self.state(), terminal) {
                Cell::Shift(next) => return Ok(Some(next as usize)),
                Cell::Reduce(rule) => rule as usize,
                _ => return Ok(None),
            };
            let (stack, nodes) = (&mut self.stack, &mut self.nodes);
            let (undecided, builder) = (&mut self.undecided, &mut self.builder);
            let missing = parser.rules[rule].missing.len();
            if missing > 0 {
                parser.fill(rule, stack, undecided, nodes, builder)?;
                memory.add(missing * TreeBuilder::TOKEN_BYTES)?;
            }
            let height = stack.len();
            let added = parser.settle(rule, height, undecided, tokenizer, nodes, builder)?;
            memory.add(added * TreeBuilder::TOKEN_BYTES)?;
            parser.reduce_action(rule, missing, stack, nodes, memory, builder)?;
        }
    }

    fn shift(&mut self, token: Lookahead, state: usize) -> Result<(), SwiftletError> {
        self.stack.push(StackEntry {
            state,
            first_node: self.nodes.len(),
            span: Span::new(token.probe.start, token.probe.next_start),
        });
        if self.parser.is_undecided[token.terminal] {
            self.undecided.push(Undecided {
                lookahead: token,
                place: self.stack.len() - 1,
                next_node: self.nodes.len(),
            });
        }
        self.add_token(&token)
    }

    /// Adds the node of a token, unless it is left out of the tree.
    fn add_token(&mut self, token: &Lookahead) -> Result<(), SwiftletError> {
        if self.parser.is_hidden[token.terminal] {
            return Ok(());
        }
        let node = self.builder.token(self.parser, self.tokenizer, token)?;
        self.nodes.push(node);
        self.memory.add(TreeBuilder::TOKEN_BYTES)
    }

    /// Adds what follows a complete text to the end of the tree.
    fn add_rest(&mut self, tokens: &[Lookahead], span: Span) -> Result<(), SwiftletError> {
        self.reduce(END)?;
        let first = self.nodes.len();
        for token in tokens {
            self.add_token(token)?;
        }
        let name = NodeName::from(ERROR_NODE).at(span);
        let error = Ast::Tree(name, self.nodes.split_off(first));
        self.memory.add(TreeBuilder::RULE_BYTES)?;
        if let Some(entry) = self.stack.last_mut() {
            entry.span = entry.span.join(span);
        }
        match self.nodes.as_mut_slice() {
            [Ast::Tree(name, children)] if *name.as_str() == self.parser.parser_conf.start => {
                let own = name
                    .span()
                    .map_or(Span::NONE, |it| Span::new(it.start, it.end));
                *name = name.at(own.join(span));
                children.push(error);
            }
            _ => self.nodes.push(error),
        }
        Ok(())
    }

    fn add_error(&mut self, part: WrongPart) -> Result<(), SwiftletError> {
        if let Some(terminal) = part.finish {
            self.reduce(terminal)?;
        }
        let removed = self.stack.drain(part.kept..);
        let (mut first_node, mut span) = (None, Span::NONE);
        for entry in removed {
            first_node.get_or_insert(entry.first_node);
            span = span.join(entry.span);
        }
        let first_node = first_node.unwrap_or(self.nodes.len());
        let place = self.stack.len();
        self.undecided.retain(|token| token.place < place);
        for token in &part.skipped {
            self.add_token(token)?;
        }
        let span = span.join(part.span);
        let children = self.nodes.split_off(first_node);
        self.nodes
            .push(Ast::Tree(NodeName::from(ERROR_NODE).at(span), children));
        self.stack.push(StackEntry {
            state: part.state,
            first_node,
            span,
        });
        self.memory.add(TreeBuilder::RULE_BYTES)
    }
}
