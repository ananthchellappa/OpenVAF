//! The derivative operator `ddx()` (Verilog-AMS 2023, 4.5.6).
//!
//! "The operator returns the partial derivative of its first argument with respect to the
//! unknown indicated by the second argument, holding all other unknowns fixed and evaluated
//! at the current operating point. The second argument shall be the potential of a scalar net
//! or port or the flow through a branch, because these are the unknown variables in the
//! system of equations for the analog solver."
//!
//! "If the expression does not depend explicitly on the unknown, then ddx() returns zero (0)."
//!
//! Each statement gives `y` a value that is made of `ddx()` calls. Three things are compared
//! for every set of potentials, with `-s` and without:
//!
//! - `y` with the derivative that is computed here, by the rules of differentiation ([`D`]);
//! - the flow `I(b, c) <+ y;` with `y`;
//! - the entries of the Jacobian for that flow, which are derivatives of a derivative, with
//!   the difference quotient of `y` itself.

use std::ops::{Add, Div, Mul, Neg, Sub};
use std::panic::{catch_unwind, AssertUnwindSafe};

use camino::Utf8PathBuf;
use mini_harness::Result;

use crate::compile_and_load_modules;
use crate::load::{osdi_str, EvalFlags, OsdiDescriptor};

/// `dx(a, b, c)` with the statements that give `y` its value: `y` flows from b to c
fn src(stmts: &str) -> String {
    format!(
        r#"`include "disciplines.vams"
module dx(a, b, c);
    inout a, b, c;
    electrical a, b, c;
    electrical g;
    ground g;
    branch (a, c) br;
    parameter real p = 1.5;
    parameter integer n = 2;
    (* desc = "y" *) real y;
    real x, w, u;
    integer i;
    analog function real sq;
        input v;
        real v;
        sq = v * v;
    endfunction
    analog function real both;
        input v;
        output d;
        real v, d;
        begin
            d = 3.0 * v;
            both = v * v * v;
        end
    endfunction
    analog begin
        y = 0.0;
        x = 0.0;
        w = 0.0;
        u = 0.0;
        {stmts}
        I(b, c) <+ y;
    end
endmodule
"#
    )
}

/// `fx(a, b, c)` with the statements: `y` flows from b to c, and `tie` is the contribution
/// that makes a flow an unknown of the simulator (a potential that depends on the flow: the
/// two nodes of a branch with the potential zero would be one node)
fn flow_src(stmts: &str, tie: &str) -> String {
    format!(
        r#"`include "disciplines.vams"
module fx(a, b, c);
    inout a, b, c;
    electrical a, b, c;
    branch (a, c) br;
    (* desc = "y" *) real y;
    real x, w;
    analog begin
        y = 0.0;
        x = 0.0;
        w = 0.0;
        {stmts}
        {tie}
        I(b, c) <+ y;
    end
endmodule
"#
    )
}

