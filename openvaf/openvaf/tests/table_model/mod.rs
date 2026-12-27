//! `$table_model()` with the data in arrays (Verilog-AMS 2023, 9.21).
//!
//! "The function is designed to operate specifically on multidimensional data in a form
//! that is commonly generated via parametric sweeping schemes available in most analog
//! simulators." The samples lie on isolines: "We first look through the set of isolines in
//! y and find the pair that bracket y1. Now for each isoline in y we find the two points
//! that bracket x1 and interpolate each isoline to find f(x1,yh) and f(x1,yl). Having thus
//! generated an isoline in y for the point x1 in x, we may interpolate this isoline to find
//! the value f(x1,y1). If the lookup point falls off the end of any given isoline then we
//! extrapolate its value on that isoline."
//!
//! What a module has for a set of potentials is compared with a look-up that is written
//! here a second time and in another way than the one of the compiled module: a tree of
//! the isolines, a spline from the solution of the full system of equations, and numbers
//! that carry their derivatives ([`D`]). Compared are, with `-s` and without:
//!
//! - `y`, the value of the function;
//! - the flow `I(b, c) <+ y;`;
//! - the entries of the Jacobian for that flow: the derivatives of the function by the
//!   potentials that its inputs are made of.

pub mod files;
pub mod quadratic;

use std::ops::{Add, Div, Mul, Sub};
use std::panic::{catch_unwind, AssertUnwindSafe};

use camino::Utf8PathBuf;
use mini_harness::Result;

use crate::compile_and_load_modules;
use crate::load::{
    osdi_str, record_log, take_log, EvalFlags, EvalRetFlags, OsdiDescriptor, OsdiInstance,
    OsdiModel, LOG_LVL_FATAL,
};

const T: f64 = 300.0;
const A: usize = 0;
const B: usize = 1;
const C: usize = 2;

/// A value with its derivatives by the potentials of a, b and c
#[derive(Clone, Copy, Debug, PartialEq)]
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
impl Mul<f64> for D {
    type Output = D;
    fn mul(self, o: f64) -> D {
        D { v: self.v * o, d: self.d.map(|d| d * o) }
    }
}
impl Div<f64> for D {
    type Output = D;
    fn div(self, o: f64) -> D {
        D { v: self.v / o, d: self.d.map(|d| d / o) }
    }
}
impl Sub<f64> for D {
    type Output = D;
    fn sub(self, o: f64) -> D {
        D { v: self.v - o, d: self.d }
    }
}

// ------------------------------------------------------------------------------------------
// the look-up, a second time
// ------------------------------------------------------------------------------------------

/// "Table 9-30—Interpolation control character": `D`, `1`, `2` and `3`
#[derive(Clone, Copy, PartialEq, Debug)]
enum Interp {
    Closest,
    Linear,
    Quadratic,
    Cubic,
}

/// "Table 9-31—Extrapolation control character": `C`, `L` and `E`
#[derive(Clone, Copy, PartialEq, Debug)]
enum Extrap {
    Constant,
    Linear,
    Error,
}

#[derive(Clone, Copy, Debug)]
struct Ctrl {
    interp: Interp,
    low: Extrap,
    high: Extrap,
}

/// The control string for `n` inputs: "Each sub-string associated with interpolation
/// control has at most 3 characters. The first character controls interpolation", "The
/// remaining character(s) in the sub-string specify the extrapolation behavior.", "When no
/// extrapolation method character is given, the linear extrapolation method will be used
/// for both ends as default.", "When one extrapolation method character is given, the
/// specified extrapolation method will be used for both ends.", and of two "the first
/// character specifies the extrapolation method used for the end with the lower coordinate
/// value". A sub-string that is not there is the default one.
fn controls(ctrl: &str, n: usize) -> Vec<Ctrl> {
    let ctrl = ctrl.split(';').next().unwrap();
    let mut subs: Vec<&str> = if ctrl.is_empty() { Vec::new() } else { ctrl.split(',').collect() };
    assert!(subs.len() <= n, "{ctrl:?} for {n} inputs");
    subs.resize(n, "");
    subs.into_iter()
        .map(|sub| {
            let mut chars: Vec<char> = sub.trim().chars().collect();
            let interp = match chars.first() {
                Some('D') => Some(Interp::Closest),
                Some('1') => Some(Interp::Linear),
                Some('2') => Some(Interp::Quadratic),
                Some('3') => Some(Interp::Cubic),
                _ => None,
            };
            if interp.is_some() {
                chars.remove(0);
            }
            let ends: Vec<Extrap> = chars
                .into_iter()
                .map(|c| match c {
                    'C' => Extrap::Constant,
                    'L' => Extrap::Linear,
                    'E' => Extrap::Error,
                    _ => panic!("{sub:?} in a control string of the tests"),
                })
                .collect();
            let (low, high) = match ends[..] {
                [] => (Extrap::Linear, Extrap::Linear),
                [both] => (both, both),
                [low, high] => (low, high),
                _ => panic!("{sub:?} in a control string of the tests"),
            };
            Ctrl { interp: interp.unwrap_or(Interp::Linear), low, high }
        })
        .collect()
}

/// The samples as isolines: the values of the outermost input, each with the samples that
/// have it
enum Node {
    Value(f64),
    Lines(Vec<(f64, Node)>),
}

/// `rows`: the values of the inputs from the outermost one, then the value of the function.
/// "if the user provides the data in random order the system will sort the data into
/// isolines in each dimension", and "If there are two or more data points with the same
/// independent and dependent values, then the duplicates shall be ignored".
fn tree(rows: &[Vec<f64>]) -> Node {
    if rows[0].len() == 1 {
        assert!(rows.iter().all(|row| row[0] == rows[0][0]), "two values for one point");
        return Node::Value(rows[0][0]);
    }
    let mut ordinates: Vec<f64> = rows.iter().map(|row| row[0]).collect();
    ordinates.sort_by(f64::total_cmp);
    ordinates.dedup();
    let lines = ordinates.into_iter().map(|t| {
        let line: Vec<Vec<f64>> =
            rows.iter().filter(|row| row[0] == t).map(|row| row[1..].to_vec()).collect();
        (t, tree(&line))
    });
    Node::Lines(lines.collect())
}

/// What the function has for the inputs `x`, or that it is asked for a point beyond an
/// end that has `E`
fn look_up(node: &Node, x: &[D], ctrl: &[Ctrl]) -> std::result::Result<D, String> {
    let lines = match node {
        Node::Value(v) => return Ok(D::from(*v)),
        Node::Lines(lines) => lines,
    };
    let (x0, c) = (x[0], ctrl[0]);
    let n = lines.len();
    let t = |j: usize| lines[j].0;
    let at = |j: usize| look_up(&lines[j].1, &x[1..], &ctrl[1..]);
    let (below, above) = (x0.v < t(0), x0.v > t(n - 1));
    if (below && c.low == Extrap::Error) || (above && c.high == Extrap::Error) {
        return Err(format!("{} is beyond the samples {}..{}", x0.v, t(0), t(n - 1)));
    }
    // "The constant extrapolation method returns the table endpoint value."
    if below && c.low == Extrap::Constant {
        return at(0);
    }
    if above && c.high == Extrap::Constant {
        return at(n - 1);
    }
    // the two isolines around the input, beyond an end the two at that end; on a sample
    // the one above it is the second
    let j = if below { 0 } else { (0..n - 1).rev().find(|&j| t(j) <= x0.v).unwrap() };
    let h = t(j + 1) - t(j);
    match c.interp {
        // "The closest point lookup algorithm returns the closest point in the specified
        // dimension. When the lookup ordinate is equidistant from two bracketing samples
        // the function snaps away from zero."
        Interp::Closest => {
            let mut closest = 0;
            for j in 1..n {
                let (new, old) = ((x0.v - t(j)).abs(), (x0.v - t(closest)).abs());
                if new < old || (new == old && t(j).abs() >= t(closest).abs()) {
                    closest = j;
                }
            }
            at(closest)
        }
        // "Linear extrapolation extends linearly to the requested point from the endpoint
        // using a slope consistent with the selected interpolation method."
        Interp::Linear => {
            let (low, high) = (at(j)?, at(j + 1)?);
            Ok(low + (high - low) * ((x0 - t(j)) / h))
        }
        // A parabola between two samples, with the slopes of [`slopes`] at them
        Interp::Quadratic => {
            let ts: Vec<f64> = (0..n).map(t).collect();
            let v: Vec<D> = (0..n).map(at).collect::<std::result::Result<_, _>>()?;
            let z = slopes(&ts, &v, c);
            if below {
                return Ok(v[0] + z[0] * (x0 - ts[0]));
            }
            if above {
                return Ok(v[n - 1] + z[n - 1] * (x0 - ts[n - 1]));
            }
            let u = x0 - ts[j];
            Ok(v[j] + z[j] * u + (z[j + 1] - z[j]) * (u * u) / (2.0 * h))
        }
        Interp::Cubic => {
            let ts: Vec<f64> = (0..n).map(t).collect();
            let v: Vec<D> = (0..n).map(at).collect::<std::result::Result<_, _>>()?;
            let m = second_derivatives(&ts, &v, c);
            let chord = (v[j + 1] - v[j]) / h;
            if below {
                let slope = chord - (m[0] * 2.0 + m[1]) * (h / 6.0);
                return Ok(v[0] + slope * (x0 - ts[0]));
            }
            if above {
                let slope = chord + (m[n - 2] + m[n - 1] * 2.0) * (h / 6.0);
                return Ok(v[n - 1] + slope * (x0 - ts[n - 1]));
            }
            let (wa, wb) = ((x0 * -1.0 - (-ts[j + 1])) / h, (x0 - ts[j]) / h);
            let cube = |w: D| w * w * w - w;
            Ok(v[j] * wa + v[j + 1] * wb + (m[j] * cube(wa) + m[j + 1] * cube(wb)) * (h * h / 6.0))
        }
    }
}

/// The second derivatives of the cubic spline through `(t, v)` at the samples, from the
/// whole system of equations: "If the user selects linear extrapolation this leads to a
/// natural spline. If constant extrapolation is specified the end point derivative is set
/// to zero thus avoiding a discontinuity in the first order derivative at that end point."
fn second_derivatives(t: &[f64], v: &[D], c: Ctrl) -> Vec<D> {
    let n = t.len();
    let h = |j: usize| t[j + 1] - t[j];
    let chord = |j: usize| (v[j + 1] - v[j]) / h(j);
    let mut a = vec![vec![0.0; n]; n];
    let mut r = vec![D::from(0.0); n];
    for j in 1..n - 1 {
        a[j][j - 1] = h(j - 1) / 6.0;
        a[j][j] = (h(j - 1) + h(j)) / 3.0;
        a[j][j + 1] = h(j) / 6.0;
        r[j] = chord(j) - chord(j - 1);
    }
    if c.low == Extrap::Constant {
        a[0][0] = h(0) / 3.0;
        a[0][1] = h(0) / 6.0;
        r[0] = chord(0);
    } else {
        a[0][0] = 1.0;
    }
    if c.high == Extrap::Constant {
        a[n - 1][n - 2] = h(n - 2) / 6.0;
        a[n - 1][n - 1] = h(n - 2) / 3.0;
        r[n - 1] = chord(n - 2) * -1.0;
    } else {
        a[n - 1][n - 1] = 1.0;
    }
    solve(a, r)
}

