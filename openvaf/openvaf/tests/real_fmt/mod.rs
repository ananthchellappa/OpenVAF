//! The text of a real conversion, made by the library itself.
//!
//! "The format specifications in Table 9-23 are used for real numbers and have the full
//! formatting capabilities available in the C language." (Verilog-AMS 2023, 9.4.3). A
//! library does not hand a real value to the `snprintf` of the process that loads it, whose
//! text follows the locale of that process: where the format of a display task, a file
//! task, `$swrite` or `$sformat` has a real value, a function of the library makes the
//! text. It is the text of C under the C locale: the exact digits of the double, rounded to
//! nearest and a tie to even, with the flags `-`, `+`, blank, `#` and `0`, a field width and
//! a precision (numbers or `*`). A format without a real value goes to `snprintf` as
//! before.
//!
//! What is expected is written by hand ([`edges`]; the long numbers by exact integer
//! arithmetic), or made by [`c_text`] from the digits of the formatter of the Rust standard
//! library ([`differential`]), which is compared with the `snprintf` of glibc where the test
//! runs on glibc. glibc has one text that is not C's: `%#g` of a value that the rounding
//! takes up to 10^P is `1.e+06` there, without the zeros that C asks for and that the
//! library writes (`1.00000e+06`, as both write 1000000.0).

use std::collections::BTreeMap;
use std::ffi::{c_char, CStr, CString};
use std::thread;
use std::time::Instant;

use camino::Utf8PathBuf;
use mini_harness::Result;

use crate::file_tasks::{find, module, report, same};
use crate::load::{record_calls, take_calls, OsdiModel, SimCall};
use crate::locale::{c_library, comma_locale, COMMA_LOCALES};
use crate::swrite::{load, no_params, same_long, Device, Shared, MODES, NONE, PLAIN};

/// Whether the C library of the test process is glibc
const GLIBC: bool = cfg!(all(target_os = "linux", target_env = "gnu"));

/// A real conversion of a C format: its flags, its field width, its precision and its
/// letter
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Spec {
    left: bool,
    plus: bool,
    space: bool,
    alt: bool,
    zero: bool,
    width: usize,
    prec: Option<usize>,
    conv: char,
}

impl Spec {
    /// The conversion `text`, as `%-+ #012.3e`; a `*` is read as no width and no precision
    fn parse(text: &str) -> Spec {
        let mut spec = Spec {
            left: false,
            plus: false,
            space: false,
            alt: false,
            zero: false,
            width: 0,
            prec: None,
            conv: text.chars().last().unwrap(),
        };
        let inner = &text[1..text.len() - 1];
        let rest = inner.trim_start_matches(['-', '+', ' ', '#', '0']);
        for flag in inner[..inner.len() - rest.len()].chars() {
            match flag {
                '-' => spec.left = true,
                '+' => spec.plus = true,
                ' ' => spec.space = true,
                '#' => spec.alt = true,
                _ => spec.zero = true,
            }
        }
        let (width, prec) = match rest.split_once('.') {
            Some((width, prec)) => (width, Some(prec)),
            None => (rest, None),
        };
        if width != "*" && !width.is_empty() {
            spec.width = width.parse().unwrap();
        }
        if let Some(prec) = prec.filter(|prec| *prec != "*") {
            spec.prec = Some(if prec.is_empty() { 0 } else { prec.parse().unwrap() });
        }
        spec
    }

    /// The conversion with what `*.*` takes from two integers: a negative width is the flag
    /// `-` and its magnitude, a negative precision is none
    fn starred(mut self, width: i32, prec: i32) -> Spec {
        self.left |= width < 0;
        self.width = width.unsigned_abs() as usize;
        self.prec = usize::try_from(prec).ok();
        self
    }

    /// The significant digits of `%g`
    fn digits(self) -> usize {
        match self.prec {
            None => 6,
            Some(0) => 1,
            Some(prec) => prec,
        }
    }
}

/// `%.<prec>e` of `mag`, which is finite and not negative, as C writes it: the digits of
/// the Rust formatter, an exponent of at least two digits with its sign, and a point
/// behind a single digit with `#`
fn exponential(mag: f64, prec: usize, alt: bool) -> String {
    let text = format!("{mag:.prec$e}");
    let (digits, exp) = text.split_once('e').unwrap();
    let exp: i32 = exp.parse().unwrap();
    let point = if prec == 0 && alt { "." } else { "" };
    format!("{digits}{point}e{}{:02}", if exp < 0 { '-' } else { '+' }, exp.abs())
}

/// `%.<prec>f` of `mag` as C writes it
fn fixed(mag: f64, prec: usize, alt: bool) -> String {
    let point = if prec == 0 && alt { "." } else { "" };
    format!("{mag:.prec$}{point}")
}

/// The decimal exponent of `mag` rounded to `prec` digits behind the first one
fn exponent(mag: f64, prec: usize) -> i64 {
    let text = format!("{mag:.prec$e}");
    text.split_once('e').unwrap().1.parse().unwrap()
}

/// What C makes of the value `x` with the conversion `spec`, under the C locale. The
/// digits are those of the formatter of the Rust standard library, which rounds the exact
/// value of the double to nearest and a tie to even; the rest is written here from the
/// rules of C. `nan` has the sign of its sign bit, as in glibc.
fn c_text(spec: Spec, x: f64) -> String {
    let sign = if x.is_sign_negative() {
        "-"
    } else if spec.plus {
        "+"
    } else if spec.space {
        " "
    } else {
        ""
    };
    let mag = x.abs();
    let mut body = if mag.is_nan() {
        "nan".to_owned()
    } else if mag.is_infinite() {
        "inf".to_owned()
    } else {
        match spec.conv.to_ascii_lowercase() {
            'f' => fixed(mag, spec.prec.unwrap_or(6), spec.alt),
            'e' => exponential(mag, spec.prec.unwrap_or(6), spec.alt),
            _ => {
                // P significant digits: as %e if the exponent is below -4 or not below P,
                // else as %f; without # the zeros at the end go, and the point with them
                let digits = spec.digits();
                let exp = exponent(mag, digits - 1);
                let text = if exp < -4 || exp >= digits as i64 {
                    exponential(mag, digits - 1, spec.alt)
                } else {
                    fixed(mag, (digits as i64 - 1 - exp) as usize, spec.alt)
                };
                if spec.alt || !text.contains('.') {
                    text
                } else if let Some((digits, exp)) = text.split_once('e') {
                    format!("{}e{exp}", digits.trim_end_matches('0').trim_end_matches('.'))
                } else {
                    text.trim_end_matches('0').trim_end_matches('.').to_owned()
                }
            }
        }
    };
    if spec.conv.is_ascii_uppercase() {
        body.make_ascii_uppercase();
    }
    let pad = spec.width.saturating_sub(sign.len() + body.len());
    if spec.left {
        format!("{sign}{body}{}", " ".repeat(pad))
    } else if spec.zero && mag.is_finite() {
        format!("{sign}{}{body}", "0".repeat(pad))
    } else {
        format!("{}{sign}{body}", " ".repeat(pad))
    }
}

