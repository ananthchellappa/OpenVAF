//! A flow probe: a branch whose flow is read and that nothing contributes to.
//!
//! "If no value is specified for either the potential or the flow, the branch is a probe. If
//! the flow of the branch appears in an expression anywhere in the module, the branch is a
//! flow probe, otherwise the branch is a potential probe." and "The branch potential of a
//! flow probe is zero (0)." (Verilog-AMS 2023, 5.4.2.1)
//!
//! `I(c) <+ 2.0 * I(a, b);` alone is the source that a current controls: `a` and `b` are at
//! one potential, and the flow of the branch is what the rest of the circuit sends through
//! it. Such a branch was an open one, and its flow read zero.
//!
//! A flow probe is the branch with `V(a, b) <+ 0.0;` in every instance, whether the instance
//! reaches a probe of the flow or not ("anywhere in the module"): one that reaches none has
//! the one node, and one that reaches one has the branch (see `tie_flow`).
//!
//! A branch with a contribution somewhere in the module is no probe, also in an instance
//! that reaches none of its contributions: "If a value is not assigned to a branch, and it
//! is not a probe branch, the branch flow is set to zero (0)." (5.4.4)
//!
//! Each module is compared with a module that has the potential of zero as a statement and
//! reads the same flow in another way (the flows that leave the net behind the branch
//! through its other branches, or the flow into a port), in the circuit of `port_flow`: the
//! potentials of the terminals at the operating point and the density of the noise at each
//! terminal, with r1 at zero and above, with one device and with three in parallel, with
//! `-s` and without, whether the two nets of the branch are one node, and how many flows of
//! branches are unknowns ([`read`]). And with the module that has the statement
//! `V(a, b) <+ 0.0;` in front of the same statements: the nodes, the pairs of nodes that the
//! simulator can make one node of, and the entries of the matrix are the same ([`pairs`]).

use camino::Utf8PathBuf;
use mini_harness::Result;

use crate::compile_and_load_modules;
use crate::load::{osdi_str, OsdiDescriptor, OsdiNodePair};
use crate::port_flow::{against_twin, text, Compared};

/// For a count that is not what the case is about
const ANY: usize = usize::MAX;

struct Pair {
    what: &'static str,
    stmts: &'static str,
    /// the same with the potential of zero as a statement, and the flow read in another way
    twin: &'static str,
    /// the nets of the branch
    nets: (&'static str, &'static str),
    /// whether they are one node in the instance, with r1 at 0 and with r1 at 2
    one_node: [bool; 2],
    /// how many flows of branches are unknowns of the instance, with r1 at 0 and at 2
    flows: [usize; 2],
}

/// The rest of each module: the net n1 with a conductance with noise to b and one to c,
/// and a conductance from a to c. What flows from a to n1 leaves n1 through the first two.
const REST: &str = "I(n1, b) <+ V(n1, b) / 2.0 + white_noise(1e-18, \"w\"); \
                    I(n1, c) <+ V(n1, c) / 8.0; I(a, c) <+ V(a, c) / 4.0;";

/// The declarations of the modules: the branches that the statements name
const DECLS: &str = "branch (a, n1) br; branch (n1, a) rb; branch (a, b) pb; branch (a) ga; \
                     branch (n2) g1; branch (n2) g2; integer k; real unused;";