/// A module for the statements, and the three unknowns of the simulator that the expected
/// values call a, b and c
struct Form {
    src: fn(&str) -> String,
    module: &'static str,
    unknowns: [&'static str; 3],
    /// Nothing but `y` flows into c, so the flow into c is compared too. The flow of the
    /// branch that has the flow as an unknown enters c as well.
    only_y_at_c: bool,
}

/// The potentials of a, b and c
const DX: Form = Form { src, module: "dx", unknowns: ["a", "b", "c"], only_y_at_c: true };
/// The flow of the branch `br`, and the potentials of b and c
const NAMED: Form = Form {
    src: |stmts| flow_src(stmts, "V(br) <+ 2.0 * I(br);"),
    module: "fx",
    unknowns: ["flow(br)", "b", "c"],
    only_y_at_c: false,
};
/// The flow of the unnamed branch from a to c, and the potentials of b and c
const UNNAMED: Form = Form {
    src: |stmts| flow_src(stmts, "V(a, c) <+ 2.0 * I(a, c);"),
    module: "fx",
    unknowns: ["flow(a,c)", "b", "c"],
    only_y_at_c: false,
};
/// The flow of the unnamed branch from a to the ground, and the potentials of b and c
const TO_GROUND: Form = Form {
    src: |stmts| flow_src(stmts, "V(a) <+ 2.0 * I(a);"),
    module: "fx",
    unknowns: ["flow(a)", "b", "c"],
    only_y_at_c: false,
};

const P: f64 = 1.5;
/// The temperature of the mock simulator
const T: f64 = 300.0;

/// The potentials of a, b and c, from millivolts to volts: no two are equal and none is zero,
/// so that no point is at a kink of `abs`, `min` or `max` or at a step of `floor` or `ceil`,
/// and the arguments of `sqrt`, `ln` and `pow` in the statements are positive
const POINTS: [[f64; 3]; 8] = [
    [0.7, 0.2, -0.3],
    [-0.4, 0.9, 0.1],
    [1.3, -0.6, 0.5],
    [0.05, 0.02, -0.01],
    [-1.1, -0.2, 0.8],
    [3.1, 0.004, -2.7],
    [-0.003, 5.2, -0.6],
    [0.02, -0.07, 4.9],
];

/// A value with its derivatives by the potentials of a, b and c
#[derive(Clone, Copy, Debug)]
struct D {
    v: f64,
    d: [f64; 3],
}

impl D {
    fn var(v: f64, k: usize) -> D {
        let mut d = [0.0; 3];
        d[k] = 1.0;
        D { v, d }
    }
    /// `f(self)` with the value `f` and the derivative `df`
    fn map(self, f: f64, df: f64) -> D {
        D { v: f, d: self.d.map(|d| df * d) }
    }
    fn exp(self) -> D {
        self.map(self.v.exp(), self.v.exp())
    }
    fn ln(self) -> D {
        self.map(self.v.ln(), 1.0 / self.v)
    }
    fn sqrt(self) -> D {
        self.map(self.v.sqrt(), 0.5 / self.v.sqrt())
    }
    fn sin(self) -> D {
        self.map(self.v.sin(), self.v.cos())
    }
    fn cos(self) -> D {
        self.map(self.v.cos(), -self.v.sin())
    }
    fn tanh(self) -> D {
        self.map(self.v.tanh(), 1.0 - self.v.tanh() * self.v.tanh())
    }
    fn atan(self) -> D {
        self.map(self.v.atan(), 1.0 / (1.0 + self.v * self.v))
    }
    fn abs(self) -> D {
        self.map(self.v.abs(), self.v.signum())
    }
    /// `self` to a power that is no unknown
    fn powf(self, e: f64) -> D {
        self.map(self.v.powf(e), e * self.v.powf(e - 1.0))
    }
    /// `self` to the power `e`
    fn pow(self, e: D) -> D {
        let v = self.v.powf(e.v);
        D { v, d: [0, 1, 2].map(|k| v * (e.v * self.d[k] / self.v + self.v.ln() * e.d[k])) }
    }
    fn hypot(self, o: D) -> D {
        (self * self + o * o).sqrt()
    }
    fn min(self, o: D) -> D {
        if self.v < o.v {
            self
        } else {
            o
        }
    }
    fn max(self, o: D) -> D {
        if self.v > o.v {
            self
        } else {
            o
        }
    }
}

impl From<f64> for D {
    fn from(v: f64) -> D {
        D { v, d: [0.0; 3] }
    }
}
impl Add for D {
    type Output = D;
    fn add(self, o: D) -> D {
        D { v: self.v + o.v, d: [0, 1, 2].map(|k| self.d[k] + o.d[k]) }
    }
}
impl Sub for D {
    type Output = D;
    fn sub(self, o: D) -> D {
        D { v: self.v - o.v, d: [0, 1, 2].map(|k| self.d[k] - o.d[k]) }
    }
}
impl Mul for D {
    type Output = D;
    fn mul(self, o: D) -> D {
        D { v: self.v * o.v, d: [0, 1, 2].map(|k| self.d[k] * o.v + self.v * o.d[k]) }
    }
}
impl Div for D {
    type Output = D;
    fn div(self, o: D) -> D {
        D {
            v: self.v / o.v,
            d: [0, 1, 2].map(|k| (self.d[k] * o.v - self.v * o.d[k]) / (o.v * o.v)),
        }
    }
}
impl Neg for D {
    type Output = D;
    fn neg(self) -> D {
        D { v: -self.v, d: self.d.map(|d| -d) }
    }
}
impl Mul<D> for f64 {
    type Output = D;
    fn mul(self, o: D) -> D {
        D::from(self) * o
    }
}
impl Add<D> for f64 {
    type Output = D;
    fn add(self, o: D) -> D {
        D::from(self) + o
    }
}

const A: usize = 0;
const B: usize = 1;
const C: usize = 2;

/// The value of `y` for the potentials of a, b and c, each with its derivatives
type Value = Box<dyn Fn(D, D, D) -> f64>;

/// What the module has for one set of potentials: `y`, the flow into b and into c, and
/// their derivatives by the potentials of a, b and c
struct Outcome {
    y: f64,
    flow: [f64; 2],
    jacobian: [[f64; 3]; 2],
}

fn evaluate(desc: &'static OsdiDescriptor, unknowns: [&str; 3], v: [f64; 3]) -> Result<Outcome> {
    let model = desc.new_model();
    model.process_params()?;
    let mut instance = model.new_instance();
    let mut sim = instance.mock_simulation(&model, desc.num_terminals, T)?;
    for (node, v) in unknowns.into_iter().zip(v) {
        sim.set_voltage(node, v);
    }
    instance.eval(&model, &mut sim, EvalFlags::ANALYSIS_DC | EvalFlags::CALC_OP);
    instance.load_dae(&model, &mut sim);
    let entry = |row: &str, col: &str| sim.read_jacobian_entry(row, col).map_or(0.0, |e| e.0);
    Ok(Outcome {
        y: instance.real_opvar(&model, desc.opvar_id("y")),
        flow: [sim.read_residual("b").0, sim.read_residual("c").0],
        jacobian: ["b", "c"].map(|row| unknowns.map(|col| entry(row, col))),
    })
}

/// `got` is `exp` within the relative tolerance `tol`, which is absolute below 0.01
fn close(got: f64, exp: f64, tol: f64) -> bool {
    (got - exp).abs() <= tol * exp.abs().max(1e-2)
}

/// The potentials of a, b and c with their derivatives
fn vars(v: [f64; 3]) -> (D, D, D) {
    (D::var(v[A], A), D::var(v[B], B), D::var(v[C], C))
}

/// The slope of `f` along the potential `k` at `v`: the central difference quotient with
/// the step `h`
fn slope(f: &dyn Fn([f64; 3]) -> f64, v: [f64; 3], k: usize, h: f64) -> f64 {
    let (mut up, mut down) = (v, v);
    up[k] += h;
    down[k] -= h;
    (f(up) - f(down)) / (2.0 * h)
}

/// Compiles the module of `form` with each of the statements, with `-s` and without, and
/// compares for every set of values of the unknowns; the differences come back, one line
/// each. `tol` is the tolerance of `y`: the derivatives of the flow have that of a
/// difference quotient.
fn differences(test: &str, form: &Form, cases: &[(&str, Value)], tol: f64) -> Result<Vec<String>> {
    let mut differences: Vec<String> = Vec::new();
    for compact in [true, false] {
        for (k, (stmts, value)) in cases.iter().enumerate() {
            let root_file = Utf8PathBuf::try_from(std::env::temp_dir())?
                .join(format!("openvaf_ddx_{test}_{compact}_{k}.va"));
            std::fs::write(&root_file, (form.src)(stmts))?;
            let compiled =
                catch_unwind(AssertUnwindSafe(|| compile_and_load_modules(&root_file, compact)));
            let Ok(libs) = compiled else {
                differences.push(format!("compact={compact} {stmts}: does not compile"));
                continue;
            };
            let desc: &OsdiDescriptor =
                libs.iter().find(|desc| unsafe { osdi_str(desc.name) } == form.module).unwrap();
            for v in POINTS {
                let what = format!("compact={compact} {stmts} at {v:?}");
                let at = evaluate(desc, form.unknowns, v)?;
                let (a, b, c) = vars(v);
                let y_exp = value(a, b, c);
                if !close(at.y, y_exp, tol) {
                    differences.push(format!("{what}: y is {}, expected {y_exp}", at.y));
                    continue;
                }
                if at.flow[0] != at.y || (form.only_y_at_c && at.flow[1] != -at.y) {
                    differences.push(format!("{what}: the flows are {:?}, y is {}", at.flow, at.y));
                    continue;
                }
                // the derivative of y by each unknown: the difference quotient of y
                for (col, name) in form.unknowns.into_iter().enumerate() {
                    let h = 1e-6;
                    let (mut up, mut down) = (v, v);
                    up[col] += h;
                    down[col] -= h;
                    let slope = (evaluate(desc, form.unknowns, up)?.y
                        - evaluate(desc, form.unknowns, down)?.y)
                        / (2.0 * h);
                    let got = at.jacobian[0][col];
                    let at_c = at.jacobian[1][col];
                    if !close(got, slope, 1e-6) || (form.only_y_at_c && at_c != -got) {
                        differences.push(format!(
                            "{what}: the derivative of the flow by {name} is {got} at b and {} at \
                             c, the slope of y is {slope}",
                            at_c
                        ));
                    }
                }
            }
        }
    }
    Ok(differences)
}

fn check(test: &str, cases: &[(&str, Value)]) -> Result<()> {
    let differences = differences(test, &DX, cases, 1e-12)?;
    assert!(
        differences.is_empty(),
        "{} differences:\n{}",
        differences.len(),
        differences.join("\n")
    );
    Ok(())
}

/// The potential of a node as the unknown: every probe that reads the node counts, with its
/// sign, and nothing else does.
pub fn potentials() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    let cases: Vec<(&str, Value)> = vec![
        ("x = V(a) * V(a); y = ddx(x, V(a));", Box::new(|a, _, _| (a * a).d[A])),
        // a probe of two nodes: the plus node, the minus node, a node that it does not read
        (
            "x = V(a, c) * V(a, c) * V(b); y = ddx(x, V(a));",
            Box::new(|a, b, c| ((a - c) * (a - c) * b).d[A]),
        ),
        (
            "x = V(a, c) * V(a, c) * V(b); y = ddx(x, V(c));",
            Box::new(|a, b, c| ((a - c) * (a - c) * b).d[C]),
        ),
        (
            "x = V(a, c) * V(a, c) * V(b); y = ddx(x, V(b));",
            Box::new(|a, b, c| ((a - c) * (a - c) * b).d[B]),
        ),
        // the example of the standard: "The names of the variables indicate the values of the
        // partial derivatives: +1, -1, or 0."
        (
            "x = V(a, b); y = ddx(x, V(a)) + 10.0 * ddx(x, V(b)) + 100.0 * ddx(x, V(c));",
            Box::new(|_, _, _| 1.0 - 10.0),
        ),
        // the same node through four probes
        (
            "x = V(a, c) * V(c, a) + V(a) * V(c) + V(a, b); y = ddx(x, V(a)) + 3.0 * ddx(x, V(c));",
            Box::new(|a, b, c| {
                let x = (a - c) * (c - a) + a * c + (a - b);
                x.d[A] + 3.0 * x.d[C]
            }),
        ),
        // a named branch, and the ground net as the minus node of a probe
        (
            "x = V(br) * V(br) * V(br); y = ddx(x, V(a)) - 2.0 * ddx(x, V(c));",
            Box::new(|a, _, c| {
                let x = (a - c) * (a - c) * (a - c);
                x.d[A] - 2.0 * x.d[C]
            }),
        ),
        (
            "x = V(a, g) * V(a, g) + V(b, g) * V(a); y = ddx(x, V(a));",
            Box::new(|a, b, _| (a * a + b * a).d[A]),
        ),
        // the diode of the standard: `gdio = ddx(idio, V(a));`
        (
            "x = p * (limexp(V(a, c) / 0.5) - 1.0); y = ddx(x, V(a));",
            Box::new(|a, _, c| (P * (((a - c) / D::from(0.5)).exp() - D::from(1.0))).d[A]),
        ),
        // the functions
        (
            "x = sin(V(a)) * cos(V(b)) + tanh(V(a, c)) + atan(V(b) * V(c)); y = ddx(x, V(b));",
            Box::new(|a, b, c| (a.sin() * b.cos() + (a - c).tanh() + (b * c).atan()).d[B]),
        ),
        (
            "x = ln(1.0 + V(a) * V(a)) + sqrt(2.0 + V(a, c) * V(b)) + pow(2.0 + V(b), p); y = \
             ddx(x, V(a)) + ddx(x, V(b));",
            Box::new(|a, b, c| {
                let x = (1.0 + a * a).ln() + (2.0 + (a - c) * b).sqrt() + (2.0 + b).powf(P);
                x.d[A] + x.d[B]
            }),
        ),
        (
            "x = V(a) / (2.0 + V(b) * V(b)) + hypot(V(a), V(c)) + exp(-V(c) * V(c)); y = ddx(x, \
             V(c));",
            Box::new(|a, b, c| (a / (2.0 + b * b) + a.hypot(c) + (-c * c).exp()).d[C]),
        ),
        (
            "x = abs(V(a, b)) + min(V(a), V(b)) * max(V(b), V(c)); y = ddx(x, V(b));",
            Box::new(|a, b, c| ((a - b).abs() + a.min(b) * b.max(c)).d[B]),
        ),
        // "If the expression does not depend explicitly on the unknown, then ddx() returns
        // zero (0)."
        ("x = p * n + V(b); y = 5.0 + ddx(x, V(a));", Box::new(|_, _, _| 5.0)),
        ("x = V(a) * $temperature; y = 5.0 + ddx(p * n, V(a));", Box::new(|_, _, _| 5.0)),
        // a value that changes in steps has no slope
        (
            "x = floor(3.0 * V(a)) + ceil(V(a)) + V(a) * V(b); y = ddx(x, V(a));",
            Box::new(|a, b, _| (a * b).d[A]),
        ),
        // another value of the simulation is held: the temperature
        ("x = V(a) * V(a) * $temperature; y = ddx(x, V(a));", Box::new(|a, _, _| (T * a * a).d[A])),
    ];
    check("potentials", &cases)
}