/// Whether glibc has another text than C for the conversion: `%#g` or `%#G` of a value
/// below 10^P that the rounding to P significant digits takes up to 10^P. The exponent of
/// the `%e` form is then P, the style is that of `%e`, and glibc writes no digit behind
/// the point (`1.e+06` for 999999.5) where C has P - 1 zeros (`1.00000e+06`).
fn glibc_corner(spec: Spec, x: f64) -> bool {
    if !spec.alt || spec.conv.to_ascii_lowercase() != 'g' || !x.is_finite() {
        return false;
    }
    let digits = spec.digits();
    let text = format!("{:.*e}", digits - 1, x.abs());
    let (mantissa, exp) = text.split_once('e').unwrap();
    digits > 1
        && exp.parse::<i64>().unwrap() == digits as i64
        && mantissa.trim_end_matches('0') == "1."
        && x.abs() < format!("1e{digits}").parse::<f64>().unwrap()
}

/// The text of `snprintf` of the C library of the test process for the format `fmt`, which
/// has one real conversion, with the two integers of `*.*` if `stars`
fn libc_text(buf: &mut [u8], fmt: &CStr, stars: Option<(i32, i32)>, x: f64) -> String {
    let (at, size) = (buf.as_mut_ptr() as *mut c_char, buf.len());
    // SAFETY: the format has one conversion, and what it takes is passed; the text is cut
    // at the size of the block
    let len = unsafe {
        match stars {
            Some((width, prec)) => libc::snprintf(at, size, fmt.as_ptr(), width, prec, x),
            None => libc::snprintf(at, size, fmt.as_ptr(), x),
        }
    };
    assert!(len >= 0 && (len as usize) < size, "snprintf({fmt:?}) of {x:e}: {len}");
    String::from_utf8_lossy(&buf[..len as usize]).into_owned()
}

/// Numbers that are the same in every run (xorshift64*)
pub(crate) struct Rng(pub(crate) u64);

impl Rng {
    pub(crate) fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    pub(crate) fn below(&mut self, limit: u64) -> u64 {
        self.next() % limit
    }

    /// A number from `low` to `high`
    pub(crate) fn within(&mut self, low: i32, high: i32) -> i32 {
        low + self.below((high - low + 1) as u64) as i32
    }

    /// `val` or its opposite
    pub(crate) fn signed(&mut self, val: f64) -> f64 {
        if self.below(2) == 0 {
            val
        } else {
            -val
        }
    }
}

/// A double for a conversion: random bits (a NaN or an infinity among them now and then),
/// a decimal number of 1 to 17 digits with an exponent from -330 to 310, a value as a
/// model prints it, an exact half (an odd number over a power of two), an integer that ends
/// in 5, a power of ten or of two and its neighbours, a subnormal number or one next to
/// the largest, an infinity, a NaN or a zero with either sign
fn value(rng: &mut Rng) -> f64 {
    match rng.below(20) {
        0..=5 => f64::from_bits(rng.next()),
        6..=8 => {
            let digits = 1 + rng.below(17) as u32;
            let text = format!(
                "{}e{}",
                1 + rng.below(10u64.pow(digits) - 1),
                rng.within(-330, 310) - digits as i32
            );
            let val = text.parse().unwrap();
            rng.signed(val)
        }
        9..=11 => {
            let val = format!("{}e{}", 1 + rng.below(9999), rng.within(-18, 12)).parse().unwrap();
            rng.signed(val)
        }
        12..=13 => {
            let val = (2 * rng.below(1 << 20) + 1) as f64 / (1u64 << rng.within(1, 30)) as f64;
            rng.signed(val)
        }
        14 => {
            let val = ((10 * rng.below(1_000_000) + 5) * 10u64.pow(rng.below(5) as u32)) as f64;
            rng.signed(val)
        }
        15..=16 => {
            let power: f64 = if rng.below(2) == 0 {
                format!("1e{}", rng.within(-320, 308)).parse().unwrap()
            } else {
                2f64.powi(rng.within(-1074, 1023))
            };
            // the power, the double below it or the one above it
            let val = f64::from_bits((power.to_bits() + rng.below(3)).saturating_sub(1));
            rng.signed(val)
        }
        17 => {
            let bits = match rng.below(3) {
                0 => rng.below(1 << 52),
                1 => 1 + rng.below(1000),
                _ => f64::MAX.to_bits() - rng.below(1000),
            };
            rng.signed(f64::from_bits(bits))
        }
        _ => {
            let vals = [f64::INFINITY, f64::NAN, 0.0, 1.0, 0.5];
            let val = vals[rng.below(vals.len() as u64) as usize];
            rng.signed(val)
        }
    }
}

/// A value, a field width and a precision for one evaluation. One in sixteen is a value
/// that the rounding to P significant digits takes up to 10^P (10^P - 0.5 and 10^P - 0.25)
/// with P as the precision, where glibc differs from C for `%#g`.
fn point(rng: &mut Rng) -> (f64, i32, i32) {
    if rng.below(16) == 0 {
        let digits = rng.within(1, 15);
        let below = if rng.below(2) == 0 { 0.5 } else { 0.25 };
        let val = rng.signed(10f64.powi(digits) - below);
        return (val, rng.within(-12, 24), digits);
    }
    let width = match rng.below(20) {
        0..=11 => rng.within(0, 30),
        12..=15 => rng.within(-30, -1),
        16..=18 => rng.within(31, 80),
        _ => rng.within(81, 400),
    };
    let prec = match rng.below(100) {
        0..=69 => rng.within(0, 20),
        70..=84 => rng.within(-5, -1),
        85..=94 => rng.within(21, 60),
        95..=98 => rng.within(61, 400),
        _ => rng.within(401, 1100),
    };
    (value(rng), width, prec)
}

