//! A module without a list of ports that declares ports in its body compiled, and its
//! library had these ports. It is an error of the source: of the two forms of a module
//! (Verilog-AMS 2023, Syntax 2-5), "list_of_ports ; { module_item }" has port declarations
//! among its items and "[ list_of_port_declarations ] ; { non_port_module_item }" has
//! none. Such a module is refused as one with an empty list of ports (`module m();`) is.
//!
//! The compiler is run on each text in three modes, with LF and with CRLF line ends: it
//! ends with the error and the exit code of a source that is refused, and writes no
//! library. The forms around it that are valid compile as they did.

mod refused_forms;

use std::path::{Path, PathBuf};

use refused_forms::{compiles, marked_at, refused, refused_with};

fn dir() -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("module_ports_refused_forms");
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

const INCLUDE: &str = "`include \"disciplines.vams\"\n";

/// The rest of a module with the nets `a` and `b`
const BODY: &str = "    electrical a, b;\n    analog I(a, b) <+ V(a, b);\nendmodule\n";

const LEAF: &str = "module leaf(a, b);\n    inout a, b;\n    electrical a, b;\n    \
                    analog I(a, b) <+ V(a, b);\nendmodule\n";

fn port(name: &str) -> String {
    format!("port '{name}' was not declared in the module head")
}

#[test]
fn ports_in_the_body_of_a_module_without_a_list() {
    let (a, b) = (port("a"), port("b"));
    let text = format!("{INCLUDE}module m;\n    inout a, b;\n{BODY}");
    refused("ports_two", &text, &[&a, &b], 3, 11);
    let text = format!("{INCLUDE}module m;\n    input a;\n{BODY}");
    refused("ports_input", &text, &[&a], 3, 11);
    let text = format!("{INCLUDE}module m;\n    output b;\n{BODY}");
    refused("ports_output", &text, &[&b], 3, 12);
    // with a discipline, and a bus
    let text = format!(
        "{INCLUDE}module m;\n    inout electrical a;\n    output electrical b;\n    \
         analog I(a, b) <+ V(a, b);\nendmodule\n"
    );
    refused("ports_discipline", &text, &[&a, &b], 3, 22);
    let text = format!(
        "{INCLUDE}module m;\n    inout [1:0] a;\n    electrical [1:0] a;\n    \
         analog I(a[0], a[1]) <+ V(a[0], a[1]);\nendmodule\n"
    );
    refused("ports_bus", &text, &[&a], 3, 17);
}

/// A module that instantiates another one
#[test]
fn ports_in_the_body_of_a_module_with_an_instance() {
    let text = format!(
        "{INCLUDE}{LEAF}module top;\n    inout p, n;\n    electrical p, n;\n    \
         leaf x1(p, n);\nendmodule\n"
    );
    refused("ports_top", &text, &[&port("p"), &port("n")], 8, 11);
}

/// The text of a macro and an included file
#[test]
fn ports_from_a_macro_or_a_file() {
    let (a, b) = (port("a"), port("b"));
    let text = format!("{INCLUDE}`define PORTS inout a, b;\nmodule m;\n    `PORTS\n{BODY}");
    refused_with("ports_macro", &text, &[], &[&a, &b], None);
    let text = format!("{INCLUDE}module m;\n`include \"ports.inc\"\n{BODY}");
    let included = [("ports.inc", "    inout a, b;\n")];
    refused_with("ports_include", &text, &included, &[&a, &b], Some(("ports.inc", 1, 11)));
}

/// An empty list of ports, and a list without the port: as before
#[test]
fn ports_in_the_body_of_a_module_with_a_list() {
    let (a, b) = (port("a"), port("b"));
    let text = format!("{INCLUDE}module m();\n    inout a, b;\n{BODY}");
    refused("ports_empty_list", &text, &[&a, &b], 3, 11);
    let text = format!("{INCLUDE}module m(a);\n    inout a, b;\n{BODY}");
    refused("ports_not_in_list", &text, &[&b], 3, 14);
}

/// A list of ports with the declarations in the body, the declarations in the list, and
/// a module without a list that has no port: with nets, with an analog function (whose
/// arguments are declared like ports), with an instance
#[test]
fn ports_in_the_list_and_no_ports() {
    compiles("ports_list", &format!("{INCLUDE}module m(a, b);\n    inout a, b;\n{BODY}"), &[]);
    compiles("ports_declared", &format!("{INCLUDE}module m(inout a, b);\n{BODY}"), &[]);
    let text = format!(
        "{INCLUDE}module m(inout electrical a, inout electrical b);\n    \
         analog I(a, b) <+ V(a, b);\nendmodule\n"
    );
    compiles("ports_declared_discipline", &text, &[]);
    let text = format!(
        "{INCLUDE}module m;\n    electrical a, b;\n    real x;\n    analog function real f;\n        \
         input u;\n        real u;\n        f = u;\n    endfunction\n    analog begin\n        \
         x = f(1.0);\n        I(a, b) <+ V(a, b) - x;\n    end\nendmodule\n"
    );
    compiles("ports_none", &text, &[]);
    let text = format!(
        "{INCLUDE}{LEAF}module top;\n    electrical p, n;\n    leaf x1(p, n);\nendmodule\n"
    );
    compiles("ports_none_instance", &text, &[]);
}

/// A head that the parser reports is no module without a list of ports: the errors are
/// those that there were, without one for each port of the body
#[test]
fn ports_in_the_body_of_a_module_whose_head_is_an_error() {
    let name = "unexpected token identifier; expected ';'";
    let heads: [(&str, &str, &[&str]); 5] = [
        (
            "head_parameters",
            "m #(parameter real r = 1.0) (a, b)",
            &["unexpected token '#'; expected ';'", "'b' was already declared in this scope"],
        ),
        ("head_brackets", "m [a, b]", &["unexpected token '['; expected ';'"]),
        ("head_attribute", "m (* a *) (a, b)", &["unexpected token '(*'; expected ';'"]),
        (
            "head_no_parenthesis",
            "m a, b)",
            &[
                name,
                "'a' was not found in the current scope",
                "multiple discipline declarations for net 'b'",
            ],
        ),
        (
            "head_two_names",
            "m n(a, b)",
            &[
                name,
                "'n' was not found in the current scope",
                "multiple discipline declarations for net 'a'",
                "'n' was not found in the current scope",
                "multiple discipline declarations for net 'b'",
                "invalid destination for branch contribution",
            ],
        ),
    ];
    for (name, head, errors) in heads {
        let text = format!("{INCLUDE}module {head};\n    inout a, b;\n{BODY}");
        refused_with(name, &text, &[], errors, None);
        marked_at(name, &text, errors[0], 2, 10);
    }
}

/// The port that the text of a macro declares is marked in that text
#[test]
fn place_of_a_port_from_a_macro() {
    let text = format!("{INCLUDE}`define PORTS inout a, b;\nmodule m;\n    `PORTS\n{BODY}");
    marked_at("ports_macro_place", &text, &port("a"), 2, 21);
}
