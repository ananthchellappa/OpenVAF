//! A net that is declared ground (Verilog-AMS 2023, 3.6.4).
//!
//! "Each ground declaration is associated with an already declared net of continuous
//! discipline. The node associated with the net will be the global reference node in the
//! circuit." (3.6.4) "The potential of the reference node, which is called ground in
//! electrical systems, is always zero (0). Any net of continuous discipline can be declared
//! to be ground. In this case, the node associated with the net shall be the global reference
//! node in the circuit." (1.3.1.1)
//!
//! The node of such a net is collapsed into the reference node in every instance: the
//! descriptor has the pair of the node and the reference node among its collapsible pairs,
//! and the set-up of an instance marks it. The simulator then has no unknown for the net
//! ([`nets`]).
//!
//! A net that nothing is connected to (no contribution, no branch, no potential that is
//! read) is in no equation: its row and its column of the matrix are empty, and no
//! simulator can solve for it. Its node is collapsed into the reference node as well
//! ([`unconnected`]). A net whose potential is read and that nothing drives is left as it
//! is: what its potential is, is the simulator's to say. A second name of a net
//! (`V(alias, mid) <+ 0;`) is left as it is too: it is that net, and not the reference node.
//!
//! A net that a potential of zero ties to the reference node and to another net
//! (`V(n1) <+ 0; V(n1, n2) <+ 0;`): both nets are the reference node, in whatever order the
//! statements are ([`ties`]).
//!
//! A port that is declared ground, of the module and of the module of an instance: the
//! terminal, or the net that the port is connected to, is the reference node ([`ports`]).
//!
//! Before, the node was an unknown of its own that no potential was read from: its column of
//! the matrix was empty. VACASK stopped ("NaN found in vector, row node 'nx:gnd'"), ngspice
//! with KLU gave 0 V at every node of the circuit where the net was not the last one of the
//! module, and a flow into the ground net alone (`I(gnd) <+ x`) was a panic of the compiler.

use std::panic::{catch_unwind, AssertUnwindSafe};

use camino::Utf8PathBuf;
use mini_harness::Result;

use crate::compile_and_load_modules;
use crate::load::{osdi_str, EvalFlags, OsdiNodePair};

/// A conductance between two nets
type Branch = (f64, &'static str, &'static str);

const LEAF: &str =
    "module leaf(p, n);\n    inout p, n;\n    electrical p, n;\n    analog I(p, n) <+ \
                    1m * V(p, n);\nendmodule\n";

/// `top(a, b)` with the declarations and the statements of its analog block
fn top(decls: &str, body: &[&str]) -> String {
    let body: String = body.iter().map(|stmt| format!("        {stmt}\n")).collect();
    format!(
        "`include \"disciplines.vams\"\n{LEAF}module top(a, b);\n    inout a, b;\n    electrical \
         a, b;\n    {decls}\n    analog begin\n{body}    end\nendmodule\n"
    )
}

/// The potential of a net: a ground net is at the reference node
fn potential(node: &str, grounds: &[&str]) -> f64 {
    match node {
        _ if grounds.contains(&node) => 0.0,
        "a" => 1.0,
        "b" => 0.25,
        _ => 0.125,
    }
}

