//! The flow of the unnamed branch between two nets, read and contributed in either direction.
//!
//! "There shall be at most one unnamed branch between any two nets or between a net and
//! implicit ground (in addition to any number of named branches)." (Verilog-AMS 2023, 3.12)
//!
//! "I(n1,n2)  Accesses the current flowing in the unnamed branch between n1 and n2"
//! (Table 4-16)
//!
//! So `I(c, a)` is the flow of the branch that `V(a, c) <+ ...` or `I(a, c) <+ ...`
//! contributes to, with the other sign, wherever it stands: in front of the contribution or
//! behind it, in its right-hand side, alone or beside `I(a, c)`.
//!
//! Every module here is 2 ohm from a to c, written in another way, and puts the flow from a
//! to c on b as a potential (1 S from b to the reference node). With a at 1 V and c at 0 V
//! that flow is 0.5 A. The equations are linear: the test solves them with the residuals and
//! the matrix of the module, and compares the flow that leaves a and the potential of b.

use camino::Utf8PathBuf;
use mini_harness::Result;

use crate::compile_and_load_modules;
use crate::ddt::{solve, Cx};
use crate::load::{osdi_str, EvalFlags, OsdiDescriptor};

/// `bd(a, b, c)` with the statements
fn src(stmts: &str) -> String {
    format!(
        r#"`include "disciplines.vams"
module bd(a, b, c);
    inout a, b, c;
    electrical a, b, c;
    electrical q;
    parameter integer sel = 1;
    real x;
    analog begin
        x = 0.0;
        {stmts}
    end
endmodule
"#
    )
}

/// The statements, and what they show
const CASES: [(&str, &str); 16] = [
    // the flow is read in the direction of the contribution
    ("V(a, c) <+ 2.0 * I(a, c); I(b) <+ V(b) - I(a, c);", "a source of potential, its flow"),
    ("I(a, c) <+ V(a, c) / 2.0; I(b) <+ V(b) - I(a, c);", "a source of flow, its flow"),
    ("x = I(a, c); I(a, c) <+ V(a, c) / 2.0; I(b) <+ V(b) - x;", "the flow in front of a source of flow"),
    // against it, behind the contribution
    ("V(a, c) <+ 2.0 * I(a, c); I(b) <+ V(b) + I(c, a);", "the reverse flow behind a source of potential"),
    ("I(a, c) <+ V(a, c) / 2.0; I(b) <+ V(b) + I(c, a);", "the reverse flow behind a source of flow"),
    ("V(a, c) <+ 5.0 * I(a, c) + 3.0 * I(c, a); I(b) <+ V(b) - I(a, c);", "both directions in a right-hand side"),
    ("V(c, a) <+ 2.0 * I(c, a); I(b) <+ V(b) - I(a, c);", "a source that is written from c to a"),
    // 0.25 V from a to q and 1.5 ohm from q to c
    (
        "V(a, q) <+ 0.25; I(q, c) <+ V(q, c) / 1.5; I(b) <+ V(b) + I(q, a);",
        "the reverse flow behind a source without a flow in its value",
    ),
    // against it, in front of the contribution or in its right-hand side
    ("x = I(c, a); V(a, c) <+ 5.0 * I(a, c) + 3.0 * x; I(b) <+ V(b) - I(a, c);", "the reverse flow in front of a source of potential"),
    ("x = I(a, c); V(c, a) <+ 5.0 * I(c, a) + 3.0 * x; I(b) <+ V(b) - x;", "the flow in front of a source from c to a"),
    ("V(a, c) <+ -2.0 * I(c, a); I(b) <+ V(b) + I(c, a);", "only the reverse flow in a right-hand side"),
    ("x = I(c, a); I(a, c) <+ V(a, c) / 2.0; I(b) <+ V(b) + x;", "the reverse flow in front of a source of flow"),
    ("x = I(c, a); I(c, a) <+ V(c, a) / 2.0; I(b) <+ V(b) + x;", "the flow in front of a source of flow from c to a"),
    // one branch that is a source of flow or of potential
    (
        "if (sel) I(a, c) <+ V(a, c) / 2.0; else V(c, a) <+ 2.0 * I(c, a); I(b) <+ V(b) - V(a, c) / 2.0;",
        "a switch with its two sources in opposite directions",
    ),
    (
        "x = I(c, a); if (sel) V(a, c) <+ 2.0 * I(a, c); else I(c, a) <+ V(c, a) / 2.0; I(b) <+ V(b) + x;",
        "the reverse flow in front of a switch",
    ),
    // a potential in the other direction does not matter
    ("x = V(c, a); V(a, c) <+ 2.0 * I(a, c); I(b) <+ V(b) + x / 2.0;", "the reverse potential in front of a source"),
];

