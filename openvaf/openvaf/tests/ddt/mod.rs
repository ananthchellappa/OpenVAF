//! A value of `ddt` that stands more than once in what a branch gets.
//!
//! "The ddt operator computes the time derivative of its argument" (Verilog-AMS 2023,
//! 4.5.4), and its value is a value like any other: `t + t + t` is three times `t`. A
//! `ddt` whose value reaches a contribution through sums, differences and factors that do
//! not depend on the solution is not solved for: its argument is the charge of the branch,
//! with the same sums and factors. That charge is built by walking the uses of the value,
//! each use after the values it is made of. Where one use of the value is made of another
//! use of it (`t + t + t` is `(t + t) + t`), the walk took the sum before its part, and
//! the charge of the part was lost: one `t` instead of three.
//!
//! [`of_an_operator`]: a `ddt` whose argument is the value of another `ddt` or of a noise
//! source.
//!
//! [`of_any_size`]: the same in a module of any number of instructions.

use std::panic::{catch_unwind, AssertUnwindSafe};

use camino::Utf8PathBuf;
use mini_harness::Result;

use crate::compile_and_load_modules;
use crate::load::{osdi_str, EvalFlags, OsdiDescriptor};

/// (module, how its current is written, the capacitance in nF, the conductance in mS)
const CASES: [(&str, &str, f64, f64); 9] = [
    ("ddt_factor", "I(a, b) <+ 3*t;", 3.0, 0.0),
    ("ddt_sum", "I(a, b) <+ t + t + t;", 3.0, 0.0),
    ("ddt_calls", "I(a, b) <+ ddt(1n*V(a, b)) + ddt(1n*V(a, b)) + ddt(1n*V(a, b));", 3.0, 0.0),
    ("ddt_scaled", "I(a, b) <+ t + 2*t;", 3.0, 0.0),
    ("ddt_scaled_first", "I(a, b) <+ 2*t + t;", 3.0, 0.0),
    ("ddt_difference", "I(a, b) <+ t - 0.5*t;", 0.5, 0.0),
    ("ddt_negated", "I(a, b) <+ -t - t;", -2.0, 0.0),
    ("ddt_divided", "I(a, b) <+ t/2 + t + V(a, b)*1m;", 1.5, 1.0),
    ("ddt_statements", "I(a, b) <+ V(a, b)*2m; I(a, b) <+ t; I(a, b) <+ t;", 2.0, 2.0),
];

pub fn value_used_twice() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    let mut src = String::from("`include \"disciplines.vams\"\n");
    for (name, current, ..) in CASES {
        src.push_str(&format!(
            "module {name}(a, b);\n    inout a, b;\n    electrical a, b;\n    real t;\n    \
             analog begin\n        t = ddt(1n*V(a, b));\n        {current}\n    end\nendmodule\n"
        ));
    }
    let tmp_dir = Utf8PathBuf::try_from(std::env::temp_dir())?;
    for compact in [false, true] {
        let root_file = tmp_dir.join(format!("openvaf_ddt_twice_compact_{compact}_test.va"));
        std::fs::write(&root_file, &src)?;
        let libs = compile_and_load_modules(&root_file, compact);
        assert_eq!(libs.len(), CASES.len());
        for (name, current, cap, cond) in CASES {
            let desc: &'static OsdiDescriptor = libs
                .iter()
                .find(|desc| unsafe { osdi_str(desc.name) } == name)
                .unwrap_or_else(|| panic!("module {name} was compiled"));
            // the charge is the argument of the ddt: no unknown is solved for it
            assert_eq!(desc.num_nodes, 2, "compact={compact} {name}");
            for v in [0.5, -0.25, 3.0] {
                let model = desc.new_model();
                model.process_params()?;
                let mut instance = model.new_instance();
                let mut sim = instance.mock_simulation(&model, desc.num_terminals, 300.0)?;
                sim.set_voltage("a", v);
                sim.set_voltage("b", 0.0);
                instance.eval(&model, &mut sim, EvalFlags::ANALYSIS_TRAN);
                instance.load_dae(&model, &mut sim);
                let (i, q) = sim.read_residual("a");
                let (g, c) = sim.read_jacobian("a", "a");
                let at = format!("compact={compact} {name} ({current}) v={v}");
                let close = |val: f64, expected: f64| {
                    (val - expected).abs() <= 1e-12 * expected.abs().max(1e-30)
                };
                assert!(close(q, cap * 1e-9 * v), "{at}: charge {q:e} for {:e}", cap * 1e-9 * v);
                assert!(close(c, cap * 1e-9), "{at}: capacitance {c:e} for {:e}", cap * 1e-9);
                assert!(close(i, cond * 1e-3 * v), "{at}: current {i:e}");
                assert!(close(g, cond * 1e-3), "{at}: conductance {g:e}");
            }
        }
    }
    Ok(())
}

