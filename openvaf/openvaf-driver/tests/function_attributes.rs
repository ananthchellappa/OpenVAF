//! An attribute instance in front of a declaration or of a statement of an analog function
//! is read and has no effect (Verilog-AMS 2023, A.2.8: "analog_block_item_declaration ::="
//! with "| { attribute_instance } real_declaration"; A.6.4: "analog_function_statement ::="
//! with "| { attribute_instance } analog_procedural_assignment"). Before, such an attribute
//! ended at its own name, and the function was refused.
//!
//! The same in the head of a for loop, in front of its first part and of its step: an
//! attribute instance with a name ended at that name there too. The rule of the head
//! ("for ( analog_variable_assignment ; analog_expression ;  analog_variable_assignment )",
//! A.6.8) has no attribute instance and no sentence forbids one: it is read as in front of
//! a statement.
//!
//! The compiler is run on each text in three modes, with LF and with CRLF line ends: the
//! library has the bytes of the one for the same text without the attributes. An
//! attribute instance that is not closed is an error there as it is elsewhere.

mod refused_forms;

use std::path::{Path, PathBuf};
use std::process::Command;

use refused_forms::{line_ends, MODES};

fn dir() -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("function_attributes");
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// Compiles `text` as the file `<name>.va` with the options `args`, beside the files
/// `included`: what the compiler writes to stderr, without the colours, its exit code and
/// the library if it wrote one
fn compile(
    name: &str,
    text: &str,
    included: &[(&str, &str)],
    args: &[&str],
) -> (String, Option<i32>, Option<Vec<u8>>) {
    let source = dir().join(format!("{name}.va"));
    let lib = dir().join(format!("{name}.osdi"));
    std::fs::write(&source, text).unwrap();
    for (file, text) in included {
        std::fs::write(dir().join(file), text).unwrap();
    }
    let _ = std::fs::remove_file(&lib);
    let out = Command::new(env!("CARGO_BIN_EXE_openvaf-r"))
        .args(args)
        .arg("-o")
        .arg(&lib)
        .arg(&source)
        .output()
        .unwrap();
    let written = std::fs::read(&lib).ok();
    let _ = std::fs::remove_file(&lib);
    let _ = std::fs::remove_file(&source);
    for (file, _) in included {
        let _ = std::fs::remove_file(dir().join(file));
    }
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

/// The library of `text`, which compiles without a diagnostic
fn library(name: &str, text: &str, included: &[(&str, &str)], mode: &[&str]) -> Vec<u8> {
    let (stderr, code, written) = compile(name, text, included, mode);
    let what = format!("{name}, {mode:?}: {stderr}");
    assert_eq!(code, Some(0), "{what}");
    assert!(!stderr.contains("error") && !stderr.contains("warning"), "{what}");
    written.unwrap_or_else(|| panic!("{what}: no library was written"))
}

/// `with` and `without` compile in every mode and with both line ends, to the same bytes
fn same_library(name: &str, with: &str, without: &str) {
    for crlf in [false, true] {
        for mode in MODES {
            let with = library(name, &line_ends(with, crlf), &[], mode);
            let without = library(name, &line_ends(without, crlf), &[], mode);
            assert!(with == without, "{name}, CRLF {crlf}, {mode:?}: the libraries differ");
        }
    }
}

/// The lines of an analog function, each with the attribute instances that stand in front
/// of it. The function has its declarations and one statement, here a block: the
/// attributes in the block were read before, those in front of the block and of the
/// declarations were not.
const FUNCTION: &[(&str, &str)] = &[
    ("(* arg *)", "input u;"),
    ("(* desc = \"u\", units = \"V\" *)", "real u;"),
    ("(* k = 1 *)", "integer i;"),
    ("(* s0 *) (* s1 = 2 *)", "begin"),
    ("(* s2 *)", "    i = 2;"),
    ("(* s3 *)", "    f = u * i;"),
    ("(* s4, s5 = 2 *)", "    if (u > 0)"),
    ("(* s6 *)", "        f = f + 1.0;"),
    ("(* s7 *)", "    ;"),
    ("", "end"),
];

/// The lines of [`FUNCTION`], of which `with(k)` says whether line `k` has its attributes
fn function(with: impl Fn(usize) -> bool) -> String {
    let mut text = String::new();
    for (k, (attributes, line)) in FUNCTION.iter().enumerate() {
        text.push_str("        ");
        if with(k) && !attributes.is_empty() {
            text.push_str(attributes);
            text.push(' ');
        }
        text.push_str(line);
        text.push('\n');
    }
    text
}

/// A module with the analog function `f`, whose lines are `function` from line 6 on
fn module(function: &str) -> String {
    format!(
        "`include \"disciplines.vams\"\n\
         module m(a, b);\n    \
         inout a, b;\n    \
         electrical a, b;\n    \
         analog function real f;\n\
         {function}    \
         endfunction\n    \
         analog I(a, b) <+ f(V(a, b));\n\
         endmodule\n"
    )
}

/// The declarations of a function `f` and its statement `body`, with `attributes` in front
/// of it
fn with_body(attributes: &str, body: &str) -> String {
    module(&format!("        input u;\n        real u;\n        {attributes}{body}\n"))
}

#[test]
fn attributes_in_front_of_every_line() {
    same_library("all", &module(&function(|_| true)), &module(&function(|_| false)));
}

#[test]
fn attributes_in_front_of_one_line() {
    let without = module(&function(|_| false));
    for k in 0..FUNCTION.len() {
        let name = format!("line_{k}");
        same_library(&name, &module(&function(|line| line == k)), &without);
    }
}

/// The statement of the function is an assignment, a conditional statement, a case
/// statement; the attribute has no specification, or a comma behind the last one (forms
/// that are taken in front of every statement, as they were)
#[test]
fn attributes_in_front_of_the_statement() {
    for (name, attributes, body) in [
        ("assignment", "(* s *) ", "f = u * 2.0;"),
        ("conditional", "(* s = 1 *) ", "if (u > 0) f = u; else f = -u;"),
        ("case", "(* s *) (* t *) ", "case (1) 1: f = u; default: f = -u; endcase"),
        ("empty", "(* *) ", "f = u * 2.0;"),
        ("comma", "(* s = 1, *) ", "f = u * 2.0;"),
    ] {
        same_library(name, &with_body(attributes, body), &with_body("", body));
    }
}

/// The attributes are the text of a macro, and the function is in an included file
#[test]
fn attributes_from_a_macro_or_a_file() {
    let define = "`define ATTR (* m = 1 *)\n";
    let with = module("        `ATTR input u;\n        `ATTR real u;\n        `ATTR f = u;\n");
    let without = module("        input u;\n        real u;\n        f = u;\n");
    same_library("macro", &format!("{define}{with}"), &format!("{define}{without}"));

    let text = module("`include \"function.inc\"\n");
    for mode in MODES {
        let with = function(|_| true);
        let with = library("include", &text, &[("function.inc", with.as_str())], mode);
        let without = function(|_| false);
        let without = library("include", &text, &[("function.inc", without.as_str())], mode);
        assert!(with == without, "include, {mode:?}: the libraries differ");
    }
}

/// `text` is refused in every mode and with both line ends: no library, and the one
/// error `error` at `line` and `column`
fn refused(name: &str, text: &str, error: &str, line: usize, column: usize) {
    for crlf in [false, true] {
        for mode in MODES {
            let (stderr, code, written) = compile(name, &line_ends(text, crlf), &[], mode);
            let what = format!("{name}, CRLF {crlf}, {mode:?}: {stderr}");
            assert!(!stderr.contains("panicked"), "{what}");
            assert_eq!(code, Some(65), "{what}");
            let lines: Vec<&str> =
                stderr.lines().filter(|line| line.starts_with("error")).collect();
            assert_eq!(lines.len(), 2, "{what}");
            assert_eq!(lines[0], format!("error: {error}"), "{what}");
            assert!(lines[1].ends_with("due to 1 previous errors"), "{what}");
            assert!(stderr.contains(&format!("{name}.va:{line}:{column}\n")), "{what}");
            assert!(written.is_none(), "{what}: a library was written");
        }
    }
}

/// An attribute instance that is not closed, in front of a line of the function: the
/// error names the token that follows. In front of an assignment, the name that is
/// assigned to is read as the name of the attribute.
#[test]
fn attribute_not_closed() {
    let open = |at: usize| {
        let mut lines: Vec<String> = function(|_| false).lines().map(str::to_owned).collect();
        lines.insert(at, "        (*".to_owned());
        module(&format!("{}\n", lines.join("\n")))
    };
    // the function begins in line 6, and the token is in the line behind the `(*`
    refused("open_input", &open(0), "unexpected token 'input'; expected '*)'", 7, 9);
    refused("open_real", &open(1), "unexpected token 'real'; expected '*)'", 8, 9);
    refused("open_integer", &open(2), "unexpected token 'integer'; expected '*)'", 9, 9);
    refused("open_begin", &open(3), "unexpected token 'begin'; expected '*)'", 10, 9);
    let text = with_body("(*\n        ", "if (u > 0) f = u; else f = -u;");
    refused("open_if", &text, "unexpected token 'if'; expected '*)'", 9, 9);
    let text = with_body("(*\n        ", "f = u * 2.0;");
    refused("open_assignment", &text, "unexpected token ';'; expected ',' or '*)'", 9, 20);
}

/// A module whose analog block has a for loop with the head `head` in line 9, from
/// column 13
fn with_for(head: &str) -> String {
    format!(
        "`include \"disciplines.vams\"\n\
         module m(a, b);\n    \
         inout a, b;\n    \
         electrical a, b;\n    \
         integer i;\n    \
         real x;\n    \
         analog begin\n        \
         x = 0.0;\n        \
         for {head} x = x + 1.0;\n        \
         I(a, b) <+ x * V(a, b);\n    \
         end\n\
         endmodule\n"
    )
}

/// The head of a for loop without an attribute
const HEAD: &str = "(i = 0; i < 3; i = i + 1)";

/// In the head of a for loop: an attribute with a name, with a value, two of them, in
/// front of the first part and of the step
#[test]
fn attributes_in_the_head_of_a_for_loop() {
    for (name, head) in [
        ("for_name", "((* a *) i = 0; i < 3; i = i + 1)"),
        ("for_value", "((* a = 1 *) i = 0; i < 3; i = i + 1)"),
        ("for_two", "((* a *) (* b = 2, c *) i = 0; i < 3; i = i + 1)"),
        ("for_step_name", "(i = 0; i < 3; (* a *) i = i + 1)"),
        ("for_step_value", "(i = 0; i < 3; (* a = 1 *) i = i + 1)"),
        ("for_step_two", "(i = 0; i < 3; (* a *) (* b = 2, c *) i = i + 1)"),
        ("for_both", "((* a *) i = 0; i < 3; (* b = 2 *) i = i + 1)"),
    ] {
        same_library(name, &with_for(head), &with_for(HEAD));
    }
}

/// As it was: an attribute instance without a specification in the head of a for loop
#[test]
fn empty_attributes_in_the_head_of_a_for_loop() {
    same_library("for_empty", &with_for("((* *) i = 0; i < 3; (* *) i = i + 1)"), &with_for(HEAD));
}

/// As it was: `(*` in the head of a for loop that nothing of an attribute follows
#[test]
fn attribute_not_closed_in_the_head_of_a_for_loop() {
    let error = "unexpected token ';'; expected '*)'";
    refused("for_open", &with_for("((*; i < 3; i = i + 1)"), error, 9, 16);
}

/// `(*` in front of the first part or of the step: the assignment is read as the
/// specification of the attribute, as it is in front of a statement, and the token
/// behind it is the error. It is the only one.
#[test]
fn attribute_not_closed_in_front_of_a_part_of_a_for_loop() {
    let error = "unexpected token ';'; expected ',' or '*)'";
    refused("for_open_first", &with_for("((* i = 0; i < 3; i = i + 1)"), error, 9, 22);
    let error = "unexpected token ')'; expected ',' or '*)'";
    refused("for_open_step", &with_for("(i = 0; i < 3; (* i = i + 1)"), error, 9, 40);
}
