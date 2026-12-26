//! `$sscanf`: values read from a string by a format (Verilog-AMS 2023, 9.5.4.2, "Reading
//! formatted data").
//!
//! `code = $sscanf(str, "format", destinations)` reads `str` by the format, which is a string
//! literal, and gives each destination the value of its conversion. The value of the call
//! is the number of conversions that assigned, or -1 where the string ended before the first
//! conversion. A destination whose conversion did not assign keeps its value.
//!
//! The call is a value: one that follows from the parameters is made where the instance is
//! set up, one that reads a potential in the evaluation. A number is read by the library
//! itself, to the nearest double, whatever the locale of the process is. A text that `%s`
//! gives is the library's, as that of `$swrite`.
//!
//! Each module is compiled without `-s`, with it, and with `-O 0` in both (`MODES` of the
//! tests of `$swrite`, whose harness these tests use). The values are written by hand, but
//! for [`numbers`], which compares with the parser of the Rust standard library. What is
//! refused is in the UI tests `sscanf_args.va`, `sscanf_format.va` and `sscanf_places.va`.

use std::collections::BTreeMap;
use std::ffi::{c_char, CStr, CString, OsString};
use std::path::PathBuf;
use std::process::Command;
use std::thread;
use std::time::Instant;

use camino::Utf8PathBuf;
use mini_harness::Result;

use crate::file_tasks::{find, module, report, same};
use crate::load::{record_log, take_log, EvalFlags, OsdiModel};
use crate::swrite::{load, no_params, same_long, Device, Shared, MODES, NONE, PLAIN};

/// The declaration of the output variable `name` of the type `ty`
fn output(ty: &str, name: &str) -> String {
    format!("    (* desc = \"t\" *) {ty} {name};\n")
}

/// The declarations of the output variables `names` of the type `ty`
fn outputs(ty: &str, names: &[&str]) -> String {
    names.iter().map(|name| output(ty, name)).collect()
}

/// A case of [`TABLE`]: its number, the string that is read and the format as the source has
/// them between the quotes, the destinations (`i` an integer, `r` a real, `s` a string), the
/// value of the call, and the destinations behind the call, separated by `;`: `=` is one that
/// kept its value, `<path>` the text of `%m`.
type Case = (u32, &'static str, &'static str, &'static str, i32, &'static str);

/// The cases of the design study (`TABLE.md`, 1 to 119; a real conversion whose text has an
/// exponent letter without a digit is a matching failure: 49, 50, 51, 110), and from 201 the
/// cases that were added here. Before each call an integer is 77, a real 7.5, a string "old".
const TABLE: &[Case] = &[
    // the end of the input, text of the format, white space
    (1, "", "%d", "i", -1, "="),
    (2, "", "", "", 0, ""),
    (3, "", "abc", "", -1, ""),
    (4, "", " ", "", 0, ""),
    (5, "   ", "%d", "i", -1, "="),
    (6, r" \t\n", " ", "", 0, ""),
    (7, "", "%s", "s", -1, "="),
    (8, "", "%%", "", -1, ""),
    (9, "", "%*d", "", -1, ""),
    (10, "x12", "y%d", "i", 0, "="),
    (11, "ab 12", "ac %d", "i", 0, "="),
    (12, "12 ab", "%d ac", "i", 1, "12"),
    (13, "ab", "abc", "", -1, ""),
    (14, "a b", "a b", "", 0, ""),
    (15, "ab", "a b", "", 0, ""),
    (16, "12,34", "%d,%d", "ii", 2, "12;34"),
    (17, "12 ,34", "%d,%d", "ii", 1, "12;="),
    (18, "12 , 34", "%d , %d", "ii", 2, "12;34"),
    (19, "12abc", "%dabc%d", "ii", 1, "12;="),
    // %d
    (20, "42", "%d", "i", 1, "42"),
    (21, "-42", "%d", "i", 1, "-42"),
    (22, "+42", "%d", "i", 1, "42"),
    (23, "007", "%d", "i", 1, "7"),
    (24, "1_000", "%d", "i", 1, "1000"),
    (25, "_12", "%d", "i", 0, "="),
    (26, "-_1", "%d", "i", 0, "="),
    (27, "12_", "%d%s", "is", 1, "12;="),
    (28, "-", "%d", "i", 0, "="),
    (29, "- 5", "%d", "i", 0, "="),
    (30, "2147483647", "%d", "i", 1, "2147483647"),
    (31, "2147483648", "%d", "i", 1, "-2147483648"),
    (32, "4294967297", "%d", "i", 1, "1"),
    (33, "-2147483648", "%d", "i", 1, "-2147483648"),
    (34, "-2147483649", "%d", "i", 1, "2147483647"),
    (35, "99999999999999999999", "%d", "i", 1, "1661992959"),
    (36, "12abc", "%d", "i", 1, "12"),
    (37, "12abc", "%d%s", "is", 2, "12;abc"),
    (38, "0x10", "%d", "i", 1, "0"),
    (39, "12 34", "%d%d", "ii", 2, "12;34"),
    (40, "1234", "%d %d", "ii", 1, "1234;="),
    (41, "12", r"%d\n", "i", 1, "12"),
    (42, "12", "%d", "ii", 1, "12;="),
    // %f, %e, %g
    (43, "1.", "%g", "r", 1, "1.0"),
    (44, ".5", "%g", "r", 1, "0.5"),
    (45, "+.5e-1", "%g", "r", 1, "0.05"),
    (46, "1e5", "%g", "r", 1, "100000.0"),
    (47, "1.5E3", "%e", "r", 1, "1500.0"),
    (48, "0.1", "%f", "r", 1, "0.1"),
    (49, "1e", "%g", "r", 0, "="),
    (50, "1e+", "%g", "r", 0, "="),
    (51, "1.5e", "%g%s", "rs", 0, "=;="),
    (52, "-.", "%g", "r", 0, "="),
    (53, ".", "%g", "r", 0, "="),
    (54, "inf", "%g", "r", 0, "="),
    (55, "nan", "%g", "r", 0, "="),
    (56, "0x10", "%g", "r", 1, "0.0"),
    (57, "1_0.5", "%g", "r", 1, "1.0"),
    (58, "1e400", "%g", "r", 1, "inf"),
    (59, "-1e400", "%g", "r", 1, "-inf"),
    (60, "1.7976931348623158e308", "%g", "r", 1, "1.7976931348623157e308"),
    (61, "1.7976931348623159e308", "%g", "r", 1, "inf"),
    (62, "4.9e-324", "%g", "r", 1, "5e-324"),
    (63, "2.4e-324", "%g", "r", 1, "0.0"),
    (64, "2.5e-324", "%g", "r", 1, "5e-324"),
    (65, "1e-400", "%g", "r", 1, "0.0"),
    (66, "2.2250738585072011e-308", "%g", "r", 1, "2.225073858507201e-308"),
    (67, "-0", "%g", "r", 1, "-0.0"),
    // %r
    (68, "1.5k", "%r", "r", 1, "1500.0"),
    (69, "1.5K", "%r", "r", 1, "1500.0"),
    (70, "1T", "%r", "r", 1, "1000000000000.0"),
    (71, "9G", "%r", "r", 1, "9000000000.0"),
    (72, "2M", "%r", "r", 1, "2000000.0"),
    (73, "3m", "%r", "r", 1, "0.003"),
    (74, "4u", "%r", "r", 1, "4e-06"),
    (75, "5n", "%r", "r", 1, "5e-09"),
    (76, "6p", "%r", "r", 1, "6e-12"),
    (77, "7f", "%r", "r", 1, "7e-15"),
    (78, "8a", "%r", "r", 1, "8e-18"),
    (79, "1.3u", "%r", "r", 1, "1.3e-06"),
    (80, "1.5x", "%r", "r", 1, "1.5"),
    (81, "1.5 k", "%r", "r", 1, "1.5"),
    (82, "1e3k", "%r%s", "rs", 2, "1000.0;k"),
    (83, "1.5k", "%g%s", "rs", 2, "1.5;k"),
    (84, "1.5meg", "%r%s", "rs", 2, "0.0015;eg"),
    (85, "2.5", "%r", "r", 1, "2.5"),
    // %s
    (86, "hello world", "%s", "s", 1, "hello"),
    (87, "hello world", "%s %s", "ss", 2, "hello;world"),
    (88, "hello", "%3s", "s", 1, "hel"),
    (89, "hello", "%3s%s", "ss", 2, "hel;lo"),
    (90, "  x", "%s", "s", 1, "x"),
    // %m
    (91, "", "%m", "s", 1, "<path>"),
    (92, "x", "%m", "s", 1, "<path>"),
    (93, "12 ab", "%d %m %s", "iss", 3, "12;<path>;ab"),
    (94, "", "%m %d", "si", 1, "<path>;="),
    (95, "5", "%d %m", "is", 2, "5;<path>"),
    (96, "", "%*m %d", "i", 0, "="),
    // %%
    (97, "50%", "%d%%", "i", 1, "50"),
    (98, "50 %", "%d%%", "i", 1, "50"),
    (99, "50x", "%d%%", "i", 1, "50"),
    (100, "%", "%%", "", 0, ""),
    // conversions that do not assign
    (101, "12 34", "%*d %d", "i", 1, "34"),
    (102, "12", "%*d %d", "i", 0, "="),
    (103, "ab", "%*s", "", 0, ""),
    (104, "1.5k 7", "%*r %d", "i", 1, "7"),
    // the maximum field width
    (105, "12345", "%3d", "i", 1, "123"),
    (106, "12345", "%3d%d", "ii", 2, "123;45"),
    (107, "-12345", "%3d", "i", 1, "-12"),
    (108, "  12", "%2d", "i", 1, "12"),
    (109, "1.2345", "%3g", "r", 1, "1.2"),
    (110, "1e5", "%2g", "r", 0, "="),
    (111, "12345", "%1d%1d%1d", "iii", 3, "1;2;3"),
    (112, "-5", "%1d", "i", 0, "="),
    // a real into an integer, an integer into a real
    (113, "3.7", "%g", "i", 1, "4"),
    (114, "-2.5", "%g", "i", 1, "-3"),
    (115, "1e10", "%g", "i", 1, "2147483647"),
    (116, "-1e10", "%g", "i", 1, "-2147483648"),
    (117, "42", "%d", "r", 1, "42.0"),
    (118, "4294967297", "%d", "r", 1, "4294967297.0"),
    (119, "1_000", "%d", "r", 1, "1000.0"),
    // added here: an exponent letter without a digit, within the width and beyond it
    (201, "1e", "%r", "r", 0, "="),
    (202, "1.5e+", "%r%s", "rs", 0, "=;="),
    (203, "12e", "%2g%s", "rs", 2, "12.0;e"),
    (204, "1.5e+3", "%5g", "r", 0, "="),
    (205, "1.5e+3", "%6g", "r", 1, "1500.0"),
    (206, "1e55", "%3g%d", "ri", 2, "100000.0;5"),
    // a real into an integer: rounded half away from zero, the largest and the smallest
    (207, "2.5", "%g", "i", 1, "3"),
    (208, "-0.5", "%f", "i", 1, "-1"),
    (209, "0.49", "%e", "i", 1, "0"),
    (210, "1.5k", "%r", "i", 1, "1500"),
    (211, "1e400", "%g", "i", 1, "2147483647"),
    (212, "-2147483648.5", "%f", "i", 1, "-2147483648"),
    (213, "2147483647.4", "%f", "i", 1, "2147483647"),
    // `_` in a %d
    (214, "1__2_", "%d", "i", 1, "12"),
    (215, "1_234", "%3d", "i", 1, "12"),
    (216, "1_2", "%2d%s", "is", 2, "1;2"),
    // the value where the input ends
    (217, " ", "%%", "", -1, ""),
    (218, "12", "%d%d", "ii", 1, "12;="),
    (219, "x", "%*d", "", 0, ""),
    (220, "", "%*s", "", -1, ""),
    (221, " ", "%m%d", "si", 1, "<path>;="),
    (222, "  5", "%m%d", "si", 2, "<path>;5"),
    (245, "50", "%d%%", "i", 1, "50"),
    // %r
    (223, "4.1T", "%r", "r", 1, "4100000000000.0"),
    (224, "1.5e3", "%r", "r", 1, "1500.0"),
    (225, "2.5e-3k", "%r%s", "rs", 2, "0.0025;k"),
    (226, "1k5", "%r%d", "ri", 2, "1000.0;5"),
    (227, ".5m", "%r", "r", 1, "0.0005"),
    (228, "5.M", "%r", "r", 1, "5000000.0"),
    (229, "1.5k", "%2r", "r", 1, "1.0"),
    (230, "1.5k", "%3r%s", "rs", 2, "1.5;k"),
    (231, "1.5k", "%4r", "r", 1, "1500.0"),
    (251, "0.1", "%r", "r", 1, "0.1"),
    (252, "10a", "%r", "r", 1, "1e-17"),
    (253, "100", "%r%s", "rs", 1, "100.0;="),
    // text of the format, conversions that do not assign among those that do
    (232, "AB", "ab%d", "i", 0, "="),
    (233, "1 2 3", "%*d %d %*d", "i", 1, "2"),
    (234, "a 1.5 b", "%*s %g %s", "rs", 2, "1.5;b"),
    (256, "a%b", "a%%b", "", 0, ""),
    (257, "a b", "a%%", "", 0, ""),
    // white space: form feed, carriage return and vertical tab as well
    (235, r"12\014\015\01334", "%d%d", "ii", 2, "12;34"),
    (236, r"ab\015cd", "%s%s", "ss", 2, "ab;cd"),
    (237, "1 2", r"%d\013%d", "ii", 2, "1;2"),
    (238, r"1\t\n 2", "%d%d", "ii", 2, "1;2"),
    // the rest
    (239, "abc", "%s", "s", 1, "abc"),
    (240, "x", "%d", "i", 0, "="),
    (241, "5 x", "%d %d", "ii", 1, "5;="),
    (242, "-12.75", "%g", "r", 1, "-12.75"),
    (243, "1E+2", "%f", "r", 1, "100.0"),
    (246, "ab", "%1s%1s", "ss", 2, "a;b"),
    (247, "12", "%5d", "i", 1, "12"),
    (248, "+", "%g", "r", 0, "="),
    (249, "1.5k", "%d", "r", 1, "1.0"),
    (250, "-7", "%d", "r", 1, "-7.0"),
    (254, "3.3", "%d%g", "ir", 2, "3;0.3"),
    (255, "12 34", "%s%d", "si", 2, "12;34"),
];

