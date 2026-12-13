//! The operators of strings (Verilog-AMS 2023, 3.3, Table 3-3) and the conditional operator
//! with strings (4.2.12).
//!
//! "If expression1 evaluates to false (0), then expression3 is evaluated and used as the
//! result of the conditional expression. If expression1 evaluates to true (any value other
//! than zero (0)), then expression2 is evaluated and used as the result." (4.2.12): the two
//! values can be strings, and the result is one ([`conditional`]).
//!
//! "Comparison. Relational operators return 1 if the corresponding condition is true using
//! the lexicographical ordering of the two strings Str1 and Str2. Both operands can be of
//! type string, or one of them can be a string literal which is implicitly converted to a
//! string type for the comparison." (Table 3-3, `<`, `<=`, `>` and `>=`) ([`ordering`]).
//!
//! "All "\0" characters in the string literal are ignored (i.e., removed from the string)."
//! (3.3, with the example `string s1 = "hello\0world"; // sets s1 to "helloworld"`)
//! ([`nul_in_a_literal`]).

use std::ffi::CStr;
use std::panic::{catch_unwind, AssertUnwindSafe};

use camino::Utf8PathBuf;
use mini_harness::Result;

use crate::load::{osdi_str, EvalFlags, OsdiDescriptor};
use crate::{compile_and_load_modules, compiles};

/// `st(a, b)` with the statements that give `y` its value: 1 mS times `y` from a to b
fn src(stmts: &str) -> String {
    format!(
        r#"`include "disciplines.vams"
module st(a, b);
    inout a, b;
    electrical a, b;
    parameter integer sel = 1;
    parameter string name = "abc";
    parameter string other = "abd";
    parameter real pd = (name < "b") ? 2.0 : 5.0;
    parameter string dflt = sel > 0 ? name : "none";
    (* desc = "y" *) real y;
    string s, t;
    analog function string pick;
        input k, x, z;
        integer k;
        string x, z;
        pick = k ? x : z;
    endfunction
    analog function real ord;
        input x, z;
        string x, z;
        ord = (x < z) - (x > z);
    endfunction
    analog begin
        y = 0.0;
        s = "";
        t = "var";
        {stmts}
        I(a, b) <+ 1m * y * V(a, b);
    end
endmodule
"#
    )
}

/// The parameters of a netlist: `sel`, `name`, `other`, and the voltage of a
type Set = (i32, &'static CStr, &'static CStr, f64);

const SETS: [Set; 12] = [
    (1, c"abc", c"abd", 0.75),
    (0, c"abc", c"abd", 0.25),
    (2, c"abc", c"abc", -0.5),
    (-1, c"b", c"abc", 1.5),
    (3, c"", c"a", 0.5),
    (1, c"abc", c"ab", 0.6),
    (0, c"ABC", c"abc", 2.0),
    (2, c"one", c"zero", 0.0),
    (1, c"a b", c"a", 0.51),
    (0, c"zz", c"z{", 3.0),
    // a character that is not ASCII: its bytes count as values above 127, after every letter
    (1, c"\xc3\xa9", c"z", 0.3),
    // the last of 64 characters differs
    (
        2,
        c"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaab",
        c"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
        -1.25,
    ),
];

fn text(val: &CStr) -> &str {
    val.to_str().unwrap()
}

/// The value of `y`, by the statements as they are written
type Value = Box<dyn Fn(i32, &str, &str, f64) -> f64>;

