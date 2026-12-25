//! Three forms that the parser took and that are errors of the source:
//!
//! - an attribute instance that is opened with `(*` and not closed with `*)`
//!   ("attribute_instance ::= (* attr_spec { , attr_spec } *)", Verilog-AMS 2023, Syntax
//!   2-4): the `(*` was taken for an attribute instance, and the text compiled as it does
//!   without it;
//! - a list of expressions in parentheses where one expression stands ("( analog_expression )",
//!   A.8.4): the first one was taken and the others were dropped, also one that names
//!   nothing;
//! - an `aliasparam` declaration and an instantiation of a module without the semicolon
//!   that ends them ("aliasparam_declaration ::= aliasparam  parameter_identifier =
//!   parameter_identifier ;", Syntax 3-2; "module_instance { , module_instance } ;", A.4.1).
//!
//! The compiler is run on each text in three modes, with LF and with CRLF line ends: it
//! ends with the error and the exit code of a source that is refused, and writes no
//! library. The forms around them that are valid compile as they did.

mod refused_forms;

use std::path::{Path, PathBuf};

use refused_forms::{compile, compiles, marked_at, refused_with, MODES, SECOND};

fn dir() -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("parser_refused_forms");
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// [`refused_with`] for a text of one file with one error, at `line` and `column`; and
/// the same with a second module behind the text
fn refused(name: &str, text: &str, error: &str, line: usize, column: usize) {
    let file = format!("{name}.va");
    refused_with(name, text, &[], &[error], Some((&file, line, column)));
    let text = format!("{text}{SECOND}");
    refused_with(name, &text, &[], &[error], Some((&file, line, column)));
}

/// `text` is refused in every mode, with whatever errors: it was refused before
fn stays_refused(name: &str, text: &str) {
    for mode in MODES {
        let (stderr, code, written) = compile(name, text, &[], mode);
        let what = format!("{name}, {mode:?}: {stderr}");
        assert!(!stderr.contains("panicked"), "{what}");
        assert_eq!(code, Some(65), "{what}");
        assert!(!written, "{what}: a library was written");
    }
}

/// The lines of a module. In front of each line with a token, an attribute instance that
/// is not closed is an error that names this token, the first one of the line. In front of
/// the other lines it is refused as well: there the name that follows is read as the
/// name of the attribute, or no item or statement follows.
const ITEMS: &[(&str, Option<&str>)] = &[
    ("`include \"disciplines.vams\"", None),
    ("module m(a, b);", Some("'module'")),
    ("    inout a, b;", Some("'inout'")),
    ("    electrical a, b;", None),
    ("    branch (a, b) br;", Some("'branch'")),
    ("    parameter real r = 1.0;", Some("'parameter'")),
    ("    localparam real lp = 2.0;", Some("'localparam'")),
    ("    real x;", Some("'real'")),
    ("    integer i;", Some("'integer'")),
    ("    string s;", Some("'string'")),
    ("    analog function real f;", Some("'analog'")),
    ("        input u;", Some("'input'")),
    ("        real u;", Some("'real'")),
    ("        f = u * lp;", None),
    ("    endfunction", None),
    ("    analog begin", Some("'analog'")),
    ("        x = 2.0;", None),
    ("        if (x > 1.0) x = 3.0;", Some("'if'")),
    ("        while (i < 1) i = i + 1;", Some("'while'")),
    ("        for (i = 0; i < 2; i = i + 1) x = x + 1.0;", Some("'for'")),
    ("        repeat (2) x = x + 1.0;", Some("'repeat'")),
    ("        case (i) 0: x = x + 1.0; default: x = x + 2.0; endcase", Some("'case'")),
    ("        begin : blk", Some("'begin'")),
    ("            real z;", Some("'real'")),
    ("            z = 1.0; x = x + z;", None),
    ("        end", None),
    ("        ;", Some("';'")),
    ("        I(br) <+ V(br) / r * x + f(x);", None),
    ("    end", None),
    ("endmodule", None),
];

/// The module of [`ITEMS`] with the line `insert` in front of its line `at` (from 0)
fn items(insert: Option<(usize, &str)>) -> String {
    let mut text = String::new();
    for (k, (line, _)) in ITEMS.iter().enumerate() {
        if let Some((at, insert)) = insert {
            if at == k {
                text.push_str(insert);
                text.push('\n');
            }
        }
        text.push_str(line);
        text.push('\n');
    }
    text
}

#[test]
fn attribute_not_closed_in_front_of_an_item() {
    compiles("attr_items", &items(None), &[]);
    for (k, (line, token)) in ITEMS.iter().enumerate().skip(1) {
        let name = format!("attr_open_{k}");
        let text = items(Some((k, "    (*")));
        match token {
            Some(token) => {
                let error = format!("unexpected token {token}; expected '*)'");
                // the line of the token is behind the one that was put in
                let column = line.len() - line.trim_start().len() + 1;
                refused(&name, &text, &error, k + 2, column);
            }
            None => stays_refused(&name, &text),
        }
    }
}