/// A complex number: an entry of the matrix of a module at a frequency
#[derive(Clone, Copy, Debug)]
pub(crate) struct Cx(pub(crate) f64, pub(crate) f64);

impl Cx {
    pub(crate) const ZERO: Cx = Cx(0.0, 0.0);
    pub(crate) const ONE: Cx = Cx(1.0, 0.0);

    pub(crate) fn add(self, other: Cx) -> Cx {
        Cx(self.0 + other.0, self.1 + other.1)
    }

    pub(crate) fn sub(self, other: Cx) -> Cx {
        Cx(self.0 - other.0, self.1 - other.1)
    }

    pub(crate) fn mul(self, other: Cx) -> Cx {
        Cx(self.0 * other.0 - self.1 * other.1, self.0 * other.1 + self.1 * other.0)
    }

    pub(crate) fn div(self, other: Cx) -> Cx {
        let d = other.0 * other.0 + other.1 * other.1;
        Cx((self.0 * other.0 + self.1 * other.1) / d, (self.1 * other.0 - self.0 * other.1) / d)
    }

    pub(crate) fn times(self, factor: f64) -> Cx {
        Cx(self.0 * factor, self.1 * factor)
    }

    pub(crate) fn abs(self) -> f64 {
        self.0.hypot(self.1)
    }
}

/// Whether the matrix of an operating point has an inverse that is more than what rounding
/// leaves. The nets of a group that nothing ties to the others have rows that add up to
/// zero, and what the elimination leaves of them is not exactly zero: a remainder of the
/// rounding, which `solve` would divide by.
///
/// Beside every entry the elimination keeps the size of the terms that were added up to
/// make it. An entry counts where it is more than 1e-9 of that size; the largest entry
/// that counts is the next pivot, and the matrix has no inverse where none is left. An
/// entry that is small beside the others of the matrix counts as well, where it is not
/// what a difference left: 4e-7 S beside 600 S is a conductance.
pub(crate) fn regular(matrix: &[Vec<Cx>]) -> bool {
    let n = matrix.len();
    let mut rows: Vec<Vec<Cx>> = matrix.to_vec();
    let mut sizes: Vec<Vec<f64>> =
        rows.iter().map(|row| row.iter().map(|entry| entry.abs()).collect()).collect();
    for step in 0..n {
        let mut at = None;
        for row in step..n {
            for col in step..n {
                let entry = rows[row][col].abs();
                if entry > 1e-9 * sizes[row][col]
                    && at.map_or(true, |(i, j): (usize, usize)| entry > rows[i][j].abs())
                {
                    at = Some((row, col));
                }
            }
        }
        let Some(at) = at else { return false };
        rows.swap(step, at.0);
        sizes.swap(step, at.0);
        for (row, sizes) in rows.iter_mut().zip(&mut sizes) {
            row.swap(step, at.1);
            sizes.swap(step, at.1);
        }
        for row in step + 1..n {
            let factor = rows[row][step].div(rows[step][step]);
            for col in step..n {
                let part = factor.mul(rows[step][col]);
                rows[row][col] = rows[row][col].sub(part);
                sizes[row][col] += factor.abs() * sizes[step][col];
            }
        }
    }
    true
}