pub fn nets() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    // the module, its ground nets, its other nets that are no port, the conductances
    let cases: [(String, &[&str], &[&str], &[Branch]); 9] = [
        // the ground net behind the other net of the module, and in front of it
        (
            top(
                "electrical mid, g0;\n    ground g0;",
                &[
                    "I(a, g0) <+ 1m * V(a, g0);",
                    "I(a, mid) <+ 2m * V(a, mid);",
                    "I(mid, b) <+ 3m * V(mid, b);",
                    "I(mid, g0) <+ 4m * V(mid, g0);",
                ],
            ),
            &["g0"],
            &["mid"],
            &[(1e-3, "a", "g0"), (2e-3, "a", "mid"), (3e-3, "mid", "b"), (4e-3, "mid", "g0")],
        ),
        (
            top(
                "electrical g0, mid;\n    ground g0;",
                &[
                    "I(a, g0) <+ 1m * V(a, g0);",
                    "I(a, mid) <+ 2m * V(a, mid);",
                    "I(mid, b) <+ 3m * V(mid, b);",
                    "I(g0, mid) <+ 4m * V(g0, mid);",
                ],
            ),
            &["g0"],
            &["mid"],
            &[(1e-3, "a", "g0"), (2e-3, "a", "mid"), (3e-3, "mid", "b"), (4e-3, "mid", "g0")],
        ),
        // branches with a name, in both directions
        (
            top(
                "electrical g0, mid;\n    ground g0;\n    branch (a, g0) br;\n    branch (g0, \
                 mid) bm;",
                &[
                    "I(br) <+ 1m * V(br);",
                    "I(a, mid) <+ 2m * V(a, mid);",
                    "I(mid, b) <+ 3m * V(mid, b);",
                    "I(bm) <+ 4m * V(bm);",
                ],
            ),
            &["g0"],
            &["mid"],
            &[(1e-3, "a", "g0"), (2e-3, "a", "mid"), (3e-3, "mid", "b"), (4e-3, "mid", "g0")],
        ),
        // two ground nets, in one declaration and in two
        (
            top(
                "electrical g0, mid, g1;\n    ground g0, g1;",
                &[
                    "I(a, g0) <+ 1m * V(a, g0);",
                    "I(a, mid) <+ 2m * V(a, mid);",
                    "I(mid, g1) <+ 3m * V(mid, g1);",
                    "I(a, b) <+ 1u * V(a, b);",
                ],
            ),
            &["g0", "g1"],
            &["mid"],
            &[(1e-3, "a", "g0"), (2e-3, "a", "mid"), (3e-3, "mid", "g1"), (1e-6, "a", "b")],
        ),
        (
            top(
                "electrical g0, mid, g1;\n    ground g0;\n    ground g1;",
                &[
                    "I(a, g0) <+ 1m * V(a, g0);",
                    "I(a, mid) <+ 2m * V(a, mid);",
                    "I(mid, g1) <+ 3m * V(mid, g1);",
                    "I(a, b) <+ 1u * V(a, b);",
                ],
            ),
            &["g0", "g1"],
            &["mid"],
            &[(1e-3, "a", "g0"), (2e-3, "a", "mid"), (3e-3, "mid", "g1"), (1e-6, "a", "b")],
        ),
        // a ground net that nothing is connected to, and one whose potential is read
        (
            top(
                "electrical g0, mid;\n    ground g0;",
                &["I(a, mid) <+ 2m * V(a, mid);", "I(mid, b) <+ 3m * V(mid, b);"],
            ),
            &["g0"],
            &["mid"],
            &[(2e-3, "a", "mid"), (3e-3, "mid", "b")],
        ),
        (
            top(
                "electrical g0, mid;\n    ground g0;",
                &[
                    "I(a, mid) <+ 2m * V(a, mid);",
                    "I(mid, b) <+ 3m * V(mid, b);",
                    "I(a, b) <+ 5m * V(g0) + 5m * V(g0, a) + 5m * V(a, g0);",
                ],
            ),
            &["g0"],
            &["mid"],
            &[(2e-3, "a", "mid"), (3e-3, "mid", "b")],
        ),
        // a flow from the reference node to itself is in no equation
        (
            top(
                "electrical g0, mid, g1;\n    ground g0, g1;",
                &[
                    "I(g0) <+ 1m;",
                    "I(g0, g1) <+ 2m * V(a, b);",
                    "I(a, mid) <+ 2m * V(a, mid);",
                    "I(mid, g1) <+ 3m * V(mid, g1);",
                    "I(a, b) <+ 1u * V(a, b);",
                ],
            ),
            &["g0", "g1"],
            &["mid"],
            &[(2e-3, "a", "mid"), (3e-3, "mid", "g1"), (1e-6, "a", "b")],
        ),
        // at the ports of instances
        (
            top("electrical g0, mid;\n    ground g0;", &[]).replace(
                "    analog begin\n    end\n",
                "    leaf x1(a, g0), x2(a, mid), x3(mid, g0), x4(mid, b);\n",
            ),
            &["g0"],
            &["mid"],
            &[(1e-3, "a", "g0"), (1e-3, "a", "mid"), (1e-3, "mid", "g0"), (1e-3, "mid", "b")],
        ),
    ];

    for compact in [true, false] {
        for (k, (source, grounds, inner, branches)) in cases.iter().enumerate() {
            let what = format!("compact={compact}, case {k}");
            let root_file = Utf8PathBuf::try_from(std::env::temp_dir())?
                .join(format!("openvaf_ground_nets_{compact}_{k}.va"));
            std::fs::write(&root_file, source)?;
            let libs = compile_and_load_modules(&root_file, compact);
            let desc = libs
                .iter()
                .find(|desc| unsafe { osdi_str(desc.name) } == "top")
                .expect("module top was compiled");
            assert_eq!(desc.num_terminals, 2, "{what}");

            // the node of a ground net and the reference node are a collapsible pair
            let names: Vec<&str> =
                desc.nodes().iter().map(|node| unsafe { osdi_str(node.name) }).collect();
            let pair_of = |ground: &str| {
                let node = names.iter().position(|name| *name == ground)? as u32;
                desc.collapsible().iter().position(|&OsdiNodePair { node_1, node_2 }| {
                    node_1 == node && node_2 == u32::MAX
                })
            };
            for ground in *grounds {
                assert!(pair_of(ground).is_some(), "{what}: {ground} of {names:?}");
            }

            let model = desc.new_model();
            model.process_params()?;
            let mut instance = model.new_instance();
            let mut sim = instance.mock_simulation(&model, desc.num_terminals, 300.0)?;
            // ... which the set-up of the instance marks as collapsed
            for ground in *grounds {
                let pair = pair_of(ground).unwrap();
                assert!(instance.collapsed()[pair], "{what}: {ground}");
            }
            // the simulator has no unknown for a ground net ("gnd" is its reference node)
            let mut nodes: Vec<&str> =
                sim.nodes.iter().copied().filter(|node| *node != "gnd").collect();
            nodes.sort_unstable();
            let mut expected: Vec<&str> = ["a", "b"].iter().chain(inner.iter()).copied().collect();
            expected.sort_unstable();
            assert_eq!(nodes, expected, "{what}: nodes");

            for node in &expected {
                sim.set_voltage(node, potential(node, grounds));
            }
            instance.eval(&model, &mut sim, EvalFlags::ANALYSIS_DC);
            instance.load_dae(&model, &mut sim);
            for node in &expected {
                let i_exp: f64 = branches
                    .iter()
                    .map(|&(g, hi, lo)| {
                        let i = g * (potential(hi, grounds) - potential(lo, grounds));
                        match () {
                            _ if hi == *node => i,
                            _ if lo == *node => -i,
                            _ => 0.0,
                        }
                    })
                    .sum();
                let i = sim.read_residual(node).0;
                assert!(
                    (i - i_exp).abs() <= 1e-12 * i_exp.abs().max(1e-9),
                    "{what}: {i:e} A leaves {node}, expected {i_exp:e} A"
                );
                // every unknown has its own entry of the matrix
                assert!(sim.read_jacobian_entry(node, node).is_some(), "{what}: {node}");
            }
        }
    }
    Ok(())
}

