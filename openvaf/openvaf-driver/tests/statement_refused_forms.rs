//! Two forms of statements that compiled and that are errors of the source:
//!
//! - a second `default` in one `case` ("The default statement is optional. Use of multiple
//!   default statements in one case statement is illegal.", Verilog-AMS 2023, 5.8.3): the
//!   first one was taken and the others were dropped;
//! - a `for` whose first part or step is an expression, a contribution or an indirect
//!   branch assignment where an assignment to a variable stands ("for (
//!   analog_variable_assignment ; analog_expression ;  analog_variable_assignment )",
//!   A.6.8).
//!
//! The compiler is run on each text in three modes, with LF and with CRLF line ends: it
//! ends with the error and the exit code of a source that is refused, and writes no
//! library. The forms around them that are valid compile as they did.

mod refused_forms;

use std::path::{Path, PathBuf};

use refused_forms::{compile, compiles, marked_at, refused, refused_with, MODES};

fn dir() -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("statement_refused_forms");
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

const SECOND_DEFAULT: &str = "a case statement has more than one default";
const FIRST_PART: &str = "the first part of a for loop must be an assignment";
const STEP: &str = "the step of a for loop must be an assignment";

/// A module whose analog block has the lines `stmts` from its line 9
fn with_statements(stmts: &str) -> String {
    format!(
        "`include \"disciplines.vams\"\n\
         module m(a, b);\n    \
         inout a, b;\n    \
         electrical a, b;\n    \
         parameter integer n = 3;\n    \
         integer i;\n    \
         real x;\n    \
         analog begin\n\
         {stmts}        \
         I(a, b) <+ x * V(a, b);\n    \
         end\n\
         endmodule\n"
    )
}

#[test]
fn second_default() {
    let stmts =
        "        case (n)\n            0: x = 1.5;\n            default: x = 2.5;\n            \
                 default: x = 3.5;\n        endcase\n";
    refused("default_two", &with_statements(stmts), &[SECOND_DEFAULT], 12, 13);
    // three of them: one error, at the second
    let stmts = "        case (n)\n            default x = 2.5;\n            0: x = 1.5;\n            \
                 default: x = 3.5;\n            1: x = 4.5;\n            default: x = 5.5;\n        \
                 endcase\n";
    refused("default_three", &with_statements(stmts), &[SECOND_DEFAULT], 12, 13);
    // in one line
    let stmts = "        case (n) default: x = 2.5; default: x = 3.5; endcase\n";
    refused("default_one_line", &with_statements(stmts), &[SECOND_DEFAULT], 9, 36);
    // without the colons, and no other item
    let stmts =
        "        case (n)\n            default x = 2.5;\n            default x = 3.5;\n        \
                 endcase\n";
    refused("default_no_colon", &with_statements(stmts), &[SECOND_DEFAULT], 11, 13);
}

#[test]
fn second_default_of_a_case_in_a_case() {
    // in the inner case
    let stmts = "        case (n)\n            0: x = 1.5;\n            default:\n                \
                 case (n)\n                    default: x = 2.5;\n                    \
                 default: x = 3.5;\n                endcase\n        endcase\n";
    refused("default_inner", &with_statements(stmts), &[SECOND_DEFAULT], 14, 21);
    // in the outer case, around an inner case with one default
    let stmts = "        case (n)\n            default:\n                case (n)\n                    \
                 default: x = 2.5;\n                endcase\n            default: x = 3.5;\n        \
                 endcase\n";
    refused("default_outer", &with_statements(stmts), &[SECOND_DEFAULT], 14, 13);
}

#[test]
fn second_default_in_a_function() {
    let text = "module m;\n    real x;\n    analog function real f;\n        input u;\n        \
                real u;\n        case (u > 0.0)\n            default: f = 1.0;\n            \
                default: f = 2.0;\n        endcase\n    endfunction\n    analog x = f(1.0);\n\
                endmodule\n";
    refused("default_function", text, &[SECOND_DEFAULT], 8, 13);
}

