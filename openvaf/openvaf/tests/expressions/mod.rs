//! Expressions against their value as they are written.
//!
//! The optimiser puts a simpler expression in the place of one that it knows to have the
//! same value: `(x * 2.0) * 0.5` is `x`. A rule that is wrong puts another value there, and
//! nothing tells: the module compiles, and the simulator gets a current that the model does
//! not describe, or a derivative that is not the derivative of that current.
//!
//! Every module here is `I(a, b) <+ f(V(a, b), V(c, b));`. The mock simulator evaluates it at
//! five pairs of potentials, and the current and its two derivatives are compared with the
//! expression calculated as it is written: [`rewritten`] has the forms that a rule of the
//! optimiser matches, each by its name, [`generated`] draws expressions at random, with
//! such forms among them, and [`in_a_loop`] has a form in a loop, where the propagation of
//! constants asks the rules about a variable that is a constant when the loop is entered.
//! A point at which the expression is outside the domain of one of its functions
//! (Verilog-AMS 2023, tables 4-14 and 4-15), or close to the edge of it, is left out:
//! nothing is said about the value there.
//!
//! `EXPRESSION_SEEDS=n` sets the number of seeds of [`generated`] (6 if it is not set).

use std::fmt::Write;
use std::panic::{catch_unwind, AssertUnwindSafe};

use camino::Utf8PathBuf;
use mini_harness::Result;

use crate::compile_and_load_modules;
use crate::load::{osdi_str, EvalFlags, OsdiDescriptor};
use crate::networks::Rng;

/// The potentials `V(a, b)` and `V(c, b)` that every expression is evaluated at. The first
/// is negative at two of them, and beyond a quarter of a turn at the last.
const POINTS: [[f64; 2]; 5] = [[-1.3, 0.4], [-0.4, -0.7], [0.3, 1.1], [0.7, -0.2], [2.9, 0.6]];

/// Parameters: values that the compiler does not know
const PARAMETERS: [(&str, f64); 5] =
    [("p_two", 2.0), ("p_half", 0.5), ("p_zero", 0.0), ("p_one", 1.0), ("p_neg", -1.0)];

/// Literals: values that the compiler calculates with
const LITERALS: [f64; 8] = [0.0, 1.0, 2.0, 0.5, -1.0, 4.0, 0.25, 3.0];

/// The functions of one argument
const FUNCTIONS: [&str; 20] = [
    "sqrt", "exp", "ln", "log", "sin", "cos", "tan", "asin", "acos", "atan", "sinh", "cosh",
    "tanh", "asinh", "acosh", "atanh", "abs", "floor", "ceil", "limexp",
];

/// The functions of two arguments
const FUNCTIONS2: [&str; 5] = ["pow", "min", "max", "hypot", "atan2"];

/// A function and the one that takes its value back to the argument, on a part of the
/// domain or on all of it
const INVERSES: [(&str, &str); 14] = [
    ("sin", "asin"),
    ("asin", "sin"),
    ("cos", "acos"),
    ("acos", "cos"),
    ("tan", "atan"),
    ("atan", "tan"),
    ("sinh", "asinh"),
    ("asinh", "sinh"),
    ("cosh", "acosh"),
    ("acosh", "cosh"),
    ("tanh", "atanh"),
    ("atanh", "tanh"),
    ("exp", "ln"),
    ("ln", "exp"),
];

/// A value with its derivatives by the two potentials, and what rounding can do to them
#[derive(Clone, Copy, Debug)]
struct Val {
    v: f64,
    d: [f64; 2],
    /// How far `v` can be from the exact value where every operation rounds its result, in
    /// units of the distance between two numbers at one. Another order of the operations
    /// stays within it.
    slack: f64,
    /// The sum of the sizes of the terms of each derivative
    size: [f64; 2],
}

impl Val {
    fn constant(v: f64) -> Val {
        Val { v, d: [0.0; 2], slack: 0.0, size: [0.0; 2] }
    }

    fn potential(v: f64, which: usize) -> Val {
        let mut d = [0.0; 2];
        d[which] = 1.0;
        Val { v, d, slack: 0.0, size: d }
    }

    /// The value of a function of `self` and `other` with the slopes `da` and `db`
    fn through(self, other: Option<Val>, v: f64, da: f64, db: f64) -> Option<Val> {
        let other = other.unwrap_or(Val::constant(0.0));
        let mut res = Val { v, d: [0.0; 2], slack: 0.0, size: [0.0; 2] };
        for i in 0..2 {
            res.d[i] = da * self.d[i] + db * other.d[i];
            res.size[i] = da.abs() * self.size[i] + db.abs() * other.size[i];
        }
        res.slack = da.abs() * self.slack + db.abs() * other.slack + v.abs();
        let sound = |x: f64| x.is_finite() && x.abs() < 1e9;
        (sound(res.v) && res.d.iter().chain(&res.size).all(|&x| sound(x)) && sound(res.slack))
            .then_some(res)
    }
}