/// Compiles `st` with each of the statements, with `-s` and without, and compares `y`, the
/// current and its derivative for every set of parameters; `refused` does not compile
fn check(test: &str, cases: &[(&str, Value)], refused: &[&str]) -> Result<()> {
    let mut differences: Vec<String> = Vec::new();
    for compact in [true, false] {
        for (k, (stmts, value)) in cases.iter().enumerate() {
            let root_file = Utf8PathBuf::try_from(std::env::temp_dir())?
                .join(format!("openvaf_strings_{test}_{compact}_{k}.va"));
            std::fs::write(&root_file, src(stmts))?;
            let compiled =
                catch_unwind(AssertUnwindSafe(|| compile_and_load_modules(&root_file, compact)));
            let Ok(libs) = compiled else {
                differences.push(format!("compact={compact} {stmts}: does not compile"));
                continue;
            };
            let desc: &OsdiDescriptor =
                libs.iter().find(|desc| unsafe { osdi_str(desc.name) } == "st").unwrap();
            for &(sel, name, other, v) in &SETS {
                let model = desc.new_model();
                model.set_int_param(desc.param_id("sel"), sel);
                model.set_str_param(desc.param_id("name"), name);
                model.set_str_param(desc.param_id("other"), other);
                model.process_params()?;
                let mut instance = model.new_instance();
                let mut sim = instance.mock_simulation(&model, desc.num_terminals, 300.0)?;
                sim.set_voltage("a", v);
                sim.set_voltage("b", 0.0);
                instance.eval(&model, &mut sim, EvalFlags::ANALYSIS_DC | EvalFlags::CALC_OP);
                instance.load_dae(&model, &mut sim);
                let y_exp = value(sel, text(name), text(other), v);
                let y = instance.real_opvar(&model, desc.opvar_id("y"));
                let i = sim.read_residual("a").0;
                let slope = sim.read_jacobian_entry("a", "a").map_or(0.0, |entry| entry.0);
                let what = format!(
                    "compact={compact} {stmts} sel={sel} name={name:?} other={other:?} v={v}"
                );
                if y != y_exp {
                    differences.push(format!("{what}: y is {y}, expected {y_exp}"));
                } else if (i - 1e-3 * y_exp * v).abs() > 1e-15 {
                    differences.push(format!("{what}: {i:e} A, expected {:e} A", 1e-3 * y_exp * v));
                } else if (slope - 1e-3 * y_exp).abs() > 1e-15 {
                    differences.push(format!(
                        "{what}: the slope is {slope:e} S, expected {:e} S",
                        1e-3 * y_exp
                    ));
                }
            }
        }
        for (k, stmts) in refused.iter().enumerate() {
            let root_file = Utf8PathBuf::try_from(std::env::temp_dir())?
                .join(format!("openvaf_strings_{test}_errors_{compact}_{k}.va"));
            std::fs::write(&root_file, src(stmts))?;
            if compiles(&root_file, compact) {
                differences.push(format!("compact={compact} {stmts}: compiles"));
            }
        }
    }
    assert!(
        differences.is_empty(),
        "{} differences:\n{}",
        differences.len(),
        differences.join("\n")
    );
    Ok(())
}

fn flag(cond: bool) -> f64 {
    if cond {
        1.0
    } else {
        0.0
    }
}