/// The solution of the system with the matrix `a` and the right-hand side `r`:
/// elimination with the largest element of the column as the pivot
fn solve(mut a: Vec<Vec<f64>>, mut r: Vec<D>) -> Vec<D> {
    let n = r.len();
    for col in 0..n {
        let pivot = (col..n).max_by(|&i, &k| a[i][col].abs().total_cmp(&a[k][col].abs())).unwrap();
        a.swap(col, pivot);
        r.swap(col, pivot);
        for row in col + 1..n {
            let f = a[row][col] / a[col][col];
            if f != 0.0 {
                for k in col..n {
                    a[row][k] -= f * a[col][k];
                }
                r[row] = r[row] - r[col] * f;
            }
        }
    }
    let mut m = vec![D::from(0.0); n];
    for row in (0..n).rev() {
        let mut sum = r[row];
        for k in row + 1..n {
            sum = sum - m[k] * a[row][k];
        }
        m[row] = sum / a[row][row];
    }
    m
}

/// The slopes at the samples of the quadratic spline through `(t, v)`: a parabola between
/// two samples, and the parabolas of two pieces have the same slope where they meet. That
/// is one equation for each piece, the mean of the slopes at its ends is the slope of its
/// chord, and leaves one slope free. "Again one should attempt to avoid end point
/// discontinuities, though it is not always possible in this case.":
/// - an end with `C` has no slope, as for the cubic spline ("If constant extrapolation is
///   specified the end point derivative is set to zero");
/// - of two ends with `C` both cannot have none: the sum of the squares of the two slopes
///   is the least that it can be;
/// - without an end with `C` the spline is the one that bends least: the integral of the
///   square of its second derivative is the least that it can be, as it is for the
///   natural cubic spline among all functions.
///
/// The least of a sum of squares is where its derivative by the free slope is zero. A
/// change of the first slope by one changes the slope at the sample j by (-1)^j, so that
/// is one more linear equation, and the system is solved as a whole.
fn slopes(t: &[f64], v: &[D], c: Ctrl) -> Vec<D> {
    let n = t.len();
    let h = |j: usize| t[j + 1] - t[j];
    let sign = |j: usize| if j % 2 == 0 { 1.0 } else { -1.0 };
    let mut a = vec![vec![0.0; n]; n];
    let mut r = vec![D::from(0.0); n];
    for j in 0..n - 1 {
        a[j][j] = 0.5;
        a[j][j + 1] = 0.5;
        r[j] = (v[j + 1] - v[j]) / h(j);
    }
    let (low, high) = (c.low == Extrap::Constant, c.high == Extrap::Constant);
    if low || high {
        // z[0] = 0, z[n - 1] = 0, or z[0] + (-1)^(n - 1) z[n - 1] = 0
        if low {
            a[n - 1][0] = 1.0;
        }
        if high {
            a[n - 1][n - 1] += if low { sign(n - 1) } else { 1.0 };
        }
    } else {
        // the sum over the pieces of (-1)^j (z[j + 1] - z[j]) / h[j] is zero
        for j in 0..n - 1 {
            a[n - 1][j + 1] += sign(j) / h(j);
            a[n - 1][j] -= sign(j) / h(j);
        }
    }
    let z = solve(a, r);

    // What is the least is the least: the other splines through the samples have the
    // slopes z[j] + (-1)^j e, and more of what is kept small
    let kept_small = |e: f64| -> f64 {
        let at = |j: usize| z[j].v + sign(j) * e;
        if low && high {
            at(0) * at(0) + at(n - 1) * at(n - 1)
        } else {
            (0..n - 1).map(|j| (at(j + 1) - at(j)).powi(2) / h(j)).sum()
        }
    };
    if low == high {
        let e = 1e-3 * (1.0 + z.iter().map(|z| z.v.abs()).fold(0.0, f64::max));
        assert!(
            kept_small(0.0) < kept_small(e) && kept_small(0.0) < kept_small(-e),
            "the slopes {:?} are not those of the least: {} against {} and {}",
            z.iter().map(|z| z.v).collect::<Vec<_>>(),
            kept_small(0.0),
            kept_small(e),
            kept_small(-e)
        );
    }
    z
}

// ------------------------------------------------------------------------------------------
// the modules
// ------------------------------------------------------------------------------------------

/// `tm(a, b, c)` with the declarations and the statements that give `y` its value: `y`
/// flows from b to c
fn src(decls: &str, stmts: &str) -> String {
    format!(
        r#"`include "disciplines.vams"
module tm(a, b, c);
    inout a, b, c;
    electrical a, b, c;
    (* desc = "y" *) real y;
    integer i;
    {decls}
    analog begin
        y = 0.0;
        {stmts}
        I(b, c) <+ y;
    end
endmodule
"#
    )
}

/// An input of the function: the expression of the module, and what it is here
type Input = (&'static str, fn(D, D, D) -> D);

const IN_A: Input = ("V(a)", |a, _, _| a);
const IN_B: Input = ("V(b)", |_, b, _| b);
const IN_C: Input = ("V(c)", |_, _, c| c);
/// A difference of two potentials, of which one counts half
const IN_BC: Input = ("(V(b) - 0.5 * V(c))", |_, b, c| b - c * 0.5);
/// A product of two potentials
const IN_AC: Input = ("(V(a) * V(c))", |a, _, c| a * c);

/// A real number as the module writes it
fn real(v: f64) -> String {
    format!("({v:?})")
}

/// The column `col` of the samples as an assignment pattern
fn pattern(rows: &[Vec<f64>], col: usize) -> String {
    let vals: Vec<String> = rows.iter().map(|row| real(row[col])).collect();
    format!("'{{{}}}", vals.join(", "))
}

/// The call of the function with the samples as assignment patterns
fn call(inputs: &[Input], rows: &[Vec<f64>], ctrl: Option<&str>) -> String {
    let mut args: Vec<String> = inputs.iter().map(|input| input.0.to_owned()).collect();
    args.extend((0..rows[0].len()).map(|col| pattern(rows, col)));
    if let Some(ctrl) = ctrl {
        args.push(format!("{ctrl:?}"));
    }
    format!("$table_model({})", args.join(", "))
}

/// The value of `y` for the potentials of a, b and c, or the reason of a fatal error
type Value = Box<dyn Fn(D, D, D) -> std::result::Result<D, String>>;

/// What the look-up of this file has for the same inputs, samples and control string
fn expected(inputs: &[Input], rows: &[Vec<f64>], ctrl: Option<&str>) -> Value {
    let inputs: Vec<fn(D, D, D) -> D> = inputs.iter().map(|input| input.1).collect();
    let ctrl = controls(ctrl.unwrap_or(""), inputs.len());
    let tree = tree(rows);
    Box::new(move |a, b, c| {
        let x: Vec<D> = inputs.iter().map(|input| input(a, b, c)).collect();
        look_up(&tree, &x, &ctrl)
    })
}

struct Case {
    decls: String,
    stmts: String,
    value: Value,
}

/// `y = $table_model(...)` with the samples as assignment patterns
fn case(inputs: &[Input], rows: &[Vec<f64>], ctrl: Option<&str>) -> Case {
    Case {
        decls: String::new(),
        stmts: format!("y = {};", call(inputs, rows, ctrl)),
        value: expected(inputs, rows, ctrl),
    }
}

/// What the module has for one set of potentials: `y`, the flow into b and into c, their
/// derivatives by the potentials of a, b and c, whether the evaluation ended with a fatal
/// error, and what the module then said
struct Outcome {
    y: f64,
    flow: [f64; 2],
    jacobian: [[f64; 3]; 2],
    fatal: bool,
    said: Vec<String>,
}

fn evaluate_instance(
    desc: &'static OsdiDescriptor,
    model: &OsdiModel,
    instance: &mut OsdiInstance,
    v: [f64; 3],
) -> Result<Outcome> {
    let mut sim = instance.mock_simulation(model, desc.num_terminals, T)?;
    evaluate_again(desc, model, instance, &mut sim, v, true)
}

/// An evaluation of an instance that is set up; `first` makes it the one of the initial
/// step
fn evaluate_again(
    desc: &'static OsdiDescriptor,
    model: &OsdiModel,
    instance: &OsdiInstance,
    sim: &mut crate::mock_sim::MockSimulation,
    v: [f64; 3],
    first: bool,
) -> Result<Outcome> {
    for (node, v) in ["a", "b", "c"].into_iter().zip(v) {
        sim.set_voltage(node, v);
    }
    // a load adds to what the simulation has
    sim.clear();
    record_log();
    let mut flags = EvalFlags::ANALYSIS_DC | EvalFlags::CALC_OP;
    if first {
        flags |= EvalFlags::INITIAL_STEP;
    }
    let ret = instance.eval(model, sim, flags);
    let said: Vec<String> = take_log()
        .into_iter()
        .filter(|msg| msg.lvl & 7 == LOG_LVL_FATAL)
        .map(|msg| msg.msg)
        .collect();
    instance.load_dae(model, sim);
    let entry = |row: &str, col: &str| sim.read_jacobian_entry(row, col).map_or(0.0, |e| e.0);
    Ok(Outcome {
        y: instance.real_opvar(model, desc.opvar_id("y")),
        flow: [sim.read_residual("b").0, sim.read_residual("c").0],
        jacobian: ["b", "c"].map(|row| ["a", "b", "c"].map(|col| entry(row, col))),
        fatal: ret.contains(EvalRetFlags::EVAL_RET_FLAG_FATAL),
        said,
    })
}

fn evaluate(desc: &'static OsdiDescriptor, v: [f64; 3]) -> Result<Outcome> {
    let model = desc.new_model();
    model.process_params()?;
    let mut instance = model.new_instance();
    evaluate_instance(desc, &model, &mut instance, v)
}

/// `got` is `exp` within the relative tolerance `tol`, which is absolute below `floor`
fn close(got: f64, exp: f64, tol: f64, floor: f64) -> bool {
    (got - exp).abs() <= tol * exp.abs().max(floor)
}

fn compile(test: &str, k: usize, compact: bool, src: &str) -> Option<&'static OsdiDescriptor> {
    let root_file = Utf8PathBuf::try_from(std::env::temp_dir())
        .unwrap()
        .join(format!("openvaf_table_model_{test}_{compact}_{k}.va"));
    std::fs::write(&root_file, src).unwrap();
    let libs = catch_unwind(AssertUnwindSafe(|| compile_and_load_modules(&root_file, compact)));
    libs.ok()?.iter().find(|desc| unsafe { osdi_str(desc.name) } == "tm")
}

/// The relative tolerances of the value and of a derivative, and the sizes of each below
/// which the tolerance is absolute
#[derive(Clone, Copy)]
struct Tol {
    rel: (f64, f64),
    floors: (f64, f64),
}

/// For values of the size of one. The value and the derivatives are computed in another
/// order than here, a spline by another solution of its equations.
const TOL: Tol = Tol { rel: (1e-12, 1e-10), floors: (1e-2, 1e-2) };