pub fn unconnected() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    // the declarations, the statements, the nets that nothing is connected to, the nodes
    // of the simulation beside the ports, the conductances
    let cases: [(&str, &[&str], &[&str], &[&str], &[Branch]); 11] = [
        // in front of the other net of the module, and behind it
        (
            "electrical free, mid;",
            &["I(a, mid) <+ 2m * V(a, mid);", "I(mid, b) <+ 3m * V(mid, b);"],
            &["free"],
            &["mid"],
            &[(2e-3, "a", "mid"), (3e-3, "mid", "b")],
        ),
        (
            "electrical mid, free;",
            &["I(a, mid) <+ 2m * V(a, mid);", "I(mid, b) <+ 3m * V(mid, b);"],
            &["free"],
            &["mid"],
            &[(2e-3, "a", "mid"), (3e-3, "mid", "b")],
        ),
        // several, of two disciplines
        (
            "electrical f1, mid, f2;\n    thermal f3;",
            &["I(a, mid) <+ 2m * V(a, mid);", "I(mid, b) <+ 3m * V(mid, b);"],
            &["f1", "f2", "f3"],
            &["mid"],
            &[(2e-3, "a", "mid"), (3e-3, "mid", "b")],
        ),
        // a net that only a statement that is never reached is connected to
        (
            "electrical free, mid;",
            &[
                "I(a, mid) <+ 2m * V(a, mid);",
                "I(mid, b) <+ 3m * V(mid, b);",
                "if (0) I(free, b) <+ 1m * V(free, b);",
            ],
            &["free"],
            &["mid"],
            &[(2e-3, "a", "mid"), (3e-3, "mid", "b")],
        ),
        // a net whose potential is read is an unknown: it is left to the simulator
        (
            "electrical seen, mid;",
            &[
                "I(a, mid) <+ 2m * V(a, mid);",
                "I(mid, b) <+ 3m * V(mid, b);",
                "I(a, b) <+ 1m * V(seen);",
            ],
            &[],
            &["mid", "seen"],
            &[(2e-3, "a", "mid"), (3e-3, "mid", "b"), (1e-3 * 0.125, "a", "one")],
        ),
        // read by what is no contribution: a system task, a variable of the operating
        // point, the expression of an event, and as the second net of a potential
        (
            "electrical seen, mid;",
            &[
                "I(a, mid) <+ 2m * V(a, mid);",
                "I(mid, b) <+ 3m * V(mid, b);",
                "$strobe(\"%g\", V(seen));",
            ],
            &[],
            &["mid", "seen"],
            &[(2e-3, "a", "mid"), (3e-3, "mid", "b")],
        ),
        (
            "electrical seen, mid;\n    (* desc = \"what is seen\" *) real x;",
            &["I(a, mid) <+ 2m * V(a, mid);", "I(mid, b) <+ 3m * V(mid, b);", "x = V(seen);"],
            &[],
            &["mid", "seen"],
            &[(2e-3, "a", "mid"), (3e-3, "mid", "b")],
        ),
        (
            "electrical seen, mid;",
            &[
                "I(a, mid) <+ 2m * V(a, mid);",
                "I(mid, b) <+ 3m * V(mid, b);",
                "@(cross(V(seen) - 0.5, 0)) $strobe(\"crossed\");",
            ],
            &[],
            &["mid", "seen"],
            &[(2e-3, "a", "mid"), (3e-3, "mid", "b")],
        ),
        (
            "electrical seen, mid;",
            &[
                "I(a, mid) <+ 2m * V(a, mid);",
                "I(mid, b) <+ 3m * V(mid, b);",
                "$strobe(\"%g\", V(a, seen));",
            ],
            &[],
            &["mid", "seen"],
            &[(2e-3, "a", "mid"), (3e-3, "mid", "b")],
        ),
        // a second name of a net (a potential of zero between the two) is that net, and
        // not the reference node
        (
            "electrical mid, alias;",
            &[
                "I(a, mid) <+ 2m * V(a, mid);",
                "I(mid, b) <+ 3m * V(mid, b);",
                "V(alias, mid) <+ 0;",
            ],
            &[],
            &["mid"],
            &[(2e-3, "a", "mid"), (3e-3, "mid", "b")],
        ),
        (
            "electrical mid, alias;",
            &[
                "I(a, mid) <+ 2m * V(a, mid);",
                "I(mid, b) <+ 3m * V(mid, b);",
                "V(mid, alias) <+ 0;",
            ],
            &[],
            &["mid"],
            &[(2e-3, "a", "mid"), (3e-3, "mid", "b")],
        ),
    ];

    for compact in [true, false] {
        for (k, (decls, body, free, inner, branches)) in cases.iter().enumerate() {
            let what = format!("compact={compact}, case {k}");
            let root_file = Utf8PathBuf::try_from(std::env::temp_dir())?
                .join(format!("openvaf_ground_unconnected_{compact}_{k}.va"));
            std::fs::write(&root_file, top(decls, body))?;
            let libs = compile_and_load_modules(&root_file, compact);
            let desc = libs
                .iter()
                .find(|desc| unsafe { osdi_str(desc.name) } == "top")
                .expect("module top was compiled");

            let names: Vec<&str> =
                desc.nodes().iter().map(|node| unsafe { osdi_str(node.name) }).collect();
            let model = desc.new_model();
            model.process_params()?;
            let mut instance = model.new_instance();
            let mut sim = instance.mock_simulation(&model, desc.num_terminals, 300.0)?;
            // the node of such a net and the reference node are a pair that is collapsed
            for net in *free {
                let node = names.iter().position(|name| name == net).unwrap() as u32;
                let pair =
                    desc.collapsible().iter().position(|&OsdiNodePair { node_1, node_2 }| {
                        node_1 == node && node_2 == u32::MAX
                    });
                let pair = pair.unwrap_or_else(|| panic!("{what}: {net} of {names:?}"));
                assert!(instance.collapsed()[pair], "{what}: {net}");
            }
            // and no other net is collapsed into the reference node
            for (pair, &OsdiNodePair { node_1, node_2 }) in desc.collapsible().iter().enumerate() {
                let net = names[node_1 as usize];
                if node_2 == u32::MAX && !net.contains('(') && instance.collapsed()[pair] {
                    assert!(free.contains(&net), "{what}: {net} is at the reference node");
                }
            }
            let mut nodes: Vec<&str> =
                sim.nodes.iter().copied().filter(|node| *node != "gnd").collect();
            nodes.sort_unstable();
            let mut expected: Vec<&str> = ["a", "b"].iter().chain(inner.iter()).copied().collect();
            expected.sort_unstable();
            assert_eq!(nodes, expected, "{what}: nodes");

            // "one" is 1 V above the reference: a conductance to it is a current
            let volt = |node: &str| if node == "one" { 1.0 } else { potential(node, &[]) };
            for node in &expected {
                sim.set_voltage(node, volt(node));
            }
            instance.eval(&model, &mut sim, EvalFlags::ANALYSIS_DC);
            instance.load_dae(&model, &mut sim);
            for node in ["a", "b", "mid"] {
                let i_exp: f64 = branches
                    .iter()
                    .map(|&(g, hi, lo)| {
                        let i = if lo == "one" { g } else { g * (volt(hi) - volt(lo)) };
                        match () {
                            _ if hi == node => i,
                            _ if lo == node || (lo == "one" && node == "b") => -i,
                            _ => 0.0,
                        }
                    })
                    .sum();
                let i = sim.read_residual(node).0;
                assert!(
                    (i - i_exp).abs() <= 1e-12 * i_exp.abs().max(1e-9),
                    "{what}: {i:e} A leaves {node}, expected {i_exp:e} A"
                );
            }
        }
    }
    Ok(())
}