/// The value and the slope of a function of one argument, or `None` outside its domain,
/// close to the edge of it, and close to a point where the function has no slope
fn function(name: &str, a: f64) -> Option<(f64, f64)> {
    let res = match name {
        "sqrt" => (a > 1e-2).then(|| (a.sqrt(), 0.5 / a.sqrt()))?,
        "exp" | "limexp" => (a.abs() < 30.0).then(|| (a.exp(), a.exp()))?,
        "ln" => (a > 1e-2).then(|| (a.ln(), 1.0 / a))?,
        "log" => (a > 1e-2).then(|| (a.log10(), 1.0 / (a * std::f64::consts::LN_10)))?,
        "sin" => (a.sin(), a.cos()),
        "cos" => (a.cos(), -a.sin()),
        "tan" => (a.cos().abs() > 0.05).then(|| (a.tan(), 1.0 + a.tan() * a.tan()))?,
        "asin" => (a.abs() < 0.99).then(|| (a.asin(), 1.0 / (1.0 - a * a).sqrt()))?,
        "acos" => (a.abs() < 0.99).then(|| (a.acos(), -1.0 / (1.0 - a * a).sqrt()))?,
        "atan" => (a.atan(), 1.0 / (1.0 + a * a)),
        "sinh" => (a.abs() < 30.0).then(|| (a.sinh(), a.cosh()))?,
        "cosh" => (a.abs() < 30.0).then(|| (a.cosh(), a.sinh()))?,
        "tanh" => (a.tanh(), 1.0 - a.tanh() * a.tanh()),
        "asinh" => (a.asinh(), 1.0 / (a * a + 1.0).sqrt()),
        "acosh" => (a > 1.01).then(|| (a.acosh(), 1.0 / (a * a - 1.0).sqrt()))?,
        "atanh" => (a.abs() < 0.99).then(|| (a.atanh(), 1.0 / (1.0 - a * a)))?,
        "abs" => (a.abs() > 1e-2).then(|| (a.abs(), a.signum()))?,
        "floor" => ((a - a.round()).abs() > 1e-3).then(|| (a.floor(), 0.0))?,
        "ceil" => ((a - a.round()).abs() > 1e-3).then(|| (a.ceil(), 0.0))?,
        _ => unreachable!("{name}"),
    };
    Some(res)
}