/// What differs between `at` and the expected value `exp` with its derivatives
fn compare(what: &str, at: &Outcome, exp: std::result::Result<D, String>, tol: Tol) -> Vec<String> {
    let mut differences = Vec::new();
    let exp = match exp {
        Ok(exp) => exp,
        Err(reason) => {
            if !at.fatal || at.said.len() != 1 || !at.said[0].contains("$table_model") {
                differences.push(format!(
                    "{what}: expected a fatal error ({reason}); fatal {}, said {:?}",
                    at.fatal, at.said
                ));
            }
            return differences;
        }
    };
    if at.fatal || !at.said.is_empty() {
        differences.push(format!("{what}: fatal {}, said {:?}", at.fatal, at.said));
        return differences;
    }
    if !close(at.y, exp.v, tol.rel.0, tol.floors.0) {
        differences.push(format!("{what}: y is {}, expected {}", at.y, exp.v));
        return differences;
    }
    if at.flow[0] != at.y || at.flow[1] != -at.y {
        differences.push(format!("{what}: the flows are {:?}, y is {}", at.flow, at.y));
        return differences;
    }
    for (col, name) in ["a", "b", "c"].into_iter().enumerate() {
        let (got, at_c) = (at.jacobian[0][col], at.jacobian[1][col]);
        if !close(got, exp.d[col], tol.rel.1, tol.floors.1) || at_c != -got {
            differences.push(format!(
                "{what}: the derivative of the flow by {name} is {got} at b and {at_c} at c, \
                 expected {}",
                exp.d[col]
            ));
        }
    }
    differences
}

/// Compiles the module of each case, with `-s` and without, and compares for every set of
/// potentials; the differences come back, one line each.
fn differences(test: &str, cases: &[Case], points: &[[f64; 3]], tol: Tol) -> Result<Vec<String>> {
    Ok(differences_and_modules(test, cases, points, tol)?.0)
}

/// The modules that [`differences`] compiled, by `compact` and the number of the case; a
/// case that does not compile has none
type Modules = std::collections::BTreeMap<(bool, usize), &'static OsdiDescriptor>;

/// [`differences`], and the module of each case, for the further checks of a test on the
/// same rows: a row is compiled once in a mode
fn differences_and_modules(
    test: &str,
    cases: &[Case],
    points: &[[f64; 3]],
    tol: Tol,
) -> Result<(Vec<String>, Modules)> {
    let mut differences: Vec<String> = Vec::new();
    let mut modules = Modules::new();
    for compact in [true, false] {
        for (k, case) in cases.iter().enumerate() {
            let stmts = &case.stmts;
            let Some(desc) = compile(test, k, compact, &src(&case.decls, stmts)) else {
                differences.push(format!("compact={compact} {stmts}: does not compile"));
                continue;
            };
            modules.insert((compact, k), desc);
            for &v in points {
                let what = format!("compact={compact} {stmts} at {v:?}");
                let at = evaluate(desc, v)?;
                let exp = (case.value)(D::var(v[A], A), D::var(v[B], B), D::var(v[C], C));
                differences.extend(compare(&what, &at, exp, tol));
            }
        }
    }
    Ok((differences, modules))
}

fn check(test: &str, cases: &[Case], points: &[[f64; 3]]) -> Result<()> {
    check_and_keep(test, cases, points).map(|_| ())
}

/// [`check`], and the modules that it compiled ([`differences_and_modules`])
fn check_and_keep(test: &str, cases: &[Case], points: &[[f64; 3]]) -> Result<Modules> {
    let (differences, modules) = differences_and_modules(test, cases, points, TOL)?;
    assert!(
        differences.is_empty(),
        "{} differences:\n{}",
        differences.len(),
        differences.join("\n")
    );
    Ok(modules)
}

/// The potentials `(a, 0.5, -0.25)` for each `a`
fn along_a(a: &[f64]) -> Vec<[f64; 3]> {
    a.iter().map(|&a| [a, 0.5, -0.25]).collect()
}

// ------------------------------------------------------------------------------------------
// the samples
// ------------------------------------------------------------------------------------------

/// Six samples of one input, not evenly spaced, with a value that goes up and down
fn one_input_rows() -> Vec<Vec<f64>> {
    [(-2.0, 3.0), (-1.0, -1.0), (0.0, 0.5), (1.0, 2.0), (2.5, 1.0), (4.0, 6.0)]
        .into_iter()
        .map(|(x, f)| vec![x, f])
        .collect()
}

/// The inputs for [`one_input_rows`]: beyond both ends, on samples, half way between two
/// samples on either side of zero, and in between
const ONE_INPUT_AT: [f64; 17] = [
    -5.5, -2.0625, -2.0, -1.5, -1.25, -1.0, -0.5, -0.125, 0.0, 0.5, 0.75, 1.0, 1.75, 2.5, 3.875,
    4.0, 9.25,
];

/// "f(x,y)=0.5x + y", "there are three isolines for values of y 0.0, 0.5 and 1.0; x is
/// sampled at various points on each of the three isolines": the samples of the example of
/// 9.21.1 as y, x and f(x,y), with the value of `f` at each
fn isolines_of_the_standard(f: fn(f64, f64) -> f64) -> Vec<Vec<f64>> {
    let points = [
        (0.0, 1.0),
        (0.0, 2.0),
        (0.0, 3.0),
        (0.0, 4.0),
        (0.0, 5.0),
        (0.0, 6.0),
        (0.5, 1.0),
        (0.5, 3.0),
        (0.5, 5.0),
        (1.0, 1.0),
        (1.0, 2.0),
        (1.0, 4.0),
    ];
    points.into_iter().map(|(y, x)| vec![y, x, f(x, y)]).collect()
}

/// A function of two inputs that is no polynomial
fn hill(x: f64, y: f64) -> f64 {
    (0.7 * x).sin() * (1.0 + y * y) + 0.25 * x * y
}

/// The potentials for two inputs: within the samples, on isolines, beyond the samples in
/// each direction and in both
fn two_input_points() -> Vec<[f64; 3]> {
    let mut points = Vec::new();
    for a in [-1.5, 0.0, 1.0, 1.75, 2.0, 3.25, 4.5, 6.0, 8.5] {
        for b in [-0.75, 0.0, 0.125, 0.25, 0.5, 0.875, 1.0, 1.625] {
            points.push([a, b, 0.5]);
        }
    }
    points
}

// ------------------------------------------------------------------------------------------
// the tests
// ------------------------------------------------------------------------------------------

/// One input: every way to interpolate with every way to go on beyond the ends
pub fn one_input() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }
    let rows = one_input_rows();
    let mut cases = vec![case(&[IN_A], &rows, None)];
    for ctrl in [
        "", "1", "1L", "1C", "1CL", "1LC", "1LL", "1CC", "L", "C", "CL", "LC", "D", "DL", "DC",
        "DCL", "3", "3L", "3C", "3CL", "3LC", "1;1", "3C;1",
    ] {
        cases.push(case(&[IN_A], &rows, Some(ctrl)));
    }
    // an input that is made of two potentials, and one that is a product
    cases.push(case(&[IN_BC], &rows, Some("3")));
    cases.push(case(&[IN_AC], &rows, Some("1")));
    cases.push(case(&[IN_AC], &rows, Some("3CL")));
    check("one_input", &cases, &along_a(&ONE_INPUT_AT))?;

    // the spline through (0, 0), (1, 1) and (2, 0) with natural ends is 11/16 at 0.5 and
    // has the slope 3/2 at 0, and a straight line beyond the ends
    let hat = [vec![0.0, 0.0], vec![1.0, 1.0], vec![2.0, 0.0]];
    let desc = compile(
        "one_input_hat",
        0,
        true,
        &src("", &format!("y = {};", call(&[IN_A], &hat, Some("3")))),
    );
    let desc = desc.expect("the module of the spline compiles");
    for (a, y, slope) in [(0.5, 0.6875, 1.125), (0.0, 0.0, 1.5), (-2.0, -3.0, 1.5), (1.0, 1.0, 0.0)]
    {
        let at = evaluate(desc, [a, 0.0, 0.0])?;
        assert!(
            close(at.y, y, 1e-14, 1.0) && close(at.jacobian[0][A], slope, 1e-14, 1.0),
            "the natural spline at {a}: {} with the slope {}, expected {y} and {slope}",
            at.y,
            at.jacobian[0][A]
        );
    }

    // "When the lookup ordinate is equidistant from two bracketing samples the function
    // snaps away from zero.": to 3 between 1 and 3. Between -1 and 1 neither is farther
    // from zero, and it is the upper one.
    let stmts = "y = $table_model(V(a), '{-1.0, 1.0, 3.0}, '{5.0, 7.0, 9.0}, \"D\");";
    let desc = compile("one_input_tie", 0, true, &src("", stmts)).expect("the module compiles");
    for (a, y) in [(0.0, 7.0), (-0.25, 5.0), (0.25, 7.0), (2.0, 9.0), (1.75, 7.0)] {
        let at = evaluate(desc, [a, 0.0, 0.0])?;
        assert!(
            at.y == y && at.jacobian[0][A] == 0.0 && !at.fatal,
            "the closest sample at {a}: {} with the slope {}, expected {y} and none",
            at.y,
            at.jacobian[0][A]
        );
    }
    Ok(())
}

/// The error of an end with `E`: "With this method, an extrapolation error is reported if
/// the $table_model function is requested to evaluate a point beyond the interpolation
/// region.", "Error extrapolation results in a fatal error being raised."
pub fn error_ends() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }
    let rows = one_input_rows();
    let cases: Vec<Case> = ["1E", "1EL", "1LE", "1CE", "3E", "3EC", "3LE", "DE", "DEC", "E", "EL"]
        .into_iter()
        .map(|ctrl| case(&[IN_A], &rows, Some(ctrl)))
        .collect();
    check("error_ends", &cases, &along_a(&ONE_INPUT_AT))?;

    // an end with E of an isoline that the look-up does not use is no error: of the inner
    // input only the two isolines around the outer one are asked, of a spline all are
    let rows = isolines_of_the_standard(hill);
    let cases = [
        case(&[IN_B, IN_A], &rows, Some("1,1E")),
        case(&[IN_B, IN_A], &rows, Some("D,3E")),
        case(&[IN_B, IN_A], &rows, Some("3,1E")),
        case(&[IN_B, IN_A], &rows, Some("1E,3")),
        case(&[IN_B, IN_A], &rows, Some("1CE,1E")),
        case(&[IN_B, IN_A], &rows, Some("3C,1E")),
    ];
    check("error_ends_two", &cases, &two_input_points())
}

