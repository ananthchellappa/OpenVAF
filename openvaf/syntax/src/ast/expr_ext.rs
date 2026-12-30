//! Various extension methods to ast Expr Nodes, which are hard to code-generate.

use stdx::impl_display;

use super::Stmt;
use crate::ast::{self, support, AstChildren, AstNode, AstToken};
use crate::{SyntaxKind, SyntaxToken, T};
use ast::ConstExprValue;

use std::borrow::Cow;

impl ast::ConstExprValue {
    pub fn as_real(&self) -> Option<f64> {
        match self {
            &ConstExprValue::Int(v) => return Some(v.into()),
            &ConstExprValue::Float(v) => return Some(v.into()),
            _ => return None,
        }
    }
}

impl ast::Expr {
    pub fn as_literal(&self) -> Option<LiteralKind> {
        if let ast::Expr::Literal(lit) = self {
            Some(lit.kind())
        } else {
            None
        }
    }
    pub fn as_str_literal(&self) -> Option<String> {
        if let Some(LiteralKind::String(lit)) = self.as_literal() {
            Some(lit.unescaped_value())
        } else {
            None
        }
    }

    // Returns constant expression value (for computing attribute values)
    // Takes into account unary +/-, handles scalar real/integer/string
    // This evaluation is performed at AST level, not HIR level
    pub fn as_constexprval(&self) -> Option<ConstExprValue> {
        // Must use Cow because .expr() returns Option<Expr> while
        // self is &Expr and cannot be converted into Option<Expr>
        let (val, negate) = if let ast::Expr::PrefixExpr(pfxe) = self {
            match pfxe.op_kind() {
                // -, skip to argument
                Some(UnaryOp::Neg) => (pfxe.expr().map(Cow::Owned), true),
                // +, skip to argument
                Some(UnaryOp::Identity) => (pfxe.expr().map(Cow::Owned), false),
                // Everything else cannot be evaluated
                _ => return None,
            }
        } else {
            // Not unary Op
            (Some(Cow::Borrowed(self)), false)
        };

        // If we have no expression, give up
        if val.is_none() {
            return None;
        }

        // Get value, negate if required
        match &*val.unwrap() {
            ast::Expr::Literal(lit) => match lit.kind() {
                LiteralKind::String(lit) => Some(ConstExprValue::String(lit.unescaped_value())), // Some(lit.unescaped_value()),
                LiteralKind::StdRealNumber(f) => Some(ConstExprValue::Float(if negate {
                    (-f.value()).into()
                } else {
                    f.value().into()
                })),
                LiteralKind::SiRealNumber(f) => Some(ConstExprValue::Float(if negate {
                    (-f.value()).into()
                } else {
                    f.value().into()
                })),
                LiteralKind::IntNumber(i) => Some(match i.value() {
                    // The minus of the smallest integer, which has a literal with a base
                    // (`-'sh80000000`), has no value in 32 bits: it is no constant that is
                    // read here, as `-(-2147483647 - 1)` is none.
                    Some(int) => ConstExprValue::Int(if negate { int.checked_neg()? } else { int }),
                    // doesn't fit in i32 (Verilog-A `integer`'s width) -- still a valid real
                    // constant, e.g. a laplace_nd coefficient too large to be a bit-select
                    // index/bus width anyway (those consumers already reject a non-Int here).
                    None => {
                        let f = i.value_as_f64();
                        ConstExprValue::Float((if negate { -f } else { f }).into())
                    }
                }),
                _ => None,
            },
            _ => None,
        }
    }
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum UnaryOp {
    /// The `~` operator for bit inversion
    BitNegate,
    /// The `!` operator for logical inversion
    Not,
    /// The `-` operator for negation
    Neg,
    /// The `+` operator (does absolutely nothing)
    Identity,
}

impl ast::PrefixExpr {
    pub fn op_kind(&self) -> Option<UnaryOp> {
        match self.op_token()?.kind() {
            T![~] => Some(UnaryOp::BitNegate),
            T![!] => Some(UnaryOp::Not),
            T![-] => Some(UnaryOp::Neg),
            T![+] => Some(UnaryOp::Identity),
            _ => None,
        }
    }

