//! The port connections of an instantiation (Verilog-AMS 2023, 6.5.4 to 6.5.6).
//!
//! "One way to connect the ports listed in a module instantiation with the ports defined by
//! the instantiated module is via an ordered list—that is, the ports listed for the module
//! instance shall be in the same order as the ports listed in the module definition." (6.5.4)
//!
//! "The name of port shall be the name specified in the module definition." "The name of
//! port cannot be a bit select or a part select." "The port expression is optional so the
//! instantiating module can document the existence of the port without connecting it to
//! anything. The parentheses are required." "The two types of module port connections can
//! not be mixed; connections to the ports of a particular module instance shall be all by
//! order or all by name." (6.5.5)
//!
//! "When a module is instantiated, all of its ports need not be connected." (6.5.6)
//!
//! A list that breaks one of these rules is an error and the file does not compile, and so
//! is one that the parser does not understand ([`port_errors`]). A list that keeps them
//! connects what it says, a bus port bit by bit, and a port that is not connected is a node
//! of its own ([`ports`]).
//!
//! The port expression can be "a vector net formed as a result of the concatenation
//! operator" (6.5.5), and "a vector port can be connected to a vector net or concatenated
//! net expression of the matching width. In other words, the sizes of the ports and net
//! need to match." (6.5.7.1) The leftmost net of the concatenation is the leftmost bit of
//! the port ([`concatenations`]).
//!
//! What a port is connected to is a net of the module that has the instance: "a simple net
//! identifier", "a scalar member of a vector net or port declared within the module", "a
//! sub-range of a vector net or port declared within the module" or a concatenation (6.5.5).
//! Anything else is refused once, at the connection ([`not_a_net`]).
//!
//! "Nets can be used in structural descriptions without being declared. In this case, the
//! net's discipline and domain binding will be determined by discipline resolution" (3.6.5):
//! a name of a port connection that the module does not declare is a net of the module, of
//! the discipline of the ports that it is connected to ([`implicit_nets`]).
//!
//! "A scalar port can be connected to a scalar net and a vector port can be connected to a
//! vector net or concatenated net expression of the matching width. In other words, the
//! sizes of the ports and net need to match." (6.5.7.1): a net at a bus port and a bus at a
//! scalar port are refused. At the scalar port of an array of instances a bus has one bit
//! for each instance ([`sizes`]).
//!
//! The hierarchy detection functions (9.19): "the value is fixed during elaboration".
//! `$param_given`: "The return value shall be one (1) if the parameter was overridden, either
//! by a defparam statement or by a module instance parameter value assignment, and zero (0)
//! otherwise." `$port_connected`: "The return value shall be one (1) if the port was
//! connected to a net (by order or by name) when the module was instantiated, and zero (0)
//! otherwise. Note that the port may be connected to a net that has no other connections,
//! but $port_connected() shall still return one." In the module of an instance they have the
//! value that the instantiation gives them ([`detection`]).
//!
//! The parameter assignments of an instantiation are all by order or all by name (Syntax
//! 6-2). By name: "The parameter expression is optional so the instantiating module can
//! document the existence of a parameter without assigning anything to it. The parentheses
//! are required and in this case the parameter retains its default value. Once a parameter is
//! assigned a value, there shall not be another assignment to this parameter name." (6.3.3)
//! An alias "allows an alternate name to be used when overriding module parameter values",
//! and "it shall be an error to specify an override for a parameter by its original name and
//! one or more aliases, or by more than one alias" (3.4.7) ([`parameter_lists`]).

use std::panic::{catch_unwind, AssertUnwindSafe};

use camino::Utf8PathBuf;
use mini_harness::Result;

use crate::load::{osdi_str, EvalFlags, OsdiDescriptor};
use crate::{compile_and_load_modules, compiles, refusal};

/// `top(a, b, c, w)` with `inst`, an instantiation of `leaf(p, n)`, of `bus2(d, c)` or of
/// `in2(d, c)`, which is `bus2` with an input port
fn src(inst: &str) -> String {
    format!(
        r#"`include "disciplines.vams"
module leaf(p, n);
    inout p, n;
    electrical p, n;
    parameter real g = 1m;
    analog I(p, n) <+ g * V(p, n);
endmodule
module bus2(d, c);
    inout [1:0] d;
    inout c;
    electrical [1:0] d;
    electrical c;
    analog begin
        I(d[0], c) <+ 1m * V(d[0], c);
        I(d[1], c) <+ 2m * V(d[1], c);
    end
endmodule
module in2(d, c);
    input [1:0] d;
    inout c;
    electrical [1:0] d;
    electrical c;
    analog begin
        I(d[0], c) <+ 1m * V(d[0], c);
        I(d[1], c) <+ 2m * V(d[1], c);
    end
endmodule
module top(a, b, c, w);
    inout a, b, c;
    inout [1:0] w;
    electrical a, b, c;
    electrical [1:0] w;
    {inst}
    analog begin
        I(a, b) <+ 1u * V(a, b);
        I(c, b) <+ 1u * V(c, b);
        I(w[0], b) <+ 1u * V(w[0], b);
        I(w[1], b) <+ 1u * V(w[1], b);
    end
endmodule
"#
    )
}