/// The solution of `matrix * x = rhs`, by elimination with the largest entry of each column;
/// `None` for a matrix without an inverse
pub(crate) fn solve(mut matrix: Vec<Vec<Cx>>, mut rhs: Vec<Cx>) -> Option<Vec<Cx>> {
    let n = rhs.len();
    for col in 0..n {
        let pivot =
            (col..n).max_by(|&i, &j| matrix[i][col].abs().total_cmp(&matrix[j][col].abs()))?;
        if matrix[pivot][col].abs() == 0.0 {
            return None;
        }
        matrix.swap(col, pivot);
        rhs.swap(col, pivot);
        for row in col + 1..n {
            let factor = matrix[row][col].div(matrix[col][col]);
            for k in col..n {
                let part = factor.mul(matrix[col][k]);
                matrix[row][k] = matrix[row][k].sub(part);
            }
            let part = factor.mul(rhs[col]);
            rhs[row] = rhs[row].sub(part);
        }
    }
    let mut x = vec![Cx::ZERO; n];
    for row in (0..n).rev() {
        let mut rest = rhs[row];
        for k in row + 1..n {
            rest = rest.sub(matrix[row][k].mul(x[k]));
        }
        x[row] = rest.div(matrix[row][row]);
    }
    Some(x)
}

/// A module: its name, its statements, the flow into a for 1 V from a to b at `s`, and the
/// density of the noise of that flow at the angular frequency `w`
type Operator = (&'static str, &'static str, fn(Cx) -> Cx, fn(f64) -> f64);