/// The points that every run has first: values that the rounding takes up to 10^P, the
/// largest and the smallest double with a long precision, exact halves, zero, an infinity
/// and a NaN with either sign
const FIRST_POINTS: [(f64, i32, i32); 16] = [
    (999999.5, 0, 6),
    (-999999.75, 14, 6),
    (99.5, -9, 2),
    (9.5, 0, 1),
    (999999999999999.5, 0, 15),
    (1.5, 10, 3),
    (2.5, 0, 0),
    (0.125, 8, 2),
    (0.0, 0, 0),
    (-0.0, 6, -1),
    (f64::MAX, 0, 1100),
    (5e-324, 0, 1100),
    (f64::INFINITY, 12, 3),
    (f64::NEG_INFINITY, -12, 0),
    (f64::NAN, 9, 2),
    (-f64::NAN, 0, -1),
];

/// One conversion of the module of [`differential`]
struct Conv {
    /// As the format of the task has it
    text: String,
    /// Whether its width and its precision are `*.*`
    starred: bool,
    spec: Spec,
    /// The format for the C library
    c_fmt: CString,
}

/// The lines of the module of [`differential`], each the conversions of one `$fstrobe`:
/// for each of the six letters the sixteen sets of the flags `-`, `+`, blank and `#` with
/// `*.*`, the same without a width and a precision, and with the flag `0` and the width 25
/// and with `09.2`
fn lines() -> Vec<Vec<Conv>> {
    let flags: Vec<String> = (0..16)
        .map(|set| {
            ['-', '+', ' ', '#']
                .iter()
                .enumerate()
                .filter(|(bit, _)| set >> bit & 1 == 1)
                .map(|(_, flag)| *flag)
                .collect()
        })
        .collect();
    let mut lines = Vec::new();
    for conv in ['e', 'E', 'f', 'F', 'g', 'G'] {
        for tails in [&["*.*"][..], &[""], &["025", "09.2"]] {
            let line = tails
                .iter()
                .flat_map(|tail| flags.iter().map(move |flags| format!("%{flags}{tail}{conv}")))
                .map(|text| Conv {
                    starred: text.contains('*'),
                    spec: Spec::parse(&text),
                    c_fmt: CString::new(text.as_str()).unwrap(),
                    text,
                })
                .collect();
            lines.push(line);
        }
    }
    lines
}

/// The module of [`differential`]: the value is the potential of `p`, the field width and
/// the precision of `*.*` are the potentials of `w` and `q`, and each line is one
/// `$fstrobe` to the descriptor 1 with `|` between two conversions
fn differential_module(lines: &[Vec<Conv>]) -> String {
    let mut stmts = String::new();
    for line in lines {
        let fmt: Vec<&str> = line.iter().map(|conv| conv.text.as_str()).collect();
        let args: String =
            line.iter().map(|conv| if conv.starred { ", wd, pr, x" } else { ", x" }).collect();
        stmts += &format!("        $fstrobe(1, \"{}\"{args});\n", fmt.join("|"));
    }
    format!(
        "module fd_diff(p, w, q);\n    inout p, w, q;\n    electrical p, w, q;\n    real x;\n    \
         integer wd, pr;\n    analog begin\n        x = V(p);\n        wd = V(w);\n        pr = \
         V(q);\n{stmts}        I(p) <+ 1e-3 * V(p);\n    end\nendmodule\n"
    )
}

/// What [`compare_points`] counted
#[derive(Debug, Default, Clone, Copy)]
struct Counted {
    /// Conversions that were compared
    pairs: usize,
    /// Those whose text is not that of [`c_text`]
    differ: usize,
    /// Of these, those where glibc has another text than C ([`glibc_corner`])
    differ_at_corner: usize,
    /// Conversions where the text of glibc is not that of [`c_text`]
    corners: usize,
    /// Of these, those that are no [`glibc_corner`]: the two oracles disagree
    oracles_differ: usize,
}

/// Evaluates the module of [`differential`] in the mode `mode` of `MODES` at `count` points
/// and compares each text with [`c_text`], and [`c_text`] with glibc where there is one and
/// `with_libc` (the process has the C locale)
fn compare_points(
    lines: &[Vec<Conv>],
    mode: usize,
    count: usize,
    seed: u64,
    with_libc: bool,
    counted: &mut Counted,
    wrong: &mut Vec<String>,
) -> Result<()> {
    let flag = MODES[mode].0;
    let (libs, _) = load("fmt_differential", &differential_module(lines), mode)?;
    let mut dev = Device::new(find(libs, "fd_diff")?, "xs", &no_params)?;
    let mut rng = Rng(seed);
    let mut buf = vec![0u8; 4096];
    for at in 0..count {
        let (x, width, prec) = match FIRST_POINTS.get(at) {
            Some(first) => *first,
            None => point(&mut rng),
        };
        dev.sim.set_voltage("w", f64::from(width));
        dev.sim.set_voltage("q", f64::from(prec));
        record_calls();
        dev.eval("xs", PLAIN, x);
        let texts: Vec<String> = take_calls()
            .into_iter()
            .map(|call| match call {
                SimCall::Write { descriptor: 1, text, .. } => text,
                other => format!("{other:?}"),
            })
            .collect();
        let at_point = format!("fd_diff{flag}, {x:e} ({:#018x}), * = {width}, {prec}", x.to_bits());
        if texts.len() != lines.len() {
            wrong.push(format!("{at_point}: {} texts for {} tasks", texts.len(), lines.len()));
            continue;
        }
        for (line, text) in lines.iter().zip(&texts) {
            let found: Vec<&str> = text.strip_suffix('\n').unwrap_or(text).split('|').collect();
            if found.len() != line.len() {
                wrong.push(format!("{at_point}: {text:?} for {} conversions", line.len()));
                continue;
            }
            for (conv, found) in line.iter().zip(found) {
                let spec = if conv.starred { conv.spec.starred(width, prec) } else { conv.spec };
                let hand = c_text(spec, x);
                let corner = glibc_corner(spec, x);
                counted.pairs += 1;
                if found != hand {
                    counted.differ += 1;
                    counted.differ_at_corner += usize::from(corner);
                    if wrong.len() < 60 {
                        wrong.push(format!(
                            "{at_point}, {}{}:\n   found {found:?}\n by hand {hand:?}",
                            conv.text,
                            if corner { " (where glibc is not C)" } else { "" }
                        ));
                    }
                }
                if GLIBC && with_libc {
                    let stars = conv.starred.then_some((width, prec));
                    let libc = libc_text(&mut buf, &conv.c_fmt, stars, x);
                    if libc != hand {
                        counted.corners += 1;
                        if !corner {
                            counted.oracles_differ += 1;
                            wrong.push(format!(
                                "{at_point}, {}: the oracles differ:\n   glibc {libc:?}\n by hand \
                                 {hand:?}",
                                conv.text
                            ));
                        }
                    }
                }
            }
        }
    }
    Ok(())
}