fn module(libs: &'static [OsdiDescriptor], name: &str) -> &'static OsdiDescriptor {
    libs.iter()
        .find(|desc| unsafe { osdi_str(desc.name) } == name)
        .unwrap_or_else(|| panic!("module {name} was compiled"))
}

const TERMINALS: [&str; 5] = ["a", "b", "c", "w[0]", "w[1]"];

/// The voltage of a node: of a terminal, or of the node of a port that is left open
fn voltage(node: &str) -> f64 {
    match node {
        "a" => 1.0,
        "b" => 0.25,
        "c" => 0.5,
        "w[0]" => 2.0,
        "w[1]" => 3.0,
        _ => 0.125,
    }
}

/// A conductance between two nodes
type Branch = (f64, &'static str, &'static str);

/// What `top` has without an instance
const BASE: [Branch; 4] =
    [(1e-6, "a", "b"), (1e-6, "c", "b"), (1e-6, "w[0]", "b"), (1e-6, "w[1]", "b")];

/// The current that leaves `node` through `branches`
fn current(branches: &[Branch], node: &str) -> f64 {
    branches
        .iter()
        .map(|&(g, hi, lo)| {
            let i = g * (voltage(hi) - voltage(lo));
            if hi == node {
                i
            } else if lo == node {
                -i
            } else {
                0.0
            }
        })
        .sum()
}

pub fn ports() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    // the instantiation and what it adds to the circuit
    let cases: [(&str, &[Branch]); 19] = [
        // by order and by name
        ("leaf x1(a, b);", &[(1e-3, "a", "b")]),
        ("leaf x1(.n(b), .p(a));", &[(1e-3, "a", "b")]),
        ("leaf #(.g(4m)) x1(.p(c), .n(a));", &[(4e-3, "c", "a")]),
        ("leaf x1(c, b), x2(a, b);", &[(1e-3, "c", "b"), (1e-3, "a", "b")]),
        // ports that are not connected
        ("leaf x1(a);", &[(1e-3, "a", "x1__open__n")]),
        ("leaf x1(a, );", &[(1e-3, "a", "x1__open__n")]),
        ("leaf x1(, b);", &[(1e-3, "x1__open__p", "b")]),
        ("leaf x1(.p(a), .n());", &[(1e-3, "a", "x1__open__n")]),
        ("leaf x1(.p(a));", &[(1e-3, "a", "x1__open__n")]),
        ("leaf x1(.n(b));", &[(1e-3, "x1__open__p", "b")]),
        ("leaf x1();", &[(1e-3, "x1__open__p", "x1__open__n")]),
        // a bus port
        ("bus2 x1(w, b);", &[(1e-3, "w[0]", "b"), (2e-3, "w[1]", "b")]),
        ("bus2 x1(.c(b), .d(w));", &[(1e-3, "w[0]", "b"), (2e-3, "w[1]", "b")]),
        ("bus2 x1(w[1:0], b);", &[(1e-3, "w[0]", "b"), (2e-3, "w[1]", "b")]),
        ("bus2 x1(w[0:1], b);", &[(2e-3, "w[0]", "b"), (1e-3, "w[1]", "b")]),
        ("bus2 x1(.d(w[0:1]), .c(a));", &[(2e-3, "w[0]", "a"), (1e-3, "w[1]", "a")]),
        ("bus2 x1(w);", &[(1e-3, "w[0]", "x1__open__c"), (2e-3, "w[1]", "x1__open__c")]),
        ("bus2 x1(.d(w));", &[(1e-3, "w[0]", "x1__open__c"), (2e-3, "w[1]", "x1__open__c")]),
        // an array of instances: one for each bit of the bus
        ("leaf x[0:1](w, b);", &[(1e-3, "w[0]", "b"), (1e-3, "w[1]", "b")]),
    ];

    connects("ports", &cases)
}

/// Compiles `top` with each instantiation, with `-s` and without, and compares its nodes
/// and the current that leaves each of them with what the instantiation adds to the circuit
fn connects(name: &str, cases: &[(&str, &[Branch])]) -> Result<()> {
    for compact in [true, false] {
        for (k, (inst, added)) in cases.iter().enumerate() {
            let root_file = Utf8PathBuf::try_from(std::env::temp_dir())?
                .join(format!("openvaf_instances_{name}_{compact}_{k}.va"));
            std::fs::write(&root_file, src(inst))?;
            let libs = compile_and_load_modules(&root_file, compact);
            let desc = module(libs, "top");
            assert_eq!(desc.num_terminals, 5, "compact={compact} {inst}");

            let branches: Vec<Branch> = BASE.iter().chain(added.iter()).copied().collect();
            let mut open: Vec<&str> = added
                .iter()
                .flat_map(|&(_, hi, lo)| [hi, lo])
                .filter(|node| !TERMINALS.contains(node))
                .collect();
            open.sort_unstable();
            open.dedup();
            // a port that is not connected is a node of the instance, and no other is added
            let mut nodes: Vec<_> =
                desc.nodes().iter().map(|node| unsafe { osdi_str(node.name) }).collect();
            nodes.sort_unstable();
            let mut expected: Vec<&str> = TERMINALS.iter().chain(&open).copied().collect();
            expected.sort_unstable();
            assert_eq!(nodes, expected, "compact={compact} {inst}: nodes");

            let model = desc.new_model();
            model.process_params()?;
            let mut instance = model.new_instance();
            let mut sim = instance.mock_simulation(&model, desc.num_terminals, 300.0)?;
            for node in &expected {
                sim.set_voltage(node, voltage(node));
            }
            instance.eval(&model, &mut sim, EvalFlags::ANALYSIS_DC);
            instance.load_dae(&model, &mut sim);
            for node in &expected {
                let (i, i_exp) = (sim.read_residual(node).0, current(&branches, node));
                assert!(
                    (i - i_exp).abs() <= 1e-12 * i_exp.abs().max(1e-9),
                    "compact={compact} {inst}: {i:e} A leaves {node}, expected {i_exp:e} A"
                );
            }
        }
    }
    Ok(())
}

