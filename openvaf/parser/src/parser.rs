//! See [`Parser`].

use std::cell::Cell;

use drop_bomb::DropBomb;
use stdx::pretty::List;

use crate::event::Event;
use crate::token_set::TokenSet;
use crate::SyntaxKind::{
    self, ARR_START, COLON, DOT, EOF, ERROR, EVENT_KW, GENVAR_KW, IDENT, L_BRACK, L_CURLY, L_PAREN,
    MINUS, PLUS, R_BRACK, R_CURLY, R_PAREN, SEMICOLON, TOMBSTONE,
};
use crate::{SyntaxError, MAX_DEPTH};

/// `Parser` struct provides the low-level API for
/// navigating through the stream of tokens and
/// constructing the parse tree. The actual parsing
/// happens in the `grammar` module.
///
/// However, the result of this `Parser` is not a real
/// tree, but rather a flat stream of events of the form
/// "start expression, consume number literal,
/// finish expression". See `Event` docs for more.
pub(crate) struct Parser<'t> {
    tokens: &'t [SyntaxKind],
    pos: u32,
    events: Vec<Event>,
    steps: Cell<u32>,
    /// The constructs that the grammar is in and that can stand in themselves, see
    /// [`Parser::enter`]
    depth: u32,
}

impl<'t> Parser<'t> {
    pub(super) fn new(tokens: &'t [SyntaxKind]) -> Parser<'t> {
        Parser { tokens, events: Vec::new(), steps: Cell::new(0), pos: 0, depth: 0 }
    }

    /// Enters a construct that can stand in itself (an expression, a statement, an
    /// attribute instance), for which the grammar calls itself: [`Parser::leave`] follows
    /// behind it. `false` where [`MAX_DEPTH`] of them are open, so that the grammar does
    /// not go deeper than its stack is: the construct is not parsed then. Each of them
    /// is in a node of its own, so the tree is too deep there as well, and all of the
    /// file becomes one error node (`event::process`). The parser goes to the end of the
    /// file, with the error in front of what is left of it and no event for that, and
    /// the grammar comes back from where it is as it does at the end of a file.
    pub(crate) fn enter(&mut self) -> bool {
        if self.depth < MAX_DEPTH {
            self.depth += 1;
            return true;
        }
        self.refuse();
        false
    }

    /// Whether one more operator fits a chain that has `operators` of them, in the
    /// construct that was entered last: each is a node around those in front of it, so
    /// the first operand of the chain is as many nodes deeper. The grammar makes a chain
    /// in a loop, without a call of itself. Where [`MAX_DEPTH`] is passed, the tree is
    /// too deep as well, and the parser stops as [`Parser::enter`] does.
    pub(crate) fn enter_operator(&mut self, operators: u32) -> bool {
        if self.depth + operators < MAX_DEPTH {
            return true;
        }
        self.refuse();
        false
    }

    fn refuse(&mut self) {
        if !self.at(EOF) {
            self.push_event(Event::Error { err: SyntaxError::NestingLimit });
            self.pos = self.tokens.len() as u32;
        }
    }

    /// Leaves a construct that [`Parser::enter`] has entered
    pub(crate) fn leave(&mut self) {
        self.depth -= 1;
    }

    pub(crate) fn finish(self) -> Vec<Event> {
        self.events
    }

    /// Returns the kind of the current token.
    /// If parser has already reached the end of input,
    /// the special `EOF` kind is returned.
    pub(crate) fn current(&self) -> SyntaxKind {
        self.nth(0)
    }

    /// Lookahead operation: returns the kind of the next nth
    /// token.
    pub(crate) fn nth(&self, n: usize) -> SyntaxKind {
        match self.nth_raw(n) {
            // a keyword only where the grammar asks for it, see `at_contextual_kw`
            EVENT_KW | GENVAR_KW => IDENT,
            kind => kind,
        }
    }

    fn nth_raw(&self, n: usize) -> SyntaxKind {
        assert!(n <= 3);

        let steps = self.steps.get();
        assert!(steps <= 10_000_000, "the parser seems stuck");
        self.steps.set(steps + 1);

        self.tokens.get(self.pos as usize + n).copied().unwrap_or(SyntaxKind::EOF)
    }

    pub(crate) fn nth_at_ts(&self, n: usize, ts: TokenSet) -> bool {
        ts.contains(self.nth(n))
    }
    /// Checks if the current token is `kind`.
    pub(crate) fn at(&self, kind: SyntaxKind) -> bool {
        self.nth_at(0, kind)
    }

    pub(crate) fn nth_at(&self, n: usize, kind: SyntaxKind) -> bool {
        self.nth(n) == kind
    }

    /// Whether the parser is at the bracket that opens the index of a name in a path
    /// (`x[0].mid`): a period follows the bracket that closes it. This looks as far ahead
    /// as the index is long, which `nth` does not; the end of a statement ends the search.
    pub(crate) fn at_path_index(&self) -> bool {
        let rest = self.tokens.get(self.pos as usize..).unwrap_or_default();
        if rest.first() != Some(&L_BRACK) {
            return false;
        }
        let mut depth = 0u32;
        for (i, kind) in rest.iter().enumerate() {
            match kind {
                L_BRACK => depth += 1,
                R_BRACK if depth == 1 => return rest.get(i + 1) == Some(&DOT),
                R_BRACK => depth -= 1,
                SEMICOLON => break,
                _ => (),
            }
        }
        false
    }

    /// Whether the parser is at the bracket that opens an indexed part select (`[0+:2]`,
    /// `[3-:2]`): between the brackets, and in no parentheses or brackets of their own, a
    /// `+` or a `-` stands right in front of a `:`, which it does in no expression. This
    /// looks as far ahead as the brackets are long, which `nth` does not; the end of a
    /// statement ends the search.
    pub(crate) fn at_indexed_part_select(&self) -> bool {
        let rest = self.tokens.get(self.pos as usize..).unwrap_or_default();
        if rest.first() != Some(&L_BRACK) {
            return false;
        }
        let mut depth = 0u32;
        for (i, kind) in rest.iter().enumerate() {
            match kind {
                L_BRACK | L_PAREN | L_CURLY | ARR_START => depth += 1,
                R_BRACK | R_PAREN | R_CURLY if depth == 1 => break,
                R_BRACK | R_PAREN | R_CURLY => depth -= 1,
                PLUS | MINUS if depth == 1 && rest.get(i + 1) == Some(&COLON) => return true,
                SEMICOLON => break,
                _ => (),
            }
        }
        false
    }

    /// Checks if the current token is the word `kw`. Such a word is a keyword only
    /// where the grammar asks for it with this function. Everywhere else it is an
    /// identifier like any other (`nth` and the functions on top of it say `IDENT`).
    pub(crate) fn at_contextual_kw(&self, kw: SyntaxKind) -> bool {
        self.nth_raw(0) == kw
    }

    /// Consumes the word `kw` as a keyword.
    pub(crate) fn bump_contextual_kw(&mut self, kw: SyntaxKind) {
        assert!(self.at_contextual_kw(kw), "expected {} found {}", kw, self.current());
        self.do_bump(kw);
    }

    /// Consume the next token if `kind` matches.
    pub(crate) fn eat(&mut self, kind: SyntaxKind) -> bool {
        if !self.at(kind) {
            return false;
        }
        self.do_bump(kind);
        true
    }

    /// Checks if the current token is in `kinds`.
    pub(crate) fn at_ts(&self, kinds: TokenSet) -> bool {
        kinds.contains(self.current())
    }
    pub(crate) fn eat_ts(&mut self, kinds: TokenSet) -> bool {
        if self.at_ts(kinds) {
            self.bump_any();
            true
        } else {
            false
        }
    }

    pub(crate) fn bump_ts(&mut self, kinds: TokenSet) {
        assert!(self.eat_ts(kinds));
    }

    /// Starts a new node in the syntax tree. All nodes and tokens
    /// consumed between the `start` and the corresponding `Marker::complete`
    /// belong to the same node.
    pub(crate) fn start(&mut self) -> Marker {
        let pos = self.events.len() as u32;
        self.push_event(Event::tombstone());
        Marker::new(pos)
    }

    /// Consume the next token if `kind` matches.
    pub(crate) fn bump(&mut self, kind: SyntaxKind) {
        assert!(self.eat(kind), "expected {} found {}", kind, self.current());
    }

    /// Advances the parser by one token
    pub(crate) fn bump_any(&mut self) {
        let kind = self.nth(0);
        if kind == EOF {
            return;
        }
        self.do_bump(kind)
    }

    pub(crate) fn error(&mut self, err: SyntaxError) {
        let m = self.start();
        self.push_event(Event::Error { err });
        m.complete(self, ERROR);
    }

    /// Consume the next token if it is `kind` or emit an error
    /// otherwise.
    pub(crate) fn expect(&mut self, kind: SyntaxKind) -> bool {
        if self.eat(kind) {
            return true;
        }
        self.error(self.unexpected_token_msg(kind));
        false
    }

    pub(crate) fn expect_ts(&mut self, kinds: TokenSet) -> bool {
        if self.eat_ts(kinds) {
            return true;
        }
        self.error(self.unexpected_tokens_msg(kinds.iter().collect()));
        false
    }

    pub(crate) fn expect_ts_r(&mut self, kinds: TokenSet, recover: TokenSet) -> bool {
        if !self.expect_ts(kinds) {
            if !self.at_ts(recover) {
                self.bump_any();
            }
            false
        } else {
            true
        }
    }

    pub(crate) fn expect_with(&mut self, kind: SyntaxKind, msg: &[SyntaxKind]) -> bool {
        if self.eat(kind) {
            return true;
        }
        self.error(self.unexpected_tokens_msg(msg.to_owned()));
        false
    }

    pub(crate) fn unexpected_token_msg(&self, kind: SyntaxKind) -> SyntaxError {
        SyntaxError::UnexpectedToken { expected: List::new(vec![kind]), found: self.current() }
    }

    pub(crate) fn unexpected_tokens_msg(&self, kinds: Vec<SyntaxKind>) -> SyntaxError {
        SyntaxError::UnexpectedToken { expected: List::new(kinds), found: self.current() }
    }

    // Create an error node and consume the next token.
    // pub(crate) fn err_and_bump(&mut self, err: SyntaxError) {
    //     self.err_recover(err, TokenSet::EMPTY);
    // }

    /// Create an error node and consume the next token.
    pub(crate) fn err_recover(&mut self, err: SyntaxError, recovery: TokenSet) -> bool {
        if self.at_ts(recovery) {
            self.error(err);
            return true;
        }

        let m = self.start();
        self.push_event(Event::Error { err });
        self.bump_any();
        m.complete(self, ERROR);
        false
    }

    /// Create an error node with the brackets that the parser is at and all that is
    /// between them: the tokens up to the bracket that closes the one the parser is at,
    /// or up to the end of the statement where none does.
    pub(crate) fn err_brackets(&mut self, err: SyntaxError) {
        assert!(self.at(L_BRACK), "expected {} found {}", L_BRACK, self.current());
        let m = self.start();
        self.push_event(Event::Error { err });
        let mut depth = 0u32;
        loop {
            match self.current() {
                L_BRACK => depth += 1,
                R_BRACK if depth == 1 => {
                    self.bump_any();
                    break;
                }
                R_BRACK => depth -= 1,
                SEMICOLON | EOF => break,
                _ => (),
            }
            self.bump_any();
        }
        m.complete(self, ERROR);
    }

    /// Create an error node, without an error of its own, with the tokens up to the
    /// parenthesis that closes a list which the parser is in: what is left of a list
    /// behind an element that was reported. The parenthesis itself is left. Nothing is
    /// created where the parser is at that parenthesis, and where there is none in front
    /// of the end of the statement or of a token of `recovery`: such a list has no end.
    pub(crate) fn skip_to_closing_paren(&mut self, recovery: TokenSet) {
        let rest = self.tokens.get(self.pos as usize..).unwrap_or_default();
        let mut depth = 0u32;
        let mut len = None;
        for (i, kind) in rest.iter().enumerate() {
            match kind {
                R_PAREN if depth == 0 => {
                    len = Some(i);
                    break;
                }
                SEMICOLON => break,
                kind if depth == 0 && recovery.contains(*kind) => break,
                L_BRACK | L_PAREN | L_CURLY | ARR_START => depth += 1,
                R_BRACK | R_PAREN | R_CURLY => depth = depth.saturating_sub(1),
                _ => (),
            }
        }
        let Some(len) = len.filter(|len| *len != 0) else { return };
        let m = self.start();
        for _ in 0..len {
            self.bump_any();
        }
        m.complete(self, ERROR);
    }

    fn do_bump(&mut self, kind: SyntaxKind) {
        self.pos += 1;
        // The looks are counted to stop a loop of the grammar that makes no progress:
        // from the token that was consumed last, not over the whole text.
        self.steps.set(0);

        self.push_event(Event::Token(kind));
    }

    fn push_event(&mut self, event: Event) {
        self.events.push(event)
    }
}

/// See `Parser::start`.
pub(crate) struct Marker {
    pos: u32,
    bomb: DropBomb,
}

impl Marker {
    fn new(pos: u32) -> Marker {
        Marker { pos, bomb: DropBomb::new("Marker must be either completed or abandoned") }
    }

