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
//! Before, the node was an unknown of its own that no potential was read from: its column of
//! the matrix was empty. VACASK stopped ("NaN found in vector, row node 'nx:gnd'"), ngspice
//! with KLU gave 0 V at every node of the circuit where the net was not the last one of the
//! module, and a flow into the ground net alone (`I(gnd) <+ x`) was a panic of the compiler.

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