#[derive(Clone, Debug, PartialEq)]
enum Expr {
    /// `V(a, b)`
    X,
    /// `V(c, b)`
    Y,
    Literal(f64),
    /// One of [`PARAMETERS`]
    Parameter(usize),
    /// A variable that a statement in front of this one has assigned
    Variable(usize),
    Negated(Box<Expr>),
    Binary(char, Box<Expr>, Box<Expr>),
    Function(&'static str, Box<Expr>),
    Function2(&'static str, Box<Expr>, Box<Expr>),
}

fn literal(c: f64) -> String {
    if c < 0.0 {
        format!("({c:?})")
    } else {
        format!("{c:?}")
    }
}

impl Expr {
    fn text(&self) -> String {
        match self {
            Expr::X => "x".to_owned(),
            Expr::Y => "y".to_owned(),
            Expr::Literal(c) => literal(*c),
            Expr::Parameter(index) => PARAMETERS[*index].0.to_owned(),
            Expr::Variable(index) => format!("t{index}"),
            Expr::Negated(arg) => format!("(-{})", arg.text()),
            Expr::Binary(op, lhs, rhs) => format!("({} {op} {})", lhs.text(), rhs.text()),
            Expr::Function(name, arg) => format!("{name}({})", arg.text()),
            Expr::Function2(name, lhs, rhs) => format!("{name}({}, {})", lhs.text(), rhs.text()),
        }
    }

    /// The value at a pair of potentials, as the expression is written
    fn at(&self, point: [f64; 2], variables: &[Option<Val>]) -> Option<Val> {
        match self {
            Expr::X => Some(Val::potential(point[0], 0)),
            Expr::Y => Some(Val::potential(point[1], 1)),
            Expr::Literal(c) => Some(Val::constant(*c)),
            Expr::Parameter(index) => Some(Val::constant(PARAMETERS[*index].1)),
            Expr::Variable(index) => variables[*index],
            Expr::Negated(arg) => {
                let a = arg.at(point, variables)?;
                a.through(None, -a.v, -1.0, 0.0)
            }
            Expr::Binary(op, lhs, rhs) => {
                let a = lhs.at(point, variables)?;
                let b = rhs.at(point, variables)?;
                match op {
                    '+' => a.through(Some(b), a.v + b.v, 1.0, 1.0),
                    '-' => a.through(Some(b), a.v - b.v, 1.0, -1.0),
                    '*' => a.through(Some(b), a.v * b.v, b.v, a.v),
                    '/' => {
                        if b.v.abs() <= 1e-2 {
                            return None;
                        }
                        a.through(Some(b), a.v / b.v, 1.0 / b.v, -a.v / (b.v * b.v))
                    }
                    _ => unreachable!("{op}"),
                }
            }
            Expr::Function(name, arg) => {
                let a = arg.at(point, variables)?;
                // a whole number that is written, or that a rounding has made, is at no edge
                let whole = matches!(**arg, Expr::Function("floor" | "ceil", _) | Expr::Literal(_));
                if matches!(*name, "floor" | "ceil") && whole && a.v == a.v.round() {
                    return a.through(None, a.v, 0.0, 0.0);
                }
                let (v, slope) = function(name, a.v)?;
                a.through(None, v, slope, 0.0)
            }
            Expr::Function2(name, lhs, rhs) => {
                let a = lhs.at(point, variables)?;
                let b = rhs.at(point, variables)?;
                match *name {
                    "pow" => {
                        // table 4-14: "if x > 0, all y; if x = 0, y > 0; if x < 0,all integer y"
                        let whole = matches!(**rhs, Expr::Literal(c) if c.fract() == 0.0);
                        if a.v > 1e-2 {
                            if (b.v * a.v.ln()).abs() > 30.0 {
                                return None;
                            }
                            let v = a.v.powf(b.v);
                            a.through(Some(b), v, b.v * v / a.v, v * a.v.ln())
                        } else if a.v < -1e-2 && whole {
                            let v = a.v.powi(b.v as i32);
                            a.through(Some(b), v, b.v * v / a.v, 0.0)
                        } else {
                            None
                        }
                    }
                    "min" | "max" => {
                        if (a.v - b.v).abs() < 1e-3 * (1.0 + a.v.abs()) {
                            return None;
                        }
                        if (a.v < b.v) == (*name == "min") {
                            a.through(Some(b), a.v, 1.0, 0.0)
                        } else {
                            a.through(Some(b), b.v, 0.0, 1.0)
                        }
                    }
                    "hypot" => {
                        let h = a.v.hypot(b.v);
                        if h <= 1e-2 {
                            return None;
                        }
                        a.through(Some(b), h, a.v / h, b.v / h)
                    }
                    "atan2" => {
                        let r2 = a.v * a.v + b.v * b.v;
                        if r2 <= 1e-4 || (b.v < 0.0 && a.v.abs() < 1e-2) {
                            return None;
                        }
                        a.through(Some(b), a.v.atan2(b.v), b.v / r2, -a.v / r2)
                    }
                    _ => unreachable!("{name}"),
                }
            }
        }
    }
}

/// A statement in front of the contribution
#[derive(Clone, Debug)]
enum Stmt {
    /// `t = e;`
    Assign(Expr),
    /// `t = c; if (1.0 < 0.0) t = e;`: the value is the constant, which the compiler finds
    /// out when it looks at the condition
    Never(f64, Expr),
}

#[derive(Clone, Debug)]
struct Module {
    stmts: Vec<Stmt>,
    flow: Expr,
}

impl Module {
    fn of(flow: Expr) -> Module {
        Module { stmts: Vec::new(), flow }
    }

    fn text(&self, name: &str) -> String {
        let mut text =
            format!("module {name}(a, b, c);\n    inout a, b, c;\n    electrical a, b, c;\n");
        for (parameter, value) in PARAMETERS {
            writeln!(text, "    parameter real {parameter} = {value:?};").unwrap();
        }
        text.push_str("    real x, y");
        for index in 0..self.stmts.len() {
            write!(text, ", t{index}").unwrap();
        }
        text.push_str(";\n    analog begin\n        x = V(a, b);\n        y = V(c, b);\n");
        for (index, stmt) in self.stmts.iter().enumerate() {
            match stmt {
                Stmt::Assign(expr) => writeln!(text, "        t{index} = {};", expr.text()),
                Stmt::Never(c, expr) => writeln!(
                    text,
                    "        t{index} = {};\n        if (1.0 < 0.0) t{index} = {};",
                    literal(*c),
                    expr.text()
                ),
            }
            .unwrap();
        }
        writeln!(text, "        I(a, b) <+ {};\n    end\nendmodule", self.flow.text()).unwrap();
        text
    }

    /// The flow and its derivatives at a pair of potentials, as the module is written
    fn at(&self, point: [f64; 2]) -> Option<Val> {
        let mut variables = Vec::new();
        for stmt in &self.stmts {
            let val = match stmt {
                Stmt::Assign(expr) => expr.at(point, &variables),
                Stmt::Never(c, _) => Some(Val::constant(*c)),
            };
            variables.push(val);
        }
        self.flow.at(point, &variables)
    }

    /// The points at which the module says something
    fn points(&self) -> Vec<([f64; 2], Val)> {
        POINTS.iter().filter_map(|&point| Some((point, self.at(point)?))).collect()
    }
}

fn boxed(expr: Expr) -> Box<Expr> {
    Box::new(expr)
}

fn binary(op: char, lhs: Expr, rhs: Expr) -> Expr {
    Expr::Binary(op, boxed(lhs), boxed(rhs))
}

fn call(name: &'static str, arg: Expr) -> Expr {
    Expr::Function(name, boxed(arg))
}

fn call2(name: &'static str, lhs: Expr, rhs: Expr) -> Expr {
    Expr::Function2(name, boxed(lhs), boxed(rhs))
}

struct Generator<'a> {
    rng: &'a mut Rng,
    /// The number of variables that the statements in front have assigned
    variables: usize,
}

impl Generator<'_> {
    fn leaf(&mut self) -> Expr {
        match self.rng.below(20) {
            0..=7 => Expr::X,
            8..=10 => Expr::Y,
            11..=15 => Expr::Literal(self.rng.pick(&LITERALS)),
            16..=17 => Expr::Parameter(self.rng.below(PARAMETERS.len())),
            _ if self.variables > 0 => Expr::Variable(self.rng.below(self.variables)),
            _ => Expr::X,
        }
    }

