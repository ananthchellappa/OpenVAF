use super::*;
use crate::grammar::expressions::expr;

pub(super) fn call(p: &mut Parser, lhs: CompletedMarker) -> CompletedMarker {
    let m = lhs.precede(p);
    arg_list(p, true);
    m.complete(p, CALL)
}

pub(super) fn sys_fun_call(p: &mut Parser) -> CompletedMarker {
    let m = p.start();
    let m2 = p.start();
    p.bump(SYSFUN);
    m2.complete(p, SYS_FUN);
    if p.at(T!('(')) {
        arg_list(p, true);
    }
    m.complete(p, CALL)
}

/// A list of arguments in parentheses.
///
/// With `null_args` (the arguments of a call) a position may be left empty: a null
/// argument, as the second one of `cross(expr, , time_tol)`. `f()` has no argument and
/// `f(,)` has two. The parser accepts a null argument in every call, the validation of
/// the syntax tree rejects it where it is not allowed.
pub(super) fn arg_list(p: &mut Parser, null_args: bool) {
    let m = p.start();
    p.eat(T!['(']);
    while !p.at(T![')']) && !p.at(EOF) {
        if null_args && p.at(T![,]) {
            null_arg(p);
        } else if expr(p).is_none() {
            break;
        }
        if p.at(T![')']) || !p.expect(T![,]) {
            break;
        }
        // nothing between the last comma and the closing parenthesis
        if null_args && p.at(T![')']) {
            null_arg(p);
        }
    }
    p.eat(T![')']);
    m.complete(p, ARG_LIST);
}

/// A null argument has no tokens: the node only marks the position
fn null_arg(p: &mut Parser) {
    let m = p.start();
    m.complete(p, NULL_ARG);
}