/// The names of the variables of a case: the value of the call and the destinations.
/// `part` is `a` (the string is a literal) or `b` (it is read under the potential).
fn case_names(part: char, case: &Case) -> (String, Vec<String>) {
    let (number, .., dsts, _, _) = case;
    let dsts = (0..dsts.len()).map(|at| format!("{part}{number}d{at}")).collect();
    (format!("{part}{number}c"), dsts)
}

/// The module of [`table`]: every case twice, with the string as a literal and with the
/// string under a condition on the potential
fn table_module() -> String {
    let mut decls = String::from("    real v;\n");
    let mut stmts = String::from("    analog begin\n        v = V(p, n);\n");
    for case in TABLE {
        let (_, src, fmt, dsts, ..) = case;
        for part in ['a', 'b'] {
            let (value, names) = case_names(part, case);
            decls += &output("integer", &value);
            for (ty, name) in dsts.chars().zip(&names) {
                let (ty, start) = match ty {
                    'i' => ("integer", "77"),
                    'r' => ("real", "7.5"),
                    _ => ("string", "\"old\""),
                };
                decls += &output(ty, name);
                stmts += &format!("        {name} = {start};\n");
            }
            let src = match part {
                'a' => format!("\"{src}\""),
                _ => format!("(v > -1.0 ? \"{src}\" : \"zz\")"),
            };
            let args: String = names.iter().map(|name| format!(", {name}")).collect();
            stmts += &format!("        {value} = $sscanf({src}, \"{fmt}\"{args});\n");
        }
    }
    stmts += "        I(p, n) <+ v;\n    end\n";
    module("sc_table", &(decls + &stmts))
}

/// Every case of [`TABLE`]: the value of the call and each destination behind it, with the
/// string as a literal (the scan is where the instance is set up) and under the potential
/// (it is in the evaluation), in two evaluations.
pub fn table() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    let text = table_module();
    let (mut wrong, mut count) = (Vec::new(), 0);
    for (mode, (flag, ..)) in MODES.into_iter().enumerate() {
        let (libs, _) = load("sscanf_table", &text, mode)?;
        let desc = find(libs, "sc_table")?;
        // the set-up and the evaluation have one name: `%m` is that name wherever it is made
        let mut dev = Device::new(desc, "xs", &no_params)?;
        for volts in [0.25, 0.75] {
            let ret = dev.eval("xs", PLAIN, volts);
            same(&format!("sc_table{flag}, {volts} V: returned"), &ret, &NONE, &mut wrong);
            for case in TABLE {
                let (number, src, fmt, dsts, hand, after) = *case;
                let after: Vec<&str> =
                    if dsts.is_empty() { vec![] } else { after.split(';').collect() };
                assert_eq!(
                    after.len(),
                    dsts.len(),
                    "case {number}: one value for each destination"
                );
                for part in ['a', 'b'] {
                    let (value, names) = case_names(part, case);
                    let what = format!(
                        "sc_table{flag}, {volts} V, case {number}{part}: $sscanf(\"{src}\", \"{fmt}\")"
                    );
                    same(&what, &dev.int(&value), &hand, &mut wrong);
                    count += 1;
                    for ((ty, name), hand) in dsts.chars().zip(&names).zip(&after) {
                        let what = format!("{what}, destination {name}");
                        match ty {
                            'i' => {
                                let hand = if *hand == "=" { 77 } else { hand.parse::<i32>()? };
                                same(&what, &dev.int(name), &hand, &mut wrong);
                            }
                            'r' => {
                                let hand = if *hand == "=" { 7.5 } else { hand.parse::<f64>()? };
                                let found = dev.real(name);
                                if found.to_bits() != hand.to_bits() {
                                    wrong.push(format!(
                                        "{what}:\n   found {found:e}\n by hand {hand:e}"
                                    ));
                                }
                            }
                            _ => {
                                let hand = match *hand {
                                    "=" => "old",
                                    "<path>" => "xs",
                                    hand => hand,
                                };
                                same(&what, &dev.text(name), &hand, &mut wrong);
                            }
                        }
                        count += 1;
                    }
                }
            }
        }
    }
    report(&wrong, count);
    Ok(())
}

/// The six characters that are white space
const SPACE: [u8; 6] = [b' ', b'\t', b'\n', 0x0c, b'\r', 0x0b];

/// What `%g` reads at the start of `text`: behind white space a sign, digits with at most
/// one point, and an exponent. `None`: that is no number (no digit, or an exponent letter
/// without a digit behind it).
fn real_field(text: &str) -> Option<&str> {
    let bytes = text.as_bytes();
    let is = |at: usize, set: &[u8]| bytes.get(at).is_some_and(|c| set.contains(c));
    let digit = |at: usize| bytes.get(at).is_some_and(u8::is_ascii_digit);
    let mut at = 0;
    while is(at, &SPACE) {
        at += 1;
    }
    let start = at;
    at += usize::from(is(at, b"+-"));
    let first = at;
    while digit(at) {
        at += 1;
    }
    let mut digits = at - first;
    if is(at, b".") {
        let mut end = at + 1;
        while digit(end) {
            end += 1;
        }
        digits += end - at - 1;
        if digits > 0 {
            at = end;
        }
    }
    if digits == 0 {
        return None;
    }
    if is(at, b"eE") {
        let mut end = at + 1;
        end += usize::from(is(end, b"+-"));
        if !digit(end) {
            return None;
        }
        while digit(end) {
            end += 1;
        }
        at = end;
    }
    Some(&text[start..at])
}

/// What `%d` reads at the start of `text`: behind white space a sign, a digit, and digits
/// and `_`. `None`: there is no digit behind the sign.
fn int_field(text: &str) -> Option<&str> {
    let bytes = text.as_bytes();
    let mut at = 0;
    while bytes.get(at).is_some_and(|c| SPACE.contains(c)) {
        at += 1;
    }
    let start = at;
    at += usize::from(bytes.get(at).is_some_and(|c| b"+-".contains(c)));
    if !bytes.get(at).is_some_and(u8::is_ascii_digit) {
        return None;
    }
    while bytes.get(at).is_some_and(|c| c.is_ascii_digit() || *c == b'_') {
        at += 1;
    }
    Some(&text[start..at])
}