    /// A literal or a parameter
    fn factor(&mut self) -> Expr {
        if self.rng.chance(4) {
            Expr::Parameter(self.rng.below(PARAMETERS.len()))
        } else {
            Expr::Literal(self.rng.pick(&LITERALS))
        }
    }

    fn expr(&mut self, depth: u32) -> Expr {
        if depth == 0 || self.rng.chance(7) {
            return self.leaf();
        }
        match self.rng.below(20) {
            0..=7 => {
                let op = ['+', '+', '+', '-', '-', '*', '*', '*', '/'][self.rng.below(9)];
                binary(op, self.expr(depth - 1), self.expr(depth - 1))
            }
            8 => Expr::Negated(boxed(self.expr(depth - 1))),
            9..=12 => call(FUNCTIONS[self.rng.below(FUNCTIONS.len())], self.expr(depth - 1)),
            13..=14 => call2(
                FUNCTIONS2[self.rng.below(FUNCTIONS2.len())],
                self.expr(depth - 1),
                self.expr(depth - 1),
            ),
            _ => self.form(depth),
        }
    }

    /// A form that a rule of the optimiser may match: the same expression twice, a function
    /// of its inverse, factors that make one
    fn form(&mut self, depth: u32) -> Expr {
        let e = self.expr(depth - 1);
        // two factors whose product is one, and two whose product is not
        let pairs = [(2.0, 0.5), (0.5, 2.0), (4.0, 0.25), (0.25, 4.0), (-1.0, -1.0), (2.0, 2.0)];
        let (k, c) = pairs[self.rng.below(pairs.len())];
        let (k, c) = (Expr::Literal(k), Expr::Literal(c));
        // the factor of a product on either side
        let times = |rng: &mut Rng, factor: Expr, of: Expr| {
            if rng.chance(2) {
                binary('*', factor, of)
            } else {
                binary('*', of, factor)
            }
        };
        match self.rng.below(17) {
            0 | 1 => {
                let (outer, inner) = INVERSES[self.rng.below(INVERSES.len())];
                call(outer, call(inner, e))
            }
            2 => call("sqrt", binary('*', e.clone(), e)),
            3 => call("sqrt", call2("pow", e, Expr::Literal(2.0))),
            4 => {
                let by = self.factor();
                binary('/', times(&mut *self.rng, by.clone(), e), by)
            }
            5 => {
                let by = self.factor();
                times(&mut *self.rng, by.clone(), binary('/', e, by))
            }
            6 | 7 => {
                // (c1 + k * e) * c, and with the sum the other way round
                let c1 = self.factor();
                let scaled = times(&mut *self.rng, k, e);
                let sum = if self.rng.chance(2) {
                    binary('+', c1, scaled)
                } else {
                    binary('+', scaled, c1)
                };
                times(&mut *self.rng, c, sum)
            }
            8 => {
                // (k * e + k * f) * c
                let f = self.expr(depth - 1);
                let sum =
                    binary('+', times(&mut *self.rng, k.clone(), e), times(&mut *self.rng, k, f));
                times(&mut *self.rng, c, sum)
            }
            9 => binary('-', e.clone(), e),
            10 => binary('+', e.clone(), Expr::Negated(boxed(e))),
            11 => {
                let f = self.expr(depth - 1);
                binary('+', binary('-', e.clone(), f.clone()), binary('-', f, e))
            }
            12 => binary('/', e.clone(), e),
            13 => {
                let power = [0.0, 1.0, 2.0][self.rng.below(3)];
                call2("pow", e, Expr::Literal(power))
            }
            14 => {
                let f = self.expr(depth - 1);
                match self.rng.below(3) {
                    0 => binary('-', binary('+', e, f.clone()), f),
                    1 => binary('-', e.clone(), binary('+', e, f)),
                    _ => binary('-', e.clone(), binary('-', e, f)),
                }
            }
            15 => binary('*', call("sqrt", e.clone()), call("sqrt", e)),
            _ => {
                // k * (c * e), and the like
                let inner = times(&mut *self.rng, c, e);
                times(&mut *self.rng, k, inner)
            }
        }
    }