const PAIRS: &[Pair] = &[
    Pair {
        what: "a flow probe from a port to a net of the module",
        stmts: "I(b, c) <+ 0.5 * I(a, n1);",
        twin: "V(a, n1) <+ 0.0; I(b, c) <+ 0.5 * (I(n1, b) + I(n1, c));",
        nets: ("a", "n1"),
        one_node: [false, false],
        flows: [1, 1],
    },
    Pair {
        what: "a flow probe in the other direction",
        stmts: "I(b, c) <+ 0.5 * I(n1, a);",
        twin: "V(a, n1) <+ 0.0; I(b, c) <+ -0.5 * (I(n1, b) + I(n1, c));",
        nets: ("a", "n1"),
        one_node: [false, false],
        flows: [1, 1],
    },
    Pair {
        what: "a flow probe read in both directions",
        stmts: "I(b, c) <+ 0.75 * I(a, n1) + 0.25 * I(n1, a);",
        twin: "V(a, n1) <+ 0.0; I(b, c) <+ 0.5 * (I(n1, b) + I(n1, c));",
        nets: ("a", "n1"),
        one_node: [false, false],
        flows: [1, 1],
    },
    Pair {
        what: "a flow probe on a branch that is declared",
        stmts: "I(b, c) <+ 0.5 * I(br);",
        twin: "V(a, n1) <+ 0.0; I(b, c) <+ 0.5 * (I(n1, b) + I(n1, c));",
        nets: ("a", "n1"),
        one_node: [false, false],
        flows: [1, 1],
    },
    Pair {
        what: "a flow probe on a branch that is declared in the other direction",
        stmts: "I(b, c) <+ 0.5 * I(rb);",
        twin: "V(a, n1) <+ 0.0; I(b, c) <+ -0.5 * (I(n1, b) + I(n1, c));",
        nets: ("a", "n1"),
        one_node: [false, false],
        flows: [1, 1],
    },
    // "appears in an expression anywhere in the module": the value need not be used
    Pair {
        what: "a flow probe in a variable that nothing reads",
        stmts: "unused = I(a, n1);",
        twin: "V(a, n1) <+ 0.0;",
        nets: ("a", "n1"),
        one_node: [false, false],
        flows: [1, 1],
    },
    Pair {
        what: "a flow probe in a variable",
        stmts: "ia = I(a, n1); I(b, c) <+ 0.5 * ia;",
        twin: "V(a, n1) <+ 0.0; ia = I(n1, b) + I(n1, c); I(b, c) <+ 0.5 * ia;",
        nets: ("a", "n1"),
        one_node: [false, false],
        flows: [1, 1],
    },
    Pair {
        what: "a flow probe in a loop",
        stmts: "ia = 0.0; for (k = 0; k < 2; k = k + 1) ia = ia + I(a, n1); \
                I(b, c) <+ 0.25 * ia;",
        twin: "V(a, n1) <+ 0.0; I(b, c) <+ 0.5 * (I(n1, b) + I(n1, c));",
        nets: ("a", "n1"),
        one_node: [false, false],
        flows: [1, 1],
    },
    // The branch is a flow probe of the module, and its potential is zero in the instance
    // that reaches no probe as well: that one has the one node, and no unknown for the flow.
    Pair {
        what: "a flow probe under a parameter",
        stmts: "if (r1 > 0.0) I(b, c) <+ 0.5 * I(a, n1);",
        twin: "V(a, n1) <+ 0.0; if (r1 > 0.0) I(b, c) <+ 0.5 * (I(n1, b) + I(n1, c));",
        nets: ("a", "n1"),
        one_node: [true, false],
        flows: [0, 1],
    },
    Pair {
        what: "a flow probe under a parameter, in the arm of an instance without it",
        stmts: "if (r1 > 0.0) I(b, c) <+ V(b, c) / 2.0; else I(b, c) <+ 0.5 * I(a, n1);",
        twin: "V(a, n1) <+ 0.0; if (r1 > 0.0) I(b, c) <+ V(b, c) / 2.0; \
               else I(b, c) <+ 0.5 * (I(n1, b) + I(n1, c));",
        nets: ("a", "n1"),
        one_node: [false, true],
        flows: [1, 0],
    },
    Pair {
        what: "a flow probe under a condition that depends on the solution",
        stmts: "if (V(a, c) > r1) I(b, c) <+ 0.5 * I(a, n1);",
        twin: "V(a, n1) <+ 0.0; if (V(a, c) > r1) I(b, c) <+ 0.5 * (I(n1, b) + I(n1, c));",
        nets: ("a", "n1"),
        one_node: [false, false],
        flows: [1, 1],
    },
    // What a sends into n2 leaves it through the probe
    Pair {
        what: "a flow probe from a net of the module to the reference node",
        stmts: "I(a, n2) <+ V(a, n2) / 2.0; I(b, c) <+ 0.5 * I(n2);",
        twin: "V(n2) <+ 0.0; I(a, n2) <+ V(a, n2) / 2.0; I(b, c) <+ 0.5 * I(a, n2);",
        nets: ("n2", "gnd"),
        one_node: [false, false],
        flows: [1, 1],
    },
    Pair {
        what: "a flow probe on a declared branch to the reference node",
        stmts: "I(a, n2) <+ V(a, n2) / 2.0; I(b, c) <+ 0.5 * I(g1);",
        twin: "V(n2) <+ 0.0; I(a, n2) <+ V(a, n2) / 2.0; I(b, c) <+ 0.5 * I(a, n2);",
        nets: ("n2", "gnd"),
        one_node: [false, false],
        flows: [1, 1],
    },
    Pair {
        what: "a flow probe to the reference node under a parameter",
        stmts: "I(a, n2) <+ V(a, n2) / 2.0; if (r1 > 0.0) I(b, c) <+ 0.5 * I(n2);",
        twin: "V(n2) <+ 0.0; I(a, n2) <+ V(a, n2) / 2.0; \
               if (r1 > 0.0) I(b, c) <+ 0.5 * I(a, n2);",
        nets: ("n2", "gnd"),
        one_node: [true, false],
        flows: [0, 1],
    },
    // What enters the module at a leaves a through the probe and through the conductance
    // to c. The flow into a is an unknown of the twin.
    Pair {
        what: "a flow probe between two ports",
        stmts: "I(n1, c) <+ 0.5 * I(a, b);",
        twin: "V(a, b) <+ 0.0; I(n1, c) <+ 0.5 * (I(<a>) - I(a, c));",
        nets: ("a", "b"),
        one_node: [false, false],
        flows: [1, 1],
    },
    Pair {
        what: "a flow probe on a declared branch between two ports",
        stmts: "I(n1, c) <+ 0.5 * I(pb);",
        twin: "V(a, b) <+ 0.0; I(n1, c) <+ 0.5 * (I(<a>) - I(a, c));",
        nets: ("a", "b"),
        one_node: [false, false],
        flows: [1, 1],
    },
    Pair {
        what: "a flow probe from a port to the reference node",
        stmts: "I(n1, c) <+ 0.5 * I(a);",
        twin: "V(a) <+ 0.0; I(n1, c) <+ 0.5 * (I(<a>) - I(a, c));",
        nets: ("a", "gnd"),
        one_node: [false, false],
        flows: [1, 1],
    },
    // The probe is a short across whatever else is between its two nets: a conductance
    // there has no flow
    Pair {
        what: "a flow probe beside a declared branch with a conductance",
        stmts: "I(br) <+ V(br) / 8.0; I(b, c) <+ 0.5 * I(a, n1);",
        twin: "V(a, n1) <+ 0.0; I(b, c) <+ 0.5 * (I(n1, b) + I(n1, c));",
        nets: ("a", "n1"),
        one_node: [false, false],
        flows: [1, 1],
    },
    // and a source of flow there has what is contributed to it: the probe has the rest
    Pair {
        what: "a flow probe on a declared branch beside a source of flow",
        stmts: "I(a, n1) <+ V(a, n1) / 8.0 + 0.125; I(b, c) <+ 0.5 * I(br);",
        twin: "V(br) <+ 0.0; I(a, n1) <+ V(a, n1) / 8.0 + 0.125; \
               I(b, c) <+ 0.5 * (I(n1, b) + I(n1, c) - 0.125);",
        nets: ("a", "n1"),
        one_node: [false, false],
        flows: [1, 1],
    },
    Pair {
        what: "two flow probes in a row",
        stmts: "I(n2) <+ V(n2) / 8.0; I(b, c) <+ 0.5 * I(a, n2) - 0.25 * I(n2, n1);",
        twin: "V(a, n2) <+ 0.0; V(n2, n1) <+ 0.0; I(n2) <+ V(n2) / 8.0; \
               I(b, c) <+ 0.5 * (I(n1, b) + I(n1, c) + I(n2)) - 0.25 * (I(n1, b) + I(n1, c));",
        nets: ("n1", "n2"),
        one_node: [false, false],
        flows: [2, 2],
    },
    Pair {
        what: "a flow probe behind a potential of zero",
        stmts: "V(a, n2) <+ 0.0; I(n2) <+ V(n2) / 8.0; I(b, c) <+ 0.5 * I(n2, n1);",
        twin: "V(a, n2) <+ 0.0; V(n2, n1) <+ 0.0; I(n2) <+ V(n2) / 8.0; \
               I(b, c) <+ 0.5 * (I(n1, b) + I(n1, c));",
        nets: ("a", "n1"),
        one_node: [false, false],
        flows: [1, 1],
    },
    Pair {
        what: "the derivative of a flow probe",
        stmts: "I(b, c) <+ ddt(0.5 * I(a, n1));",
        twin: "V(a, n1) <+ 0.0; I(b, c) <+ ddt(0.5 * (I(n1, b) + I(n1, c)));",
        nets: ("a", "n1"),
        one_node: [false, false],
        flows: [1, 1],
    },
    Pair {
        what: "a flow probe as the flow of a source of potential",
        stmts: "V(b, c) <+ 2.0 * I(a, n1);",
        twin: "V(a, n1) <+ 0.0; V(b, c) <+ 2.0 * (I(n1, b) + I(n1, c));",
        nets: ("a", "n1"),
        one_node: [false, false],
        flows: [2, 2],
    },
    // No probes: a branch with a contribution somewhere in the module is a source, and its
    // flow is zero where no contribution is reached (5.4.4), or what is contributed
    Pair {
        what: "no flow probe: a branch with a flow of zero under a parameter",
        stmts: "if (r1 > 0.0) I(a, n1) <+ 0.0; I(b, c) <+ 0.5 * I(a, n1);",
        twin: "I(b, c) <+ 0.0;",
        nets: ("a", "n1"),
        one_node: [false, false],
        flows: [ANY, ANY],
    },
    Pair {
        what: "no flow probe: a branch with a conductance under a parameter",
        stmts: "if (r1 > 0.0) I(a, n1) <+ V(a, n1) / 8.0; I(b, c) <+ 0.5 * I(a, n1);",
        twin: "if (r1 > 0.0) begin I(a, n1) <+ V(a, n1) / 8.0; \
               I(b, c) <+ 0.5 * (V(a, n1) / 8.0); end",
        nets: ("a", "n1"),
        one_node: [false, false],
        flows: [ANY, ANY],
    },
    Pair {
        what: "no flow probe: a branch with a contribution in the other direction",
        stmts: "I(n1, a) <+ V(n1, a) / 8.0; I(b, c) <+ 0.5 * I(a, n1);",
        twin: "I(a, n1) <+ V(a, n1) / 8.0; I(b, c) <+ 0.5 * (V(a, n1) / 8.0);",
        nets: ("a", "n1"),
        one_node: [false, false],
        flows: [ANY, ANY],
    },
    Pair {
        what: "no flow probe: a branch with a contribution behind the probe of its flow",
        stmts: "I(b, c) <+ 0.5 * I(a, n1); I(a, n1) <+ V(a, n1) / 8.0;",
        twin: "I(b, c) <+ 0.5 * (V(a, n1) / 8.0); I(a, n1) <+ V(a, n1) / 8.0;",
        nets: ("a", "n1"),
        one_node: [false, false],
        flows: [ANY, ANY],
    },
];

