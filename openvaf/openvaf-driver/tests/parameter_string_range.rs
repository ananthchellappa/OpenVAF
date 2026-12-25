//! A parameter without a declared type has the type of its value. With a string as its
//! value it is a string parameter, and a range of values (`from ["a":"c"]`) is one of
//! numbers: the declaration is refused with the error that the declared type `string`
//! has there. Before, the compiler ended with a panic where it made the code that checks
//! the value against the range.
//!
//! The compiler is run on each text in three modes, with LF and with CRLF line ends: it
//! ends with the error and the exit code of a source that is refused, and writes no
//! library. The forms around it that are valid compile as they did.

mod refused_forms;

use std::path::{Path, PathBuf};

use refused_forms::{compiles, marked_at, refused};

fn dir() -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("parameter_string_range");
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

const RANGE_BOUNDS: &str = "non-numeric parameter 's' has range bounds";

/// The module `m` with the lines `declarations`, which begin in line 2
fn module(declarations: &str) -> String {
    format!("module m;\n{declarations}\nendmodule\n")
}

/// The first bound of the range is marked
#[test]
fn string_value_with_a_range() {
    let text = module("parameter s = \"b\" from [\"a\":\"c\"];");
    refused("string_range", &text, &[RANGE_BOUNDS], 2, 25);
    marked_at("string_range", &text, RANGE_BOUNDS, 2, 25);
    let text = module("parameter s = \"b\" exclude (\"a\":\"c\");");
    refused("string_exclude_range", &text, &[RANGE_BOUNDS], 2, 28);
}

/// The value is the name of a string parameter
#[test]
fn string_parameter_as_the_value_with_a_range() {
    let text = module("parameter t = \"x\";\nparameter s = t from [\"a\":\"c\"];");
    refused("string_name_range", &text, &[RANGE_BOUNDS], 3, 23);
}

/// As it was: the declared type `string` has the error of the syntax, at the range; a
/// value that is excluded and a list of the values that are allowed are no ranges
#[test]
fn string_parameter_with_a_declared_type_or_with_values() {
    let text = module("parameter string s = \"b\" from [\"a\":\"c\"];");
    refused("string_declared", &text, &[RANGE_BOUNDS], 2, 26);
    compiles("string_exclude_value", &module("parameter s = \"b\" exclude \"x\";"), &[]);
    let text = module("parameter s = \"b\" from '{\"a\", \"b\", \"c\"};");
    compiles("string_from_values", &text, &[]);
}

/// A number as the value keeps its range
#[test]
fn numeric_value_with_a_range() {
    compiles("real_range", &module("parameter s = 1.5 from [1:2];"), &[]);
    compiles("integer_range", &module("parameter s = 1 from [0:2] exclude 1;"), &[]);
}