/// The bits of `d` are `d[1]` (2 mS to `c`) and `d[0]` (1 mS to `c`), in this order: the
/// leftmost net of a concatenation is `d[1]`.
pub fn concatenations() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    let cases: [(&str, &[Branch]); 17] = [
        ("bus2 x1({a, c}, b);", &[(2e-3, "a", "b"), (1e-3, "c", "b")]),
        ("bus2 x1({c, a}, b);", &[(2e-3, "c", "b"), (1e-3, "a", "b")]),
        ("bus2 x1(.c(b), .d({w[0], a}));", &[(2e-3, "w[0]", "b"), (1e-3, "a", "b")]),
        // a bus in the order of its range, a part-select in the order that it is written
        ("bus2 x1({w}, b);", &[(2e-3, "w[1]", "b"), (1e-3, "w[0]", "b")]),
        ("bus2 x1({w[0:1]}, b);", &[(2e-3, "w[0]", "b"), (1e-3, "w[1]", "b")]),
        ("bus2 x1({w[1:1], w[0]}, a);", &[(2e-3, "w[1]", "a"), (1e-3, "w[0]", "a")]),
        // concatenations in a concatenation, and a concatenation of one net
        ("bus2 x1({{a}, {{c}}}, {b});", &[(2e-3, "a", "b"), (1e-3, "c", "b")]),
        ("leaf x1({a}, {w[1]});", &[(1e-3, "a", "w[1]")]),
        ("leaf x1(.n({c}), .p({w[0:0]}));", &[(1e-3, "w[0]", "c")]),
        // the same net twice, and a port that is left open
        ("bus2 x1({a, a}, b);", &[(2e-3, "a", "b"), (1e-3, "a", "b")]),
        ("bus2 x1({a, c});", &[(2e-3, "a", "x1__open__c"), (1e-3, "c", "x1__open__c")]),
        // two instances
        ("bus2 x1({a, c}, b), x2({c, a}, b);", &[(3e-3, "a", "b"), (3e-3, "c", "b")]),
        // a replication, at an input port
        ("in2 x1({2{a}}, b);", &[(3e-3, "a", "b")]),
        ("in2 x1({{1{c}}, a}, b);", &[(2e-3, "c", "b"), (1e-3, "a", "b")]),
        ("in2 x1({{0{w}}, c, {1 - 1{a}}, a}, b);", &[(2e-3, "c", "b"), (1e-3, "a", "b")]),
        ("in2 x1({1{w}}, b);", &[(2e-3, "w[1]", "b"), (1e-3, "w[0]", "b")]),
        // an array of instances: each one is connected to the concatenation
        ("bus2 x[0:1]({a, c}, b);", &[(4e-3, "a", "b"), (2e-3, "c", "b")]),
    ];
    connects("concatenations", &cases)?;

    // the instantiation and what the compiler says of it
    let wrong = [
        // "the sizes of the ports and net need to match"
        (
            "bus2 x1({a, b, c}, b);",
            "width mismatch connecting '{a, b, c}' (3 nets) to bus port 'd' (2 bits)",
        ),
        ("bus2 x1({a}, b);", "width mismatch connecting '{a}' (1 net) to bus port 'd' (2 bits)"),
        ("bus2 x1({w, a}, b);", "'{w, a}' (3 nets) to bus port 'd' (2 bits)"),
        ("leaf x1({a, c}, b);", "'{a, c}' has 2 nets and cannot connect to scalar port 'p'"),
        ("leaf x1({w}, b);", "'{w}' has 2 nets and cannot connect to scalar port 'p'"),
        // what is no net
        ("bus2 x1({a, 1}, b);", "'1' in the concatenation '{a, 1}' is not a net"),
        ("bus2 x1({a, a + c}, b);", "'a + c' in the concatenation '{a, a + c}' is not a net"),
        ("bus2 x1('{a, c}, b);", "'{a, c} is an assignment pattern, not a concatenation"),
        // bits that the bus does not have
        ("bus2 x1({w[2:1]}, b);", "bus slice 'w[2:1]' is outside the declared range of 'w'"),
        ("bus2 x1({w[2], a}, b);", "'w[2]' is outside the declared range of 'w'"),
        ("bus2 x1({a[0], c}, b);", "'a[0]' does not name a bit of a bus"),
        // a replication at an inout port, without a constant, without a net
        (
            "bus2 x1({2{a}}, b);",
            "'{2{a}}' has a replication and cannot be connected to the inout port 'd'",
        ),
        ("in2 x1({g{a}}, b);", "the replication constant of '{g{a}}' is not made of integer"),
        ("in2 x1({0-2{a}}, b);", "of '{0-2{a}}' is not a constant integer of zero or more"),
        ("in2 x1({0{a}}, b);", "the concatenation '{0{a}}' has no net to connect to port 'd'"),
        ("in2 x1({3{a}}, b);", "'{3{a}}' (3 nets) to bus port 'd' (2 bits)"),
        // a concatenation is not split over the instances of an array
        ("leaf x[0:1]({a, c}, b);", "not split over the instances of an array"),
    ];
    refuses("concatenation", &wrong)
}

/// Compiles `top` with each instantiation, with `-s` and without: the port connection is
/// refused with the message, once, at the line of the instantiation in the file as it was
/// written, and no library is written
fn refuses(name: &str, wrong: &[(&str, &str)]) -> Result<()> {
    for compact in [true, false] {
        for (k, (inst, message)) in wrong.iter().enumerate() {
            let root_file = Utf8PathBuf::try_from(std::env::temp_dir())?
                .join(format!("openvaf_instances_{name}_errors_{compact}_{k}.va"));
            let source = src(inst);
            std::fs::write(&root_file, &source)?;
            let said = refusal(&root_file, compact)
                .unwrap_or_else(|| panic!("compact={compact}: {inst} is not refused"));
            let what = format!("compact={compact}: {inst}: {said}");
            assert!(said.contains(message), "{what}");
            assert_eq!(said.matches("-->").count(), 1, "{what}");
            let line = 1 + source.lines().position(|line| line.trim() == *inst).unwrap();
            assert!(said.contains(&format!("--> {root_file}:{line}:")), "{what}");
            assert!(!crate::lib_file_of(&root_file, compact).exists(), "{what}");
        }
    }
    Ok(())
}