    fn module(&mut self) -> Module {
        let mut stmts = Vec::new();
        for _ in 0..self.rng.below(3) {
            let expr = self.expr(2);
            stmts.push(if self.rng.chance(4) {
                Stmt::Never(self.rng.pick(&LITERALS), expr)
            } else {
                Stmt::Assign(expr)
            });
            self.variables = stmts.len();
        }
        let flow = self.expr(4);
        self.variables = 0;
        Module { stmts, flow }
    }
}

/// What the compiled module gives at the points of the reference, where it is another
/// value than the reference has
fn differences(desc: &'static OsdiDescriptor, points: &[([f64; 2], Val)]) -> Result<Vec<String>> {
    let mut wrong = Vec::new();
    let model = desc.new_model();
    model.process_params()?;
    let mut instance = model.new_instance();
    let mut sim = instance.mock_simulation(&model, desc.num_terminals, 300.0)?;
    for &(point, expected) in points {
        sim.clear();
        sim.set_voltage("a", point[0]);
        sim.set_voltage("b", 0.0);
        sim.set_voltage("c", point[1]);
        let flags = EvalFlags::ANALYSIS_DC | EvalFlags::ANALYSIS_STATIC;
        instance.eval(&model, &mut sim, flags);
        instance.load_dae(&model, &mut sim);
        let at = format!("at V(a, b) = {}, V(c, b) = {}", point[0], point[1]);
        let (found, _) = sim.read_residual("a");
        let allowed = 1e-10 * expected.v.abs() + 4096.0 * f64::EPSILON * expected.slack;
        if !((found - expected.v).abs() <= allowed) {
            wrong.push(format!("{at}: the flow is {found:e}, expected {:e}", expected.v));
        }
        for (which, node) in ["a", "c"].into_iter().enumerate() {
            let (found, _) = sim.read_jacobian_entry("a", node).unwrap_or((0.0, 0.0));
            let allowed = 1e-8 * expected.size[which] + 1e-300;
            if !((found - expected.d[which]).abs() <= allowed) {
                wrong.push(format!(
                    "{at}: the derivative of the flow by V({node}, b) is {found:e}, expected {:e}",
                    expected.d[which]
                ));
            }
        }
    }
    Ok(wrong)
}

