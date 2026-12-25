//! A text that is nested deeper than [`MAX_DEPTH`] is refused where the limit is passed:
//! the parser makes no event for what follows that place, so the events of such a text do
//! not grow with its length. Its tree is the file with one error node that holds every
//! token, in order, with the one error in front of the token at which the tree is too
//! deep. The parser counts the constructs for which the grammar calls itself and the
//! operators of a chain, and it never refuses a text whose tree is within the limit.

use crate::parser::Parser;
use crate::SyntaxKind::{self, *};
use crate::{grammar, parse, Step, SyntaxError, MAX_DEPTH};

/// The tokens of `module m(a, b); analog begin <stmt> end endmodule`: the statement is
/// node 5 of the tree
fn module(stmt: &[SyntaxKind]) -> Vec<SyntaxKind> {
    let mut tokens = vec![
        MODULE_KW, IDENT, L_PAREN, IDENT, COMMA, IDENT, R_PAREN, SEMICOLON, ANALOG_KW, BEGIN_KW,
    ];
    tokens.extend_from_slice(stmt);
    tokens.extend([END_KW, ENDMODULE_KW]);
    tokens
}

/// The tokens in front of the statement of [`module`]
const HEAD: usize = 10;

/// `x = V(a, b) + V(a, b) + ...;` with `terms` terms and `last` as the last one. The value
/// is node 7 of the tree, each `+` a BIN_EXPR around those in front of it, and a term the
/// four nodes CALL, ARG_LIST, PATH_EXPR, PATH: the tree is 5 + `terms` + 4 nodes deep.
fn sum(terms: usize, last: &[SyntaxKind]) -> Vec<SyntaxKind> {
    let mut stmt = vec![IDENT, EQ];
    for _ in 1..terms {
        stmt.extend([IDENT, L_PAREN, IDENT, COMMA, IDENT, R_PAREN, PLUS]);
    }
    stmt.extend_from_slice(last);
    stmt.push(SEMICOLON);
    module(&stmt)
}

const TERM: [SyntaxKind; 6] = [IDENT, L_PAREN, IDENT, COMMA, IDENT, R_PAREN];

/// `if (x) if (x) ... x = 1;` with `levels` conditions. The first IF_STMT is node 5 of
/// the tree, and the PATH of a condition is two nodes below its IF_STMT.
fn ifs(levels: usize) -> Vec<SyntaxKind> {
    let mut stmt = Vec::new();
    for _ in 0..levels {
        stmt.extend([IF_KW, L_PAREN, IDENT, R_PAREN]);
    }
    stmt.extend([IDENT, EQ, INT_NUMBER, SEMICOLON]);
    module(&stmt)
}

/// Runs `job` on a thread with a stack for the 10,000 levels that the grammar goes down
fn deep<T: Send + 'static>(job: impl FnOnce() -> T + Send + 'static) -> T {
    std::thread::Builder::new().stack_size(256 << 20).spawn(job).unwrap().join().unwrap()
}

/// The number of events that the parser makes for `tokens`
fn events(tokens: Vec<SyntaxKind>) -> usize {
    deep(move || {
        let mut p = Parser::new(&tokens);
        grammar::source_file(&mut p);
        p.finish().len()
    })
}

/// What `parse` makes of `tokens`: whether its tree is the file with one error node that
/// holds every token, and the number of tokens in front of the one error. `None` for a
/// tree without the error of the nesting.
fn too_deep(tokens: Vec<SyntaxKind>) -> Option<usize> {
    deep(move || {
        let output = parse(&tokens);
        let mut steps = output.iter();
        let mut found = Vec::new();
        let mut place = None;
        let mut nodes = 0;
        for step in steps.by_ref() {
            match step {
                Step::Enter { .. } => nodes += 1,
                Step::Token { kind } => found.push(kind),
                Step::Error { err: SyntaxError::NestingLimit } => {
                    assert_eq!(place, None, "the error stands once");
                    place = Some(found.len());
                }
                Step::Error { .. } | Step::Exit => (),
            }
        }
        assert_eq!(found, tokens, "every token, in order");
        if place.is_some() {
            let start: Vec<String> =
                output.iter().take(2).map(|step| format!("{step:?}")).collect();
            assert_eq!(start, ["Enter { kind: SOURCE_FILE }", "Enter { kind: ERROR }"]);
            assert_eq!(nodes, 2, "the file and one error node");
            let errors = output.iter().filter(|step| matches!(step, Step::Error { .. })).count();
            assert_eq!(errors, 1, "the one error");
        }
        place
    })
}