/// Two inputs with isolines of different samples: the example of the standard, which the
/// default control reproduces exactly, and a function that is no polynomial with the ways
/// to interpolate mixed
pub fn two_inputs() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }
    let plane = isolines_of_the_standard(|x, y| 0.5 * x + y);
    let cases = [
        case(&[IN_B, IN_A], &plane, None),
        case(&[IN_B, IN_A], &plane, Some("1L,1L")),
        case(&[IN_B, IN_A], &plane, Some("3,3")),
    ];
    let modules = check_and_keep("two_inputs_plane", &cases, &two_input_points())?;
    // "f(x,y)=0.5x + y": a plane is what linear interpolation and a natural spline give
    // back, also beyond the samples
    for (k, case) in cases.iter().enumerate() {
        let desc = modules[&(true, k)];
        for v in two_input_points() {
            let at = evaluate(desc, v)?;
            let plane = 0.5 * v[A] + v[B];
            assert!(
                close(at.y, plane, 1e-13, 1.0)
                    && close(at.jacobian[0][A], 0.5, 1e-13, 1.0)
                    && close(at.jacobian[0][B], 1.0, 1e-13, 1.0),
                "{} at {v:?}: {} with the slopes {:?}, expected {plane}, 0.5 and 1",
                case.stmts,
                at.y,
                at.jacobian[0]
            );
        }
    }

    let rows = isolines_of_the_standard(hill);
    let mut cases = Vec::new();
    for ctrl in [
        "1,1",
        "1,3",
        "3,1",
        "3,3",
        "D,1",
        "1,D",
        "D,3",
        "3,D",
        "D,D",
        "3C,3L",
        "3CL,1LC",
        "C,",
        ",C",
        ",",
        "1LC,3CL;1",
        "3LC,3C",
        "DC,1C",
    ] {
        cases.push(case(&[IN_B, IN_A], &rows, Some(ctrl)));
    }
    // inputs that share a potential
    cases.push(case(&[IN_BC, IN_AC], &rows, Some("3,3")));
    cases.push(case(&[IN_AC, IN_A], &rows, Some("1,3C")));
    check("two_inputs", &cases, &two_input_points())
}

/// Three inputs, with isolines of two to four samples
pub fn three_inputs() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }
    let f = |z: f64, y: f64, x: f64| (0.4 * x).cos() * (1.0 + 0.5 * y) + z * z * x - 0.3 * z * y;
    let mut rows = Vec::new();
    for (z, ys) in
        [(-1.0, vec![0.0, 1.0, 2.0]), (0.5, vec![-0.5, 1.5]), (2.0, vec![0.0, 0.75, 1.0])]
    {
        for (k, y) in ys.into_iter().enumerate() {
            let xs: &[f64] = if k % 2 == 0 { &[-1.0, 0.5, 2.0, 3.0] } else { &[-0.5, 1.0, 2.5] };
            for &x in xs {
                rows.push(vec![z, y, x, f(z, y, x)]);
            }
        }
    }
    let cases: Vec<Case> = [
        None,
        Some("1,1,1"),
        Some("3,3,3"),
        Some("3,1,3"),
        Some("1,3,1"),
        Some("D,3,1"),
        Some("1,D,3C"),
        Some("3CL,1LC,D"),
        Some("C,,3"),
    ]
    .into_iter()
    .map(|ctrl| case(&[IN_C, IN_B, IN_A], &rows, ctrl))
    .collect();
    let mut points = Vec::new();
    for a in [-2.0, -1.0, 0.25, 1.0, 2.75, 4.0] {
        for b in [-1.0, 0.0, 0.375, 1.0, 1.25, 2.5] {
            for c in [-1.5, -1.0, -0.25, 0.5, 1.25, 2.0, 3.0] {
                points.push([a, b, c]);
            }
        }
    }
    check("three_inputs", &cases, &points)
}

