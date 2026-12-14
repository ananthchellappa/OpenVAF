//! The flow into a port: `I(<a>)`.
//!
//! "The port access function accesses the flow into a port of a module. The name of the
//! access function is derived from the flow nature of the discipline of the port. However
//! (<>) is used to delimit the port name, e.g., I(<a>) accesses the current through module
//! port a." (Verilog-AMS 2023, 5.4.3)
//!
//! What flows into a port of a module is what the rest of the circuit delivers to that
//! terminal, whatever the module is made of. The test is that rest: at each terminal a
//! source of potential behind a conductance (a: 1 V behind 1 S, b: 0.25 V behind 0.5 S,
//! c: -0.5 V behind 2 S). It solves the circuit with the residuals and the matrix of the
//! module, and compares the flow into each port as the module has it (the unknown
//! `flow(<a>)`, and the variable that is assigned `I(<a>)`) with the flow through that
//! conductance. With `$mfactor` devices in parallel the module has the flow of one of them:
//! "The value returned by any branch flow probe in the analog block, including those used in
//! indirect assignments, shall be divided by $mfactor" (6.3.6).
//!
//! The same is compared for small signals at three frequencies, with the stimulus at each
//! terminal in turn: the flow into a port has the charges of the module in it.

use camino::Utf8PathBuf;
use mini_harness::Result;

use crate::compile_and_load_modules;
use crate::ddt::{solve, Cx};
use crate::load::{osdi_str, EvalFlags, OsdiDescriptor};

/// The terminals: the potential of the source at each, and the conductance in front of it
const TERMINALS: [(&str, f64, f64); 3] = [("a", 1.0, 1.0), ("b", 0.25, 0.5), ("c", -0.5, 2.0)];

struct Case {
    what: &'static str,
    /// declarations beside the nets n1 and n2, the parameters r1 and r2, and ia, ib and ic
    decls: &'static str,
    stmts: &'static str,
    /// the ports whose flow is read
    reads: &'static [&'static str],
    /// values of r1 and r2, each with the unknowns of that instance in the order of their
    /// names
    settings: &'static [(f64, f64, &'static [&'static str])],
}

