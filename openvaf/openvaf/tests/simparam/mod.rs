//! `$simparam` with a default: the value of the default, with its derivatives.
//!
//! "If param_name is known, its value is returned. If param_name is not known, and the
//! optional expression is not supplied, then an error is generated. If the optional
//! expression is supplied, its value is returned if param_name is not known and no error is
//! generated." (Verilog-AMS 2023, 9.15)
//!
//! Where the simulator does not have the parameter, `$simparam("name", expr)` is `expr`: a
//! flow of that value depends on the unknowns that `expr` depends on, and the matrix of the
//! simulator has its derivatives. Where the simulator has the parameter, the flow depends on
//! none of them.
//!
//! Every module here is 1/3 S from a to the reference node, and a flow that leaves b. The
//! simulator of the test has the parameter "known" with the value 0.25 and no other, and the
//! string parameters "first" and "kind", the second with the value "abc". The
//! flow and the charge at b are compared with those of the case, and the entries of the
//! matrix with their difference quotients, at five operating points.

use std::ffi::CString;
use std::panic::{catch_unwind, AssertUnwindSafe};

use camino::Utf8PathBuf;
use mini_harness::Result;

use crate::compile_and_load_modules;
use crate::load::{osdi_str, EvalFlags, OsdiDescriptor};

const KNOWN: f64 = 0.25;

/// `sp{index}(a, b)` with the statements
fn src(index: usize, stmts: &str) -> String {
    format!(
        r#"module sp{index}(a, b);
    inout a, b;
    electrical a, b;
    parameter real p = 2.0;
    parameter string name = "nosuch";
    parameter string sname = "kind";
    real x;
    string t;
    analog begin
        I(a) <+ V(a) / 3.0;
        {stmts}
    end
endmodule
"#
    )
}

type Of = fn(f64, f64) -> f64;

/// The statements, the flow that leaves b and the charge at b for the potentials of a and b
fn cases() -> Vec<(&'static str, Of, Of)> {
    let none: Of = |_, _| 0.0;
    vec![
        // the simulator does not have the parameter: the default, which depends on a
        ("I(b) <+ $simparam(\"nosuch\", 2.0 * V(a)) * V(b);", |a, b| 2.0 * a * b, none),
        // it has the parameter: the default is not read
        ("I(b) <+ $simparam(\"known\", 2.0 * V(a)) * V(b);", |_, b| KNOWN * b, none),
        // the value in a variable, and its derivative
        (
            "x = $simparam(\"nosuch\", V(a) * V(a)); I(b) <+ x + ddx(x, V(a)) * V(b);",
            |a, b| a * a + 2.0 * a * b,
            none,
        ),
        (
            "x = $simparam(\"known\", V(a) * V(a)); I(b) <+ x * V(a) + ddx(x, V(a)) * V(b);",
            |a, _| KNOWN * a,
            none,
        ),
        // under a time derivative
        ("I(b) <+ ddt($simparam(\"nosuch\", 1.5 * V(a) * V(b)));", none, |a, b| 1.5 * a * b),
        // the name is a parameter, and the default has a parameter in it
        ("I(b) <+ $simparam(name, p * V(a) * V(a));", |a, _| 2.0 * a * a, none),
        // a default that is a number or a parameter
        ("I(b) <+ $simparam(\"nosuch\", 3.0) * V(a);", |a, _| 3.0 * a, none),
        ("I(b) <+ $simparam(\"nosuch\", p) * V(a);", |a, _| 2.0 * a, none),
        ("I(b) <+ $simparam(\"nosuch\", 3) * V(a);", |a, _| 3.0 * a, none),
        ("I(b) <+ $simparam(\"known\", 0) * V(a);", |a, _| KNOWN * a, none),
        ("I(b) <+ $simparam(\"nosuch\", -2.0 * 1.5) * V(a);", |a, _| -3.0 * a, none),
        ("I(b) <+ $simparam(\"known\", p) * V(a);", |a, _| KNOWN * a, none),
        // under a condition of the operating point
        (
            "if (V(a) > 0.2) x = $simparam(\"nosuch\", V(a)); else x = $simparam(\"known\", V(b)); \
             I(b) <+ x * V(b);",
            |a, b| if a > 0.2 { a * b } else { KNOWN * b },
            none,
        ),
        // a default with a `$simparam` in it
        (
            "I(b) <+ $simparam(\"nosuch\", $simparam(\"known\", V(a)) * V(a) * V(b));",
            |a, b| KNOWN * a * b,
            none,
        ),
        (
            "I(b) <+ $simparam(\"nosuch\", $simparam(\"nosuch2\", V(a) * V(b)) + V(b));",
            |a, b| a * b + b,
            none,
        ),
        (
            "I(b) <+ $simparam(\"known\", $simparam(\"nosuch\", V(a) * V(b))) + V(b);",
            |_, b| KNOWN + b,
            none,
        ),
        // the name is a string variable
        ("t = \"known\"; I(b) <+ $simparam(t) * V(a);", |a, _| KNOWN * a, none),
        ("t = \"nosuch\"; I(b) <+ $simparam(t, V(a)) * V(b);", |a, b| a * b, none),
        (
            "t = \"nosuch\"; if (V(a) > 0.2) t = \"known\"; I(b) <+ $simparam(t, V(a)) * V(b);",
            |a, b| if a > 0.2 { KNOWN * b } else { a * b },
            none,
        ),
        // a string parameter of the simulator: the simulator of the test has "kind" as "abc"
        (
            "t = $simparam$str(\"kind\"); if (t == \"abc\") I(b) <+ V(a); else I(b) <+ 2.0 * V(a);",
            |a, _| a,
            none,
        ),
        (
            "t = $simparam$str(sname); if (t == \"abd\") I(b) <+ V(a); else I(b) <+ 2.0 * V(a);",
            |a, _| 2.0 * a,
            none,
        ),
        (
            "t = \"kind\"; if ($simparam$str(t) == \"abc\") I(b) <+ V(a) * V(b); else I(b) <+ V(a);",
            |a, b| a * b,
            none,
        ),
        // a function of the default
        ("I(b) <+ exp($simparam(\"nosuch\", 0.1 * V(a))) * V(b);", |a, b| (0.1 * a).exp() * b, none),
    ]
}

