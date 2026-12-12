//! The values of an assignment pattern (Verilog-AMS 2023, 4.2.14, Syntax 4-2): a list
//! `'{a, b, c}`, or a list that stands several times, `'{count{a, b}}`
//! ("'{ constant_expression { expression { , expression } } }"), as in
//! `parameter real data2[0:4] = '{ 5{0.0} };`.
//!
//! The number of values of a pattern is fixed when the module is compiled, like the range
//! of an array: the count is made of integer literals and integer operators. A macro can
//! set it and a parameter cannot.

use syntax::ast;

use crate::genvar_expr::{self, NoValue};

/// The message for a count that is no positive integer constant, and its help.
pub(crate) const REPLICATION_COUNT: &str =
    "the replication count of an assignment pattern is not a positive integer constant";
pub(crate) const REPLICATION_COUNT_HELP: &str =
    "help: the number of values of a pattern is fixed when the module is compiled: the count is \
     made of integer literals and integer operators; a macro can set it (`define, or -D on the \
     command line), a parameter cannot";

/// The count of a replication in a declaration: a positive integer that is known when the
/// module is compiled. `None` for anything else.
pub(crate) fn const_count(count: &ast::Expr) -> Option<u32> {
    let (val, _) = genvar_expr::eval(count, &mut |_| Err(NoValue::Other)).ok()?;
    positive(val)
}

pub(crate) fn positive(count: i32) -> Option<u32> {
    u32::try_from(count).ok().filter(|&count| count > 0)
}

/// The length of the list of `pattern` as it is written: of the list that is repeated if
/// the pattern is a replication.
fn list_len(pattern: &ast::ArrayExpr) -> usize {
    match pattern.replication() {
        Some(replication) => replication.values().map_or(0, |list| list.exprs().count()),
        None => pattern.exprs().count(),
    }
}

/// The number of values of the pattern of a declaration: the length of its list, times
/// the count of a replication. `None` if the count is no positive integer constant.
pub(crate) fn len(pattern: &ast::ArrayExpr) -> Option<u64> {
    let repeat = match pattern.replication() {
        Some(replication) => const_count(&replication.count()?)?,
        None => 1,
    };
    Some(u64::from(repeat) * list_len(pattern) as u64)
}

/// The value at the place `pos` of the pattern (0 is the first): with a replication the
/// list starts over behind its end.
pub(crate) fn value(pattern: &ast::ArrayExpr, pos: usize) -> Option<ast::Expr> {
    match pattern.replication() {
        Some(replication) => {
            let list = replication.values()?;
            let len = list.exprs().count();
            if len == 0 {
                return None;
            }
            list.exprs().nth(pos % len)
        }
        None => pattern.exprs().nth(pos),
    }
}

/// The first place of the pattern whose value is one that a place before it has: where
/// the list of a replication starts over. What is wrong with a value from there on was
/// found before. `None` for a pattern without a replication.
pub(crate) fn repeats_from(pattern: &ast::ArrayExpr) -> Option<usize> {
    pattern.replication().map(|_| list_len(pattern))
}