const CASES: &[Case] = &[
    Case {
        what: "a resistor between two ports",
        decls: "",
        stmts: "I(a, b) <+ V(a, b) / 2.0; ia = I(<a>); ib = I(<b>);",
        reads: &["a", "b"],
        settings: &[(0.0, 0.0, &["a", "b", "c", "flow(<a>)", "flow(<b>)"])],
    },
    Case {
        what: "a flow that is given",
        decls: "",
        stmts: "I(a, c) <+ 0.125; ia = I(<a>); ic = I(<c>);",
        reads: &["a", "c"],
        settings: &[(0.0, 0.0, &["a", "b", "c", "flow(<a>)", "flow(<c>)"])],
    },
    Case {
        what: "resistors at a net of the module",
        decls: "",
        stmts: "I(a, n1) <+ V(a, n1) / 2.0; I(n1, b) <+ V(n1, b) / 4.0; I(n1) <+ V(n1) / 8.0; \
                ia = I(<a>); ib = I(<b>);",
        reads: &["a", "b"],
        settings: &[(0.0, 0.0, &["a", "b", "c", "flow(<a>)", "flow(<b>)", "n1"])],
    },
    Case {
        what: "a diode",
        decls: "",
        stmts: "I(a, c) <+ 0.01 * (exp(V(a, c) / 0.4) - 1.0); ia = I(<a>); ic = I(<c>);",
        reads: &["a", "c"],
        settings: &[(0.0, 0.0, &["a", "b", "c", "flow(<a>)", "flow(<c>)"])],
    },
    // a net of the module that is one node with the port, or is not
    Case {
        what: "a series resistance that can be zero, on one branch",
        decls: "",
        stmts: "if (r1 > 0.0) I(a, n1) <+ V(a, n1) / r1; else V(a, n1) <+ 0.0; \
                I(n1, b) <+ V(n1, b) / 4.0; I(n1, c) <+ 0.5 * V(n1, c); ia = I(<a>);",
        reads: &["a"],
        settings: &[
            (0.0, 0.0, &["a", "b", "c", "flow(<a>)"]),
            (2.0, 0.0, &["a", "b", "c", "flow(<a>)", "n1"]),
        ],
    },
    Case {
        what: "a series resistance that can be zero, on two named branches",
        decls: "branch (a, n1) bi, bv;",
        stmts: "if (r1 > 0.0) I(bi) <+ V(bi) / r1; else V(bv) <+ 0.0; \
                I(n1, b) <+ V(n1, b) / 4.0; I(n1, c) <+ 0.5 * V(n1, c); ia = I(<a>); ib = I(<b>);",
        reads: &["a", "b"],
        settings: &[
            (0.0, 0.0, &["a", "b", "c", "flow(<a>)", "flow(<b>)"]),
            (2.0, 0.0, &["a", "b", "c", "flow(<a>)", "flow(<b>)", "n1"]),
        ],
    },
    Case {
        what: "a potential of zero without a condition",
        decls: "",
        stmts: "V(n1, a) <+ 0.0; I(n1, b) <+ V(n1, b) / 4.0; I(c, n1) <+ 0.5 * V(c, n1); \
                ia = I(<a>); ic = I(<c>);",
        reads: &["a", "c"],
        settings: &[(0.0, 0.0, &["a", "b", "c", "flow(<a>)", "flow(<c>)"])],
    },
    Case {
        what: "two series resistances behind one another",
        decls: "",
        stmts: "if (r1 > 0.0) I(a, n1) <+ V(a, n1) / r1; else V(a, n1) <+ 0.0; \
                if (r2 > 0.0) I(n1, n2) <+ V(n1, n2) / r2; else V(n1, n2) <+ 0.0; \
                I(n2, b) <+ V(n2, b) / 4.0; I(n1, c) <+ V(n1, c) / 8.0; I(n2) <+ 0.25 * V(n2); \
                ia = I(<a>); ib = I(<b>);",
        reads: &["a", "b"],
        settings: &[
            (0.0, 0.0, &["a", "b", "c", "flow(<a>)", "flow(<b>)"]),
            (2.0, 0.0, &["a", "b", "c", "flow(<a>)", "flow(<b>)", "n1"]),
            (0.0, 3.0, &["a", "b", "c", "flow(<a>)", "flow(<b>)", "n2"]),
            (2.0, 3.0, &["a", "b", "c", "flow(<a>)", "flow(<b>)", "n1", "n2"]),
        ],
    },
    Case {
        what: "a series resistance at each of two ports",
        decls: "",
        stmts: "if (r1 > 0.0) I(a, n1) <+ V(a, n1) / r1; else V(a, n1) <+ 0.0; \
                if (r2 > 0.0) I(b, n2) <+ V(b, n2) / r2; else V(b, n2) <+ 0.0; \
                I(n1, n2) <+ V(n1, n2) / 4.0; I(n1, c) <+ V(n1, c) / 8.0; I(n2) <+ 0.25 * V(n2); \
                ia = I(<a>); ib = I(<b>); ic = I(<c>);",
        reads: &["a", "b", "c"],
        settings: &[
            (0.0, 0.0, &["a", "b", "c", "flow(<a>)", "flow(<b>)", "flow(<c>)"]),
            (2.0, 0.0, &["a", "b", "c", "flow(<a>)", "flow(<b>)", "flow(<c>)", "n1"]),
            (0.0, 3.0, &["a", "b", "c", "flow(<a>)", "flow(<b>)", "flow(<c>)", "n2"]),
            (2.0, 3.0, &["a", "b", "c", "flow(<a>)", "flow(<b>)", "flow(<c>)", "n1", "n2"]),
        ],
    },
    // What flows from a port into another port or into the reference node is known outside
    // the module only: such a potential of zero stays a source of 0 V with its flow.
    Case {
        what: "a potential of zero between two ports",
        decls: "",
        stmts: "V(a, b) <+ 0.0; I(b, c) <+ V(b, c) / 2.0; ia = I(<a>); ib = I(<b>);",
        reads: &["a", "b"],
        settings: &[(0.0, 0.0, &["a", "b", "c", "flow(<a>)", "flow(<b>)", "flow(a,b)"])],
    },
    Case {
        what: "a potential of zero between a port and the reference node",
        decls: "",
        stmts: "V(a) <+ 0.0; I(a, b) <+ V(a, b) / 2.0; ia = I(<a>); ib = I(<b>);",
        reads: &["a", "b"],
        settings: &[(0.0, 0.0, &["a", "b", "c", "flow(<a>)", "flow(<b>)", "flow(a)"])],
    },
    Case {
        what: "a net of the module between two ports, each resistance zero or not",
        decls: "",
        stmts: "if (r1 > 0.0) I(a, n1) <+ V(a, n1) / r1; else V(a, n1) <+ 0.0; \
                if (r2 > 0.0) I(n1, b) <+ V(n1, b) / r2; else V(n1, b) <+ 0.0; \
                I(n1, c) <+ V(n1, c) / 8.0; ia = I(<a>); ib = I(<b>); ic = I(<c>);",
        reads: &["a", "b", "c"],
        settings: &[
            (0.0, 0.0, &["a", "b", "c", "flow(<a>)", "flow(<b>)", "flow(<c>)", "flow(n1,b)"]),
            (2.0, 0.0, &["a", "b", "c", "flow(<a>)", "flow(<b>)", "flow(<c>)", "flow(n1,b)", "n1"]),
            (0.0, 3.0, &["a", "b", "c", "flow(<a>)", "flow(<b>)", "flow(<c>)", "flow(n1,b)"]),
            (2.0, 3.0, &["a", "b", "c", "flow(<a>)", "flow(<b>)", "flow(<c>)", "flow(n1,b)", "n1"]),
        ],
    },
    Case {
        what: "a net of the module between a port and the reference node",
        decls: "",
        stmts: "if (r1 > 0.0) I(a, n1) <+ V(a, n1) / r1; else V(a, n1) <+ 0.0; \
                if (r2 > 0.0) I(n1) <+ V(n1) / r2; else V(n1) <+ 0.0; \
                I(n1, b) <+ V(n1, b) / 8.0; ia = I(<a>);",
        reads: &["a"],
        settings: &[
            (0.0, 0.0, &["a", "b", "c", "flow(<a>)", "flow(n1)"]),
            (2.0, 0.0, &["a", "b", "c", "flow(<a>)", "flow(n1)", "n1"]),
            (0.0, 3.0, &["a", "b", "c", "flow(<a>)", "flow(n1)"]),
            (2.0, 3.0, &["a", "b", "c", "flow(<a>)", "flow(n1)", "n1"]),
        ],
    },
    // the flow into a port in the value of a contribution
    Case {
        what: "the flow into a port as the flow of another branch",
        decls: "",
        stmts: "I(a, c) <+ V(a, c) / 2.0; I(b, c) <+ 2.0 * I(<a>);",
        reads: &["a"],
        settings: &[(0.0, 0.0, &["a", "b", "c", "flow(<a>)"])],
    },
    Case {
        what: "the flow into a port in a flow at that port",
        decls: "",
        stmts: "I(a, c) <+ V(a, c) / 2.0 + 0.25 * I(<a>); ia = I(<a>); ic = I(<c>);",
        reads: &["a", "c"],
        settings: &[(0.0, 0.0, &["a", "b", "c", "flow(<a>)", "flow(<c>)"])],
    },
    Case {
        what: "the flow into a port as a potential",
        decls: "",
        stmts: "I(a, c) <+ V(a, c) / 2.0; V(b, c) <+ 3.0 * I(<a>); ia = I(<a>); ib = I(<b>);",
        reads: &["a", "b"],
        settings: &[(0.0, 0.0, &["a", "b", "c", "flow(<a>)", "flow(<b>)", "flow(b,c)"])],
    },
    Case {
        what: "the flow into a port behind a series resistance that can be zero, as a flow",
        decls: "",
        stmts: "if (r1 > 0.0) I(a, n1) <+ V(a, n1) / r1; else V(a, n1) <+ 0.0; \
                I(n1, c) <+ V(n1, c) / 2.0; I(n1, b) <+ 0.5 * I(<a>) + 0.25 * I(<b>);",
        reads: &["a", "b"],
        settings: &[
            (0.0, 0.0, &["a", "b", "c", "flow(<a>)", "flow(<b>)"]),
            (2.0, 0.0, &["a", "b", "c", "flow(<a>)", "flow(<b>)", "n1"]),
        ],
    },
    // charges
    Case {
        what: "capacitors",
        decls: "",
        stmts: "I(a, n1) <+ ddt(2.0 * V(a, n1)) + V(a, n1) / 2.0; \
                I(n1, b) <+ V(n1, b) / 4.0 + ddt(0.5 * V(n1, b)); I(a, c) <+ ddt(0.125 * V(a, c)); \
                ia = I(<a>); ib = I(<b>); ic = I(<c>);",
        reads: &["a", "b", "c"],
        settings: &[(0.0, 0.0, &["a", "b", "c", "flow(<a>)", "flow(<b>)", "flow(<c>)", "n1"])],
    },
    Case {
        what: "capacitors behind a series resistance that can be zero",
        decls: "",
        stmts: "if (r1 > 0.0) I(a, n1) <+ V(a, n1) / r1; else V(a, n1) <+ 0.0; \
                I(n1, b) <+ ddt(2.0 * V(n1, b)) + V(n1, b) / 4.0; I(n1, c) <+ ddt(0.5 * V(n1, c)); \
                ia = I(<a>); ic = I(<c>);",
        reads: &["a", "c"],
        settings: &[
            (0.0, 0.0, &["a", "b", "c", "flow(<a>)", "flow(<c>)"]),
            (2.0, 0.0, &["a", "b", "c", "flow(<a>)", "flow(<c>)", "n1"]),
        ],
    },
    Case {
        what: "the derivative of the flow into a port",
        decls: "",
        stmts: "I(a, c) <+ V(a, c) / 2.0; I(b, c) <+ ddt(0.5 * I(<a>)); ib = I(<b>);",
        reads: &["a", "b"],
        settings: &[(0.0, 0.0, &["a", "b", "c", "flow(<a>)", "flow(<b>)"])],
    },
    // other ways to write it
    Case {
        what: "a port branch that is declared",
        decls: "branch (<a>) pa;",
        stmts: "I(a, b) <+ V(a, b) / 2.0; ia = I(pa);",
        reads: &["a"],
        settings: &[(0.0, 0.0, &["a", "b", "c", "flow(<a>)"])],
    },
    Case {
        what: "a port that nothing is connected to",
        decls: "",
        stmts: "I(a, b) <+ V(a, b) / 2.0; ic = I(<c>);",
        reads: &["c"],
        settings: &[(0.0, 0.0, &["a", "b", "c", "flow(<c>)"])],
    },
    Case {
        what: "the flow of a potential of zero that stays a branch, beside the flow into the port",
        decls: "real through;",
        stmts: "V(a, b) <+ 0.0; I(b, c) <+ V(b, c) / 2.0; through = I(a, b); \
                I(a, c) <+ 0.5 * through; ia = I(<a>);",
        reads: &["a"],
        settings: &[(0.0, 0.0, &["a", "b", "c", "flow(<a>)", "flow(a,b)"])],
    },
];