/// What the statements are, and the pairs of nodes that the simulator can make one node of,
/// as the descriptor has them (a flow with the reference node: its unknown is taken away).
/// The net n2 has no branch in most of the modules, and is at the reference node there.
const COLLAPSIBLE: &[(&str, &str, &[&str])] = &[
    ("a flow probe, read in every instance", "I(b, c) <+ 0.5 * I(a, n1);", &["(n2, gnd)"]),
    (
        "a flow probe under a parameter",
        "if (r1 > 0.0) I(b, c) <+ 0.5 * I(a, n1);",
        &["(a, n1)", "(flow(a,n1), gnd)", "(n2, gnd)"],
    ),
    (
        "a flow probe under a condition that depends on the solution",
        "if (V(a, c) > r1) I(b, c) <+ 0.5 * I(a, n1);",
        &["(n2, gnd)"],
    ),
    (
        "a flow probe on a declared branch under a parameter",
        "if (r1 > 0.0) I(b, c) <+ 0.5 * I(br);",
        &["(a, n1)", "(flow(br), gnd)", "(n2, gnd)"],
    ),
    (
        "a flow probe between two ports, under a parameter",
        "if (r1 > 0.0) I(n1, c) <+ 0.5 * I(a, b);",
        &["(a, b)", "(flow(a,b), gnd)", "(n2, gnd)"],
    ),
    (
        "a flow probe to the reference node, under a parameter",
        "I(a, n2) <+ V(a, n2) / 2.0; if (r1 > 0.0) I(b, c) <+ 0.5 * I(n2);",
        &["(flow(n2), gnd)", "(n2, gnd)"],
    ),
    (
        "no flow probe: a branch with a flow of zero under a parameter",
        "if (r1 > 0.0) I(a, n1) <+ 0.0; I(b, c) <+ 0.5 * I(a, n1);",
        &["(n2, gnd)"],
    ),
];