/// The data source: array variables, array parameters, arrays of integers, samples in
/// random order, a sample that is there twice, a column that is ignored
pub fn data_sources() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }
    let rows = one_input_rows();
    let n = rows.len();
    let xs = pattern(&rows, 0);
    let fs = pattern(&rows, 1);
    let assign: String = rows
        .iter()
        .enumerate()
        .map(|(k, row)| format!("xs[{k}] = {}; fs[{k}] = {};\n", real(row[0]), real(row[1])))
        .collect();
    let value = |ctrl: &'static str| expected(&[IN_A], &one_input_rows(), Some(ctrl));
    let top = n - 1;
    let mut cases = vec![
        // array variables that every evaluation assigns
        Case {
            decls: format!("real xs[0:{top}], fs[0:{top}];"),
            stmts: format!("{assign} y = $table_model(V(a), xs, fs, \"3\");"),
            value: value("3"),
        },
        // "The variables are initialized inside an initial_step block ensuring that they
        // do not change after the first call to $table_model."
        Case {
            decls: format!("real xs[0:{top}], fs[0:{top}];"),
            stmts: format!(
                "@(initial_step) begin {assign} end y = $table_model(V(a), xs, fs, \"3C\");"
            ),
            value: value("3C"),
        },
        // array parameters
        Case {
            decls: format!("parameter real xs[0:{top}] = {xs}; parameter real fs[{n}:1] = {fs};"),
            stmts: "y = $table_model(V(a), xs, fs, \"1C\");".to_owned(),
            value: value("1C"),
        },
        // one array a parameter and one an assignment pattern, and the other way round
        Case {
            decls: format!("parameter real xs[0:{top}] = {xs};"),
            stmts: format!("y = $table_model(V(a), xs, {fs}, \"D\");"),
            value: value("D"),
        },
        Case {
            decls: format!("real fs[0:{top}];"),
            stmts: format!("fs = {fs}; y = $table_model(V(a), {xs}, fs);"),
            value: value(""),
        },
        // a call in a loop, and two calls with the same arrays
        Case {
            decls: format!("parameter real xs[0:{top}] = {xs}; parameter real fs[0:{top}] = {fs};"),
            stmts: "for (i = 0; i < 3; i = i + 1) y = y + $table_model(V(a), xs, fs, \"3\") / 3.0;"
                .to_owned(),
            value: {
                let value = value("3");
                Box::new(move |a, b, c| {
                    let third = value(a, b, c)? / 3.0;
                    Ok(D::from(0.0) + third + third + third)
                })
            },
        },
        Case {
            decls: format!("parameter real xs[0:{top}] = {xs}; parameter real fs[0:{top}] = {fs};"),
            stmts: "y = $table_model(V(a), xs, fs, \"3\") - $table_model(V(a), xs, fs, \"1C\");"
                .to_owned(),
            value: {
                let (cubic, linear) = (value("3"), value("1C"));
                Box::new(move |a, b, c| Ok(cubic(a, b, c)? - linear(a, b, c)?))
            },
        },
        // a call in an analog function, which has the arrays as arguments
        Case {
            decls: format!(
                "parameter real xs[0:{top}] = {xs}; parameter real fs[0:{top}] = {fs};
                analog function real look;
                    input x, t, f;
                    real x, t[0:{top}], f[0:{top}];
                    look = $table_model(x, t, f, \"3L\");
                endfunction"
            ),
            stmts: "y = look(V(a), xs, fs);".to_owned(),
            value: value("3L"),
        },
    ];

    // "Arrays may be specified directly via the concatenation operator": braces without
    // the apostrophe of an assignment pattern
    cases.push(Case {
        decls: String::new(),
        stmts: format!("y = $table_model(V(a), {}, {}, \"3L\");", &xs[1..], &fs[1..]),
        value: value("3L"),
    });
    // a call that an evaluation does not always reach, and one in a statement of an event
    cases.push(Case {
        decls: format!("parameter real xs[0:{top}] = {xs}; parameter real fs[0:{top}] = {fs};"),
        stmts: "if (V(a) > 0.25) y = $table_model(V(a), xs, fs, \"3\");
            else y = 2.0 * $table_model(V(a), xs, fs, \"1\");"
            .to_owned(),
        value: {
            let (cubic, linear) = (value("3"), value("1"));
            Box::new(
                move |a, b, c| {
                    if a.v > 0.25 {
                        cubic(a, b, c)
                    } else {
                        Ok(linear(a, b, c)? * 2.0)
                    }
                },
            )
        },
    });
    // a function that is called twice: each call has its own samples
    cases.push(Case {
        decls: format!(
            "parameter real xs[0:{top}] = {xs}; parameter real fs[0:{top}] = {fs};
            real gs[0:{top}];
            analog function real look;
                input x, t, f;
                real x, t[0:{top}], f[0:{top}];
                look = $table_model(x, t, f, \"1C\");
            endfunction"
        ),
        stmts: format!(
            "for (i = 0; i <= {top}; i = i + 1) gs[i] = 3.0 - 0.5 * fs[i];
            y = look(V(a), xs, fs) + look(V(a), xs, gs);"
        ),
        value: {
            let fs = value("1C");
            let rows: Vec<Vec<f64>> =
                one_input_rows().into_iter().map(|row| vec![row[0], 3.0 - 0.5 * row[1]]).collect();
            let gs = expected(&[IN_A], &rows, Some("1C"));
            Box::new(move |a, b, c| Ok(fs(a, b, c)? + gs(a, b, c)?))
        },
    });

    // samples in another order, with one of them twice: "the duplicates shall be ignored"
    let mut shuffled = one_input_rows();
    shuffled.swap(0, 4);
    shuffled.swap(1, 5);
    shuffled.swap(2, 3);
    shuffled.push(shuffled[1].clone());
    shuffled.insert(2, shuffled[4].clone());
    cases.push(Case {
        decls: String::new(),
        stmts: format!("y = {};", call(&[IN_A], &shuffled, Some("3CL"))),
        value: value("3CL"),
    });

    // arrays of integers: "The numbers shall be real or integer."
    let whole = [vec![-3.0, 4.0], vec![-1.0, -2.0], vec![2.0, 7.0], vec![5.0, 1.0]];
    let ints = |col: usize| {
        let vals: Vec<String> = whole.iter().map(|row| format!("({})", row[col] as i64)).collect();
        format!("'{{{}}}", vals.join(", "))
    };
    cases.push(Case {
        decls: format!("parameter integer xs[0:3] = {}; integer fs[0:3];", ints(0)),
        stmts: format!("fs = {}; y = $table_model(V(a), xs, fs, \"3\");", ints(1)),
        value: expected(&[IN_A], &whole, Some("3")),
    });

    // "A column in the data source may also be marked as ignore."
    cases.push(Case {
        decls: format!("parameter real xs[0:{top}] = {xs}; parameter real fs[0:{top}] = {fs};"),
        stmts: "y = $table_model(V(a), fs, xs, fs, \"I,3\");".to_owned(),
        value: value("3"),
    });
    let two = isolines_of_the_standard(hill);
    cases.push(Case {
        decls: String::new(),
        stmts: format!(
            "y = $table_model(V(b), V(a), {}, {}, {}, {}, {}, \"1C,I,3,I\");",
            pattern(&two, 0),
            pattern(&two, 2),
            pattern(&two, 1),
            pattern(&two, 0),
            pattern(&two, 2)
        ),
        value: expected(&[IN_B, IN_A], &two, Some("1C,3")),
    });
    check("data_sources", &cases, &along_a(&ONE_INPUT_AT))?;
    check("data_sources_b", &cases[cases.len() - 1..], &two_input_points())?;

    // a call in a loop is looked up once for each turn, with the input of that turn
    let turn = value("3");
    let in_a_loop = [Case {
        decls: format!("parameter real xs[0:{top}] = {xs}; parameter real fs[0:{top}] = {fs};"),
        stmts:
            "for (i = 0; i < 3; i = i + 1) y = y + $table_model(V(a) + 0.75 * i, xs, fs, \"3\");"
                .to_owned(),
        value: Box::new(move |a, b, c| {
            let mut sum = D::from(0.0);
            for i in 0..3 {
                sum = sum + turn(a + D::from(0.75 * i as f64), b, c)?;
            }
            Ok(sum)
        }),
    }];
    check("data_sources_loop", &in_a_loop, &along_a(&ONE_INPUT_AT))
}

/// "The state of the data source is captured on the first call to the table model
/// function. Any change after this point is ignored."
pub fn captured_once() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }
    // the value of the middle sample is the potential of c
    let decls = "real xs[0:2], fs[0:2];";
    let stmts = "xs = '{0.0, 1.0, 2.0}; fs[0] = 0.0; fs[1] = V(c); fs[2] = 4.0;
        y = $table_model(V(a), xs, fs);";
    for compact in [true, false] {
        let desc = compile("captured_once", 0, compact, &src(decls, stmts)).expect("compiles");
        let model = desc.new_model();
        model.process_params()?;
        let mut instance = model.new_instance();
        let mut sim = instance.mock_simulation(&model, desc.num_terminals, T)?;
        // y, its derivative by the potential of a, and that nothing else is in order
        type Sim = crate::mock_sim::MockSimulation;
        let y = |instance: &OsdiInstance, sim: &mut Sim, a: f64, c: f64| -> Result<_> {
            let at = evaluate_again(desc, &model, instance, sim, [a, 0.0, c], false)?;
            Ok(([at.y, at.jacobian[0][A]], at.jacobian[0][C] == 0.0 && !at.fatal))
        };
        // the first call has the samples (0, 0), (1, 1) and (2, 4)
        assert_eq!(y(&instance, &mut sim, 0.5, 1.0)?, ([0.5, 1.0], true), "compact={compact}");
        // and every later one too, whatever the potential of c
        assert_eq!(y(&instance, &mut sim, 0.5, 3.0)?, ([0.5, 1.0], true), "compact={compact}");
        assert_eq!(y(&instance, &mut sim, 1.5, -7.0)?, ([2.5, 3.0], true), "compact={compact}");
        // another instance of the model has its own samples: (0, 0), (1, 3) and (2, 4)
        let mut other = model.new_instance();
        let at = evaluate_instance(desc, &model, &mut other, [0.5, 0.0, 3.0])?;
        assert_eq!((at.y, at.jacobian[0]), (1.5, [3.0, 0.0, 0.0]), "compact={compact}");
        assert_eq!(y(&instance, &mut sim, 0.5, 3.0)?, ([0.5, 1.0], true), "compact={compact}");
        // a set-up that keeps what the instance keeps between two evaluations, as one
        // for another temperature does: the samples are among that
        instance.setup_again(&model, desc.num_terminals, T + 25.0, false)?;
        assert_eq!(y(&instance, &mut sim, 0.5, 3.0)?, ([0.5, 1.0], true), "compact={compact}");
        // a set-up that starts the instance afresh: the next call is a first call
        instance.setup_again(&model, desc.num_terminals, T, true)?;
        assert_eq!(y(&instance, &mut sim, 0.5, 3.0)?, ([1.5, 3.0], true), "compact={compact}");
        assert_eq!(y(&instance, &mut sim, 0.5, 1.0)?, ([1.5, 3.0], true), "compact={compact}");

        // Six samples, of which the first four are constants and the value of the last
        // one is the potential of c: the set-up writes the constants, and one that keeps
        // the rest keeps the samples as they were captured.
        let decls = "real xs[0:5], fs[0:5];";
        let stmts = "xs = '{0.0, 1.0, 2.0, 3.0, 4.0, 5.0}; fs = '{0.0, 1.0, 2.0, 3.0, 4.0, 5.0};
            fs[5] = V(c); y = $table_model(V(a), xs, fs);";
        let desc = compile("captured_once", 1, compact, &src(decls, stmts)).expect("compiles");
        let model = desc.new_model();
        model.process_params()?;
        let mut instance = model.new_instance();
        let mut sim = instance.mock_simulation(&model, desc.num_terminals, T)?;
        let y = |instance: &OsdiInstance, sim: &mut Sim, a: f64, c: f64| -> Result<_> {
            let at = evaluate_again(desc, &model, instance, sim, [a, 0.0, c], false)?;
            Ok(([at.y, at.jacobian[0][A]], at.jacobian[0][C] == 0.0 && !at.fatal))
        };
        // the first call has (4, 4) and (5, 7)
        assert_eq!(y(&instance, &mut sim, 4.5, 7.0)?, ([5.5, 3.0], true), "compact={compact}");
        assert_eq!(y(&instance, &mut sim, 4.5, 1.0)?, ([5.5, 3.0], true), "compact={compact}");
        instance.setup_again(&model, desc.num_terminals, T + 25.0, false)?;
        assert_eq!(y(&instance, &mut sim, 4.5, 1.0)?, ([5.5, 3.0], true), "compact={compact}");
        // a set-up that starts the instance afresh: (4, 4) and (5, 9)
        instance.setup_again(&model, desc.num_terminals, T, true)?;
        assert_eq!(y(&instance, &mut sim, 4.5, 9.0)?, ([6.5, 5.0], true), "compact={compact}");
        assert_eq!(y(&instance, &mut sim, 4.5, 1.0)?, ([6.5, 5.0], true), "compact={compact}");

        // A value that is one of two constants, chosen by a potential, is a value of the
        // evaluation like the potential itself.
        let decls = "real xs[0:2], fs[0:2]; real k;";
        let stmts = "if (V(c) > 0.0) k = 3.0; else k = 1.0;
            xs = '{0.0, 1.0, 2.0}; fs[0] = 0.0; fs[1] = k; fs[2] = 4.0;
            y = $table_model(V(a), xs, fs);";
        let desc = compile("captured_once", 3, compact, &src(decls, stmts)).expect("compiles");
        let model = desc.new_model();
        model.process_params()?;
        let mut instance = model.new_instance();
        let mut sim = instance.mock_simulation(&model, desc.num_terminals, T)?;
        let y = |instance: &OsdiInstance, sim: &mut Sim, a: f64, c: f64| -> Result<_> {
            let at = evaluate_again(desc, &model, instance, sim, [a, 0.0, c], false)?;
            Ok(([at.y, at.jacobian[0][A]], at.jacobian[0][C] == 0.0 && !at.fatal))
        };
        assert_eq!(y(&instance, &mut sim, 0.5, -1.0)?, ([0.5, 1.0], true), "compact={compact}");
        assert_eq!(y(&instance, &mut sim, 0.5, 1.0)?, ([0.5, 1.0], true), "compact={compact}");
        instance.setup_again(&model, desc.num_terminals, T + 25.0, false)?;
        assert_eq!(y(&instance, &mut sim, 0.5, 1.0)?, ([0.5, 1.0], true), "compact={compact}");
        instance.setup_again(&model, desc.num_terminals, T, true)?;
        assert_eq!(y(&instance, &mut sim, 0.5, 1.0)?, ([1.5, 3.0], true), "compact={compact}");

        // "The variables are initialized inside an initial_step block ensuring that they
        // do not change after the first call to $table_model.": the samples are those of
        // the initial step also after a set-up that keeps the rest and that no initial
        // step follows, as one for another temperature in the middle of a sweep.
        let decls = "real xs[0:2], fs[0:2];";
        let stmts = "@(initial_step) begin xs = '{0.0, 1.0, 2.0}; fs = '{0.0, 1.0, 4.0}; end
            y = $table_model(V(a), xs, fs);";
        let desc = compile("captured_once", 2, compact, &src(decls, stmts)).expect("compiles");
        let model = desc.new_model();
        model.process_params()?;
        let mut instance = model.new_instance();
        let mut sim = instance.mock_simulation(&model, desc.num_terminals, T)?;
        let first = evaluate_again(desc, &model, &instance, &mut sim, [0.5, 0.0, 0.0], true)?;
        assert_eq!((first.y, first.jacobian[0][A], first.fatal), (0.5, 1.0, false));
        let y = |instance: &OsdiInstance, sim: &mut Sim, a: f64| -> Result<_> {
            let at = evaluate_again(desc, &model, instance, sim, [a, 0.0, 0.0], false)?;
            Ok(([at.y, at.jacobian[0][A]], !at.fatal))
        };
        assert_eq!(y(&instance, &mut sim, 1.5)?, ([2.5, 3.0], true), "compact={compact}");
        instance.setup_again(&model, desc.num_terminals, T + 25.0, false)?;
        assert_eq!(y(&instance, &mut sim, 1.5)?, ([2.5, 3.0], true), "compact={compact}");
        assert_eq!(y(&instance, &mut sim, 0.5)?, ([0.5, 1.0], true), "compact={compact}");
    }
    Ok(())
}

/// Samples that are parameters, or computed from parameters and the temperature, are
/// those of the last set-up of the instance, whether it keeps the rest or not: a parameter
/// does not change while a simulation runs, and a simulator that changes one sets the
/// instance up again.
pub fn samples_of_the_setup() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }
    let decls = "parameter real fs[0:2] = '{0.0, 1.0, 4.0}; parameter real top = 2.0;
        real xs[0:2];";
    // The values are a parameter, the inputs are made of one and of the temperature. The
    // other modules call the function under a condition on a potential, and compute the
    // inputs there: the samples are those of the set-up wherever the call stands.
    let variants = [
        "xs[0] = 0.0; xs[1] = $temperature / 300.0; xs[2] = top;
        y = $table_model(V(a), xs, fs);",
        "xs[0] = 0.0; xs[1] = $temperature / 300.0; xs[2] = top;
        if (V(c) > -1.0) y = $table_model(V(a), xs, fs);",
        "if (V(c) > -1.0) begin
            xs[0] = 0.0; xs[1] = $temperature / 300.0; xs[2] = top;
            y = $table_model(V(a), xs, fs);
        end",
        "if (V(c) > -1.0) y = $table_model(V(a), '{0.0, $temperature / 300.0, top}, fs);",
    ];
    for compact in [true, false] {
        for (k, stmts) in variants.into_iter().enumerate() {
            let which = format!("compact={compact}, module {k}");
            let desc =
                compile("samples_of_the_setup", k, compact, &src(decls, stmts)).expect("compiles");
            let model = desc.new_model();
            model.process_params()?;
            let mut instance = model.new_instance();
            let mut sim = instance.mock_simulation(&model, desc.num_terminals, T)?;
            let mut y = |instance: &OsdiInstance, a: f64| -> Result<_> {
                let at = evaluate_again(desc, &model, instance, &mut sim, [a, 0.0, 0.0], false)?;
                assert!(!at.fatal, "{which}: {:?}", at.said);
                Ok([at.y, at.jacobian[0][A]])
            };
            // (0, 0), (1, 1) and (2, 4)
            assert_eq!(y(&instance, 0.5)?, [0.5, 1.0], "{which}");
            assert_eq!(y(&instance, 1.5)?, [2.5, 3.0], "{which}");
            // other values, and a set-up that keeps the rest: (0, 0), (1, 3) and (2, 4)
            model.set_real_array_param(desc.param_id("fs"), &[0.0, 3.0, 4.0]);
            model.process_params()?;
            assert_eq!(y(&instance, 0.5)?, [0.5, 1.0], "{which}: before the set-up");
            instance.setup_again(&model, desc.num_terminals, T, false)?;
            assert_eq!(y(&instance, 0.5)?, [1.5, 3.0], "{which}");
            assert_eq!(y(&instance, 1.5)?, [3.5, 1.0], "{which}");
            // another temperature: (0, 0), (1.5, 3) and (2, 4)
            instance.setup_again(&model, desc.num_terminals, 450.0, false)?;
            assert_eq!(y(&instance, 0.75)?, [1.5, 2.0], "{which}");
            assert_eq!(y(&instance, 1.75)?, [3.5, 2.0], "{which}");
            // another end, and a set-up that starts afresh: (0, 0), (1, 3) and (3, 4)
            model.set_real_param(desc.param_id("top"), 3.0);
            model.process_params()?;
            instance.setup_again(&model, desc.num_terminals, T, true)?;
            assert_eq!(y(&instance, 2.0)?, [3.5, 0.5], "{which}");
            // samples that are no table are an error of the set-up that has them, and the
            // next one that has a table again is in order
            model.set_real_param(desc.param_id("top"), 1.0);
            model.process_params()?;
            instance.setup_again(&model, desc.num_terminals, T, false)?;
            let at = evaluate_again(desc, &model, &instance, &mut sim, [0.5, 0.0, 0.0], false)?;
            assert!(at.fatal && at.said.len() == 1, "{which}: {:?}", at.said);
            model.set_real_param(desc.param_id("top"), 2.0);
            model.process_params()?;
            instance.setup_again(&model, desc.num_terminals, T, false)?;
            let at = evaluate_again(desc, &model, &instance, &mut sim, [0.5, 0.0, 0.0], false)?;
            assert!(!at.fatal && [at.y, at.jacobian[0][A]] == [1.5, 3.0], "{which}");
        }
    }
    Ok(())
}