/// The low 32 bits of the decimal number `field`, its sign applied first
fn wrapped(field: &str) -> i32 {
    let digits = field.bytes().filter(u8::is_ascii_digit);
    let val = digits.fold(0u32, |val, c| val.wrapping_mul(10).wrapping_add(u32::from(c - b'0')));
    (if field.starts_with('-') { val.wrapping_neg() } else { val }) as i32
}

/// Numbers that are the same in every run (xorshift64*)
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    fn below(&mut self, limit: u64) -> u64 {
        self.next() % limit
    }

    fn pick<'a>(&mut self, of: &[&'a str]) -> &'a str {
        of[self.below(of.len() as u64) as usize]
    }

    fn digits(&mut self, count: u64) -> String {
        (0..count).map(|_| char::from(b'0' + self.below(10) as u8)).collect()
    }

    /// The bits of a double that is finite and not negative
    fn finite(&mut self) -> u64 {
        loop {
            let bits = self.next() >> 1;
            if bits >> 52 != 0x7ff {
                return bits;
            }
        }
    }
}

/// A natural number in limbs of nine decimal digits, the lowest first
struct Big(Vec<u32>);

const LIMB: u64 = 1_000_000_000;

impl Big {
    fn new(mut val: u64) -> Big {
        let mut limbs = Vec::new();
        while val > 0 {
            limbs.push((val % LIMB) as u32);
            val /= LIMB;
        }
        Big(limbs)
    }

    fn mul(&mut self, by: u32) {
        let mut carry = 0;
        for limb in &mut self.0 {
            let prod = u64::from(*limb) * u64::from(by) + carry;
            *limb = (prod % LIMB) as u32;
            carry = prod / LIMB;
        }
        while carry > 0 {
            self.0.push((carry % LIMB) as u32);
            carry /= LIMB;
        }
    }

    /// Times `base` (2 or 5) to the power `exp`
    fn mul_pow(&mut self, base: u32, mut exp: u32) {
        // the largest power of the base that a limb can be multiplied with
        let step = if base == 5 { 13 } else { 31 };
        while exp >= step {
            self.mul(base.pow(step));
            exp -= step;
        }
        self.mul(base.pow(exp));
    }

    fn digits(&self) -> String {
        let mut limbs = self.0.iter().rev();
        let mut text = limbs.next().map_or("0".to_owned(), u32::to_string);
        for limb in limbs {
            text += &format!("{limb:09}");
        }
        text
    }
}

/// The number in the middle between the double with the bits `bits`, which is finite and
/// not negative, and the next double above it, exactly: its digits and its power of ten.
/// The middle above the largest double is the one to the power of two that follows it.
fn middle(bits: u64) -> (String, i32) {
    let (frac, exp) = (bits & ((1 << 52) - 1), (bits >> 52) as i32);
    // the double is m * 2^e, the middle (2 m + 1) * 2^(e - 1)
    let (m, e) = if exp == 0 { (frac, -1074) } else { (frac | 1 << 52, exp - 1075) };
    let mut num = Big::new(2 * m + 1);
    if e > 0 {
        num.mul_pow(2, (e - 1) as u32);
        (num.digits(), 0)
    } else {
        // 2^(e - 1) is 5^(1 - e) * 10^(e - 1)
        num.mul_pow(5, (1 - e) as u32);
        (num.digits(), e - 1)
    }
}

/// The digits of the natural number `digits`, which is not 0, less one
fn less_one(digits: &str) -> String {
    let mut digits = digits.as_bytes().to_vec();
    for digit in digits.iter_mut().rev() {
        if *digit == b'0' {
            *digit = b'9';
        } else {
            *digit -= 1;
            break;
        }
    }
    String::from_utf8(digits).unwrap()
}

/// Texts of numbers that have no other form: the largest double and its neighbours, the
/// smallest, the edge between the numbers that have 53 bits and those that have fewer
const FIXED: &[&str] = &[
    "0",
    "-0",
    "0.0",
    "1",
    "1.7976931348623157e308",
    "1.7976931348623158e308",
    "1.7976931348623159e308",
    "17976931348623157e292",
    "0.00017976931348623157e312",
    "1e308",
    "1e309",
    "2e308",
    "1e400",
    "-1e400",
    "1e-400",
    "4.9e-324",
    "5e-324",
    "2.4703282292062327e-324",
    "2.4703282292062328e-324",
    "2.5e-324",
    "2.4e-324",
    "2.2250738585072011e-308",
    "2.2250738585072012e-308",
    "2.2250738585072014e-308",
    "2.2250738585072009e-308",
    "9007199254740993",
    "9007199254740992.5",
    "9007199254740993.0000000000000000000000000000000000000000001",
    "0.1",
    "0.3",
    "123456789012345678901234567890",
    "1e22",
    "1e23",
    "8.5e-304",
    "5e-1",
    "100000000000000000000000000000000000000000000000000000000000000000000000000000000e-80",
];

/// The text of a number without its sign, of one of the families of [`numbers`]
fn number_text(rng: &mut Rng) -> String {
    let exponent = |rng: &mut Rng, limit: u64| {
        let exp = rng.below(2 * limit + 1) as i64 - limit as i64;
        let sign = if exp >= 0 { rng.pick(&["", "+"]) } else { "" };
        format!("{}{sign}{exp}", rng.pick(&["e", "E"]))
    };
    match rng.below(100) {
        // digits with a point somewhere and an exponent: 1 to 900 digits
        0..=39 => {
            let count = match rng.below(4) {
                0 | 1 => 1 + rng.below(17),
                2 => 18 + rng.below(23),
                _ => 41 + rng.below(860),
            };
            let mut text = rng.digits(count);
            match rng.below(4) {
                0 => (),
                1 => text.insert(0, '.'),
                2 => text.push('.'),
                _ => text.insert(rng.below(count + 1) as usize, '.'),
            }
            match rng.below(5) {
                0 | 1 => (),
                2 => text += &exponent(rng, 20),
                3 => text += &exponent(rng, 330),
                _ => text += &exponent(rng, 700),
            }
            text
        }
        // a double as its shortest text, and with 17 and with 25 digits
        40..=54 => {
            let val = f64::from_bits(rng.finite());
            match rng.below(3) {
                0 => format!("{val:e}"),
                1 => format!("{val:.16e}"),
                _ => format!("{val:.24e}"),
            }
        }
        // the middle between two doubles, and one digit above and below it
        55..=79 => {
            let bits = match rng.below(8) {
                // doubles that have fewer than 53 bits, and the smallest ones
                0 => rng.next() & ((1 << 52) - 1),
                1 => rng.below(1 << 12),
                // the largest ones
                2 => 0x7fef_ffff_ffff_ffff - rng.below(4),
                _ => rng.finite(),
            };
            let (digits, exp) = middle(bits);
            match rng.below(5) {
                0 | 1 => format!("{digits}e{exp}"),
                2 | 3 => format!("{digits}1e{}", exp - 1),
                _ => format!("{}9e{}", less_one(&digits), exp - 1),
            }
        }
        // a small double: with fewer than 53 bits, as 17 and as 30 digits
        80..=84 => {
            let val = f64::from_bits(rng.next() & ((1 << 52) - 1) >> rng.below(52));
            if rng.below(2) == 0 {
                format!("{val:.16e}")
            } else {
                format!("{val:.29e}")
            }
        }
        85..=87 => rng.pick(FIXED).trim_start_matches('-').to_owned(),
        // an integer of up to 40 digits, `_` among them
        _ => {
            let count = 1 + rng.below(40);
            let mut text = rng.digits(count);
            for _ in 0..rng.below(4) {
                let at = 1 + rng.below(text.len() as u64) as usize;
                text.insert(at, '_');
            }
            text
        }
    }
}

/// What may stand in front of a number and behind it
const FRONT: &[&str] = &["", "", "", "", "", "", " ", "  ", "\t", " \n", "\r\n "];
const BEHIND: &[&str] = &[
    "", "", "", "", "", "", "", "", " ", "x", " 7", ",5", "_1", "k", "e", "e+", "E-", ".", "-3",
    "\t9", "\n", "f",
];

/// The parameters of [`numbers`]: each is read three times, under the potential
const SLOTS: usize = 32;
/// The longest text of [`numbers`] and its end
const TEXT_MAX: usize = 1024;

/// The names of the output variables of the slot `slot`: the value and the destination of
/// `%g` into a real, of `%d` into an integer and of `%d` into a real
fn slot_names(slot: usize) -> [String; 6] {
    ["gc", "gv", "dc", "dv", "ec", "ev"].map(|name| format!("{name}{slot}"))
}

fn numbers_module() -> String {
    let mut decls = String::from("    real v;\n");
    let mut stmts = String::from("    analog begin\n        v = V(p, n);\n");
    for slot in 0..SLOTS {
        let [gc, gv, dc, dv, ec, ev] = slot_names(slot);
        decls += &format!("    parameter string p{slot} = \"\";\n");
        decls += &outputs("integer", &[&gc, &dc, &ec, &dv]);
        decls += &outputs("real", &[&gv, &ev]);
        let src = format!("(v > -1.0 ? p{slot} : \"\")");
        stmts += &format!(
            "        {gv} = 7.5;\n        {gc} = $sscanf({src}, \"%g\", {gv});\n        {dv} = \
             77;\n        {dc} = $sscanf({src}, \"%d\", {dv});\n        {ev} = 7.5;\n        {ec} = \
             $sscanf({src}, \"%d\", {ev});\n"
        );
    }
    stmts += "        I(p, n) <+ v;\n    end\n";
    module("sc_numbers", &(decls + &stmts))
}