    pub fn op_token(&self) -> Option<SyntaxToken> {
        self.syntax().first_child_or_token()?.into_token()
    }
}

impl_display! {
    match UnaryOp{
        UnaryOp::BitNegate => "~";
        UnaryOp::Not => "!";
        UnaryOp::Neg => "-";
        UnaryOp::Identity => "+";
    }
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum BinaryOp {
    /// The `||` operator for boolean OR
    BooleanOr,
    /// The `&&` operator for boolean AND
    BooleanAnd,
    /// The `==` operator for equality testing
    EqualityTest,
    /// The `!=` operator for equality testing
    NegatedEqualityTest,
    /// The `<=` operator for lesser-equal testing
    LesserEqualTest,
    /// The `>=` operator for greater-equal testing
    GreaterEqualTest,
    /// The `<` operator for comparison
    LesserTest,
    /// The `>` operator for comparison
    GreaterTest,
    /// The `+` operator for addition
    Addition,
    /// The `*` operator for multiplication
    Multiplication,
    /// The `-` operator for subtraction
    Subtraction,
    /// The `/` operator for division
    Division,
    /// The `%` operator for remainder after division
    Remainder,
    /// The `<<` operator for left shift
    LeftShift,
    /// The `>>` operator for right shift
    RightShift,
    /// The `^` operator for bitwise XOR
    BitwiseXor,
    /// The `~^`/`^~` operator for bitwise XOR
    BitwiseEq,
    /// The `|` operator for bitwise OR
    BitwiseOr,
    /// The `&` operator for bitwise AND
    BitwiseAnd,
    /// The `**` operator for exponents
    Power,
}

impl ast::BinExpr {
    pub fn op_details(&self) -> Option<(SyntaxToken, BinaryOp)> {
        self.syntax().children_with_tokens().filter_map(|it| it.into_token()).find_map(|c| {
            let bin_op = match c.kind() {
                T![||] => BinaryOp::BooleanOr,
                T![&&] => BinaryOp::BooleanAnd,
                T![==] => BinaryOp::EqualityTest,
                T![!=] => BinaryOp::NegatedEqualityTest,
                T![<=] => BinaryOp::LesserEqualTest,
                T![>=] => BinaryOp::GreaterEqualTest,
                T![<] => BinaryOp::LesserTest,
                T![>] => BinaryOp::GreaterTest,
                T![+] => BinaryOp::Addition,
                T![*] => BinaryOp::Multiplication,
                T![-] => BinaryOp::Subtraction,
                T![/] => BinaryOp::Division,
                T![%] => BinaryOp::Remainder,
                T![<<] => BinaryOp::LeftShift,
                T![>>] => BinaryOp::RightShift,
                T![^] => BinaryOp::BitwiseXor,
                T![|] => BinaryOp::BitwiseOr,
                T![&] => BinaryOp::BitwiseAnd,
                T![**] => BinaryOp::Power,
                T![~^] | T![^~] => BinaryOp::BitwiseEq,
                _ => return None,
            };
            Some((c, bin_op))
        })
    }

    pub fn op_kind(&self) -> Option<BinaryOp> {
        self.op_details().map(|t| t.1)
    }

    pub fn op_token(&self) -> Option<SyntaxToken> {
        self.op_details().map(|t| t.0)
    }

    pub fn lhs(&self) -> Option<ast::Expr> {
        support::children(self.syntax()).next()
    }

    pub fn rhs(&self) -> Option<ast::Expr> {
        support::children(self.syntax()).nth(1)
    }

    // pub fn sub_exprs(&self) -> (Option<ast::Expr>, Option<ast::Expr>) {
    //     let mut children = support::children(self.syntax());
    //     let first = children.next();
    //     let second = children.next();
    //     (first, second)
    // }
}

impl_display! {
    match BinaryOp{
        BinaryOp::BooleanOr => "||";
        BinaryOp::BooleanAnd => "&&";
        BinaryOp::EqualityTest => "==";
        BinaryOp::NegatedEqualityTest => "!=";
        BinaryOp::LesserEqualTest => "<=";
        BinaryOp::GreaterEqualTest => ">=";
        BinaryOp::LesserTest => "<";
        BinaryOp::GreaterTest => ">";
        BinaryOp::Addition => "+";
        BinaryOp::Multiplication => "*";
        BinaryOp::Subtraction => "-";
        BinaryOp::Division => "/";
        BinaryOp::Remainder => "%";
        BinaryOp::LeftShift => "<<";
        BinaryOp::RightShift => ">>";
        BinaryOp::BitwiseXor => "^";
        BinaryOp::BitwiseEq => "~^";
        BinaryOp::BitwiseOr => "|";
        BinaryOp::BitwiseAnd => "&";
        BinaryOp::Power => "**";
    }
}

pub enum ArrayExprKind {
    Repeat { initializer: Option<ast::Expr>, repeat: Option<ast::Expr> },
    ElementList(AstChildren<ast::Expr>),
}

impl ast::Replication {
    /// The list that stands `count` times: the values in the inner braces of
    /// `'{count{a, b}}`. It is the expression behind the count.
    pub fn values(&self) -> Option<ast::ArrayExpr> {
        match support::children::<ast::Expr>(self.syntax()).nth(1)? {
            ast::Expr::ArrayExpr(list) => Some(list),
            _ => None,
        }
    }
}

impl ast::ArrayExpr {
    pub fn kind(&self) -> ArrayExprKind {
        if self.is_repeat() {
            ArrayExprKind::Repeat {
                initializer: support::children(self.syntax()).next(),
                repeat: support::children(self.syntax()).nth(1),
            }
        } else {
            ArrayExprKind::ElementList(support::children(self.syntax()))
        }
    }

    fn is_repeat(&self) -> bool {
        self.syntax().children_with_tokens().any(|it| it.kind() == T![;])
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum LiteralKind {
    String(ast::StrLit),
    IntNumber(ast::IntNumber),
    SiRealNumber(ast::SiRealNumber),
    StdRealNumber(ast::StdRealNumber),
    Inf,
}

impl ast::Literal {
    pub fn token(&self) -> SyntaxToken {
        self.syntax()
            .children_with_tokens()
            .find(|e| !e.kind().is_trivia())
            .and_then(|e| e.into_token())
            .unwrap()
    }
    pub fn kind(&self) -> LiteralKind {
        let token = self.token();

        if let Some(t) = ast::IntNumber::cast(token.clone()) {
            return LiteralKind::IntNumber(t);
        }
        if let Some(t) = ast::SiRealNumber::cast(token.clone()) {
            return LiteralKind::SiRealNumber(t);
        }
        if let Some(t) = ast::StdRealNumber::cast(token.clone()) {
            return LiteralKind::StdRealNumber(t);
        }

        if let Some(t) = ast::StrLit::cast(token.clone()) {
            return LiteralKind::String(t);
        }

        match token.kind() {
            T![inf] => LiteralKind::Inf,
            // an integer with a base and without a size
            SyntaxKind::BASED_NUMBER => LiteralKind::IntNumber(ast::IntNumber { syntax: token }),
            _ => unreachable!(),
        }
    }

    /// The value of an integer with a base (`'h 837FF`, `4'b1001`, `4 'shf`), or why it has
    /// none: `None` for every other literal. Its tokens are the size, if it has one, and
    /// the base with the digits.
    pub fn based_int(&self) -> Option<Result<i32, String>> {
        let tokens = || self.syntax().children_with_tokens().filter_map(|it| it.into_token());
        let based = tokens().find(|it| it.kind() == SyntaxKind::BASED_NUMBER)?;
        let size = tokens().find(|it| it.kind() == SyntaxKind::INT_NUMBER);
        Some(based_int(size.as_ref().map(|it| it.text()), based.text()))
    }

    /// The value of an integer literal by the text of its tokens, with or without a minus
    /// in front: a decimal number (`1`, `-1`) or an integer with a base (`'h1`, `2 'sb 01`,
    /// `-1'b1`), whose tokens are its size, if it has one, and the base with the digits.
    /// `None` for anything else, and for a number that has no value as an integer. It is
    /// for a pass that reads the text of a module by its tokens, as the flattening reads
    /// the index of a bit of a bus port: the number is there what it is in the syntax tree.
    pub fn int(tokens: &[&str]) -> Option<i32> {
        match *tokens {
            ["-", ref rest @ ..] if rest.first() != Some(&"-") => Self::int(rest)?.checked_neg(),
            // an apostrophe that no base follows is a token of its own, and no number
            [.., "'"] => None,
            [based] if based.starts_with('\'') => based_int(None, based).ok(),
            [size, based] if based.starts_with('\'') => based_int(Some(size), based).ok(),
            [number] => number.parse().ok(),
            _ => None,
        }
    }
}

/// The value of an integer with a base: "a based constant, which shall be composed of up to
/// three tokens—an optional size constant, an apostrophe character (', ASCII 0x27) followed
/// by a base format character, and the digits representing the value of the number"
/// (Verilog-AMS 2023, 2.6.1). `based` is the token that the lexer makes of the last two.
///
/// It is an integer of the analog language, 32 bits in two's complement. With a size the
/// number has that many bits: "If the size of the unsigned number is larger than the size
/// specified for the constant, the unsigned number shall be truncated from the left."
/// Without one it has 32 bits, and no digit is cut off. With `s` in front of the base the
/// bits are a number in two's complement: "The s designator does not affect the bit pattern
/// specified, only its interpretation." Without it the number is not negative: one above
/// 2147483647 would be a negative integer, and is an error. So are the digits x, z and ?:
/// an integer of an analog block has no unknown and no high-impedance bits.
fn based_int(size: Option<&str>, based: &str) -> Result<i32, String> {
    const DOES_NOT_FIT: &str = "the value does not fit an integer, whose largest value is \
                                2147483647; with 's' in front of the base, as in 'shffff_ffff, \
                                the digits are a pattern in two's complement";
    let err = |problem: &str| Err(problem.to_owned());
    let signed = based[1..].starts_with(['s', 'S']);
    let (base, digits) = based[1 + usize::from(signed)..].split_at(1);
    let radix = match base {
        "b" | "B" => 2,
        "o" | "O" => 8,
        "d" | "D" => 10,
        _ => 16,
    };
    let bits = match size.map(|size| without_underscores(size).parse::<u32>()) {
        None => 32,
        Some(Ok(0)) => return err("the size of an integer cannot be 0"),
        Some(Ok(bits)) if bits <= 32 => bits,
        Some(_) => return err("an integer with a size above 32 bits is not supported"),
    };
    let digits = digits.trim_start_matches(|c: char| !c.is_ascii_graphic());
    if digits.is_empty() {
        return err("the digits of an integer with a base are missing: they follow the base on \
                    its line, as in 8 'hff");
    } else if digits.starts_with('_') {
        return err("an underscore cannot be the first character of the digits of an integer");
    }
    // the lower 64 bits of the number, and whether it has no more than these
    let (mut value, mut fits) = (0u64, true);
    for c in digits.chars().filter(|c| *c != '_') {
        let Some(digit) = c.to_digit(radix) else {
            return Err(if matches!(c, 'x' | 'X' | 'z' | 'Z' | '?') {
                format!(
                    "the digit '{c}' is not supported: the analog language has no unknown and no \
                     high-impedance value"
                )
            } else {
                format!("'{c}' is no digit of the base '{base}'")
            });
        };
        let (shifted, lost) = value.overflowing_mul(radix.into());
        let (sum, carry) = shifted.overflowing_add(digit.into());
        value = sum;
        fits &= !lost && !carry;
    }
    // the bits of the number, and whether they are all of it but what a size cuts off
    let cut = value & (u64::MAX >> (64 - bits));
    let whole = size.is_some() || fits && cut == value;
    match signed {
        true if whole => Ok(((cut << (64 - bits)) as i64 >> (64 - bits)) as i32),
        true => err("an integer without a size has 32 bits: the digits have more"),
        false => i32::try_from(cut).ok().filter(|_| whole).ok_or_else(|| DOES_NOT_FIT.to_owned()),
    }
}

/// The text of a number without the underscores that may separate its digits
/// (`1_000_000`, `236.123_763e-12`). Verilog-AMS 2023, A.8.7:
/// `unsigned_number ::= decimal_digit { _ | decimal_digit }`. The lexer makes one token
/// of such a number; the standard library does not parse the underscores.
fn without_underscores(src: &str) -> std::borrow::Cow<'_, str> {
    if src.contains('_') {
        src.replace('_', "").into()
    } else {
        src.into()
    }
}

impl ast::StdRealNumber {
    /// The end of a number whose exponent has no digits (`1e`, `1.5e+`).
    const EMPTY_EXPONENT: [char; 4] = ['e', 'E', '+', '-'];

    /// Whether the exponent has no digits. The lexer accepts such a number and the validation
    /// reports it.
    pub fn has_empty_exponent(&self) -> bool {
        without_underscores(self.syntax.text()).ends_with(Self::EMPTY_EXPONENT)
    }

    /// The value of the number. An exponent without digits is ignored.
    pub fn value(&self) -> f64 {
        let src = without_underscores(self.syntax.text());
        src.trim_end_matches(Self::EMPTY_EXPONENT).parse().unwrap()
    }
}

impl ast::SiRealNumber {
    pub fn value(&self) -> f64 {
        let src = without_underscores(self.syntax.text());
        let (src, scale_char) = src.split_at(src.len() - 1);
        let exp = match scale_char {
            "T" => 12,
            "G" => 9,
            "M" => 6,
            "K" | "k" => 3,
            "m" => -3,
            "u" => -6,
            "n" => -9,
            "p" => -12,
            "f" => -15,
            "a" => -18,
            _ => unreachable!(),
        };
        src.parse::<f64>().unwrap() * (10_f64).powi(exp)
    }
}

impl ast::IntNumber {
    /// Parses this integer literal's text as an `i32`, or `None` if it doesn't fit (e.g. a
    /// literal like `6134876650875544`, larger than Verilog-A's 32-bit `integer` type can
    /// hold) -- callers should fall back to `value_as_f64` in that case rather than treating
    /// it as an error, since a bare digit-string with no `.`/exponent is still a perfectly
    /// valid (if unusually spelled) real-number literal wherever a `real` is expected.
    ///
    /// An integer with a base has its value by [`ast::Literal::based_int`]. One that has no
    /// value is an error of the syntax, and 0 here.
    pub fn value(&self) -> Option<i32> {
        match self.syntax.parent().and_then(ast::Literal::cast).and_then(|it| it.based_int()) {
            Some(based) => Some(based.unwrap_or(0)),
            None => without_underscores(self.syntax.text()).parse().ok(),
        }
    }

    /// Parses this integer literal's text as an `f64`. Always succeeds for any token the
    /// lexer classified as `IntNumber` (a plain digit string is always valid float syntax,
    /// and never exceeds f64's much larger range) -- the fallback for `value()` returning
    /// `None`.
    pub fn value_as_f64(&self) -> f64 {
        without_underscores(self.syntax.text())
            .parse()
            .expect("IntNumber token must be valid float syntax too")
    }
}

impl ast::StrLit {
    /// The characters between the quotes. A string that the file ends in has no closing
    /// quote (the lexer reports it): its value is all that follows the opening one. A
    /// quote at its end is an escaped one, behind an odd number of backslashes.
    pub fn value(&self) -> &str {
        let src = &self.syntax.text()[1..];
        let escaped = |val: &str| (val.len() - val.trim_end_matches('\\').len()) % 2 == 1;
        match src.strip_suffix('"') {
            Some(val) if !escaped(val) => val,
            _ => src,
        }
    }
    pub fn unescaped_value(&self) -> String {
        unescape(self.value())
    }
}

/// The characters of a string literal without its quotes: "Table 2-2 lists these characters
/// in the right-hand column, with the escape sequence that represents the character in the
/// left-hand column" (Verilog-AMS 2023, 2.7): `\n`, `\t`, `\\`, `\"` and `\ddd`, "A character
/// specified in 1–3 octal digits". A backslash at the end of a line leaves the end of the
/// line. Any other backslash stays as it is, with the character that follows it.
///
/// The text is read once from the left: the `\\` of `"C:\\new"` is a backslash, and the `n`
/// behind it a letter.
///
/// A character with the value 0 is none of the string: "All "\0" characters in the string
/// literal are ignored (i.e., removed from the string)." (3.3, with `"hello\0world"` that
/// "sets s1 to "helloworld"").
pub fn unescape(src: &str) -> String {
    let mut res = String::with_capacity(src.len());
    let mut chars = src.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '\\' {
            res.push(c);
            continue;
        }
        match chars.peek().copied() {
            Some('n') => res.push('\n'),
            Some('t') => res.push('\t'),
            Some(c @ ('\\' | '"' | '\n')) => res.push(c),
            Some('\r') => res.push('\r'),
            Some(digit @ '0'..='7') => {
                let mut code = digit.to_digit(8).unwrap();
                chars.next();
                for _ in 0..2 {
                    match chars.peek().and_then(|digit| digit.to_digit(8)) {
                        Some(digit) => code = 8 * code + digit,
                        None => break,
                    }
                    chars.next();
                }
                // "Implementations may issue an error if the character represented is
                // greater than \377": the value has 9 bits at most and is taken as it is
                if code != 0 {
                    res.push(char::from_u32(code).unwrap_or(char::REPLACEMENT_CHARACTER));
                }
                continue;
            }
            // not an escape sequence of the table
            _ => {
                res.push('\\');
                continue;
            }
        }
        chars.next();
    }
    res
}

#[cfg(test)]
mod tests {
    use super::unescape;

    // Before, the sequences were replaced one kind after the other: the `\n` in `\\n` was
    // taken for a new line before `\\` was looked at.
    #[test]
    fn escape_sequences_are_read_from_the_left() {
        let cases = [
            (r"plain", "plain"),
            (r"a\nb\tc", "a\nb\tc"),
            (r#"say \"hi\""#, "say \"hi\""),
            (r"one \\ two", "one \\ two"),
            // a backslash, and the letter that follows it
            (r"C:\\new\\table", "C:\\new\\table"),
            (r"\\\\n", "\\\\n"),
            (r"\\\n", "\\\n"),
            (r#"\\""#, "\\\""),
            // 1 to 3 octal digits
            (r"\101\102c", "ABc"),
            (r"\7x", "\u{7}x"),
            (r"\1012", "A2"),
            (r"\60\061", "01"),
            // the character 0 is none of the string
            (r"\0", ""),
            (r"hello\0world", "helloworld"),
            (r"a\00b\000c\0", "abc"),
            (r"\0000", "0"),
            // no escape sequence of the table: as it is written
            (r"50\% \x41 \8", "50\\% \\x41 \\8"),
            (r"end\", "end\\"),
            // a backslash at the end of a line
            ("a\\\nb", "a\nb"),
            ("a\\\r\nb", "a\r\nb"),
            ("", ""),
        ];
        for (literal, value) in cases {
            assert_eq!(unescape(literal), value, "{literal:?}");
        }
    }
}
impl ast::BitSelectExpr {
    /// The indices of `x[i][j]`, the first one first: one for a bit of a bus and for an
    /// element of an array with one range.
    pub fn indices(&self) -> ast::AstChildren<ast::Expr> {
        support::children(self.syntax())
    }
}

impl ast::PortFlow {
    /// The indices of `<a[1]>`, the flow into a bit of a bus port: none for the flow into a
    /// port (`<a>`), one for a bit, and what else is written (`<a[1][0]>`).
    pub fn indices(&self) -> ast::AstChildren<ast::Expr> {
        support::children(self.syntax())
    }
}

impl ast::SelectExpr {
    pub fn then_val(&self) -> Option<ast::Expr> {
        support::children(self.syntax()).nth(1)
    }

    pub fn else_val(&self) -> Option<ast::Expr> {
        support::children(self.syntax()).nth(2)
    }
}

pub enum AsssigmentOp {
    /// a variable assignment stmt
    /// lhs must be an identifier (example `I = V(a,c)/R;`)
    Eq,

    /// a contribute (<+) stmt
    /// lhs must be a branch access (example `I(a,c) <+ V(a,c)/R;`)
    Contribute,

    /// an indirect branch assignment stmt
    /// lhs must be a branch access, rhs must be an equality expression
    /// (example `V(out):V(pin,nin) == 0;`)
    IndirectBranch,
}

impl ast::Assign {
    pub fn op_details(&self) -> Option<(SyntaxToken, AsssigmentOp)> {
        self.syntax().children_with_tokens().filter_map(|it| it.into_token()).find_map(|c| {
            let bin_op = match c.kind() {
                T![=] => AsssigmentOp::Eq,
                T![<+] => AsssigmentOp::Contribute,
                T![:] => AsssigmentOp::IndirectBranch,
                _ => return None,
            };
            Some((c, bin_op))
        })
    }
}

impl ast::BlockStmt {
    pub fn body(&self) -> AstChildren<Stmt> {
        support::children(self.syntax())
    }
}
