//! This module provides a way to construct a `File`.
//! It is intended to be completely decoupled from the
//! parser, so as to allow to evolve the tree representation
//! and the parser algorithm independently.
//!
//! The `TreeSink` trait is the bridge between the parser and the
//! tree builder: the parser produces a stream of events like
//! `start node`, `finish node`, and `FileBuilder` converts
//! this stream to a real tree.
use std::mem;

use crate::output::{Output, Step};
use crate::SyntaxKind::{self, *};
use crate::{SyntaxError, MAX_DEPTH};

/// `Parser` produces a flat list of `Event`s.
/// They are converted to a tree-structure in
/// a separate pass, via `TreeBuilder`.
#[derive(Debug)]
pub(crate) enum Event {
    /// This event signifies the start of the node.
    /// It should be either abandoned (in which case the
    /// `kind` is `TOMBSTONE`, and the event is ignored),
    /// or completed via a `Finish` event.
    ///
    /// All tokens between a `Start` and a `Finish` would
    /// become the children of the respective node.
    ///
    /// For left-recursive syntactic constructs, the parser produces
    /// a child node before it sees a parent. `forward_parent`
    /// saves the position of current event's parent.
    ///
    /// Consider this path
    ///
    /// foo::bar
    ///
    /// The events for it would look like this:
    ///
    /// ```text
    /// START(PATH) IDENT('foo') FINISH START(PATH) T![::] IDENT('bar') FINISH
    ///       |                          /\
    ///       |                          |
    ///       +------forward-parent------+
    /// ```
    ///
    /// And the tree would look like this
    ///
    /// ```text
    ///    +--PATH---------+
    ///    |   |           |
    ///    |   |           |
    ///    |  '::'       'bar'
    ///    |
    ///   PATH
    ///    |
    ///   'foo'
    /// ```
    ///
    /// See also `CompletedMarker::precede`.
    Start {
        kind: SyntaxKind,
        forward_parent: Option<u32>,
    },

    /// Complete the previous `Start` event
    Finish,

    Token(SyntaxKind),

    Error {
        err: crate::SyntaxError,
    },
}

impl Event {
    pub(crate) fn tombstone() -> Self {
        Event::Start { kind: TOMBSTONE, forward_parent: None }
    }
}

/// Generate the syntax tree with the control of events.
///
/// The tree is at most [`MAX_DEPTH`] nodes deep. Where the events ask for a deeper one,
/// or the parser has stopped at that depth, the tree is that of [`too_deep`], which is
/// made of `tokens`, the tokens that were parsed.
pub(super) fn process(mut events: Vec<Event>, tokens: &[SyntaxKind]) -> Output {
    let mut res = Output::default();
    let mut forward_parents = Vec::new();
    // the nodes that are open
    let mut depth = 0;

    for i in 0..events.len() {
        match mem::replace(&mut events[i], Event::tombstone()) {
            Event::Start { kind, forward_parent } => {
                // For events[A, B, C], B is A's forward_parent, C is B's forward_parent,
                // in the normal control flow, the parent-child relation: `A -> B -> C`,
                // while with the magic forward_parent, it writes: `C <- B <- A`.

                // append `A` into parents.
                forward_parents.push(kind);
                let mut idx = i;
                let mut fp = forward_parent;
                while let Some(fwd) = fp {
                    idx += fwd as usize;
                    // append `A`'s forward_parent `B`
                    fp = match mem::replace(&mut events[idx], Event::tombstone()) {
                        Event::Start { kind, forward_parent } => {
                            forward_parents.push(kind);
                            forward_parent
                        }
                        _ => unreachable!(),
                    };
                    // append `B`'s forward_parent `C` in the next stage.
                }

                for kind in forward_parents.drain(..).rev() {
                    if kind != TOMBSTONE {
                        if depth == MAX_DEPTH {
                            return too_deep(&res, tokens);
                        }
                        depth += 1;
                        res.enter_node(kind);
                    }
                }
            }
            Event::Finish => {
                depth -= 1;
                res.leave_node()
            }
            Event::Token(kind) => {
                res.token(kind);
            }
            Event::Error { err: SyntaxError::NestingLimit } => return too_deep(&res, tokens),
            Event::Error { err: msg } => res.error(msg),
        }
    }

    res
}

/// The tree of a file that is nested deeper than [`MAX_DEPTH`]: the file with one error
/// node, which holds every token of `tokens`. The one error [`SyntaxError::NestingLimit`]
/// stands in front of the token at which the limit is passed: `parsed` has as many
/// tokens as there are in front of it. The parser has no event for what follows the
/// place where it stopped, so the tokens are those that it was given. No part of such a
/// file is a node, so that no later step reads one and reports what the rest of the file
/// would have declared.
fn too_deep(parsed: &Output, tokens: &[SyntaxKind]) -> Output {
    let mut res = Output::default();
    res.enter_node(SOURCE_FILE);
    res.enter_node(ERROR);
    let parsed = parsed.iter().filter(|step| matches!(step, Step::Token { .. })).count();
    let (parsed, rest) = tokens.split_at(parsed);
    parsed.iter().for_each(|kind| res.token(*kind));
    res.error(SyntaxError::NestingLimit);
    rest.iter().for_each(|kind| res.token(*kind));
    res.leave_node();
    res.leave_node();
    res
}