/// Reads `count` texts of numbers in the mode `mode` of `MODES` and compares with the
/// parser of the Rust standard library (see [`numbers`]). Returns how many values differ.
fn read_numbers(mode: usize, count: usize, seed: u64, wrong: &mut Vec<String>) -> Result<usize> {
    let flag = MODES[mode].0;
    let (libs, _) = load("sscanf_numbers", &numbers_module(), mode)?;
    let desc = find(libs, "sc_numbers")?;
    // The parameters are the texts of these blocks, which are written anew for every
    // evaluation: the scan is in the evaluation
    let blocks: Vec<*mut u8> = (0..SLOTS)
        .map(|_| Box::leak(vec![0u8; TEXT_MAX].into_boxed_slice()).as_mut_ptr())
        .collect();
    let params = |model: &OsdiModel| {
        for (slot, block) in blocks.iter().enumerate() {
            // SAFETY: the block ends with a 0 and is never freed
            let text = unsafe { CStr::from_ptr(*block as *const c_char) };
            model.set_str_param(desc.param_id(&format!("p{slot}")), text);
        }
    };
    let mut dev = Device::new(desc, "xs", &params)?;
    let ids: Vec<[u32; 6]> =
        (0..SLOTS).map(|slot| slot_names(slot).map(|name| desc.opvar_id(&name))).collect();
    let int = |dev: &Device, id: u32| dev.instance.int_opvar(&dev.model, id);
    let real = |dev: &Device, id: u32| dev.instance.real_opvar(&dev.model, id).to_bits();

    let mut rng = Rng(seed);
    let mut differ = 0;
    let mut texts = vec![String::new(); SLOTS];
    for first in (0..count).step_by(SLOTS) {
        for (slot, text) in texts.iter_mut().enumerate() {
            *text = if first + slot < FIXED.len() {
                FIXED[first + slot].to_owned()
            } else {
                let sign = rng.pick(&["", "", "-", "+"]);
                format!("{}{sign}{}{}", rng.pick(FRONT), number_text(&mut rng), rng.pick(BEHIND))
            };
            assert!(text.len() < TEXT_MAX);
            // SAFETY: the block has TEXT_MAX bytes, and the library reads it in `eval` only
            unsafe {
                std::ptr::copy_nonoverlapping(text.as_ptr(), blocks[slot], text.len());
                blocks[slot].add(text.len()).write(0);
            }
        }
        dev.eval("xs", PLAIN, 0.25);
        for (text, ids) in texts.iter().zip(&ids) {
            // the value of each call and its destination: found, and as the field says
            let real_hand = match real_field(text) {
                Some(field) => (1, field.parse::<f64>()?.to_bits()),
                None => (0, 7.5f64.to_bits()),
            };
            let (int_hand, int_real_hand) = match int_field(text) {
                Some(field) => {
                    let val: f64 = field.replace('_', "").parse()?;
                    ((1, wrapped(field)), (1, val.to_bits()))
                }
                None => ((0, 77), (0, 7.5f64.to_bits())),
            };
            let real_found = (int(&dev, ids[0]), real(&dev, ids[1]));
            let int_found = (int(&dev, ids[2]), int(&dev, ids[3]));
            let int_real_found = (int(&dev, ids[4]), real(&dev, ids[5]));
            let mut check = |what: &str, same: bool, found: String, hand: String| {
                if !same {
                    differ += 1;
                    wrong.push(format!(
                        "sc_numbers{flag}, {what} of {text:?}:\n   found {found}\n by hand {hand}"
                    ));
                }
            };
            let show = |(count, bits): (i32, u64)| format!("{count}; {:e}", f64::from_bits(bits));
            check("%g", real_found == real_hand, show(real_found), show(real_hand));
            check("%d", int_found == int_hand, format!("{int_found:?}"), format!("{int_hand:?}"));
            check(
                "%d into a real",
                int_real_found == int_real_hand,
                show(int_real_found),
                show(int_real_hand),
            );
        }
    }
    Ok(differ)
}

/// The numbers that `%g` and `%d` read are those of the parser of the Rust standard
/// library on the same field, bit for bit: texts of 1 to 900 digits with a point and an
/// exponent, doubles as their shortest text and with more digits, the exact middle between
/// two doubles and one digit above and below it, doubles with fewer than 53 bits, the
/// largest double; `%d` into an integer is the low 32 bits of the number (texts of up to 40
/// digits, `_` among them), `%d` into a real the number. Each text has white space or none
/// in front and something or nothing behind it, among that an exponent letter without a
/// digit, which leaves no number. 100000 texts, and 10000 in each of the other modes.
pub fn numbers() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    let start = Instant::now();
    let (mut wrong, mut count, mut differ) = (Vec::new(), 0, 0);
    for (mode, texts) in [100_000, 10_000, 10_000, 10_000].into_iter().enumerate() {
        differ += read_numbers(mode, texts, 0x5ca1_ab1e + mode as u64, &mut wrong)?;
        count += texts;
    }
    eprintln!(
        "sscanf_numbers: {count} texts, {differ} values differ from the parser of Rust, {:.1} s",
        start.elapsed().as_secs_f64()
    );
    report(&wrong, 3 * count);
    Ok(())
}

/// [`numbers`] with 2000000 other texts (with `RUN_SLOW_TESTS`)
pub fn numbers_slow() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) || stdx::skip_slow_tests() {
        return Ok(());
    }

    let start = Instant::now();
    let mut wrong = Vec::new();
    let count = 2_000_000;
    let differ = read_numbers(0, count, 0xdec1_a551_f1ed, &mut wrong)?;
    eprintln!(
        "sscanf_numbers_slow: {count} texts, {differ} values differ from the parser of Rust, {:.1} s",
        start.elapsed().as_secs_f64()
    );
    report(&wrong, 3 * count);
    Ok(())
}

/// The value of an output variable, as it is compared
#[derive(Debug, PartialEq, Clone)]
enum Val {
    Int(i32),
    Real(f64),
    Text(&'static str),
}
use Val::{Int, Real, Text};

/// The declarations of the output variables of `hand`, each of the type of its value
fn declare(hand: &[(&str, Val)]) -> String {
    let ty = |val: &Val| match val {
        Int(_) => "integer",
        Real(_) => "real",
        Text(_) => "string",
    };
    hand.iter().map(|(name, val)| output(ty(val), name)).collect()
}

/// Compares the output variables of `hand` with their values
fn compare(what: &str, dev: &Device, hand: &[(&str, Val)], wrong: &mut Vec<String>) -> usize {
    for (name, hand) in hand {
        let found = match hand {
            Int(_) => Int(dev.int(name)),
            Real(_) => Real(dev.real(name)),
            Text(_) => Text(dev.text(name)),
        };
        same(&format!("{what}: {name}"), &found, hand, wrong);
    }
    hand.len()
}

/// Everything that an assignment can write is a destination, of the type integer, real and
/// string: a variable, an element of an array with a constant and with a variable index, a
/// variable of a named block by its name and by its path, a variable by the path from the
/// module, the name of a function inside the function, an output and an inout argument, an
/// output variable. From a parameter and under the potential.
pub fn destinations() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    let hand = [
        ("o_var_i", Int(12)),
        ("o_var_r", Real(2.5)),
        ("o_var_s", Text("word")),
        ("o_elem_i", Int(12)),
        ("o_elem_r", Real(2.5)),
        ("o_elem_s", Text("word")),
        ("o_idx_i", Int(12)),
        ("o_idx_r", Real(2.5)),
        ("o_idx_s", Text("word")),
        ("o_blk_i", Int(12)),
        ("o_blk_r", Real(2.5)),
        ("o_blk_s", Text("word")),
        ("o_path_i", Int(7)),
        ("o_path_r", Real(0.5)),
        ("o_path_s", Text("text")),
        ("o_mod_i", Int(7)),
        ("o_mod_r", Real(0.5)),
        ("o_mod_s", Text("text")),
        ("o_fun_i", Int(12)),
        ("o_fun_r", Real(2.5)),
        ("o_fun_s", Text("word")),
        ("o_out_i", Int(3)),
        ("o_out_r", Real(12.0)),
        ("o_out_s", Text("12")),
        ("o_inout_i", Int(7)),
        ("o_inout_r", Real(0.25)),
        ("o_inout_s", Text("keep")),
        ("o_direct_i", Int(7)),
        ("o_direct_r", Real(0.5)),
        ("o_direct_s", Text("text")),
        ("o_count", Int(27)),
    ];
    // what reads the potential, at 0.25 V and at 0.75 V
    let low = [("o_v_i", Int(8)), ("o_v_r", Real(4.5)), ("o_v_s", Text("lo"))];
    let high = [("o_v_i", Int(9)), ("o_v_r", Real(1.5)), ("o_v_s", Text("hi"))];
    let items = format!(
        "{}{}{}",
        r#"    parameter string ps = "12 2.5 word";
    parameter string pt = "7 0.5 text";
    parameter integer k = 3;
    integer i, idx, got;
    real x, v;
    string s;
    integer ia[0:2];
    real ra[0:2];
    string sa[0:2];
"#,
        declare(&hand) + &declare(&low),
        r#"    analog function integer fi;
        input src;
        output o;
        inout io;
        string src;
        integer o, io, got;
        begin
            got = $sscanf(src, "%d", fi);
            got = $sscanf(src, "%*d %g", o);
            got = $sscanf(src, "x%d", io);
        end
    endfunction
    analog function real fr;
        input src;
        output o;
        inout io;
        string src;
        real o, io;
        integer got;
        begin
            got = $sscanf(src, "%*d %g", fr);
            got = $sscanf(src, "%d", o);
            got = $sscanf(src, "%*d %*g %g", io);
        end
    endfunction
    analog function string fs;
        input src;
        output o;
        inout io;
        string src, o, io;
        integer got;
        begin
            got = $sscanf(src, "%*d %*g %s", fs);
            got = $sscanf(src, "%s", o);
            got = $sscanf(src, "%*d %*g %*s %s", io);
        end
    endfunction
    analog begin
        v = V(p, n);
        idx = k - 2;
        got = $sscanf(ps, "%d %g %s", i, x, s);
        o_var_i = i;
        o_var_r = x;
        o_var_s = s;
        got = got + $sscanf(ps, "%d %g %s", ia[0], ra[0], sa[0]);
        o_elem_i = ia[0];
        o_elem_r = ra[0];
        o_elem_s = sa[0];
        got = got + $sscanf(ps, "%d %g %s", ia[idx], ra[idx], sa[idx]);
        o_idx_i = ia[1];
        o_idx_r = ra[1];
        o_idx_s = sa[1];
        begin : blk
            integer bi;
            real br;
            string bs;
            got = got + $sscanf(ps, "%d %g %s", bi, br, bs);
            o_blk_i = bi;
            o_blk_r = br;
            o_blk_s = bs;
            got = got + $sscanf(pt, "%d %g %s", blk.bi, blk.br, blk.bs);
            o_path_i = bi;
            o_path_r = br;
            o_path_s = bs;
        end
        got = got + $sscanf(pt, "%d %g %s", sc_dsts.i, sc_dsts.x, sc_dsts.s);
        o_mod_i = i;
        o_mod_r = x;
        o_mod_s = s;
        i = 7;
        o_fun_i = fi(ps, ia[2], i);
        o_out_i = ia[2];
        o_inout_i = i;
        x = 0.25;
        o_fun_r = fr(ps, ra[2], x);
        o_out_r = ra[2];
        o_inout_r = x;
        s = "keep";
        o_fun_s = fs(ps, sa[2], s);
        o_out_s = sa[2];
        o_inout_s = s;
        got = got + $sscanf(pt, "%d %g %s", o_direct_i, o_direct_r, o_direct_s);
        got = got + $sscanf(v > 0.5 ? "9 1.5 hi" : "8 4.5 lo", "%d %g %s", ia[idx], ra[idx], sa[idx]);
        o_v_i = ia[1];
        o_v_r = ra[1];
        o_v_s = sa[1];
        got = got + $sscanf(v > 0.5 ? "9 1.5 hi" : "8 4.5 lo", "%d %g %s", i, x, s);
        o_count = got;
        I(p, n) <+ v;
    end
"#
    );
    let text = module("sc_dsts", &items);
    let (mut wrong, mut count) = (Vec::new(), 0);
    for (mode, (flag, ..)) in MODES.into_iter().enumerate() {
        let (libs, _) = load("sscanf_destinations", &text, mode)?;
        let desc = find(libs, "sc_dsts")?;
        let mut dev = Device::new(desc, "xs", &no_params)?;
        for (volts, at_volts) in [(0.25, &low), (0.75, &high), (0.25, &low)] {
            dev.eval("xs", PLAIN, volts);
            let what = format!("sc_dsts{flag}, {volts} V");
            count += compare(&what, &dev, &hand, &mut wrong);
            count += compare(&what, &dev, at_volts, &mut wrong);
        }
    }
    report(&wrong, count);
    Ok(())
}

