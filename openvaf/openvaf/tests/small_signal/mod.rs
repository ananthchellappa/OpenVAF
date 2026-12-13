//! The flows at a node from the branches to other nodes are in its equation.
//!
//! The compiler looks for the nodes that are at zero in the large signal analysis (the nodes
//! of a noise network): a node with a flow that is linear in its potential, and beside that
//! nothing that is not at zero itself. What depends on the potential of such a node is left
//! out of the equations of the large signal analysis.
//!
//! The flows of a branch from the node to another node were not looked at where the potential
//! of that branch is read nowhere: a source of current (`I(a, q) <+ 1m;`), a charge, a
//! source of potential, a potential of zero that makes two nets one (`V(q, s) <+ 0;`). With
//! `I(q) <+ 2.0 * V(q);` beside one of them, the potential of `q` was taken for zero and its
//! conductance was in no equation: the flow into the node had nowhere to go, and a simulator
//! found no solution, or one with another potential.

use camino::Utf8PathBuf;
use mini_harness::Result;

use crate::compile_and_load_modules;
use crate::load::{osdi_str, EvalFlags};

fn potential(node: &str) -> f64 {
    match node {
        "a" => 1.0,
        "b" => 0.25,
        // the flow of the branch that is a source of current here: what the source gives
        "flow(a,q)" => 1e-3,
        _ => 0.375,
    }
}

/// The flows that leave the nodes a, b and the one inner node of each model, with and
/// without the time derivative: they are those of the statements
pub fn flow_from_another_node() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    let (va, vb, vq) = (potential("a"), potential("b"), potential("q"));
    // the statements, the node of the simulation beside a and b, the flows that leave a
    // and that node, and the charges there; b has the flow of the last statement alone
    let cases: [(&str, &str, &str, [f64; 2], [f64; 2]); 9] = [
        (
            "constant",
            "I(q) <+ 2.0 * V(q); I(a, q) <+ 1m; I(a, b) <+ 1m * V(q);",
            "q",
            [1e-3 + 1e-3 * vq, 2.0 * vq - 1e-3],
            [0.0, 0.0],
        ),
        (
            "reversed",
            "I(q) <+ 2.0 * V(q); I(q, a) <+ -1m; I(a, b) <+ 1m * V(q);",
            "q",
            [1e-3 + 1e-3 * vq, 2.0 * vq - 1e-3],
            [0.0, 0.0],
        ),
        (
            "of_a_potential",
            "I(q) <+ 2.0 * V(q); I(a, q) <+ 1m * V(a, b); I(a, b) <+ 1m * V(q);",
            "q",
            [1e-3 * (va - vb) + 1e-3 * vq, 2.0 * vq - 1e-3 * (va - vb)],
            [0.0, 0.0],
        ),
        (
            "charge",
            "I(q) <+ 2.0 * V(q); I(a, q) <+ ddt(1n * V(a, b)); I(a, b) <+ 1m * V(q);",
            "q",
            [1e-3 * vq, 2.0 * vq],
            [1e-9 * (va - vb), -1e-9 * (va - vb)],
        ),
        (
            "named_branch",
            "I(q) <+ 2.0 * V(q); I(feed) <+ 1m; I(a, b) <+ 1m * V(q);",
            "q",
            [1e-3 + 1e-3 * vq, 2.0 * vq - 1e-3],
            [0.0, 0.0],
        ),
        // two nets that a potential of zero makes one
        (
            "tied",
            "I(s) <+ -1.0 * V(a, b); I(q) <+ 2.0 * V(q); V(q, s) <+ 0; I(a, b) <+ 1m * V(q);",
            "q",
            [1e-3 * vq, 2.0 * vq - (va - vb)],
            [0.0, 0.0],
        ),
        // three nets
        (
            "tied_twice",
            "I(s) <+ -1.0 * V(a, b); I(q) <+ 2.0 * V(q); V(s, k) <+ 0; V(q, k) <+ 0; I(a, b) <+ 1m \
             * V(k);",
            "q",
            [1e-3 * vq, 2.0 * vq - (va - vb)],
            [0.0, 0.0],
        ),
        // a branch that is a source of potential or one of current: here one of current,
        // whose flow is an unknown of the simulation
        (
            "switch",
            "I(q) <+ 2.0 * V(q); if (sw > 0) V(a, q) <+ 0.5; else I(a, q) <+ 1m; I(a, b) <+ 1m * \
             V(q);",
            "q",
            [1e-3 + 1e-3 * vq, 2.0 * vq - 1e-3],
            [0.0, 0.0],
        ),
        // what stays as it was: a flow at the node itself
        (
            "at_the_node",
            "I(q) <+ 2.0 * V(q) - 1m; I(a, b) <+ 1m * V(q);",
            "q",
            [1e-3 * vq, 2.0 * vq - 1e-3],
            [0.0, 0.0],
        ),
    ];

    for compact in [true, false] {
        for (name, body, inner, resist, react) in &cases {
            let what = format!("compact={compact}, {name}");
            let source = format!(
                "`include \"disciplines.vams\"\nmodule top(a, b);\n    inout a, b;\n    electrical \
                 a, b;\n    electrical q, s, k;\n    branch (a, q) feed;\n    parameter real sw = \
                 0.0;\n    analog begin\n        {body}\n    end\nendmodule\n"
            );
            let root_file = Utf8PathBuf::try_from(std::env::temp_dir())?
                .join(format!("openvaf_small_signal_{compact}_{name}.va"));
            std::fs::write(&root_file, source)?;
            let libs = compile_and_load_modules(&root_file, compact);
            let desc = libs
                .iter()
                .find(|desc| unsafe { osdi_str(desc.name) } == "top")
                .expect("module top was compiled");

            let model = desc.new_model();
            model.process_params()?;
            let mut instance = model.new_instance();
            let mut sim = instance.mock_simulation(&model, desc.num_terminals, 300.0)?;
            let nodes: Vec<&str> =
                sim.nodes.iter().copied().filter(|node| *node != "gnd").collect();
            assert_eq!(nodes[..3], ["a", "b", *inner], "{what}: the nodes of the simulation");
            let flows = if *name == "switch" { &["flow(a,q)"][..] } else { &[] };
            assert_eq!(&nodes[3..], flows, "{what}: the other unknowns of the simulation");
            for node in &nodes {
                sim.set_voltage(node, potential(node));
            }
            instance.eval(&model, &mut sim, EvalFlags::ANALYSIS_DC);
            instance.load_dae(&model, &mut sim);
            let expected = [
                ("a", resist[0], react[0]),
                (*inner, resist[1], react[1]),
                ("b", -1e-3 * vq, 0.0),
                // the equation of the flow of a branch: it is what the source gives
                ("flow(a,q)", 0.0, 0.0),
            ];
            for &(node, i_exp, q_exp) in &expected[..nodes.len()] {
                let (i, q) = sim.read_residual(node);
                assert!(
                    (i - i_exp).abs() <= 1e-12 * i_exp.abs().max(1e-9),
                    "{what}: {i:e} A leaves {node}, expected {i_exp:e} A"
                );
                assert!(
                    (q - q_exp).abs() <= 1e-12 * q_exp.abs().max(1e-15),
                    "{what}: the charge at {node} is {q:e} C, expected {q_exp:e} C"
                );
            }
        }
    }
    Ok(())
}