/// Says what [`compare_points`] counted, and fails if a text differs
fn conclude(test: &str, counted: Counted, wrong: &[String], start: Instant) {
    let Counted { pairs, differ, differ_at_corner, corners, oracles_differ } = counted;
    let oracle = if GLIBC {
        format!(
            "the digits of Rust and the snprintf of glibc ({corners} texts of glibc are not C's: \
             %#g of a value that is rounded up to 10^P; {oracles_differ} other differences of \
             the two)"
        )
    } else {
        "the digits of Rust (no glibc here)".to_owned()
    };
    eprintln!(
        "{test}: {pairs} pairs of a conversion and a value, {differ} texts differ from C's \
         ({differ_at_corner} of them where glibc is not C, {} elsewhere), oracle: {oracle}, {:.1} s",
        differ - differ_at_corner,
        start.elapsed().as_secs_f64()
    );
    report(wrong, pairs);
}

/// Every real conversion with every set of flags, with a width and a precision that an
/// argument gives (`*.*`: also negative ones, a precision up to 1100, a width up to 400),
/// without them, and with numbers and the flag `0`: 384 conversions in 18 file tasks of 16
/// and 32 conversions, evaluated at 525 points (201600 pairs of a conversion and a value)
/// in the four modes. The texts are those of [`c_text`]; where the test runs on glibc,
/// [`c_text`] is compared with its `snprintf` as well, which differs for `%#g` of a value
/// that the rounding takes up to 10^P and nowhere else. The test process has the C locale
/// for these, and then a locale with a decimal comma for 80 more points (30720 pairs),
/// whose texts are those of [`c_text`] as well.
pub fn differential() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    let start = Instant::now();
    assert_eq!(c_library(), ("1.5".to_owned(), 1.5), "the locale of the test process");
    let lines = lines();
    assert_eq!(lines.iter().map(Vec::len).sum::<usize>(), 384);
    let (mut counted, mut wrong) = (Counted::default(), Vec::new());
    for (mode, points) in [330, 65, 65, 65].into_iter().enumerate() {
        let seed = 0xf0e1_d2c3 + mode as u64;
        compare_points(&lines, mode, points, seed, true, &mut counted, &mut wrong)?;
    }
    // the same texts where the process has another decimal point; the C library is not
    // asked there
    let in_c = counted;
    match comma_locale("fmt_differential") {
        Ok((name, _back)) => {
            for mode in [0, 3] {
                let seed = 0xc0_44a + mode as u64;
                compare_points(&lines, mode, COMMA_POINTS, seed, false, &mut counted, &mut wrong)?;
            }
            eprintln!(
                "fmt_differential: under the C locale {} pairs, {} differ; under the locale \
                 {name} {} pairs, {} differ",
                in_c.pairs,
                in_c.differ,
                counted.pairs - in_c.pairs,
                counted.differ - in_c.differ
            );
        }
        Err(why) => eprintln!(
            "fmt_differential: SKIPPED under a locale with a decimal comma: this machine has \
             none (looked for {}), and a private one could not be made: {why}",
            COMMA_LOCALES.join(", ")
        ),
    }
    conclude("fmt_differential", counted, &wrong, start);
    Ok(())
}

/// The points of [`differential`] in each of two modes under a locale with a decimal comma
const COMMA_POINTS: usize = 40;

/// [`differential`] at 26042 other points (10000128 pairs), with `RUN_SLOW_TESTS`
pub fn differential_slow() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) || stdx::skip_slow_tests() {
        return Ok(());
    }

    let start = Instant::now();
    assert_eq!(c_library(), ("1.5".to_owned(), 1.5), "the locale of the test process");
    let lines = lines();
    let (mut counted, mut wrong) = (Counted::default(), Vec::new());
    compare_points(&lines, 0, SLOW_POINTS, 0x5eed_0f_d1ff, true, &mut counted, &mut wrong)?;
    conclude("fmt_differential_slow", counted, &wrong, start);
    Ok(())
}

/// The points of [`differential_slow`]
const SLOW_POINTS: usize = 26042;

/// The digits of the double nearest to 1e308 (309 of them), by exact integer arithmetic
const DIGITS_1E308: &str = "\
    1000000000000000010979063629440455417404923096773118463368106829031575854049114915371633\
    2897849468889906124966972117251561159028374314008832830700919814604603127166450293302718\
    5697489699588559043338384466165001178426897626212945177628091195786707458122783970171784\
    415105291802893207873272974885715430223118336\
";

/// The digits of the largest double (309 of them)
const DIGITS_MAX: &str = "\
    1797693134862315708145274237317043567980705675258449965989174768031572607800285387605895\
    5863276687817154045895351438246423432132688946418276846754670353751698604991057655128207\
    6245490090389328944075868508455133942304583236903222948165808559332123348274797826204144\
    723168738177180919299881250404026184124858368\
";