/// Where a call stands: in a condition, in the expression of a `case`, in the head and the
/// statement of a loop, in an argument of a function and of a display task, in an arm of the
/// conditional operator and on the right of `&&` (a destination is written only where the
/// call runs), twice in one expression, with its destination among the operands, in the
/// index of an assignment, in a named block, in the statement of `@(initial_step)`, in an
/// analog function, in the `analog initial` block, in a function that the value of a
/// parameter calls, and in the instance of a module below the top.
pub fn places() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    let hand = [
        ("o_if", Int(12)),
        ("o_case", Int(10)),
        ("o_while", Int(112)),
        ("o_for", Int(24)),
        ("o_fun", Int(112)),
        ("o_arg", Int(10)),
        ("o_arg_i", Int(-3)),
        ("o_twice", Int(21)),
        ("o_twice_i", Int(45)),
        ("o_self", Int(6)),
        ("o_value", Int(1)),
        ("o_index", Int(7)),
        ("o_blk", Int(13)),
        ("o_ini", Int(112)),
        ("o_pv", Int(131)),
        ("o_step", Int(121)),
    ];
    // what reads the potential, at 0.25 V and at 0.75 V
    let low = [
        ("o_cond", Int(1)),
        ("o_cond_i", Int(1)),
        ("o_cond_j", Int(9)),
        ("o_and", Int(0)),
        ("o_and_i", Int(1)),
    ];
    let high = [
        ("o_cond", Int(1)),
        ("o_cond_i", Int(8)),
        ("o_cond_j", Int(2)),
        ("o_and", Int(1)),
        ("o_and_i", Int(8)),
    ];
    let items = format!(
        "{}{}{}",
        r#"    analog function integer scanned;
        input src;
        string src;
        integer got;
        begin
            got = 0;
            scanned = $sscanf(src, "%d", got) * 100 + got;
        end
    endfunction
    parameter string ps = "12";
    parameter integer pv = scanned("31");
    integer i, j, num, w, st, ii, ni;
    integer ia[0:1];
    real v;
"#,
        declare(&hand) + &declare(&low),
        r#"    analog initial begin
        ni = $sscanf(ps, "%d", ii);
    end
    analog begin
        v = V(p, n);
        i = 0;
        if ($sscanf(ps, "%d", i) == 1)
            o_if = i;
        else
            o_if = -1;
        j = 0;
        case ($sscanf(ps, "%d %d", i, j))
            1: o_case = 10 + j;
            default: o_case = -1;
        endcase
        num = 0;
        w = 0;
        while ($sscanf(ps, "%d", w) > num)
            num = num + 1;
        o_while = num * 100 + w;
        o_for = 0;
        for (num = $sscanf(ps, "%d", i); num < 1 + $sscanf(ps, "%d", j); num = num + $sscanf(ps, "%d", i))
            o_for = o_for + i + j;
        o_fun = scanned(ps);
        o_arg = abs($sscanf("-3", "%d", i)) * 10;
        o_arg_i = i;
        $strobe("%d %d", $sscanf(v > 2.0 ? "45" : "44", "%d", i), i);
        i = 1;
        j = 2;
        o_cond = (v > 0.5) ? $sscanf("8", "%d", i) : $sscanf("9", "%d", j);
        o_cond_i = i;
        o_cond_j = j;
        i = 1;
        o_and = (v > 0.5 && $sscanf("8", "%d", i) == 1) ? 1 : 0;
        o_and_i = i;
        i = 0;
        j = 0;
        o_twice = $sscanf("3", "%d", i) + 10 * $sscanf("4 5", "%d %d", i, j);
        o_twice_i = i * 10 + j;
        i = 5;
        i = i + $sscanf(ps, "%d", i);
        o_self = i;
        i = $sscanf(ps, "%d", i);
        o_value = i;
        ia[0] = 0;
        ia[1] = 0;
        ia[$sscanf("x", "%d", i)] = 7;
        o_index = ia[0];
        begin : blk
            integer bk;
            bk = 0;
            o_blk = $sscanf(ps, "%d", bk) + bk;
        end
        @(initial_step)
            o_step = $sscanf("21", "%d", st) * 100 + st;
        o_ini = ni * 100 + ii;
        o_pv = pv;
        I(p, n) <+ v;
    end
"#
    );
    let leaf =
        "    string t;\n    integer c;\n    analog begin\n        c = $sscanf(V(p, n) > 2.0 ? \
         \"x\" : \"\", \"%m\", t);\n        $strobe(\"%s|%d\", t, c);\n        I(p, n) <+ V(p, \
         n);\n    end\n";
    let text = module("sc_places", &items)
        + &module("sc_leaf", leaf)
        + &module("sc_top", "    sc_leaf x1(p, n);\n    sc_leaf x2(p, n);\n");
    // (The strings that the two display tasks scan depend on the potential: a display task
    // whose arguments are known in the set-up of the instance shows its text there, once,
    // and not in the evaluation.)
    let (mut wrong, mut count) = (Vec::new(), 0);
    for (mode, (flag, ..)) in MODES.into_iter().enumerate() {
        let (libs, _) = load("sscanf_places", &text, mode)?;
        let desc = find(libs, "sc_places")?;
        let mut dev = Device::new(desc, "xs", &no_params)?;
        for (step, (volts, at_volts)) in [(0.25, &low), (0.75, &high)].into_iter().enumerate() {
            record_log();
            // the first evaluation is the first point of the analysis
            let flags = if step == 0 { EvalFlags::INITIAL_STEP } else { PLAIN };
            dev.eval("xs", flags, volts);
            let logged: Vec<String> = take_log().into_iter().map(|msg| msg.msg).collect();
            let what = format!("sc_places{flag}, {volts} V");
            same(&format!("{what}: logged"), &logged, &vec!["1 44\n".to_owned()], &mut wrong);
            // the statement of @(initial_step), whose variable is the last one, runs at
            // that point only with -s
            let hand = if step == 0 { &hand[..] } else { &hand[..hand.len() - 1] };
            count += 1 + compare(&what, &dev, hand, &mut wrong);
            count += compare(&what, &dev, at_volts, &mut wrong);
        }

        let desc = find(libs, "sc_top")?;
        let mut dev = Device::new(desc, "xs", &no_params)?;
        record_log();
        dev.eval("xs", PLAIN, 0.25);
        let found: Vec<String> = take_log().into_iter().map(|msg| msg.msg).collect();
        let by_hand = vec!["xs.x1|1\n".to_owned(), "xs.x2|1\n".to_owned()];
        same(&format!("sc_top{flag}"), &found, &by_hand, &mut wrong);
        count += 1;
    }
    report(&wrong, count);
    Ok(())
}

const KEPT: &str = r#"    integer h, ev, ec, i;
    real hx, x, v;
    string hs, s;
    analog begin
        v = V(p, n);
        o_n = $sscanf(v > 0.7 ? "30 3.5 hi" : (v > 0.5 ? "12 2.5 word" : "none"), "%d %g %s", h, hx, hs);
        o_h = h;
        o_hx = hx;
        o_hs = hs;
        @(cross(V(p, n) - 0.5, +1))
            ec = $sscanf(v > 0.85 ? "44" : (v > 0.7 ? "30" : "none"), "%d", ev);
        o_ec = ec;
        o_ev = ev;
        i = 5;
        x = 1.5;
        s = "five";
        o_m = $sscanf("9 x", "%d %g %s", i, x, s);
        o_i = i;
        o_x = x;
        o_s = s;
        I(p, n) <+ v;
    end
"#;