/// The potential of zero of the flow probes of each case of [`PAIRS`] and of [`COLLAPSIBLE`],
/// as statements with the direction of the first probe: the module with them in front of
/// the same statements is the same module
const AS_STATEMENTS: &[(&str, &str)] = &[
    ("a flow probe from a port to a net of the module", "V(a, n1) <+ 0.0;"),
    ("a flow probe in the other direction", "V(n1, a) <+ 0.0;"),
    ("a flow probe read in both directions", "V(a, n1) <+ 0.0;"),
    ("a flow probe on a branch that is declared", "V(br) <+ 0.0;"),
    ("a flow probe on a branch that is declared in the other direction", "V(rb) <+ 0.0;"),
    ("a flow probe in a variable that nothing reads", "V(a, n1) <+ 0.0;"),
    ("a flow probe in a variable", "V(a, n1) <+ 0.0;"),
    ("a flow probe in a loop", "V(a, n1) <+ 0.0;"),
    ("a flow probe under a parameter", "V(a, n1) <+ 0.0;"),
    ("a flow probe under a parameter, in the arm of an instance without it", "V(a, n1) <+ 0.0;"),
    ("a flow probe under a condition that depends on the solution", "V(a, n1) <+ 0.0;"),
    ("a flow probe from a net of the module to the reference node", "V(n2) <+ 0.0;"),
    ("a flow probe on a declared branch to the reference node", "V(g1) <+ 0.0;"),
    ("a flow probe to the reference node under a parameter", "V(n2) <+ 0.0;"),
    ("a flow probe between two ports", "V(a, b) <+ 0.0;"),
    ("a flow probe on a declared branch between two ports", "V(pb) <+ 0.0;"),
    ("a flow probe from a port to the reference node", "V(a) <+ 0.0;"),
    ("a flow probe beside a declared branch with a conductance", "V(a, n1) <+ 0.0;"),
    ("a flow probe on a declared branch beside a source of flow", "V(br) <+ 0.0;"),
    ("two flow probes in a row", "V(a, n2) <+ 0.0; V(n2, n1) <+ 0.0;"),
    ("a flow probe behind a potential of zero", "V(n2, n1) <+ 0.0;"),
    ("the derivative of a flow probe", "V(a, n1) <+ 0.0;"),
    ("a flow probe as the flow of a source of potential", "V(a, n1) <+ 0.0;"),
    ("a flow probe, read in every instance", "V(a, n1) <+ 0.0;"),
    ("a flow probe on a declared branch under a parameter", "V(br) <+ 0.0;"),
    ("a flow probe between two ports, under a parameter", "V(a, b) <+ 0.0;"),
    ("a flow probe to the reference node, under a parameter", "V(n2) <+ 0.0;"),
];