/// The sizes of a port and of what it is connected to match. Before, `bus2 x1(a, b);` tied
/// the net `a` to both bits of the port without a word.
pub fn sizes() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    // an array of instances: a bus at a scalar port has one bit for each instance, the
    // lowest bit for the lowest index
    let cases: [(&str, &[Branch]); 5] = [
        ("leaf x[1:0](a, w);", &[(1e-3, "a", "w[0]"), (1e-3, "a", "w[1]")]),
        ("leaf x[4:5](.n(b), .p(w));", &[(1e-3, "w[0]", "b"), (1e-3, "w[1]", "b")]),
        ("leaf x[-1:0](w, c);", &[(1e-3, "w[0]", "c"), (1e-3, "w[1]", "c")]),
        // an array of one instance, and a net at the port of both instances
        ("leaf x[7:7](a, c);", &[(1e-3, "a", "c")]),
        ("leaf x[0:1](a, w[1]);", &[(1e-3, "a", "w[1]"), (1e-3, "a", "w[1]")]),
    ];
    connects("sizes", &cases)?;

    let wrong = [
        ("bus2 x1(a, b);", "width mismatch connecting 'a' (1 net) to bus port 'd' (2 bits)"),
        ("bus2 x1(.c(b), .d(c));", "connecting 'c' (1 net) to bus port 'd' (2 bits)"),
        ("bus2 x1(w[0:0], b);", "connecting 'w[0:0]' (1 net) to bus port 'd' (2 bits)"),
        ("leaf x1(w, b);", "the bus 'w' has 2 bits and cannot connect to scalar port 'p'"),
        ("leaf x1(a, w);", "the bus 'w' has 2 bits and cannot connect to scalar port 'n'"),
        (
            "leaf x[0:2](w, b);",
            "the bus 'w' has 2 bits and cannot connect to scalar port 'p' of 3 instances",
        ),
        (
            "leaf x[3:3](a, w);",
            "the bus 'w' has 2 bits and cannot connect to scalar port 'n' of 1 instance",
        ),
    ];
    refuses("sizes", &wrong)
}

/// A name of a port connection that the module does not declare is a net of the module.
/// Before, `leaf x1(a, n1), x2(n1, b);` was refused, and before that its errors were those
/// of the text that the instances are flattened to.
pub fn implicit_nets() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    let cases: [(&str, &[Branch]); 6] = [
        ("leaf x1(a, n1), x2(n1, b);", &[(1e-3, "a", "n1"), (1e-3, "n1", "b")]),
        ("leaf x1(.n(n1), .p(a));", &[(1e-3, "a", "n1")]),
        (
            "leaf x1(a, n1);\n    leaf #(.g(3m)) x2(n1, n2), x3(n2, c);",
            &[(1e-3, "a", "n1"), (3e-3, "n1", "n2"), (3e-3, "n2", "c")],
        ),
        // in a concatenation, and at the port of every instance of an array
        (
            "bus2 x1({n1, a}, b);\n    leaf x2(n1, c);",
            &[(2e-3, "n1", "b"), (1e-3, "a", "b"), (1e-3, "n1", "c")],
        ),
        (
            "leaf x[0:1](w, n1);\n    leaf y(n1, b);",
            &[(1e-3, "w[0]", "n1"), (1e-3, "w[1]", "n1"), (1e-3, "n1", "b")],
        ),
        // with the name of a port of another module
        ("leaf x1(a, p), x2(p, b);", &[(1e-3, "a", "p"), (1e-3, "p", "b")]),
    ];
    connects("implicit_nets", &cases)?;

    // such a net is one net
    let wrong = [
        ("bus2 x1(n1, b);", "width mismatch connecting 'n1' (1 net) to bus port 'd' (2 bits)"),
        ("leaf x1(a, n1[0]);", "'n1[0]' does not name a bit of a bus"),
    ];
    refuses("implicit_nets", &wrong)
}

/// A port on what is no net of the module: refused with one message for the connection, at
/// its place in the file as it was written, however many instances the module has.
pub fn not_a_net() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    // the instantiation of `top`, the instantiation of `mid`, where the message points,
    // the message
    let wrong = [
        ("leaf x1(a, K);", "", "leaf x1(a, K);", "'K' is a parameter of module 'top', not a net"),
        ("leaf x1(a, x);", "", "leaf x1(a, x);", "'x' is a variable of module 'top', not a net"),
        ("leaf x1(a, br);", "", "leaf x1(a, br);", "'br' is a branch of module 'top', not a net"),
        (
            "leaf x1(a, x1);",
            "",
            "leaf x1(a, x1);",
            "'x1' is an instance of module 'top', not a net",
        ),
        ("leaf x1(a, nosuch[0]);", "", "leaf x1(a, nosuch[0]);", "does not name a bit of a bus"),
        ("leaf x1(a, 1);", "", "leaf x1(a, 1);", "'1' is not a net"),
        ("leaf x1(a, a + c);", "", "leaf x1(a, a + c);", "'a + c' is not a net"),
        ("leaf x1(a, V(c));", "", "leaf x1(a, V(c));", "'V(c)' is not a net"),
        ("leaf x1(a, w[K]);", "", "leaf x1(a, w[K]);", "the index of 'w[K]' is not made of"),
        ("leaf x1(a, w[2]);", "", "leaf x1(a, w[2]);", "'w[2]' is outside the declared range"),
        ("leaf x1(a, c[0]);", "", "leaf x1(a, c[0]);", "'c[0]' does not name a bit of a bus"),
        ("bus2 x1({a, K}, b);", "", "bus2 x1({a, K}, b);", "'K' is a parameter of module 'top'"),
        // in a module that has no instance, one instance and three
        ("leaf x1(a, b);", "leaf u1(p, M);", "leaf u1(p, M);", "'M' is a parameter of module"),
        ("mid x1(a, b);", "leaf u1(p, M);", "leaf u1(p, M);", "'M' is a parameter of module"),
        (
            "mid x1(a, b), x2(a, c), x3(c, b);",
            "leaf u1(p, M);",
            "leaf u1(p, M);",
            "'M' is a parameter of module 'mid', not a net",
        ),
    ];
    for compact in [true, false] {
        for (k, (inst, inner, place, message)) in wrong.iter().enumerate() {
            let root_file = Utf8PathBuf::try_from(std::env::temp_dir())?
                .join(format!("openvaf_instances_not_a_net_{compact}_{k}.va"));
            let source = src(inst)
                .replace(
                    "    electrical [1:0] w;\n",
                    "    electrical [1:0] w;\n    parameter integer K = 1;\n    real x;\n    \
                     branch (a, b) br;\n",
                )
                .replace(
                    "module top(",
                    &format!(
                        "module mid(p, n);\n    inout p, n;\n    electrical p, n;\n    \
                         parameter integer M = 1;\n    {inner}\nendmodule\nmodule top("
                    ),
                );
            std::fs::write(&root_file, &source)?;
            let said = refusal(&root_file, compact)
                .unwrap_or_else(|| panic!("compact={compact}: {inst} {inner} is not refused"));
            let what = format!("compact={compact}: {inst} {inner}: {said}");
            assert!(said.contains(message), "{what}");
            // once, in the file as it was written, at the line of the connection
            assert_eq!(said.matches("-->").count(), 1, "{what}");
            let line = 1 + source.lines().position(|line| line.trim() == *place).unwrap();
            assert!(said.contains(&format!("--> {root_file}:{line}:")), "{what}");
            assert!(!crate::lib_file_of(&root_file, compact).exists(), "{what}");
        }
    }
    Ok(())
}