/// The digits of 5^1074 (751 of them): the smallest subnormal number is 5^1074 / 10^1074
const DIGITS_5_POW_1074: &str = "\
    4940656458412465441765687928682213723650598026143247644255856825006755072702087518652998\
    3636163599237979656469544571773092665671035593979639877479601078187812630071319031140452\
    7845817167848982103688718636056998730723050006387409153564984387312473397273169615140031\
    7153853980741262385655911710266585566867681870395603106249319452715914924553293054565444\
    0112748012970999954193198940908041656332452475714786901472678015935523861155013480352649\
    3472019379026810710749170333222684475333572083243193609238289345836806010601150616980975\
    3078342277318329247904982524730776375927247874656084778203734469699533647017972677717585\
    1256605511991315048911014510378627381672509558373897335989936648099411642057026370902792\
    42767544565229087538682506419718265533447265625\
";

/// A case of [`edges`]: the format, the arguments in front of the value (the integers of
/// `*`), the value, and the text by hand
type Edge = (&'static str, &'static str, f64, String);

/// A NaN with the sign bit, and NaNs with another payload
const NEG_NAN: f64 = f64::from_bits(0xfff8_0000_0000_0000);
const SIGNALLING_NAN: f64 = f64::from_bits(0x7ff0_0000_0000_0001);
const NEG_SIGNALLING_NAN: f64 = f64::from_bits(0xfff0_0000_0000_0001);