/// A `ddt` whose argument is the value of another `ddt`, or of a noise source.
///
/// A `ddt` whose value is all that a branch gets needs no unknown: its argument is the
/// charge of the branch. A `ddt` whose value is the argument of another one is an unknown
/// of its own, and so is a noise source there. Where the argument of the outer `ddt` was
/// nothing but the value of the inner operator (`ddt(ddt(V(a, b)))`, `x = ddt(...);` with
/// `ddt(x)`, `ddt(white_noise(...))`), the charge of the branch was written down as that
/// value before the inner operator got its unknown, and was not the unknown afterwards: it
/// was a value that nothing computes. The compiler stopped ("attempted to read undefined
/// value", in a build with assertions "assertion failed: init.func.validate()"). With a
/// factor between the two (`ddt(1n * ddt(V(a, b)))`) the module was right.
///
/// And a noise source with an unknown of its own (a factor that depends on the solution,
/// more than one branch that reads it, a `ddt` or an `idt` around it) had no noise: the
/// unknown and its row were in the module, and no noise source for it.
///
/// What is compared is what the module is to the circuit: with b at the reference node and
/// 1 V at a, the flow into a at three frequencies, from the matrix of the module with its
/// other unknowns eliminated, and the density of the noise of that flow, from the noise
/// sources and the same matrix. The flows and charges of the rows are compared with the
/// matrix as well: the modules are linear.
pub fn of_an_operator() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    let none: fn(f64) -> f64 = |_| 0.0;
    let cases: [Operator; 43] = [
        // the derivative of a derivative
        ("twice", "I(a, b) <+ ddt(ddt(V(a, b)));", |s| s.mul(s), none),
        (
            "twice_factor_inside",
            "I(a, b) <+ ddt(ddt(1n * V(a, b)));",
            |s| s.mul(s).times(1e-9),
            none,
        ),
        ("twice_parameter", "I(a, b) <+ ddt(ddt(c * V(a, b)));", |s| s.mul(s).times(1e-9), none),
        (
            "twice_and_conductance",
            "I(a, b) <+ 2.0 * V(a, b) + ddt(ddt(1n * V(a, b)));",
            |s| s.mul(s).times(1e-9).add(Cx(2.0, 0.0)),
            none,
        ),
        ("variable", "x = ddt(1n * V(a, b)); I(a, b) <+ ddt(x);", |s| s.mul(s).times(1e-9), none),
        (
            "variable_and_itself",
            "x = ddt(V(a, b)); I(a, b) <+ ddt(x) + x;",
            |s| s.mul(s).add(s),
            none,
        ),
        (
            "twice_and_once",
            "I(a, b) <+ ddt(ddt(V(a, b))) + ddt(V(a, b));",
            |s| s.mul(s).add(s),
            none,
        ),
        (
            "three_times",
            "I(a, b) <+ ddt(ddt(ddt(1n * V(a, b))));",
            |s| s.mul(s).mul(s).times(1e-9),
            none,
        ),
        (
            "two_branches",
            "x = ddt(V(a, b)); I(a, b) <+ ddt(x); I(a, q) <+ ddt(x); I(q, b) <+ V(q, b);",
            |s| s.mul(s).times(2.0),
            none,
        ),
        ("potential", "V(a, b) <+ ddt(ddt(I(a, b)));", |s| Cx::ONE.div(s.mul(s)), none),
        // the same with something between the two, which was right
        ("factor_outside", "I(a, b) <+ 1n * ddt(ddt(V(a, b)));", |s| s.mul(s).times(1e-9), none),
        ("factor_between", "I(a, b) <+ ddt(1n * ddt(V(a, b)));", |s| s.mul(s).times(1e-9), none),
        ("negated", "I(a, b) <+ -ddt(ddt(V(a, b)));", |s| s.mul(s).times(-1.0), none),
        (
            "in_a_variable",
            "x = ddt(ddt(V(a, b))); I(a, b) <+ 2.0 * x;",
            |s| s.mul(s).times(2.0),
            none,
        ),
        // the derivative of a noise source
        ("white", "I(a, b) <+ ddt(white_noise(1e-20, \"n\"));", |_| Cx::ZERO, |w| 1e-20 * w * w),
        (
            "white_beside_white",
            "I(a, b) <+ white_noise(1e-20, \"n\") + ddt(white_noise(1e-22, \"m\"));",
            |_| Cx::ZERO,
            |w| 1e-20 + 1e-22 * w * w,
        ),
        (
            "flicker",
            "I(a, b) <+ ddt(flicker_noise(1e-20, 1, \"f\"));",
            |_| Cx::ZERO,
            |w| 1e-20 / (w / (2.0 * std::f64::consts::PI)) * w * w,
        ),
        (
            "white_twice",
            "I(a, b) <+ ddt(ddt(white_noise(1e-20, \"n\")));",
            |_| Cx::ZERO,
            |w| 1e-20 * w * w * w * w,
        ),
        (
            "white_and_its_derivative",
            "x = white_noise(1e-20, \"n\"); I(a, b) <+ ddt(x) + x;",
            |_| Cx::ZERO,
            |w| 1e-20 * (1.0 + w * w),
        ),
        (
            "white_beside_a_charge",
            "I(a, b) <+ ddt(1n * V(a, b)) + ddt(white_noise(1e-22, \"m\"));",
            |s| s.times(1e-9),
            |w| 1e-22 * w * w,
        ),
        (
            "white_derivative_times_potential",
            "x = ddt(white_noise(1e-20, \"n\")); I(a, b) <+ x * V(a, b);",
            |_| Cx::ZERO,
            |w| 1e-20 * w * w * 0.375 * 0.375,
        ),
        // a noise source with an unknown of its own, without a derivative: one value in
        // two branches, and a factor that depends on the solution (a at 0.5 V, b at 0.125 V)
        (
            "white_in_two_branches",
            "x = white_noise(1e-20, \"n\"); I(a, b) <+ x; I(a, q) <+ x; I(q, b) <+ V(q, b);",
            |_| Cx::ZERO,
            |_| 4e-20,
        ),
        (
            "white_in_a_potential_and_a_flow",
            "x = white_noise(1e-20, \"n\"); V(a, q) <+ x; I(q, b) <+ V(q, b) + 3.0 * x;",
            |_| Cx::ONE,
            |_| 4e-20,
        ),
        (
            "white_times_potential",
            "I(a, b) <+ V(a, b) * white_noise(1e-20, \"n\");",
            |_| Cx::ZERO,
            |_| 1e-20 * 0.375 * 0.375,
        ),
        // in the argument of idt
        (
            "white_integrated",
            "I(a, b) <+ idt(white_noise(1e-20, \"n\"), 0.0);",
            |_| Cx::ZERO,
            |w| 1e-20 / (w * w),
        ),
        (
            "white_integrated_beside_a_potential",
            "I(a, b) <+ idt(V(a, b) + white_noise(1e-20, \"n\"), 0.0);",
            |s| Cx::ONE.div(s),
            |w| 1e-20 / (w * w),
        ),
        // under a condition that is met and one that is not: of a parameter, and of the
        // solution (0.375 V from a to b)
        (
            "white_under_a_parameter",
            "if (c > 0.0) I(a, b) <+ V(a, b) * white_noise(1e-20, \"n\");",
            |_| Cx::ZERO,
            |_| 1e-20 * 0.375 * 0.375,
        ),
        (
            "white_not_under_a_parameter",
            "if (c < 0.0) I(a, b) <+ V(a, b) * white_noise(1e-20, \"n\"); I(a, b) <+ 2.0 * V(a, b);",
            |_| Cx(2.0, 0.0),
            none,
        ),
        (
            "white_under_the_solution",
            "if (V(a, b) > 0.25) I(a, b) <+ V(a, b) * white_noise(1e-20, \"n\");",
            |_| Cx::ZERO,
            |_| 1e-20 * 0.375 * 0.375,
        ),
        (
            "white_not_under_the_solution",
            "if (V(a, b) > 0.5) I(a, b) <+ V(a, b) * white_noise(1e-20, \"n\"); I(a, b) <+ 2.0 * V(a, b);",
            |_| Cx(2.0, 0.0),
            none,
        ),
        // with a factor between the two, which compiled and had no noise
        (
            "white_factor",
            "I(a, b) <+ ddt(1n * white_noise(1e-22, \"m\"));",
            |_| Cx::ZERO,
            |w| 1e-22 * 1e-18 * w * w,
        ),
        // an operator in the argument of idt, and in its initial condition
        (
            "integral_twice",
            "I(a, b) <+ idt(idt(V(a, b), 0.0), 0.0);",
            |s| Cx::ONE.div(s.mul(s)),
            none,
        ),
        (
            "integral_twice_factor",
            "I(a, b) <+ idt(2.0 * idt(V(a, b), 0.0), 0.0);",
            |s| Cx(2.0, 0.0).div(s.mul(s)),
            none,
        ),
        (
            "integral_and_itself",
            "I(a, b) <+ idt(V(a, b) + idt(V(a, b), 0.0), 0.0);",
            |s| Cx::ONE.div(s).add(Cx::ONE.div(s.mul(s))),
            none,
        ),
        (
            "integral_twice_variable",
            "x = idt(V(a, b), 0.0); I(a, b) <+ idt(x, 0.0);",
            |s| Cx::ONE.div(s.mul(s)),
            none,
        ),
        (
            "integral_of_derivative",
            "I(a, b) <+ idt(ddt(1n * V(a, b)), 0.0);",
            |_| Cx(1e-9, 0.0),
            none,
        ),
        (
            "integral_twice_of_noise",
            "I(a, b) <+ idt(idt(white_noise(1e-20, \"n\"), 0.0), 0.0);",
            |_| Cx::ZERO,
            |w| 1e-20 / (w * w * w * w),
        ),
        (
            "integral_twice_not_under_a_parameter",
            "if (c < 0.0) I(a, b) <+ idt(idt(V(a, b), 0.0), 0.0); I(a, b) <+ 2.0 * V(a, b);",
            |_| Cx(2.0, 0.0),
            none,
        ),
        (
            "integral_in_the_initial_condition",
            "I(a, b) <+ idt(V(a, b), idt(V(a, b), 0.0));",
            |s| Cx::ONE.div(s),
            none,
        ),
        // a derivative that nothing reads, behind an operation that is left over
        (
            "difference_with_itself",
            "x = 3.0 * ddt(V(a, b)); I(a, b) <+ 2.0 * V(a, b) + sin(x - x);",
            |_| Cx(2.0, 0.0),
            none,
        ),
        (
            "times_zero",
            "x = 3.0 * ddt(1n * V(a, b)); I(a, b) <+ 2.0 * V(a, b); I(a, b) <+ 0.0 * x;",
            |_| Cx(2.0, 0.0),
            none,
        ),
        (
            "difference_with_itself_of_noise",
            "x = 3.0 * ddt(white_noise(1e-20)); I(a, b) <+ 2.0 * V(a, b) + (x - x);",
            |_| Cx(2.0, 0.0),
            none,
        ),
        (
            "difference_with_itself_and_read",
            "x = 3.0 * ddt(1n * V(a, b)); I(a, b) <+ 2.0 * V(a, b) + (x - x) + x;",
            |s| s.times(3e-9).add(Cx(2.0, 0.0)),
            none,
        ),
    ];

    let tmp_dir = Utf8PathBuf::try_from(std::env::temp_dir())?;
    let mut wrong = Vec::new();
    for compact in [true, false] {
        for (name, body, admittance, noise) in &cases {
            let what = format!("compact={compact}, {name} ({body})");
            let inner = if body.contains("(a, q)") { ", q" } else { "" };
            let source = format!(
                "`include \"disciplines.vams\"\nmodule top(a, b);\n    inout a, b;\n    electrical \
                 a, b{inner};\n    parameter real c = 1e-9;\n    real x;\n    analog begin\n        \
                 {body}\n    end\nendmodule\n"
            );
            let root_file = tmp_dir.join(format!("openvaf_ddt_operator_{compact}_{name}.va"));
            std::fs::write(&root_file, source)?;
            let libs = match catch_unwind(AssertUnwindSafe(|| {
                compile_and_load_modules(&root_file, compact)
            })) {
                Ok(libs) => libs,
                Err(_) => {
                    wrong.push(format!("{what}: the compiler stopped"));
                    continue;
                }
            };
            let desc = libs
                .iter()
                .find(|desc| unsafe { osdi_str(desc.name) } == "top")
                .expect("module top was compiled");

            // m devices in parallel: m times the flow, and m times the density of its noise
            for mfactor in [1.0, 4.0] {
                let what = format!("{what}, $mfactor={mfactor}");
                let model = desc.new_model();
                model.set_real_param(desc.param_id("$mfactor"), mfactor);
                model.process_params()?;
                let mut instance = model.new_instance();
                let mut sim = instance.mock_simulation(&model, desc.num_terminals, 300.0)?;
                let nodes: Vec<&str> =
                    sim.nodes.iter().copied().filter(|node| *node != "gnd").collect();
                assert_eq!(nodes[..2], ["a", "b"], "{what}: the terminals");
                // the nodes of the noise sources, as the simulation has them (0 is the
                // reference node)
                let sources: Vec<(usize, usize)> = desc
                    .noise()
                    .iter()
                    .map(|source| {
                        let at = |node: u32| {
                            if node == u32::MAX {
                                0
                            } else {
                                instance.node_mapping()[node as usize].get() as usize
                            }
                        };
                        (at(source.nodes.node_1), at(source.nodes.node_2))
                    })
                    .collect();
                // The unknown of a noise source is at zero in every large signal analysis, and
                // so is the unknown of a `ddt` of it: what depends on them is in the matrix
                // only, and they are at zero here. The other unknowns have values of their
                // own.
                let at_zero = |node: &str| {
                    let index = sim.nodes.get_index_of(node).unwrap();
                    index > 2
                        && (sources.iter().any(|&(hi, lo)| hi == index || lo == index)
                            || (body.contains("_noise(") && node.starts_with("implicit_equation")))
                };
                let values: Vec<f64> = nodes
                    .iter()
                    .enumerate()
                    .map(|(i, node)| if at_zero(node) { 0.0 } else { 0.5 - 0.375 * i as f64 })
                    .collect();
                for (node, value) in nodes.iter().zip(&values) {
                    sim.set_voltage(node, *value);
                }
                // The analysis of the operating point integrates nothing: `idt` has the value
                // of its initial condition there. Every unknown has an equation in that
                // analysis too: with a conductance from a and from b to the reference node,
                // the matrix has an inverse.
                let flags =
                    EvalFlags::ANALYSIS_DC | EvalFlags::ANALYSIS_IC | EvalFlags::ANALYSIS_STATIC;
                instance.eval(&model, &mut sim, flags);
                instance.load_dae(&model, &mut sim);
                let static_matrix: Vec<Vec<Cx>> = nodes
                    .iter()
                    .enumerate()
                    .map(|(i, row)| {
                        nodes
                            .iter()
                            .enumerate()
                            .map(|(j, col)| {
                                let g = sim.read_jacobian_entry(row, col).map_or(0.0, |it| it.0);
                                Cx(if i == j && i < 2 { g + [0.37, 0.43][i] } else { g }, 0.0)
                            })
                            .collect()
                    })
                    .collect();
                if !regular(&static_matrix) {
                    let empty: Vec<&str> = nodes
                        .iter()
                        .zip(&static_matrix)
                        .filter(|(_, row)| row.iter().all(|entry| entry.abs() == 0.0))
                        .map(|(node, _)| *node)
                        .collect();
                    wrong.push(format!(
                        "{what}: at the operating point the matrix has no inverse; the unknowns: \
                         {nodes:?}, those with nothing in their rows: {empty:?}"
                    ));
                }
                sim.clear();
                instance.eval(&model, &mut sim, EvalFlags::ANALYSIS_TRAN);
                instance.load_dae(&model, &mut sim);
                let index = |node: &str| nodes.iter().position(|it| *it == node).unwrap();
                let entries: Vec<Vec<(f64, f64)>> = nodes
                    .iter()
                    .map(|row| {
                        nodes
                            .iter()
                            .map(|col| sim.read_jacobian_entry(row, col).unwrap_or((0.0, 0.0)))
                            .collect()
                    })
                    .collect();
                let entry = |row: &str, col: &str| entries[index(row)][index(col)];

                // the flows and the charges are those of the matrix
                for row in &nodes {
                    let (mut i_exp, mut q_exp, mut i_scale, mut q_scale) =
                        (0.0, 0.0, 0.0f64, 0.0f64);
                    for (col, value) in nodes.iter().zip(&values) {
                        let (g, c) = entry(row, col);
                        i_exp += g * value;
                        q_exp += c * value;
                        i_scale = i_scale.max((g * value).abs());
                        q_scale = q_scale.max((c * value).abs());
                    }
                    let (i, q) = sim.read_residual(row);
                    if (i - i_exp).abs() > 1e-12 * i_scale || (q - q_exp).abs() > 1e-12 * q_scale {
                        wrong.push(format!(
                            "{what}: the row {row} has the flow {i:e} and the charge {q:e}, its \
                             entries of the matrix give {i_exp:e} and {q_exp:e}"
                        ));
                    }
                }

                // b is the reference node; the unknowns beside a are eliminated
                let rest = &nodes[2..];
                for w in [3e3, 7e6, 2e9] {
                    let s = Cx(0.0, w);
                    let at = |row: &str, col: &str| {
                        let (g, c) = entry(row, col);
                        Cx(g, 0.0).add(s.times(c))
                    };
                    let matrix: Vec<Vec<Cx>> = rest
                        .iter()
                        .map(|row| rest.iter().map(|col| at(row, col)).collect())
                        .collect();
                    // the flow into a for the flows `into` that are put into the rows of the
                    // other unknowns and `direct` into a itself, with `v` volts at a
                    let flow = |v: f64, into: Vec<Cx>, direct: Cx| -> Option<Cx> {
                        let rhs = rest
                            .iter()
                            .zip(&into)
                            .map(|(row, put)| put.sub(at(row, "a").times(v)))
                            .collect();
                        let x = solve(matrix.clone(), rhs)?;
                        let mut sum = at("a", "a").times(v).sub(direct);
                        for (col, x) in rest.iter().zip(&x) {
                            sum = sum.add(at("a", col).mul(*x));
                        }
                        Some(sum)
                    };

                    let expected = admittance(s).times(mfactor);
                    match flow(1.0, vec![Cx::ZERO; rest.len()], Cx::ZERO) {
                        Some(y) if y.sub(expected).abs() <= 1e-9 * expected.abs() => (),
                        Some(y) => wrong.push(format!(
                            "{what}: the flow into a for 1 V at w={w:e} is {:e} {:+e}j, expected \
                             {:e} {:+e}j",
                            y.0, y.1, expected.0, expected.1
                        )),
                        None => wrong.push(format!(
                            "{what}: the matrix of the unknowns beside a and b has no inverse at w={w:e}"
                        )),
                    }

                    // the noise of the flow into a with a and b at the reference node: each
                    // source puts its flow into the row of its first node and takes it from
                    // the row of its second one
                    instance.load_noise(&model, &mut sim, w / (2.0 * std::f64::consts::PI));
                    let mut density = 0.0;
                    let mut solved = true;
                    for (index, &(hi, lo)) in sources.iter().enumerate() {
                        let put = |node: &str| {
                            let at = sim.nodes.get_index_of(node).unwrap();
                            Cx((at == hi) as u8 as f64 - (at == lo) as u8 as f64, 0.0)
                        };
                        let into = rest.iter().map(|row| put(row)).collect();
                        match flow(0.0, into, put("a")) {
                            Some(part) => density += sim.noise_dense[index] * part.abs().powi(2),
                            None => solved = false,
                        }
                    }
                    let expected = noise(w) * mfactor;
                    if !solved || (density - expected).abs() > 1e-9 * expected {
                        let have: Vec<String> = sources
                            .iter()
                            .enumerate()
                            .map(|(index, &(hi, lo))| {
                                format!(
                                    "{:e} from {} to {}",
                                    sim.noise_dense[index],
                                    sim.nodes.get_index(hi).unwrap(),
                                    sim.nodes.get_index(lo).unwrap()
                                )
                            })
                            .collect();
                        wrong.push(format!(
                            "{what}: the density of the noise of the flow into a at w={w:e} is \
                             {density:e}, expected {expected:e}; the sources: {have:?}, the \
                             unknowns: {nodes:?}"
                        ));
                    }
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{} differences\n{}", wrong.len(), wrong.join("\n"));
    Ok(())
}

/// A noise source in the argument of a `ddt`, in a module of any size.
///
/// The compiler works out which instructions depend on the operating point, once, and keeps
/// that as a set of bits. For an operator that gets an unknown of its own it then adds
/// instructions (the copy of the operations between the operator and the branches), and
/// asks the set about those where another operator is in the argument of that one. They lie
/// behind the end of the set: the compiler stopped where such an instruction was behind the
/// last word of the set, and read a bit that nothing had set in a module of another size.
///
/// The module is the one that a generator of noise models found. It is compiled here with 0
/// to 32 more statements `I(a) <+ 1.5 * V(a);`, and each of these with a statement
/// `I(a) <+ V(a);` as well or without: 66 sizes. Each compiles, and each has the unknowns
/// and the noise sources of the module without the statements. Before, the compiler stopped
/// at three of the sizes: with no statement, with 32, and with 31 and the other one.
pub fn of_any_size() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }
    let tmp_dir = Utf8PathBuf::try_from(std::env::temp_dir())?;
    let mut wrong = Vec::new();
    for compact in [true, false] {
        let mut first: Option<(u32, u32)> = None;
        for more in 0..=32 {
            for one in [false, true] {
                let mut padding = String::new();
                for k in 1..=more {
                    padding.push_str(&format!("        I(a) <+ {k}.5 * V(a);\n"));
                }
                if one {
                    padding.push_str("        I(a) <+ V(a);\n");
                }
                let source = format!(
                    "`include \"disciplines.vams\"\nmodule top(a, b);\n    inout a, b;\n    \
                     electrical a, b;\n    electrical n1;\n    parameter real sw = 1.0;\n    \
                     parameter real k1 = 3.0;\n    parameter real pw = 1e-20;\n    real x0;\n    \
                     analog begin\n        I(n1) <+ 2.0 * V(n1);\n{padding}        I(n1) <+ \
                     ddt(1e-6 * V(n1));\n        if (sw < 0.5) begin end else I(b) <+ (-1.0) * \
                     V(n1);\n        V(a, b) <+ 0.5 * I(a, b) + (white_noise(4e-18 * \
                     abs(abs(V(b))), \"f\") * white_noise(pw));\n        I(b) <+ 4.0 * V(b) + \
                     (-white_noise(pw, \"shot\"));\n        x0 = (-ddt((k1 * white_noise(4e-18 * \
                     abs(abs(V(b))), \"f\"))));\n        I(a) <+ ddt(1e-6 * V(a));\n        I(n1) \
                     <+ (white_noise(pw, \"shot\") - ((x0 / (k1)) * 1000.0));\n    end\nendmodule\n"
                );
                let what = format!(
                    "compact={compact}, {more} statements{}",
                    if one { " and one" } else { "" }
                );
                let root_file = tmp_dir.join(format!("openvaf_ddt_size_{compact}_{more}_{one}.va"));
                std::fs::write(&root_file, source)?;
                let libs = match catch_unwind(AssertUnwindSafe(|| {
                    compile_and_load_modules(&root_file, compact)
                })) {
                    Ok(libs) => libs,
                    Err(_) => {
                        wrong.push(format!("{what}: the compiler stopped"));
                        continue;
                    }
                };
                let desc = libs
                    .iter()
                    .find(|desc| unsafe { osdi_str(desc.name) } == "top")
                    .expect("module top was compiled");
                let have = (desc.num_nodes, desc.num_noise_src);
                match first {
                    None => first = Some(have),
                    Some(first) if first != have => wrong.push(format!(
                        "{what}: {} unknowns and {} noise sources, and {} and {} without the \
                         statements",
                        have.0, have.1, first.0, first.1
                    )),
                    _ => (),
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{} differences\n{}", wrong.len(), wrong.join("\n"));
    Ok(())
}