const POINTS: [(f64, f64); 5] = [(0.7, 0.3), (-0.4, 1.1), (2e-3, 5e-3), (25.0, -6.0), (0.1, 0.0)];

/// What is wrong with the compiled module of a case
fn differences(desc: &'static OsdiDescriptor, flow: Of, charge: Of) -> Result<Vec<String>> {
    let mut wrong = Vec::new();
    let model = desc.new_model();
    model.process_params()?;
    let mut instance = model.new_instance();
    let mut sim = instance.mock_simulation(&model, desc.num_terminals, 300.0)?;
    sim.simparams.push((CString::new("known").unwrap(), KNOWN));
    // more string parameters than real ones, and the one that is read is not the first
    for (name, val) in [("first", "xyz"), ("kind", "abc")] {
        sim.simparams_str.push((CString::new(name).unwrap(), CString::new(val).unwrap()));
    }
    let near = |found: f64, expected: f64, tol: f64| {
        (found - expected).abs() <= tol * expected.abs().max(1e-6)
    };
    for (a, b) in POINTS {
        sim.clear();
        sim.set_voltage("a", a);
        sim.set_voltage("b", b);
        instance.eval(&model, &mut sim, EvalFlags::ANALYSIS_DC | EvalFlags::CALC_OP);
        instance.load_dae(&model, &mut sim);
        let found = sim.read_residual("b");
        for (what, found, expected) in
            [("flow", found.0, flow(a, b)), ("charge", found.1, charge(a, b))]
        {
            if !near(found, expected, 1e-12) {
                wrong.push(format!(
                    "a={a:e}, b={b:e}: the {what} at b is {found:e}, expected {expected:e}"
                ));
            }
        }
        for (col, name) in ["a", "b"].iter().enumerate() {
            let h = 1e-6 * [a, b][col].abs().max(1e-3);
            let slope = |of: Of| {
                let (mut up, mut down) = ([a, b], [a, b]);
                up[col] += h;
                down[col] -= h;
                (of(up[0], up[1]) - of(down[0], down[1])) / (2.0 * h)
            };
            let found = sim.read_jacobian_entry("b", name).unwrap_or((0.0, 0.0));
            for (what, found, expected) in
                [("flow", found.0, slope(flow)), ("charge", found.1, slope(charge))]
            {
                if !near(found, expected, 1e-6) {
                    wrong.push(format!(
                        "a={a:e}, b={b:e}: the derivative of the {what} at b by V({name}) is {found:e}, \
                         expected {expected:e}"
                    ));
                }
            }
        }
    }
    Ok(wrong)
}

/// `$simparam` with a default (see the head of the file), with `-s` and without
pub fn default() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }
    let cases = cases();
    let tmp_dir = Utf8PathBuf::try_from(std::env::temp_dir())?;
    let mut wrong = Vec::new();
    for compact in [true, false] {
        // all modules as one file; where the compiler does not take that, each one alone
        let compile = |indices: &[usize], file: &str| {
            let mut text = "`include \"disciplines.vams\"\n".to_owned();
            for &index in indices {
                text.push_str(&src(index, cases[index].0));
            }
            let root_file = tmp_dir.join(format!("openvaf_simparam_{compact}_{file}.va"));
            std::fs::write(&root_file, text).unwrap();
            catch_unwind(AssertUnwindSafe(|| compile_and_load_modules(&root_file, compact))).ok()
        };
        let all: Vec<usize> = (0..cases.len()).collect();
        let libs = compile(&all, "all");
        for (index, (stmts, flow, charge)) in cases.iter().enumerate() {
            let name = format!("sp{index}");
            let Some(libs) = libs.or_else(|| compile(&[index], &name)) else {
                wrong.push(format!(
                    "compact={compact}, {stmts}\n  the compiler does not take the module"
                ));
                continue;
            };
            let desc = libs
                .iter()
                .find(|desc| unsafe { osdi_str(desc.name) } == name)
                .unwrap_or_else(|| panic!("module {name} was compiled"));
            let found = differences(desc, *flow, *charge)?;
            if !found.is_empty() {
                wrong.push(format!(
                    "compact={compact}, {stmts}\n  {} differences, the first:\n  {}",
                    found.len(),
                    found[..found.len().min(3)].join("\n  ")
                ));
            }
        }
    }
    assert!(
        wrong.is_empty(),
        "{} of {} modules differ:\n{}",
        wrong.len(),
        2 * cases.len(),
        wrong.join("\n")
    );
    Ok(())
}