/// The cases of [`edges`]
fn edge_cases() -> Vec<Edge> {
    let tiny = f64::from_bits(1);
    // the smallest subnormal number is 0.000...0<5^1074>, with 1074 digits behind the point
    let tiny_digits = format!("{}{DIGITS_5_POW_1074}", "0".repeat(1074 - DIGITS_5_POW_1074.len()));
    // 0.1 is this number exactly
    let tenth = "1000000000000000055511151231257827021181583404541015625";
    let s = str::to_owned;
    vec![
        // the largest numbers: every digit in front of the point
        ("%f", "", 1e308, format!("{DIGITS_1E308}.000000")),
        ("%.0f", "", 1e308, s(DIGITS_1E308)),
        ("%f", "", -f64::MAX, format!("-{DIGITS_MAX}.000000")),
        ("%e", "", f64::MAX, s("1.797693e+308")),
        ("%.20e", "", f64::MAX, s("1.79769313486231570815e+308")),
        ("%g", "", f64::MAX, s("1.79769e+308")),
        ("%.0f", "", 1e23, s("99999999999999991611392")),
        ("%.0f", "", 1e22, s("10000000000000000000000")),
        // the smallest number: 1074 digits behind the point, and a tie at 1073
        ("%.1074f", "", tiny, format!("0.{tiny_digits}")),
        ("%.1073f", "", tiny, format!("0.{}", &tiny_digits[..1073])),
        ("%.4095f", "", tiny, format!("0.{tiny_digits}{}", "0".repeat(4095 - 1074))),
        (
            "%.4095e",
            "",
            tiny,
            format!(
                "4.{}{}e-324",
                &DIGITS_5_POW_1074[1..],
                "0".repeat(4095 - (DIGITS_5_POW_1074.len() - 1))
            ),
        ),
        ("%f", "", tiny, s("0.000000")),
        ("%e", "", tiny, s("4.940656e-324")),
        ("%g", "", -tiny, s("-4.94066e-324")),
        ("%.0e", "", tiny, s("5e-324")),
        ("%.4095f", "", 0.1, format!("0.{tenth}{}", "0".repeat(4095 - tenth.len()))),
        // the precision 0, and # with it
        ("%.0f", "", 0.5, s("0")),
        ("%.0f", "", 1.5, s("2")),
        ("%.0f", "", 2.5, s("2")),
        ("%.0f", "", 3.5, s("4")),
        ("%.0f", "", -0.5, s("-0")),
        ("%#.0f", "", 0.5, s("0.")),
        ("%#.0f", "", 2.5, s("2.")),
        ("%.0e", "", 2.5, s("2e+00")),
        ("%.0e", "", 3.5, s("4e+00")),
        ("%#.0e", "", 2.5, s("2.e+00")),
        ("%.0e", "", 0.5, s("5e-01")),
        ("%.0g", "", 0.5, s("0.5")),
        ("%.0g", "", 2.5, s("2")),
        ("%.1g", "", 25.0, s("2e+01")),
        ("%.1g", "", 35.0, s("4e+01")),
        ("%#.0g", "", 2.5, s("2.")),
        // exact halves go to the even digit
        ("%.2f", "", 0.125, s("0.12")),
        ("%.2f", "", 0.375, s("0.38")),
        ("%.2f", "", 0.625, s("0.62")),
        ("%.2f", "", 0.875, s("0.88")),
        ("%.15f", "", 1.0000152587890625, s("1.000015258789062")),
        ("%.16f", "", 1.0000152587890625, s("1.0000152587890625")),
        ("%.0f", "", 4503599627370496.5, s("4503599627370496")),
        ("%.0f", "", 4503599627370497.5, s("4503599627370498")),
        ("%.1e", "", 1.25, s("1.2e+00")),
        ("%.1e", "", 1.75, s("1.8e+00")),
        ("%.2g", "", 12.5, s("12")),
        ("%.2g", "", 13.5, s("14")),
        ("%.3g", "", 0.00012345, s("0.000123")),
        ("%.3g", "", 0.000012345, s("1.23e-05")),
        ("%g", "", 123456.0, s("123456")),
        ("%g", "", 1234567.0, s("1.23457e+06")),
        ("%g", "", 100000.0, s("100000")),
        ("%g", "", 1000000.0, s("1e+06")),
        // a number that is not exactly what it looks like
        ("%.2f", "", 1.005, s("1.00")),
        ("%.20f", "", 0.1, s("0.10000000000000000555")),
        ("%.17g", "", 0.1, s("0.10000000000000001")),
        ("%.16e", "", 0.3, s("2.9999999999999999e-01")),
        // inf: never filled with zeros, no precision
        ("%f", "", f64::INFINITY, s("inf")),
        ("%F", "", f64::INFINITY, s("INF")),
        ("%e", "", f64::INFINITY, s("inf")),
        ("%G", "", f64::INFINITY, s("INF")),
        ("%+f", "", f64::INFINITY, s("+inf")),
        ("% f", "", f64::INFINITY, s(" inf")),
        ("%010f", "", f64::INFINITY, s("       inf")),
        ("%-10f|", "", f64::INFINITY, s("inf       |")),
        ("%.3f", "", f64::INFINITY, s("inf")),
        ("%f", "", f64::NEG_INFINITY, s("-inf")),
        ("%010.2e", "", f64::NEG_INFINITY, s("      -inf")),
        ("%#g", "", f64::NEG_INFINITY, s("-inf")),
        ("%E", "", f64::NEG_INFINITY, s("-INF")),
        // nan, with the sign of its sign bit
        ("%f", "", f64::NAN, s("nan")),
        ("%F", "", f64::NAN, s("NAN")),
        ("%+g", "", f64::NAN, s("+nan")),
        ("% e", "", f64::NAN, s(" nan")),
        ("%08e", "", f64::NAN, s("     nan")),
        ("%f", "", NEG_NAN, s("-nan")),
        ("%e", "", NEG_NAN, s("-nan")),
        ("%g", "", NEG_NAN, s("-nan")),
        ("%G", "", NEG_NAN, s("-NAN")),
        ("%F", "", NEG_NAN, s("-NAN")),
        ("%+.2e", "", NEG_NAN, s("-nan")),
        ("%8g", "", NEG_NAN, s("    -nan")),
        ("%-8g|", "", NEG_NAN, s("-nan    |")),
        ("%08.3f", "", NEG_NAN, s("    -nan")),
        ("%g", "", SIGNALLING_NAN, s("nan")),
        ("%g", "", NEG_SIGNALLING_NAN, s("-nan")),
        // zero with its sign
        ("%f", "", -0.0, s("-0.000000")),
        ("%e", "", -0.0, s("-0.000000e+00")),
        ("%g", "", -0.0, s("-0")),
        ("%.0f", "", -0.0, s("-0")),
        ("%+g", "", -0.0, s("-0")),
        ("%05g", "", -0.0, s("-0000")),
        ("%g", "", 0.0, s("0")),
        ("%#g", "", 0.0, s("0.00000")),
        ("%e", "", 0.0, s("0.000000e+00")),
        ("% .0f", "", 0.0, s(" 0")),
        ("%+.3E", "", 0.0, s("+0.000E+00")),
        // flags, a width and a precision as numbers
        ("%+08.3f|", "", 1.5, s("+001.500|")),
        ("%-12.4e|", "", 1.5, s("1.5000e+00  |")),
        ("%#g", "", 1.5, s("1.50000")),
        ("% g", "", 1.5, s(" 1.5")),
        ("%+ g", "", 1.5, s("+1.5")),
        ("%-08.2f|", "", -1.5, s("-1.50   |")),
        ("%012.3e", "", -1.5, s("-001.500e+00")),
        ("%G", "", 1.5e-10, s("1.5E-10")),
        ("%E", "", 1.5e100, s("1.500000E+100")),
        ("%e", "", 1.5e-100, s("1.500000e-100")),
        ("%4095g", "", 1.5, format!("{}1.5", " ".repeat(4092))),
        ("%-4095g|", "", 1.5, format!("1.5{}|", " ".repeat(4092))),
        ("%04095.0f", "", -1.5, format!("-{}2", "0".repeat(4093))),
        ("%100.3f", "", 1.5, format!("{}1.500", " ".repeat(95))),
        // * as the width and the precision: a negative width is the flag -, a negative
        // precision is none, and neither has a limit
        ("%*.*f|", "-12, -3, ", 1.5, s("1.500000    |")),
        ("%*.*e|", "0 - 9, 2, ", 1.5, s("1.50e+00 |")),
        ("%*.*f", "12, 3, ", 1.5, s("       1.500")),
        ("%*.*g", "0, 0, ", 1.5, s("2")),
        ("%*.*g", "8, 3, ", 1.5, s("     1.5")),
        ("%-*.*e|", "14, 1, ", -1.5, s("-1.5e+00      |")),
        ("%*.*f", "20000, 5000, ", 1.5, format!("{}1.5{}", " ".repeat(14998), "0".repeat(4999))),
        ("%.*f", "100000, ", 0.1, format!("0.{tenth}{}", "0".repeat(100000 - tenth.len()))),
        ("%*f", "100000, ", 2.5, format!("{}2.500000", " ".repeat(99992))),
        // %#g of a value that the rounding takes up to 10^P keeps its zeros, as the value
        // 10^P has them (glibc writes 1.e+06 for the first)
        ("%#g", "", 999999.5, s("1.00000e+06")),
        ("%#g", "", 1000000.0, s("1.00000e+06")),
        ("%#G", "", -999999.5, s("-1.00000E+06")),
        ("%#.3g", "", 999.5, s("1.00e+03")),
        ("%#.5g", "", 99999.75, s("1.0000e+05")),
        ("%#12.2g|", "", 99.5, s("     1.0e+02|")),
        ("%#.1g", "", 9.5, s("1.e+01")),
        ("%g", "", 999999.5, s("1e+06")),
        ("%#g", "", 999999.4, s("999999.")),
        ("%#g", "", 0.99999995, s("1.00000")),
        ("%#g", "", 0.000099999995, s("0.000100000")),
        ("%#g", "", 0.0000099999995, s("1.00000e-05")),
    ]
}

/// The formats of [`edge_cases`] with their arguments in front of the value, each once
fn edge_formats(cases: &[Edge]) -> Vec<(&'static str, &'static str)> {
    let mut formats: Vec<(&str, &str)> = Vec::new();
    for &(fmt, stars, ..) in cases {
        if !formats.contains(&(fmt, stars)) {
            formats.push((fmt, stars));
        }
    }
    formats
}

/// The rounding modes of C's `fenv.h` other than to nearest, with the numbers that glibc
/// has for them on x86-64; none elsewhere
#[cfg(all(target_os = "linux", target_env = "gnu", target_arch = "x86_64"))]
const ROUNDINGS: &[(&str, i32)] = &[("downward", 0x400), ("upward", 0x800), ("toward zero", 0xc00)];
#[cfg(not(all(target_os = "linux", target_env = "gnu", target_arch = "x86_64")))]
const ROUNDINGS: &[(&str, i32)] = &[];

#[cfg(all(target_os = "linux", target_env = "gnu", target_arch = "x86_64"))]
extern "C" {
    fn fegetround() -> i32;
    fn fesetround(round: i32) -> i32;
}