/// The text of a macro, two calls of a macro and an included file
#[test]
fn second_default_from_a_macro_or_a_file() {
    let error = [SECOND_DEFAULT];
    let stmts = "        case (n)\n            `TWO\n        endcase\n";
    let define = "`define TWO default: x = 2.5; default: x = 3.5;\n";
    let text = format!("{define}{}", with_statements(stmts));
    refused_with("default_macro", &text, &[], &error, None);
    let stmts = "        case (n)\n            `ONE\n            `ONE\n        endcase\n";
    let text = format!("`define ONE default: x = 2.5;\n{}", with_statements(stmts));
    refused_with("default_macro_twice", &text, &[], &error, None);
    let stmts = "        case (n)\n`include \"default_items.inc\"\n        endcase\n";
    let items =
        "            0: x = 1.5;\n            default: x = 2.5;\n            default: x = 3.5;\n";
    let included = [("default_items.inc", items)];
    let at = Some(("default_items.inc", 3, 13));
    refused_with("default_include", &with_statements(stmts), &included, &error, at);
}

/// One default: the last item, the first one, between the others, without a colon, in a
/// case that is the default of a case; and no default
#[test]
fn one_default() {
    let stmts = "        x = 0.0;\n        \
                 case (n)\n            0: x = 1.5;\n            default: x = 2.5;\n        endcase\n        \
                 case (n)\n            default: x = x + 2.5;\n            0: x = x + 1.5;\n        endcase\n        \
                 case (n)\n            0: x = x + 1.5;\n            default x = x + 2.5;\n            \
                 1: x = x + 3.5;\n        endcase\n        \
                 case (n)\n            0: x = x + 1.5;\n            default:\n                \
                 case (n)\n                    1: x = x + 2.5;\n                    \
                 default: x = x + 3.5;\n                endcase\n        endcase\n        \
                 case (n)\n            0: x = x + 1.5;\n        endcase\n";
    compiles("default_one", &with_statements(stmts), &[]);
}

#[test]
fn for_first_part_is_no_assignment() {
    for (name, first) in [
        ("for_first", "i"),
        ("for_first_sum", "i + 1"),
        ("for_first_number", "0"),
        ("for_first_call", "$strobe(\"first\")"),
    ] {
        let stmts =
            format!("        x = 0.0;\n        for ({first}; i < n; i = i + 1) x = x + 1.0;\n");
        refused(name, &with_statements(&stmts), &[FIRST_PART], 10, 14);
    }
}

#[test]
fn for_step_is_no_assignment() {
    for (name, step) in
        [("for_step", "i + 1"), ("for_step_name", "i"), ("for_step_call", "$strobe(\"step\")")]
    {
        let stmts = format!(
            "        x = 0.0;\n        for (i = 0; i < n; {step}) begin x = x + 1.0; i = i + 1; end\n"
        );
        refused(name, &with_statements(&stmts), &[STEP], 10, 28);
    }
}

#[test]
fn for_first_part_and_step_are_no_assignments() {
    let stmts = "        x = 0.0;\n        i = 0;\n        \
                 for (i; i < n; i + 1) begin x = x + 1.0; i = i + 1; end\n";
    refused("for_both", &with_statements(stmts), &[FIRST_PART, STEP], 11, 14);
}

#[test]
fn for_in_a_function() {
    let text = "module m;\n    real x;\n    analog function real f;\n        input u;\n        \
                real u;\n        integer k;\n        begin\n            f = u;\n            \
                for (k; k < 2; k = k + 1) f = f + 1.0;\n        end\n    endfunction\n    \
                analog x = f(1.0);\nendmodule\n";
    refused("for_function", text, &[FIRST_PART], 9, 18);
}