/// `pf(a, b, c)` with the declarations and the statements of the case
fn src(case: &Case) -> String {
    format!(
        r#"`include "disciplines.vams"
module pf(a, b, c);
    inout a, b, c;
    electrical a, b, c;
    electrical n1, n2;
    {}
    parameter real r1 = 0.0;
    parameter real r2 = 0.0;
    (* desc = "the flow into a" *) real ia;
    (* desc = "the flow into b" *) real ib;
    (* desc = "the flow into c" *) real ic;
    analog begin
        {}
    end
endmodule
"#,
        case.decls, case.stmts
    )
}

/// The circuit at its operating point
struct Point {
    /// the unknowns of the instance, without the reference node
    nodes: Vec<&'static str>,
    values: Vec<f64>,
    /// the matrix of the module there: its conductances and its capacitances
    matrix: Vec<Vec<(f64, f64)>>,
    /// the variables ia, ib and ic
    variables: [f64; 3],
}

/// Solves the circuit, or says what is wrong with its equations
fn operating_point(
    desc: &'static OsdiDescriptor,
    r1: f64,
    r2: f64,
    mfactor: f64,
) -> Result<std::result::Result<Point, String>> {
    let evaluate = |values: &[f64]| -> Result<_> {
        let model = desc.new_model();
        model.set_real_param(desc.param_id("r1"), r1);
        model.set_real_param(desc.param_id("r2"), r2);
        model.set_real_param(desc.param_id("$mfactor"), mfactor);
        model.process_params()?;
        let mut instance = model.new_instance();
        let mut sim = instance.mock_simulation(&model, desc.num_terminals, 300.0)?;
        let nodes: Vec<&'static str> =
            sim.nodes.iter().copied().filter(|node| *node != "gnd").collect();
        for (node, value) in nodes.iter().zip(values) {
            sim.set_voltage(node, *value);
        }
        instance.eval(&model, &mut sim, EvalFlags::ANALYSIS_DC | EvalFlags::CALC_OP);
        instance.load_dae(&model, &mut sim);
        let variables =
            ["ia", "ib", "ic"].map(|name| instance.real_opvar(&model, desc.opvar_id(name)));
        Ok((sim, nodes, variables))
    };
    let outside = |node: &str| TERMINALS.iter().find(|(name, ..)| *name == node);

    let count = evaluate(&[])?.1.len();
    let mut values = vec![0.0; count];
    for _ in 0..60 {
        let (sim, nodes, variables) = evaluate(&values)?;
        // what leaves each node: through the module, and through the conductance in front
        // of the source
        let leaves: Vec<f64> = nodes
            .iter()
            .zip(&values)
            .map(|(node, value)| {
                let module = sim.read_residual(node).0;
                outside(node).map_or(module, |&(_, source, g)| module + g * (value - source))
            })
            .collect();
        let matrix: Vec<Vec<(f64, f64)>> = nodes
            .iter()
            .map(|row| {
                nodes
                    .iter()
                    .map(|col| sim.read_jacobian_entry(row, col).unwrap_or((0.0, 0.0)))
                    .collect()
            })
            .collect();
        if leaves.iter().all(|it| it.abs() < 1e-13) {
            return Ok(Ok(Point { nodes, values, matrix, variables }));
        }
        let with_outside: Vec<Vec<Cx>> = matrix
            .iter()
            .enumerate()
            .map(|(i, row)| {
                row.iter()
                    .enumerate()
                    .map(|(j, entry)| {
                        let g = if i == j { outside(nodes[i]).map_or(0.0, |it| it.2) } else { 0.0 };
                        Cx(entry.0 + g, 0.0)
                    })
                    .collect()
            })
            .collect();
        let rhs: Vec<Cx> = leaves.iter().map(|it| Cx(-it, 0.0)).collect();
        let Some(step) = solve(with_outside, rhs) else {
            return Ok(Err(format!("the matrix of {nodes:?} has no inverse")));
        };
        for (value, step) in values.iter_mut().zip(step) {
            *value += step.0;
        }
    }
    Ok(Err("the equations of the circuit were not solved in 60 steps".to_owned()))
}