/// The rounding mode of the thread, put back when the value is dropped
struct Rounding(i32);

impl Rounding {
    /// Gives the thread the rounding mode `round` of [`ROUNDINGS`]
    fn set(round: i32) -> Rounding {
        Rounding(Self::swap(round))
    }

    /// Sets the mode `round` and returns the one that the thread had
    #[cfg(all(target_os = "linux", target_env = "gnu", target_arch = "x86_64"))]
    fn swap(round: i32) -> i32 {
        // SAFETY: the two functions of the C library read and write the control words of
        // the thread
        unsafe {
            let before = fegetround();
            assert_eq!(fesetround(round), 0, "fesetround({round:#x})");
            before
        }
    }

    #[cfg(not(all(target_os = "linux", target_env = "gnu", target_arch = "x86_64")))]
    fn swap(round: i32) -> i32 {
        round
    }
}

impl Drop for Rounding {
    fn drop(&mut self) {
        Self::swap(self.0);
    }
}

/// Compares the cases `cases` in a module `name` that has a `$swrite` for each of their
/// formats: with the value as the potential (the text is made in the evaluation) and, for
/// a value that a parameter can have, as a parameter (it is made in the set-up of the
/// instance). With `directed` the evaluation is repeated while the thread has each of the
/// rounding modes of [`ROUNDINGS`]: the texts are the same, rounded to nearest. Returns the
/// number of comparisons.
fn check_edges(
    name: &str,
    cases: &[Edge],
    directed: bool,
    wrong: &mut Vec<String>,
) -> Result<usize> {
    let formats = edge_formats(cases);
    let mut items = String::from("    parameter real q = 1.5;\n    real x;\n");
    let mut stmts = String::new();
    for (at, (fmt, stars)) in formats.iter().enumerate() {
        items += &format!(
            "    (* desc = \"t\" *) string e{at};\n    (* desc = \"t\" *) string s{at};\n"
        );
        stmts += &format!(
            "        $swrite(e{at}, \"{fmt}\", {stars}x);\n        $swrite(s{at}, \"{fmt}\", \
             {stars}q);\n"
        );
    }
    items += &format!(
        "    analog begin\n        x = V(p, n);\n{stmts}        I(p, n) <+ 1e-3 * V(p, n);\n    \
         end\n"
    );
    let text = module(name, &items);
    // the cases of each value
    let mut by_value: BTreeMap<u64, Vec<(usize, &str)>> = BTreeMap::new();
    for (fmt, stars, val, hand) in cases {
        let at = formats.iter().position(|format| format == &(*fmt, *stars)).unwrap();
        by_value.entry(val.to_bits()).or_default().push((at, hand));
    }
    let mut count = 0;
    for (mode, (flag, ..)) in MODES.into_iter().enumerate() {
        let (libs, _) = load(&format!("fmt_edges_{name}"), &text, mode)?;
        let desc = find(libs, name)?;
        let mut dev = Device::new(desc, "xs", &no_params)?;
        for (bits, hands) in &by_value {
            let val = f64::from_bits(*bits);
            let what = format!("{name}{flag}, {val:e} ({bits:#018x})");
            // in the evaluation
            let ret = dev.eval("xs", PLAIN, val);
            same(&format!("{what}: returned"), &ret, &NONE, wrong);
            for (at, hand) in hands {
                let (fmt, stars) = formats[*at];
                let what = format!("{what}: $swrite(e{at}, \"{fmt}\", {stars}x)");
                same_long(&what, dev.text(&format!("e{at}")), hand, wrong);
                count += 1;
            }
            // The thread rounds another way. Not with 0: the potential, 0 - 0, is -0 where
            // the mode is downward.
            for &(rounding, round) in ROUNDINGS.iter().filter(|_| directed && val != 0.0) {
                let back = Rounding::set(round);
                let ret = dev.eval("xs", PLAIN, val);
                drop(back);
                let what = format!("{what}, rounding {rounding}");
                same(&format!("{what}: returned"), &ret, &NONE, wrong);
                for (at, hand) in hands {
                    let (fmt, stars) = formats[*at];
                    let what = format!("{what}: $swrite(e{at}, \"{fmt}\", {stars}x)");
                    same_long(&what, dev.text(&format!("e{at}")), hand, wrong);
                    count += 1;
                }
            }
            // in the set-up: a parameter is a number
            if !val.is_finite() {
                continue;
            }
            let params = |model: &OsdiModel| model.set_real_param(desc.param_id("q"), val);
            let mut other = Device::new(desc, "xs", &params)?;
            other.eval("xs", PLAIN, 0.25);
            for (at, hand) in hands {
                let (fmt, stars) = formats[*at];
                let what = format!("{what}: $swrite(s{at}, \"{fmt}\", {stars}q)");
                same_long(&what, other.text(&format!("s{at}")), hand, wrong);
                count += 1;
            }
        }
    }
    Ok(count)
}

/// The edges of the real conversions, each text written by hand: the largest double with
/// its 309 digits and the smallest with its 1074 digits behind the point; the precisions 0
/// and 4095; exact halves, which go to the even digit; `inf`; `nan` and `-nan`; -0; `*` as
/// the width and the precision, negative ones, 20000 and 100000 (a text of 100002
/// characters, where another has one); and `%#g` of a value that the rounding takes up to
/// 10^P. `$swrite` in the evaluation (the value is the potential) and, for the values that
/// a parameter can have, in the set-up of the instance (the value is the parameter). The
/// texts of more than 1000 characters have a module of their own, which is evaluated at
/// their values alone: a library keeps every text that it made. The short ones are made
/// once more while the thread rounds downward, upward and toward zero (glibc on x86-64):
/// the text is rounded to nearest, and a tie to the even digit, in every mode, where the
/// `snprintf` of glibc follows the mode.
pub fn edges() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    let (long, short): (Vec<Edge>, Vec<Edge>) =
        edge_cases().into_iter().partition(|case| case.3.len() > 1000);
    let mut wrong = Vec::new();
    let count = check_edges("fe_edges", &short, true, &mut wrong)?
        + check_edges("fe_long", &long, false, &mut wrong)?;
    let directed = wrong.iter().filter(|wrong| wrong.contains(", rounding ")).count();
    eprintln!(
        "fmt_edges: {} cases ({} of them longer than 1000 characters), {count} texts compared, \
         {} differ where the thread rounds to nearest and {directed} where it rounds another \
         way ({} modes)",
        short.len() + long.len(),
        long.len(),
        wrong.len() - directed,
        ROUNDINGS.len()
    );
    report(&wrong, count);
    Ok(())
}

