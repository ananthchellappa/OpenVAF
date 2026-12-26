use std::str::CharIndices;

use hir_def::{ExprId, Type};
use syntax::{TextRange, TextSize};

use crate::inference::InferenceDiagnostic;

/// The largest field width and the largest precision of a format specification. C
/// guarantees that one conversion can produce 4095 characters (C11, 7.21.6.1).
pub const MAX_FMT_FIELD: u64 = 4095;

const DIGITS: [char; 10] = ['0', '1', '2', '3', '4', '5', '6', '7', '8', '9'];
const REAL_FMT: [char; 8] = ['e', 'E', 'f', 'F', 'g', 'G', 'r', 'R'];
const ESCAPES: [char; 5] = ['%', 'm', 'M', 'l', 'L'];
const INT_FMT: [char; 12] = ['d', 'D', 'h', 'H', 'o', 'O', 'b', 'B', 'c', 'C', 's', 'S'];

#[derive(PartialEq, Eq, PartialOrd, Ord, Copy, Clone)]
enum ParserState {
    Flags,
    FixedFmtLit,
    DynamicFmtLit,
    AnyPrecision,
    FixedPrecision,
    DynamicPrecsion,
}

impl ParserState {
    fn start_precision(self) -> bool {
        self < Self::AnyPrecision
    }

    /// `first`: no character of the specification was read yet. `plain`: no flag but `-`
    /// was read, so an integer or string conversion may follow a field width.
    fn candidates(self, first: bool, plain: bool) -> Vec<char> {
        let mut res = Vec::new();
        match self {
            ParserState::Flags => {
                res.extend(['-', '+', ' ', '#']);
                res.extend(DIGITS);
                res.extend(['*', '.']);
            }
            ParserState::FixedFmtLit => {
                res.extend(DIGITS);
                res.push('.');
            }
            ParserState::DynamicFmtLit => res.push('.'),
            ParserState::AnyPrecision => {
                res.extend(DIGITS);
                res.push('*');
                return res;
            }
            ParserState::FixedPrecision => res.extend(DIGITS),
            ParserState::DynamicPrecsion => (),
        }
        res.extend(REAL_FMT);
        if first {
            res.extend(ESCAPES);
        }
        if plain && matches!(self, ParserState::Flags | ParserState::FixedFmtLit) {
            res.extend(INT_FMT);
        }
        res
    }
}

pub struct ParseResult {
    pub dynamic_args: Vec<TextSize>,
    pub err: Option<InferenceDiagnostic>,
    pub end: TextSize,
    /// The type of the argument that the conversion displays
    pub ty: Type,
}

/// Parses a format specification from the character behind its `%` to its conversion.
///
/// A real conversion (`e`, `f`, `g`, `r`) takes what C takes in front of it: flags, a field
/// width and a precision, each of the last two a number or `*` ("have the full formatting
/// capabilities available in the C language", Verilog-AMS 2023, 9.4.3). An integer or
/// string conversion (`d`, `h`, `o`, `b`, `c`, `s`) takes the flag `-` and a field width
/// that is a number: `%0d` is the example of 3.4.8 ("%0d means write int in minimum
/// width"), `%5d`, `%-5d` and `%05d` are what C makes of them.
pub fn parse_fmt_spec(
    start: u32,
    fmt_expr: ExprId,
    mut pos: Option<(usize, char)>,
    chars: &mut CharIndices,
) -> ParseResult {
    let mut state = ParserState::Flags;
    let mut end = start + 1;
    let mut dynamic_args = Vec::new();
    let mut err = None;
    let mut ty = Type::Real;
    let mut first = true;
    // no flag but `-`
    let mut plain = true;
    // the field width and the precision, where they are numbers, with their places
    let mut width: Option<(u64, u32)> = None;
    let mut precision: Option<(u64, u32)> = None;
    let digit = |num: &mut Option<(u64, u32)>, off: usize, c: char| {
        let (val, _) = num.get_or_insert((0, off as u32));
        *val = val.saturating_mul(10).saturating_add(c.to_digit(10).unwrap().into());
    };
    loop {
        if let Some((off, c)) = pos {
            end = (off + c.len_utf8()) as u32;
            match c {
                // flags
                '-' if state == ParserState::Flags => {}
                '+' | ' ' | '#' if state == ParserState::Flags => plain = false,
                '0'..='9' if state == ParserState::Flags => {
                    digit(&mut width, off, c);
                    state = ParserState::FixedFmtLit;
                }
                '*' if state == ParserState::Flags => {
                    dynamic_args.push(off.try_into().unwrap());
                    state = ParserState::DynamicFmtLit;
                }
                '.' if state.start_precision() => {
                    state = ParserState::AnyPrecision;
                }

                '*' if state == ParserState::AnyPrecision => {
                    dynamic_args.push(off.try_into().unwrap());
                    state = ParserState::DynamicPrecsion
                }
                '0'..='9' if state == ParserState::AnyPrecision => {
                    digit(&mut precision, off, c);
                    state = ParserState::FixedPrecision
                }
                '0'..='9' if state == ParserState::FixedFmtLit => digit(&mut width, off, c),
                '0'..='9' if state == ParserState::FixedPrecision => digit(&mut precision, off, c),
                'e'..='g' | 'E'..='G' | 'r' | 'R' if state != ParserState::AnyPrecision => {
                    break;
                }
                'd' | 'D' | 'h' | 'H' | 'o' | 'O' | 'b' | 'B' | 'c' | 'C'
                    if plain && matches!(state, ParserState::Flags | ParserState::FixedFmtLit) =>
                {
                    ty = Type::Integer;
                    break;
                }
                's' | 'S'
                    if plain && matches!(state, ParserState::Flags | ParserState::FixedFmtLit) =>
                {
                    ty = Type::String;
                    break;
                }
                _ => {
                    err = Some(InferenceDiagnostic::InvalidFmtSpecifierChar {
                        fmt_lit: fmt_expr,
                        lit_range: TextRange::new(off.try_into().unwrap(), end.try_into().unwrap()),
                        err_char: c,
                        candidates: state.candidates(first, plain),
                    });
                    break;
                }
            }

            first = false;
            pos = chars.next();
        } else {
            err = Some(InferenceDiagnostic::InvalidFmtSpecifierEnd {
                fmt_lit: fmt_expr,
                lit_range: TextRange::new(start.try_into().unwrap(), end.try_into().unwrap()),
            });
            break;
        }
    }

    if err.is_none() {
        let too_large = |num: Option<(u64, u32)>, precision| match num {
            Some((val, off)) if val > MAX_FMT_FIELD => {
                Some(InferenceDiagnostic::FmtSpecifierFieldTooLarge {
                    fmt_lit: fmt_expr,
                    lit_range: TextRange::new(off.into(), end.into()),
                    val,
                    precision,
                })
            }
            _ => None,
        };
        err = too_large(width, false).or_else(|| too_large(precision, true));
    }

    ParseResult { dynamic_args, err, end: end.into(), ty }
}