/// Compiles the modules in one file, each alone where that stops the compiler, and lists
/// what differs
fn wrong(file: &str, modules: &[(String, Module)], compact: bool) -> Result<Vec<String>> {
    let tmp_dir = Utf8PathBuf::try_from(std::env::temp_dir())?;
    let compile = |names: &[&str], part: &str| {
        let mut text = "`include \"disciplines.vams\"\n".to_owned();
        for (name, module) in modules {
            if names.contains(&name.as_str()) {
                text.push_str(&module.text(name));
            }
        }
        let root_file = tmp_dir.join(format!("openvaf_expressions_{file}_{compact}_{part}.va"));
        std::fs::write(&root_file, text).unwrap();
        catch_unwind(AssertUnwindSafe(|| compile_and_load_modules(&root_file, compact))).ok()
    };
    let names: Vec<&str> = modules.iter().map(|(name, _)| name.as_str()).collect();
    let all = compile(&names, "all");

    let mut wrong = Vec::new();
    for (name, module) in modules {
        let mut said = |what: String| {
            wrong.push(format!("{file}, compact={compact}, {name}, {what}\n{}", module.text(name)))
        };
        let Some(libs) = all.or_else(|| compile(&[name.as_str()], name)) else {
            said("the compiler stopped".to_owned());
            continue;
        };
        let desc = libs
            .iter()
            .find(|desc| unsafe { osdi_str(desc.name) } == name)
            .unwrap_or_else(|| panic!("module {name} was compiled"));
        match catch_unwind(AssertUnwindSafe(|| differences(desc, &module.points()))) {
            Ok(found) => {
                let found = found?;
                if !found.is_empty() {
                    said(format!("I(a, b) <+ {}:\n  {}", module.flow.text(), found.join("\n  ")));
                }
            }
            Err(_) => said("the set-up of the instance stopped".to_owned()),
        }
    }
    Ok(wrong)
}

fn report(wrong_ones: Vec<String>) {
    // every one with its first line, and the first of them with their text
    let heads: Vec<&str> =
        wrong_ones.iter().map(|it| it.split("\nmodule ").next().unwrap_or(it)).collect();
    assert!(
        wrong_ones.is_empty(),
        "{} differences:\n{}\nthe first of them:\n{}",
        wrong_ones.len(),
        heads.join("\n"),
        wrong_ones[..wrong_ones.len().min(6)].join("\n")
    );
}