pub fn port_errors() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    let wrong = [
        // one connection too many
        "leaf x1(a, b, c);",
        "bus2 x1(w, b, c);",
        "leaf x1(a, b), x2(a, b, c);",
        // a name that is no port
        "leaf x1(.p(a), .q(b));",
        "bus2 x1(.d(w), .e(b));",
        // by order and by name
        "leaf x1(a, .n(b));",
        "leaf x1(.p(a), b);",
        // a port twice
        "leaf x1(.p(a), .p(c), .n(b));",
        "bus2 x1(.d(w), .c(a), .d(w));",
        // what the parser does not understand
        "leaf x1(.p a, .n(b));",
        "leaf x1(a, b",
        "leaf x1(a b);",
        "leaf #(.g 2m) x1(a, b);",
        "leaf #(2m x1(a, b);",
        "bus2 x1(.d[0](a), .c(b));",
    ];
    for compact in [true, false] {
        for (k, inst) in wrong.iter().enumerate() {
            let root_file = Utf8PathBuf::try_from(std::env::temp_dir())?
                .join(format!("openvaf_instances_port_errors_{compact}_{k}.va"));
            std::fs::write(&root_file, src(inst))?;
            assert!(!compiles(&root_file, compact), "compact={compact}: {inst} compiles");
        }
    }
    Ok(())
}

/// `top(a, b, c, w)` with an instantiation of one of these modules. The conductance of each
/// from `p` to `n` says what the instantiation told it:
///
/// - `unit`: 1 mS, `g` is assigned; 2 mS, `h` is; 4 mS, `s` is connected; 8 mS, the default
///   value of a parameter saw `g` assigned; 16 mS, a local parameter saw `h` assigned; and
///   `g + 3 * h` (7 uS with the default values)
/// - `mid`, which has an instance of `unit`: 32 mS, `q` is assigned; 64 mS, `t` is connected
/// - `top` itself: 128 mS, the simulator gives `k`; 256 mS, it connects `c`
fn detection_src(inst: &str) -> String {
    format!(
        r#"`include "disciplines.vams"
module unit(p, n, s);
    inout p, n, s;
    electrical p, n, s;
    parameter real g = 1u;
    parameter real h = 2u;
    parameter real seen = $param_given(g) ? 8m : 0.0;
    localparam real loc = $param_given(h) ? 16m : 0.0;
    analog begin
        I(p, n) <+ (($param_given(g) ? 1m : 0.0) + ($param_given ( /* of */ h ) ? 2m : 0.0)
            + ($port_connected(s) ? 4m : 0.0) + seen + loc + g + 3 * h) * V(p, n);
        I(s, n) <+ 5u * V(s, n);
    end
endmodule
module mid(p, n, t);
    inout p, n, t;
    electrical p, n, t;
    parameter real q = 4u;
    analog I(p, n) <+ (($param_given(q) ? 32m : 0.0) + ($port_connected(t) ? 64m : 0.0)) * V(p, n);
    unit #(.g($param_given(q) ? q : 9u)) u(p, n, t);
endmodule
// the port is driven where it is connected
module drv(p, n, s);
    inout p, n, s;
    electrical p, n, s;
    analog begin
        if ($port_connected(s))
            I(s, n) <+ 2m * V(s, n);
        else
            I(p, n) <+ 1m * V(p, n);
    end
endmodule
module esc(p, n, \s.x );
    inout p, n, \s.x ;
    electrical p, n, \s.x ;
    parameter real \g-1 = 1u;
    analog begin
        I(p, n) <+ (($param_given(\g-1 ) ? 1m : 0.0) + ($port_connected(\s.x ) ? 4m : 0.0)
            + \g-1 ) * V(p, n);
        I(\s.x , n) <+ 5u * V(\s.x , n);
    end
endmodule
module busd(p, n, d);
    inout p, n;
    inout [1:0] d;
    electrical p, n;
    electrical [1:0] d;
    analog begin
        I(p, n) <+ (($port_connected(d[0]) ? 1m : 0.0) + ($port_connected( d [ 1 ] ) ? 2m : 0.0))
            * V(p, n);
        I(d[0], n) <+ 5u * V(d[0], n);
        I(d[1], n) <+ 5u * V(d[1], n);
    end
endmodule
module top(a, b, c, w);
    inout a, b, c;
    inout [1:0] w;
    electrical a, b, c, inner;
    electrical [1:0] w;
    parameter real k = 3u;
    analog begin
        I(a, b) <+ (1u + ($param_given(k) ? 128m : 0.0) + ($port_connected(c) ? 256m : 0.0))
            * V(a, b);
        I(c, b) <+ 1u * V(c, b);
        I(w[0], b) <+ 1u * V(w[0], b);
        I(w[1], b) <+ 1u * V(w[1], b);
        I(inner, b) <+ 1u * V(inner, b);
    end
    {inst}
endmodule
"#
    )
}