pub fn into_a_port() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    let mut differences: Vec<String> = Vec::new();
    let near =
        |found: f64, expected: f64| (found - expected).abs() <= 1e-9 * (1.0 + expected.abs());
    for compact in [true, false] {
        for (k, case) in CASES.iter().enumerate() {
            let root_file = Utf8PathBuf::try_from(std::env::temp_dir())?
                .join(format!("openvaf_port_flow_{compact}_{k}.va"));
            std::fs::write(&root_file, src(case))?;
            let libs = compile_and_load_modules(&root_file, compact);
            let desc: &OsdiDescriptor =
                libs.iter().find(|desc| unsafe { osdi_str(desc.name) } == "pf").unwrap();
            for &(r1, r2, unknowns) in case.settings {
                for mfactor in [1.0, 3.0] {
                    let at = format!(
                        "compact={compact} r1={r1} r2={r2} $mfactor={mfactor} {}: {}",
                        case.what, case.stmts
                    );
                    let point = match operating_point(desc, r1, r2, mfactor)? {
                        Ok(point) => point,
                        Err(wrong) => {
                            differences.push(format!("{at}: {wrong}"));
                            continue;
                        }
                    };
                    let mut found = point.nodes.clone();
                    found.sort_unstable();
                    let mut expected = unknowns.to_vec();
                    expected.sort_unstable();
                    if found != expected {
                        differences.push(format!(
                            "{at}: the unknowns are {found:?}, expected {expected:?}"
                        ));
                    }
                    let value = |node: &str| {
                        point.nodes.iter().position(|it| *it == node).map(|it| point.values[it])
                    };
                    for (index, &(port, source, g)) in TERMINALS.iter().enumerate() {
                        let name = format!("flow(<{port}>)");
                        if !case.reads.contains(&port) {
                            if value(&name).is_some() {
                                differences.push(format!("{at}: {name} is an unknown"));
                            }
                            continue;
                        }
                        // what the source delivers to the terminal, for one device
                        let Some(potential) = value(port) else {
                            differences.push(format!("{at}: {port} is no node"));
                            continue;
                        };
                        let delivered = g * (source - potential) / mfactor;
                        match value(&name) {
                            None => differences.push(format!("{at}: {name} is no unknown")),
                            Some(flow) if !near(flow, delivered) => differences.push(format!(
                                "{at}: {name} is {flow:e}, and {delivered:e} flow into {port}"
                            )),
                            Some(_) => (),
                        }
                        if case.stmts.contains(&format!("i{port} =")) {
                            let variable = point.variables[index];
                            if !near(variable, delivered) {
                                differences.push(format!(
                                    "{at}: i{port} is {variable:e}, and {delivered:e} flow into {port}"
                                ));
                            }
                        }
                    }

                    // small signals: the stimulus at each terminal in turn
                    for w in [1e-3, 1.0, 1e3] {
                        for &(stimulus, ..) in &TERMINALS {
                            let matrix: Vec<Vec<Cx>> = point
                                .matrix
                                .iter()
                                .enumerate()
                                .map(|(i, row)| {
                                    row.iter()
                                        .enumerate()
                                        .map(|(j, &(g, c))| {
                                            let outside = TERMINALS
                                                .iter()
                                                .find(|it| i == j && it.0 == point.nodes[i])
                                                .map_or(0.0, |it| it.2);
                                            Cx(g + outside, w * c)
                                        })
                                        .collect()
                                })
                                .collect();
                            let rhs: Vec<Cx> = point
                                .nodes
                                .iter()
                                .map(|node| {
                                    let g = TERMINALS
                                        .iter()
                                        .find(|it| it.0 == *node && it.0 == stimulus)
                                        .map_or(0.0, |it| it.2);
                                    Cx(g, 0.0)
                                })
                                .collect();
                            let Some(signal) = solve(matrix, rhs) else {
                                differences
                                    .push(format!("{at}: the matrix has no inverse at w={w}"));
                                continue;
                            };
                            let signal_of = |node: &str| {
                                point.nodes.iter().position(|it| *it == node).map(|it| signal[it])
                            };
                            for &(port, _, g) in &TERMINALS {
                                let name = format!("flow(<{port}>)");
                                let (Some(flow), Some(potential)) =
                                    (signal_of(&name), signal_of(port))
                                else {
                                    continue;
                                };
                                let source = if port == stimulus { 1.0 } else { 0.0 };
                                let delivered = Cx(source, 0.0).sub(potential).times(g / mfactor);
                                let scale = 1.0 + delivered.abs();
                                if flow.sub(delivered).abs() > 1e-9 * scale {
                                    differences.push(format!(
                                        "{at}: with the stimulus at {stimulus} and w={w}, {name} is \
                                         {flow:?}, and {delivered:?} flow into {port}"
                                    ));
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    assert!(
        differences.is_empty(),
        "{} differences, the first of them:\n{}",
        differences.len(),
        differences[..differences.len().min(12)].join("\n")
    );
    Ok(())
}
