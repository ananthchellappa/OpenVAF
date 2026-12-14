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
//!
//! Noise ([`noise`]). A flow that is noise and leaves the port, or a net that can be one node
//! with it, is a part of the flow into the port. Where the flow into the port is in an
//! equation (the value of a contribution), the noise at the terminals depends on that. Each
//! module is compared with its twin: the same statements behind a source of 0 V in front of
//! each port whose flow is read, with the flow of that source in the place of the flow into
//! the port. The density of the noise at each terminal is the same in both, in all and for
//! the sources of each name, and for each source of the module the flow into the port is
//! what the conductance in front of the terminal delivers.

use camino::Utf8PathBuf;
use mini_harness::Result;

use crate::compile_and_load_modules;
use crate::ddt::{solve, Cx};
use crate::load::{osdi_str, EvalFlags, OsdiDescriptor};
use crate::networks::Rng;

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
    text(case.decls, case.stmts)
}

/// `pf(a, b, c)` with these declarations and statements
pub(crate) fn text(decls: &str, stmts: &str) -> String {
    format!("`include \"disciplines.vams\"\n{}", module("pf", decls, stmts))
}

/// A module with the terminals a, b and c, and with these declarations and statements
fn module(name: &str, decls: &str, stmts: &str) -> String {
    format!(
        r#"module {name}(a, b, c);
    inout a, b, c;
    electrical a, b, c;
    electrical n1, n2;
    {decls}
    parameter real r1 = 0.0;
    parameter real r2 = 0.0;
    (* desc = "the flow into a" *) real ia;
    (* desc = "the flow into b" *) real ib;
    (* desc = "the flow into c" *) real ic;
    analog begin
        {stmts}
    end
endmodule
"#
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
        // what rounding leaves is in proportion to the count of devices in parallel
        if leaves.iter().all(|it| it.abs() < 1e-13 * mfactor.max(1.0)) {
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

struct NoiseCase {
    what: &'static str,
    decls: &'static str,
    stmts: &'static str,
    /// the ports whose flow is read
    reads: &'static [&'static str],
    /// the ports whose flow is in an equation: it has the noise of every source in it
    exact: &'static [&'static str],
    /// values of r1 and r2, each with the unknowns of that instance in the order of their
    /// names
    settings: &'static [(f64, f64, &'static [&'static str])],
}

const NOISE_CASES: &[NoiseCase] = &[
    // The flow into the port is in an equation, and a source of noise leaves the port: the
    // source has an unknown, which is in the row of the net and in the flow into the port.
    NoiseCase {
        what: "noise that leaves the port, the flow as the flow of another branch",
        decls: "",
        stmts: "I(a, c) <+ V(a, c) / 2.0 + white_noise(1e-18, \"w\"); I(b, c) <+ 2.0 * I(<a>);",
        reads: &["a"],
        exact: &["a"],
        settings: &[(0.0, 0.0, &["a", "b", "c", "flow(<a>)", "implicit_equation_0"])],
    },
    NoiseCase {
        what: "noise that comes to the port",
        decls: "",
        stmts: "I(c, a) <+ V(c, a) / 2.0 + white_noise(1e-18, \"w\"); I(b, c) <+ 2.0 * I(<a>);",
        reads: &["a"],
        exact: &["a"],
        settings: &[(0.0, 0.0, &["a", "b", "c", "flow(<a>)", "implicit_equation_0"])],
    },
    NoiseCase {
        what: "noise from the port to the reference node",
        decls: "",
        stmts: "I(a) <+ V(a) / 2.0 + flicker_noise(1e-16, 1.0, \"f\"); I(b, c) <+ 2.0 * I(<a>);",
        reads: &["a"],
        exact: &["a"],
        settings: &[(0.0, 0.0, &["a", "b", "c", "flow(<a>)", "implicit_equation_0"])],
    },
    NoiseCase {
        what: "noise between the port and a net that can be one node with it, and two sources \
               that leave that net",
        decls: "",
        stmts: "if (r1 > 0.0) I(a, n1) <+ V(a, n1) / r1 + white_noise(1e-18, \"rs\"); \
                else V(a, n1) <+ 0.0; \
                I(n1, c) <+ V(n1, c) / 2.0 + white_noise(2e-18, \"w\"); \
                I(n1, b) <+ V(n1, b) / 4.0 + flicker_noise(1e-17, 1.0, \"f\"); \
                I(b, c) <+ 0.5 * I(<a>);",
        reads: &["a"],
        exact: &["a"],
        settings: &[
            (0.0, 0.0, &["a", "b", "c", "flow(<a>)", "implicit_equation_0"]),
            (2.0, 0.0, &["a", "b", "c", "flow(<a>)", "implicit_equation_0", "n1"]),
        ],
    },
    NoiseCase {
        what: "sources that leave the port and sources that leave the net behind its series \
               resistance",
        decls: "",
        stmts: "if (r1 > 0.0) I(a, n1) <+ V(a, n1) / r1; else V(a, n1) <+ 0.0; \
                I(a, c) <+ V(a, c) / 8.0 + white_noise(1e-18, \"wa\"); \
                I(n1, c) <+ V(n1, c) / 2.0 + white_noise(2e-18, \"wn\"); \
                I(b, c) <+ 0.5 * I(<a>);",
        reads: &["a"],
        exact: &["a"],
        settings: &[
            (0.0, 0.0, &["a", "b", "c", "flow(<a>)", "implicit_equation_0", "implicit_equation_1"]),
            (
                2.0,
                0.0,
                &["a", "b", "c", "flow(<a>)", "implicit_equation_0", "implicit_equation_1", "n1"],
            ),
        ],
    },
    NoiseCase {
        what: "a source between two ports whose flows are in an equation",
        decls: "",
        stmts: "I(a, b) <+ V(a, b) / 2.0 + white_noise(1e-18, \"w\"); \
                I(c) <+ I(<a>) + 0.5 * I(<b>) + V(c) / 4.0;",
        reads: &["a", "b"],
        exact: &["a", "b"],
        settings: &[(
            0.0,
            0.0,
            &[
                "a",
                "b",
                "c",
                "flow(<a>)",
                "flow(<b>)",
                "implicit_equation_0",
                "implicit_equation_1",
            ],
        )],
    },
    NoiseCase {
        what: "the flow into the port as a potential",
        decls: "",
        stmts: "I(a, c) <+ V(a, c) / 2.0 + white_noise(1e-18, \"w\"); V(b, c) <+ 3.0 * I(<a>);",
        reads: &["a"],
        exact: &["a"],
        settings: &[(0.0, 0.0, &["a", "b", "c", "flow(<a>)", "flow(b,c)", "implicit_equation_0"])],
    },
    NoiseCase {
        what: "the derivative of the flow into the port",
        decls: "",
        stmts: "I(a, c) <+ V(a, c) / 2.0 + white_noise(1e-18, \"w\"); \
                I(b, c) <+ ddt(0.5 * I(<a>));",
        reads: &["a"],
        exact: &["a"],
        settings: &[(0.0, 0.0, &["a", "b", "c", "flow(<a>)", "implicit_equation_0"])],
    },
    NoiseCase {
        what: "the flow into the port in a flow at that port",
        decls: "",
        stmts: "I(a, c) <+ V(a, c) / 2.0 + 0.25 * I(<a>) + white_noise(1e-18, \"w\") \
                + flicker_noise(1e-17, 1.5, \"f\");",
        reads: &["a"],
        exact: &["a"],
        settings: &[(0.0, 0.0, &["a", "b", "c", "flow(<a>)", "implicit_equation_0"])],
    },
    NoiseCase {
        what: "a source at a port with a potential of zero that stays a branch",
        decls: "",
        stmts: "V(a, b) <+ 0.0; I(a, c) <+ V(a, c) / 2.0 + white_noise(1e-18, \"w\"); \
                I(b, c) <+ V(b, c) / 4.0 + 0.5 * I(<a>);",
        reads: &["a"],
        exact: &["a"],
        settings: &[(0.0, 0.0, &["a", "b", "c", "flow(<a>)", "flow(a,b)", "implicit_equation_0"])],
    },
    // The flow into the port is in an equation, and the noise is in the rows already: there
    // is no unknown for it.
    NoiseCase {
        what: "the noise of a series resistance between two ports, which stays a branch",
        decls: "",
        stmts: "if (r1 > 0.0) I(a, b) <+ V(a, b) / r1 + white_noise(1e-18, \"rs\"); \
                else V(a, b) <+ 0.0; \
                I(b, c) <+ V(b, c) / 2.0; I(a, c) <+ 0.5 * I(<a>) + V(a, c) / 4.0;",
        reads: &["a"],
        exact: &["a"],
        settings: &[
            (0.0, 0.0, &["a", "b", "c", "flow(<a>)", "flow(a,b)"]),
            (2.0, 0.0, &["a", "b", "c", "flow(<a>)", "flow(a,b)"]),
        ],
    },
    NoiseCase {
        what: "noise between the port and a net that can be one node with it",
        decls: "",
        stmts: "if (r1 > 0.0) I(a, n1) <+ V(a, n1) / r1 + white_noise(1e-18, \"rs\"); \
                else V(a, n1) <+ 0.0; \
                I(n1, c) <+ V(n1, c) / 2.0; I(b, c) <+ 0.5 * I(<a>);",
        reads: &["a"],
        exact: &["a"],
        settings: &[
            (0.0, 0.0, &["a", "b", "c", "flow(<a>)"]),
            (2.0, 0.0, &["a", "b", "c", "flow(<a>)", "n1"]),
        ],
    },
    NoiseCase {
        what: "noise that leaves the port on a branch whose flow is read",
        decls: "",
        stmts: "I(a, c) <+ V(a, c) / 2.0 + white_noise(1e-18, \"w\"); ic = I(a, c); \
                I(b, c) <+ 2.0 * I(<a>);",
        reads: &["a"],
        exact: &["a"],
        settings: &[(0.0, 0.0, &["a", "b", "c", "flow(<a>)", "flow(a,c)"])],
    },
    NoiseCase {
        what: "the noise of a branch with a potential",
        decls: "",
        stmts: "V(a, n1) <+ 2.0 * I(a, n1) + white_noise(1e-18, \"v\"); \
                I(n1, c) <+ V(n1, c) / 2.0; I(b, c) <+ 2.0 * I(<a>);",
        reads: &["a"],
        exact: &["a"],
        settings: &[(0.0, 0.0, &["a", "b", "c", "flow(<a>)", "flow(a,n1)", "n1"])],
    },
    NoiseCase {
        what: "a noise that is read twice",
        decls: "real n;",
        stmts: "n = white_noise(1e-18, \"w\"); I(a, c) <+ V(a, c) / 2.0 + n; \
                I(b, c) <+ n + 2.0 * I(<a>);",
        reads: &["a"],
        exact: &["a"],
        settings: &[(0.0, 0.0, &["a", "b", "c", "flow(<a>)", "implicit_equation_0"])],
    },
    NoiseCase {
        what: "noise at another port",
        decls: "",
        stmts: "I(a, c) <+ V(a, c) / 2.0; I(b, c) <+ 2.0 * I(<a>) + white_noise(1e-18, \"w\");",
        reads: &["a"],
        exact: &["a"],
        settings: &[(0.0, 0.0, &["a", "b", "c", "flow(<a>)"])],
    },
    // The flow into the port is in no equation: nothing but the module reads it, at the
    // operating point, and there is no unknown for the noise.
    NoiseCase {
        what: "the flow into the port in a variable",
        decls: "",
        stmts: "I(a, c) <+ V(a, c) / 2.0 + white_noise(1e-18, \"w\"); ia = I(<a>);",
        reads: &["a"],
        exact: &[],
        settings: &[(0.0, 0.0, &["a", "b", "c", "flow(<a>)"])],
    },
    NoiseCase {
        what: "the flow into the port in the power of the noise (the diode of the standard)",
        decls: "",
        stmts: "I(a, c) <+ 0.01 * (exp(V(a, c) / 0.4) - 1.0) \
                + white_noise(2.0 * 1.602e-19 * abs(I(<a>)), \"shot\") \
                + flicker_noise(1e-12 * pow(abs(I(<a>)), 1.5), 1.0, \"f\");",
        reads: &["a"],
        exact: &[],
        settings: &[(0.0, 0.0, &["a", "b", "c", "flow(<a>)"])],
    },
    NoiseCase {
        what: "the flow into the port in a condition",
        decls: "",
        stmts: "I(a, c) <+ V(a, c) / 2.0 + white_noise(1e-18, \"w\"); \
                if (I(<a>) > 0.0) I(b, c) <+ V(b, c) / 4.0; else I(b, c) <+ V(b, c) / 8.0;",
        reads: &["a"],
        exact: &[],
        settings: &[(0.0, 0.0, &["a", "b", "c", "flow(<a>)"])],
    },
];

/// The statements with a net of its own (`ax`) in the place of each port whose flow is read,
/// and with the flow of the source in front of it (`I(a, ax)`) in the place of the flow into
/// the port
fn behind_sources(stmts: &str, reads: &[&str]) -> String {
    let mut out = String::new();
    let mut rest = stmts;
    while let Some(ch) = rest.chars().next() {
        let word = |c: char| c.is_ascii_alphanumeric() || c == '_';
        if ch == '"' {
            let end = rest[1..].find('"').map_or(rest.len(), |end| end + 2);
            out.push_str(&rest[..end]);
            rest = &rest[end..];
        } else if let Some(port) =
            reads.iter().find(|port| rest.starts_with(&format!("I(<{port}>)")))
        {
            out.push_str(&format!("I({port}, {port}x)"));
            rest = &rest[port.len() + 5..];
        } else if word(ch) {
            let end = rest.find(|c: char| !word(c)).unwrap_or(rest.len());
            out.push_str(&rest[..end]);
            if reads.contains(&&rest[..end]) {
                out.push('x');
            }
            rest = &rest[end..];
        } else {
            out.push(ch);
            rest = &rest[ch.len_utf8()..];
        }
    }
    out
}

/// The twin of a module: a source of 0 V in front of each port whose flow is read. Its
/// potential is a parameter, so that the source is a branch with a flow.
fn twin(case: &NoiseCase) -> String {
    let (decls, stmts) = twin_of(case.decls, case.stmts, case.reads);
    text(&decls, &stmts)
}

/// The declarations and the statements of the twin
fn twin_of(decls: &str, stmts: &str, reads: &[&str]) -> (String, String) {
    let nets: Vec<String> = reads.iter().map(|port| format!("{port}x")).collect();
    let decls = format!("electrical {}; parameter real zero = 0.0; {decls}", nets.join(", "));
    let sources: Vec<String> =
        reads.iter().map(|port| format!("V({port}, {port}x) <+ zero;")).collect();
    (decls, format!("{} {}", sources.join(" "), behind_sources(stmts, reads)))
}

/// What the noise of a module is to the circuit at one frequency
struct NoiseAt {
    /// the density of the noise of the potential of each terminal
    terminals: [f64; 3],
    /// the same for the sources of each name
    by_name: Vec<(String, [f64; 3])>,
    /// for each source: its name, and the unknowns of the instance for one unit of it
    signals: Vec<(String, Vec<Cx>)>,
    /// the largest density of a source
    largest_source: f64,
}

/// The noise of the module in the circuit at its operating point
fn noise_at(
    desc: &'static OsdiDescriptor,
    r1: f64,
    r2: f64,
    mfactor: f64,
    point: &Point,
    w: f64,
) -> Result<std::result::Result<NoiseAt, String>> {
    let model = desc.new_model();
    model.set_real_param(desc.param_id("r1"), r1);
    model.set_real_param(desc.param_id("r2"), r2);
    model.set_real_param(desc.param_id("$mfactor"), mfactor);
    model.process_params()?;
    let mut instance = model.new_instance();
    let mut sim = instance.mock_simulation(&model, desc.num_terminals, 300.0)?;
    for (node, value) in point.nodes.iter().zip(&point.values) {
        sim.set_voltage(node, *value);
    }
    instance.eval(&model, &mut sim, EvalFlags::ANALYSIS_NOISE);
    instance.load_dae(&model, &mut sim);
    let matrix = |sim: &crate::mock_sim::MockSimulation| -> Vec<Vec<Cx>> {
        point
            .nodes
            .iter()
            .enumerate()
            .map(|(i, row)| {
                point
                    .nodes
                    .iter()
                    .enumerate()
                    .map(|(j, col)| {
                        let (g, c) = sim.read_jacobian_entry(row, col).unwrap_or((0.0, 0.0));
                        let outside = TERMINALS
                            .iter()
                            .find(|it| i == j && it.0 == *row)
                            .map_or(0.0, |it| it.2);
                        Cx(g + outside, w * c)
                    })
                    .collect()
            })
            .collect()
    };
    let matrix = matrix(&sim);
    instance.load_noise(&model, &mut sim, w / (2.0 * std::f64::consts::PI));
    let at = |node: u32| match node {
        u32::MAX => 0,
        node => instance.node_mapping()[node as usize].get() as usize,
    };

    let mut noise = NoiseAt {
        terminals: [0.0; 3],
        by_name: Vec::new(),
        signals: Vec::new(),
        largest_source: 0.0,
    };
    for (index, source) in desc.noise().iter().enumerate() {
        let name = unsafe { osdi_str(source.name) }.to_owned();
        let (hi, lo) = (at(source.nodes.node_1), at(source.nodes.node_2));
        // a unit of the source leaves its first unknown and comes to its second
        let rhs: Vec<Cx> = point
            .nodes
            .iter()
            .map(|node| {
                let node = sim.nodes.get_index_of(*node).unwrap();
                Cx((node == lo) as u8 as f64 - (node == hi) as u8 as f64, 0.0)
            })
            .collect();
        let Some(signal) = solve(matrix.clone(), rhs) else {
            return Ok(Err(format!("the matrix has no inverse at w={w}")));
        };
        let density = sim.noise_dense[index];
        noise.largest_source = noise.largest_source.max(density);
        let mut at_terminals = [0.0; 3];
        for (terminal, &(port, ..)) in TERMINALS.iter().enumerate() {
            let position = point.nodes.iter().position(|it| *it == port).unwrap();
            at_terminals[terminal] = density * signal[position].abs() * signal[position].abs();
            noise.terminals[terminal] += at_terminals[terminal];
        }
        match noise.by_name.iter_mut().find(|it| it.0 == name) {
            Some(sum) => {
                for (sum, part) in sum.1.iter_mut().zip(at_terminals) {
                    *sum += part;
                }
            }
            None => noise.by_name.push((name.clone(), at_terminals)),
        }
        noise.signals.push((name, signal));
    }
    Ok(Ok(noise))
}

/// What the comparison of a module with its twin gave
pub(crate) enum Compared {
    /// The equations of the circuit have no solution that the test finds, with the module
    /// and with its twin alike
    NoOperatingPoint,
    Done {
        /// the unknowns of the instance
        unknowns: Vec<&'static str>,
        differences: Vec<String>,
    },
}

/// The module in the circuit against its twin, with these values of r1, r2 and `$mfactor`:
/// the potentials of the terminals at the operating point, the density of the noise at each
/// terminal at three frequencies, in all and for the sources of each name, and for a unit of
/// each source the flow into each port of `exact` against what the conductance in front of
/// that terminal delivers.
pub(crate) fn against_twin(
    module: &'static OsdiDescriptor,
    reference: &'static OsdiDescriptor,
    (r1, r2, mfactor): (f64, f64, f64),
    exact: &[&str],
    at: &str,
) -> Result<Compared> {
    let mut differences = Vec::new();
    // Two densities are the same where they differ by what rounding leaves: of themselves,
    // or of the largest source. The second is for a source that a terminal sees little or
    // nothing of: what it adds there is the difference of numbers that are larger by many
    // orders of magnitude (a matrix with 250 devices in parallel and their capacitances at
    // 1 krad/s beside the conductances of the circuit), and it is zero in one of the two
    // modules where the other has what rounding left.
    let close = |found: f64, expected: f64, largest_source: f64| {
        (found - expected).abs() <= 1e-7 * found.abs().max(expected.abs()) + 1e-18 * largest_source
    };
    let points =
        (operating_point(module, r1, r2, mfactor)?, operating_point(reference, r1, r2, mfactor)?);
    let (point, twin_point) = match points {
        (Ok(point), Ok(twin_point)) => (point, twin_point),
        (Err(_), Err(_)) => return Ok(Compared::NoOperatingPoint),
        (Err(wrong), Ok(_)) => {
            let wrong = format!("{at}: {wrong}, and the twin has an operating point");
            return Ok(Compared::Done { unknowns: Vec::new(), differences: vec![wrong] });
        }
        (Ok(point), Err(wrong)) => {
            let wrong = format!("{at}: the twin: {wrong}, and the module has an operating point");
            return Ok(Compared::Done { unknowns: point.nodes, differences: vec![wrong] });
        }
    };
    let potential = |point: &Point, port: &str| {
        point.values[point.nodes.iter().position(|it| *it == port).unwrap()]
    };
    for &(port, ..) in &TERMINALS {
        let (found, expected) = (potential(&point, port), potential(&twin_point, port));
        if (found - expected).abs() > 1e-9 * (1.0 + expected.abs()) {
            differences
                .push(format!("{at}: {port} is at {found:e}, and at {expected:e} in the twin"));
        }
    }

    for w in [1e-3, 1.0, 1e3] {
        let noises = (
            noise_at(module, r1, r2, mfactor, &point, w)?,
            noise_at(reference, r1, r2, mfactor, &twin_point, w)?,
        );
        let (noise, twin_noise) = match noises {
            (Ok(noise), Ok(twin_noise)) => (noise, twin_noise),
            (Err(wrong), _) => {
                differences.push(format!("{at}: {wrong}"));
                continue;
            }
            (_, Err(wrong)) => {
                differences.push(format!("{at}: the twin: {wrong}"));
                continue;
            }
        };
        if noise.signals.is_empty() {
            differences.push(format!("{at}: the module has no source of noise"));
        }
        let largest = noise.largest_source.max(twin_noise.largest_source);
        for (terminal, &(port, ..)) in TERMINALS.iter().enumerate() {
            let (found, expected) = (noise.terminals[terminal], twin_noise.terminals[terminal]);
            if !close(found, expected, largest) {
                differences.push(format!(
                    "{at}: at w={w} the density of the noise at {port} is {found:e}, and \
                     {expected:e} in the twin"
                ));
            }
            let names = noise.by_name.iter().chain(&twin_noise.by_name).map(|it| &it.0);
            let mut names: Vec<&String> = names.collect();
            names.sort_unstable();
            names.dedup();
            for name in names {
                let part = |noise: &NoiseAt| {
                    noise.by_name.iter().find(|it| it.0 == *name).map_or(0.0, |it| it.1[terminal])
                };
                let (found, expected) = (part(&noise), part(&twin_noise));
                if !close(found, expected, largest) {
                    differences.push(format!(
                        "{at}: at w={w} the density of the noise \"{name}\" at {port} is \
                         {found:e}, and {expected:e} in the twin"
                    ));
                }
            }
        }
        // the flow into a port for a unit of each source
        for (name, signal) in &noise.signals {
            let signal_of =
                |node: &str| point.nodes.iter().position(|it| *it == node).map(|it| signal[it]);
            for &(port, _, g) in &TERMINALS {
                if !exact.contains(&port) {
                    continue;
                }
                let unknown = format!("flow(<{port}>)");
                let (Some(flow), Some(potential)) = (signal_of(&unknown), signal_of(port)) else {
                    differences.push(format!("{at}: {unknown} is no unknown"));
                    continue;
                };
                let delivered = Cx(0.0, 0.0).sub(potential).times(g / mfactor);
                if flow.sub(delivered).abs() > 1e-9 * (1.0 + delivered.abs()) {
                    differences.push(format!(
                        "{at}: for a unit of the source \"{name}\" at w={w}, {unknown} is \
                         {flow:?}, and {delivered:?} flow into {port}"
                    ));
                }
            }
        }
    }
    Ok(Compared::Done { unknowns: point.nodes, differences })
}

/// The noise in the flow into a port, and the noise of a module that has the flow into a
/// port in an equation: see the top of this file.
pub fn noise() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    let mut differences: Vec<String> = Vec::new();
    for compact in [true, false] {
        for (k, case) in NOISE_CASES.iter().enumerate() {
            let tmp_dir = Utf8PathBuf::try_from(std::env::temp_dir())?;
            let descriptor = |kind: &str, text: String| -> Result<&'static OsdiDescriptor> {
                let root_file =
                    tmp_dir.join(format!("openvaf_port_flow_noise_{kind}_{compact}_{k}.va"));
                std::fs::write(&root_file, text)?;
                let libs = compile_and_load_modules(&root_file, compact);
                Ok(libs.iter().find(|desc| unsafe { osdi_str(desc.name) } == "pf").unwrap())
            };
            let module = descriptor("module", text(case.decls, case.stmts))?;
            let reference = descriptor("twin", twin(case))?;
            for &(r1, r2, unknowns) in case.settings {
                for mfactor in [1.0, 3.0] {
                    let at = format!(
                        "compact={compact} r1={r1} r2={r2} $mfactor={mfactor} {}: {}",
                        case.what, case.stmts
                    );
                    let compared =
                        against_twin(module, reference, (r1, r2, mfactor), case.exact, &at)?;
                    let Compared::Done { unknowns: mut found, differences: wrong } = compared
                    else {
                        differences.push(format!("{at}: the circuit has no operating point"));
                        continue;
                    };
                    differences.extend(wrong);
                    found.sort_unstable();
                    let mut expected = unknowns.to_vec();
                    expected.sort_unstable();
                    if found != expected {
                        differences.push(format!(
                            "{at}: the unknowns are {found:?}, expected {expected:?}"
                        ));
                    }
                }
            }
        }
    }
    let by_case: Vec<String> = NOISE_CASES
        .iter()
        .filter_map(|case| {
            let count = differences.iter().filter(|it| it.contains(case.stmts)).count();
            (count != 0).then(|| format!("{count} of \"{}\"", case.what))
        })
        .collect();
    assert!(
        differences.is_empty(),
        "{} differences ({}), the first of them:\n{}",
        differences.len(),
        by_case.join(", "),
        differences[..differences.len().min(12)].join("\n")
    );
    Ok(())
}