/// The first argument is a variable: its value where the call stands counts, through
/// conditions, loops and functions.
pub fn statements() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    let cases: Vec<(&str, Value)> = vec![
        (
            "if (V(a) > V(b)) x = V(a) * V(a); else x = 3.0 * V(a) * V(b); y = ddx(x, V(a));",
            Box::new(|a, b, _| if a.v > b.v { (a * a).d[A] } else { (3.0 * a * b).d[A] }),
        ),
        // the variable is assigned again behind the first call
        (
            "x = V(a) * V(a); w = ddx(x, V(a)); x = 5.0 * V(a) * V(b); y = w + 100.0 * ddx(x, \
             V(a));",
            Box::new(|a, b, _| (a * a).d[A] + 100.0 * (5.0 * a * b).d[A]),
        ),
        // a sum that a loop builds
        (
            "for (i = 0; i < 4; i = i + 1) x = x + i * V(a) * V(a, c); y = ddx(x, V(a));",
            Box::new(|a, _, c| (6.0 * a * (a - c)).d[A]),
        ),
        // a loop whose count is a parameter (n = 2)
        (
            "i = 0; x = V(a); while (i < n) begin x = x * V(b) + V(a); i = i + 1; end y = ddx(x, \
             V(a));",
            Box::new(|a, b, _| ((a * b + a) * b + a).d[A]),
        ),
        // the value of a function, and an output argument of one
        (
            "x = sq(V(a, c)) + sq(V(b)); y = ddx(x, V(c));",
            Box::new(|a, b, c| ((a - c) * (a - c) + b * b).d[C]),
        ),
        (
            "x = both(V(a), w); y = ddx(x, V(a)) + 10.0 * ddx(w, V(a));",
            Box::new(|a, _, _| (a * a * a).d[A] + 10.0 * (3.0 * a).d[A]),
        ),
        (
            "case (n) 1: x = V(a); 2: x = V(a) * V(b); default: x = 0.0; endcase y = ddx(x, V(a));",
            Box::new(|a, b, _| (a * b).d[A]),
        ),
        (
            "x = V(a) > 0.0 ? V(a) * V(a) : -V(a) * V(b); y = ddx(x, V(a));",
            Box::new(|a, b, _| if a.v > 0.0 { (a * a).d[A] } else { (-a * b).d[A] }),
        ),
        // the first argument is an expression
        (
            "y = ddx(V(a) * V(b) + sq(V(a, c)), V(a)) + ddx(2.0 * V(c), V(c));",
            Box::new(|a, b, c| (a * b + (a - c) * (a - c)).d[A] + 2.0),
        ),
        // the derivative is used: in an expression, in a condition, as an argument
        (
            "x = V(a) * V(a) * V(b); y = ddx(x, V(a)) * V(c) + ddx(x, V(b)) * ddx(x, V(b));",
            Box::new(|a, b, c| {
                let x = a * a * b;
                x.d[A] * c.v + x.d[B] * x.d[B]
            }),
        ),
        (
            "x = V(a) * V(b); if (ddx(x, V(a)) > 0.0) y = 2.0 * V(c); else y = -3.0 * V(c);",
            Box::new(|_, b, c| if b.v > 0.0 { 2.0 * c.v } else { -3.0 * c.v }),
        ),
        ("x = V(a) * V(a); y = sq(ddx(x, V(a)));", Box::new(|a, _, _| 4.0 * a.v * a.v)),
    ];
    check("statements", &cases)
}