/// The names of the nodes, the pairs and the entries of the matrix of a descriptor, each in
/// the order of the names: the unknowns of a module are in the order of its statements, and
/// the potential of zero of a flow probe is behind all of them
fn structure(desc: &OsdiDescriptor) -> (Vec<&'static str>, Vec<String>, Vec<String>) {
    let names: Vec<&str> = desc.nodes().iter().map(|node| unsafe { osdi_str(node.name) }).collect();
    let name = |node: u32| if node == u32::MAX { "gnd" } else { names[node as usize] };
    let mut pairs: Vec<String> = desc
        .collapsible()
        .iter()
        .map(|&OsdiNodePair { node_1, node_2 }| format!("({}, {})", name(node_1), name(node_2)))
        .collect();
    pairs.sort_unstable();
    let mut entries: Vec<String> = desc
        .matrix_entries()
        .iter()
        .map(|entry| format!("({}, {})", name(entry.nodes.node_1), name(entry.nodes.node_2)))
        .collect();
    entries.sort_unstable();
    let mut names = names;
    names.sort_unstable();
    (names, pairs, entries)
}

fn descriptor(kind: &str, compact: bool, k: usize, stmts: &str) -> Result<&'static OsdiDescriptor> {
    let tmp_dir = Utf8PathBuf::try_from(std::env::temp_dir())?;
    let root_file = tmp_dir.join(format!("openvaf_flow_probe_{kind}_{compact}_{k}.va"));
    std::fs::write(&root_file, text(DECLS, &format!("{stmts} {REST}")))?;
    let libs = compile_and_load_modules(&root_file, compact);
    Ok(libs.iter().find(|desc| unsafe { osdi_str(desc.name) } == "pf").unwrap())
}