/// A destination whose conversion did not assign keeps its value. In one evaluation: the
/// value that an assignment in front of the call gave it. Over evaluations with `-s`: a
/// destination that is read before it is assigned is kept from one accepted evaluation to
/// the next, so a string without a number leaves what an earlier evaluation read, and an
/// evaluation that is not accepted leaves nothing; the same for the destination of a call in
/// the statement of an event. Without `-s` nothing is kept: such a destination is 0, 0.0 or
/// "" in every evaluation in which its conversion does not assign.
pub fn kept() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    let names = ["o_n", "o_h", "o_hx", "o_hs", "o_ec", "o_ev"];
    let decls = outputs("integer", &["o_n", "o_h", "o_ec", "o_ev", "o_m", "o_i"])
        + &outputs("real", &["o_hx", "o_x"])
        + &outputs("string", &["o_hs", "o_s"]);
    let text = module("sc_kept", &(decls + KEPT));
    // whether the crossing occurs, the potential, whether the evaluation is accepted
    let steps = [
        (false, 0.25, true),
        (false, 0.6, true),
        (false, 0.25, true),
        (false, 0.8, false),
        (false, 0.25, true),
        (true, 0.6, true),
        (true, 0.8, true),
        (false, 0.25, true),
        (true, 0.9, false),
        (true, 0.6, true),
    ];
    // behind each step: the value of the call, its three destinations, the value of the call
    // of the event and its destination
    type Seen = Vec<(i32, i32, f64, &'static str, i32, i32)>;
    let with_state: Seen = vec![
        (0, 0, 0.0, "", 0, 0),
        (3, 12, 2.5, "word", 0, 0),
        (0, 12, 2.5, "word", 0, 0),
        (3, 30, 3.5, "hi", 0, 0),
        (0, 12, 2.5, "word", 0, 0),
        (3, 12, 2.5, "word", 0, 0),
        (3, 30, 3.5, "hi", 1, 30),
        (0, 30, 3.5, "hi", 1, 30),
        (3, 30, 3.5, "hi", 1, 44),
        (3, 12, 2.5, "word", 0, 30),
    ];
    let without: Seen = vec![
        (0, 0, 0.0, "", 0, 0),
        (3, 12, 2.5, "word", 0, 0),
        (0, 0, 0.0, "", 0, 0),
        (3, 30, 3.5, "hi", 0, 0),
        (0, 0, 0.0, "", 0, 0),
        (3, 12, 2.5, "word", 0, 0),
        (3, 30, 3.5, "hi", 1, 30),
        (0, 0, 0.0, "", 0, 0),
        (3, 30, 3.5, "hi", 1, 44),
        (3, 12, 2.5, "word", 0, 0),
    ];
    let (mut wrong, mut count) = (Vec::new(), 0);
    for (mode, (flag, compact, _)) in MODES.into_iter().enumerate() {
        let (libs, _) = load("sscanf_kept", &text, mode)?;
        let desc = find(libs, "sc_kept")?;
        assert_eq!(desc.events().len(), 1, "sc_kept{flag}: the events");
        let mut dev = Device::new(desc, "xs", &no_params)?;
        let mut found: Seen = Vec::new();
        let mut time = 0.0;
        for (at, (crossing, volts, accept)) in steps.into_iter().enumerate() {
            dev.instance.set_event_trigger(0, i32::from(crossing));
            let ret = dev.eval("xs", EvalFlags::SCHEDULES_EVENTS, volts);
            same(&format!("sc_kept{flag}, step {at}: returned"), &ret, &NONE, &mut wrong);
            let [n, h, hx, hs, ec, ev] = names;
            found.push((
                dev.int(n),
                dev.int(h),
                dev.real(hx),
                dev.text(hs),
                dev.int(ec),
                dev.int(ev),
            ));
            // in one evaluation, the same in every step
            let one = (dev.int("o_m"), dev.int("o_i"), dev.real("o_x"), dev.text("o_s"));
            same(&format!("sc_kept{flag}, step {at}"), &one, &(1, 9, 1.5, "five"), &mut wrong);
            if accept {
                time += 1e-9;
                dev.instance.accept(&dev.model, time, 1e-9);
            }
        }
        let hand = if compact { &without } else { &with_state };
        for (at, (found, hand)) in found.iter().zip(hand).enumerate() {
            same(&format!("sc_kept{flag}, step {at}"), found, hand, &mut wrong);
        }
        count += 3 * steps.len();
    }
    report(&wrong, count);
    Ok(())
}

/// The string that is read, then the places of the destinations, then the conversions in
/// their order: the string may be among the destinations; a destination that stands twice
/// has the value of the last conversion that assigned; the index of a destination is read
/// before the call assigns anything; an operand in front of the call has the value from
/// before the call, one behind it the value that the call gave.
pub fn order() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    let hand = [
        ("o_n1", Int(1)),
        ("o_s1", Text("abc")),
        ("o_n2", Int(2)),
        ("o_s2", Text("12")),
        ("o_i2", Int(34)),
        ("o_n3", Int(2)),
        ("o_i3", Int(6)),
        ("o_n4", Int(1)),
        ("o_i4", Int(5)),
        ("o_n5", Int(1)),
        ("o_i5", Int(9)),
        ("o_n6", Int(2)),
        ("o_i6", Int(2)),
        ("o_a6", Int(100730)),
        ("o_n7", Int(46)),
        ("o_n8", Int(2)),
        ("o_x8", Real(2.5)),
        ("o_j8", Int(3)),
    ];
    let low = [("o_n9", Int(1)), ("o_i9", Int(7))];
    let high = [("o_n9", Int(2)), ("o_i9", Int(6))];
    let items = format!(
        "    integer i, j;\n    integer a[0:2];\n    real x, v;\n    string s;\n{}{}",
        declare(&hand) + &declare(&low),
        r#"    analog begin
        v = V(p, n);
        s = "abc def";
        o_n1 = $sscanf(s, "%s", s);
        o_s1 = s;
        s = "12 34";
        o_n2 = $sscanf(s, "%s %d", s, i);
        o_s2 = s;
        o_i2 = i;
        i = 0;
        o_n3 = $sscanf("5 6", "%d %d", i, i);
        o_i3 = i;
        i = 3;
        o_n4 = $sscanf("5", "%d %d", i, i);
        o_i4 = i;
        i = 3;
        o_n5 = $sscanf("9 x", "%d %d", i, i);
        o_i5 = i;
        i = 1;
        a[0] = 10;
        a[1] = 20;
        a[2] = 30;
        o_n6 = $sscanf("2 7", "%d %d", i, a[i]);
        o_i6 = i;
        o_a6 = a[0] * 10000 + a[1] * 100 + a[2];
        i = 5;
        o_n7 = i + $sscanf("40", "%d", i) + i;
        x = 0.0;
        j = 0;
        o_n8 = $sscanf("2.5 2.5", "%g %g", x, j);
        o_x8 = x;
        o_j8 = j;
        i = 3;
        o_n9 = $sscanf(v > 0.5 ? "5 6" : "7", "%d %d", i, i);
        o_i9 = i;
        I(p, n) <+ v;
    end
"#
    );
    let text = module("sc_order", &items);
    let (mut wrong, mut count) = (Vec::new(), 0);
    for (mode, (flag, ..)) in MODES.into_iter().enumerate() {
        let (libs, _) = load("sscanf_order", &text, mode)?;
        let desc = find(libs, "sc_order")?;
        let mut dev = Device::new(desc, "xs", &no_params)?;
        for (volts, at_volts) in [(0.25, &low), (0.75, &high)] {
            dev.eval("xs", PLAIN, volts);
            let what = format!("sc_order{flag}, {volts} V");
            count += compare(&what, &dev, &hand, &mut wrong);
            count += compare(&what, &dev, at_volts, &mut wrong);
        }
    }
    report(&wrong, count);
    Ok(())
}

/// Strings of 1, 100 and 100000 characters; a real of 100000 digits in front of the point
/// and one with 100000 digits behind it; an integer of 100000 digits, into an integer (its
/// low 32 bits) and into a real (beyond the largest double); a word of 99990 characters; 0,
/// 1, 8 and 64 destinations. From the parameters, and one call under the potential.
pub fn lengths() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    let hand = [
        ("o_n1", Int(1)),
        ("o_i1", Int(7)),
        ("o_n100", Int(2)),
        ("o_i100", Int(123)),
        ("o_nlong", Int(3)),
        ("o_ilong", Int(12345)),
        ("o_tlong", Text("end")),
        ("o_w", Text("xxxxx")),
        ("o_ndig", Int(1)),
        ("o_xdig", Real(1234000000.0)),
        ("o_nint", Int(2)),
        ("o_iint", Int(7)),
        ("o_xint", Real(f64::INFINITY)),
        ("o_nfrac", Int(1)),
        ("o_xfrac", Real(1.23456789)),
        ("o_n0", Int(0)),
        ("o_n1d", Int(1)),
        ("o_d1", Int(1)),
        ("o_n8", Int(8)),
        ("o_sum8", Int(204)),
        ("o_n64", Int(64)),
        ("o_sum64", Int(89440)),
        ("o_nv", Int(1)),
        ("o_iv", Int(12345)),
    ];
    let elems = |count: usize| -> String { (0..count).map(|at| format!(", ia[{at}]")).collect() };
    let items = format!(
        "    parameter string p1 = \"\";\n    parameter string p100 = \"\";\n    parameter string \
         plong = \"\";\n    parameter string pdig = \"\";\n    parameter string pint = \"\";\n    \
         parameter string pfrac = \"\";\n    parameter string p64 = \"\";\n    integer i, got;\n    \
         integer ia[0:63];\n    real v;\n{}{}    analog begin\n        v = V(p, n);\n        o_n1 = \
         $sscanf(p1, \"%d\", o_i1);\n        o_n100 = $sscanf(p100, \"%s %d\", o_s100, \
         o_i100);\n        o_nlong = $sscanf(plong, \"%s %d %s\", o_slong, o_ilong, \
         o_tlong);\n        got = $sscanf(plong, \"%5s\", o_w);\n        o_ndig = $sscanf(pdig, \
         \"%g\", o_xdig);\n        o_nint = $sscanf(pint, \"%d\", o_iint) + $sscanf(pint, \"%d\", \
         o_xint);\n        o_nfrac = $sscanf(pfrac, \"%g\", o_xfrac);\n        o_n0 = $sscanf(p64, \
         \"1 2\");\n        o_n1d = $sscanf(p64, \"%d\", o_d1);\n        o_n8 = $sscanf(p64, \
         \"{}\"{});\n        o_sum8 = 0;\n        for (i = 0; i < 8; i = i + 1)\n            o_sum8 = \
         o_sum8 + (i + 1) * ia[i];\n        o_n64 = $sscanf(p64, \"{}\"{});\n        o_sum64 = \
         0;\n        for (i = 0; i < 64; i = i + 1)\n            o_sum64 = o_sum64 + (i + 1) * \
         ia[i];\n        o_nv = $sscanf(v > -1.0 ? plong : \"\", \"%*s %d\", o_iv);\n        I(p, n) \
         <+ v;\n    end\n",
        declare(&hand),
        outputs("string", &["o_s100", "o_slong"]),
        vec!["%d"; 8].join(" "),
        elems(8),
        vec!["%d"; 64].join(" "),
        elems(64),
    );
    let text = module("sc_lengths", &items);
    let word = "x".repeat(99990);
    let numbers: Vec<String> = (1..=64).map(|number| number.to_string()).collect();
    let values = [
        ("p1", "7".to_owned()),
        ("p100", "a".repeat(96) + " 123"),
        ("plong", format!("{word} 12345 end")),
        ("pdig", format!("1234{}e-99990", "0".repeat(99996))),
        ("pint", format!("1{}7", "0".repeat(99998))),
        ("pfrac", format!("0.{}123456789e99991", "0".repeat(99990))),
        ("p64", numbers.join(" ")),
    ];
    assert_eq!([values[0].1.len(), values[1].1.len(), values[2].1.len()], [1, 100, 100000]);
    let values = values.map(|(name, text)| {
        let text: &'static CStr = Box::leak(CString::new(text).unwrap().into_boxed_c_str());
        (name, text)
    });
    let (mut wrong, mut count) = (Vec::new(), 0);
    for (mode, (flag, ..)) in MODES.into_iter().enumerate() {
        let (libs, _) = load("sscanf_lengths", &text, mode)?;
        let desc = find(libs, "sc_lengths")?;
        let params = |model: &OsdiModel| {
            for (name, text) in values {
                model.set_str_param(desc.param_id(name), text);
            }
        };
        let mut dev = Device::new(desc, "xs", &params)?;
        dev.eval("xs", PLAIN, 0.25);
        let what = format!("sc_lengths{flag}");
        count += 2 + compare(&what, &dev, &hand, &mut wrong);
        same_long(&format!("{what}: o_s100"), dev.text("o_s100"), &"a".repeat(96), &mut wrong);
        same_long(&format!("{what}: o_slong"), dev.text("o_slong"), &word, &mut wrong);
    }
    report(&wrong, count);
    Ok(())
}