/// The derivative of a derivative.
pub fn higher_orders() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    let cases: Vec<(&str, Value)> = vec![
        (
            "x = V(a) * V(a) * V(a) * V(b); y = ddx(ddx(x, V(a)), V(a));",
            Box::new(|a, b, _| 6.0 * a.v * b.v),
        ),
        (
            "x = V(a) * V(a) * V(b) * V(b) * V(c); y = ddx(ddx(x, V(a)), V(b));",
            Box::new(|a, b, c| 4.0 * a.v * b.v * c.v),
        ),
        // through a variable
        (
            "x = exp(V(a) * V(b)); w = ddx(x, V(a)); y = ddx(w, V(b));",
            Box::new(|a, b, _| (a.v * b.v).exp() * (1.0 + a.v * b.v)),
        ),
        (
            "x = V(a) * V(a) * V(a) * V(a); y = ddx(ddx(ddx(x, V(a)), V(a)), V(a));",
            Box::new(|a, _, _| 24.0 * a.v),
        ),
        // by both nodes of a probe: the second derivative of f(V(a) - V(c)) by a and c is -f''
        (
            "x = V(a, c) * V(a, c) * V(a, c); y = ddx(ddx(x, V(a)), V(c)) + 0.5 * ddx(ddx(x, \
             V(c)), V(c));",
            Box::new(|a, _, c| -6.0 * (a.v - c.v) + 0.5 * 6.0 * (a.v - c.v)),
        ),
        // a product of two squares: the flow has a third derivative by a, b and a
        (
            "x = V(a) * V(a) * V(b) * V(b); y = ddx(ddx(x, V(a)), V(b));",
            Box::new(|a, b, _| 4.0 * a.v * b.v),
        ),
        (
            "x = exp(V(a) * V(b)); y = ddx(ddx(ddx(x, V(a)), V(a)), V(b));",
            Box::new(|a, b, _| (a.v * b.v).exp() * (2.0 * b.v + a.v * b.v * b.v)),
        ),
    ];
    let mut differences = differences("higher_orders", &DX, &cases, 1e-12)?;

    // The value is the slope of a derivative that is computed here: of the first derivative
    // for a second one, and the slope of that slope for a third one.
    let cases: Vec<(&str, Value)> = vec![
        (
            "x = sin(V(a) * V(b)) * tanh(V(a, c)); y = ddx(ddx(x, V(a)), V(c));",
            Box::new(|a, b, c| {
                let x_a = |v: [f64; 3]| {
                    let (a, b, c) = vars(v);
                    ((a * b).sin() * (a - c).tanh()).d[A]
                };
                slope(&x_a, [a.v, b.v, c.v], C, 1e-5)
            }),
        ),
        (
            "x = sqrt(2.0 + V(a, c) * V(b)) / (2.0 + V(b) * V(b)); y = ddx(ddx(x, V(c)), V(b));",
            Box::new(|a, b, c| {
                let x_c = |v: [f64; 3]| {
                    let (a, b, c) = vars(v);
                    ((2.0 + (a - c) * b).sqrt() / (2.0 + b * b)).d[C]
                };
                slope(&x_c, [a.v, b.v, c.v], B, 1e-5)
            }),
        ),
        (
            "x = pow(2.0 + V(a) * V(a), V(b)); y = ddx(ddx(x, V(a)), V(b));",
            Box::new(|a, b, c| {
                let x_a = |v: [f64; 3]| {
                    let (a, b, _) = vars(v);
                    (2.0 + a * a).pow(b).d[A]
                };
                slope(&x_a, [a.v, b.v, c.v], B, 1e-5)
            }),
        ),
        (
            "x = ln(2.0 + V(a) * V(b)) * atan(V(a)); y = ddx(ddx(ddx(x, V(a)), V(b)), V(a));",
            Box::new(|a, b, c| {
                let x_a = |v: [f64; 3]| {
                    let (a, b, _) = vars(v);
                    ((2.0 + a * b).ln() * a.atan()).d[A]
                };
                let x_ab = |v: [f64; 3]| slope(&x_a, v, B, 1e-4);
                slope(&x_ab, [a.v, b.v, c.v], A, 1e-4)
            }),
        ),
    ];
    differences.extend(self::differences("higher_orders_slopes", &DX, &cases, 1e-5)?);
    assert!(
        differences.is_empty(),
        "{} differences:\n{}",
        differences.len(),
        differences.join("\n")
    );
    Ok(())
}

