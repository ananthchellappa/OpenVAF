//! Two forms of parameter declarations that compiled and that are errors of the source:
//!
//! - a parameter with a declared type whose value or range reads its own alias ("The
//!   alias_identifier shall not occur anywhere else in the module", Verilog-AMS 2023,
//!   3.4.7): the value read the parameter itself, which has no value before its own
//!   declaration. Without a declared type it was an error already;
//! - a range of values whose two bounds are numbers of which the first one is above the
//!   second ("The first expression in the range shall be numerically smaller than the
//!   second expression in the range.", 3.4.2): no value is in such a range.
//!
//! The compiler is run on each text in three modes, with LF and with CRLF line ends: it
//! ends with the error and the exit code of a source that is refused, and writes no
//! library. The forms around them that are valid compile as they did.

mod refused_forms;

use std::path::{Path, PathBuf};

use refused_forms::{compile, compiles, marked_at, refused, refused_with, MODES};

fn dir() -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("parameter_refused_forms");
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

const REVERSED: &str = "the first bound of the range is above the second";

fn own_alias(name: &str, alias: &str) -> String {
    format!("definition of '{name}' references its own alias '{alias}'")
}

/// A module with the declarations `items` from its line 5
fn with_items(items: &str) -> String {
    format!(
        "`include \"disciplines.vams\"\n\
         module m(a, b);\n    \
         inout a, b;\n    \
         electrical a, b;\n\
         {items}    \
         analog I(a, b) <+ V(a, b) * p;\n\
         endmodule\n"
    )
}

/// The range that is refused is the last one of each declaration
#[test]
fn range_with_the_first_bound_above_the_second() {
    for (name, parameter) in [
        ("range_real", "parameter real p = 1.5 from [2:1];"),
        ("range_integer", "parameter integer p = 1 from [2:1];"),
        ("range_negative", "parameter real p = -1.5 from [-1:-2];"),
        ("range_open", "parameter real p = 1.5 from (2.5:1);"),
        ("range_half_open", "parameter real p = 1.5 from [1e3:1.0);"),
        ("range_exclude", "parameter real p = 1.5 exclude [3:2];"),
        ("range_exclude_integer", "parameter integer p = 1 exclude (3:2);"),
        ("range_behind_a_range", "parameter real p = 1.5 from [0:10] exclude [5:4];"),
        ("range_untyped", "parameter p = 1.5 from [2:1];"),
        ("range_scale_factors", "parameter real p = 1.5 from [1k:1m];"),
        ("range_signs", "parameter real p = 1.5 from [+2:-1];"),
    ] {
        let column = 5 + parameter.rfind(['[', '(']).unwrap();
        refused(name, &with_items(&format!("    {parameter}\n")), &[REVERSED], 5, column);
    }
}

#[test]
fn two_ranges_with_the_first_bound_above_the_second() {
    let items = "    parameter real p = 1.5 from [2:1] exclude [4:3];\n";
    refused("range_two", &with_items(items), &[REVERSED, REVERSED], 5, 33);
    let items =
        "    parameter real p = 1.5 from [2:1], q = 2.5 from [1:2], r = 3.5 exclude (9:8);\n";
    refused("range_two_parameters", &with_items(items), &[REVERSED, REVERSED], 5, 33);
}

/// The text of a macro and an included file
#[test]
fn range_from_a_macro_or_a_file() {
    let items = "    parameter real p = 1.5 from `RANGE;\n";
    let text = format!("`define RANGE [2:1]\n{}", with_items(items));
    refused_with("range_macro", &text, &[], &[REVERSED], None);
    let text = with_items("`include \"range.inc\"\n");
    let included = [("range.inc", "    parameter real p = 1.5 from [2:1];\n")];
    refused_with("range_include", &text, &included, &[REVERSED], Some(("range.inc", 1, 33)));
}

/// The first bound below the second, equal bounds, bounds that are no numbers (which are
/// not compared), and the range of an array, which is no range of values
#[test]
fn range_with_the_first_bound_below_the_second() {
    let items = "    parameter integer lo = 1;\n    \
                 parameter integer hi = 2;\n    \
                 parameter real p = 1.5 from [1:2];\n    \
                 parameter integer v2 = 9 from [9:9];\n    \
                 parameter real v3 = 0.0 from (-1:1);\n    \
                 parameter integer v4 = -1 from [-2:-1];\n    \
                 parameter real v5 = 1.0 from [0:inf);\n    \
                 parameter real v6 = 1.0 from (-inf:inf);\n    \
                 parameter real v7 = 1.5 exclude 3;\n    \
                 parameter real v8 = 1.5 from [0:10] exclude (2:3) exclude 5;\n    \
                 parameter real v9 = 1.0 from (1:1);\n    \
                 parameter real v10 = 1.5 from [lo:hi];\n    \
                 parameter real v11 = 1.5 from [hi:lo];\n    \
                 parameter real v12 = 1.5 from [2 - 1:1 + 1];\n    \
                 parameter real v13 = 1.5 from [1 + 1:2 - 1];\n    \
                 parameter real v14 = 1.5 from [(2):(1)];\n    \
                 parameter real v15 = 1.0 from [inf:0];\n    \
                 real w[3:0];\n";
    compiles("range_valid", &with_items(items), &[]);
}