/// The forms that a rule of the optimiser matches, each by its name
pub fn rewritten() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }
    let (x, y) = (Expr::X, Expr::Y);
    let lit = Expr::Literal;
    let exp_x = || call("exp", Expr::X);
    let cases: Vec<(&str, Expr)> = vec![
        // a sum times a factor is the sum of the two products
        (
            "sum_times_factor",
            binary('*', binary('+', lit(2.0), binary('*', lit(2.0), x.clone())), lit(0.5)),
        ),
        (
            "factor_times_sum",
            binary('*', lit(0.5), binary('+', lit(2.0), binary('*', lit(2.0), x.clone()))),
        ),
        (
            "sum_the_other_way",
            binary('*', binary('+', binary('*', lit(2.0), x.clone()), lit(2.0)), lit(0.5)),
        ),
        (
            "sum_of_a_quotient",
            binary('*', binary('+', lit(0.25), binary('/', x.clone(), lit(4.0))), lit(4.0)),
        ),
        (
            "smooth_step",
            binary(
                '*',
                lit(2.0),
                binary('+', lit(0.5), binary('*', lit(0.5), call("tanh", x.clone()))),
            ),
        ),
        (
            "sum_of_two_products",
            binary(
                '*',
                binary(
                    '+',
                    binary('*', lit(2.0), call("sqrt", exp_x())),
                    binary('*', lit(2.0), call("sqrt", exp_x())),
                ),
                lit(0.5),
            ),
        ),
        // ... and so is its derivative: the one by V(a, b) has the term of the other
        // potential at zero in the sum
        (
            "sum_of_two_potentials",
            binary('*', lit(0.5), binary('+', binary('*', lit(2.0), exp_x()), y.clone())),
        ),
        (
            "sum_of_two_potentials_function",
            binary(
                '*',
                lit(0.5),
                binary('+', call("sinh", binary('*', lit(2.0), x.clone())), y.clone()),
            ),
        ),
        (
            "sum_no_rule",
            binary('*', binary('+', lit(4.0), binary('*', lit(2.0), x.clone())), lit(0.5)),
        ),
        // the root of a square is the size of the value
        ("root_of_square", call("sqrt", binary('*', x.clone(), x.clone()))),
        ("root_of_power", call("sqrt", call2("pow", x.clone(), lit(2.0)))),
        (
            "root_of_square_of_sum",
            call(
                "sqrt",
                binary('*', binary('-', x.clone(), y.clone()), binary('-', x.clone(), y.clone())),
            ),
        ),
        ("square_of_root", binary('*', call("sqrt", exp_x()), call("sqrt", exp_x()))),
        // a function of its inverse: the argument on the part of the domain where the inner
        // function has one value for one argument
        ("asin_of_sin", call("asin", call("sin", x.clone()))),
        ("acos_of_cos", call("acos", call("cos", x.clone()))),
        ("atan_of_tan", call("atan", call("tan", x.clone()))),
        ("acosh_of_cosh", call("acosh", call("cosh", x.clone()))),
        ("asinh_of_sinh", call("asinh", call("sinh", x.clone()))),
        ("atanh_of_tanh", call("atanh", call("tanh", x.clone()))),
        ("sin_of_asin", call("sin", call("asin", binary('*', lit(0.25), x.clone())))),
        ("cos_of_acos", call("cos", call("acos", binary('*', lit(0.25), x.clone())))),
        ("tan_of_atan", call("tan", call("atan", x.clone()))),
        ("sinh_of_asinh", call("sinh", call("asinh", x.clone()))),
        ("cosh_of_acosh", call("cosh", call("acosh", binary('+', lit(4.0), x.clone())))),
        ("tanh_of_atanh", call("tanh", call("atanh", binary('*', lit(0.25), x.clone())))),
        ("ln_of_exp", call("ln", exp_x())),
        ("exp_of_ln", call("exp", call("ln", binary('+', lit(4.0), x.clone())))),
        ("log_of_power_of_ten", call("log", call2("pow", lit(10.0), x.clone()))),
        // a product and a quotient by the same value
        (
            "product_by_divisor",
            binary('/', binary('*', x.clone(), Expr::Parameter(0)), Expr::Parameter(0)),
        ),
        (
            "divisor_times_value",
            binary('/', binary('*', Expr::Parameter(0), x.clone()), Expr::Parameter(0)),
        ),
        (
            "quotient_times_divisor",
            binary('*', binary('/', x.clone(), Expr::Parameter(0)), Expr::Parameter(0)),
        ),
        (
            "divisor_times_quotient",
            binary('*', Expr::Parameter(0), binary('/', x.clone(), Expr::Parameter(0))),
        ),
        ("value_by_itself", binary('/', exp_x(), exp_x())),
        ("value_by_minus_itself", binary('/', exp_x(), Expr::Negated(boxed(exp_x())))),
        // sums and differences that leave one of their terms
        ("minus_itself", binary('+', binary('-', exp_x(), exp_x()), x.clone())),
        (
            "plus_minus_itself",
            binary('+', binary('+', exp_x(), Expr::Negated(boxed(exp_x()))), x.clone()),
        ),
        ("sum_minus_term", binary('-', binary('+', x.clone(), y.clone()), y.clone())),
        ("term_minus_sum", binary('-', x.clone(), binary('+', x.clone(), y.clone()))),
        ("term_minus_difference", binary('-', x.clone(), binary('-', x.clone(), y.clone()))),
        ("term_plus_difference", binary('+', x.clone(), binary('-', y.clone(), x.clone()))),
        ("difference_plus_term", binary('+', binary('-', y.clone(), x.clone()), x.clone())),
        (
            "differences_both_ways",
            binary(
                '+',
                binary('+', binary('-', x.clone(), y.clone()), binary('-', y.clone(), x.clone())),
                x.clone(),
            ),
        ),
        // products of three
        ("factors_make_one", binary('*', lit(2.0), binary('*', lit(0.5), x.clone()))),
        ("factors_make_one_outside", binary('*', binary('*', x.clone(), lit(2.0)), lit(0.5))),
        (
            "factor_of_parameters",
            binary('*', Expr::Parameter(0), binary('*', Expr::Parameter(1), x.clone())),
        ),
        // powers
        ("power_one", call2("pow", x.clone(), lit(1.0))),
        ("power_zero", binary('+', call2("pow", x.clone(), lit(0.0)), x.clone())),
        ("power_two", call2("pow", x.clone(), lit(2.0))),
        // rounding of a rounded value
        ("floor_of_ceil", call("floor", call("ceil", binary('*', lit(3.0), x.clone())))),
        ("ceil_of_floor", call("ceil", call("floor", binary('*', lit(3.0), x.clone())))),
    ];
    let modules: Vec<(String, Module)> =
        cases.into_iter().map(|(name, flow)| (name.to_owned(), Module::of(flow))).collect();
    for (name, module) in &modules {
        assert!(module.points().len() >= 2, "{name} says something at two points at least");
    }
    let mut wrong_ones = Vec::new();
    for compact in [true, false] {
        wrong_ones.extend(wrong("rewritten", &modules, compact)?);
    }
    report(wrong_ones);
    Ok(())
}