#[test]
fn attribute_not_closed_in_front_of_a_module() {
    let module = "module m;\nendmodule\n";
    let error = "unexpected token 'module'; expected '*)'";
    refused("attr_open_module", &format!("(*\n{module}"), error, 2, 1);
    refused("attr_open_comma", &format!("(* a = 1,\n{module}"), error, 2, 1);
    let second = "module n;\nendmodule\n";
    refused("attr_open_between", &format!("{module}(* a,\n{second}"), error, 4, 1);
    // the text of a macro, and an included file
    refused("attr_open_macro", &format!("`define OPEN (*\n`OPEN\n{module}"), error, 3, 1);
    let text = format!("`include \"attr_open.inc\"\n{module}");
    let at = Some(("attr_open_include.va", 2, 1));
    refused_with("attr_open_include", &text, &[("attr_open.inc", "(*\n")], &[error], at);
}

#[test]
fn attribute_not_closed_in_front_of_a_nature_or_discipline() {
    let nature = "nature Open;\n    units = \"V\";\n    access = Vopen;\n    \
                  abstol = 1e-6;\nendnature\n";
    let error = "unexpected token 'nature'; expected '*)'";
    refused("attr_open_nature", &format!("(*\n{nature}module m;\nendmodule\n"), error, 2, 1);
    let discipline = "discipline open;\n    potential Open;\nenddiscipline\n";
    let error = "unexpected token 'discipline'; expected '*)'";
    let text = format!("{nature}(*\n{discipline}module m;\nendmodule\n");
    refused("attr_open_discipline", &text, error, 7, 1);
}

/// At the end of the file two things are missing: the `*)` and what the attribute stands
/// in front of
#[test]
fn attribute_not_closed_at_the_end_of_the_file() {
    let errors = [
        "unexpected token EOF; expected '*)'",
        "unexpected token EOF; expected 'discipline', 'nature' or 'module'",
    ];
    refused_with("attr_open_end", "module m;\nendmodule\n(*\n", &[], &errors, None);
    refused_with("attr_open_end_no_line_end", "module m;\nendmodule\n(*", &[], &errors, None);
}

/// An attribute with a specification that is not closed was an error, and is the same one
#[test]
fn attribute_not_closed_behind_a_specification() {
    let error = "unexpected token 'module'; expected ',' or '*)'";
    refused("attr_open_spec", "(* a = 1\nmodule m;\nendmodule\n", error, 2, 1);
    refused("attr_open_name", "(* a\nmodule m;\nendmodule\n", error, 2, 1);
    stays_refused("attr_open_twice", "(*\n(*\nmodule m;\nendmodule\n");
    stays_refused("attr_close_alone", "*)\nmodule m;\nendmodule\n");
}

/// Attribute instances that are closed, also those that Syntax 2-4 does not have and that
/// are left as they were: no attr_spec, a comma in front of `*)`, in front of `aliasparam`
#[test]
fn attribute_closed() {
    let text = "`include \"disciplines.vams\"\n\
                (* a *)\n\
                module m(a, b);\n    \
                (* a = 1, b *) inout a, b;\n    \
                (* *) electrical a, b;\n    \
                (* a = 1, *) parameter real p = 1.0;\n    \
                (* k = 1 *) aliasparam al = p;\n    \
                (* desc = \"x\" *) real x;\n    \
                (* a *) analog begin\n        \
                (* a *) x = p;\n        \
                (* a *) if (x > 0) (* b *) x = -x;\n        \
                (* a *) ;\n        \
                x = x + (* a *) 1.0;\n        \
                I(a, b) <+ x * V(a, b);\n    \
                end\n\
                endmodule\n";
    compiles("attr_closed", text, &[]);
}

/// A module whose analog block has the statement `stmt` in its line 10, from column 9
fn with_statement(stmt: &str) -> String {
    format!(
        "`include \"disciplines.vams\"\n\
         module m(a, b);\n    \
         inout a, b;\n    \
         electrical a, b;\n    \
         parameter real p = 1.0;\n    \
         real x, arr[0:1];\n    \
         integer i;\n    \
         string s;\n    \
         analog begin\n        \
         {stmt}\n        \
         I(a, b) <+ V(a, b) * x;\n    \
         end\n\
         endmodule\n"
    )
}

/// The statement `head` followed by `tail` is refused: `tail` begins with the comma of a
/// list in parentheses
fn list_refused(name: &str, head: &str, tail: &str) {
    let text = with_statement(&format!("{head}{tail}"));
    refused(name, &text, "unexpected token ','; expected ')'", 10, 9 + head.len());
}