/// One instantiation in `top`, the parameters that the simulator gives the model, the number
/// of terminals that it connects, and what the instantiation adds to the circuit
type Told = (&'static str, &'static [(&'static str, f64)], u32, Vec<Branch>);

/// `$param_given` and `$port_connected` in the module of an instance.
///
/// Before, `$param_given` of a parameter that the instantiation assigns was 0 (it asked
/// whether the simulator had set the parameter of the instance), `$port_connected` of a port
/// that is connected to a port of the module with the instance asked whether the simulator
/// had connected that terminal, and of a port that is left open or connected to a net of
/// that module it was an error at a line of the flattened text ("expected a port reference
/// but no direction was declared for net 'x1__open__s'").
pub fn detection() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    // the conductance of `unit` from p to n
    let unit = |code: u32, g: f64, h: f64| f64::from(code) * 1e-3 + g + 3.0 * h;
    let cases: Vec<Told> = vec![
        // nothing assigned, the port connected
        ("unit x1(a, b, c);", &[], 5, vec![(unit(4, 1e-6, 2e-6), "a", "b"), (5e-6, "c", "b")]),
        // by name
        (
            "unit #(.g(2u)) x1(a, b, c);",
            &[],
            5,
            vec![(unit(13, 2e-6, 2e-6), "a", "b"), (5e-6, "c", "b")],
        ),
        (
            "unit #(.h(4u)) x1(a, b);",
            &[],
            5,
            vec![(unit(18, 1e-6, 4e-6), "a", "b"), (5e-6, "x1__open__s", "b")],
        ),
        // by order
        (
            "unit #(3u) x1(a, b);",
            &[],
            5,
            vec![(unit(9, 3e-6, 2e-6), "a", "b"), (5e-6, "x1__open__s", "b")],
        ),
        // a port that is named and not connected
        (
            "unit #(3u, 4u) x1(.p(a), .n(b), .s());",
            &[],
            5,
            vec![(unit(27, 3e-6, 4e-6), "a", "b"), (5e-6, "x1__open__s", "b")],
        ),
        (
            "unit x1(a, b, );",
            &[],
            5,
            vec![(unit(0, 1e-6, 2e-6), "a", "b"), (5e-6, "x1__open__s", "b")],
        ),
        (
            "unit x1(.s(c), .n(b), .p(a));",
            &[],
            5,
            vec![(unit(4, 1e-6, 2e-6), "a", "b"), (5e-6, "c", "b")],
        ),
        // a parameter of the module with the instance: assigned, whether that one is given
        // or not; a net of that module: connected, with nothing else at it or not
        (
            "unit #(.g(k)) x1(a, b, inner);",
            &[],
            5,
            vec![(unit(13, 3e-6, 2e-6), "a", "b"), (5e-6, "inner", "b")],
        ),
        (
            "unit #(.g(k)) x1(a, b, inner);",
            &[("k", 6e-6)],
            5,
            vec![(unit(13, 6e-6, 2e-6) + 128e-3, "a", "b"), (5e-6, "inner", "b")],
        ),
        // a terminal that the simulator does not connect: the port of the instance is
        // connected, "because it [...] is connected on clk2's instantiation line" (9.19)
        (
            "unit x1(a, b, c);",
            &[],
            2,
            vec![(unit(4, 1e-6, 2e-6) - 256e-3, "a", "b"), (5e-6, "c", "b")],
        ),
        // the simulator sets a parameter of the instance: that one is given
        (
            "unit x1(a, b, c);",
            &[("x1__h", 4e-6)],
            5,
            vec![(unit(22, 1e-6, 4e-6), "a", "b"), (5e-6, "c", "b")],
        ),
        (
            "unit #(.g(2u)) x1(a, b, c);",
            &[("x1__g", 5e-6)],
            5,
            vec![(unit(13, 5e-6, 2e-6), "a", "b"), (5e-6, "c", "b")],
        ),
        // an array of instances, and two instances
        (
            "unit #(.g(2u)) x[0:1](a, b, c);",
            &[],
            5,
            vec![(2.0 * unit(13, 2e-6, 2e-6), "a", "b"), (10e-6, "c", "b")],
        ),
        (
            "unit #(.g(2u)) x1(a, b, c), x2(a, b);",
            &[],
            5,
            vec![
                (unit(13, 2e-6, 2e-6) + unit(9, 2e-6, 2e-6), "a", "b"),
                (5e-6, "c", "b"),
                (5e-6, "x2__open__s", "b"),
            ],
        ),
        // through two levels: the port of `unit` is connected to the port of `mid`,
        // which is left open; its parameter is assigned an expression that reads
        // `$param_given` of the parameter of `mid`
        (
            "mid #(.q(7u)) x1(a, b);",
            &[],
            5,
            vec![(32e-3 + unit(13, 7e-6, 2e-6), "a", "b"), (5e-6, "x1__open__t", "b")],
        ),
        (
            "mid x1(a, b, c);",
            &[],
            5,
            vec![(64e-3 + unit(13, 9e-6, 2e-6), "a", "b"), (5e-6, "c", "b")],
        ),
        (
            "mid #(.q(k)) x1(a, b, inner);",
            &[("k", 6e-6)],
            5,
            vec![(96e-3 + 128e-3 + unit(13, 6e-6, 2e-6), "a", "b"), (5e-6, "inner", "b")],
        ),
        // a statement that the function switches
        ("drv x1(a, b, c);", &[], 5, vec![(2e-3, "c", "b")]),
        ("drv x1(a, b);", &[], 5, vec![(1e-3, "a", "b")]),
        ("drv x1(.p(a), .n(b), .s());", &[], 5, vec![(1e-3, "a", "b")]),
        // escaped names
        (
            r"esc #(.\g-1 (2u)) x1(a, b, c);",
            &[],
            5,
            vec![(5e-3 + 2e-6, "a", "b"), (5e-6, "c", "b")],
        ),
        ("esc x1(a, b);", &[], 5, vec![(1e-6, "a", "b"), (5e-6, "x1__open__s.x", "b")]),
        // the bits of a bus port
        (
            "busd x1(a, b, w);",
            &[],
            5,
            vec![(3e-3, "a", "b"), (5e-6, "w[0]", "b"), (5e-6, "w[1]", "b")],
        ),
        (
            "busd x1(a, b);",
            &[],
            5,
            vec![(0.0, "a", "b"), (5e-6, "x1__open__d_0_", "b"), (5e-6, "x1__open__d_1_", "b")],
        ),
    ];

    let mut wrong: Vec<String> = Vec::new();
    for compact in [true, false] {
        for (k, (inst, given, connected, added)) in cases.iter().enumerate() {
            let root_file = Utf8PathBuf::try_from(std::env::temp_dir())?
                .join(format!("openvaf_instances_detection_{compact}_{k}.va"));
            std::fs::write(&root_file, detection_src(inst))?;
            let what = format!("compact={compact} {inst} {given:?} {connected} terminals");
            let compiled =
                catch_unwind(AssertUnwindSafe(|| compile_and_load_modules(&root_file, compact)));
            let Ok(libs) = compiled else {
                wrong.push(format!("{what}: does not compile"));
                continue;
            };
            let desc = module(libs, "top");
            assert_eq!(desc.num_terminals, 5, "{what}");

            // what `top` has without an instance: 256 mS for all of its terminals
            let mut branches: Vec<Branch> = vec![
                (1e-6 + 256e-3, "a", "b"),
                (1e-6, "c", "b"),
                (1e-6, "w[0]", "b"),
                (1e-6, "w[1]", "b"),
                (1e-6, "inner", "b"),
            ];
            branches.extend(added.iter().copied());

            let model = desc.new_model();
            let params: Vec<_> =
                desc.params().iter().map(|param| unsafe { osdi_str(*param.name) }).collect();
            if let Some((name, _)) = given.iter().find(|(name, _)| !params.contains(name)) {
                wrong.push(format!("{what}: no parameter {name} in {params:?}"));
                continue;
            }
            for &(name, val) in *given {
                model.set_real_param(desc.param_id(name), val);
            }
            model.process_params()?;
            let mut instance = model.new_instance();
            let mut sim = instance.mock_simulation(&model, *connected, 300.0)?;
            // the unknowns of the simulation: a net of the instance that nothing is
            // connected to (the port that `drv` does not drive) is none
            let nodes: Vec<&str> =
                sim.nodes.iter().copied().filter(|node| *node != "gnd").collect();
            for node in &nodes {
                sim.set_voltage(node, voltage(node));
            }
            instance.eval(&model, &mut sim, EvalFlags::ANALYSIS_DC);
            instance.load_dae(&model, &mut sim);
            if let Some(node) =
                branches.iter().flat_map(|&(_, hi, lo)| [hi, lo]).find(|node| !nodes.contains(node))
            {
                wrong.push(format!("{what}: no node {node} in {nodes:?}"));
                continue;
            }
            for node in &nodes {
                let (i, i_exp) = (sim.read_residual(node).0, current(&branches, node));
                if (i - i_exp).abs() > 1e-12 * i_exp.abs().max(1e-9) {
                    wrong.push(format!("{what}: {i:e} A leaves {node}, expected {i_exp:e} A"));
                }
            }

            // `unit` by itself, with what the simulator tells it: the numbers above
            if k == 0 {
                let desc = module(libs, "unit");
                let told: [(&[(&str, f64)], u32, f64); 4] = [
                    (&[], 3, unit(4, 1e-6, 2e-6)),
                    (&[("g", 2e-6)], 3, unit(13, 2e-6, 2e-6)),
                    (&[("h", 4e-6)], 2, unit(18, 1e-6, 4e-6)),
                    (&[("g", 3e-6), ("h", 4e-6)], 2, unit(27, 3e-6, 4e-6)),
                ];
                for (given, connected, g) in told {
                    let model = desc.new_model();
                    for &(name, val) in given {
                        model.set_real_param(desc.param_id(name), val);
                    }
                    model.process_params()?;
                    let mut instance = model.new_instance();
                    let mut sim = instance.mock_simulation(&model, connected, 300.0)?;
                    sim.set_voltage("p", 1.0);
                    sim.set_voltage("n", 0.25);
                    sim.set_voltage("s", 0.25);
                    instance.eval(&model, &mut sim, EvalFlags::ANALYSIS_DC);
                    instance.load_dae(&model, &mut sim);
                    let (i, i_exp) = (sim.read_residual("p").0, 0.75 * g);
                    assert!(
                        (i - i_exp).abs() <= 1e-12 * i_exp,
                        "compact={compact} unit {given:?} {connected} terminals: {i:e} A \
                         leaves p, expected {i_exp:e} A"
                    );
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{} differences:\n{}", wrong.len(), wrong.join("\n"));
    Ok(())
}

/// `top(a, b)` with an instantiation of `res(p, n)`: `g + 3 * h` from `p` to `n` (7 uS with
/// the default values), and 1 mS more where `g` is assigned
fn parameter_src(inst: &str) -> String {
    format!(
        r#"`include "disciplines.vams"
module res(p, n);
    inout p, n;
    electrical p, n;
    parameter real g = 1u;
    parameter real h = 2u;
    localparam real twice = 2 * g;
    aliasparam conductance = g;
    aliasparam gg = g;
    aliasparam m = $mfactor;
    analog I(p, n) <+ (g + 3 * h + ($param_given(g) ? 1m : 0.0)) * V(p, n);
endmodule
module top(a, b);
    inout a, b;
    electrical a, b;
    parameter real k = 3u;
    {inst}
endmodule
"#
    )
}

/// The parameter assignments of an instantiation.
///
/// Before, an alias was refused ("module 'res' has no parameter named 'conductance'"), and
/// so was a name without a value (a syntax error). `#(4u, .h(5u))` dropped the value that
/// stands by order, and `#(.g(4u), .g(5u))` took the last one, both without a word.
pub fn parameter_lists() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    // the instantiation and the conductance from a to b
    let right = [
        ("res x1(a, b);", 7e-6),
        ("res #() x1(a, b);", 7e-6),
        ("res #(4u) x1(a, b);", 1e-3 + 4e-6 + 6e-6),
        ("res #(4u, 5u) x1(a, b);", 1e-3 + 4e-6 + 15e-6),
        ("res #(.h(5u), .g(4u)) x1(a, b);", 1e-3 + 4e-6 + 15e-6),
        // an alias, as in the example of the standard: `nmos2 #(.trise(5)) m1(...)`
        ("res #(.conductance(4u)) x1(a, b);", 1e-3 + 4e-6 + 6e-6),
        ("res #(.gg(5u), .h(1u)) x1(a, b);", 1e-3 + 5e-6 + 3e-6),
        ("res #(.h(1u), .conductance(2 * k)) x1(a, b);", 1e-3 + 6e-6 + 3e-6),
        // a name without a value: "in this case the parameter retains its default value"
        ("res #(.g()) x1(a, b);", 7e-6),
        ("res #(.g(), .h(4u)) x1(a, b);", 1e-6 + 12e-6),
        ("res #(.h(), .g(4u)) x1(a, b);", 1e-3 + 4e-6 + 6e-6),
        ("res #(.conductance()) x1(a, b);", 7e-6),
        ("res #( .g ( ) , .h ( /* none */ ) ) x1(a, b);", 7e-6),
    ];
    // what is refused: the messages are tested where they are made (`hir`,
    // `parameter_assignment_errors_are_reported`)
    let wrong = [
        // "list_of_parameter_assignments ::= ordered_parameter_assignment { , ... }
        // | named_parameter_assignment { , ... }" (Syntax 6-2)
        "res #(4u, .h(5u)) x1(a, b);",
        "res #(.g(4u), 5u) x1(a, b);",
        // "there shall not be another assignment to this parameter name" (6.3.3)
        "res #(.g(4u), .g(5u)) x1(a, b);",
        "res #(.g(), .h(1u), .g(5u)) x1(a, b);",
        // "it shall be an error to specify an override for a parameter by its original name
        // and one or more aliases, or by more than one alias" (3.4.7)
        "res #(.g(4u), .conductance(5u)) x1(a, b);",
        "res #(.conductance(4u), .gg(5u)) x1(a, b);",
        // a hierarchical system parameter of an instance is not supported
        "res #(.m(3)) x1(a, b);",
        "res #(.$mfactor(3)) x1(a, b);",
        "res #(.g(4u), .$xposition(1u)) x1(a, b);",
        // as before
        "res #(.twice(3u)) x1(a, b);",
        "res #(.nosuch(3u)) x1(a, b);",
        "res #(1u, 2u, 3u) x1(a, b);",
        "res #(, 5u) x1(a, b);",
    ];

    let mut differences: Vec<String> = Vec::new();
    for compact in [true, false] {
        for (k, (inst, g)) in right.iter().enumerate() {
            let root_file = Utf8PathBuf::try_from(std::env::temp_dir())?
                .join(format!("openvaf_instances_parameter_lists_{compact}_{k}.va"));
            std::fs::write(&root_file, parameter_src(inst))?;
            let compiled =
                catch_unwind(AssertUnwindSafe(|| compile_and_load_modules(&root_file, compact)));
            let Ok(libs) = compiled else {
                differences.push(format!("compact={compact} {inst}: does not compile"));
                continue;
            };
            let desc = module(libs, "top");
            let model = desc.new_model();
            model.process_params()?;
            let mut instance = model.new_instance();
            let mut sim = instance.mock_simulation(&model, desc.num_terminals, 300.0)?;
            sim.set_voltage("a", 1.0);
            sim.set_voltage("b", 0.25);
            instance.eval(&model, &mut sim, EvalFlags::ANALYSIS_DC);
            instance.load_dae(&model, &mut sim);
            let (i, i_exp) = (sim.read_residual("a").0, 0.75 * g);
            if (i - i_exp).abs() > 1e-12 * i_exp {
                differences.push(format!(
                    "compact={compact} {inst}: {i:e} A leaves a, expected {i_exp:e} A"
                ));
            }
        }
        for (k, inst) in wrong.iter().enumerate() {
            let root_file = Utf8PathBuf::try_from(std::env::temp_dir())?
                .join(format!("openvaf_instances_parameter_lists_errors_{compact}_{k}.va"));
            std::fs::write(&root_file, parameter_src(inst))?;
            if compiles(&root_file, compact) {
                differences.push(format!("compact={compact} {inst}: compiles"));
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