/// The events of a text that is too deep do not grow with what follows the place where
/// the parser refuses it: a sum of 20,000 and of 200,000 terms, 20,000 and 200,000 `if`
/// statements in one another
#[test]
fn events_do_not_grow_behind_the_limit() {
    let (small, large) = (events(sum(20_000, &TERM)), events(sum(200_000, &TERM)));
    assert!(large.abs_diff(small) <= 16, "sum: {small} and {large} events");
    // the events of one term for each level that the parser goes down: 7 tokens, and a
    // start and an end for each of its 8 nodes
    assert!(small < 25 * MAX_DEPTH as usize, "sum: {small} events");

    let (small, large) = (events(ifs(20_000)), events(ifs(200_000)));
    assert!(large.abs_diff(small) <= 16, "ifs: {small} and {large} events");
    assert!(small < 25 * MAX_DEPTH as usize, "ifs: {small} events");
}

/// The tree of a text far over the limit: one error node with every token, and the error
/// in front of the first term of the sum (the innermost of its operands), or in front of
/// the name in the condition of the `if` statement number 9,995, which is node 10,001
#[test]
fn tree_of_a_text_far_over_the_limit() {
    for terms in [20_000, 200_000] {
        assert_eq!(too_deep(sum(terms, &TERM)), Some(HEAD + 2), "sum of {terms}");
    }
    for levels in [20_000, 200_000] {
        assert_eq!(too_deep(ifs(levels)), Some(HEAD + 4 * 9994 + 2), "{levels} ifs");
    }
}

/// A sum whose tree is as deep as the limit allows has no error, and with one term more
/// the error stands in front of the first argument of the first term, which is node 10,001
#[test]
fn sum_at_the_limit_and_one_over_it() {
    assert_eq!(too_deep(sum(9991, &TERM)), None);
    assert_eq!(too_deep(sum(9992, &TERM)), Some(HEAD + 4));
    // the name that is assigned is four nodes below the last IF_STMT
    assert_eq!(too_deep(ifs(9992)), None);
    assert_eq!(too_deep(ifs(9993)), Some(HEAD + 4 * 9993));
}

/// The operators of a chain are levels of its FIRST operand only: a sum of 5,000 terms
/// whose last term stands in 4,980 pairs of parentheses is within the limit, as its tree
/// is (5 + 5000 + 4 nodes at the first term, 7 + 4980 + 4 at the last one)
#[test]
fn chain_with_a_deep_last_operand() {
    let last = |pairs: usize| {
        let mut last = vec![L_PAREN; pairs];
        last.extend(TERM);
        last.extend(vec![R_PAREN; pairs]);
        last
    };
    assert_eq!(too_deep(sum(5000, &last(4980))), None);
    // with 9,989 pairs the tree is 10,000 nodes deep at the last term, and with one pair
    // more the error stands in front of the first argument of that term
    assert_eq!(too_deep(sum(5000, &last(9989))), None);
    let place = HEAD + 2 + 4999 * 7 + 9990 + 2;
    assert_eq!(too_deep(sum(5000, &last(9990))), Some(place));
}

/// A text that ends where its tree is as deep as the limit allows: 9,997 `begin`, the
/// last of them node 10,000, and nothing behind them. The error node of the missing
/// `end` would be node 10,001, so the one error of the nesting stands behind the last
/// token.
#[test]
fn text_that_ends_where_it_is_too_deep() {
    let tokens: Vec<SyntaxKind> = [MODULE_KW, IDENT, SEMICOLON, ANALOG_KW]
        .into_iter()
        .chain(std::iter::repeat(BEGIN_KW).take(9997))
        .collect();
    let len = tokens.len();
    assert_eq!(too_deep(tokens), Some(len));
}