/// The derivative of the function by `ddx()`, and with it the derivative of a derivative in
/// the Jacobian
pub fn derivatives_of_derivatives() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }
    let rows = one_input_rows();
    let two = isolines_of_the_standard(hill);
    // (statements, the function that is differentiated, the potential of the derivative)
    let cases: Vec<(String, Value, usize)> = vec![
        (
            format!("y = ddx({}, V(a));", call(&[IN_A], &rows, Some("3"))),
            expected(&[IN_A], &rows, Some("3")),
            A,
        ),
        (
            format!("y = ddx({}, V(a));", call(&[IN_A], &rows, Some("3C"))),
            expected(&[IN_A], &rows, Some("3C")),
            A,
        ),
        (
            format!("y = ddx({}, V(a));", call(&[IN_A], &rows, Some("1"))),
            expected(&[IN_A], &rows, Some("1")),
            A,
        ),
        (
            format!("y = ddx({}, V(c));", call(&[IN_AC], &rows, Some("3"))),
            expected(&[IN_AC], &rows, Some("3")),
            C,
        ),
        (
            format!("y = ddx({}, V(b));", call(&[IN_B, IN_A], &two, Some("3,3"))),
            expected(&[IN_B, IN_A], &two, Some("3,3")),
            B,
        ),
        (
            format!("y = ddx({}, V(a));", call(&[IN_B, IN_A], &two, Some("1,3"))),
            expected(&[IN_B, IN_A], &two, Some("1,3")),
            A,
        ),
        (
            format!("y = ddx({}, V(b));", call(&[IN_B, IN_A], &two, Some("1,1"))),
            expected(&[IN_B, IN_A], &two, Some("1,1")),
            B,
        ),
    ];
    // away from the samples, where a slope has a kink or a jump
    let mut points = Vec::new();
    for a in [-3.3, -1.7, -0.6, 0.3, 1.4, 2.2, 3.1, 4.6, 5.2, 7.9] {
        for b in [-0.4, 0.15, 0.35, 0.6, 0.9, 1.3] {
            points.push([a, b, 0.8]);
        }
    }
    let mut differences = Vec::new();
    for compact in [true, false] {
        for (k, (stmts, value, by)) in cases.iter().enumerate() {
            let Some(desc) = compile("derivatives", k, compact, &src("", stmts)) else {
                differences.push(format!("compact={compact} {stmts}: does not compile"));
                continue;
            };
            for &v in &points {
                let what = format!("compact={compact} {stmts} at {v:?}");
                let at = evaluate(desc, v)?;
                let exp = value(D::var(v[A], A), D::var(v[B], B), D::var(v[C], C)).unwrap();
                if at.fatal || !close(at.y, exp.d[*by], 1e-10, 1e-2) {
                    differences.push(format!("{what}: y is {}, expected {}", at.y, exp.d[*by]));
                    continue;
                }
                // the derivative of y by each potential: the difference quotient of what
                // the look-up of this file has for the derivative
                for (col, name) in ["a", "b", "c"].into_iter().enumerate() {
                    let h = 1e-6;
                    let (mut up, mut down) = (v, v);
                    up[col] += h;
                    down[col] -= h;
                    let d = |v: [f64; 3]| {
                        value(D::var(v[A], A), D::var(v[B], B), D::var(v[C], C)).unwrap().d[*by]
                    };
                    let slope = (d(up) - d(down)) / (2.0 * h);
                    let got = at.jacobian[0][col];
                    if !close(got, slope, 1e-6, 1e-2) {
                        differences.push(format!(
                            "{what}: the derivative of the flow by {name} is {got}, the slope of \
                             the derivative is {slope}"
                        ));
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

/// Inputs that are no potentials: a parameter and the temperature. The function is then
/// evaluated when the instance is set up.
pub fn inputs_of_the_setup() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }
    let rows = one_input_rows();
    let two = isolines_of_the_standard(hill);
    let decls = "parameter real p = 0.75; parameter real q = 0.25;";
    // (statements, y for p, q, the temperature and the potential of a)
    type OfSetup = Box<dyn Fn(f64, f64, f64, f64) -> f64>;
    let one = expected(&[IN_A], &rows, Some("3"));
    let both = expected(&[IN_B, IN_A], &two, Some("3,1C"));
    let mixed = expected(&[IN_B, IN_A], &two, Some("1,3"));
    let cases: Vec<(String, OfSetup)> = vec![
        (
            format!("y = {} * V(a);", call(&[("p", |a, _, _| a)], &rows, Some("3"))),
            Box::new(move |p, _, _, a| one(D::from(p), D::from(0.0), D::from(0.0)).unwrap().v * a),
        ),
        (
            format!(
                "y = {} + V(a);",
                call(
                    &[("q", |a, _, _| a), ("($temperature / 100.0)", |a, _, _| a)],
                    &two,
                    Some("3,1C")
                )
            ),
            Box::new(move |_, q, t, a| {
                both(D::from(t / 100.0), D::from(q), D::from(0.0)).unwrap().v + a
            }),
        ),
        // one input of the set-up and one that is a potential
        (
            format!("y = {};", call(&[("q", |a, _, _| a), IN_A], &two, Some("1,3"))),
            Box::new(move |_, q, _, a| mixed(D::from(a), D::from(q), D::from(0.0)).unwrap().v),
        ),
    ];
    for compact in [true, false] {
        for (k, (stmts, value)) in cases.iter().enumerate() {
            let desc = compile("setup", k, compact, &src(decls, stmts)).expect("compiles");
            for (p, q, temp) in [(0.75, 0.25, 300.0), (-1.5, 0.875, 250.0), (3.25, 1.5, 420.0)] {
                let model = desc.new_model();
                model.set_real_param(desc.param_id("p"), p);
                model.set_real_param(desc.param_id("q"), q);
                model.process_params()?;
                let mut instance = model.new_instance();
                let mut sim = instance.mock_simulation(&model, desc.num_terminals, temp)?;
                for a in [-1.0, 0.5, 2.0, 4.75] {
                    let at =
                        evaluate_again(desc, &model, &instance, &mut sim, [a, 0.0, 0.0], true)?;
                    let exp = value(p, q, temp, a);
                    assert!(
                        !at.fatal && close(at.y, exp, 1e-12, 1e-2),
                        "compact={compact} {stmts} with p={p}, q={q} at {temp} K and a={a}: y is \
                         {}, expected {exp}",
                        at.y
                    );
                }
            }
        }
    }
    Ok(())
}

/// Samples that are no table: "The minimum data requirement is to have the product of at
/// least two points per dimension", "If there are two or more data points with the same
/// independent values but different dependent values then an error is generated.", and a
/// value that is no number. The module says so with a fatal error at the first call.
pub fn bad_samples() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }
    // (declarations, statements, a part of what the module says)
    let cases = [
        // one value twice for the only input: one sample is left
        ("", "y = $table_model(V(a), '{1.0, 1.0}, '{2.0, 2.0});", "two"),
        // an isoline with a single sample
        (
            "",
            "y = $table_model(V(b), V(a), '{0.0, 0.0, 0.0, 1.0}, '{0.0, 1.0, 2.0, 0.0}, \
             '{1.0, 2.0, 3.0, 4.0});",
            "two",
        ),
        // a single isoline
        (
            "",
            "y = $table_model(V(b), V(a), '{0.0, 0.0, 0.0, 0.0}, '{0.0, 1.0, 2.0, 3.0}, \
             '{1.0, 2.0, 3.0, 4.0});",
            "two",
        ),
        // two values for one point
        ("", "y = $table_model(V(a), '{0.0, 1.0, 1.0, 2.0}, '{1.0, 2.0, 2.5, 3.0});", "same"),
        (
            "",
            "y = $table_model(V(b), V(a), '{0.0, 0.0, 1.0, 1.0, 1.0}, '{0.0, 1.0, 0.0, 1.0, 1.0}, \
             '{1.0, 2.0, 3.0, 4.0, 5.0});",
            "same",
        ),
        // a value that is infinite, and one that is no number
        (
            "real fs[0:2];",
            "fs = '{0.0, 1.0 / V(c), 2.0}; y = $table_model(V(a), '{0.0, 1.0, 2.0}, fs);",
            "finite",
        ),
        (
            "real xs[0:2];",
            "xs = '{0.0, sqrt(V(c) - 1.0), 2.0}; y = $table_model(V(a), xs, '{0.0, 1.0, 2.0});",
            "finite",
        ),
    ];
    for compact in [true, false] {
        for (k, (decls, stmts, part)) in cases.into_iter().enumerate() {
            let desc = compile("bad_samples", k, compact, &src(decls, stmts)).expect("compiles");
            let at = evaluate(desc, [0.5, 0.5, 0.0])?;
            assert!(
                at.fatal
                    && at.said.len() == 1
                    && at.said[0].contains("$table_model")
                    && at.said[0].contains(part),
                "compact={compact} {stmts}: fatal {}, said {:?}, expected a fatal error with \
                 {part:?}",
                at.fatal,
                at.said
            );
        }
    }
    Ok(())
}

/// Many look-ups of one instance, one after the other, with inputs that jump between
/// places within the samples, on them and beyond each end: what a look-up leaves in the
/// instance is nothing to the next one.
pub fn one_instance() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }
    let two = isolines_of_the_standard(hill);
    let one = one_input_rows();
    let mut cases = Vec::new();
    for ctrl in ["1,1", "1C,3C", "3C,1C", "3,3", "3CL,3LC", "D,3C", "1,D", "DC,1LC", "3C,D", "C,C"]
    {
        cases.push(case(&[IN_B, IN_A], &two, Some(ctrl)));
    }
    for ctrl in ["1", "1C", "3", "3C", "3CL", "D", "DC"] {
        cases.push(case(&[IN_A], &one, Some(ctrl)));
    }
    let mut points = Vec::new();
    for a in ONE_INPUT_AT {
        for b in [-0.75, 0.125, 0.5, 1.0, 1.625] {
            points.push([a, b, 0.5]);
        }
    }
    // 37 and the number of points have no common divisor: every point comes once
    assert_eq!(points.len(), 85);
    let order: Vec<[f64; 3]> = (0..points.len()).map(|i| points[i * 37 % points.len()]).collect();

    let mut differences = Vec::new();
    for compact in [true, false] {
        for (k, case) in cases.iter().enumerate() {
            let stmts = &case.stmts;
            let desc = compile("one_instance", k, compact, &src(&case.decls, stmts))
                .expect("the module compiles");
            let model = desc.new_model();
            model.process_params()?;
            let mut instance = model.new_instance();
            let mut sim = instance.mock_simulation(&model, desc.num_terminals, T)?;
            for (i, &v) in order.iter().enumerate() {
                let what = format!("compact={compact} {stmts} at {v:?} (look-up {i})");
                let at = evaluate_again(desc, &model, &instance, &mut sim, v, i == 0)?;
                let exp = (case.value)(D::var(v[A], A), D::var(v[B], B), D::var(v[C], C));
                differences.extend(compare(&what, &at, exp, TOL));
            }
        }
    }

    // The same for a derivative of the function by the potential of a, whose own derivative
    // is the second one of the function: the higher coefficients of a look-up are nothing
    // to the next one either. A natural spline with straight lines beyond its ends has a
    // second derivative without a jump; on a sample it has a kink, where the difference
    // quotient is off by some 1e-6.
    let derivatives = [
        (call(&[IN_A], &one, Some("3")), expected(&[IN_A], &one, Some("3"))),
        (call(&[IN_B, IN_A], &two, Some("3,3")), expected(&[IN_B, IN_A], &two, Some("3,3"))),
        (call(&[IN_B, IN_A], &two, Some("1,3")), expected(&[IN_B, IN_A], &two, Some("1,3"))),
    ];
    for compact in [true, false] {
        for (k, (call, value)) in derivatives.iter().enumerate() {
            let stmts = format!("y = ddx({call}, V(a));");
            let desc = compile("one_instance_ddx", k, compact, &src("", &stmts))
                .expect("the module compiles");
            let model = desc.new_model();
            model.process_params()?;
            let mut instance = model.new_instance();
            let mut sim = instance.mock_simulation(&model, desc.num_terminals, T)?;
            let d = |v: [f64; 3]| {
                value(D::var(v[A], A), D::var(v[B], B), D::var(v[C], C)).unwrap().d[A]
            };
            for (i, &v) in order.iter().enumerate() {
                let what = format!("compact={compact} {stmts} at {v:?} (look-up {i})");
                let at = evaluate_again(desc, &model, &instance, &mut sim, v, i == 0)?;
                let h = 1e-6;
                let second = (d([v[A] + h, v[B], v[C]]) - d([v[A] - h, v[B], v[C]])) / (2.0 * h);
                if at.fatal || !close(at.y, d(v), 1e-10, 1e-2) {
                    differences.push(format!("{what}: y is {}, expected {}", at.y, d(v)));
                } else if !close(at.jacobian[0][A], second, 1e-4, 1.0) {
                    differences.push(format!(
                        "{what}: the derivative of the flow by a is {}, the second derivative \
                         is {second}",
                        at.jacobian[0][A]
                    ));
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

/// The second and the third derivative of a spline: a `ddx()` of a `ddx()` and its entry
/// in the Jacobian. On a sample the third derivative is that of the piece above, on the
/// last sample that of the piece below; beyond the samples the spline is a straight line
/// or, at an end with `C`, a constant.
pub fn third_derivative() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }
    let rows = one_input_rows();
    let mut differences = Vec::new();
    for compact in [true, false] {
        for (k, ctrl) in ["3", "3C", "3CL", "3LC"].into_iter().enumerate() {
            let stmts = format!("y = ddx(ddx({}, V(a)), V(a));", call(&[IN_A], &rows, Some(ctrl)));
            let value = expected(&[IN_A], &rows, Some(ctrl));
            let Some(desc) = compile("third_derivative", k, compact, &src("", &stmts)) else {
                differences.push(format!("compact={compact} {stmts}: does not compile"));
                continue;
            };
            // the first derivative that the look-up of this file has
            let d = |a: f64| value(D::var(a, A), D::var(0.0, B), D::var(0.0, C)).unwrap().d[A];
            for a in [-3.3, -2.0, -1.7, -1.0, -0.6, 0.0, 0.3, 1.0, 1.4, 2.5, 3.1, 4.0, 4.6] {
                // Within a piece the first derivative is a parabola: three of its values
                // give the second and the third derivative without an error of the
                // method. They are taken in the piece that counts on a sample.
                let h = if a == 4.0 { -1e-3 } else { 1e-3 };
                let (d0, d1, d2) = (d(a), d(a + h), d(a + 2.0 * h));
                let second = (-3.0 * d0 + 4.0 * d1 - d2) / (2.0 * h);
                let third = (d0 - 2.0 * d1 + d2) / (h * h);
                let at = evaluate(desc, [a, 0.0, 0.0])?;
                let what = format!("compact={compact} {stmts} at {a}");
                if at.fatal || !close(at.y, second, 1e-8, 1e-2) {
                    differences.push(format!("{what}: y is {}, expected {second}", at.y));
                } else if !close(at.jacobian[0][A], third, 1e-5, 1e-2) {
                    differences.push(format!(
                        "{what}: the derivative of the flow by a is {}, the third derivative \
                         is {third}",
                        at.jacobian[0][A]
                    ));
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

/// An input that is no number: neither is the value, whatever the control string, and it
/// is no error, since no number is beyond the samples. An infinite input is beyond them.
pub fn inputs_that_are_no_numbers() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }
    let one = one_input_rows();
    let two = isolines_of_the_standard(hill);
    let columns = |rows: &[Vec<f64>]| {
        let columns: Vec<String> = (0..rows[0].len()).map(|col| pattern(rows, col)).collect();
        columns.join(", ")
    };
    // the potential of c is 0: the root of -1 is no number
    let nan = "sqrt(V(c) - 1.0)";
    let mut calls = Vec::new();
    for ctrl in ["1", "D", "3", "1C", "DC", "3C", "1E", "DE", "3E"] {
        calls.push(format!("$table_model({nan}, {}, {ctrl:?})", columns(&one)));
    }
    for ctrl in ["1,1", "D,D", "3,3", "D,3", "3,D", "1E,DE", "DC,DC"] {
        calls.push(format!("$table_model({nan}, V(a), {}, {ctrl:?})", columns(&two)));
        calls.push(format!("$table_model(V(b), {nan}, {}, {ctrl:?})", columns(&two)));
    }
    for compact in [true, false] {
        for (k, call) in calls.iter().enumerate() {
            let desc = compile("no_numbers", k, compact, &src("", &format!("y = {call};")))
                .expect("the module compiles");
            let at = evaluate(desc, [2.0, 0.5, 0.0])?;
            assert!(
                at.y.is_nan() && !at.fatal && at.said.is_empty(),
                "compact={compact} {call}: y is {}, fatal {}, said {:?}; expected no number \
                 and no error",
                at.y,
                at.fatal,
                at.said
            );
        }
    }

    // 1.0 / V(c) is infinite: beyond the last sample, and with the other sign beyond the
    // first one. The samples go from (-2, 3) to (4, 6); the first piece of the straight
    // lines falls and the last one rises.
    let inf = f64::INFINITY;
    let cases: [(&str, &str, Option<f64>); 14] = [
        ("1.0 / V(c)", "1C", Some(6.0)),
        ("-1.0 / V(c)", "1C", Some(3.0)),
        ("1.0 / V(c)", "DC", Some(6.0)),
        ("-1.0 / V(c)", "DC", Some(3.0)),
        ("1.0 / V(c)", "D", Some(6.0)),
        ("-1.0 / V(c)", "D", Some(3.0)),
        ("1.0 / V(c)", "3C", Some(6.0)),
        ("-1.0 / V(c)", "3C", Some(3.0)),
        ("1.0 / V(c)", "1", Some(inf)),
        ("-1.0 / V(c)", "1", Some(inf)),
        ("1.0 / V(c)", "1LE", None),
        ("-1.0 / V(c)", "1EL", None),
        ("1.0 / V(c)", "3CE", None),
        ("-1.0 / V(c)", "DE", None),
    ];
    let mut calls: Vec<(String, Option<f64>)> = cases
        .into_iter()
        .map(|(input, ctrl, y)| (format!("$table_model({input}, {}, {ctrl:?})", columns(&one)), y))
        .collect();
    // the closest point of an infinite input is the sample at that end, whatever side of
    // zero the samples are on
    for (input, xs, y) in [
        ("-1.0 / V(c)", "'{2.0, 3.0, 5.0}", 1.0),
        ("1.0 / V(c)", "'{2.0, 3.0, 5.0}", 4.0),
        ("-1.0 / V(c)", "'{-6.0, -5.0, -2.0}", 1.0),
        ("1.0 / V(c)", "'{-6.0, -5.0, -2.0}", 4.0),
    ] {
        for ctrl in ["D", "DC", "DCL", "1C"] {
            let call = format!("$table_model({input}, {xs}, '{{1.0, 2.0, 4.0}}, {ctrl:?})");
            calls.push((call, Some(y)));
        }
    }
    // an infinite input of two: the inner one at the end of each isoline. The potential
    // of b is that of the second isoline, and 0.25 more is half way to the third one.
    let cols = columns(&two);
    for (call, y) in [
        (format!("$table_model(V(b), 1.0 / V(c), {cols}, \"1C,1C\")"), hill(5.0, 0.5)),
        (
            format!("$table_model(V(b) + 0.25, 1.0 / V(c), {cols}, \"1C,1C\")"),
            0.5 * (hill(5.0, 0.5) + hill(4.0, 1.0)),
        ),
        (format!("$table_model(V(b), -1.0 / V(c), {cols}, \"3C,DC\")"), hill(1.0, 0.5)),
        (format!("$table_model(1.0 / V(c), V(a), {cols}, \"DC,1\")"), hill(2.0, 1.0)),
    ] {
        calls.push((call, Some(y)));
    }
    for compact in [true, false] {
        for (k, (call, y)) in calls.iter().enumerate() {
            let y = *y;
            let desc = compile("infinite", k, compact, &src("", &format!("y = {call};")))
                .expect("the module compiles");
            let at = evaluate(desc, [2.0, 0.5, 0.0])?;
            let as_expected = match y {
                Some(y) => {
                    (at.y == y || close(at.y, y, 1e-13, 1.0)) && !at.fatal && at.said.is_empty()
                }
                None => at.fatal && at.said.len() == 1 && at.said[0].contains("beyond the samples"),
            };
            assert!(
                as_expected,
                "compact={compact} {call}: y is {}, fatal {}, said {:?}; expected {y:?} (None: \
                 a fatal error)",
                at.y, at.fatal, at.said
            );
        }
    }
    Ok(())
}

/// Samples that are no table at the first call stay none: "The state of the data source
/// is captured on the first call to the table model function. Any change after this point
/// is ignored." The error comes at every call, until a set-up starts the instance afresh.
pub fn bad_samples_stay() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }
    // the value of the middle sample is infinite while the potential of c is zero
    let decls = "real fs[0:2];";
    let stmts = "fs = '{0.0, 1.0 / V(c), 2.0}; y = $table_model(V(a), '{0.0, 1.0, 2.0}, fs);";
    for compact in [true, false] {
        let desc = compile("bad_samples_stay", 0, compact, &src(decls, stmts)).expect("compiles");
        let model = desc.new_model();
        model.process_params()?;
        let mut instance = model.new_instance();
        let mut sim = instance.mock_simulation(&model, desc.num_terminals, T)?;
        let bad = |at: &Outcome| {
            at.fatal && at.said.len() == 1 && at.said[0].contains("a sample is not a finite number")
        };
        let at = evaluate_again(desc, &model, &instance, &mut sim, [0.5, 0.0, 0.0], true)?;
        assert!(bad(&at), "compact={compact}, the first call: {} {:?}", at.fatal, at.said);
        // a potential that would make a table of the samples
        for c in [1.0, 0.25] {
            let at = evaluate_again(desc, &model, &instance, &mut sim, [0.5, 0.0, c], false)?;
            assert!(bad(&at), "compact={compact}, a later call: {} {:?}", at.fatal, at.said);
        }
        // a set-up that keeps the rest keeps that as well
        instance.setup_again(&model, desc.num_terminals, T + 25.0, false)?;
        let at = evaluate_again(desc, &model, &instance, &mut sim, [0.5, 0.0, 1.0], false)?;
        assert!(bad(&at), "compact={compact}, after a set-up: {} {:?}", at.fatal, at.said);
        // a set-up that starts afresh: (0, 0), (1, 4) and (2, 2)
        instance.setup_again(&model, desc.num_terminals, T, true)?;
        let at = evaluate_again(desc, &model, &instance, &mut sim, [0.5, 0.0, 0.25], true)?;
        assert!(
            !at.fatal && at.said.is_empty() && at.y == 2.0 && at.jacobian[0][A] == 4.0,
            "compact={compact}, afresh: {} with the slope {}, {:?}",
            at.y,
            at.jacobian[0][A],
            at.said
        );
    }
    Ok(())
}

/// Samples and inputs of other sizes than one: 1e-9 and 1e9 times those of
/// [`one_input_rows`], samples that lie 1e-9 apart at 1, and a table of 2000 samples
pub fn sizes() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }
    for (sx, sf) in [(1e-9, 1e-12), (1e9, 1e15), (1e-9, 1e12), (1e6, 1e-9)] {
        let rows: Vec<Vec<f64>> =
            one_input_rows().into_iter().map(|row| vec![row[0] * sx, row[1] * sf]).collect();
        let cases: Vec<Case> = ["1", "1C", "D", "3", "3CL"]
            .into_iter()
            .map(|ctrl| case(&[IN_A], &rows, Some(ctrl)))
            .collect();
        let at: Vec<f64> = ONE_INPUT_AT.iter().map(|a| a * sx).collect();
        let name = format!("sizes_{sx:e}_{sf:e}");
        let tol = Tol { floors: (1e-2 * sf, 1e-2 * sf / sx), ..TOL };
        let found = differences(&name, &cases, &along_a(&at), tol)?;
        assert!(found.is_empty(), "{}", found.join("\n"));
    }

    // samples that lie close to each other
    let near: Vec<Vec<f64>> = [0.0, 1.0, 1.0 + 1e-9, 1.0 + 3e-9, 2.0]
        .into_iter()
        .zip([0.0, 1.0, 1.0 + 2e-9, 1.0 + 5e-9, 3.0])
        .map(|(x, f)| vec![x, f])
        .collect();
    let cases: Vec<Case> =
        ["1", "D", "3"].into_iter().map(|ctrl| case(&[IN_A], &near, Some(ctrl))).collect();
    let at = [0.5, 1.0 - 1e-9, 1.0, 1.0 + 5e-10, 1.0 + 1e-9, 1.0 + 2e-9, 1.0 + 4e-9, 1.5, 2.5];
    // the values of two samples that lie 1e-9 apart differ by as much: their difference,
    // which the slopes are made of, has seven digits and not sixteen
    let tol = Tol { rel: (1e-9, 1e-6), ..TOL };
    let found = differences("sizes_near", &cases, &along_a(&at), tol)?;
    assert!(found.is_empty(), "{}", found.join("\n"));

    // 2000 samples of a sine that a loop of the module writes into array variables, in
    // the order from the last one to the first
    let n = 2000;
    let x = |k: usize| 0.005 * k as f64 - 3.0;
    let rows: Vec<Vec<f64>> = (0..n).map(|k| vec![x(k), x(k).sin()]).collect();
    let decls = format!("real xs[0:{}], fs[1:{n}];", n - 1);
    let fill = format!(
        "for (i = 0; i < {n}; i = i + 1) begin
            xs[{n} - 1 - i] = 0.005 * i - 3.0;
            fs[{n} - i] = sin(0.005 * i - 3.0);
        end"
    );
    let cases: Vec<Case> = ["1", "3", "D", "3C"]
        .into_iter()
        .map(|ctrl| Case {
            decls: decls.clone(),
            stmts: format!("{fill} y = $table_model(V(a), xs, fs, {ctrl:?});"),
            value: expected(&[IN_A], &rows, Some(ctrl)),
        })
        .collect();
    // no input on a sample or half way between two: the samples of the module and those
    // of this file are computed twice
    let at = [-4.0, -3.0, -2.9976, -1.23456, 0.0011, 0.0026, 1.0003, 3.14159, 6.9912, 8.5];
    let tol = Tol { floors: (1.0, 1.0), ..TOL };
    let (found, modules) = differences_and_modules("sizes_large", &cases, &along_a(&at), tol)?;
    assert!(found.is_empty(), "{}", found.join("\n"));
    // and the spline is the sine within what 2000 samples give
    let desc = modules[&(true, 1)];
    for a in [-2.5, -1.0, 0.1234, 2.0, 6.5] {
        let at = evaluate(desc, [a, 0.0, 0.0])?;
        assert!(
            close(at.y, a.sin(), 1e-9, 1.0) && close(at.jacobian[0][A], a.cos(), 1e-6, 1.0),
            "the spline through the sine at {a}: {} with the slope {}",
            at.y,
            at.jacobian[0][A]
        );
    }
    Ok(())
}

/// The message of an end with E shows the input and the ends with the digits that tell
/// them apart: an input that is a little beyond an end is not shown as the end itself (a
/// simulator that steps a source up to its value comes to such an input).
pub fn the_numbers_in_a_message() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }
    let ends = "y = $table_model(V(a), '{-2.0, 0.1, 4.0}, '{1.0, 2.0, 3.0}, \"1E\");";
    // 0.1 + 0.2 as the lower end
    let sum = "y = $table_model(V(a), '{0.1 + 0.2, 1.0}, '{1.0, 2.0}, \"1E\");";
    let cases: [(&str, f64, &str); 8] = [
        (ends, 4.5, "input 1 is 4.5, beyond the samples -2 to 4 at"),
        (ends, 4.00001, "input 1 is 4.00001, beyond the samples -2 to 4 at"),
        (ends, 4.000000001, "input 1 is 4.000000001, beyond the samples -2 to 4 at"),
        // the numbers next to the ends
        (ends, 4.000000000000001, "input 1 is 4.000000000000001, beyond the samples -2 to 4 at"),
        (
            ends,
            -2.0000000000000004,
            "input 1 is -2.0000000000000004, beyond the samples -2 to 4 at",
        ),
        (ends, -1e30, "input 1 is -1e+30, beyond the samples -2 to 4 at"),
        (ends, f64::INFINITY, "input 1 is inf, beyond the samples -2 to 4 at"),
        (sum, 0.3, "input 1 is 0.3, beyond the samples 0.30000000000000004 to 1 at"),
    ];
    for compact in [true, false] {
        for (k, stmts) in [ends, sum].into_iter().enumerate() {
            let desc = compile("numbers", k, compact, &src("", stmts)).expect("compiles");
            for &(of, input, shown) in &cases {
                if of != stmts {
                    continue;
                }
                let at = evaluate(desc, [input, 0.0, 0.0])?;
                assert!(
                    at.fatal && at.said.len() == 1 && at.said[0].contains(shown),
                    "compact={compact}, input {input:e}: said {:?}, expected {shown:?} in it",
                    at.said
                );
            }
        }
    }
    Ok(())
}

