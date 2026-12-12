//! The values of an assignment pattern (Verilog-AMS 2023, 4.2.14, Syntax 4-2): a list
//! `'{a, b, c}`, or a list that stands several times, `'{count{a, b}}`
//! ("'{ constant_expression { expression { , expression } } }"), as in
//! `parameter real data2[0:4] = '{ 5{0.0} };`.
//!
//! The number of values of a pattern is fixed when the module is compiled, like the range
//! of an array: the count is made of integer literals and integer operators. A macro can
//! set it and a parameter cannot.
//!
//! The pattern of an array with more than one range is a pattern of patterns (3.3: `string
//! paths[0:2][0:1] = '{ '{"dir1", "fileA"}, '{"dir2", "fileA"},'{"dir1","fileB"}};`, 3.4.8:
//! `real distort[0:2][0:2] = '{ 3{ '{3{0.0}}}};`): one value for each element of the first
//! range, each of which is the pattern of what the other ranges hold. The `shape` of an
//! array is the number of elements of each of its ranges.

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

/// The values of the list of `pattern` as they are written: those of the list that is
/// repeated if the pattern is a replication.
fn list(pattern: &ast::ArrayExpr) -> Vec<ast::Expr> {
    match pattern.replication() {
        Some(replication) => {
            replication.values().map_or_else(Vec::new, |list| list.exprs().collect())
        }
        None => pattern.exprs().collect(),
    }
}

/// What is wrong with the pattern of the declaration of an array.
pub(crate) enum ShapeError {
    /// The pattern for the range `range` (0 is the first) has `found` values for
    /// `expected` elements. `found` is `None` for a value that is no pattern where one
    /// is expected: a value for an element of a range that is not the last.
    Values { range: usize, expected: u32, found: Option<u64> },
    /// The count of a replication is no positive integer constant.
    ReplicationCount,
}

/// Holds the pattern of a declaration against the `shape` of its array.
pub(crate) fn check_shape(pattern: &ast::ArrayExpr, shape: &[u32]) -> Result<(), ShapeError> {
    check_shape_from(pattern, shape, 0)
}

fn check_shape_from(
    pattern: &ast::ArrayExpr,
    shape: &[u32],
    range: usize,
) -> Result<(), ShapeError> {
    let expected = shape[range];
    match len(pattern) {
        None => return Err(ShapeError::ReplicationCount),
        Some(found) if found != u64::from(expected) => {
            return Err(ShapeError::Values { range, expected, found: Some(found) })
        }
        Some(_) => (),
    }
    if range + 1 == shape.len() {
        return Ok(());
    }
    for val in list(pattern) {
        match val {
            ast::Expr::ArrayExpr(inner) => check_shape_from(&inner, shape, range + 1)?,
            _ => {
                let expected = shape[range + 1];
                return Err(ShapeError::Values { range: range + 1, expected, found: None });
            }
        }
    }
    Ok(())
}

/// The value at the place `pos` of the pattern of an array with `shape` (see
/// `item_tree::ArrayDims` for the order of the elements). `None` if the pattern has none
/// there, which `check_shape` reports.
pub(crate) fn value_at(pattern: &ast::ArrayExpr, shape: &[u32], pos: usize) -> Option<ast::Expr> {
    let stride: usize = shape[1..].iter().map(|&len| len as usize).product();
    let val = value(pattern, pos / stride)?;
    if shape.len() == 1 {
        return Some(val);
    }
    match val {
        ast::Expr::ArrayExpr(inner) => value_at(&inner, &shape[1..], pos % stride),
        _ => None,
    }
}

/// For each place of the pattern of an array with `shape`: whether its value is one that
/// a place before it has, because the list of a replication starts over, in the pattern
/// of any of the ranges.
pub(crate) fn repeated_places(pattern: &ast::ArrayExpr, shape: &[u32]) -> Vec<bool> {
    let vals = list(pattern);
    let stride: usize = shape[1..].iter().map(|&len| len as usize).product();
    let repeats = pattern.replication().is_some();
    let inner: Vec<Option<Vec<bool>>> = vals
        .iter()
        .map(|val| match val {
            ast::Expr::ArrayExpr(inner) if shape.len() > 1 => {
                Some(repeated_places(inner, &shape[1..]))
            }
            _ => None,
        })
        .collect();
    let mut places = Vec::with_capacity(shape[0] as usize * stride);
    for at in 0..shape[0] as usize {
        let repeated = repeats && at >= vals.len();
        match inner.get(at % vals.len().max(1)) {
            Some(Some(inner)) if inner.len() == stride => {
                places.extend(inner.iter().map(|&inner_repeated| repeated || inner_repeated))
            }
            _ => places.extend(std::iter::repeat(repeated).take(stride)),
        }
    }
    places
}

/// The numbers of values that `pattern` has as a pattern of patterns for an array with
/// `rank` ranges, if it is one: each of its values down to the last range is a pattern
/// with as many values as the others beside it.
pub(crate) fn own_shape(pattern: &ast::ArrayExpr, rank: usize) -> Option<Vec<u32>> {
    let len = u32::try_from(len(pattern)?).ok().filter(|&len| len > 0)?;
    if rank == 1 {
        return Some(vec![len]);
    }
    let mut inner: Option<Vec<u32>> = None;
    for val in list(pattern) {
        let ast::Expr::ArrayExpr(val) = val else { return None };
        let shape = own_shape(&val, rank - 1)?;
        match &inner {
            Some(inner) if *inner != shape => return None,
            _ => inner = Some(shape),
        }
    }
    let mut shape = vec![len];
    shape.extend(inner?);
    Some(shape)
}
