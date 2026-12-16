//! Genvar expressions (Verilog-AMS 2023, 6.6 `genvar_expression`): integer literals,
//! genvars, parentheses and the integer operators of the language. They are calculated on
//! the syntax tree when the module is compiled, in the integer arithmetic of Verilog: 32
//! bit, a division rounds towards zero. An overflow and a division by zero are errors.
//!
//! The head of an analog for-loop is made of them and in its body they are replaced by
//! their value (`body::genvar`). Without genvars they are the constant integers of a
//! declaration ([`eval_const`]): the range of a bus, the index of a bit and the bounds of a
//! part of a bus (`item_tree::lower`, `item_tree::BusPart`).

use syntax::ast::{self, BinaryOp, FunctionRef, LiteralKind, UnaryOp};
use syntax::AstNode;

/// Why an expression has no value as a genvar expression
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NoValue {
    /// A name that is no genvar. `kind` says what it names (`parameter`, `variable`, ...),
    /// `None` if the name was not found.
    Name { name: String, kind: Option<&'static str> },
    /// A real number
    Real,
    /// A string
    String,
    /// An integer literal that does not fit in 32 bits
    BigInt(String),
    /// The call of a function
    Call(String),
    /// `**`: its result is a real
    Power,
    /// Anything else that is no integer (an array, `inf`, a bit of a bus, ...)
    Other,
    /// A piece of the expression is missing: the parser has reported that
    Missing,
    /// A genvar that has no value here: the caller has reported that
    Reported,
    /// The result of the operation (`lhs op rhs`) does not fit in 32 bits
    Overflow(String),
    /// A division or a remainder (`lhs op 0`)
    DivisionByZero(String),
    /// A shift by less than 0 or by more than 31 bits
    Shift(i32),
}

impl NoValue {
    /// The expression is a genvar expression, but the calculation fails
    pub fn is_arithmetic(&self) -> bool {
        matches!(self, NoValue::Overflow(_) | NoValue::DivisionByZero(_) | NoValue::Shift(_))
    }
}

/// The value of the genvar expression `expr`, and whether it names a genvar. `genvar` gives
/// the value of a name that is a genvar, and for any other name why it has none.
///
/// Of `&&`, `||` and `?:` only the side that decides is calculated (`i == 0 || 8/i > 2`).
/// The other side still has to be a genvar expression. An error names the piece of `expr`
/// that has no value.
pub fn eval(
    expr: &ast::Expr,
    genvar: &mut dyn FnMut(&ast::PathExpr) -> Result<i32, NoValue>,
) -> Result<(i32, bool), (ast::Expr, NoValue)> {
    walk(expr, genvar, true)
}

/// The value of `expr` where no name has a value: a constant integer of a declaration,
/// which is known when the module is compiled. The range of a bus, of an array and on the
/// name of a vector branch, the index of a bit of a bus as a terminal of a branch, the
/// bounds of a part of a bus, as a terminal of a branch and at the port of an instance, and
/// there the index of a bit and the replication constant of a concatenation. A macro can
/// set such a constant, a parameter cannot: a parameter, a variable and a genvar are names
/// without a value here, and so is everything that [`eval`] has no value for.
pub fn eval_const(expr: &ast::Expr) -> Result<i32, (ast::Expr, NoValue)> {
    eval(expr, &mut |_| Err(NoValue::Other)).map(|(val, _)| val)
}

/// Whether `expr` is a genvar expression, without calculating it: `Ok` says whether it names
/// a genvar, an error names the piece that is no genvar expression. `genvar` says whether
/// a name is a genvar (`Ok`, its value is not used) or why it has no value.
pub fn check(
    expr: &ast::Expr,
    genvar: &mut dyn FnMut(&ast::PathExpr) -> Result<i32, NoValue>,
) -> Result<bool, (ast::Expr, NoValue)> {
    walk(expr, genvar, false).map(|(_, names_genvar)| names_genvar)
}

/// The operand `operand` of `expr`
fn walk_operand(
    operand: Option<ast::Expr>,
    expr: &ast::Expr,
    genvar: &mut dyn FnMut(&ast::PathExpr) -> Result<i32, NoValue>,
    calc: bool,
) -> Result<(i32, bool), (ast::Expr, NoValue)> {
    match operand {
        Some(operand) => walk(&operand, genvar, calc),
        None => Err((expr.clone(), NoValue::Missing)),
    }
}

/// Walks all of `expr`, so that every piece is known to be a genvar expression. A piece is
/// calculated only if `calc` is set: without it the value that is returned means nothing.
fn walk(
    expr: &ast::Expr,
    genvar: &mut dyn FnMut(&ast::PathExpr) -> Result<i32, NoValue>,
    calc: bool,
) -> Result<(i32, bool), (ast::Expr, NoValue)> {
    let fail = |why| Err((expr.clone(), why));
    match expr {
        ast::Expr::Literal(lit) => match lit.kind() {
            LiteralKind::IntNumber(int) => match int.value() {
                Some(val) => Ok((val, false)),
                None => fail(NoValue::BigInt(lit.syntax().text().to_string())),
            },
            LiteralKind::SiRealNumber(_) | LiteralKind::StdRealNumber(_) => fail(NoValue::Real),
            LiteralKind::String(_) => fail(NoValue::String),
            LiteralKind::Inf => fail(NoValue::Other),
        },

        ast::Expr::PathExpr(path) => match genvar(path) {
            Ok(val) => Ok((val, true)),
            Err(why) => fail(why),
        },

        ast::Expr::ParenExpr(paren) => walk_operand(paren.expr(), expr, genvar, calc),

        ast::Expr::PrefixExpr(prefix) => {
            let Some(op) = prefix.op_kind() else { return fail(NoValue::Missing) };
            let (val, names_genvar) = walk_operand(prefix.expr(), expr, genvar, calc)?;
            let val = match op {
                _ if !calc => 0,
                UnaryOp::Identity => val,
                UnaryOp::BitNegate => !val,
                UnaryOp::Not => i32::from(val == 0),
                UnaryOp::Neg => match val.checked_neg() {
                    Some(val) => val,
                    None => return fail(NoValue::Overflow(format!("-({val})"))),
                },
            };
            Ok((val, names_genvar))
        }

        ast::Expr::BinExpr(bin) => {
            let op = match bin.op_kind() {
                Some(BinaryOp::Power) => return fail(NoValue::Power),
                Some(op) => op,
                None => return fail(NoValue::Missing),
            };
            let (lhs, lhs_genvar) = walk_operand(bin.lhs(), expr, genvar, calc)?;
            // the left side decides `&&` and `||`
            let calc_rhs = match op {
                BinaryOp::BooleanAnd => calc && lhs != 0,
                BinaryOp::BooleanOr => calc && lhs == 0,
                _ => calc,
            };
            let (rhs, rhs_genvar) = walk_operand(bin.rhs(), expr, genvar, calc_rhs)?;
            let val = if calc {
                match bin_op(op, lhs, rhs) {
                    Ok(val) => val,
                    Err(why) => return fail(why),
                }
            } else {
                0
            };
            Ok((val, lhs_genvar | rhs_genvar))
        }

        ast::Expr::SelectExpr(select) => {
            let (cond, cond_genvar) = walk_operand(select.condition(), expr, genvar, calc)?;
            let (then_val, then_genvar) =
                walk_operand(select.then_val(), expr, genvar, calc && cond != 0)?;
            let (else_val, else_genvar) =
                walk_operand(select.else_val(), expr, genvar, calc && cond == 0)?;
            let val = if cond != 0 { then_val } else { else_val };
            Ok((val, cond_genvar | then_genvar | else_genvar))
        }

        ast::Expr::Call(call) => {
            let name = match call.function_ref() {
                Some(FunctionRef::Path(path)) => path.syntax().text().to_string(),
                Some(FunctionRef::SysFun(fun)) => fun.syntax().text().to_string(),
                None => return fail(NoValue::Missing),
            };
            fail(NoValue::Call(name))
        }

        ast::Expr::ArrayExpr(_)
        | ast::Expr::PortFlow(_)
        | ast::Expr::BitSelectExpr(_)
        | ast::Expr::PartSelectExpr(_) => fail(NoValue::Other),
    }
}

/// `lhs op rhs` in 32-bit integer arithmetic. A comparison and a logic operator give 0 or 1.
fn bin_op(op: BinaryOp, lhs: i32, rhs: i32) -> Result<i32, NoValue> {
    let overflow =
        |val: Option<i32>| val.ok_or_else(|| NoValue::Overflow(format!("{lhs} {op} {rhs}")));
    // a shift moves the 32 bits of an integer by 0 to 31 places and fills with zeros
    let shift = |shifted: fn(u32, u32) -> u32| match u32::try_from(rhs) {
        Ok(count) if count < 32 => Ok(shifted(lhs as u32, count) as i32),
        _ => Err(NoValue::Shift(rhs)),
    };
    let val = match op {
        BinaryOp::Addition => overflow(lhs.checked_add(rhs))?,
        BinaryOp::Subtraction => overflow(lhs.checked_sub(rhs))?,
        BinaryOp::Multiplication => overflow(lhs.checked_mul(rhs))?,
        BinaryOp::Division | BinaryOp::Remainder if rhs == 0 => {
            return Err(NoValue::DivisionByZero(format!("{lhs} {op} 0")))
        }
        // towards zero; the smallest integer divided by -1 does not fit
        BinaryOp::Division => overflow(lhs.checked_div(rhs))?,
        // the sign of the left side
        BinaryOp::Remainder => lhs.wrapping_rem(rhs),
        BinaryOp::LeftShift => shift(|val, count| val << count)?,
        BinaryOp::RightShift => shift(|val, count| val >> count)?,
        BinaryOp::BitwiseAnd => lhs & rhs,
        BinaryOp::BitwiseOr => lhs | rhs,
        BinaryOp::BitwiseXor => lhs ^ rhs,
        BinaryOp::BitwiseEq => !(lhs ^ rhs),
        BinaryOp::EqualityTest => i32::from(lhs == rhs),
        BinaryOp::NegatedEqualityTest => i32::from(lhs != rhs),
        BinaryOp::LesserTest => i32::from(lhs < rhs),
        BinaryOp::LesserEqualTest => i32::from(lhs <= rhs),
        BinaryOp::GreaterTest => i32::from(lhs > rhs),
        BinaryOp::GreaterEqualTest => i32::from(lhs >= rhs),
        BinaryOp::BooleanAnd => i32::from(lhs != 0 && rhs != 0),
        BinaryOp::BooleanOr => i32::from(lhs != 0 || rhs != 0),
        // `**` gives a real: it is no operator of a genvar expression
        BinaryOp::Power => return Err(NoValue::Power),
    };
    Ok(val)
}