/// What the second argument can be, beside the potential of a node: a potential that is
/// limited, a probe that is the reverse of another, the potential of the ground, the
/// temperature, and the flow of a branch.
pub fn unknowns() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    // A limited potential stands for the potential: its derivative by a node of the probe
    // is 1 or -1. The mock simulator does not limit: x is the potential.
    let cases: Vec<(&str, Value)> = vec![
        (
            "x = $limit(V(a, c), \"pnjlim\", 0.025, 0.6); u = x * x * V(b); y = ddx(u, V(a)) + \
             10.0 * ddx(u, V(c)) + 100.0 * ddx(u, V(b));",
            Box::new(|a, b, c| {
                let u = (a - c) * (a - c) * b;
                u.d[A] + 10.0 * u.d[C] + 100.0 * u.d[B]
            }),
        ),
        // the reverse of a probe that the module reads too
        (
            "w = V(a, c); x = $limit(V(c, a), \"pnjlim\", 0.025, 0.6); u = x * x * V(b); y = \
             ddx(u, V(a)) + 10.0 * ddx(u, V(c)) + 100.0 * ddx(u, V(b)) + w;",
            Box::new(|a, b, c| {
                let u = (c - a) * (c - a) * b;
                u.d[A] + 10.0 * u.d[C] + 100.0 * u.d[B] + (a.v - c.v)
            }),
        ),
        (
            "w = V(c, a); x = $limit(V(a, c), \"pnjlim\", 0.025, 0.6); u = x * x * V(b); y = \
             ddx(u, V(a)) + 10.0 * ddx(u, V(c)) + 100.0 * ddx(u, V(b)) + w;",
            Box::new(|a, b, c| {
                let u = (a - c) * (a - c) * b;
                u.d[A] + 10.0 * u.d[C] + 100.0 * u.d[B] + (c.v - a.v)
            }),
        ),
        (
            "x = $limit(V(g, a), \"pnjlim\", 0.025, 0.6); u = x * x * V(b); y = ddx(u, V(a)) + \
             100.0 * ddx(u, V(b));",
            Box::new(|a, b, _| {
                let u = (-a) * (-a) * b;
                u.d[A] + 100.0 * u.d[B]
            }),
        ),
        // by the probe itself, which the standard does not have
        (
            "w = V(a, c); x = $limit(V(c, a), \"pnjlim\", 0.025, 0.6); u = x * x * V(b); y = \
             ddx(u, V(a, c)) + w;",
            Box::new(|a, b, c| ((c - a) * (c - a) * b).d[A] + (a.v - c.v)),
        ),
        ("x = V(a, c) * V(a) * V(b); y = ddx(x, V(a, c));", Box::new(|a, b, _| a.v * b.v)),
        // by the reverse of a probe: the negative
        (
            "w = V(a, c); x = w * w * V(b); y = ddx(x, V(c, a));",
            Box::new(|a, b, c| ((a - c) * (a - c) * b).d[C]),
        ),
        (
            "x = V(a, g) * V(a, g) * V(b); y = ddx(x, V(g, a));",
            Box::new(|a, b, _| -(a * a * b).d[A]),
        ),
        // the potential of the ground is no unknown: nothing depends on it
        ("x = V(a, g) * V(a, g) * V(b); y = 5.0 + ddx(x, V(g));", Box::new(|_, _, _| 5.0)),
        (
            "x = $temperature * $temperature * V(a); y = ddx(x, $temperature);",
            Box::new(|a, _, _| 2.0 * T * a.v),
        ),
    ];
    let mut differences = differences("unknowns", &DX, &cases, 1e-12)?;

    // the flow of a branch: `a` is the flow here
    let cases: Vec<(&str, Value)> = vec![
        ("x = I(br) * I(br) * V(b); y = ddx(x, I(br));", Box::new(|i, b, _| (i * i * b).d[A])),
        (
            "x = I(br) * I(br) * V(b); y = ddx(x, V(b)) + 10.0 * ddx(x, V(a)) + ddx(ddx(x, \
             I(br)), I(br));",
            Box::new(|i, b, _| (i * i * b).d[B] + 2.0 * b.v),
        ),
        (
            "x = exp(I(br) * V(c)) * V(b); y = ddx(x, I(br)) + ddx(x, V(c));",
            Box::new(|i, b, c| {
                let x = (i * c).exp() * b;
                x.d[A] + x.d[C]
            }),
        ),
    ];
    differences.extend(self::differences("unknowns_named", &NAMED, &cases, 1e-12)?);

    let cases: Vec<(&str, Value)> = vec![
        (
            "x = I(a, c) * I(a, c) * V(b); y = ddx(x, I(a, c));",
            Box::new(|i, b, _| (i * i * b).d[A]),
        ),
        (
            "x = I(a, c) * I(a, c) * I(a, c) * V(b); y = ddx(x, I(c, a));",
            Box::new(|i, b, _| -(i * i * i * b).d[A]),
        ),
        // the reverse of the probe, which is read first
        (
            "w = I(a, c); x = exp(I(c, a) * V(b)); y = ddx(x, I(a, c)) + 10.0 * ddx(x, I(c, a)) + \
             w;",
            Box::new(|i, b, _| -9.0 * (-(i * b)).exp().d[A] + i.v),
        ),
    ];
    differences.extend(self::differences("unknowns_unnamed", &UNNAMED, &cases, 1e-12)?);

    let cases: Vec<(&str, Value)> = vec![(
        "x = I(a) * I(a) * V(b); y = ddx(x, I(a)) + ddx(ddx(x, I(a)), V(b));",
        Box::new(|i, b, _| (i * i * b).d[A] + 2.0 * i.v),
    )];
    differences.extend(self::differences("unknowns_to_ground", &TO_GROUND, &cases, 1e-12)?);

    assert!(
        differences.is_empty(),
        "{} differences:\n{}",
        differences.len(),
        differences.join("\n")
    );
    Ok(())
}