/// Expressions drawn at random: 40 modules of each seed
pub fn generated() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }
    let seeds = std::env::var("EXPRESSION_SEEDS").ok().and_then(|it| it.parse().ok()).unwrap_or(6);
    let mut wrong_ones = Vec::new();
    for seed in 0..seeds {
        let mut rng = Rng::new(seed);
        let mut modules = Vec::new();
        while modules.len() < 40 {
            let module = Generator { rng: &mut rng, variables: 0 }.module();
            // one that says something at three points, and whose flow depends on a potential
            let points = module.points();
            if points.len() >= 3 && points.iter().any(|(_, val)| val.size != [0.0; 2]) {
                modules.push((format!("e{}", modules.len()), module));
            }
        }
        for compact in [true, false] {
            wrong_ones.extend(wrong(&format!("seed{seed}"), &modules, compact)?);
        }
    }
    report(wrong_ones);
    Ok(())
}

/// A sum times a factor in a loop, with a term that is zero when the loop is entered.
///
/// The propagation of constants takes `pd` for the constant 0 at first: that is what
/// reaches the loop from above. A rule that makes `0.5 * (2.0 * ps + 0.0)` the constant 0
/// (the product of `ps` and `0.0` in the place of their sum) makes `t` zero, with which
/// `pd` stays zero the next time round: the assumption has confirmed itself, and the
/// module is compiled with `t = 0`. HiSIM2 was compiled with another drain current through
/// that rule: its statement `T1 = Vgp + beta_inv - 0.5e0 * ( 2.0e0 * Ps0 + Pds ) ;` reads a
/// `Pds` that is set to 0.0 in front of the loops of the model and assigned in them, and
/// with that 0.0 written as another number the model was compiled to the right current.
pub fn in_a_loop() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }
    // the name, the loop, and the flow with its derivatives by the two potentials
    type Flow = fn(f64, f64) -> (f64, [f64; 2]);
    let cases: [(&str, &str, Flow); 4] = [
        (
            "term_from_zero",
            "for (i = 0; i < 2; i = i + 1) begin t = 0.5 * (2.0 * ps + pd); pd = pd + 0.1 * t; end",
            |x, _| (1.05 * x, [1.05, 0.0]),
        ),
        (
            "term_from_zero_the_other_way",
            "for (i = 0; i < 2; i = i + 1) begin t = (pd + ps * 2.0) * 0.5; pd = pd + 0.1 * t; end",
            |x, _| (1.05 * x, [1.05, 0.0]),
        ),
        (
            "term_from_zero_while",
            "i = 0; while (i < 3) begin t = 0.5 * (2.0 * ps + pd); pd = 0.2 * t; i = i + 1; end",
            |x, _| (1.11 * x, [1.11, 0.0]),
        ),
        // the term is another potential after the first time round: no constant
        (
            "term_from_the_other_potential",
            "for (i = 0; i < 3; i = i + 1) begin t = 0.5 * (2.0 * ps + pd); pd = 0.5 * (pd + V(c, b)); end",
            |x, y| (x + 0.375 * y, [1.0, 0.375]),
        ),
    ];
    let tmp_dir = Utf8PathBuf::try_from(std::env::temp_dir())?;
    let mut wrong_ones = Vec::new();
    for compact in [true, false] {
        let mut text = "`include \"disciplines.vams\"\n".to_owned();
        for (name, body, _) in cases {
            write!(
                text,
                "module {name}(a, b, c);\n    inout a, b, c;\n    electrical a, b, c;\n    real \
                 ps, pd, t;\n    integer i;\n    analog begin\n        ps = V(a, b);\n        pd = \
                 0.0;\n        t = 0.0;\n        {body}\n        I(a, b) <+ t;\n    \
                 end\nendmodule\n"
            )
            .unwrap();
        }
        let root_file = tmp_dir.join(format!("openvaf_expressions_loop_{compact}.va"));
        std::fs::write(&root_file, text)?;
        let libs = compile_and_load_modules(&root_file, compact);
        for (name, body, flow) in cases {
            let desc = libs
                .iter()
                .find(|desc| unsafe { osdi_str(desc.name) } == name)
                .unwrap_or_else(|| panic!("module {name} was compiled"));
            let points: Vec<([f64; 2], Val)> = POINTS
                .iter()
                .map(|&point| {
                    let (v, d) = flow(point[0], point[1]);
                    let size = [d[0].abs(), d[1].abs()];
                    (point, Val { v, d, slack: 16.0 * (point[0].abs() + point[1].abs()), size })
                })
                .collect();
            let found = differences(desc, &points)?;
            if !found.is_empty() {
                wrong_ones.push(format!(
                    "loop, compact={compact}, {name}, {body}:\n  {}",
                    found.join("\n  ")
                ));
            }
        }
    }
    report(wrong_ones);
    Ok(())
}