#[test]
fn list_in_parentheses() {
    list_refused("list_two", "x = (1.5", ", 2.5);");
    list_refused("list_comma", "x = (1.5", ", );");
    list_refused("list_three", "x = (1.5", ", 2.5, 3.5);");
    list_refused("list_nested", "x = ((1.5", ", 2.5), 3.5);");
    list_refused("list_sum", "x = 0.25 + (1.5", ", 2.5) * 2.0;");
    list_refused("list_select", "x = (1 ? 1.5 : 2.5", ", 3.5);");
    list_refused("list_string", "s = (\"one\"", ", \"two\");");
    // an expression that names nothing, a string, a call
    list_refused("list_undeclared", "x = (1.5", ", nothing);");
    list_refused("list_text", "x = (1.5", ", \"text\");");
    list_refused("list_strobe", "x = (1.5", ", $strobe(\"second\"));");
}

#[test]
fn list_in_parentheses_inside_a_statement() {
    list_refused("list_contribution", "I(a, b) <+ (1.5", ", 2.5) * V(a, b);");
    list_refused("list_if", "if ((0", ", 1)) x = 1.0;");
    list_refused("list_case", "case ((1", ", 2)) 1: x = 1.0; default: x = 2.0; endcase");
    list_refused("list_argument", "x = pow((2.0", ", 3.0), 2.0);");
    list_refused("list_access", "x = V((a", ", b));");
    list_refused("list_index", "x = arr[(1", ", 0)];");
    list_refused("list_ddt", "x = ddt((V(a, b)", ", 2.5));");
    list_refused("list_for_first", "for (i = (0", ", 1); i < 2; i = i + 1) x = x + 1.0;");
    list_refused("list_for_second", "for (i = 0; i < (2", ", 3); i = i + 1) x = x + 1.0;");
    list_refused("list_for_third", "for (i = 0; i < 2; i = i + (1", ", 2)) x = x + 1.0;");
}

#[test]
fn list_in_parentheses_of_a_parameter() {
    let module = |parameter: &str| {
        format!(
            "`include \"disciplines.vams\"\nmodule m(a, b);\n    inout a, b;\n    \
             electrical a, b;\n    {parameter}\n    analog I(a, b) <+ V(a, b) * p;\nendmodule\n"
        )
    };
    let error = "unexpected token ','; expected ')'";
    refused("list_default", &module("parameter real p = (1.5, 2.5);"), error, 5, 28);
    let range = "parameter real p = 1.5 from [(0.0, 1.0):2.0];";
    refused("list_range", &module(range), error, 5, 38);
}

/// The text of a macro, the argument of a macro and an included file
#[test]
fn list_in_parentheses_from_a_macro_or_a_file() {
    let error = ["unexpected token ','; expected ')'"];
    let text = format!("`define PAIR (1.5, 2.5)\n{}", with_statement("x = `PAIR;"));
    refused_with("list_macro", &text, &[], &error, None);
    let text = format!("`define IN(v) (v)\n{}", with_statement("x = `IN(1.5, 2.5);"));
    stays_refused("list_macro_arguments", &text);
    let text = format!("`define TWO(v, w) (v, w)\n{}", with_statement("x = `TWO(1.5, 2.5);"));
    refused_with("list_macro_text", &text, &[], &error, None);
    let text = with_statement("`include \"list.inc\"");
    let included = [("list.inc", "x = (1.5, 2.5);\n")];
    refused_with("list_include", &text, &included, &error, None);
}

/// What was refused is refused: nothing in front of a comma, nothing between two commas
#[test]
fn list_in_parentheses_without_an_expression() {
    for (name, stmt) in
        [("list_first_empty", "x = (, 1.5);"), ("list_middle_empty", "x = (1.5,, 2.5);")]
    {
        for mode in MODES {
            let (stderr, code, written) = compile(name, &with_statement(stmt), &[], mode);
            assert_eq!(code, Some(65), "{name}, {mode:?}: {stderr}");
            assert!(
                stderr.starts_with("error: unexpected token ','; expected "),
                "{name}: {stderr}"
            );
            assert!(stderr.contains("due to 1 previous errors"), "{name}, {mode:?}: {stderr}");
            assert!(!written, "{name}, {mode:?}: a library was written");
        }
    }
}