/// A net that is tied to the reference node and to another net.
///
/// `V(n1) <+ 0;` makes n1 the reference node and `V(n1, n2) <+ 0;` makes n1 and n2 one node.
/// The descriptor has a pair of nodes for each, and a simulator may collapse the pairs one
/// after the other in the order of the list (ngspice does, and the simulator of these tests
/// does it in the same way). With the pair of n1 and the reference node in front of the pair
/// of n1 and n2, as the statements are, n1 was the reference node already when its pair
/// with n2 came, and the set-up stopped here; ngspice went on with n1 and n2 as one unknown
/// that is not the reference node. The pair of such a net with the reference node is behind
/// the pairs of two nets now, and a tie that is written twice, with its nets in both orders,
/// is one pair. The pair of a net that is tied to no other net stays where its statement is.
pub fn ties() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    // the ties in the order of the statements (the second net, and whether the parameter sw
    // switches the tie), the value of sw, the nets at the reference node, the groups of the
    // other nets that are one node (the first one of a group names the unknown)
    type Tie = (&'static str, Option<&'static str>, bool);
    type Case = (
        &'static str,
        &'static [Tie],
        f64,
        &'static [&'static str],
        &'static [&'static [&'static str]],
    );
    const ALL: &[&str] = &["n1", "n2", "n3"];
    let cases: [Case; 19] = [
        (
            "ground_tie",
            &[("n1", None, false), ("n1", Some("n2"), false)],
            1.0,
            &["n1", "n2"],
            &[&["n3"]],
        ),
        (
            "tie_ground",
            &[("n1", Some("n2"), false), ("n1", None, false)],
            1.0,
            &["n1", "n2"],
            &[&["n3"]],
        ),
        (
            "ground_tie_reversed",
            &[("n1", None, false), ("n2", Some("n1"), false)],
            1.0,
            &["n1", "n2"],
            &[&["n3"]],
        ),
        (
            "tie_reversed_ground",
            &[("n2", Some("n1"), false), ("n1", None, false)],
            1.0,
            &["n1", "n2"],
            &[&["n3"]],
        ),
        (
            "ground_other_end",
            &[("n2", None, false), ("n1", Some("n2"), false)],
            1.0,
            &["n1", "n2"],
            &[&["n3"]],
        ),
        (
            "chain_from_ground",
            &[("n2", None, false), ("n1", Some("n2"), false), ("n2", Some("n3"), false)],
            1.0,
            ALL,
            &[],
        ),
        (
            "chain_ground_inside",
            &[("n1", Some("n2"), false), ("n2", None, false), ("n2", Some("n3"), false)],
            1.0,
            ALL,
            &[],
        ),
        (
            "chain_to_ground",
            &[("n1", Some("n2"), false), ("n2", Some("n3"), false), ("n3", None, false)],
            1.0,
            ALL,
            &[],
        ),
        ("tie_alone", &[("n1", Some("n3"), false)], 1.0, &[], &[&["n1", "n3"], &["n2"]]),
        // a net that is tied to no other net: its pair stays where its statement is
        (
            "untied_first",
            &[("n3", None, false), ("n1", Some("n2"), false)],
            1.0,
            &["n3"],
            &[&["n1", "n2"]],
        ),
        (
            "switched_tie",
            &[("n1", None, false), ("n1", Some("n2"), true)],
            1.0,
            &["n1", "n2"],
            &[&["n3"]],
        ),
        (
            "switched_tie",
            &[("n1", None, false), ("n1", Some("n2"), true)],
            0.0,
            &["n1"],
            &[&["n2"], &["n3"]],
        ),
        (
            "switched_ground",
            &[("n1", None, true), ("n1", Some("n2"), false)],
            1.0,
            &["n1", "n2"],
            &[&["n3"]],
        ),
        (
            "switched_ground",
            &[("n1", None, true), ("n1", Some("n2"), false)],
            0.0,
            &[],
            &[&["n1", "n2"], &["n3"]],
        ),
        (
            "switched_both",
            &[("n1", None, true), ("n1", Some("n2"), true), ("n2", Some("n3"), false)],
            1.0,
            ALL,
            &[],
        ),
        (
            "switched_both",
            &[("n1", None, true), ("n1", Some("n2"), true), ("n2", Some("n3"), false)],
            0.0,
            &[],
            &[&["n1"], &["n2", "n3"]],
        ),
        // the same tie on two branches with a name, whose nets are in the two orders
        (
            "twice_named",
            &[("b1", None, false), ("b2", None, false)],
            1.0,
            &[],
            &[&["n1", "n2"], &["n3"]],
        ),
        // the same tie twice, with its nets in both orders: one pair
        (
            "twice",
            &[("n1", Some("n2"), false), ("n2", Some("n1"), false)],
            1.0,
            &[],
            &[&["n1", "n2"], &["n3"]],
        ),
        (
            "twice_and_ground",
            &[("n1", None, false), ("n1", Some("n2"), false), ("n2", Some("n1"), true)],
            1.0,
            &["n1", "n2"],
            &[&["n3"]],
        ),
    ];

    // the pairs of some of the modules, in their order
    let listed: [(&str, &[&str]); 7] = [
        ("ground_tie", &["(n1, n2)", "(n1, gnd)"]),
        ("tie_ground", &["(n1, n2)", "(n1, gnd)"]),
        ("ground_tie_reversed", &["(n2, n1)", "(n1, gnd)"]),
        ("chain_ground_inside", &["(n1, n2)", "(n2, n3)", "(n2, gnd)"]),
        ("twice", &["(n1, n2)"]),
        ("twice_named", &["(n1, n2)"]),
        ("untied_first", &["(n3, gnd)", "(n1, n2)"]),
    ];

    let mut wrong = Vec::new();
    for compact in [true, false] {
        // Three files have a row for each value of sw. The files that are compiled in this
        // mode, by name and text, and their modules: a file is compiled for its first row.
        let mut compiled: Vec<(&str, String, &'static [crate::load::OsdiDescriptor])> = Vec::new();
        for (name, ties, sw, grounded, groups) in &cases {
            let what = format!("compact={compact}, {name}, sw={sw}");
            let mut body: Vec<String> = ties
                .iter()
                .map(|(hi, lo, switched)| {
                    let nets = lo.map_or(hi.to_string(), |lo| format!("{hi}, {lo}"));
                    format!("{}V({nets}) <+ 0;", if *switched { "if (sw > 0.5) " } else { "" })
                })
                .collect();
            body.extend(ALL.iter().map(|net| format!("I(a, {net}) <+ 1m * V(a, {net});")));
            body.push("I(n3) <+ 1m * V(n3);".to_owned());
            body.push("I(a, b) <+ 1u * V(a, b);".to_owned());
            let body: Vec<&str> = body.iter().map(String::as_str).collect();
            let source = top(
                "electrical n1, n2, n3;\n    branch (n1, n2) b1;\n    branch (n2, n1) b2;\n    \
                 parameter real sw = 1.0;",
                &body,
            );
            let root_file = Utf8PathBuf::try_from(std::env::temp_dir())?
                .join(format!("openvaf_ground_ties_{compact}_{name}.va"));
            let known = compiled.iter().find(|(known, text, _)| known == name && *text == source);
            let libs = match known {
                Some(&(_, _, libs)) => libs,
                None => {
                    std::fs::write(&root_file, &source)?;
                    let libs = compile_and_load_modules(&root_file, compact);
                    compiled.push((*name, source, libs));
                    libs
                }
            };
            let desc = libs
                .iter()
                .find(|desc| unsafe { osdi_str(desc.name) } == "top")
                .expect("module top was compiled");

            // the pair of a net with the reference node is behind every pair of two nets where
            // the net is tied to another net, and no two pairs have the same two nets
            let names: Vec<&str> =
                desc.nodes().iter().map(|node| unsafe { osdi_str(node.name) }).collect();
            let pairs: Vec<(u32, u32)> =
                desc.collapsible().iter().map(|pair| (pair.node_1, pair.node_2)).collect();
            let shown: Vec<String> = pairs
                .iter()
                .map(|&(hi, lo)| {
                    let lo = if lo == u32::MAX { "gnd" } else { names[lo as usize] };
                    format!("({}, {lo})", names[hi as usize])
                })
                .collect();
            if let Some((_, expected)) = listed.iter().find(|it| it.0 == *name) {
                if shown != *expected {
                    wrong.push(format!("{what}: the pairs are {shown:?}, expected {expected:?}"));
                }
            }
            let last_tie = pairs.iter().rposition(|pair| pair.1 != u32::MAX);
            let early = pairs.iter().enumerate().any(|(k, &(net, lo))| {
                let tied = pairs
                    .iter()
                    .any(|&(hi, other)| other != u32::MAX && (hi == net || other == net));
                lo == u32::MAX && tied && last_tie.map_or(false, |tie| k < tie)
            });
            if early {
                wrong.push(format!(
                    "{what}: the pair of a net with the reference node is in front of a pair of \
                     two nets: {shown:?}"
                ));
            }
            let twice = pairs.iter().enumerate().any(|(k, &(hi, lo))| {
                pairs[..k].iter().any(|&other| other == (hi, lo) || other == (lo, hi))
            });
            if twice {
                wrong.push(format!("{what}: two pairs have the same nets: {shown:?}"));
            }

            let model = desc.new_model();
            model.set_real_param(desc.param_id("sw"), *sw);
            model.process_params()?;
            let mut instance = model.new_instance();
            let set_up = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                instance.mock_simulation(&model, desc.num_terminals, 300.0)
            }));
            let Ok(sim) = set_up else {
                wrong.push(format!(
                    "{what}: the set-up of the instance stopped, with the pairs {shown:?}"
                ));
                continue;
            };
            let mut sim = sim?;

            let mut nodes: Vec<&str> =
                sim.nodes.iter().copied().filter(|node| *node != "gnd").collect();
            nodes.sort_unstable();
            let mut expected: Vec<&str> =
                ["a", "b"].iter().copied().chain(groups.iter().map(|group| group[0])).collect();
            expected.sort_unstable();
            if nodes != expected {
                wrong.push(format!("{what}: the unknowns are {nodes:?}, expected {expected:?}, with the pairs {shown:?}"));
                continue;
            }
            // a at 1 V, b at 0.25 V, every other unknown at 0.125 V
            let at = |net: &str| if grounded.contains(&net) { 0.0 } else { 0.125 };
            for node in &expected {
                sim.set_voltage(node, potential(node, grounded));
            }
            instance.eval(&model, &mut sim, EvalFlags::ANALYSIS_DC);
            instance.load_dae(&model, &mut sim);
            let leaves_a: f64 =
                ALL.iter().map(|net| 1e-3 * (1.0 - at(net))).sum::<f64>() + 1e-6 * 0.75;
            let mut flows = vec![("a", leaves_a)];
            for group in groups.iter() {
                let from_a: f64 = group.iter().map(|_| -1e-3 * (1.0 - 0.125)).sum();
                let down = if group.contains(&"n3") { 1e-3 * 0.125 } else { 0.0 };
                flows.push((group[0], from_a + down));
            }
            for (node, i_exp) in flows {
                let i = sim.read_residual(node).0;
                if (i - i_exp).abs() > 1e-12 * i_exp.abs() {
                    wrong.push(format!("{what}: {i:e} A leaves {node}, expected {i_exp:e} A, with the pairs {shown:?}"));
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{} differences\n{}", wrong.len(), wrong.join("\n"));
    Ok(())
}

/// A port that is declared ground.
///
/// "Any net of continuous discipline can be declared to be ground. In this case, the node
/// associated with the net shall be the global reference node in the circuit. This is
/// compatible with all analog disciplines and can be used to bind a port of an instantiated
/// module to the reference node." (Verilog-AMS 2023, 1.3.1.1) A port is a net of a
/// continuous discipline like any other, and what the simulator connects to it is on the
/// same node: that node is the reference node.
///
/// The module read the potential of such a port as zero, and left the port a terminal like
/// the others: the node of the circuit at it was not tied to the reference node (2 V behind
/// 1 kilohm from 2 V, in ngspice and in VACASK, where 0 V is right). Now the terminal and
/// the reference node are a collapsible pair of the descriptor that the set-up of every
/// instance marks: the tie that `V(g) <+ 0;` at a port is, which the last case has.
pub fn ports() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    const LEAF_G: &str = "module leafg(p, n);\n    inout p, n;\n    electrical p, n;\n    ground \
                          n;\n    analog I(p, n) <+ 1m * V(p, n);\nendmodule\n";
    const LEAF_I: &str = "module leafi(p, n);\n    inout p, n;\n    electrical p, n;\n    \
                          electrical g0;\n    ground g0;\n    analog begin\n        I(p, g0) <+ \
                          1m * V(p, g0);\n        I(n, g0) <+ 2m * V(n, g0);\n    \
                          end\nendmodule\n";
    const LEAF_M: &str = "module leafm(p, n);\n    inout p, n;\n    electrical p, n, g0;\n    \
                          ground n, g0;\n    analog begin\n        I(p, n) <+ 1m * V(p, n);\n        \
                          I(p, g0) <+ 2m * V(p, g0);\n    end\nendmodule\n";
    // the name, what stands behind the include (the last module is `top`), the nets at the
    // reference node, the other unknowns, the conductances
    type Case =
        (&'static str, String, &'static [&'static str], &'static [&'static str], &'static [Branch]);
    let module = |ports: &str, decls: &str, body: &[&str]| {
        let body: String = body.iter().map(|stmt| format!("        {stmt}\n")).collect();
        format!(
            "module top({ports});\n    inout {ports};\n    electrical {ports};\n    {decls}\n    \
             analog begin\n{body}    end\nendmodule\n"
        )
    };
    let cases: Vec<Case> = vec![
        // the last port, the first one, one in the middle
        (
            "last",
            module("a, g", "ground g;", &["I(a, g) <+ 1m * V(a, g);"]),
            &["g"],
            &["a"],
            &[(1e-3, "a", "g")],
        ),
        (
            "first",
            module("g, a", "ground g;", &["I(a, g) <+ 1m * V(a, g);"]),
            &["g"],
            &["a"],
            &[(1e-3, "a", "g")],
        ),
        (
            "middle",
            module(
                "a, g, b",
                "electrical mid;\n    ground g;",
                &[
                    "I(a, mid) <+ 2m * V(a, mid);",
                    "I(mid, g) <+ 4m * V(mid, g);",
                    "I(mid, b) <+ 3m * V(mid, b);",
                ],
            ),
            &["g"],
            &["a", "b", "mid"],
            &[(2e-3, "a", "mid"), (4e-3, "mid", "g"), (3e-3, "mid", "b")],
        ),
        // two such ports, with a flow between them, which is in no equation; and a net of
        // the module that is declared ground beside a port that is
        (
            "two",
            module(
                "a, g, b, h",
                "ground g, h;",
                &[
                    "I(a, g) <+ 1m * V(a, g);",
                    "I(b, h) <+ 2m * V(b, h);",
                    "I(g, h) <+ 5m * V(a, b);",
                ],
            ),
            &["g", "h"],
            &["a", "b"],
            &[(1e-3, "a", "g"), (2e-3, "b", "h")],
        ),
        (
            "port_and_net",
            module(
                "a, g, b",
                "electrical g0;\n    ground g, g0;",
                &["I(a, g) <+ 1m * V(a, g);", "I(b, g0) <+ 2m * V(b, g0);"],
            ),
            &["g", "g0"],
            &["a", "b"],
            &[(1e-3, "a", "g"), (2e-3, "b", "g0")],
        ),
        // branches with a name in both directions, and the potential of the port read
        (
            "named",
            module(
                "a, b, g",
                "ground g;\n    branch (a, g) ba;\n    branch (g, b) bb;",
                &[
                    "I(ba) <+ 1m * V(ba);",
                    "I(bb) <+ 2m * V(bb);",
                    "I(a, b) <+ 5m * V(g) + 5m * V(g, a) + 5m * V(a, g);",
                ],
            ),
            &["g"],
            &["a", "b"],
            &[(1e-3, "a", "g"), (2e-3, "g", "b")],
        ),
        // a port that is declared ground and that no statement names
        (
            "alone",
            module("a, b, g", "ground g;", &["I(a, b) <+ 1m * V(a, b);"]),
            &["g"],
            &["a", "b"],
            &[(1e-3, "a", "b")],
        ),
        // of another discipline
        (
            "thermal",
            module("a, b, tg", "ground tg;", &["I(a, b) <+ 1m * V(a, b);", "Pwr(tg) <+ 1m;"])
                .replace("electrical a, b, tg;", "electrical a, b;\n    thermal tg;"),
            &["tg"],
            &["a", "b"],
            &[(1e-3, "a", "b")],
        ),
        // at the port of an instance: the module of the instance sees the reference node
        (
            "passed_on",
            format!(
                "{LEAF}{}",
                module("a, g", "ground g;", &[])
                    .replace("    analog begin\n    end\n", "    leaf x1(a, g);\n")
            ),
            &["g"],
            &["a"],
            &[(1e-3, "a", "g")],
        ),
        // the port of the module of an instance is declared ground: the net that is
        // connected to it is the reference node, a port of the module that has the instance
        // and a net of its own
        (
            "of_an_instance_at_a_port",
            format!(
                "{LEAF_G}{}",
                module("a, b", "", &[])
                    .replace("    analog begin\n    end\n", "    leafg x1(a, b);\n")
            ),
            &["b"],
            &["a"],
            &[(1e-3, "a", "b")],
        ),
        (
            "of_an_instance_at_a_net",
            format!(
                "{LEAF}{LEAF_G}{}",
                module("a, b", "electrical mid;", &[]).replace(
                    "    analog begin\n    end\n",
                    "    leafg x1(a, mid);\n    leaf x2(b, mid);\n"
                )
            ),
            &["mid"],
            &["a", "b"],
            &[(1e-3, "a", "mid"), (1e-3, "b", "mid")],
        ),
        // the module of an instance has a ground net of its own (the declaration lost its
        // `ground` in the text that the modules are flattened to, which was no declaration
        // any more: "unexpected token ';'" in a file that the user does not have)
        (
            "net_of_an_instance",
            format!(
                "{LEAF_I}{}",
                module("a, b", "", &[])
                    .replace("    analog begin\n    end\n", "    leafi x1(a, b);\n")
            ),
            &["x1__g0"],
            &["a", "b"],
            &[(1e-3, "a", "x1__g0"), (2e-3, "b", "x1__g0")],
        ),
        // one declaration for a port and a net of the module of an instance
        (
            "port_and_net_of_an_instance",
            format!(
                "{LEAF_M}{}",
                module("a, b", "", &[])
                    .replace("    analog begin\n    end\n", "    leafm x1(a, b);\n")
            ),
            &["b", "x1__n", "x1__g0"],
            &["a"],
            &[(1e-3, "a", "b"), (2e-3, "a", "x1__g0")],
        ),
        // the port is left open: it is the reference node all the same
        (
            "of_an_instance_left_open",
            format!(
                "{LEAF_G}{}",
                module("a, b", "", &["I(a, b) <+ 1u * V(a, b);"])
                    .replace("    analog begin\n", "    leafg x1(.p(a));\n    analog begin\n")
            ),
            &["x1__n"],
            &["a", "b"],
            &[(1e-3, "a", "x1__n"), (1e-6, "a", "b")],
        ),
        // two levels: the module of the instance passes its ground port on
        (
            "two_levels",
            format!(
                "{LEAF}module mid2(p, n);\n    inout p, n;\n    electrical p, n;\n    ground \
                 n;\n    leaf x1(p, n);\nendmodule\n{}",
                module("a, b", "", &[])
                    .replace("    analog begin\n    end\n", "    mid2 y1(a, b);\n")
            ),
            &["b", "y1__n"],
            &["a"],
            &[(1e-3, "a", "b")],
        ),
        // at a bit of a bus
        (
            "of_an_instance_at_a_bit",
            format!(
                "{LEAF_G}module top(a, w);\n    inout a;\n    inout [1:0] w;\n    electrical \
                 a;\n    electrical [1:0] w;\n    leafg x1(a, w[1]);\n    analog I(a, w[0]) \
                 <+ 2m * V(a, w[0]);\nendmodule\n"
            ),
            &["w[1]", "x1__n"],
            &["a", "w[0]"],
            &[(1e-3, "a", "w[1]"), (2e-3, "a", "w[0]")],
        ),
        // a bus that is declared ground: a port of the module, and of the module of an
        // instance
        (
            "bus",
            "module top(a, g);\n    inout a;\n    inout [1:0] g;\n    electrical a;\n    \
             electrical [1:0] g;\n    ground [1:0] g;\n    analog begin\n        I(a, g[0]) <+ 1m * \
             V(a, g[0]);\n        I(a, g[1]) <+ 2m * V(a, g[1]);\n    end\nendmodule\n"
                .to_owned(),
            &["g[0]", "g[1]"],
            &["a"],
            &[(1e-3, "a", "g[0]"), (2e-3, "a", "g[1]")],
        ),
        (
            "bus_of_an_instance",
            "module leafb(p, n);\n    inout p;\n    inout [1:0] n;\n    electrical p;\n    \
             electrical [1:0] n;\n    ground [1:0] n;\n    analog begin\n        I(p, n[0]) <+ 1m * \
             V(p, n[0]);\n        I(p, n[1]) <+ 2m * V(p, n[1]);\n    end\nendmodule\nmodule \
             top(a, b, c);\n    inout a, b, c;\n    electrical a, b, c;\n    leafb x1(a, {b, \
             c});\nendmodule\n"
                .to_owned(),
            &["b", "c"],
            &["a"],
            &[(2e-3, "a", "b"), (1e-3, "a", "c")],
        ),
        // the tie written out: a potential of zero at a port
        (
            "tie_written_out",
            module("a, g", "", &["V(g) <+ 0;", "I(a, g) <+ 1m * V(a, g);"]),
            &["g"],
            &["a"],
            &[(1e-3, "a", "g")],
        ),
    ];

    let mut wrong = Vec::new();
    for compact in [true, false] {
        for (name, source, grounds, others, branches) in &cases {
            let what = format!("compact={compact}, {name}");
            let root_file = Utf8PathBuf::try_from(std::env::temp_dir())?
                .join(format!("openvaf_ground_ports_{compact}_{name}.va"));
            std::fs::write(&root_file, format!("`include \"disciplines.vams\"\n{source}"))?;
            let compiled =
                catch_unwind(AssertUnwindSafe(|| compile_and_load_modules(&root_file, compact)));
            let Ok(libs) = compiled else {
                wrong.push(format!("{what}: does not compile"));
                continue;
            };
            let desc = libs
                .iter()
                .find(|desc| unsafe { osdi_str(desc.name) } == "top")
                .expect("module top was compiled");
            let names: Vec<&str> =
                desc.nodes().iter().map(|node| unsafe { osdi_str(node.name) }).collect();
            let terminals = &names[..desc.num_terminals as usize];

            // a net at the reference node and the reference node are a collapsible pair
            let pair_of = |ground: &str| {
                let node = names.iter().position(|name| *name == ground)? as u32;
                desc.collapsible().iter().position(|&OsdiNodePair { node_1, node_2 }| {
                    node_1 == node && node_2 == u32::MAX
                })
            };
            let model = desc.new_model();
            model.process_params()?;
            let mut instance = model.new_instance();
            let mut sim = instance.mock_simulation(&model, desc.num_terminals, 300.0)?;
            let mut tied = true;
            for ground in *grounds {
                match pair_of(ground) {
                    // ... which the set-up of the instance marks as collapsed
                    Some(pair) if instance.collapsed()[pair] => (),
                    Some(_) => {
                        tied = false;
                        wrong.push(format!("{what}: the pair of {ground} is not marked"))
                    }
                    None => {
                        tied = false;
                        wrong.push(format!(
                            "{what}: {ground} and the reference node are no pair of {names:?}"
                        ))
                    }
                }
            }
            if !tied {
                continue;
            }
            // the unknowns of the simulation: the terminals, which the simulator connects
            // (this one does not carry out a tie at a terminal), and the nets of the module
            // that are not at the reference node
            let mut nodes: Vec<&str> =
                sim.nodes.iter().copied().filter(|node| *node != "gnd").collect();
            nodes.sort_unstable();
            let mut expected: Vec<&str> = terminals.to_vec();
            expected.extend(others.iter().filter(|net| !terminals.contains(net)));
            expected.sort_unstable();
            if nodes != expected {
                wrong.push(format!("{what}: the unknowns are {nodes:?}, expected {expected:?}"));
                continue;
            }
            // no potential is read from a terminal that is the reference node: whatever
            // the simulator has there, the module has zero. No entry of the matrix is in
            // its column.
            for node in &expected {
                let v = match () {
                    // the tie that is written out reads the potential: it is the simulator
                    // that makes it zero
                    _ if *name == "tie_written_out" => potential(node, grounds),
                    _ if grounds.contains(node) => 0.6,
                    _ => potential(node, grounds),
                };
                sim.set_voltage(node, v);
            }
            instance.eval(&model, &mut sim, EvalFlags::ANALYSIS_DC);
            instance.load_dae(&model, &mut sim);
            for node in *others {
                let i_exp: f64 = branches
                    .iter()
                    .map(|&(g, hi, lo)| {
                        let i = g * (potential(hi, grounds) - potential(lo, grounds));
                        match () {
                            _ if hi == *node => i,
                            _ if lo == *node => -i,
                            _ => 0.0,
                        }
                    })
                    .sum();
                let i = sim.read_residual(node).0;
                if (i - i_exp).abs() > 1e-12 * i_exp.abs().max(1e-9) {
                    wrong.push(format!("{what}: {i:e} A leaves {node}, expected {i_exp:e} A"));
                }
            }
            for ground in grounds.iter().filter(|net| terminals.contains(net)) {
                if *name == "tie_written_out" {
                    continue;
                }
                for row in &expected {
                    if sim.read_jacobian_entry(row, ground).is_some() {
                        wrong.push(format!(
                            "{what}: an entry of the matrix in the column of {ground}, row {row}"
                        ));
                    }
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{} differences\n{}", wrong.len(), wrong.join("\n"));
    Ok(())
}