/// The largest maximum field width of a conversion of `$sscanf`: the largest integer
pub const MAX_SCAN_WIDTH: u64 = i32::MAX as u64;

/// A conversion of the format of `$sscanf`
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScanConversion {
    /// The conversion code: `d`, `f`, `e`, `g`, `r`, `s` or `m`
    pub code: char,
    /// With `*`: the conversion reads its field and assigns nothing, so it takes no
    /// destination
    pub suppressed: bool,
    /// The specification in the literal, from its `%` to its code
    pub range: TextRange,
}

impl ScanConversion {
    /// Whether the conversion gives a text (`%s`, `%m`) and not a number
    pub fn is_text(&self) -> bool {
        matches!(self.code, 's' | 'm')
    }
}

/// What is wrong with a conversion specification of the format of `$sscanf`
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScanFormatError {
    /// The format ends inside the specification
    End,
    /// A character that no specification of `$sscanf` has, as its conversion code or in
    /// front of it
    Unsupported(char),
    /// A maximum field width of 0
    ZeroWidth,
    /// A maximum field width above [`MAX_SCAN_WIDTH`]
    WidthTooLarge,
    /// `%%` with `*` or with a field width
    Percent,
    /// `%m` with a field width, behind `*` if `suppressed`
    PathWidth { suppressed: bool },
}

/// The conversions of the format `fmt` of `$sscanf` in their order, or the first
/// specification that is wrong, with its place in the literal.
///
/// "Conversion specifications consisting of the character %, an optional assignment
/// suppression character *, a decimal digit string that specifies an optional numerical
/// maximum field width, and a conversion code." (Verilog-AMS 2023, 9.5.4.2). The codes are
/// `%` (which is no conversion: it matches a `%`), `d`, `f`, `e`, `g`, `r`, `s` and `m`.
/// "If an invalid conversion character follows the %, the results of the operation are
/// implementation dependent.": it is an error here. A field width is at least 1; `%%`
/// takes neither `*` nor a width, and `%m`, which reads nothing, no width.
///
/// The type checker, the validations and the lowering all ask here, and the library scans
/// by the same rules (`sc_scan` in stdlib.c).
pub fn scan_conversions(fmt: &str) -> Result<Vec<ScanConversion>, (ScanFormatError, TextRange)> {
    let mut conversions = Vec::new();
    let mut chars = fmt.char_indices().peekable();
    while let Some((start, c)) = chars.next() {
        if c != '%' {
            continue;
        }
        let range = |end: usize| TextRange::new((start as u32).into(), (end as u32).into());
        let suppressed = chars.next_if(|&(_, c)| c == '*').is_some();
        let mut width: Option<u64> = None;
        while let Some((_, digit)) = chars.next_if(|(_, c)| c.is_ascii_digit()) {
            let digit = u64::from(digit.to_digit(10).unwrap());
            width = Some(width.unwrap_or(0).saturating_mul(10).saturating_add(digit));
        }
        let Some((at, code)) = chars.next() else {
            return Err((ScanFormatError::End, range(fmt.len())));
        };
        let range = range(at + code.len_utf8());
        let err = if !matches!(code, 'd' | 'f' | 'e' | 'g' | 'r' | 's' | 'm' | '%') {
            Some(ScanFormatError::Unsupported(code))
        } else if width == Some(0) {
            Some(ScanFormatError::ZeroWidth)
        } else if width.is_some_and(|width| width > MAX_SCAN_WIDTH) {
            Some(ScanFormatError::WidthTooLarge)
        } else if code == '%' && (suppressed || width.is_some()) {
            Some(ScanFormatError::Percent)
        } else if code == 'm' && width.is_some() {
            Some(ScanFormatError::PathWidth { suppressed })
        } else {
            None
        };
        if let Some(err) = err {
            return Err((err, range));
        }
        if code != '%' {
            conversions.push(ScanConversion { code, suppressed, range });
        }
    }
    Ok(conversions)
}