/// A message of the module names the call: the module, the file and the line. The file is
/// named without its directory, so a library is the same wherever its source is compiled,
/// and has nothing of the directories of whoever compiled it.
pub fn the_call_in_a_message() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }
    let stmts = "y = $table_model(V(a), '{0.0, 1.0}, '{1.0, 2.0}, \"1E\");";
    for compact in [true, false] {
        let desc = compile("message", 0, compact, &src("", stmts)).expect("compiles");
        // an input beyond an end with E; the call is in the tenth line of what `src` writes
        let at = evaluate(desc, [2.0, 0.0, 0.0])?;
        let call =
            format!("$table_model, module 'tm', openvaf_table_model_message_{compact}_0.va:10: ");
        assert!(
            at.fatal && at.said.len() == 1 && at.said[0].starts_with(&call),
            "compact={compact}: said {:?}, expected {call:?} first",
            at.said
        );

        // the same source in two directories
        let libs: Vec<Vec<u8>> = ["here", "elsewhere"]
            .into_iter()
            .map(|dir| {
                let dir = Utf8PathBuf::try_from(std::env::temp_dir())
                    .unwrap()
                    .join(format!("openvaf_table_model_message_{dir}_{compact}"));
                std::fs::create_dir_all(&dir).unwrap();
                let root_file = dir.join("tm.va");
                std::fs::write(&root_file, src("", stmts)).unwrap();
                assert!(crate::compiles(&root_file, compact), "compact={compact}");
                let lib = std::fs::read(crate::lib_file_of(&root_file, compact)).unwrap();
                std::fs::remove_dir_all(&dir).unwrap();
                lib
            })
            .collect();
        assert!(
            libs[0] == libs[1],
            "compact={compact}: the library depends on the directory of its source"
        );
    }
    Ok(())
}