    /// Finishes the syntax tree node and assigns `kind` to it,
    /// and mark the create a `CompletedMarker` for possible future
    /// operation like `.precede()` to deal with forward_parent.
    pub(crate) fn complete(mut self, p: &mut Parser, kind: SyntaxKind) -> CompletedMarker {
        self.bomb.defuse();
        let idx = self.pos as usize;
        match &mut p.events[idx] {
            Event::Start { kind: slot, .. } => {
                *slot = kind;
            }
            _ => unreachable!(),
        }
        let finish_pos = p.events.len() as u32;
        p.push_event(Event::Finish);
        CompletedMarker::new(self.pos, finish_pos)
    }

    /// Abandons the syntax tree node. All its children
    /// are attached to its parent instead.
    pub(crate) fn abandon(mut self, p: &mut Parser) {
        self.bomb.defuse();
        let idx = self.pos as usize;
        if idx == p.events.len() - 1 {
            match p.events.pop() {
                Some(Event::Start { kind: TOMBSTONE, forward_parent: None }) => (),
                _ => unreachable!(),
            }
        }
    }
}

pub(crate) struct CompletedMarker {
    start_pos: u32,
    finish_pos: u32,
}

impl CompletedMarker {
    fn new(start_pos: u32, finish_pos: u32) -> Self {
        CompletedMarker { start_pos, finish_pos }
    }

