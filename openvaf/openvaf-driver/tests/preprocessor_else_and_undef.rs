//! Directives that the preprocessor took and that are errors of the source:
//!
//! - a second `` `else `` in one conditional (`` `ifdef `` or `` `ifndef `` up to its
//!   `` `endif ``) and an `` `elsif `` behind its `` `else ``: the text behind them was
//!   skipped without a word;
//! - `` `undef `` that is not followed by a name: any token was taken for the name, with a
//!   warning, and was gone from the text.
//!
//! A `` `else ``, `` `elsif `` or `` `endif `` where no conditional is open was an error
//! and is named as that.
//!
//! The compiler is run on each text in three modes, with LF and with CRLF line ends, and
//! with the macros of the command line that select each part of a conditional: it ends
//! with the error and the exit code of a source that is refused, and writes no library.
//! The forms around them that are valid compile as they did.

mod refused_forms;

use std::path::{Path, PathBuf};

use refused_forms::{compile, line_ends, marked_at, MODES, SECOND};

const ELSE_AFTER_ELSE: &str = "`else after `else in the same conditional";
const ELSIF_AFTER_ELSE: &str = "`elsif after `else in the same conditional";
const NAME_EXPECTED: &str = "unexpected token, expected 'an identifier'";

fn dir() -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("preprocessor_else_and_undef");
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// `-D` for each of the macros `defined`
fn define(defined: &[&'static str]) -> Vec<&'static str> {
    defined.iter().flat_map(|name| ["-D", *name]).collect()
}

/// With the macros `defined`, `text` is refused in every mode and with both line ends: no
/// library, and the errors `errors`, of which the first one is at `at` (a file, a line and
/// a column) if that is given
fn refused_with(
    name: &str,
    text: &str,
    included: &[(&str, &str)],
    defined: &[&'static str],
    errors: &[&str],
    at: Option<(&str, usize, usize)>,
) {
    let expected: Vec<String> = errors.iter().map(|error| format!("error: {error}")).collect();
    for crlf in [false, true] {
        let text = line_ends(text, crlf);
        let included: Vec<(&str, String)> =
            included.iter().map(|(file, text)| (*file, line_ends(text, crlf))).collect();
        let included: Vec<(&str, &str)> =
            included.iter().map(|(file, text)| (*file, text.as_str())).collect();
        for mode in MODES {
            let args = [mode, define(defined).as_slice()].concat();
            let (stderr, code, written) = compile(name, &text, &included, &args);
            let what = format!("{name}, CRLF {crlf}, {args:?}: {stderr}");
            assert!(!stderr.contains("panicked"), "{what}");
            assert_eq!(code, Some(65), "{what}");
            let lines: Vec<&str> =
                stderr.lines().filter(|line| line.starts_with("error")).collect();
            let (last, lines) = lines.split_last().unwrap_or_else(|| panic!("{what}"));
            assert_eq!(lines, expected, "{what}");
            assert!(last.ends_with(&format!("due to {} previous errors", errors.len())), "{what}");
            if let Some((file, line, column)) = at {
                assert!(stderr.contains(&format!("{file}:{line}:{column}\n")), "{what}");
            }
            assert!(!written, "{what}: a library was written");
        }
    }
}

/// [`refused_with`] for a text of one file with one error, at `line` and `column`; and
/// the same with a second module behind the text
fn refused(
    name: &str,
    text: &str,
    defined: &[&'static str],
    error: &str,
    line: usize,
    column: usize,
) {
    let file = format!("{name}.va");
    refused_with(name, text, &[], defined, &[error], Some((&file, line, column)));
    let text = format!("{text}{SECOND}");
    refused_with(name, &text, &[], defined, &[error], Some((&file, line, column)));
}

/// With the macros `defined`, `text` compiles in every mode and with both line ends. Its
/// only diagnostics are the warnings `warnings`, and the line that counts them.
fn compiles(name: &str, text: &str, defined: &[&'static str], warnings: &[&str]) {
    let mut expected: Vec<String> =
        warnings.iter().map(|warning| format!("warning: {warning}")).collect();
    if !warnings.is_empty() {
        expected.push(format!("warning: `{name}.va` generated {} warning", warnings.len()));
    }
    for crlf in [false, true] {
        let text = line_ends(text, crlf);
        for mode in MODES {
            let args = [mode, define(defined).as_slice()].concat();
            let (stderr, code, written) = compile(name, &text, &[], &args);
            let what = format!("{name}, CRLF {crlf}, {args:?}: {stderr}");
            assert_eq!(code, Some(0), "{what}");
            let lines: Vec<&str> = stderr
                .lines()
                .filter(|line| line.starts_with("error") || line.starts_with("warning"))
                .collect();
            assert_eq!(lines, expected, "{what}");
            assert!(written, "{what}: no library was written");
        }
    }
}

/// A module whose parameter has its default from a conditional: `` `ifdef A `` in line 6,
/// its part in line 7, then `parts` from line 8 on, and `` `endif ``
fn conditional(parts: &str) -> String {
    format!(
        "`include \"disciplines.vams\"\n\
         module m(a, b);\n    \
         inout a, b;\n    \
         electrical a, b;\n    \
         parameter real p =\n\
         `ifdef A\n        \
         1.0\n\
         {parts}\
         `endif\n        \
         ;\n    \
         analog I(a, b) <+ V(a, b) * p;\n\
         endmodule\n"
    )
}

/// The macros of the command line that select each part of a conditional on `A` and `B`
const SELECTIONS: [&[&'static str]; 4] = [&[], &["A"], &["B"], &["A", "B"]];

#[test]
fn else_twice() {
    let text = conditional("`else\n        2.0\n`else\n        3.0\n");
    for defined in SELECTIONS {
        refused("else_twice", &text, defined, ELSE_AFTER_ELSE, 10, 1);
    }
}

#[test]
fn elsif_behind_else() {
    let text = conditional("`else\n        2.0\n`elsif B\n        3.0\n");
    for defined in SELECTIONS {
        refused("elsif_behind_else", &text, defined, ELSIF_AFTER_ELSE, 10, 1);
    }
}

#[test]
fn else_twice_behind_elsif() {
    let parts = "`elsif B\n        2.0\n`else\n        3.0\n`else\n        4.0\n";
    for defined in SELECTIONS {
        refused("else_twice_behind_elsif", &conditional(parts), defined, ELSE_AFTER_ELSE, 12, 1);
    }
}

/// The conditional with two `` `else `` is in a part of another one, which is taken or
/// skipped
#[test]
fn else_twice_in_a_part() {
    let text = "module m;\n    \
                real x;\n    \
                analog begin\n        \
                x = 1.0;\n\
                `ifdef OUTER\n\
                `ifdef A\n        \
                x = 2.0;\n\
                `else\n        \
                x = 3.0;\n\
                `else\n        \
                x = 4.0;\n\
                `endif\n\
                `endif\n    \
                end\n\
                endmodule\n";
    let selections: [&[&'static str]; 4] = [&[], &["OUTER"], &["A"], &["OUTER", "A"]];
    for defined in selections {
        refused("else_twice_in_a_part", text, defined, ELSE_AFTER_ELSE, 10, 1);
    }
}

/// The conditional is in an included file
#[test]
fn else_twice_in_an_included_file() {
    let text =
        "module m;\n    real x;\n    analog x =\n`include \"else_twice.inc\"\n    ;\nendmodule\n";
    let included = [("else_twice.inc", "`ifdef A\n1.0\n`else\n2.0\n`else\n3.0\n`endif\n")];
    let at = Some(("else_twice.inc", 5, 1));
    let selections: [&[&'static str]; 2] = [&[], &["A"]];
    for defined in selections {
        refused_with("else_twice_include", text, &included, defined, &[ELSE_AFTER_ELSE], at);
    }
}

/// Any number of `` `elsif `` stands in front of the `` `else ``
#[test]
fn elsif_in_front_of_else() {
    let parts = "`elsif B\n        2.0\n`elsif C\n        3.0\n`else\n        4.0\n";
    let selections: [&[&'static str]; 6] =
        [&[], &["A"], &["B"], &["C"], &["B", "C"], &["A", "B", "C"]];
    for defined in selections {
        compiles("elsif_in_front_of_else", &conditional(parts), defined, &[]);
    }
    for defined in SELECTIONS {
        compiles("else_once", &conditional("`else\n        2.0\n"), defined, &[]);
    }
}

/// A module whose analog block has the lines `lines` from line 5 on
fn with_lines(lines: &str) -> String {
    format!("module m;\n    real x, A;\n    analog begin\n        x = 1.0;\n{lines}    end\nendmodule\n")
}

#[test]
fn without_ifdef() {
    let text = with_lines("`else\n        x = 2.0;\n");
    refused("else_alone", &text, &[], "`else without `ifdef", 5, 1);
    let text = with_lines("`endif\n        x = 2.0;\n");
    refused("endif_alone", &text, &[], "`endif without `ifdef", 5, 1);
    // the name behind it stays text of the source
    let text = with_lines("        x =\n`elsif A\n        ;\n");
    refused("elsif_alone", &text, &[], "`elsif without `ifdef", 6, 1);
    // behind a conditional that is closed
    let text = with_lines("`ifdef A\n        x = 2.0;\n`endif\n`endif\n");
    refused("endif_twice", &text, &[], "`endif without `ifdef", 8, 1);
    refused("endif_twice", &text, &["A"], "`endif without `ifdef", 8, 1);
}

/// A module whose analog block has `before` in line 5 and `` `undef `` with `behind` on
/// its line 6
fn with_undef(before: &str, behind: &str) -> String {
    format!(
        "`define ONE 1.0\nmodule m;\n    real x;\n    analog begin\n        {before}\n`undef \
         {behind}\n    end\nendmodule\n"
    )
}

#[test]
fn undef_without_name() {
    refused("undef_number", &with_undef("x =", "2.0;"), &[], NAME_EXPECTED, 6, 8);
    refused("undef_semicolon", &with_undef("x = 3.0", ";"), &[], NAME_EXPECTED, 6, 8);
    refused("undef_sign", &with_undef("x = 1.0", "+ 2.0;"), &[], NAME_EXPECTED, 6, 8);
    refused("undef_string", &with_undef("$strobe(", "\"text\");"), &[], NAME_EXPECTED, 6, 8);
    refused("undef_macro_call", &with_undef("x =", "`ONE;"), &[], NAME_EXPECTED, 6, 8);
}

#[test]
fn undef_at_the_end_of_a_file() {
    let module = "module m;\nendmodule\n";
    for (name, undef) in [("undef_end", "`undef\n"), ("undef_end_no_line_end", "`undef")] {
        let text = format!("{module}{undef}");
        refused_with(name, &text, &[], &[], &[NAME_EXPECTED], None);
    }
    // an included file ends with it
    let text = format!("`include \"undef.inc\"\n{module}");
    let included = [("undef.inc", "`undef\n")];
    refused_with("undef_include", &text, &included, &[], &[NAME_EXPECTED], None);
}

/// As it was: the name of a macro, also on the next line; a name that is not defined is a
/// warning
#[test]
fn undef_with_name() {
    let module = "module m;\n    real x;\n    analog x = 1.0;\nendmodule\n";
    let defined = "`ifdef X\nthe macro is defined\n`endif\n";
    let text = format!("`define X 1.0\n`undef X\n{defined}{module}");
    compiles("undef_name", &text, &[], &[]);
    let text = format!("`define X 1.0\n`undef\nX\n{defined}{module}");
    compiles("undef_name_next_line", &text, &[], &[]);
    let text = format!("`undef NEVER\n{module}");
    compiles("undef_not_defined", &text, &[], &["cannot undefine macro '`NEVER'"]);
}

/// The second `` `else `` is marked: its place is the line behind the message
#[test]
fn place_of_a_second_else() {
    let text = conditional("`else\n        2.0\n`else\n        3.0\n");
    marked_at("else_twice_place", &text, ELSE_AFTER_ELSE, 10, 1);
}

/// What stands behind `` `undef `` in the place of a name is marked
#[test]
fn place_of_an_undef_without_name() {
    marked_at("undef_number_place", &with_undef("x =", "2.0;"), NAME_EXPECTED, 6, 8);
}