/// A range of a string parameter has its own error, and no second one
#[test]
fn range_of_a_string_parameter() {
    let items = "    parameter string s = \"a\" from [2:1];\n    parameter real p = 1.0;\n";
    for mode in MODES {
        let (stderr, code, written) = compile("range_string", &with_items(items), &[], mode);
        let what = format!("{mode:?}: {stderr}");
        assert_eq!(code, Some(65), "{what}");
        assert!(stderr.contains("error: non-numeric parameter 's' has range bounds"), "{what}");
        assert!(!stderr.contains(REVERSED), "{what}");
        assert!(!written, "{what}: a library was written");
    }
}

#[test]
fn parameter_reads_its_own_alias() {
    let alias = "    aliasparam al = p;\n";
    for (name, parameter, column) in [
        ("alias_real", "parameter real p = al;", 24),
        ("alias_sum", "parameter real p = 2.0 * al + 1.5;", 30),
        ("alias_integer", "parameter integer p = al;", 27),
        ("alias_range", "parameter real p = 1.5 from [0:al];", 36),
        ("alias_exclude", "parameter real p = 1.5 exclude al;", 36),
        ("alias_given", "parameter real p = $param_given(al) ? 1.0 : 2.0;", 37),
        ("alias_path", "parameter real p = m.al;", 24),
    ] {
        let items = format!("    {parameter}\n{alias}");
        refused(name, &with_items(&items), &[&own_alias("p", "al")], 5, column);
    }
    // the alias is declared in front of the parameter
    let items = format!("{alias}    parameter real p = al;\n");
    refused("alias_before", &with_items(&items), &[&own_alias("p", "al")], 6, 24);
    // a string
    let items =
        "    parameter string s = al;\n    aliasparam al = s;\n    parameter real p = 1.0;\n";
    refused("alias_string", &with_items(items), &[&own_alias("s", "al")], 5, 26);
}

/// An alias of an alias of the parameter is its alias, and so are two aliases
#[test]
fn parameter_reads_an_alias_of_its_own_alias() {
    let chain = "    aliasparam al = bl;\n    aliasparam bl = p;\n";
    let items = format!("    parameter real p = al;\n{chain}");
    refused("alias_chain", &with_items(&items), &[&own_alias("p", "al")], 5, 24);
    let items = format!("    parameter real p = bl;\n{chain}");
    refused("alias_chain_end", &with_items(&items), &[&own_alias("p", "bl")], 5, 24);
    let items = "    parameter real p = al + bl;\n    aliasparam al = p;\n    aliasparam bl = p;\n";
    let errors = [own_alias("p", "al"), own_alias("p", "bl")];
    refused("alias_two", &with_items(items), &[&errors[0], &errors[1]], 5, 24);
}

/// The text of a macro and an included file
#[test]
fn own_alias_from_a_macro_or_a_file() {
    let error = own_alias("p", "al");
    let items = "    parameter real p = `VALUE;\n    aliasparam al = p;\n";
    let text = format!("`define VALUE al\n{}", with_items(items));
    refused_with("alias_macro", &text, &[], &[&error], None);
    let text = with_items("`include \"alias.inc\"\n");
    let included = [("alias.inc", "    parameter real p = al;\n    aliasparam al = p;\n")];
    refused_with("alias_include", &text, &included, &[&error], Some(("alias.inc", 1, 24)));
}

/// The alias of another parameter, which is declared before, is read as that parameter:
/// in the value and in the range, also of a parameter that has an alias itself
#[test]
fn parameter_reads_the_alias_of_another_parameter() {
    let items = "    parameter real q = 1.5;\n    \
                 aliasparam aq = q;\n    \
                 parameter real p = aq * 2.0;\n    \
                 parameter real r = 1.0 from [0:aq];\n    \
                 aliasparam ap = p;\n    \
                 aliasparam ar = r;\n";
    compiles("alias_other", &with_items(items), &[]);
}