    /// This method allows to create a new node which starts
    /// *before* the current one. That is, parser could start
    /// node `A`, then complete it, and then after parsing the
    /// whole `A`, decide that it should have started some node
    /// `B` before starting `A`. `precede` allows to do exactly
    /// that. See also docs about `forward_parent` in `Event::Start`.
    ///
    /// Given completed events `[START, FINISH]` and its corresponding
    /// `CompletedMarker(pos: 0, _)`.
    /// Append a new `START` events as `[START, FINISH, NEWSTART]`,
    /// then mark `NEWSTART` as `START`'s parent with saving its relative
    /// distance to `NEWSTART` into forward_parent(=2 in this case);
    pub(crate) fn precede(self, p: &mut Parser) -> Marker {
        let new_pos = p.start();
        let idx = self.start_pos as usize;
        match &mut p.events[idx] {
            Event::Start { forward_parent, .. } => {
                *forward_parent = Some(new_pos.pos - self.start_pos);
            }
            _ => unreachable!(),
        }
        new_pos
    }

    /// Undo this completion and turns into a `Marker`
    pub(crate) fn undo_completion(self, p: &mut Parser) -> Marker {
        let start_idx = self.start_pos as usize;
        let finish_idx = self.finish_pos as usize;
        match &mut p.events[start_idx] {
            Event::Start { kind, forward_parent: None } => *kind = TOMBSTONE,
            _ => unreachable!(),
        }
        match &mut p.events[finish_idx] {
            slot @ Event::Finish => *slot = Event::tombstone(),
            _ => unreachable!(),
        }
        Marker::new(self.start_pos)
    }
}

#[cfg(test)]
mod tests {
    use super::Parser;
    use crate::SyntaxKind::{EOF, SEMICOLON};