const OWN: &str = r#"    parameter string ps = "alpha beta";
    parameter string pa = "alpha";
    integer got;
    string t;
    analog begin
        got = $sscanf(ps, "%s %s", o_a, o_b);
        $sformat(o_y, "%s", pa);
        got = $sscanf("", "%m", o_m);
        $swrite(o_w, "%m");
        got = $sscanf(V(p, n) > 0.5 ? "high" : "low", "%s", o_v);
        $swrite(t, "n%g", V(p, n));
        got = $sscanf(t, "%s", o_x);
        I(p, n) <+ V(p, n);
    end
"#;

/// The library owns the text that `%s` gives, as it owns that of `$swrite`: the pointer
/// lies neither in the data of the instance nor in that of the model; equal texts are one
/// block, for two instances, for a text that is read again, and for a text of `$sformat`
/// with the same characters; a text stays as it is while 1000 others are read. `%m` gives
/// the text that `$swrite` gives at the same place. The string that is read may be a text
/// of `$swrite`.
pub fn owners() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    let names = ["o_a", "o_b", "o_y", "o_m", "o_w", "o_v", "o_x"];
    let text = module("sc_own", &(outputs("string", &names) + OWN));
    let (mut wrong, mut count) = (Vec::new(), 0);
    for (mode, (flag, ..)) in MODES.into_iter().enumerate() {
        let (libs, _) = load("sscanf_owners", &text, mode)?;
        let desc = find(libs, "sc_own")?;
        let what = format!("sc_own{flag}");
        // the set-up is named xs, the evaluations xa and xb
        let mut a = Device::new(desc, "xs", &no_params)?;
        let mut b = Device::new(desc, "xs", &no_params)?;
        a.eval("xa", PLAIN, 0.25);
        b.eval("xb", PLAIN, 0.25);
        let first = names.map(|name| a.text(name));
        let hand = ["alpha", "beta", "alpha", "xs", "xs", "low", "n0.25"];
        same(&format!("{what}: the texts"), &first, &hand, &mut wrong);
        let first_at = names.map(|name| a.at(name));
        let held = names.map(|name| a.held(name));
        same(&format!("{what}: in the data of the instance"), &held, &[false; 7], &mut wrong);
        same(
            &format!("{what}: one block for %s and $sformat"),
            &first_at[0],
            &first_at[2],
            &mut wrong,
        );
        same(
            &format!("{what}: one block for %m and $swrite"),
            &first_at[3],
            &first_at[4],
            &mut wrong,
        );
        same(
            &format!("{what}: the blocks of b"),
            &names.map(|name| b.at(name)),
            &first_at,
            &mut wrong,
        );

        // 1000 other texts
        for step in 1..=1000 {
            a.eval("xa", PLAIN, 0.001 * f64::from(step) + 1.0);
        }
        same(
            &format!("{what}: the last of 1000"),
            &[a.text("o_v"), a.text("o_x")],
            &["high", "n2"],
            &mut wrong,
        );
        same(&format!("{what}: the first texts"), &first, &hand, &mut wrong);
        same(
            &format!("{what}: the texts of b"),
            &names.map(|name| b.text(name)),
            &hand,
            &mut wrong,
        );
        a.eval("xa", PLAIN, 0.25);
        same(
            &format!("{what}: the texts again"),
            &names.map(|name| a.at(name)),
            &first_at,
            &mut wrong,
        );
        count += 9;
    }
    report(&wrong, count);
    Ok(())
}

/// Eight threads, each with an instance of its own, read the same fifty strings over and
/// over at the same time, each made by `$swrite` in the evaluation: every evaluation has its
/// values, and a text that `%s` gives is one block for all threads.
pub fn threads() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    const THREADS: usize = 8;
    const EVALS: usize = 4000;
    let decls =
        outputs("integer", &["o_n", "o_i"]) + &output("real", "o_x") + &output("string", "o_s");
    let text = module(
        "sc_threads",
        &(decls
            + "    string t;\n    analog begin\n        $swrite(t, \"w%.0f %.0f %.1f\", V(p, n), 3.0 \
               * V(p, n), 0.5 * V(p, n));\n        o_n = $sscanf(t, \"%s %d %g\", o_s, o_i, \
               o_x);\n        I(p, n) <+ V(p, n);\n    end\n"),
    );
    for (mode, (flag, ..)) in MODES.into_iter().enumerate() {
        let (libs, _) = load("sscanf_threads", &text, mode)?;
        let shared = Shared(find(libs, "sc_threads")?);
        let found: Vec<BTreeMap<usize, usize>> = thread::scope(|scope| {
            let running: Vec<_> = (0..THREADS)
                .map(|id| {
                    let shared = &shared;
                    scope.spawn(move || {
                        let Ok(mut dev) = Device::new(shared.desc(), "xt", &no_params) else {
                            panic!("thread {id}: the set-up fails")
                        };
                        // the number of a text, and where it is
                        let mut places = BTreeMap::new();
                        for step in 0..EVALS {
                            let n = (step * 7 + id) % 50;
                            dev.eval("xt", PLAIN, n as f64);
                            let found =
                                (dev.int("o_n"), dev.text("o_s"), dev.int("o_i"), dev.real("o_x"));
                            let hand = (3, format!("w{n}"), 3 * n as i32, 0.5 * n as f64);
                            assert_eq!((found.0, found.1.to_owned(), found.2, found.3), hand);
                            let at = dev.at("o_s");
                            assert_eq!(*places.entry(n).or_insert(at), at, "text {n} moved");
                        }
                        places
                    })
                })
                .collect();
            running.into_iter().map(|running| running.join().unwrap()).collect()
        });
        for places in &found {
            assert_eq!(places.len(), 50, "sc_threads{flag}");
            assert_eq!(places, &found[0], "sc_threads{flag}: one block for each text");
        }
    }
    Ok(())
}

/// A destination that nothing reads is not read into: the library of such a module has
/// neither the format nor the string of the call, the library of the same module with an
/// output variable as the destination has both (default optimization, with `-s` and
/// without). With `-O 0` the library of the first module is loaded and evaluated as well: no
/// symbol is missing.
pub fn unread() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    let stmts = "    integer got;\n    analog begin\n        got = $sscanf(\"qz31 unread\", \
                 \"qz%dzq\", i);\n        I(p, n) <+ V(p, n);\n    end\n";
    let unread = module("sc_unread", &format!("    integer i;\n{stmts}"));
    let read = module("sc_read", &format!("    (* desc = \"t\" *) integer i;\n{stmts}"));
    let has = |lib_file: &Utf8PathBuf, text: &[u8]| -> Result<bool> {
        let bytes = std::fs::read(lib_file)?;
        Ok(bytes.windows(text.len()).any(|window| window == text))
    };
    for (mode, (flag, _, unoptimized)) in MODES.into_iter().enumerate() {
        let (libs, lib_file) = load("sscanf_unread", &unread, mode)?;
        let desc = find(libs, "sc_unread")?;
        let mut dev = Device::new(desc, "xs", &no_params)?;
        assert_eq!(dev.eval("xs", PLAIN, 0.25), NONE, "sc_unread{flag}");
        if unoptimized {
            continue;
        }
        let found = [has(&lib_file, b"qz%dzq")?, has(&lib_file, b"qz31 unread")?];
        assert_eq!(found, [false; 2], "sc_unread{flag}: the format, the string");
        let (libs, lib_file) = load("sscanf_read", &read, mode)?;
        let desc = find(libs, "sc_read")?;
        let found = [has(&lib_file, b"qz%dzq")?, has(&lib_file, b"qz31 unread")?];
        assert_eq!(found, [true; 2], "sc_read{flag}: the format, the string");
        let mut dev = Device::new(desc, "xs", &no_params)?;
        dev.eval("xs", PLAIN, 0.25);
        assert_eq!(dev.int("i"), 31, "sc_read{flag}");
    }
    Ok(())
}

/// Locales of glibc, macOS and Windows whose decimal point is a comma
const COMMA_LOCALES: &[&str] = &[
    "de_DE.UTF-8",
    "de_DE.utf8",
    "de_DE",
    "fr_FR.UTF-8",
    "fr_FR.utf8",
    "it_IT.UTF-8",
    "es_ES.UTF-8",
    "nl_NL.UTF-8",
    "pt_BR.UTF-8",
    "ru_RU.UTF-8",
    "sv_SE.UTF-8",
    "German_Germany.1252",
];

/// The private locale that `localedef` makes where the machine has none of
/// [`COMMA_LOCALES`]: its source, its character map and its name
const PRIVATE_LOCALE: (&str, &str, &str) = ("de_DE", "UTF-8", "de_DE.UTF-8");

/// What the C library makes of 1.5 under the locale of the process: the text of `%g` and
/// the number that `%lg` reads from `1.5`
fn c_library() -> (String, f64) {
    let mut shown = [0u8; 16];
    let mut read = 0.0f64;
    // SAFETY: the block has 16 bytes, and the formats have one conversion each
    unsafe {
        libc::snprintf(shown.as_mut_ptr() as *mut c_char, shown.len(), c"%g".as_ptr(), 1.5f64);
        libc::sscanf(c"1.5".as_ptr(), c"%lg".as_ptr(), &mut read as *mut f64);
        (CStr::from_ptr(shown.as_ptr() as *const c_char).to_string_lossy().into_owned(), read)
    }
}

