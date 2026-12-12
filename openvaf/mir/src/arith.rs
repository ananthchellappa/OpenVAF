//! Integer arithmetic of the MIR where C, and the instructions of a processor, leave the
//! result open: a division by zero, the smallest integer divided by -1 and a shift by the
//! width of an integer or more.
//!
//! The standard gives no value to the first two. They are defined here so that no
//! expression of a module stops the compiler or the simulator, and so that the value does
//! not depend on who works the expression out: the constant folding (`mir_opt`), the
//! interpreter (`mir_interpret`) and the instructions of the compiled module (`mir_llvm`,
//! which builds the same in LLVM IR) agree.
//!
//! The additive and multiplicative operators wrap around as two's complement does
//! (`i32::wrapping_add` and its relatives): an `add` of LLVM does the same.

/// `lhs / rhs`, truncated toward zero ("Integer division truncates any fractional part
/// toward zero (0).", Verilog-AMS 2023, 4.2.2). A division by zero is 0, as an unknown
/// result is in an integer that has no unknown bits. The smallest integer divided by -1
/// wraps around to itself, like every other overflow.
pub fn idiv(lhs: i32, rhs: i32) -> i32 {
    if rhs == 0 {
        0
    } else {
        lhs.wrapping_div(rhs)
    }
}

/// `lhs % rhs`, with the sign of `lhs`. The remainder of a division by zero is 0, and so
/// is that of the smallest integer divided by -1.
pub fn irem(lhs: i32, rhs: i32) -> i32 {
    if rhs == 0 {
        0
    } else {
        lhs.wrapping_rem(rhs)
    }
}

/// `lhs << rhs`. "Both the << and >> shift operators fill the vacated bit positions with
/// zeroes (0). The right operand is always treated as an unsigned number" (Verilog-AMS
/// 2023, 4.2.11): a shift by 32 or more, which a negative `rhs` is, leaves 0.
pub fn ishl(lhs: i32, rhs: i32) -> i32 {
    if (rhs as u32) < i32::BITS {
        lhs << rhs
    } else {
        0
    }
}

/// `lhs >> rhs`: zeros are shifted in, see [`ishl`].
pub fn ishr(lhs: i32, rhs: i32) -> i32 {
    if (rhs as u32) < i32::BITS {
        ((lhs as u32) >> rhs) as i32
    } else {
        0
    }
}

/// `$clog2(val)`: "the ceiling of the log base 2 of the argument (the log rounded up to an
/// integer value)" (Verilog-AMS 2023, 9.14). IEEE Std 1364-2005, to which that section
/// refers, takes the argument as an unsigned value and gives 0 for an argument of 0. It is
/// the number of bits of `val - 1`: 0 for 1, 3 for 8, 4 for 9, 32 for -1.
pub fn clog2(val: i32) -> i32 {
    if val == 0 {
        0
    } else {
        (u32::BITS - (val as u32 - 1).leading_zeros()) as i32
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn edges() {
        assert_eq!(idiv(7, 2), 3);
        assert_eq!(idiv(-7, 2), -3);
        assert_eq!(idiv(5, 0), 0);
        assert_eq!(idiv(0, 0), 0);
        assert_eq!(idiv(i32::MIN, -1), i32::MIN);
        assert_eq!(irem(-7, 2), -1);
        assert_eq!(irem(7, -2), 1);
        assert_eq!(irem(5, 0), 0);
        assert_eq!(irem(i32::MIN, -1), 0);
        assert_eq!(ishl(1, 31), i32::MIN);
        assert_eq!(ishl(3, 31), i32::MIN);
        assert_eq!(ishl(1, 32), 0);
        assert_eq!(ishl(1, -1), 0);
        assert_eq!(ishr(-8, 1), 2147483644);
        assert_eq!(ishr(-8, 31), 1);
        assert_eq!(ishr(-8, 32), 0);
        assert_eq!(ishr(-8, -1), 0);
        assert_eq!(ishr(-8, 0), -8);
    }

    #[test]
    fn ceiling_of_log2() {
        let vals = [0, 1, 2, 3, 4, 5, 8, 9, 1024, 1025, i32::MAX, -1, i32::MIN, i32::MIN + 1];
        let logs = [0, 0, 1, 2, 2, 3, 3, 4, 10, 11, 31, 32, 31, 32];
        for (val, log) in vals.into_iter().zip(logs) {
            assert_eq!(clog2(val), log, "$clog2({val})");
        }
    }
}