/// The flow that leaves a and the potential of b with a at 1 V and c at 0 V, or what is
/// wrong with the equations
fn operating_point(
    desc: &'static OsdiDescriptor,
    sel: i32,
) -> Result<std::result::Result<[f64; 2], String>> {
    let evaluate = |values: &[(&'static str, f64)]| -> Result<_> {
        let model = desc.new_model();
        model.set_int_param(desc.param_id("sel"), sel);
        model.process_params()?;
        let mut instance = model.new_instance();
        let mut sim = instance.mock_simulation(&model, desc.num_terminals, 300.0)?;
        for (node, value) in values {
            sim.set_voltage(node, *value);
        }
        instance.eval(&model, &mut sim, EvalFlags::ANALYSIS_DC | EvalFlags::CALC_OP);
        instance.load_dae(&model, &mut sim);
        Ok(sim)
    };
    // what the simulator solves for: b and the flows of the module
    let free: Vec<&'static str> = evaluate(&[])?
        .nodes
        .iter()
        .copied()
        .filter(|node| !["gnd", "a", "c"].contains(node))
        .collect();
    let mut values: Vec<(&'static str, f64)> = vec![("a", 1.0), ("c", 0.0)];
    values.extend(free.iter().map(|node| (*node, 0.0)));
    for _ in 0..2 {
        let sim = evaluate(&values)?;
        let entry = |row: &str, col: &str| sim.read_jacobian_entry(row, col).map_or(0.0, |e| e.0);
        let matrix: Vec<Vec<Cx>> = free
            .iter()
            .map(|row| free.iter().map(|col| Cx(entry(row, col), 0.0)).collect())
            .collect();
        let rhs: Vec<Cx> = free.iter().map(|node| Cx(-sim.read_residual(node).0, 0.0)).collect();
        let Some(step) = solve(matrix, rhs) else {
            return Ok(Err(format!("the matrix of {free:?} has no inverse")));
        };
        for (value, step) in values[2..].iter_mut().zip(step) {
            value.1 += step.0;
        }
    }
    let sim = evaluate(&values)?;
    let rest = free.iter().map(|node| sim.read_residual(node).0.abs()).fold(0.0, f64::max);
    if rest > 1e-12 {
        return Ok(Err(format!("{rest:e} is left over in the equations of {free:?}")));
    }
    let b = values.iter().find(|(node, _)| *node == "b").unwrap().1;
    Ok(Ok([sim.read_residual("a").0, b]))
}

pub fn unnamed() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    let mut differences: Vec<String> = Vec::new();
    for compact in [true, false] {
        for (k, (stmts, what)) in CASES.iter().enumerate() {
            let root_file = Utf8PathBuf::try_from(std::env::temp_dir())?
                .join(format!("openvaf_branch_direction_{compact}_{k}.va"));
            std::fs::write(&root_file, src(stmts))?;
            let libs = compile_and_load_modules(&root_file, compact);
            let desc: &OsdiDescriptor =
                libs.iter().find(|desc| unsafe { osdi_str(desc.name) } == "bd").unwrap();
            for sel in [1, 0] {
                let at = format!("compact={compact} sel={sel} {what}: {stmts}");
                match operating_point(desc, sel)? {
                    Err(wrong) => differences.push(format!("{at}: {wrong}")),
                    Ok([flow, b]) => {
                        if (flow - 0.5).abs() > 1e-12 || (b - 0.5).abs() > 1e-12 {
                            differences.push(format!(
                                "{at}: {flow} A leave a and b is at {b} V, expected 0.5 and 0.5"
                            ));
                        }
                    }
                }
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