/// Eight threads, each with an instance of its own, make texts of real values at the same
/// time while the process has a locale with a decimal comma: every text has its point.
pub fn threads() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    const THREADS: usize = 8;
    const EVALS: usize = 3000;
    let text = module(
        "ft_threads",
        "    (* desc = \"t\" *) string a;\n    (* desc = \"t\" *) string b;\n    analog begin\n        \
         $swrite(a, \"%g|%.3f|%10.2e|%r\", V(p, n), V(p, n), V(p, n), V(p, n));\n        \
         $sformat(b, \"%d %.1f\", 7, 0.5 * V(p, n));\n        I(p, n) <+ V(p, n);\n    end\n",
    );
    let mut loaded = Vec::new();
    for (mode, (flag, ..)) in MODES.into_iter().enumerate() {
        loaded.push((flag, Shared(find(load("fmt_threads", &text, mode)?.0, "ft_threads")?)));
    }
    let (name, _back) = match comma_locale("fmt_threads") {
        Ok(found) => found,
        Err(why) => {
            eprintln!(
                "fmt_threads: SKIPPED, this machine has no locale with a decimal comma (looked \
                 for {}), and a private one could not be made: {why}",
                COMMA_LOCALES.join(", ")
            );
            return Ok(());
        }
    };
    let (seen, read) = c_library();
    eprintln!("fmt_threads: under the locale {name} the C library shows 1.5 as {seen} and reads \"1.5\" as {read}");
    assert_eq!((seen.as_str(), read), ("1,5", 1.0), "the locale {name} of the process");
    for (flag, shared) in &loaded {
        // the first text of each thread that is not as expected
        let wrong: Vec<Option<String>> = thread::scope(|scope| {
            let running: Vec<_> = (0..THREADS)
                .map(|id| {
                    scope.spawn(move || {
                        let Ok(mut dev) = Device::new(shared.desc(), "xt", &no_params) else {
                            return Some(format!("thread {id}: the set-up fails"));
                        };
                        for step in 0..EVALS {
                            // 1 to 13.25 V in quarters: %r has no scale factor there
                            let n = (step * 7 + id) % 50 + 4;
                            let v = 0.25 * n as f64;
                            dev.eval("xt", PLAIN, v);
                            let found = (dev.text("a").to_owned(), dev.text("b").to_owned());
                            let hand = (
                                format!("{v}|{v:.3}|{:>10}|{v:.6} ", exponential(v, 2, false)),
                                format!("7 {:.1}", 0.5 * v),
                            );
                            if found != hand {
                                return Some(format!(
                                    "thread {id}, step {step}, {v} V:\n   found {found:?}\n by \
                                     hand {hand:?}"
                                ));
                            }
                        }
                        None
                    })
                })
                .collect();
            running.into_iter().map(|running| running.join().unwrap()).collect()
        });
        let wrong: Vec<String> = wrong.into_iter().flatten().collect();
        assert!(wrong.is_empty(), "ft_threads{flag}, {name}:\n{}", wrong.join("\n"));
    }
    Ok(())
}

/// Whether the file has the bytes `text`
fn has(lib_file: &Utf8PathBuf, text: &[u8]) -> Result<bool> {
    let bytes = std::fs::read(lib_file)?;
    Ok(bytes.windows(text.len()).any(|window| window == text))
}

/// Only a format that has a real value is made by the library's function. The library of a
/// module whose texts have integers and strings alone has no such function and refers to
/// `snprintf`, as before; the library of the same module with a real in its texts has the
/// function, and does not refer to `snprintf` (default optimization, with `-s` and
/// without; the names are those of the symbol table of a library on Linux). With `-O 0`
/// both are loaded and evaluated as well: no symbol is missing.
pub fn unread() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    let items = |strobe: &str, swrite: &str| {
        format!(
            "    integer k;\n    (* desc = \"t\" *) string s;\n    analog begin\n        k = V(p, n) \
             > 0.5 ? 7 : 3;\n        $strobe({strobe});\n        $swrite(s, {swrite});\n        \
             I(p, n) <+ V(p, n);\n    end\n"
        )
    };
    let integers =
        module("fu_integers", &items("\"k=%d %s|%5d|%h\", k, \"str\", k, 255", "\"%d\", k"));
    let reals = module(
        "fu_reals",
        &items("\"k=%d %s|%.1f|%h\", k, \"str\", 1.5 * k, 255", "\"%d %g\", k, 0.5 * k"),
    );
    for (mode, (flag, _, unoptimized)) in MODES.into_iter().enumerate() {
        for (case, name, text, hand) in [
            ("fmt_unread_integers", "fu_integers", &integers, ("k=3 str|    3|ff\n", "3")),
            ("fmt_unread_reals", "fu_reals", &reals, ("k=3 str|4.5|ff\n", "3 1.5")),
        ] {
            let (libs, lib_file) = load(case, text, mode)?;
            let mut dev = Device::new(find(libs, name)?, "xs", &no_params)?;
            record_calls();
            assert_eq!(dev.eval("xs", PLAIN, 0.25), NONE, "{name}{flag}");
            let logged: Vec<String> = take_calls()
                .into_iter()
                .map(|call| match call {
                    SimCall::Log { text, .. } => text,
                    other => format!("{other:?}"),
                })
                .collect();
            assert_eq!((logged, dev.text("s")), (vec![hand.0.to_owned()], hand.1), "{name}{flag}");
            if unoptimized || !cfg!(target_os = "linux") {
                continue;
            }
            // the function of the library, the function of the C library
            let found = [has(&lib_file, b"\0fmt_text\0")?, has(&lib_file, b"\0snprintf\0")?];
            let real = name == "fu_reals";
            assert_eq!(found, [real, !real], "{name}{flag}: fmt_text, snprintf");
        }
    }
    Ok(())
}