/// `sel ? "one" : "zero"`: a conditional operator whose two values are strings.
///
/// Before, it was an error (`typed mismatch invalid function arguments`, with "expected
/// integer value, real value or integer value").
pub fn conditional() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    let cases: Vec<(&str, Value)> = vec![
        // two literals, by a parameter
        (
            "s = sel ? \"one\" : \"zero\"; y = (s == \"one\") ? 1.0 : 2.0;",
            Box::new(|sel, _, _, _| if sel != 0 { 1.0 } else { 2.0 }),
        ),
        // two parameters
        (
            "s = sel > 0 ? name : other; y = (s == \"abc\") ? 1.0 : 2.0;",
            Box::new(
                |sel, name, other, _| {
                    if (if sel > 0 { name } else { other }) == "abc" {
                        1.0
                    } else {
                        2.0
                    }
                },
            ),
        ),
        // by a voltage: known in the evaluation only; a parameter, a literal
        (
            "s = V(a, b) > 0.5 ? name : \"lit\"; y = (s == \"lit\") ? 4.0 : 3.0;",
            Box::new(
                |_, name, _, v| {
                    if (if v > 0.5 { name } else { "lit" }) == "lit" {
                        4.0
                    } else {
                        3.0
                    }
                },
            ),
        ),
        // a variable and a literal; the variable that is assigned in an arm
        (
            "s = sel ? t : \"lit\"; s = sel > 1 ? s : name; y = (s == \"var\") + 2 * (s == name);",
            Box::new(|sel, name, _, _| {
                let s = if sel != 0 { "var" } else { "lit" };
                let s = if sel > 1 { s } else { name };
                flag(s == "var") + 2.0 * flag(s == name)
            }),
        ),
        // one in an arm of another
        (
            "s = sel == 0 ? \"zero\" : sel == 1 ? \"one\" : sel == 2 ? name : other; y = (s == \
             \"zero\") + 2 * (s == \"one\") + 4 * (s == name) + 8 * (s == other);",
            Box::new(|sel, name, other, _| {
                let s = match sel {
                    0 => "zero",
                    1 => "one",
                    2 => name,
                    _ => other,
                };
                flag(s == "zero")
                    + 2.0 * flag(s == "one")
                    + 4.0 * flag(s == name)
                    + 8.0 * flag(s == other)
            }),
        ),
        // as an operand of a comparison, and as the expression of a case
        (
            "y = ((sel ? name : other) == \"abc\") ? 1.0 : 2.0;",
            Box::new(
                |sel, name, other, _| {
                    if (if sel != 0 { name } else { other }) == "abc" {
                        1.0
                    } else {
                        2.0
                    }
                },
            ),
        ),
        (
            "case (sel ? name : other) \"abc\": y = 1.0; \"abd\", \"ab\": y = 2.0; default: y = \
             3.0; endcase",
            Box::new(|sel, name, other, _| match if sel != 0 { name } else { other } {
                "abc" => 1.0,
                "abd" | "ab" => 2.0,
                _ => 3.0,
            }),
        ),
        // the value of a function, and an argument of one
        (
            "s = pick(sel, name, other); t = pick(1, sel ? other : name, \"x\"); y = (s == \
             name) + 2 * (t == other);",
            Box::new(|sel, name, other, _| {
                let s = if sel != 0 { name } else { other };
                let t = if sel != 0 { other } else { name };
                flag(s == name) + 2.0 * flag(t == other)
            }),
        ),
        // an argument of a display task
        ("$strobe(\"%s\", sel ? \"on\" : \"off\"); y = 1.0;", Box::new(|_, _, _, _| 1.0)),
        // the default of a string parameter, which the set-up of the model computes
        (
            "y = (dflt == name) + 2 * (dflt == \"none\");",
            Box::new(|sel, name, _, _| {
                let dflt = if sel > 0 { name } else { "none" };
                flag(dflt == name) + 2.0 * flag(dflt == "none")
            }),
        ),
    ];
    // a string and a number are no pair, and a string is no number
    let refused = [
        "s = sel ? \"a\" : 1;",
        "s = sel ? 1.5 : name;",
        "y = sel ? \"a\" : \"b\";",
        "s = name ? \"a\" : \"b\";",
    ];
    check("conditional", &cases, &refused)
}