/// The first argument is an integer: a constant, a parameter, a variable, a comparison. It
/// is an analog expression like any other (Syntax 4-3), and "If the expression does not
/// depend explicitly on the unknown, then ddx() returns zero (0)."
pub fn integer_arguments() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    let cases: Vec<(&str, Value)> = vec![
        ("y = 5.0 + ddx(1, V(a));", Box::new(|_, _, _| 5.0)),
        ("y = 5.0 + ddx((1), V(a));", Box::new(|_, _, _| 5.0)),
        ("y = 5.0 + ddx(-1, V(a));", Box::new(|_, _, _| 5.0)),
        ("y = 5.0 + ddx(1 + 2, V(a));", Box::new(|_, _, _| 5.0)),
        // an integer parameter, and functions of it
        ("y = 5.0 + ddx(n, V(a));", Box::new(|_, _, _| 5.0)),
        ("y = 5.0 + ddx(abs(n), V(a));", Box::new(|_, _, _| 5.0)),
        ("y = 5.0 + ddx(n > 1 ? 1 : 2, V(a));", Box::new(|_, _, _| 5.0)),
        // a comparison of the unknown has the values 0 and 1: no slope
        ("y = 5.0 + ddx(V(a) > 0, V(a));", Box::new(|_, _, _| 5.0)),
        // an integer variable that holds a constant
        ("i = 3; y = 5.0 + ddx(i, V(a));", Box::new(|_, _, _| 5.0)),
        // an integer variable that holds the potential, rounded: it changes in steps and
        // has no slope, as a real number or not
        ("i = V(a); y = ddx(i, V(a));", Box::new(|_, _, _| 0.0)),
        ("i = V(a); y = ddx(i * 1.0, V(a));", Box::new(|_, _, _| 0.0)),
        // by the temperature, and the derivative of the derivative
        ("y = 5.0 + ddx(1, $temperature);", Box::new(|_, _, _| 5.0)),
        ("y = 5.0 + ddx(ddx(1, V(a)), V(a));", Box::new(|_, _, _| 5.0)),
        // an integer as a factor of the unknown, which is a real number, was computed
        // before: these stay what they were
        ("y = ddx(n * V(a), V(a));", Box::new(|_, _, _| 2.0)),
        ("i = 3; x = i * V(a) * V(a); y = ddx(x, V(a));", Box::new(|a, _, _| (3.0 * a * a).d[A])),
    ];
    let mut differences = differences("integers", &DX, &cases, 1e-12)?;

    // by the flow of a branch: `a` is the flow here
    let cases: Vec<(&str, Value)> = vec![("y = 5.0 + ddx(1, I(a, c));", Box::new(|_, _, _| 5.0))];
    differences.extend(self::differences("integers_unnamed", &UNNAMED, &cases, 1e-12)?);

    assert!(
        differences.is_empty(),
        "{} differences:\n{}",
        differences.len(),
        differences.join("\n")
    );
    Ok(())
}