/// A module made by chance
struct Generated {
    decls: String,
    stmts: String,
    /// the ports whose flow is read
    reads: Vec<&'static str>,
    /// the ports whose flow is in an equation
    exact: Vec<&'static str>,
    /// whether the module has r1, and whether it has r2
    resistances: (bool, bool),
}

/// A module with noise and with the flow into a port in an equation.
///
/// It has, each by chance: a series resistance between a port and n1 that can be zero; a
/// second one from n1 to n2, to another port or to the reference node, or from a port to n2;
/// three to five branches with a conductance, some with a capacitance; a diode whose noise
/// has the flow into its port as its power; one or two flows that are the flow into a port
/// times a number, the sum of two of them, or the derivative of one; and a variable with the
/// flow into a port. A branch has no noise, white noise or flicker noise. No branch is
/// between the two nets of a series resistance: with that resistance at zero it would be a
/// flow and a potential of one branch.
fn generated(rng: &mut Rng) -> Generated {
    const PORTS: [&str; 3] = ["a", "b", "c"];
    const NETS: [&str; 5] = ["a", "b", "c", "n1", "n2"];
    let mut stmts: Vec<String> = Vec::new();
    let mut sources = 0;
    let mut noise = |rng: &mut Rng| -> String {
        sources += 1;
        match rng.below(4) {
            0 => String::new(),
            1 | 2 => {
                format!(
                    " + white_noise({:e}, \"w{sources}\")",
                    rng.pick(&[1e-22, 1e-18, 2e-18, 5e-18, 1e-14])
                )
            }
            _ => format!(
                " + flicker_noise({:e}, {:?}, \"f{sources}\")",
                rng.pick(&[1e-17, 3e-17]),
                rng.pick(&[1.0, 1.5])
            ),
        }
    };
    // the reference node is the empty name
    let nets = |x: &str, y: &str| if y.is_empty() { x.to_owned() } else { format!("{x}, {y}") };

    let mut ties: Vec<(String, String)> = Vec::new();
    let first = rng.below(3) != 0;
    let first_port = PORTS[rng.below(3)];
    if first {
        let noise = noise(rng);
        stmts.push(format!(
            "if (r1 > 0.0) I({first_port}, n1) <+ V({first_port}, n1) / r1{noise}; \
             else V({first_port}, n1) <+ 0.0;"
        ));
        ties.push((first_port.to_owned(), "n1".to_owned()));
    }
    let second = rng.below(2) == 0;
    if second {
        let noise = noise(rng);
        let (x, y) = match rng.below(4) {
            0 => ("n1", "n2"),
            1 => {
                // another port than the one of the first resistance
                let others: Vec<&str> =
                    PORTS.iter().copied().filter(|port| !first || *port != first_port).collect();
                ("n1", others[rng.below(others.len())])
            }
            2 => ("n1", ""),
            _ => (PORTS[rng.below(3)], "n2"),
        };
        let pair = nets(x, y);
        stmts.push(format!(
            "if (r2 > 0.0) I({pair}) <+ V({pair}) / r2{noise}; else V({pair}) <+ 0.0;"
        ));
        ties.push((x.to_owned(), y.to_owned()));
    }
    let tied =
        |x: &str, y: &str| ties.iter().any(|(tx, ty)| (tx == x && ty == y) || (tx == y && ty == x));
    // two nets, or a net and the reference node, without a series resistance between them
    let pair = |rng: &mut Rng| loop {
        let x = NETS[rng.below(5)];
        let y = if rng.chance(5) { "" } else { NETS[rng.below(5)] };
        if x != y && !tied(x, y) {
            break (x, y);
        }
    };

    // each net of the module has a way to the reference node of its own
    stmts.push(format!("I(g1) <+ V(g1) / 8.0{};", noise(rng)));
    stmts.push(format!("I(g2) <+ V(g2) / 16.0{};", noise(rng)));
    for _ in 0..3 + rng.below(3) {
        let (x, y) = pair(rng);
        let pair = nets(x, y);
        let r = rng.pick(&[0.5, 2.0, 4.0, 8.0, 200.0]);
        let charge = if rng.chance(3) {
            format!(" + ddt({:?} * V({pair}))", rng.pick(&[0.5, 2.0]))
        } else {
            String::new()
        };
        stmts.push(format!("I({pair}) <+ V({pair}) / {r:?}{charge}{};", noise(rng)));
    }

    let mut reads: Vec<&'static str> = Vec::new();
    let mut exact: Vec<&'static str> = Vec::new();
    if rng.chance(5) {
        let port = PORTS[rng.below(3)];
        let to = loop {
            let to = NETS[rng.below(5)];
            if to != port && !tied(port, to) {
                break to;
            }
        };
        stmts.push(format!(
            "I({port}, {to}) <+ 0.01 * (exp(V({port}, {to}) / 0.4) - 1.0) \
             + white_noise(2.0 * 1.602e-19 * abs(I(<{port}>)), \"shot\");"
        ));
        reads.push(port);
    }
    for _ in 0..1 + rng.below(2) {
        let port = PORTS[rng.below(3)];
        exact.push(port);
        let factor = rng.pick(&[0.01, 0.25, 0.5, -0.5, 2.0, 30.0]);
        let value = match rng.below(5) {
            0 => format!("ddt({factor:?} * I(<{port}>))"),
            1 => {
                let other = PORTS[rng.below(3)];
                exact.push(other);
                format!("{factor:?} * I(<{port}>) + {:?} * I(<{other}>)", rng.pick(&[0.25, -0.25]))
            }
            _ => format!("{factor:?} * I(<{port}>)"),
        };
        let (x, y) = pair(rng);
        stmts.push(format!("I({}) <+ {value};", nets(x, y)));
    }
    if rng.chance(2) {
        let port = PORTS[rng.below(3)];
        stmts.push(format!("i{port} = I(<{port}>);"));
        reads.push(port);
    }
    reads.extend(&exact);
    let in_order = |ports: &[&'static str]| -> Vec<&'static str> {
        PORTS.iter().copied().filter(|port| ports.contains(port)).collect()
    };
    Generated {
        decls: "branch (n1) g1; branch (n2) g2;".to_owned(),
        stmts: stmts.join(" "),
        reads: in_order(&reads),
        exact: in_order(&exact),
        resistances: (first, second),
    }
}

/// What a file of generated modules gave: the differences, the count of comparisons, of
/// those in which the module has an unknown for noise, and of circuits without an operating
/// point
struct Outcome {
    differences: Vec<String>,
    compared: usize,
    with_noise_unknown: usize,
    no_operating_point: usize,
}

fn generated_outcome(seed: u64, count: usize, compact: bool) -> Result<Outcome> {
    let mut rng = Rng::new(seed);
    let modules: Vec<Generated> = (0..count).map(|_| generated(&mut rng)).collect();
    let mut file = "`include \"disciplines.vams\"\n".to_owned();
    for (k, generated) in modules.iter().enumerate() {
        file.push_str(&module(&format!("pf{k}"), &generated.decls, &generated.stmts));
        let (decls, stmts) = twin_of(&generated.decls, &generated.stmts, &generated.reads);
        file.push_str(&module(&format!("tw{k}"), &decls, &stmts));
    }
    let root_file = Utf8PathBuf::try_from(std::env::temp_dir())?
        .join(format!("openvaf_port_flow_noise_generated_{seed}_{compact}.va"));
    std::fs::write(&root_file, file)?;
    let libs = compile_and_load_modules(&root_file, compact);
    let descriptor = |name: String| -> &'static OsdiDescriptor {
        libs.iter().find(|desc| unsafe { osdi_str(desc.name) } == name).unwrap()
    };

    let mut outcome = Outcome {
        differences: Vec::new(),
        compared: 0,
        with_noise_unknown: 0,
        no_operating_point: 0,
    };
    for (k, generated) in modules.iter().enumerate() {
        let (module, reference) = (descriptor(format!("pf{k}")), descriptor(format!("tw{k}")));
        let r1s: &[f64] = if generated.resistances.0 { &[0.0, 2.0] } else { &[0.0] };
        let r2s: &[f64] = if generated.resistances.1 { &[0.0, 3.0] } else { &[0.0] };
        for &r1 in r1s {
            for &r2 in r2s {
                for mfactor in [1.0, 3.0, 250.0] {
                    let at = format!(
                        "seed={seed} module {k} compact={compact} r1={r1} r2={r2} \
                         $mfactor={mfactor}: {}",
                        generated.stmts
                    );
                    let setting = (r1, r2, mfactor);
                    match against_twin(module, reference, setting, &generated.exact, &at)? {
                        Compared::NoOperatingPoint => outcome.no_operating_point += 1,
                        Compared::Done { unknowns, differences } => {
                            outcome.compared += 1;
                            if unknowns.iter().any(|it| it.starts_with("implicit_equation_")) {
                                outcome.with_noise_unknown += 1;
                            }
                            outcome.differences.extend(differences);
                        }
                    }
                }
            }
        }
    }
    Ok(outcome)
}