/// One expression in parentheses, and the lists that have a syntax of their own: the
/// arguments of a call, the events of an event control, the nets of a branch, the values
/// of an array
#[test]
fn one_expression_in_parentheses() {
    let text = "`include \"disciplines.vams\"\n\
                module m(a, b);\n    \
                inout a, b;\n    \
                electrical a, b;\n    \
                parameter real p = (1.0) from [(0.0):(2.0)];\n    \
                parameter real q[0:1] = '{1.0, 2.0};\n    \
                real x, arr[0:1];\n    \
                analog begin\n        \
                x = (1.5);\n        \
                x = ((1.5) + (2.5)) * (x);\n        \
                x = max((1.0), pow(2.0, (3.0)));\n        \
                @(initial_step or final_step) $strobe(\"%g\", (p));\n        \
                arr[(1)] = q[(0)];\n        \
                I(a, b) <+ V(a, b) * (x);\n    \
                end\n\
                endmodule\n";
    compiles("paren_valid", text, &[]);
}

/// The module `leaf` and a module with the items `items`, which begin in line 12
fn with_items(items: &str) -> String {
    format!(
        "`include \"disciplines.vams\"\n\
         module leaf(a, b);\n    \
         inout a, b;\n    \
         electrical a, b;\n    \
         parameter real r = 1.0;\n    \
         analog I(a, b) <+ V(a, b) / r;\n\
         endmodule\n\
         module m(a, b);\n    \
         inout a, b;\n    \
         electrical a, b;\n    \
         parameter real p = 1.0;\n\
         {items}    \
         analog I(a, b) <+ V(a, b) * p;\n\
         endmodule\n"
    )
}

#[test]
fn aliasparam_without_semicolon() {
    let error = "unexpected token 'real'; expected ';'";
    refused("alias_real", &with_items("    aliasparam al = p\n    real x;\n"), error, 13, 5);
    let error = "unexpected token 'aliasparam'; expected ';'";
    let items = "    aliasparam al = p\n    aliasparam am = p;\n";
    refused("alias_alias", &with_items(items), error, 13, 5);
    let error = "unexpected token 'analog'; expected ';'";
    refused("alias_analog", &with_items("    aliasparam al = p\n"), error, 13, 5);
    // the last item of the module
    let module = "module m;\n    parameter real p = 1.0;\n    aliasparam al = p\nendmodule\n";
    refused("alias_end", module, "unexpected token 'endmodule'; expected ';'", 4, 1);
}

#[test]
fn instantiation_without_semicolon() {
    let error = "unexpected token 'real'; expected ';'";
    refused("inst_real", &with_items("    leaf x1(a, b)\n    real x;\n"), error, 13, 5);
    let items = "    leaf #(.r(2.0)) x1(a, b), x2(a, b)\n    real x;\n";
    refused("inst_two", &with_items(items), error, 13, 5);
    // the last item of the module
    let module = "module leaf;\nendmodule\nmodule m;\n    leaf x1()\nendmodule\n";
    refused("inst_end", module, "unexpected token 'endmodule'; expected ';'", 5, 1);
}

/// The text of a macro and an included file
#[test]
fn missing_semicolon_from_a_macro_or_a_file() {
    let error = ["unexpected token 'real'; expected ';'"];
    let text = format!("`define AL aliasparam al = p\n{}", with_items("    `AL\n    real x;\n"));
    refused_with("alias_macro", &text, &[], &error, None);
    let text = format!("`define INST leaf x1(a, b)\n{}", with_items("    `INST\n    real x;\n"));
    refused_with("inst_macro", &text, &[], &error, None);
    let text = with_items("`include \"items.inc\"\n    real x;\n");
    let included = [("items.inc", "    aliasparam al = p\n")];
    refused_with("items_include", &text, &included, &error, None);
    let included = [("items.inc", "    leaf x1(a, b)\n")];
    refused_with("items_include", &text, &included, &error, None);
}

#[test]
fn with_semicolon() {
    let items =
        "    aliasparam al = p;\n    leaf x1(a, b);\n    leaf #(.r(2.0)) x2(a, b), x3(a, b);\n";
    compiles("items_valid", &with_items(items), &[]);
}

/// The attribute instance that the text of a macro opens: the token behind it is marked
#[test]
fn place_of_an_attribute_not_closed_from_a_macro() {
    let text = "`define OPEN (*\n`OPEN\nmodule m;\nendmodule\n";
    marked_at("attr_open_macro_place", text, "unexpected token 'module'; expected '*)'", 3, 1);
}

/// The list that is the text of a macro is marked in that text, at its comma
#[test]
fn place_of_a_list_in_parentheses_from_a_macro() {
    let text = format!("`define PAIR (1.5, 2.5)\n{}", with_statement("x = `PAIR;"));
    marked_at("list_macro_place", &text, "unexpected token ','; expected ')'", 1, 18);
}

/// The declaration without its semicolon is the text of a macro: the token behind the
/// call of the macro is marked
#[test]
fn place_of_a_missing_semicolon_behind_a_macro() {
    let text = format!("`define AL aliasparam al = p\n{}", with_items("    `AL\n    real x;\n"));
    marked_at("alias_macro_place", &text, "unexpected token 'real'; expected ';'", 14, 5);
}