/// The pairs of the descriptor, and the module against the one with the statement
pub fn pairs() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    let mut differences: Vec<String> = Vec::new();
    for (k, (what, stmts, expected)) in COLLAPSIBLE.iter().enumerate() {
        for compact in [true, false] {
            let (_, found, _) = structure(descriptor("pairs", compact, k, stmts)?);
            if found != *expected {
                differences.push(format!(
                    "compact={compact} {what}: {stmts}: the pairs are {found:?}, expected \
                     {expected:?}"
                ));
            }
        }
    }

    let probes = PAIRS
        .iter()
        .map(|pair| (pair.what, pair.stmts))
        .chain(COLLAPSIBLE.iter().map(|&(what, stmts, _)| (what, stmts)))
        .filter(|(what, _)| !what.starts_with("no flow probe"));
    for (k, (what, stmts)) in probes.enumerate() {
        let ties = AS_STATEMENTS.iter().find(|it| it.0 == what);
        let ties = ties.unwrap_or_else(|| panic!("{what}: no potential of zero for it")).1;
        let with_statement = format!("{ties} {stmts}");
        for compact in [true, false] {
            let found = structure(descriptor("probe", compact, k, stmts)?);
            let expected = structure(descriptor("statement", compact, k, &with_statement)?);
            if found != expected {
                differences.push(format!(
                    "compact={compact} {what}: {stmts}: the nodes, pairs and entries are\n    \
                     {found:?}\n  and with {ties} they are\n    {expected:?}"
                ));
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

pub fn read() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    let mut differences: Vec<String> = Vec::new();
    let mut by_pair: Vec<(&str, usize)> = Vec::new();
    for (k, pair) in PAIRS.iter().enumerate() {
        let before = differences.len();
        for compact in [true, false] {
            let module = descriptor("module", compact, k, pair.stmts)?;
            let reference = descriptor("twin", compact, k, pair.twin)?;
            let expected = [0.0, 2.0].into_iter().zip(pair.one_node).zip(pair.flows);
            for ((r1, one_node), flows) in expected {
                for mfactor in [1.0, 3.0] {
                    let at = format!(
                        "compact={compact} r1={r1} $mfactor={mfactor} {}: {}",
                        pair.what, pair.stmts
                    );
                    match against_twin(module, reference, (r1, 0.0, mfactor), &[], &at)? {
                        Compared::Done { unknowns, differences: wrong } => {
                            differences.extend(wrong);
                            if unknowns.is_empty() {
                                continue;
                            }
                            let gone =
                                |net: &str| net != "gnd" && !unknowns.iter().any(|it| *it == net);
                            let found = gone(pair.nets.0) || gone(pair.nets.1);
                            if found != one_node {
                                let (hi, lo) = pair.nets;
                                differences.push(format!(
                                    "{at}: {hi} and {lo} are {} (the unknowns: {unknowns:?})",
                                    if found { "one node" } else { "two nodes" }
                                ));
                            }
                            let found =
                                unknowns.iter().filter(|it| it.starts_with("flow(")).count();
                            if flows != ANY && found != flows {
                                differences.push(format!(
                                    "{at}: {found} flows are unknowns, expected {flows} (the \
                                     unknowns: {unknowns:?})"
                                ));
                            }
                        }
                        Compared::NoOperatingPoint => {
                            differences.push(format!("{at}: the circuit has no operating point"))
                        }
                    }
                }
            }
        }
        if differences.len() > before {
            by_pair.push((pair.what, differences.len() - before));
        }
    }
    assert!(
        differences.is_empty(),
        "{} differences ({}), the first of them:\n{}",
        differences.len(),
        by_pair
            .iter()
            .map(|(what, count)| format!("{count} of \"{what}\""))
            .collect::<Vec<_>>()
            .join(", "),
        differences[..differences.len().min(60)].join("\n")
    );
    Ok(())
}