    /// The looks that are allowed while no token is consumed
    const LIMIT: u32 = 10_000_000;

    /// The looks are counted from the token that was consumed last: a text of any length
    /// is parsed, here with 41 looks a token and more than the limit in all
    #[test]
    fn looks_of_a_long_text() {
        let tokens = vec![SEMICOLON; 300_000];
        let mut p = Parser::new(&tokens);
        for _ in 0..tokens.len() {
            for _ in 0..40 {
                assert!(p.at(SEMICOLON));
            }
            p.bump_any();
        }
        assert!(p.at(EOF));
    }

    /// As many looks as the limit allows, a token, and as many again
    #[test]
    fn looks_up_to_the_limit_at_each_token() {
        let tokens = [SEMICOLON, SEMICOLON];
        let mut p = Parser::new(&tokens);
        for _ in 0..2 {
            for _ in 0..LIMIT {
                assert!(p.at(SEMICOLON));
            }
            p.bump_any();
        }
        assert!(p.at(EOF));
    }

    /// A loop that looks and consumes nothing stops, also behind a token that was consumed
    #[test]
    #[should_panic(expected = "the parser seems stuck")]
    fn loop_without_progress_stops() {
        let tokens = [SEMICOLON, SEMICOLON];
        let mut p = Parser::new(&tokens);
        p.bump_any();
        for _ in 0..LIMIT + 2 {
            assert!(p.at(SEMICOLON));
        }
    }

    /// The same at the end of the text, where nothing is left to consume
    #[test]
    #[should_panic(expected = "the parser seems stuck")]
    fn loop_at_the_end_of_the_text_stops() {
        let tokens = [SEMICOLON];
        let mut p = Parser::new(&tokens);
        p.bump_any();
        for _ in 0..LIMIT + 2 {
            p.bump_any();
            assert!(p.at(EOF));
        }
    }
}