/// The statement of a loop on a genvar is compiled once for every pass: one error
#[test]
fn for_in_a_loop_on_a_genvar() {
    let text = "`include \"disciplines.vams\"\nmodule m(a, b);\n    inout a, b;\n    \
                electrical a, b;\n    integer i;\n    real x;\n    genvar g;\n    analog begin\n        \
                x = 0.0;\n        for (g = 0; g < 3; g = g + 1) begin\n            \
                for (i; i < 2; i = i + 1) x = x + 1.0;\n            I(a, b) <+ 1e-6 * V(a, b);\n        \
                end\n        I(a, b) <+ x * V(a, b);\n    end\nendmodule\n";
    refused("for_in_genvar", text, &[FIRST_PART], 11, 18);
}

/// The module of a loop on the genvar `g` with the head `head`
fn loop_on_genvar(head: &str) -> String {
    format!(
        "`include \"disciplines.vams\"\nmodule m(a, b);\n    inout a, b;\n    electrical a, b;\n    \
         genvar g;\n    analog begin\n        for {head} I(a, b) <+ 1e-6 * V(a, b);\n    end\n\
         endmodule\n"
    )
}

/// The step of a loop on a genvar has its own error, and no second one
#[test]
fn loop_on_a_genvar() {
    let error = "the step of the loop on genvar 'g' does not assign 'g'";
    refused("genvar_step", &loop_on_genvar("(g = 0; g < 2; g + 1)"), &[error], 7, 28);
    compiles("genvar_valid", &loop_on_genvar("(g = 0; g < 2; g = g + 1)"), &[]);
}

/// A part that is missing is the error of the parser, and no second one
#[test]
fn for_without_a_part() {
    let stmts = "        x = 0.0;\n        i = 0;\n        \
                 for (; i < n; ) begin x = x + 1.0; i = i + 1; end\n";
    for mode in MODES {
        let (stderr, code, written) = compile("for_missing", &with_statements(stmts), &[], mode);
        let what = format!("{mode:?}: {stderr}");
        assert_eq!(code, Some(65), "{what}");
        assert!(stderr.contains("due to 2 previous errors"), "{what}");
        assert!(!stderr.contains("for loop"), "{what}");
        assert!(!written, "{what}: a library was written");
    }
}

/// The text of a macro and an included file
#[test]
fn for_from_a_macro_or_a_file() {
    let stmts = "        x = 0.0;\n        for `HEAD x = x + 1.0;\n";
    let text = format!("`define HEAD (i; i < n; i = i + 1)\n{}", with_statements(stmts));
    refused_with("for_macro", &text, &[], &[FIRST_PART], None);
    let stmts = "        x = 0.0;\n`include \"for_loop.inc\"\n";
    let line = "        for (i = 0; i < n; i + 1) begin x = x + 1.0; i = i + 1; end\n";
    let included = [("for_loop.inc", line)];
    let at = Some(("for_loop.inc", 1, 28));
    refused_with("for_include", &with_statements(stmts), &included, &[STEP], at);
}

#[test]
fn for_with_assignments() {
    let stmts = "        x = 0.0;\n        for (i = 0; i < n; i = i + 1) x = x + 1.0;\n        \
                 for (i = n; i > 0; i = i - 1) begin\n            x = x + 1.0;\n        end\n";
    compiles("for_valid", &with_statements(stmts), &[]);
}

/// A contribution and an indirect branch assignment are no assignments to a variable,
/// which has `=`: "scalar_analog_variable_assignment ::= scalar_analog_variable_lvalue =
/// analog_expression" (Verilog-AMS 2023, A.6.2)
#[test]
fn for_first_part_is_a_contribution_or_an_indirect_assignment() {
    for (name, first) in [
        ("for_first_contribution", "I(a, b) <+ 1.0"),
        ("for_first_indirect", "V(a, b) : I(a, b) == 0"),
    ] {
        let stmts =
            format!("        x = 0.0;\n        for ({first}; i < n; i = i + 1) x = x + 1.0;\n");
        refused(name, &with_statements(&stmts), &[FIRST_PART], 10, 14);
    }
}