/// The same number in two spellings, with a scale factor and with an exponent, may be
/// two values that differ in their last place (`3n` is 3.0000000000000004e-9): such
/// bounds are equal, in whichever order they stand
#[test]
fn range_with_equal_bounds_in_two_spellings() {
    let items = "    parameter real p = 3n from [3n:3e-9];\n    \
                 parameter real v2 = 3n from (3n:3e-9);\n    \
                 parameter real v3 = 1.0 exclude [3n:3e-9];\n    \
                 parameter real v4 = 9m from [9m:9e-3];\n    \
                 parameter real v5 = 8.2T from [8.2e12:8.2T];\n";
    compiles("range_spellings", &with_items(items), &[]);
    // every scale factor, in both orders
    let factors = [
        ("T", 12),
        ("G", 9),
        ("M", 6),
        ("K", 3),
        ("k", 3),
        ("m", -3),
        ("u", -6),
        ("n", -9),
        ("p", -12),
        ("f", -15),
        ("a", -18),
    ];
    let mut items = String::from("    parameter real p = 1.0;\n");
    for (factor, exponent) in factors {
        for (k, number) in ["1", "3", "9", "1.1", "3.3", "8.2"].iter().enumerate() {
            let (scaled, written) = (format!("{number}{factor}"), format!("{number}e{exponent}"));
            let name = format!("{}{k}", if factor == "K" { "kk" } else { factor });
            items += &format!("    parameter real a{name} = {scaled} from [{scaled}:{written}];\n");
            items += &format!("    parameter real b{name} = {scaled} from [{written}:{scaled}];\n");
        }
    }
    compiles("range_scale_factors_equal", &with_items(&items), &[]);
}

/// A first bound that is above the second by little is above it
#[test]
fn range_with_the_first_bound_just_above_the_second() {
    for (name, parameter) in [
        ("range_nano", "parameter real p = 2.5n from [3n:2n];"),
        ("range_fourth_digit", "parameter real p = 1.0 from [1.0001:1];"),
        ("range_tiny", "parameter real p = 0.0 from [1e-30:0];"),
        ("range_scale_factor_and_exponent", "parameter real p = 3n from [3n:2.9e-9];"),
    ] {
        let column = 5 + parameter.rfind('[').unwrap();
        refused(name, &with_items(&format!("    {parameter}\n")), &[REVERSED], 5, column);
    }
}

/// A number that is too large for a real is infinite (`1e999`): as the first bound it is
/// above every number
#[test]
fn range_with_an_infinite_first_bound() {
    for (name, parameter) in [
        ("range_infinite_first", "parameter real p = 1.0 from [1e999:1];"),
        ("range_infinite_above_large", "parameter real p = 1.0 from [1e309:1e308];"),
        ("range_infinite_exclude", "parameter real p = 1.0 exclude [1e999:0];"),
        ("range_infinite_both_signs", "parameter real p = 1.0 from [1e999:-1e999];"),
    ] {
        let column = 5 + parameter.rfind('[').unwrap();
        refused(name, &with_items(&format!("    {parameter}\n")), &[REVERSED], 5, column);
    }
}

/// As the second bound it is below none, and two of them are equal
#[test]
fn range_with_an_infinite_second_bound() {
    let items = "    parameter real p = 1.0 from [1:1e999];\n    \
                 parameter real v2 = 1.0 from [1e308:1e309];\n    \
                 parameter real v3 = 1.0 from [-1e999:1];\n    \
                 parameter real v4 = 1.0 from [1e999:1e999];\n    \
                 parameter real v5 = 1.0 from [-1e999:-1e999];\n";
    compiles("range_infinite_valid", &with_items(items), &[]);
}

/// The range is made of two arguments of a macro that its text swaps, so that its first
/// token stands behind its last one in the file: the error is marked between the two.
/// (The compiler ended with a panic where it made the place of the message.)
#[test]
fn range_of_swapped_macro_arguments() {
    let text = "`define SW(x, y) y x\nmodule m;\n\
                parameter real q = 1 from `SW(2:1];, [)\nendmodule\n";
    refused("range_swapped", text, &[REVERSED], 3, 35);
    marked_at("range_swapped", text, REVERSED, 3, 35);
    let text = "`define SW(x, y) y x\nmodule m;\n\
                parameter real q = 1 exclude `SW(2:1];, [)\nendmodule\n";
    refused("range_swapped_exclude", text, &[REVERSED], 3, 38);
}

/// The range that is the text of a macro is marked in that text
#[test]
fn place_of_a_range_from_a_macro() {
    let items = "    parameter real p = 1.5 from `RANGE;\n";
    let text = format!("`define RANGE [2:1]\n{}", with_items(items));
    marked_at("range_macro_place", &text, REVERSED, 1, 15);
}

/// The alias that is the text of a macro is marked in that text
#[test]
fn place_of_an_own_alias_from_a_macro() {
    let items = "    parameter real p = `VALUE;\n    aliasparam al = p;\n";
    let text = format!("`define VALUE al\n{}", with_items(items));
    marked_at("alias_macro_place", &text, &own_alias("p", "al"), 1, 15);
}