/// The name of the locale of the process
fn locale_name() -> CString {
    // SAFETY: the tests of this file run one after the other in one thread, and the text
    // is copied before the next call
    unsafe { CStr::from_ptr(libc::setlocale(libc::LC_ALL, std::ptr::null())).to_owned() }
}

/// The locale of the process, what the C library makes of 1.5 under it, and `LOCPATH`
type LocaleState = (CString, (String, f64), Option<OsString>);

/// The state that the tests behind this one must find again
fn locale_state() -> LocaleState {
    (locale_name(), c_library(), std::env::var_os("LOCPATH"))
}

/// Puts the locale of the process and `LOCPATH` back when it is dropped, removes the folder
/// of the private locale, and checks that all of it is as before the test
struct Locale {
    before: LocaleState,
    /// The folder of the private locale, if the test made one
    folder: Option<PathBuf>,
}

impl Drop for Locale {
    fn drop(&mut self) {
        // SAFETY: the tests run one after the other in the main thread, and this one starts
        // no thread
        unsafe {
            libc::setlocale(libc::LC_ALL, self.before.0.as_ptr());
            if std::env::var_os("LOCPATH") != self.before.2 {
                match &self.before.2 {
                    Some(value) => std::env::set_var("LOCPATH", value),
                    None => std::env::remove_var("LOCPATH"),
                }
            }
        }
        let folder = match &self.folder {
            Some(folder) => {
                let _ = std::fs::remove_dir_all(folder);
                if folder.exists() {
                    "NOT removed"
                } else {
                    "removed"
                }
            }
            None => "not made",
        };

        // the tests behind this one see what the process had before
        let now = locale_state();
        let (name, (shown, read), locpath) = &now;
        let (name0, (shown0, read0), locpath0) = &self.before;
        let state = format!(
            "the locale of the process is {name:?} (before the test: {name0:?}), LOCPATH is \
             {locpath:?} ({locpath0:?}), the C library shows 1.5 as {shown} ({shown0}) and \
             reads \"1.5\" as {read} ({read0}), the folder of the private locale is {folder}"
        );
        if now == self.before && folder != "NOT removed" {
            eprintln!("sscanf_locale: put back: {state}");
        } else if thread::panicking() {
            // a second panic would end the process and hide the first one
            eprintln!("sscanf_locale: NOT PUT BACK: {state}");
        } else {
            panic!("sscanf_locale: NOT PUT BACK: {state}");
        }
    }
}

/// Makes the first locale of `names` that the machine has and whose decimal point is a
/// comma the locale of the process
fn set_comma_locale<'a>(names: &[&'a str]) -> Option<&'a str> {
    for name in names {
        let wanted = CString::new(*name).unwrap();
        // SAFETY: as in `Locale::drop`; the point is read before the next call
        unsafe {
            if libc::setlocale(libc::LC_ALL, wanted.as_ptr()).is_null() {
                continue;
            }
            let point = CStr::from_ptr((*libc::localeconv()).decimal_point);
            if point.to_bytes() == b"," {
                return Some(name);
            }
        }
    }
    None
}

/// Gives the process a locale whose decimal point is a comma: the first of
/// [`COMMA_LOCALES`] that the machine has, else [`PRIVATE_LOCALE`], which `localedef` makes
/// in a folder of its own under the folder of temporary files and which is found through
/// `LOCPATH`. The guard puts everything back. `Err` says why there is no such locale;
/// everything is put back by then.
fn comma_locale() -> std::result::Result<(String, Locale), String> {
    let mut back = Locale { before: locale_state(), folder: None };
    if let Some(name) = set_comma_locale(COMMA_LOCALES) {
        return Ok((format!("{name} (of the machine)"), back));
    }

    let (source, charmap, name) = PRIVATE_LOCALE;
    let folder = std::env::temp_dir().join(format!("openvaf_sscanf_locale_{}", std::process::id()));
    back.folder = Some(folder.clone());
    std::fs::create_dir_all(&folder).map_err(|err| format!("{}: {err}", folder.display()))?;
    let made = Command::new("localedef")
        .args(["-i", source, "-f", charmap])
        .arg(folder.join(name))
        .output()
        .map_err(|err| format!("localedef could not be run: {err}"))?;
    // localedef gives 1 where it warned and made the locale: the files decide
    if !folder.join(name).join("LC_NUMERIC").is_file() {
        return Err(format!(
            "localedef -i {source} -f {charmap} made no locale ({}): {}",
            made.status,
            String::from_utf8_lossy(&made.stderr).trim()
        ));
    }
    // SAFETY: as in `Locale::drop`
    unsafe { std::env::set_var("LOCPATH", &folder) };
    match set_comma_locale(&[name]) {
        Some(name) => {
            Ok((format!("{name} (private: made by localedef, found through LOCPATH)"), back))
        }
        None => Err(format!(
            "the locale {name} that localedef made in {} is not found through LOCPATH, or its \
             decimal point is no comma",
            folder.display()
        )),
    }
}

/// The numbers that are read do not depend on the locale of the process. Under a locale
/// whose decimal point is a comma (the C library shows 1.5 as `1,5` there and reads `1.5`
/// as 1) `1.5` is 1.5 and `2,5` is 2, where the instance is set up and in the evaluation.
/// The locale is one of the machine or, where it has none, a private one that `localedef`
/// makes for the time of the test; the test says which, and it says so where there is
/// neither. Behind the test the locale of the process and `LOCPATH` are what they were.
pub fn locale() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    let hand = [
        ("o_n", Int(4)),
        ("o_x", Real(1.5)),
        ("o_y", Real(2.0)),
        ("o_r", Real(1500.0)),
        ("o_i", Int(3)),
        ("o_nv", Int(2)),
        ("o_xv", Real(0.25)),
        ("o_yv", Real(1e-3)),
    ];
    let items = format!(
        "    parameter string ps = \"1.5 2,5\";\n{}    analog begin\n        o_n = $sscanf(ps, \
         \"%g %g\", o_x, o_y) + $sscanf(\"1.5k 2.5\", \"%r %f\", o_r, o_i);\n        o_nv = \
         $sscanf(V(p, n) > -1.0 ? \"0.25 1.0e-3\" : \"\", \"%g %e\", o_xv, o_yv);\n        I(p, n) \
         <+ V(p, n);\n    end\n",
        declare(&hand)
    );
    let text = module("sc_locale", &items);
    let mut loaded = Vec::new();
    for (mode, (flag, ..)) in MODES.into_iter().enumerate() {
        loaded.push((flag, find(load("sscanf_locale", &text, mode)?.0, "sc_locale")?));
    }

    let (name, _back) = match comma_locale() {
        Ok(found) => found,
        Err(why) => {
            eprintln!(
                "sscanf_locale: SKIPPED, this machine has no locale with a decimal comma \
                 (looked for {}), and a private one could not be made: {why}",
                COMMA_LOCALES.join(", ")
            );
            return Ok(());
        }
    };
    // the C library writes and reads a comma now
    let (seen, read) = c_library();
    eprintln!("sscanf_locale: under the locale {name} the C library shows 1.5 as {seen} and reads \"1.5\" as {read}");
    assert_eq!((seen.as_str(), read), ("1,5", 1.0), "the locale {name} of the process");
    let (mut wrong, mut count) = (Vec::new(), 0);
    for (flag, desc) in loaded {
        let mut dev = Device::new(desc, "xs", &no_params)?;
        dev.eval("xs", PLAIN, 0.25);
        let what = format!("sc_locale{flag}, {name}");
        count += compare(&what, &dev, &hand, &mut wrong);
    }
    report(&wrong, count);
    Ok(())
}

/// A use: a string parameter with two settings, `"vdd=1.8 temp=27"`, read by
/// `"vdd=%g temp=%d"` into two variables that a contribution reads. The current and its
/// derivative, as the mock simulator loads them, for four values of the parameter: the
/// default, another, one whose second number is no number, and one that does not match.
pub fn supply() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    let text = module(
        "sc_supply",
        "    parameter string spec = \"vdd=1.8 temp=27\";\n    real vdd;\n    integer temp;\n    (* \
         desc = \"t\" *) integer got;\n    analog begin\n        vdd = 0.0;\n        temp = \
         0;\n        got = $sscanf(spec, \"vdd=%g temp=%d\", vdd, temp);\n        I(p, n) <+ vdd * \
         V(p, n) + 1m * temp;\n    end\n",
    );
    // the parameter, the value of the call, the current at 0.25 V and its derivative
    let cases: [(Option<&'static CStr>, i32, f64, f64); 4] = [
        (None, 2, 0.477, 1.8),
        (Some(c"vdd=3.3 temp=-40"), 2, 0.785, 3.3),
        (Some(c"vdd=2.5 temp=hot"), 1, 0.625, 2.5),
        (Some(c"supply 5"), 0, 0.0, 0.0),
    ];
    let (mut wrong, mut count) = (Vec::new(), 0);
    for (mode, (flag, ..)) in MODES.into_iter().enumerate() {
        let (libs, _) = load("sscanf_supply", &text, mode)?;
        let desc = find(libs, "sc_supply")?;
        for (spec, got, current, derivative) in cases {
            let params = |model: &OsdiModel| {
                if let Some(spec) = spec {
                    model.set_str_param(desc.param_id("spec"), spec);
                }
            };
            let mut dev = Device::new(desc, "xs", &params)?;
            for _ in 0..2 {
                dev.eval("xs", PLAIN, 0.25);
                dev.instance.load_dae(&dev.model, &mut dev.sim);
                let found = (dev.sim.read_residual("p").0, dev.sim.read_jacobian("p", "p").0);
                let close =
                    (found.0 - current).abs() <= 1e-12 && (found.1 - derivative).abs() <= 1e-12;
                let what = format!("sc_supply{flag}, {spec:?}");
                same(&format!("{what}: the value"), &dev.int("got"), &got, &mut wrong);
                if !close {
                    wrong.push(format!(
                        "{what}:\n   found {found:?}\n by hand {:?}",
                        (current, derivative)
                    ));
                }
                count += 2;
            }
        }
    }
    report(&wrong, count);
    Ok(())
}