#[test]
fn for_step_is_a_contribution_or_an_indirect_assignment() {
    for (name, step) in [
        ("for_step_contribution", "I(a, b) <+ 1.0"),
        ("for_step_indirect", "V(a, b) : I(a, b) == 0"),
    ] {
        let stmts = format!(
            "        x = 0.0;\n        for (i = 0; i < n; {step}) begin x = x + 1.0; i = i + 1; end\n"
        );
        refused(name, &with_statements(&stmts), &[STEP], 10, 28);
    }
}

/// The contribution and the indirect branch assignment are the statement of the loop
#[test]
fn for_with_a_contribution_or_an_indirect_assignment_as_its_statement() {
    for (name, stmt) in [
        ("for_valid_contribution", "I(a, b) <+ 1.0;"),
        ("for_valid_indirect", "V(a, b) : I(a, b) == 0;"),
    ] {
        let stmts = format!("        x = 0.0;\n        for (i = 0; i < n; i = i + 1) {stmt}\n");
        compiles(name, &with_statements(&stmts), &[]);
    }
}

/// A step that the parser reports has the error of the parser, and no second one
#[test]
fn for_step_that_the_parser_reports() {
    for (name, step, token) in
        [("for_step_increment", "i++", "')'"), ("for_step_plus_assign", "i += 1", "'='")]
    {
        let stmts = format!("        x = 0.0;\n        for (i = 0; i < n; {step}) x = x + 1.0;\n");
        for mode in MODES {
            let (stderr, code, written) = compile(name, &with_statements(&stmts), &[], mode);
            let what = format!("{name}, {mode:?}: {stderr}");
            assert_eq!(code, Some(65), "{what}");
            let lines: Vec<&str> =
                stderr.lines().filter(|line| line.starts_with("error")).collect();
            assert_eq!(lines.len(), 2, "{what}");
            let parser = format!("error: unexpected token {token}; expected '(', ");
            assert!(lines[0].starts_with(&parser), "{what}");
            assert!(lines[1].ends_with("due to 1 previous errors"), "{what}");
            assert!(!stderr.contains("for loop"), "{what}");
            assert!(!written, "{what}: a library was written");
        }
    }
}

/// The first part is made of two arguments of a macro that its text swaps, so that its
/// first token stands behind its last one in the file: the error is marked between the
/// two. (The compiler ended with a panic where it made the place of the message.)
#[test]
fn for_first_part_of_swapped_macro_arguments() {
    let text = "`define SW(x, y) y x\nmodule m;\ninteger i;\n\
                analog for (`SW(+ 1; i < 2; i = i + 1, i)) ;\nendmodule\n";
    refused("for_swapped", text, &[FIRST_PART], 4, 20);
    marked_at("for_swapped", text, FIRST_PART, 4, 20);
}

/// The second default of the text of a macro is marked in that text
#[test]
fn place_of_a_second_default_from_a_macro() {
    let stmts = "        case (n)\n            `TWO\n        endcase\n";
    let define = "`define TWO default: x = 2.5; default: x = 3.5;\n";
    let text = format!("{define}{}", with_statements(stmts));
    marked_at("default_macro_place", &text, SECOND_DEFAULT, 1, 31);
}

/// The first part of a head that is the text of a macro is marked in that text
#[test]
fn place_of_a_for_head_from_a_macro() {
    let stmts = "        x = 0.0;\n        for `HEAD x = x + 1.0;\n";
    let text = format!("`define HEAD (i; i < n; i = i + 1)\n{}", with_statements(stmts));
    marked_at("for_macro_place", &text, FIRST_PART, 1, 15);
}

/// An attribute instance in front of a first part that is no assignment: the part is
/// marked, and the attribute is no error
#[test]
fn for_first_part_behind_an_attribute_is_no_assignment() {
    let stmts = "        x = 0.0;\n        for ((* a *) i; i < n; i = i + 1) x = x + 1.0;\n";
    refused("for_first_attribute", &with_statements(stmts), &[FIRST_PART], 10, 22);
}
