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

use camino::Utf8PathBuf;
use mini_harness::Result;

use crate::load::{osdi_str, EvalFlags, OsdiDescriptor};
use crate::{compile_and_load_modules, compiles};

/// `top(a, b, c, w)` with `inst`, an instantiation of `leaf(p, n)` or of `bus2(d, c)`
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

    for compact in [true, false] {
        for (k, (inst, added)) in cases.iter().enumerate() {
            let root_file = Utf8PathBuf::try_from(std::env::temp_dir())?
                .join(format!("openvaf_instances_ports_{compact}_{k}.va"));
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