/// 240 generated modules with noise and with the flow into a port in an equation (see
/// [`generated`]), each against its twin, with `-s` and without, with each series resistance
/// at zero and above, for one device and for three in parallel: six seeds of 40 modules
/// each. `NETWORK_SEEDS=n` in the environment takes n seeds.
pub fn noise_generated() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }
    let seeds = std::env::var("NETWORK_SEEDS").ok().and_then(|it| it.parse().ok()).unwrap_or(6);
    let mut differences = Vec::new();
    let (mut compared, mut with_noise_unknown, mut no_operating_point) = (0, 0, 0);
    for seed in 3000..3000 + seeds {
        for compact in [true, false] {
            let outcome = generated_outcome(seed, 40, compact)?;
            differences.extend(outcome.differences);
            compared += outcome.compared;
            with_noise_unknown += outcome.with_noise_unknown;
            no_operating_point += outcome.no_operating_point;
        }
    }
    // `PORT_FLOW_COUNTS=file` writes what was compared, and every difference, to that file
    if let Ok(path) = std::env::var("PORT_FLOW_COUNTS") {
        std::fs::write(
            path,
            format!(
                "compared {compared}, with an unknown for noise {with_noise_unknown}, without \
                 an operating point {no_operating_point}, differences {}\n{}\n",
                differences.len(),
                differences.join("\n")
            ),
        )?;
    }
    assert!(
        differences.is_empty(),
        "{} differences in {compared} comparisons, the first of them:\n{}",
        differences.len(),
        differences[..differences.len().min(8)].join("\n")
    );
    Ok(())
}
