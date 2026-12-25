//! An error on a piece of the source that is made of two arguments of a macro which the
//! text of the macro swaps: the first token of the piece stands behind its last one in the
//! file. The compiler ended with a panic where it made the place of the message
//! ("assertion failed: start.raw <= end.raw"). It ends with the error and the exit code
//! of a source that is refused, and the error is marked between the two arguments.
//!
//! The compiler is run on each text in three modes, with LF and with CRLF line ends.

use std::path::{Path, PathBuf};
use std::process::Command;

/// The modes in which each text is compiled
const MODES: [&[&str]; 3] = [&[], &["-s"], &["-O", "0"]];

/// The macro whose text has its two arguments in the other order
const SWAP: &str = "`define SW(x, y) y x\n";

fn dir() -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("swapped_macro_arguments");
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// Compiles `text` as the file `<name>.va` with the options `args`: what the compiler
/// writes to stderr, without the colours, its exit code and whether it wrote a library
fn compile(name: &str, text: &str, args: &[&str]) -> (String, Option<i32>, bool) {
    let source = dir().join(format!("{name}.va"));
    let lib = dir().join(format!("{name}.osdi"));
    std::fs::write(&source, text).unwrap();
    let _ = std::fs::remove_file(&lib);
    let out = Command::new(env!("CARGO_BIN_EXE_openvaf-r"))
        .args(args)
        .arg("-o")
        .arg(&lib)
        .arg(&source)
        .output()
        .unwrap();
    let written = lib.exists();
    let _ = std::fs::remove_file(&lib);
    let _ = std::fs::remove_file(&source);
    let mut stderr = String::new();
    let mut colour = false;
    for c in String::from_utf8_lossy(&out.stderr).chars() {
        match c {
            '\u{1b}' => colour = true,
            'm' if colour => colour = false,
            _ if !colour => stderr.push(c),
            _ => (),
        }
    }
    (stderr, out.status.code(), written)
}

/// The macro [`SWAP`] and the module `m` with the lines `lines`, which begin in line 3 of
/// the file
fn module(lines: &str) -> String {
    format!("{SWAP}module m;\n{lines}endmodule\n")
}

/// `text` is refused in every mode and with both line ends: no panic, no library, and the
/// errors `errors`, of which the first one is marked at `line` and `column`
fn refused(name: &str, text: &str, errors: &[&str], line: usize, column: usize) {
    let expected: Vec<String> = errors.iter().map(|error| format!("error: {error}")).collect();
    for crlf in [false, true] {
        let text = if crlf { text.replace('\n', "\r\n") } else { text.to_owned() };
        for mode in MODES {
            let (stderr, code, written) = compile(name, &text, mode);
            let what = format!("{name}, CRLF {crlf}, {mode:?}: {stderr}");
            assert!(!stderr.contains("panicked"), "{what}");
            assert_eq!(code, Some(65), "{what}");
            let lines: Vec<&str> =
                stderr.lines().filter(|line| line.starts_with("error")).collect();
            let (last, lines) = lines.split_last().unwrap_or_else(|| panic!("{what}"));
            assert_eq!(lines, expected, "{what}");
            assert!(last.ends_with(&format!("due to {} previous errors", errors.len())), "{what}");
            // the place of the first error is the line behind its message
            let place = stderr.lines().nth(1).unwrap_or_default().trim_start();
            assert!(place.starts_with("--> "), "{what}");
            assert!(place.ends_with(&format!("/{name}.va:{line}:{column}")), "{what}");
            assert!(!written, "{what}: a library was written");
        }
    }
}

/// The name of the function is the second argument, its three arguments are in the first
#[test]
fn call_with_an_argument_too_many() {
    let error = "invalid argument count: expected 2 arguments but found 3";
    let text = module("real x;\nanalog x = `SW((1.0, 2.0, 3.0);, pow)\n");
    refused("call_arguments", &text, &[error], 4, 31);
    let text = module("    real x;\n    integer i;\n    analog x = `SW((1.0, 2.0, 3.0);, pow)\n");
    refused("call_arguments_indented", &text, &[error], 5, 35);
}

#[test]
fn assignment_to_a_call() {
    let text = module("    real x;\n    integer i;\n    analog `SW((1.0, 2.0) = 0;, pow)\n");
    refused("call_destination", &text, &["invalid destination for assignment"], 5, 26);
}

#[test]
fn call_of_a_function_that_is_not_declared() {
    let text = module("    real x;\n    integer i;\n    analog x = `SW((1.0);, nothing)\n");
    let error = "'nothing' was not found in the current scope";
    refused("call_not_declared", &text, &[error], 5, 25);
}

/// The range of a string parameter: `from [` is the second argument
#[test]
fn range_of_a_string_parameter() {
    let text = module("    parameter string s = \"a\" `SW(2:1];, from [)\n");
    let mismatch = "type mismatch: expected string value but found integer literal";
    let errors = ["non-numeric parameter 's' has range bounds", mismatch, mismatch];
    refused("string_range", &text, &errors, 3, 38);
}

/// As they were: an error on one token of an argument, and on a piece whose last token
/// ends its argument (it is marked up to the parenthesis that closes the call)
#[test]
fn errors_that_are_marked_in_the_order_of_the_file() {
    let text = module("    real x;\n    analog x = `SW(+ \"s\";, 1.0)\n");
    let error = "type mismatch: expected real value but found string literal";
    refused("one_token", &text, &[error], 4, 22);
    let lines = "    real x;\n    genvar g;\n    analog for (g = 0; g < 2; `SW(+ 1, g)) x = 1.0;\n";
    let error = "the step of the loop on genvar 'g' does not assign 'g'";
    refused("end_of_argument", &module(lines), &[error], 5, 40);
}

/// Swapped arguments that make a valid text compile
#[test]
fn valid_text_of_swapped_arguments() {
    let text = module("    real x;\n    analog x = `SW(1.0;, 2.0 +)\n");
    for mode in MODES {
        let (stderr, code, written) = compile("valid", &text, mode);
        assert_eq!(code, Some(0), "{mode:?}: {stderr}");
        assert!(!stderr.contains("error"), "{mode:?}: {stderr}");
        assert!(written, "{mode:?}: no library was written");
    }
}
