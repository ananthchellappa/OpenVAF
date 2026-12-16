use super::*;
use crate::grammar::expressions::{expr, port_expr};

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
    args(p, null_args, expr, None)
}

/// The terminals of a branch in parentheses: "branch_terminal ::= net_identifier |
/// net_identifier [ constant_expression ] | net_identifier [ constant_range_expression ]"
/// (Verilog-AMS 2023, Syntax 3-9). The list is an argument list without null arguments
/// whose arguments can be parts of a bus (`a[1:2]`), which are parsed as they are at the
/// port of an instance.
///
/// Behind a terminal that is malformed (`branch (a[0:3][1:2], c) br;`) the rest of the list
/// is left out, up to the parenthesis that closes it: what follows the parenthesis are the
/// names of the branch, and a terminal behind the malformed one is none of them.
pub(super) fn branch_terminals(p: &mut Parser, recovery: TokenSet) {
    args(p, false, port_expr, Some(recovery))
}

/// The list of [`arg_list`] and of [`branch_terminals`], with `arg` for an argument. With
/// `skip_rest` a list that ends before its closing parenthesis is read up to that one, or
/// up to one of these tokens.
fn args(
    p: &mut Parser,
    null_args: bool,
    arg: fn(&mut Parser) -> Option<CompletedMarker>,
    skip_rest: Option<TokenSet>,
) {
    let m = p.start();
    p.eat(T!['(']);
    while !p.at(T![')']) && !p.at(EOF) {
        if null_args && p.at(T![,]) {
            null_arg(p);
        } else if arg(p).is_none() {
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
    if let Some(recovery) = skip_rest {
        p.skip_to_closing_paren(recovery);
    }
    p.eat(T![')']);
    m.complete(p, ARG_LIST);
}

/// A null argument has no tokens: the node only marks the position
fn null_arg(p: &mut Parser) {
    let m = p.start();
    m.complete(p, NULL_ARG);
}