/// `name < other`, `<=`, `>`, `>=`: the order of two strings, that of their characters.
///
/// Before, each was an error (`typed mismatch invalid function arguments`).
pub fn ordering() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    let cases: Vec<(&str, Value)> = vec![
        // two parameters
        (
            "y = (name < other) + 2 * (name <= other) + 4 * (name > other) + 8 * (name >= other);",
            Box::new(|_, name, other, _| {
                flag(name < other)
                    + 2.0 * flag(name <= other)
                    + 4.0 * flag(name > other)
                    + 8.0 * flag(name >= other)
            }),
        ),
        // a parameter and a literal, on either side
        (
            "y = (name < \"abd\") + 2 * (\"abc\" <= name) + 4 * (name > \"\") + 8 * (\"b\" >= name);",
            Box::new(|_, name, _, _| {
                flag(name < "abd")
                    + 2.0 * flag("abc" <= name)
                    + 4.0 * flag(name > "")
                    + 8.0 * flag("b" >= name)
            }),
        ),
        // two literals: known when the module is compiled
        (
            "y = (\"abc\" < \"abd\") + 2 * (\"abc\" <= \"abc\") + 4 * (\"b\" > \"abc\") + 8 * (\"\" \
             >= \"a\") + 16 * (\"ab\" < \"abc\") + 32 * (\"Z\" < \"a\");",
            Box::new(|_, _, _, _| 1.0 + 2.0 + 4.0 + 0.0 + 16.0 + 32.0),
        ),
        // a variable, and the value of a conditional operator
        (
            "s = sel ? name : other; y = (s < t) + 2 * (t <= s) + 4 * ((sel ? other : name) > s);",
            Box::new(|sel, name, other, _| {
                let s = if sel != 0 { name } else { other };
                let u = if sel != 0 { other } else { name };
                flag(s < "var") + 2.0 * flag("var" <= s) + 4.0 * flag(u > s)
            }),
        ),
        // as a condition
        (
            "if (name < other) y = 1.0; else if (name > other) y = 2.0; else y = 3.0;",
            Box::new(|_, name, other, _| {
                if name < other {
                    1.0
                } else if name > other {
                    2.0
                } else {
                    3.0
                }
            }),
        ),
        // two constants that reach the comparison through variables, in one arm of a
        // condition: the compiler knows both and cannot tell their order, the module does
        ("s = \"abc\"; if (sel) y = s < t; else y = 3.0;", Box::new(|sel, _, _, _| {
            if sel != 0 {
                1.0
            } else {
                3.0
            }
        })),
        (
            "s = \"b\"; if (sel > 0) y = (s > \"abc\") + 2 * (t >= \"var\") + 4 * (s <= t) + 8 * \
             (t < s);",
            Box::new(|sel, _, _, _| if sel > 0 { 7.0 } else { 0.0 }),
        ),
        // the default of a parameter, which the set-up of the model computes
        ("y = pd;", Box::new(|_, name, _, _| if name < "b" { 2.0 } else { 5.0 })),
        // in an analog function, and as the argument of one
        (
            "y = ord(name, other) + 3 * ord(\"abc\", name) + 9 * ord(t, t);",
            Box::new(|_, name, other, _| {
                let ord = |x: &str, z: &str| flag(x < z) - flag(x > z);
                ord(name, other) + 3.0 * ord("abc", name) + 9.0 * ord("var", "var")
            }),
        ),
        (
            "s = pick(name < other, name, other); y = (s == name) + 2 * (s == other);",
            Box::new(|_, name, other, _| {
                let s = if name < other { name } else { other };
                flag(s == name) + 2.0 * flag(s == other)
            }),
        ),
        // as before: equality
        (
            "y = (name == other) + 2 * (name != other) + 4 * (name == \"abc\");",
            Box::new(|_, name, other, _| {
                flag(name == other) + 2.0 * flag(name != other) + 4.0 * flag(name == "abc")
            }),
        ),
    ];
    // a string and a number have no order
    let refused = ["y = name < 1;", "y = 1.5 >= other;", "y = name < sel;"];
    check("ordering", &cases, &refused)
}

/// `"hello\0world"` is `helloworld`: a `\0` in a string literal is no character of the string.
///
/// Before, the character stayed in the literal. The compiler compared the whole text and
/// the compiled module the text up to that character: `s = "ab\0cd";` was equal neither to
/// `"abcd"` nor to `"ab"` where the compiler knew `s`, and equal to `"ab"` where it did not.
pub fn nul_in_a_literal() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    let cases: Vec<(&str, Value)> = vec![
        // known when the module is compiled
        (
            "s = \"ab\\0cd\"; y = (s == \"abcd\") + 2 * (s == \"ab\") + 4 * (\"\\0\" == \"\") + 8 * \
             (\"x\\000y\" == \"xy\") + 16 * (\"hello\\0world\" == \"helloworld\");",
            Box::new(|_, _, _, _| 1.0 + 4.0 + 8.0 + 16.0),
        ),
        // known when the module runs
        (
            "s = sel ? \"ab\\0cd\" : name; y = (s == \"abcd\") + 2 * (s == \"ab\") + 4 * (s == name);",
            Box::new(|sel, name, _, _| {
                let s = if sel != 0 { "abcd" } else { name };
                flag(s == "abcd") + 2.0 * flag(s == "ab") + 4.0 * flag(s == name)
            }),
        ),
        // in the order of two strings
        (
            "y = (name < \"ab\\0c\") + 2 * (name > \"ab\\00\") + 4 * (other >= \"\\000abd\");",
            Box::new(|_, name, other, _| {
                flag(name < "abc") + 2.0 * flag(name > "ab") + 4.0 * flag(other >= "abd")
            }),
        ),
    ];
    check("nul", &cases, &[])
}
