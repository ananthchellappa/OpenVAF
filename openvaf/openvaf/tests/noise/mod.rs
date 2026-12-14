//! Noise models made by a generator: what the compiled module is to a circuit in a small
//! signal analysis is what its statements say.
//!
//! Each module has the terminals a and b, up to three nets of its own, and statements drawn
//! from: conductances, charges, controlled and constant flows; branches with a potential
//! (`V(x, y) <+ r * I(x, y) + ...`); flows that are noise; variables that hold noise; and a
//! net that carries nothing but noise, with flows that its potential controls. A value of
//! noise is written with calls of `white_noise` and `flicker_noise`, factors (numbers,
//! parameters, potentials, flows, the temperature), sums and differences, `ddt` and `idt`,
//! functions with the value zero at zero, products of two such values, and variables. The
//! power of a source is a number, a parameter, a value of the operating point, or a variable
//! that holds one. A statement may stand under a condition of a parameter or of the
//! operating point, met or not.
//!
//! What the module is, is worked out here from its statements: the operating point with a
//! at 0.5 V and b at 0.125 V, the matrix over the nets and the flows of the branches with a
//! potential, and for each call of a noise function what it puts into the rows, as a
//! polynomial in s. Every call is a source of its own: two calls are not correlated, one
//! call that is read twice is. From that, with the other unknowns eliminated,
//!
//! - the flows into a and b for a volt at a and at b,
//! - the densities of the noise of the flows into a and b, and the density between the two,
//! - the part of those densities that the sources of one name make.
//!
//! The same is taken from the compiled module: its matrix, its noise sources with their
//! nodes and densities, whatever unknowns it has made. The two agree at three frequencies,
//! with `-s` and without, for one device and for `$mfactor` devices in parallel: m times the
//! flows and m times the densities.

use std::fmt::Write;
use std::panic::{catch_unwind, AssertUnwindSafe};

use camino::Utf8PathBuf;
use mini_harness::Result;

use crate::compile_and_load_modules;
use crate::ddt::{regular, solve, Cx};
use crate::load::{osdi_str, EvalFlags, OsdiDescriptor};
use crate::networks::{net, nets, Pair, Rng};

const TEMPERATURE: f64 = 300.0;
/// The potentials of a and b
const TERMINALS: [f64; 2] = [0.5, 0.125];
/// The powers of s that a value of noise can have as a factor: s^-2 to s^3
const LOWEST: i32 = -2;
const ORDERS: usize = 6;

/// The coefficients of s^-2 to s^3
type Poly = [f64; ORDERS];
/// A value that is linear in the noise sources: a polynomial in s for each of them
type Linear = Vec<Poly>;

/// The operating point: the potentials of the nets and the flows of the branches with a
/// potential
struct Op {
    nets: Vec<f64>,
    flows: Vec<f64>,
}

/// A value of the operating point
#[derive(Clone, Debug)]
enum Quantity {
    Literal(f64),
    Parameter(&'static str, f64),
    Potential(Pair),
    /// The flow of a branch with a potential, by its place among them
    Flow(usize),
    Temperature,
    /// The variable `p{n}`, which holds the quantity
    Variable(usize, Box<Quantity>),
    Abs(Box<Quantity>),
    /// `sqrt(1.0 + V(x, y) * V(x, y))`: a root with a slope at every potential (the slope of
    /// `sqrt(abs(V(x, y)))` has no value at zero, where a simulator starts)
    Root(Pair),
    Times(Box<Quantity>, Box<Quantity>),
}

impl Quantity {
    fn text(&self, series: &[Pair]) -> String {
        match self {
            Quantity::Literal(value) if *value < 0.0 => format!("({value:?})"),
            Quantity::Literal(value) => format!("{value:?}"),
            Quantity::Parameter(name, _) => (*name).to_owned(),
            Quantity::Potential(pair) => format!("V({})", nets(*pair)),
            Quantity::Flow(branch) => format!("I({})", nets(series[*branch])),
            Quantity::Temperature => "$temperature".to_owned(),
            Quantity::Variable(var, _) => format!("p{var}"),
            Quantity::Abs(of) => format!("abs({})", of.text(series)),
            Quantity::Root(pair) => {
                let potential = format!("V({})", nets(*pair));
                format!("sqrt(1.0 + {potential} * {potential})")
            }
            Quantity::Times(x, y) => format!("{} * {}", x.text(series), y.text(series)),
        }
    }

    /// Whether the quantity is more than what rounding leaves of a potential or a flow that
    /// is zero: a power that is zero at the operating point has the value that the
    /// simulator's own rounding gives it, which nothing can be compared with.
    fn settled(&self, op: &Op) -> bool {
        let largest =
            op.nets.iter().chain(&op.flows).fold(0.0f64, |largest, value| largest.max(value.abs()));
        let settled = |value: f64| value == 0.0 || value.abs() >= 1e-9 * largest;
        match self {
            Quantity::Literal(_) | Quantity::Parameter(..) | Quantity::Temperature => true,
            Quantity::Potential(_) | Quantity::Flow(_) => settled(self.at(op)),
            Quantity::Root(_) => true,
            Quantity::Variable(_, of) | Quantity::Abs(of) => of.settled(op),
            Quantity::Times(x, y) => x.settled(op) && y.settled(op),
        }
    }

    /// Whether a potential or a flow in the quantity is exactly zero at the operating point.
    /// The compiled module is asked at that point and is given the zero. A simulator finds
    /// the point itself, and what its solver leaves of the zero is the power of the source:
    /// nothing with one solver and 1e-17 V with another, which two derivatives multiply by
    /// the square of the frequency.
    fn zero(&self, op: &Op) -> bool {
        match self {
            Quantity::Literal(_)
            | Quantity::Parameter(..)
            | Quantity::Temperature
            | Quantity::Root(_) => false,
            Quantity::Potential(_) | Quantity::Flow(_) => self.at(op) == 0.0,
            Quantity::Variable(_, of) | Quantity::Abs(of) => of.zero(op),
            Quantity::Times(x, y) => x.zero(op) || y.zero(op),
        }
    }

    fn at(&self, op: &Op) -> f64 {
        match self {
            Quantity::Literal(value) | Quantity::Parameter(_, value) => *value,
            Quantity::Potential((hi, lo)) => op.nets[*hi] - lo.map_or(0.0, |lo| op.nets[lo]),
            Quantity::Flow(branch) => op.flows[*branch],
            Quantity::Temperature => TEMPERATURE,
            Quantity::Variable(_, of) => of.at(op),
            Quantity::Abs(of) => of.at(op).abs(),
            Quantity::Root(pair) => {
                let potential = Quantity::Potential(*pair).at(op);
                (1.0 + potential * potential).sqrt()
            }
            Quantity::Times(x, y) => x.at(op) * y.at(op),
        }
    }
}

/// A call of a noise function: `white_noise(power)` or `flicker_noise(power, exponent)`,
/// with a name or without one
#[derive(Clone, Debug)]
struct Source {
    power: Quantity,
    exponent: Option<Quantity>,
    name: Option<&'static str>,
}

impl Source {
    fn text(&self, series: &[Pair]) -> String {
        let name = self.name.map_or(String::new(), |name| format!(", \"{name}\""));
        let power = self.power.text(series);
        match &self.exponent {
            None => format!("white_noise({power}{name})"),
            Some(exponent) => format!("flicker_noise({power}, {}{name})", exponent.text(series)),
        }
    }

    fn density(&self, op: &Op, frequency: f64) -> f64 {
        let power = self.power.at(op);
        match &self.exponent {
            None => power,
            Some(exponent) => power / frequency.powf(exponent.at(op)),
        }
    }
}

/// Functions with the value zero at zero, `#` for the argument, and their slopes there
const FUNCTIONS: [(&str, f64); 9] = [
    ("sin(#)", 1.0),
    ("tanh(#)", 1.0),
    ("(exp(#) - 1.0)", 1.0),
    ("(limexp(#) - 1.0)", 1.0),
    ("ln(1.0 + #)", 1.0),
    ("atan(#)", 1.0),
    ("sinh(2.0 * #)", 2.0),
    ("(1.0 - cos(#))", 0.0),
    ("pow(#, 2.0)", 0.0),
];

/// A value of noise: zero in every large signal analysis
#[derive(Clone, Debug)]
enum Expr {
    /// A call of a noise function, by its place among the calls of the module: every place
    /// is written once
    Source(usize),
    /// The variable `x{n}`
    Variable(usize),
    /// `q * E`, `E * q` and `E / q`
    Scaled(Quantity, Box<Expr>, usize),
    Negated(Box<Expr>),
    /// `E + F`, and `E - F` with `true`
    Sum(Box<Expr>, Box<Expr>, bool),
    Ddt(Box<Expr>),
    Idt(Box<Expr>),
    Function(&'static str, f64, Box<Expr>),
    /// `E * F`: of the second order, nothing in a small signal analysis
    Product(Box<Expr>, Box<Expr>),
}

impl Expr {
    fn text(&self, sources: &[Source], series: &[Pair]) -> String {
        let text = |expr: &Expr| expr.text(sources, series);
        match self {
            Expr::Source(source) => sources[*source].text(series),
            Expr::Variable(var) => format!("x{var}"),
            Expr::Scaled(by, of, 0) => format!("({} * {})", by.text(series), text(of)),
            Expr::Scaled(by, of, 1) => format!("({} * {})", text(of), by.text(series)),
            Expr::Scaled(by, of, _) => format!("({} / ({}))", text(of), by.text(series)),
            Expr::Negated(of) => format!("(-{})", text(of)),
            Expr::Sum(x, y, minus) => {
                format!("({} {} {})", text(x), if *minus { "-" } else { "+" }, text(y))
            }
            Expr::Ddt(of) => format!("ddt({})", text(of)),
            Expr::Idt(of) => format!("idt({}, 0.0)", text(of)),
            Expr::Function(form, _, of) => form.replace('#', &text(of)),
            Expr::Product(x, y) => format!("({} * {})", text(x), text(y)),
        }
    }

    /// What the value is of each source, with the variables as they are where it is written.
    /// With `sizes` every factor and every term counts with its size: what the value would
    /// be if nothing in it cancelled.
    fn linear(&self, op: &Op, variables: &[Linear], sources: usize, sizes: bool) -> Linear {
        let of = |expr: &Expr| expr.linear(op, variables, sources, sizes);
        let size = |factor: f64| if sizes { factor.abs() } else { factor };
        let scaled = |mut value: Linear, by: f64| {
            for coefficient in value.iter_mut().flatten() {
                *coefficient *= by;
            }
            value
        };
        match self {
            Expr::Source(source) => {
                let mut value = vec![[0.0; ORDERS]; sources];
                value[*source][-LOWEST as usize] = 1.0;
                value
            }
            Expr::Variable(var) => variables[*var].clone(),
            Expr::Scaled(by, inner, form) => {
                let by = by.at(op);
                scaled(of(inner), size(if *form == 2 { 1.0 / by } else { by }))
            }
            Expr::Negated(inner) => scaled(of(inner), size(-1.0)),
            Expr::Sum(x, y, minus) => {
                let mut value = of(x);
                let sign = size(if *minus { -1.0 } else { 1.0 });
                for (poly, other) in value.iter_mut().zip(of(y)) {
                    for (coefficient, other) in poly.iter_mut().zip(other) {
                        *coefficient += sign * other;
                    }
                }
                value
            }
            Expr::Ddt(inner) => {
                let mut value = of(inner);
                for poly in &mut value {
                    assert_eq!(poly[ORDERS - 1], 0.0, "a power of s above the highest");
                    poly.rotate_right(1);
                }
                value
            }
            Expr::Idt(inner) => {
                let mut value = of(inner);
                for poly in &mut value {
                    assert_eq!(poly[0], 0.0, "a power of s under the lowest");
                    poly.rotate_left(1);
                }
                value
            }
            Expr::Function(_, slope, inner) => scaled(of(inner), size(*slope)),
            Expr::Product(..) => vec![[0.0; ORDERS]; sources],
        }
    }

    /// The factors of the value that are values of the operating point
    fn factors<'a>(&'a self, found: &mut Vec<&'a Quantity>) {
        match self {
            Expr::Source(_) | Expr::Variable(_) => (),
            Expr::Scaled(by, of, _) => {
                found.push(by);
                of.factors(found);
            }
            Expr::Negated(of) | Expr::Ddt(of) | Expr::Idt(of) | Expr::Function(_, _, of) => {
                of.factors(found)
            }
            Expr::Sum(x, y, _) | Expr::Product(x, y) => {
                x.factors(found);
                y.factors(found);
            }
        }
    }

    /// The lowest and the highest power of s that the value can have as a factor
    fn orders(&self, variables: &[(i32, i32)]) -> (i32, i32) {
        match self {
            Expr::Source(_) => (0, 0),
            Expr::Variable(var) => variables[*var],
            Expr::Scaled(_, of, _) | Expr::Negated(of) | Expr::Function(_, _, of) => {
                of.orders(variables)
            }
            Expr::Sum(x, y, _) | Expr::Product(x, y) => {
                let (x, y) = (x.orders(variables), y.orders(variables));
                (x.0.min(y.0), x.1.max(y.1))
            }
            Expr::Ddt(of) => {
                let (lowest, highest) = of.orders(variables);
                (lowest + 1, highest + 1)
            }
            Expr::Idt(of) => {
                let (lowest, highest) = of.orders(variables);
                (lowest - 1, highest - 1)
            }
        }
    }
}

#[derive(Clone, Debug)]
enum Stmt {
    /// `I(to) <+ g * V(of);`, and `I(to) <+ ddt(g * V(of));` with `charge`
    Flow { to: Pair, g: f64, of: Pair, charge: bool },
    /// `I(to) <+ c;`
    Constant { to: Pair, c: f64 },
    /// `I(to) <+ gain * V(n);` for the net n that carries nothing but noise
    Controlled { to: Pair, gain: Quantity },
    /// `I(to) <+ E;`, and `I(to) <+ g * V(to) + E;` with `beside`
    Noise { to: Pair, value: Expr, beside: Option<f64> },
    /// `V(to) <+ r * I(to) + E;` for a branch with a potential, by its place among them
    Series { branch: usize, value: Option<Expr> },
    /// `x{var} = E;`
    Assign { var: usize, value: Expr },
    /// `p{var} = q;`
    Power { var: usize, value: Quantity },
}

/// The condition that a statement stands under
#[derive(Clone, Copy, Debug, PartialEq)]
enum Guard {
    None,
    ParamMet,
    ParamNotMet,
    /// In the `else` of a condition of a parameter that is not met
    ParamElse,
    BiasMet,
    BiasNotMet,
}

impl Guard {
    fn new(rng: &mut Rng) -> Guard {
        match rng.below(12) {
            0 => Guard::ParamMet,
            1 => Guard::ParamNotMet,
            2 => Guard::ParamElse,
            3 => Guard::BiasMet,
            4 => Guard::BiasNotMet,
            _ => Guard::None,
        }
    }

    fn text(self) -> &'static str {
        match self {
            Guard::None => "",
            Guard::ParamMet => "if (sw > 0.5) ",
            Guard::ParamNotMet => "if (sw < 0.5) ",
            Guard::ParamElse => "if (sw < 0.5) begin end else ",
            Guard::BiasMet => "if (V(a, b) > 0.25) ",
            Guard::BiasNotMet => "if (V(a, b) > 0.5) ",
        }
    }

    fn met(self) -> bool {
        !matches!(self, Guard::ParamNotMet | Guard::BiasNotMet)
    }

    /// Whether `ddt` and `idt` may stand under it: not under a condition of the operating
    /// point
    fn operators(self) -> bool {
        !matches!(self, Guard::BiasMet | Guard::BiasNotMet)
    }
}

struct Module {
    /// a, b and the nets of the module
    nets: usize,
    /// The net that carries nothing but noise
    node: Option<usize>,
    /// The branches with a potential, and the `r` of each
    series: Vec<Pair>,
    resistances: Vec<f64>,
    sources: Vec<Source>,
    /// The variables that hold noise: the powers of s that each can have as a factor
    ranges: Vec<(i32, i32)>,
    /// The number of variables that hold a power
    powers: usize,
    stmts: Vec<(Guard, Stmt)>,
}

const VALUES: [f64; 7] = [0.5, 1.0, 2.0, 0.25, 4.0, 1e3, 1e-3];

impl Module {
    fn new(rng: &mut Rng) -> Module {
        let inner = 1 + rng.below(3);
        let nets = 2 + inner;
        let node = rng.chance(2).then_some(nets - 1);
        let mut module = Module {
            nets,
            node,
            series: Vec::new(),
            resistances: Vec::new(),
            sources: Vec::new(),
            ranges: Vec::new(),
            powers: 0,
            stmts: Vec::new(),
        };

        for _ in 0..[0, 0, 1, 1, 2][rng.below(5)] {
            let pair = module.pair(rng);
            if module.free(pair) {
                module.series.push(pair);
                module.resistances.push(rng.pick(&[0.5, 1.0, 2.0, 1e3, 0.0, 0.0]));
            }
        }

        // a conductance at every net of the module; the net of the noise has one to the
        // reference node, and a charge in half of the modules
        for hi in 2..nets {
            if Some(hi) == node {
                let to = (hi, None);
                module.push(Stmt::Flow { to, g: rng.pick(&VALUES), of: to, charge: false });
                if rng.chance(2) {
                    let g = rng.pick(&[1e-12, 1e-9, 1e-6]);
                    module.push(Stmt::Flow { to, g, of: to, charge: true });
                }
                continue;
            }
            for _ in 0..4 {
                let to = (hi, if rng.chance(3) { None } else { Some(module.regular(rng)) });
                if to.1 != Some(hi) && module.free(to) {
                    module.push(Stmt::Flow { to, g: rng.pick(&VALUES), of: to, charge: false });
                    break;
                }
            }
        }

        let mut pending = 0;
        for _ in 0..2 + rng.below(5) {
            if pending < module.series.len() && rng.chance(3) {
                module.potential(rng, pending);
                pending += 1;
            }
            match rng.below(12) {
                0..=2 => module.assign(rng),
                3..=7 => module.noise(rng, None),
                8 if node.is_some() => module.controlled(rng),
                8 => module.noise(rng, None),
                9 => {
                    let (to, of) = (module.open(rng), module.pair(rng));
                    let g = rng.pick(&VALUES) * if rng.chance(3) { -1.0 } else { 1.0 };
                    module.push(Stmt::Flow { to, g, of, charge: false });
                }
                10 => {
                    let to = module.open(rng);
                    let of = if rng.chance(3) { module.pair(rng) } else { to };
                    let g = rng.pick(&[1e-12, 1e-9, 1e-6]);
                    module.push(Stmt::Flow { to, g, of, charge: true });
                }
                _ => {
                    let to = module.open(rng);
                    module.push(Stmt::Constant { to, c: rng.pick(&[1e-3, -0.5, 2.0]) });
                }
            }
        }
        for branch in pending..module.series.len() {
            module.potential(rng, branch);
        }

        // the net of the noise gets some, and something reads it
        if let Some(node) = node {
            let into = |stmt: &Stmt| matches!(stmt, Stmt::Noise { to, .. } if to.0 == node);
            if !module.stmts.iter().any(|(guard, stmt)| guard.met() && into(stmt)) {
                module.noise(rng, Some(node));
            }
            let reads = |stmt: &Stmt| matches!(stmt, Stmt::Controlled { .. });
            if !module.stmts.iter().any(|(guard, stmt)| guard.met() && reads(stmt)) {
                module.controlled(rng);
                let last = module.stmts.len() - 1;
                module.stmts[last].0 = Guard::None;
            }
        }
        // and every module has noise
        if module.sources.is_empty() {
            module.noise(rng, None);
        }
        module
    }

    fn push(&mut self, stmt: Stmt) {
        self.stmts.push((Guard::None, stmt));
    }

    /// One of a, b and the nets of the module that is not the net of the noise
    fn regular(&self, rng: &mut Rng) -> usize {
        loop {
            let net = rng.below(self.nets);
            if Some(net) != self.node {
                break net;
            }
        }
    }

    /// Two of those nets, or one of them and the reference node
    fn pair(&self, rng: &mut Rng) -> Pair {
        loop {
            let hi = self.regular(rng);
            let lo = if rng.chance(3) { None } else { Some(self.regular(rng)) };
            if lo != Some(hi) {
                break (hi, lo);
            }
        }
    }

    /// Whether the branch has no potential, so that it can have a flow
    fn free(&self, to: Pair) -> bool {
        !self.series.iter().any(|&(x, y)| (x, y) == to || Some(x) == to.1 && y == Some(to.0))
    }

    /// A branch that can have a flow
    fn open(&self, rng: &mut Rng) -> Pair {
        for _ in 0..50 {
            let to = self.pair(rng);
            if self.free(to) {
                return to;
            }
        }
        // one of (a, b), a and b to the reference node is free with two branches taken
        [(0, Some(1)), (0, None), (1, None)].into_iter().find(|&to| self.free(to)).unwrap()
    }

    fn potential_of(&self, rng: &mut Rng) -> Quantity {
        Quantity::Potential(self.pair(rng))
    }

    /// A value of the operating point, of any sign
    fn bias(&self, rng: &mut Rng) -> Quantity {
        match rng.below(6) {
            0 if !self.series.is_empty() => Quantity::Flow(rng.below(self.series.len())),
            1 => {
                Quantity::Times(Box::new(self.potential_of(rng)), Box::new(self.potential_of(rng)))
            }
            2 => Quantity::Abs(Box::new(self.potential_of(rng))),
            3 => Quantity::Root(self.pair(rng)),
            4 => Quantity::Temperature,
            _ => self.potential_of(rng),
        }
    }

    fn factor(&self, rng: &mut Rng) -> Quantity {
        let number =
            |rng: &mut Rng| Quantity::Literal(rng.pick(&[2.0, 0.5, -1.5, 3.0, 1e3, 1e-3, -1.0]));
        match rng.below(8) {
            0 => Quantity::Parameter("k1", 3.0),
            1 => Quantity::Parameter("k2", -0.25),
            2 => self.bias(rng),
            3 => Quantity::Times(Box::new(number(rng)), Box::new(self.bias(rng))),
            _ => number(rng),
        }
    }

    /// A power, not negative; one in five is held by a variable
    fn power(&mut self, rng: &mut Rng) -> Quantity {
        let base = Box::new(if rng.chance(4) {
            Quantity::Parameter("pw", 1e-20)
        } else {
            Quantity::Literal(rng.pick(&[1e-24, 1e-20, 4e-18, 1e-12, 1.0]))
        });
        let power = match rng.below(8) {
            0 => Quantity::Times(base, Box::new(Quantity::Abs(Box::new(self.bias(rng))))),
            1 => {
                let potential = Box::new(self.potential_of(rng));
                Quantity::Times(base, Box::new(Quantity::Times(potential.clone(), potential)))
            }
            2 => Quantity::Times(base, Box::new(Quantity::Temperature)),
            3 => Quantity::Times(
                Box::new(Quantity::Literal(3.2e-19)),
                Box::new(Quantity::Abs(Box::new(self.bias(rng)))),
            ),
            _ => *base,
        };
        if rng.chance(5) {
            let var = self.powers;
            self.powers += 1;
            self.push(Stmt::Power { var, value: power.clone() });
            Quantity::Variable(var, Box::new(power))
        } else {
            power
        }
    }

    /// A new call of a noise function; one in four is written like an earlier one
    fn source(&mut self, rng: &mut Rng) -> usize {
        if !self.sources.is_empty() && rng.chance(4) {
            let again = self.sources[rng.below(self.sources.len())].clone();
            self.sources.push(again);
        } else {
            let power = self.power(rng);
            let exponent = rng.chance(3).then(|| match rng.below(5) {
                0 => Quantity::Parameter("ef", 1.0),
                1 => Quantity::Times(
                    Box::new(Quantity::Literal(2.0)),
                    Box::new(Quantity::Abs(Box::new(Quantity::Potential((0, Some(1)))))),
                ),
                _ => Quantity::Literal(rng.pick(&[1.0, 0.0, 2.0, 0.8, 1.2])),
            });
            let name = (!rng.chance(3)).then(|| ["n", "thermal", "shot", "f"][rng.below(4)]);
            self.sources.push(Source { power, exponent, name });
        }
        self.sources.len() - 1
    }

    /// A value of noise, of at most `depth` operations
    fn value(&mut self, rng: &mut Rng, depth: usize, operators: bool) -> Expr {
        if depth == 0 || rng.chance(3) {
            return if !self.ranges.is_empty() && rng.chance(3) {
                Expr::Variable(rng.below(self.ranges.len()))
            } else {
                Expr::Source(self.source(rng))
            };
        }
        let inner = Box::new(self.value(rng, depth - 1, operators));
        let (lowest, highest) = inner.orders(&self.ranges);
        match rng.below(14) {
            0..=3 => Expr::Scaled(self.factor(rng), inner, rng.below(2)),
            4 => {
                let by = if rng.chance(3) {
                    Quantity::Parameter("k1", 3.0)
                } else {
                    Quantity::Literal(rng.pick(&[2.0, 0.5, -4.0, 1e3]))
                };
                Expr::Scaled(by, inner, 2)
            }
            5 => Expr::Negated(inner),
            6 | 7 => {
                let other = Box::new(self.value(rng, depth - 1, operators));
                Expr::Sum(inner, other, rng.chance(2))
            }
            8 | 9 if operators && highest < LOWEST + ORDERS as i32 - 1 => Expr::Ddt(inner),
            10 if operators && lowest > LOWEST => Expr::Idt(inner),
            11 | 12 => {
                let (form, slope) = FUNCTIONS[rng.below(FUNCTIONS.len())];
                Expr::Function(form, slope, inner)
            }
            13 => Expr::Product(inner, Box::new(self.value(rng, depth - 1, operators))),
            _ => Expr::Scaled(self.factor(rng), inner, 0),
        }
    }

    /// `x{n} = E;` for a new variable, or for one that has a value, which `E` may read
    fn assign(&mut self, rng: &mut Rng) {
        let fresh = self.ranges.is_empty() || self.ranges.len() < 3 && rng.chance(2);
        let guard = if fresh { Guard::None } else { Guard::new(rng) };
        let value = self.value(rng, 3, guard.operators());
        let (lowest, highest) = value.orders(&self.ranges);
        let var = if fresh {
            self.ranges.push((lowest, highest));
            self.ranges.len() - 1
        } else {
            let var = rng.below(self.ranges.len());
            let range = &mut self.ranges[var];
            *range = (range.0.min(lowest), range.1.max(highest));
            var
        };
        self.stmts.push((guard, Stmt::Assign { var, value }));
    }

    /// `I(to) <+ E;`, into the net `into` and out of the reference node where one is given
    fn noise(&mut self, rng: &mut Rng, into: Option<usize>) {
        let guard = if into.is_some() { Guard::None } else { Guard::new(rng) };
        let value = self.value(rng, 3, guard.operators());
        let to = match (into, self.node) {
            (Some(net), _) => (net, None),
            (None, Some(node)) if rng.chance(5) => (node, None),
            _ => self.open(rng),
        };
        let beside = (Some(to.0) != self.node && rng.chance(4)).then(|| rng.pick(&VALUES));
        self.stmts.push((guard, Stmt::Noise { to, value, beside }));
    }

    /// `I(to) <+ gain * V(n);` for the net n of the noise
    fn controlled(&mut self, rng: &mut Rng) {
        let stmt = Stmt::Controlled { to: self.open(rng), gain: self.factor(rng) };
        self.stmts.push((Guard::new(rng), stmt));
    }

    /// `V(to) <+ r * I(to) + E;`: without `r` there is an `E`
    fn potential(&mut self, rng: &mut Rng, branch: usize) {
        let noisy = self.resistances[branch] == 0.0 || rng.chance(2);
        let value = noisy.then(|| self.value(rng, 3, true));
        self.push(Stmt::Series { branch, value });
    }

    fn text(&self, name: &str) -> String {
        let mut body = String::new();
        let value = |expr: &Expr| expr.text(&self.sources, &self.series);
        for (guard, stmt) in &self.stmts {
            let line = match stmt {
                Stmt::Flow { to, g, of, charge: false } => {
                    format!("I({}) <+ {g:?} * V({});", nets(*to), nets(*of))
                }
                Stmt::Flow { to, g, of, charge: true } => {
                    format!("I({}) <+ ddt({g:?} * V({}));", nets(*to), nets(*of))
                }
                Stmt::Constant { to, c } => format!("I({}) <+ {c:?};", nets(*to)),
                Stmt::Controlled { to, gain } => format!(
                    "I({}) <+ {} * V({});",
                    nets(*to),
                    gain.text(&self.series),
                    net(self.node.unwrap())
                ),
                Stmt::Noise { to, value: noise, beside } => {
                    let to = nets(*to);
                    match beside {
                        Some(g) => format!("I({to}) <+ {g:?} * V({to}) + {};", value(noise)),
                        None => format!("I({to}) <+ {};", value(noise)),
                    }
                }
                Stmt::Series { branch, value: noise } => {
                    let to = nets(self.series[*branch]);
                    let r = self.resistances[*branch];
                    match noise {
                        Some(noise) if r == 0.0 => format!("V({to}) <+ {};", value(noise)),
                        Some(noise) => format!("V({to}) <+ {r:?} * I({to}) + {};", value(noise)),
                        None => format!("V({to}) <+ {r:?} * I({to});"),
                    }
                }
                Stmt::Assign { var, value: noise } => format!("x{var} = {};", value(noise)),
                Stmt::Power { var, value } => format!("p{var} = {};", value.text(&self.series)),
            };
            writeln!(body, "        {}{line}", guard.text()).unwrap();
        }
        let own: Vec<String> = (2..self.nets).map(net).collect();
        let variables: Vec<String> = (0..self.ranges.len())
            .map(|var| format!("x{var}"))
            .chain((0..self.powers).map(|var| format!("p{var}")))
            .collect();
        let variables = if variables.is_empty() {
            String::new()
        } else {
            format!("    real {};\n", variables.join(", "))
        };
        format!(
            "module {name}(a, b);\n    inout a, b;\n    electrical a, b;\n    electrical {};\n    \
             parameter real sw = 1.0;\n    parameter real k1 = 3.0;\n    parameter real k2 = \
             -0.25;\n    parameter real pw = 1e-20;\n    parameter real ef = 1.0;\n{variables}    \
             analog begin\n{body}    end\nendmodule\n",
            own.join(", ")
        )
    }

    /// The name of the unknown that is the flow of a branch with a potential
    fn flow(&self, branch: usize) -> String {
        format!("flow({})", nets(self.series[branch]).replace(", ", ","))
    }

    /// What the statements say; `None` for a module without one operating point, and for
    /// one in which a power or a factor of the noise is what rounding leaves of a zero
    fn reference(&self) -> Option<Reference> {
        let size = self.nets + self.series.len();
        let mut flows = vec![vec![0.0; size]; size];
        let mut charges = vec![vec![0.0; size]; size];
        let mut constant = vec![0.0; size];
        // the largest of the conductances
        let mut largest = 1.0f64;
        let ends = |(hi, lo): Pair| [(Some(hi), 1.0), (lo, -1.0)];
        let met = || self.stmts.iter().filter(|(guard, _)| guard.met()).map(|(_, stmt)| stmt);
        for stmt in met() {
            let (to, g, of, charge) = match *stmt {
                Stmt::Flow { to, g, of, charge } => (to, g, of, charge),
                Stmt::Noise { to, beside: Some(g), .. } => (to, g, to, false),
                Stmt::Constant { to, c } => {
                    for (row, into) in ends(to) {
                        if let Some(row) = row {
                            constant[row] += into * c;
                        }
                    }
                    continue;
                }
                // the flow of the branch leaves its first net; its equation is the potential
                // of the branch less what is contributed
                Stmt::Series { branch, .. } => {
                    let row = self.nets + branch;
                    for (node, sign) in ends(self.series[branch]) {
                        if let Some(node) = node {
                            flows[node][row] += sign;
                            flows[row][node] += sign;
                        }
                    }
                    flows[row][row] -= self.resistances[branch];
                    continue;
                }
                _ => continue,
            };
            let matrix = if charge { &mut charges } else { &mut flows };
            for (row, into) in ends(to) {
                for (col, sign) in ends(of) {
                    if let (Some(row), Some(col)) = (row, col) {
                        matrix[row][col] += into * sign * g;
                    }
                }
            }
            if !charge {
                largest = largest.max(g.abs());
            }
        }

        // the operating point: a and b are given, the other unknowns from their equations
        let given =
            |row: usize| -> f64 { (0..2).map(|col| flows[row][col] * TERMINALS[col]).sum() };
        let matrix: Vec<Vec<Cx>> =
            (2..size).map(|row| (2..size).map(|col| Cx(flows[row][col], 0.0)).collect()).collect();
        let rhs = (2..size).map(|row| Cx(-constant[row] - given(row), 0.0)).collect();
        // a group of nets that nothing ties to the others has no operating point
        if !regular(&matrix) {
            return None;
        }
        let mut values = TERMINALS.to_vec();
        values.extend(solve(matrix, rhs)?.iter().map(|value| value.0));
        if values.iter().any(|value| !value.is_finite() || value.abs() > 100.0) {
            return None;
        }
        let leaving = [0, 1].map(|row| {
            constant[row] + flows[row].iter().zip(&values).map(|(g, value)| g * value).sum::<f64>()
        });
        let op = Op { nets: values[..self.nets].to_vec(), flows: values[self.nets..].to_vec() };
        // no power, exponent or factor is what rounding leaves of a zero
        let mut quantities: Vec<&Quantity> = Vec::new();
        for source in &self.sources {
            quantities.push(&source.power);
            quantities.extend(&source.exponent);
        }
        for (_, stmt) in &self.stmts {
            match stmt {
                Stmt::Controlled { gain, .. } => quantities.push(gain),
                Stmt::Noise { value, .. }
                | Stmt::Assign { value, .. }
                | Stmt::Series { value: Some(value), .. } => value.factors(&mut quantities),
                _ => (),
            }
        }
        if !quantities.iter().all(|quantity| quantity.settled(&op)) {
            return None;
        }
        let zero = quantities.iter().any(|quantity| quantity.zero(&op));

        // the noise, with the variables as the statements leave them one after the other
        let count = self.sources.len();
        let mut variables: Vec<Linear> = vec![vec![[0.0; ORDERS]; count]; self.ranges.len()];
        let mut variable_sizes = variables.clone();
        let mut put = vec![vec![[0.0; ORDERS]; size]; count];
        let mut put_sizes = put.clone();
        let add = |put: &mut Vec<Vec<Poly>>, row: usize, sign: f64, value: &Linear| {
            for (source, poly) in value.iter().enumerate() {
                for (order, coefficient) in poly.iter().enumerate() {
                    put[source][row][order] += sign * coefficient;
                }
            }
        };
        for stmt in met() {
            match stmt {
                Stmt::Assign { var, value } => {
                    let sizes = value.linear(&op, &variable_sizes, count, true);
                    let value = value.linear(&op, &variables, count, false);
                    variables[*var] = value;
                    variable_sizes[*var] = sizes;
                }
                Stmt::Noise { to, value, .. } => {
                    let sizes = value.linear(&op, &variable_sizes, count, true);
                    let value = value.linear(&op, &variables, count, false);
                    for (row, into) in ends(*to) {
                        if let Some(row) = row {
                            add(&mut put, row, into, &value);
                            add(&mut put_sizes, row, 1.0, &sizes);
                        }
                    }
                }
                Stmt::Series { branch, value: Some(value) } => {
                    let row = self.nets + branch;
                    add(&mut put, row, -1.0, &value.linear(&op, &variables, count, false));
                    add(&mut put_sizes, row, 1.0, &value.linear(&op, &variable_sizes, count, true));
                }
                Stmt::Controlled { to, gain } => {
                    let gain = gain.at(&op);
                    for (row, into) in ends(*to) {
                        if let Some(row) = row {
                            flows[row][self.node.unwrap()] += into * gain;
                        }
                    }
                    largest = largest.max(gain.abs());
                }
                _ => (),
            }
        }
        Some(Reference { op, leaving, flows, charges, put, put_sizes, largest, zero })
    }
}

struct Reference {
    op: Op,
    /// The flows that leave a and b at the operating point
    leaving: [f64; 2],
    flows: Vec<Vec<f64>>,
    charges: Vec<Vec<f64>>,
    /// What each source puts into each row
    put: Vec<Vec<Poly>>,
    /// The same if nothing in it cancelled, and the largest of the conductances: rounding
    /// leaves an error in proportion to these
    put_sizes: Vec<Vec<Poly>>,
    largest: f64,
    /// A power, an exponent or a factor of the noise is a potential or a flow that is
    /// exactly zero at the operating point (see [`Quantity::zero`])
    zero: bool,
}

/// What a module is to a circuit at one frequency
struct Seen {
    /// The flow into a and b for a volt at a, and for a volt at b
    flows: [[Cx; 2]; 2],
    /// The densities of the noise of the flows into a and b, and the density between them
    noise: [f64; 2],
    between: Cx,
    /// The same of the sources of one name
    named: Vec<(String, [f64; 2])>,
    /// What the flows and the densities would be if nothing in them cancelled: the sums of
    /// the sizes of their terms. Rounding leaves an error in proportion to those, which is
    /// all there is where a flow is zero because two parts of it are equal.
    rough_flow: f64,
    rough_noise: f64,
    /// What rounding can leave in a flow and in a density (see [`Reference::seen`])
    rounding_flow: f64,
    rounding_noise: f64,
}

/// What a module is to a circuit, from its matrix over its unknowns (a and b first) and
/// its noise sources: the name, the density and what the source puts into the rows of each.
/// `None` for a matrix of the other unknowns without an inverse.
fn seen(matrix: &[Vec<Cx>], sources: &[(String, f64, Vec<Cx>)]) -> Option<Seen> {
    let size = matrix.len();
    let inner: Vec<Vec<Cx>> = (2..size).map(|row| matrix[row][2..].to_vec()).collect();
    // the flows into a and b for what `column` puts into the rows, and the sums of the
    // sizes of their terms
    let eliminated = |column: &dyn Fn(usize) -> Cx| -> Option<([Cx; 2], f64)> {
        let rhs = (2..size).map(|row| column(row).times(-1.0)).collect();
        let others = solve(inner.clone(), rhs)?;
        let mut rough = 0.0;
        let flows = [0, 1].map(|row| {
            rough += column(row).abs();
            others.iter().zip(&matrix[row][2..]).fold(column(row), |sum, (other, entry)| {
                let term = entry.mul(*other);
                rough += term.abs();
                sum.add(term)
            })
        });
        Some((flows, rough))
    };
    let (for_a, rough_a) = eliminated(&|row| matrix[row][0])?;
    let (for_b, rough_b) = eliminated(&|row| matrix[row][1])?;
    let flows = [for_a, for_b];
    let rough_flow = rough_a.max(rough_b);
    let mut rough_noise = 0.0;
    let mut noise = [0.0; 2];
    let mut between = Cx::ZERO;
    let mut named: Vec<(String, [f64; 2])> = Vec::new();
    for (name, density, put) in sources {
        let ([a, b], rough) = eliminated(&|row| put[row])?;
        rough_noise += density * rough * rough;
        let part = [density * a.abs().powi(2), density * b.abs().powi(2)];
        noise = [noise[0] + part[0], noise[1] + part[1]];
        between = between.add(a.mul(Cx(b.0, -b.1)).times(*density));
        match named.iter_mut().find(|(known, _)| known == name) {
            Some((_, sum)) => *sum = [sum[0] + part[0], sum[1] + part[1]],
            None => named.push((name.clone(), part)),
        }
    }
    named.sort_by(|x, y| x.0.cmp(&y.0));
    Some(Seen {
        flows,
        noise,
        between,
        named,
        rough_flow,
        rough_noise,
        rounding_flow: 0.0,
        rounding_noise: 0.0,
    })
}

/// The powers s^-2 to s^3 at `s = jw`
fn powers(w: f64) -> [Cx; ORDERS] {
    let s = Cx(0.0, w);
    let mut powers = [Cx::ONE; ORDERS];
    powers[0] = Cx::ONE.div(s.mul(s));
    for order in 1..ORDERS {
        powers[order] = powers[order - 1].mul(s);
    }
    powers
}

impl Reference {
    /// What the statements say at one frequency; `None` for a module that has no answer
    /// there, or one that rounding decides: a flow of one ampere into one of its rows makes
    /// more than a million amperes at a or b.
    ///
    /// The allowances for rounding: a source whose value is the difference of two large
    /// terms, or whose flow goes round inside the module, leaves at a and b what rounding
    /// leaves of it. That is in proportion to what the source would put into the rows if
    /// nothing cancelled, and to the largest flow at a or b that a flow into a row makes.
    fn seen(&self, module: &Module, w: f64) -> Option<Seen> {
        let size = self.flows.len();
        let matrix: Vec<Vec<Cx>> = (0..size)
            .map(|row| {
                (0..size).map(|col| Cx(self.flows[row][col], w * self.charges[row][col])).collect()
            })
            .collect();
        let powers = powers(w);
        let frequency = w / (2.0 * std::f64::consts::PI);
        let sources: Vec<(String, f64, Vec<Cx>)> = module
            .sources
            .iter()
            .zip(&self.put)
            .map(|(source, put)| {
                let put = put
                    .iter()
                    .map(|poly| {
                        poly.iter()
                            .zip(&powers)
                            .fold(Cx::ZERO, |sum, (c, power)| sum.add(power.times(*c)))
                    })
                    .collect();
                (source.name.unwrap_or("").to_owned(), source.density(&self.op, frequency), put)
            })
            .collect();
        let mut seen = seen(&matrix, &sources)?;

        // the largest flow at a or b for a flow of one ampere into a row
        let mut gain = 1.0f64;
        for row in 2..size {
            let unit = (0..size).map(|at| if at == row { Cx::ONE } else { Cx::ZERO }).collect();
            let [a, b] = self::seen(&matrix, &[(String::new(), 1.0, unit)])?.noise;
            gain = gain.max(a.sqrt()).max(b.sqrt());
        }
        if !(gain <= 1e6) {
            return None;
        }
        let sizes = powers.map(|power| power.abs());
        seen.rounding_noise = 0.0;
        for ((_, density, _), put) in sources.iter().zip(&self.put_sizes) {
            let put: f64 =
                put.iter().flatten().zip(sizes.iter().cycle()).map(|(c, size)| c * size).sum();
            seen.rounding_noise += density * (1e-9 * put * gain).powi(2);
        }
        seen.rounding_flow = 1e-12 * self.largest * gain;
        Some(seen)
    }
}

/// What is wrong with the compiled module, a line for each difference
fn differences(
    desc: &'static OsdiDescriptor,
    module: &Module,
    reference: &Reference,
    mfactor: f64,
) -> Result<Vec<String>> {
    let mut wrong = Vec::new();
    let model = desc.new_model();
    model.set_real_param(desc.param_id("$mfactor"), mfactor);
    model.process_params()?;
    let mut instance = model.new_instance();
    let mut sim = instance.mock_simulation(&model, desc.num_terminals, TEMPERATURE)?;
    let nodes: Vec<&str> = sim.nodes.iter().copied().filter(|node| *node != "gnd").collect();
    if nodes.len() < 2 || nodes[..2] != ["a", "b"] {
        return Ok(vec![format!("the unknowns are {nodes:?}")]);
    }

    // The operating point: the nets and the flows have the values of the reference; an
    // unknown that the compiler has made is the value of an operator on noise, and at zero.
    for node in &nodes {
        let value = if let Some(index) = (0..module.nets).find(|&index| net(index) == *node) {
            reference.op.nets[index]
        } else if let Some(branch) =
            (0..module.series.len()).find(|&branch| module.flow(branch) == *node)
        {
            reference.op.flows[branch]
        } else {
            if !node.starts_with("implicit_equation") {
                wrong.push(format!("the unknown {node} is none of the statements"));
            }
            0.0
        };
        sim.set_voltage(node, value);
    }
    let scale = reference
        .leaving
        .iter()
        .chain(reference.op.nets.iter())
        .chain(reference.op.flows.iter())
        .fold(1e-3f64, |scale, value| scale.max(value.abs()));
    // The matrix of an analysis, after the flows of the operating point are compared
    let mut analysis = |name: &str, flags: EvalFlags, wrong: &mut Vec<String>| {
        sim.clear();
        instance.eval(&model, &mut sim, flags);
        instance.load_dae(&model, &mut sim);
        for (row, node) in nodes.iter().enumerate() {
            let (found, _) = sim.read_residual(node);
            let expected = if row < 2 { mfactor * reference.leaving[row] } else { 0.0 };
            if !((found - expected).abs() <= 1e-9 * mfactor * scale) {
                wrong.push(format!(
                    "{name}: {found:e} leaves {node} at the operating point, expected {expected:e}"
                ));
            }
        }
        let entries: Vec<Vec<(f64, f64)>> = nodes
            .iter()
            .map(|row| {
                nodes
                    .iter()
                    .map(|col| sim.read_jacobian_entry(row, col).unwrap_or((0.0, 0.0)))
                    .collect()
            })
            .collect();
        entries
    };
    let empty = |matrix: &[Vec<Cx>]| -> Vec<&str> {
        nodes
            .iter()
            .zip(matrix)
            .filter(|(_, row)| row.iter().all(|entry| entry.abs() == 0.0))
            .map(|(node, _)| *node)
            .collect()
    };

    // The analysis of the operating point integrates nothing: `idt` has the value of its
    // initial condition. Every unknown has an equation there: with a conductance from a and
    // from b to the reference node, the matrix has an inverse. (The two conductances are no
    // sums of the conductances of the modules: one that is, is cancelled by a module with
    // that much negative conductance at its terminal.)
    let flags = EvalFlags::ANALYSIS_DC | EvalFlags::ANALYSIS_IC | EvalFlags::ANALYSIS_STATIC;
    let entries = analysis("operating point", flags, &mut wrong);
    let matrix: Vec<Vec<Cx>> = entries
        .iter()
        .enumerate()
        .map(|(i, row)| {
            row.iter()
                .enumerate()
                .map(|(j, &(g, _))| Cx(if i == j && i < 2 { g + [0.37, 0.43][i] } else { g }, 0.0))
                .collect()
        })
        .collect();
    if !regular(&matrix) {
        let rows: Vec<String> = nodes
            .iter()
            .zip(&matrix)
            .map(|(node, row)| {
                let entries: Vec<String> = nodes
                    .iter()
                    .zip(row)
                    .filter(|(_, entry)| entry.abs() != 0.0)
                    .map(|(col, entry)| format!("{:e} {col}", entry.0))
                    .collect();
                format!("{node}: {}", entries.join(", "))
            })
            .collect();
        wrong.push(format!(
            "operating point: the matrix has no inverse (with 0.37 S from a and 0.43 S from b to \
             the reference node); its rows: {}",
            rows.join("; ")
        ));
    }
    let entries = analysis("noise", EvalFlags::ANALYSIS_NOISE, &mut wrong);
    // the nodes of the noise sources, as the simulation has them (0 is the reference node)
    let at = |node: u32| match node {
        u32::MAX => 0,
        node => instance.node_mapping()[node as usize].get() as usize,
    };
    let sources: Vec<(String, usize, usize)> = desc
        .noise()
        .iter()
        .map(|source| {
            let name = unsafe { osdi_str(source.name) };
            let name = if name.starts_with("unnamed") { "" } else { name };
            (name.to_owned(), at(source.nodes.node_1), at(source.nodes.node_2))
        })
        .collect();

    for w in [3e3, 7e6, 2e9] {
        let Some(expected) = reference.seen(module, w) else {
            wrong.push(format!("the statements have no solution at w={w:e}"));
            continue;
        };
        let matrix: Vec<Vec<Cx>> =
            entries.iter().map(|row| row.iter().map(|&(g, c)| Cx(g, w * c)).collect()).collect();
        instance.load_noise(&model, &mut sim, w / (2.0 * std::f64::consts::PI));
        let puts: Vec<(String, f64, Vec<Cx>)> = sources
            .iter()
            .enumerate()
            .map(|(index, (name, hi, lo))| {
                let put = nodes
                    .iter()
                    .map(|node| {
                        let node = sim.nodes.get_index_of(*node).unwrap();
                        Cx((node == *hi) as u8 as f64 - (node == *lo) as u8 as f64, 0.0)
                    })
                    .collect();
                (name.clone(), sim.noise_dense[index], put)
            })
            .collect();
        let Some(found) = seen(&matrix, &puts) else {
            wrong.push(format!(
                "w={w:e}: the matrix of the unknowns beside a and b has no inverse; the unknowns: \
                 {nodes:?}, those with nothing in their rows: {:?}",
                empty(&matrix)
            ));
            continue;
        };

        let largest = expected.flows.iter().flatten().fold(0.0f64, |max, y| max.max(y.abs()));
        let allowed =
            mfactor * (1e-7 * largest + 1e-9 * expected.rough_flow + expected.rounding_flow);
        for (col, at) in ["a", "b"].iter().enumerate() {
            for (row, into) in ["a", "b"].iter().enumerate() {
                let (found, expected) =
                    (found.flows[col][row], expected.flows[col][row].times(mfactor));
                if !(found.sub(expected).abs() <= allowed) {
                    wrong.push(format!(
                        "w={w:e}: the flow into {into} for a volt at {at} is {:e} {:+e}j, expected \
                         {:e} {:+e}j",
                        found.0, found.1, expected.0, expected.1
                    ));
                }
            }
        }

        let total = expected.noise[0] + expected.noise[1];
        let allowed =
            mfactor * (1e-7 * total + 1e-18 * expected.rough_noise + expected.rounding_noise);
        let near = |found: f64, expected: f64| (found - mfactor * expected).abs() <= allowed;
        let listed = || {
            let list: Vec<String> = puts
                .iter()
                .map(|(name, density, put)| {
                    let ends: Vec<&str> = nodes
                        .iter()
                        .zip(put)
                        .filter(|(_, put)| put.0 != 0.0)
                        .map(|(node, _)| *node)
                        .collect();
                    format!("{density:e} \"{name}\" at {ends:?}")
                })
                .collect();
            list.join(", ")
        };
        for (terminal, name) in ["a", "b"].iter().enumerate() {
            if !near(found.noise[terminal], expected.noise[terminal]) {
                wrong.push(format!(
                    "w={w:e}: the density of the noise of the flow into {name} is {:e}, expected \
                     {:e}; the sources: {}",
                    found.noise[terminal],
                    mfactor * expected.noise[terminal],
                    listed()
                ));
            }
        }
        let between = found.between.sub(expected.between.times(mfactor)).abs();
        if !(between <= allowed) {
            wrong.push(format!(
                "w={w:e}: the density between the flows into a and b is {:e} {:+e}j, expected \
                 {:e} {:+e}j; the sources: {}",
                found.between.0,
                found.between.1,
                mfactor * expected.between.0,
                mfactor * expected.between.1,
                listed()
            ));
        }
        let mut names: Vec<&String> =
            expected.named.iter().chain(&found.named).map(|(name, _)| name).collect();
        names.sort_unstable();
        names.dedup();
        for name in names {
            let part = |seen: &Seen| {
                seen.named.iter().find(|(known, _)| known == name).map_or([0.0; 2], |it| it.1)
            };
            let (found, expected) = (part(&found), part(&expected));
            if !near(found[0], expected[0]) || !near(found[1], expected[1]) {
                wrong.push(format!(
                    "w={w:e}: the sources \"{name}\" make {:e} at a and {:e} at b, expected {:e} \
                     and {:e}; the sources: {}",
                    found[0],
                    found[1],
                    mfactor * expected[0],
                    mfactor * expected[1],
                    listed()
                ));
            }
        }
    }
    Ok(wrong)
}

/// `count` modules with one operating point each, from the seed `seed` on: what is wrong
/// with the compiled modules. The modules of a seed are compiled as one file; where the
/// compiler stops on it, each module is compiled alone, to say which it is.
fn wrong(seed: u64, count: usize, compact: bool) -> Result<Vec<String>> {
    let mut rng = Rng::new(seed);
    let mut modules = Vec::new();
    while modules.len() < count {
        let module = Module::new(&mut rng);
        if let Some(reference) = module.reference() {
            if [3e3, 7e6, 2e9].iter().all(|&w| reference.seen(&module, w).is_some()) {
                modules.push((format!("noise{}", modules.len()), module, reference));
            }
        }
    }
    if compact {
        if let Ok(dir) = std::env::var("NOISE_EXPORT") {
            export(&dir, seed, &modules)?;
        }
    }
    let tmp_dir = Utf8PathBuf::try_from(std::env::temp_dir())?;
    let compile = |names: &[&str], file: &str| {
        let mut text = "`include \"disciplines.vams\"\n".to_owned();
        for (name, module, _) in &modules {
            if names.contains(&name.as_str()) {
                text.push_str(&module.text(name));
            }
        }
        let root_file = tmp_dir.join(format!("openvaf_noise_{seed}_{compact}_{file}.va"));
        std::fs::write(&root_file, text).unwrap();
        catch_unwind(AssertUnwindSafe(|| compile_and_load_modules(&root_file, compact))).ok()
    };
    let names: Vec<&str> = modules.iter().map(|(name, ..)| name.as_str()).collect();
    let all = compile(&names, "all");

    let mut wrong = Vec::new();
    for (name, module, reference) in &modules {
        let mut said = |what: String| {
            wrong.push(format!(
                "seed {seed}, compact={compact}, {name}, {what}\n{}",
                module.text(name)
            ))
        };
        let Some(libs) = all.or_else(|| compile(&[name.as_str()], name)) else {
            said("the compiler stopped".to_owned());
            continue;
        };
        let desc = libs
            .iter()
            .find(|desc| unsafe { osdi_str(desc.name) } == name)
            .unwrap_or_else(|| panic!("module {name} was compiled"));
        for mfactor in [1.0, 3.0] {
            match catch_unwind(AssertUnwindSafe(|| differences(desc, module, reference, mfactor))) {
                Ok(found) => {
                    let found = found?;
                    if !found.is_empty() {
                        said(format!("$mfactor={mfactor}:\n  {}", found.join("\n  ")));
                    }
                }
                Err(_) => said(format!("$mfactor={mfactor}: the set-up of the instance stopped")),
            }
        }
    }
    Ok(wrong)
}

/// The modules of a seed as files for a simulator: `seed{n}_{name}.va` for each module, and
/// in `expected.txt` a line for each module and each of the frequencies 1 kHz, 1 MHz and
/// 1 GHz with the flows that leave a and b at the operating point, the flows into a and b
/// for a volt at a and at b, the densities of the noise of the flows into a and b, and what
/// rounding can leave in such a density. Not the modules in which a power or a factor of
/// the noise is a potential or a flow that is exactly zero at the operating point: what a
/// simulator has for them is what its solver leaves of that zero (see [`Quantity::zero`]).
fn export(dir: &str, seed: u64, modules: &[(String, Module, Reference)]) -> Result<()> {
    std::fs::create_dir_all(dir)?;
    let mut table = String::new();
    for (name, module, reference) in modules {
        if reference.zero {
            continue;
        }
        let name = format!("seed{seed}_{name}");
        let text = format!("`include \"disciplines.vams\"\n{}", module.text(&name));
        std::fs::write(format!("{dir}/{name}.va"), text)?;
        for frequency in [1e3, 1e6, 1e9] {
            let Some(seen) = reference.seen(module, 2.0 * std::f64::consts::PI * frequency) else {
                continue;
            };
            let [[aa, ba], [ab, bb]] = seen.flows;
            writeln!(
                table,
                "{name} {frequency:e} {:e} {:e} {:e} {:e} {:e} {:e} {:e} {:e} {:e} {:e} {:e} {:e} {:e}",
                reference.leaving[0],
                reference.leaving[1],
                aa.0,
                aa.1,
                bb.0,
                bb.1,
                ab.0,
                ab.1,
                ba.0,
                ba.1,
                seen.noise[0],
                seen.noise[1],
                1e-18 * seen.rough_noise + seen.rounding_noise
            )
            .unwrap();
        }
    }
    use std::io::Write as _;
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(format!("{dir}/expected.txt"))?;
    file.write_all(table.as_bytes())?;
    Ok(())
}

/// 240 modules, with `-s` and without: six seeds of 40 modules each. `NOISE_SEEDS=n` in the
/// environment takes n seeds, and `NOISE_EXPORT=dir` writes the modules and what is expected
/// of them into `dir`, for a simulator.
pub fn generated() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }
    let seeds = std::env::var("NOISE_SEEDS").ok().and_then(|it| it.parse().ok()).unwrap_or(6);
    let mut wrong_ones = Vec::new();
    for seed in 0..seeds {
        for compact in [true, false] {
            wrong_ones.extend(wrong(seed, 40, compact)?);
        }
    }
    // every one with its first line, and the first of them with their text
    let heads: Vec<&str> =
        wrong_ones.iter().map(|it| it.split("\nmodule ").next().unwrap_or(it)).collect();
    assert!(
        wrong_ones.is_empty(),
        "{} differences:\n{}\nthe first of them:\n{}",
        wrong_ones.len(),
        heads.join("\n"),
        wrong_ones[..wrong_ones.len().min(8)].join("\n")
    );
    Ok(())
}

/// A module in which a function reads a value of noise, or the potential of a net that
/// carries nothing but noise: `ddx`, another noise function, `ddt` behind a `ddx`.
struct Reader {
    /// The declarations beside those of a and b, and the statements beside the two
    /// conductances from a and from b to the reference node
    decls: &'static str,
    stmts: &'static str,
    /// The densities of the noise of the flows into a and into b
    noise: [f64; 2],
    /// The flows into a and b for a volt at a, and for a volt at b, beside those of the
    /// two conductances
    flows: [[f64; 2]; 2],
    /// The value of the variable w at the operating point
    w: Option<f64>,
    /// The number of unknowns, where the module needs none beside a and b
    unknowns: Option<usize>,
}

/// The potentials of a and b at the operating point of a [`Reader`], and the frequency
const READER_A: f64 = 0.7;
const READER_B: f64 = 0.3;
const READER_W: f64 = 2.0 * std::f64::consts::PI * 1e3;

/// A noise function is a source of the small signal analysis and zero in every other. In
/// the noise analysis the module is what its statements are, linear about the operating
/// point in the unknowns and in the sources: `ddx(white_noise(4.0) * V(a), V(a))` is the
/// derivative that the rules of differentiation give, `white_noise(4.0)`, and a flow of
/// that value has its noise. The source itself is no function of an unknown: `ddx` of it
/// is zero. An argument of another function (the power of a second source) is read at the
/// operating point, where the first source is zero.
fn readers() -> Vec<Reader> {
    const A: f64 = READER_A;
    const B: f64 = READER_B;
    const NONE: [[f64; 2]; 2] = [[0.0; 2]; 2];
    const Q: &str = "electrical q;";
    const NET: &str = "I(q) <+ 2.0 * V(q) + white_noise(1.0, \"n\");";
    let reader =
        |decls, stmts, noise| Reader { decls, stmts, noise, flows: NONE, w: None, unknowns: None };
    vec![
        // the derivative alone is the flow
        reader("", "x = white_noise(4.0, \"n\") * V(a); I(b) <+ 0.5 * ddx(x, V(a));", [0.0, 1.0]),
        // beside the value itself, in one statement and in two
        reader(
            "",
            "x = white_noise(4.0, \"n\") * V(a); I(b) <+ x + 0.5 * ddx(x, V(a));",
            [0.0, 4.0 * (A + 0.5) * (A + 0.5)],
        ),
        reader(
            "",
            "x = white_noise(4.0, \"n\") * V(a); I(b) <+ x; I(b) <+ 0.5 * ddx(x, V(a));",
            [0.0, 4.0 * (A + 0.5) * (A + 0.5)],
        ),
        // the source in two flows: it has an unknown of its own
        reader(
            "",
            "x = white_noise(4.0, \"n\") * V(a); I(b) <+ x + 0.5 * ddx(x, V(a)); I(a) <+ 2.0 * x;",
            [4.0 * 4.0 * A * A, 4.0 * (A + 0.5) * (A + 0.5)],
        ),
        // the source is no function of the unknown, whatever its power is
        reader("", "x = white_noise(V(a) * V(a), \"n\"); I(b) <+ 0.5 * ddx(x, V(a));", [0.0, 0.0]),
        reader(
            "",
            "x = white_noise(V(a) * V(a), \"n\"); I(b) <+ x + ddx(x * V(a), V(a));",
            [0.0, 4.0 * A * A],
        ),
        reader(
            "",
            "x = white_noise(4.0, \"n\"); I(b) <+ x + ddx(x * V(a) * V(a), V(a));",
            [0.0, 4.0 * (1.0 + 2.0 * A) * (1.0 + 2.0 * A)],
        ),
        // the second derivative
        reader(
            "",
            "x = white_noise(4.0, \"n\") * V(a) * V(a); I(b) <+ ddx(ddx(x, V(a)), V(a));",
            [0.0, 16.0],
        ),
        // under a condition of the operating point, met and not met
        reader(
            "",
            "x = white_noise(4.0, \"n\") * V(a); y = 0.0; if (V(a) > 0.5) y = ddx(x, V(a)); I(b) <+ 0.5 * y;",
            [0.0, 1.0],
        ),
        reader(
            "",
            "x = white_noise(4.0, \"n\") * V(a); y = 0.0; if (V(a) > 0.9) y = ddx(x, V(a)); I(b) <+ 0.5 * y;",
            [0.0, 0.0],
        ),
        // two sources and two unknowns
        reader(
            "",
            "x = white_noise(4.0, \"n\") * V(a) + white_noise(9.0, \"m\") * V(b); \
             I(b) <+ ddx(x, V(a)) + 2.0 * ddx(x, V(b));",
            [0.0, 4.0 + 4.0 * 9.0],
        ),
        // by the net of a probe between two nets, and by the other net of it
        reader("", "x = white_noise(4.0, \"n\") * V(a, b); I(b) <+ 0.5 * ddx(x, V(b));", [0.0, 1.0]),
        reader("", "x = white_noise(4.0, \"n\") * V(a, b); I(a) <+ 3.0 * ddx(x, V(a));", [36.0, 0.0]),
        // a flicker source
        reader(
            "",
            "x = flicker_noise(4.0, 1.0, \"n\") * V(a); I(b) <+ 0.5 * ddx(x, V(a));",
            [0.0, 1.0 / 1e3],
        ),
        // the derivative under a time derivative
        reader(
            "",
            "x = white_noise(4.0, \"n\") * V(a); I(b) <+ ddt(0.5 * ddx(x, V(a)));",
            [0.0, READER_W * READER_W],
        ),
        // the derivative is read by nothing that flows
        Reader {
            w: Some(0.0),
            ..reader(
                "",
                "x = white_noise(4.0, \"n\") * V(a); w = ddx(x, V(a)); I(b) <+ x;",
                [0.0, 4.0 * A * A],
            )
        },
        // and where the source needs no unknown of its own, it gets none for that
        Reader {
            w: Some(0.0),
            unknowns: Some(2),
            ..reader(
                "",
                "x = 3.0 * white_noise(4.0, \"n\"); w = ddx(x, V(a)); I(b) <+ x;",
                [0.0, 36.0],
            )
        },
        reader(
            "",
            "x = 3.0 * white_noise(4.0, \"n\"); I(b) <+ x + 0.5 * ddx(x, V(a));",
            [0.0, 36.0],
        ),
        // a source in the power, and in the exponent, of another source
        reader("", "x = white_noise(4.0, \"n\"); I(b) <+ white_noise(1.0 + x, \"m\");", [0.0, 1.0]),
        reader(
            "",
            "x = white_noise(4.0, \"n\"); I(b) <+ x + flicker_noise(2.0 + x, x, \"m\");",
            [0.0, 6.0],
        ),
        reader(
            "",
            "x = white_noise(4.0, \"n\") * V(a); I(b) <+ white_noise(1.0 + ddx(x, V(a)), \"m\");",
            [0.0, 1.0],
        ),
        // a net that carries nothing but noise: the derivative by its potential, which is
        // a value of the operating point
        Reader {
            w: Some(A),
            ..reader(Q, "NET x = V(q) * V(a); w = ddx(x, V(q)); I(b) <+ x;", [0.0, A * A / 4.0])
        },
        Reader {
            w: Some(A),
            flows: [[0.0, 0.1 * B], [0.0, 0.1 * A]],
            ..reader(
                Q,
                "NET x = V(q) * V(a); w = ddx(x, V(q)); I(b) <+ x + 0.1 * w * V(b);",
                [0.0, A * A / 4.0],
            )
        },
        // and the derivative of a value with that potential in it
        reader(
            Q,
            "NET x = V(q) * V(a); I(b) <+ x + 0.5 * ddx(x, V(a));",
            [0.0, (A + 0.5) * (A + 0.5) / 4.0],
        ),
        reader(Q, "NET x = V(q) * V(a); I(b) <+ 0.5 * ddx(x, V(a));", [0.0, 0.25 / 4.0]),
        Reader {
            w: Some(0.0),
            ..reader(Q, "NET x = V(q) * V(a); w = ddx(x, V(a)); I(b) <+ x;", [0.0, A * A / 4.0])
        },
        // the default of a `$simparam` that the simulator does not have is the value itself
        reader(
            "",
            "x = white_noise(4.0, \"n\"); I(b) <+ $simparam(\"nosuch\", x) * V(a);",
            [0.0, 4.0 * A * A],
        ),
        reader(
            "",
            "x = white_noise(4.0, \"n\") * V(a); I(b) <+ 0.5 * ddx($simparam(\"nosuch\", x), V(a));",
            [0.0, 1.0],
        ),
        reader(Q, "NET I(b) <+ $simparam(\"nosuch\", V(q)) * V(a);", [0.0, A * A / 4.0]),
        // a flow that is nothing but noise
        reader(
            "branch (a, b) br;",
            "I(br) <+ white_noise(1.0, \"n\"); x = I(br) * V(a); I(b) <+ x + 0.5 * ddx(x, V(a));",
            [1.0, (A + 0.5 - 1.0) * (A + 0.5 - 1.0)],
        ),
    ]
    .into_iter()
    .map(|reader| Reader { stmts: Box::leak(reader.stmts.replace("NET", NET).into_boxed_str()), ..reader })
    .collect()
}

fn reader_text(name: &str, reader: &Reader) -> String {
    format!(
        "module {name}(a, b);\n    inout a, b;\n    electrical a, b;\n    {}\n    real x, y;\n    \
         (* desc = \"w\" *) real w;\n    analog begin\n        I(a) <+ V(a) / 3.0;\n        I(b) <+ \
         V(b) / 5.0;\n        {}\n    end\nendmodule\n",
        reader.decls, reader.stmts
    )
}

/// What a module with the conductances 1/3 S from a and 1/5 S from b to the reference node
/// is expected to be at 1 kHz
struct Expected {
    /// The potentials of a and b at the operating point
    op: [f64; 2],
    /// The densities of the noise of the flows into a and into b, and how far from them
    /// rounding can leave what is found
    noise: [f64; 2],
    allowed: [f64; 2],
    /// The flows into a and b for a volt at a, and for a volt at b, beside those of the
    /// two conductances
    flows: [[f64; 2]; 2],
    /// The value of the variable w at the operating point
    w: Option<f64>,
    /// The number of unknowns
    unknowns: Option<usize>,
}

impl Reader {
    fn expected(&self) -> Expected {
        Expected {
            op: [READER_A, READER_B],
            noise: self.noise,
            allowed: self.noise.map(|density| 1e-9 * density.max(1.0)),
            flows: self.flows,
            w: self.w,
            unknowns: self.unknowns,
        }
    }
}

/// What is wrong with a compiled module
fn reader_differences(desc: &'static OsdiDescriptor, reader: &Expected) -> Result<Vec<String>> {
    let mut wrong = Vec::new();
    let model = desc.new_model();
    model.process_params()?;
    let mut instance = model.new_instance();
    let mut sim = instance.mock_simulation(&model, desc.num_terminals, TEMPERATURE)?;
    let nodes: Vec<&str> = sim.nodes.iter().copied().filter(|node| *node != "gnd").collect();
    if nodes.len() < 2 || nodes[..2] != ["a", "b"] {
        return Ok(vec![format!("the unknowns are {nodes:?}")]);
    }
    if reader.unknowns.map_or(false, |unknowns| unknowns != nodes.len()) {
        wrong.push(format!("the unknowns are {nodes:?}, expected {}", reader.unknowns.unwrap()));
    }
    // every unknown beside a and b is zero at the operating point: it is noise
    let set = |sim: &mut crate::mock_sim::MockSimulation| {
        for node in &nodes {
            sim.set_voltage(
                node,
                [("a", reader.op[0]), ("b", reader.op[1])]
                    .iter()
                    .find(|it| it.0 == *node)
                    .map_or(0.0, |it| it.1),
            );
        }
    };
    set(&mut sim);
    instance.eval(&model, &mut sim, EvalFlags::ANALYSIS_DC | EvalFlags::CALC_OP);
    instance.load_dae(&model, &mut sim);
    for (node, expected) in nodes
        .iter()
        .zip([reader.op[0] / 3.0, reader.op[1] / 5.0 + reader.flows[1][1] * reader.op[1]])
    {
        let found = sim.read_residual(node).0;
        if !((found - expected).abs() <= 1e-12) {
            wrong.push(format!(
                "{found:e} leaves {node} at the operating point, expected {expected:e}"
            ));
        }
    }
    if let Some(expected) = reader.w {
        let found = instance.real_opvar(&model, desc.opvar_id("w"));
        if !((found - expected).abs() <= 1e-12) {
            wrong.push(format!("w is {found:e}, expected {expected:e}"));
        }
    }

    sim.clear();
    set(&mut sim);
    instance.eval(&model, &mut sim, EvalFlags::ANALYSIS_NOISE);
    instance.load_dae(&model, &mut sim);
    let matrix: Vec<Vec<Cx>> = nodes
        .iter()
        .map(|row| {
            nodes
                .iter()
                .map(|col| {
                    let (g, c) = sim.read_jacobian_entry(row, col).unwrap_or((0.0, 0.0));
                    Cx(g, READER_W * c)
                })
                .collect()
        })
        .collect();
    let at = |node: u32| match node {
        u32::MAX => 0,
        node => instance.node_mapping()[node as usize].get() as usize,
    };
    instance.load_noise(&model, &mut sim, READER_W / (2.0 * std::f64::consts::PI));
    let puts: Vec<(String, f64, Vec<Cx>)> = desc
        .noise()
        .iter()
        .enumerate()
        .map(|(index, source)| {
            let (hi, lo) = (at(source.nodes.node_1), at(source.nodes.node_2));
            let put = nodes
                .iter()
                .map(|node| {
                    let node = sim.nodes.get_index_of(*node).unwrap();
                    Cx((node == hi) as u8 as f64 - (node == lo) as u8 as f64, 0.0)
                })
                .collect();
            (unsafe { osdi_str(source.name) }.to_owned(), sim.noise_dense[index], put)
        })
        .collect();
    let Some(found) = seen(&matrix, &puts) else {
        return Ok(vec![format!(
            "the matrix of the unknowns beside a and b has no inverse; the unknowns: {nodes:?}"
        )]);
    };
    let sources = || {
        let list: Vec<String> = puts
            .iter()
            .map(|(name, density, put)| {
                let ends: Vec<&str> = nodes
                    .iter()
                    .zip(put)
                    .filter(|(_, put)| put.0 != 0.0)
                    .map(|(node, _)| *node)
                    .collect();
                format!("{density:e} \"{name}\" at {ends:?}")
            })
            .collect();
        list.join(", ")
    };
    for (col, at) in ["a", "b"].iter().enumerate() {
        for (row, into) in ["a", "b"].iter().enumerate() {
            let own = if col == row { [1.0 / 3.0, 1.0 / 5.0][col] } else { 0.0 };
            let expected = own + reader.flows[col][row];
            let found = found.flows[col][row];
            if !(found.sub(Cx(expected, 0.0)).abs() <= 1e-9) {
                wrong.push(format!(
                    "the flow into {into} for a volt at {at} is {:e} {:+e}j, expected {expected:e}",
                    found.0, found.1
                ));
            }
        }
    }
    for (terminal, name) in ["a", "b"].iter().enumerate() {
        let (found, expected) = (found.noise[terminal], reader.noise[terminal]);
        if !((found - expected).abs() <= reader.allowed[terminal]) {
            wrong.push(format!(
                "the density of the noise of the flow into {name} is {found:e}, expected \
                 {expected:e}; the sources: {}",
                sources()
            ));
        }
    }
    Ok(wrong)
}

/// A function that reads a value of noise: the module is what its statements are (see
/// [`readers`]), with `-s` and without.
pub fn readers_of_noise() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }
    let readers = readers();
    let tmp_dir = Utf8PathBuf::try_from(std::env::temp_dir())?;
    let mut wrong = Vec::new();
    for compact in [true, false] {
        for (index, reader) in readers.iter().enumerate() {
            let name = format!("nr{index}");
            let text = format!("`include \"disciplines.vams\"\n{}", reader_text(&name, reader));
            let root_file = tmp_dir.join(format!("openvaf_noise_reader_{compact}_{index}.va"));
            std::fs::write(&root_file, &text).unwrap();
            let mut said = |what: String| {
                wrong.push(format!("compact={compact}, {what}\n        {}", reader.stmts))
            };
            let Ok(libs) =
                catch_unwind(AssertUnwindSafe(|| compile_and_load_modules(&root_file, compact)))
            else {
                said("the compiler stopped".to_owned());
                continue;
            };
            let desc = libs
                .iter()
                .find(|desc| unsafe { osdi_str(desc.name) } == name)
                .unwrap_or_else(|| panic!("module {name} was compiled"));
            match catch_unwind(AssertUnwindSafe(|| reader_differences(desc, &reader.expected()))) {
                Ok(found) => {
                    let found = found?;
                    if !found.is_empty() {
                        said(found.join("\n  "));
                    }
                }
                Err(_) => said("the set-up of the instance stopped".to_owned()),
            }
        }
    }
    assert!(
        wrong.is_empty(),
        "{} of {} modules differ:\n{}",
        wrong.len(),
        2 * readers.len(),
        wrong.join("\n")
    );
    Ok(())
}

/// A module made by a generator: a value that is a polynomial in the potentials of a and b
/// whose coefficients are noise, a chain of derivatives of it, and flows of those.
struct Chain {
    text: String,
    expected: Expected,
}

impl Chain {
    fn new(rng: &mut Rng, name: &str) -> Chain {
        const FREQUENCY: f64 = READER_W / (2.0 * std::f64::consts::PI);
        let op = [rng.pick(&[0.7, -0.4, 1.3, 2e-2, 25.0]), rng.pick(&[0.3, -1.1, 6.0, 5e-3])];
        let mut decls = String::new();
        let mut stmts = String::new();
        // the sources: how each is read, its density and the factor between it and what is read
        let mut sources: Vec<(String, f64, f64)> = Vec::new();
        for k in 0..1 + rng.below(3) {
            let power = rng.pick(&[1e-22, 4e-9, 1.0, 9.0, 2.5e3]);
            let source = match rng.below(6) {
                0 => {
                    writeln!(stmts, "        n{k} = white_noise({power:e}, \"s{k}\");").unwrap();
                    (format!("n{k}"), power, 1.0)
                }
                1 => {
                    writeln!(
                        stmts,
                        "        n{k} = white_noise({power:e} * V(a) * V(a), \"s{k}\");"
                    )
                    .unwrap();
                    (format!("n{k}"), power * op[0] * op[0], 1.0)
                }
                2 => {
                    let exponent = rng.pick(&[0.0, 1.0, 1.5]);
                    writeln!(
                        stmts,
                        "        n{k} = flicker_noise({power:e}, {exponent:?}, \"s{k}\");"
                    )
                    .unwrap();
                    (format!("n{k}"), power / FREQUENCY.powf(exponent), 1.0)
                }
                3 | 4 => {
                    let g = rng.pick(&[0.5, 2.0, 1e-3, 40.0]);
                    writeln!(decls, "    electrical q{k};").unwrap();
                    writeln!(
                        stmts,
                        "        I(q{k}) <+ {g:e} * V(q{k}) + white_noise({power:e}, \"s{k}\");"
                    )
                    .unwrap();
                    (format!("V(q{k})"), power, -1.0 / g)
                }
                _ => {
                    let c = rng.pick(&[3.0, -0.25, 1e2]);
                    writeln!(stmts, "        n{k} = {c:e} * white_noise({power:e}, \"s{k}\");")
                        .unwrap();
                    (format!("n{k}"), power, c)
                }
            };
            sources.push(source);
        }
        // the terms of x: the source, the powers of the potentials of a and b, the factor
        let mut terms: Vec<(usize, i32, i32, f64)> = Vec::new();
        let mut x = String::new();
        for _ in 0..1 + rng.below(4) {
            let term = (
                rng.below(sources.len()),
                [0, 0, 1, 2][rng.below(4)],
                [0, 0, 1, 2][rng.below(4)],
                rng.pick(&[1e-3, 0.5, 1.0, -2.0, 37.0, -4e2]),
            );
            if !x.is_empty() {
                x.push_str(" + ");
            }
            write!(x, "{:e} * {}", term.3, sources[term.0].0).unwrap();
            x.push_str(&" * V(a)".repeat(term.1 as usize));
            x.push_str(&" * V(b)".repeat(term.2 as usize));
            terms.push(term);
        }
        writeln!(stmts, "        y0 = {x};").unwrap();
        // the chain: y1 is the derivative of y0 by the potential of a or of b, and so on
        let chain: Vec<usize> = (0..rng.below(4)).map(|_| rng.below(2)).collect();
        for (level, by) in chain.iter().enumerate() {
            writeln!(stmts, "        y{} = ddx(y{level}, V({}));", level + 1, ["a", "b"][*by])
                .unwrap();
        }
        // what the source `k` is in y`level`, for a unit of the source
        let part = |k: usize, level: usize| -> f64 {
            terms
                .iter()
                .filter(|term| term.0 == k)
                .map(|&(_, i, j, c)| {
                    let mut powers = [i, j];
                    let mut factor = c * sources[k].2;
                    for &by in &chain[..level] {
                        factor *= powers[by] as f64;
                        powers[by] -= 1;
                    }
                    if factor == 0.0 {
                        0.0
                    } else {
                        factor * op[0].powi(powers[0]) * op[1].powi(powers[1])
                    }
                })
                .sum()
        };
        let rough_part = |k: usize, level: usize| -> f64 {
            terms
                .iter()
                .filter(|term| term.0 == k)
                .map(|&(_, i, j, c)| {
                    let mut powers = [i, j];
                    let mut factor = (c * sources[k].2).abs();
                    for &by in &chain[..level] {
                        factor *= powers[by] as f64;
                        powers[by] -= 1;
                    }
                    if factor == 0.0 {
                        0.0
                    } else {
                        factor * op[0].abs().powi(powers[0]) * op[1].abs().powi(powers[1])
                    }
                })
                .sum()
        };
        // the flows: e * y`level`, or that times the potential of a, leaves a or b
        let mut amplitude = vec![[0.0f64; 2]; sources.len()];
        let mut rough = vec![[0.0f64; 2]; sources.len()];
        for _ in 0..1 + rng.below(3) {
            let terminal = rng.below(2);
            let level = rng.below(chain.len() + 1);
            let e = rng.pick(&[1e-3, 0.5, 1.0, -2.0, 37.0]);
            let times_a = rng.chance(3);
            writeln!(
                stmts,
                "        I({}) <+ {e:e} * y{level}{};",
                ["a", "b"][terminal],
                if times_a { " * V(a)" } else { "" }
            )
            .unwrap();
            let e = if times_a { e * op[0] } else { e };
            for k in 0..sources.len() {
                amplitude[k][terminal] += e * part(k, level);
                rough[k][terminal] += e.abs() * rough_part(k, level);
            }
        }
        let density = |of: &[[f64; 2]], terminal: usize| -> f64 {
            sources.iter().zip(of).map(|(source, of)| source.1 * of[terminal] * of[terminal]).sum()
        };
        let variables: Vec<String> = (0..sources.len())
            .map(|k| format!("n{k}"))
            .chain((0..=chain.len()).map(|level| format!("y{level}")))
            .collect();
        let text = format!(
            "module {name}(a, b);\n    inout a, b;\n    electrical a, b;\n{decls}    real {};\n    \
             analog begin\n        I(a) <+ V(a) / 3.0;\n        I(b) <+ V(b) / 5.0;\n{stmts}    \
             end\nendmodule\n",
            variables.join(", ")
        );
        let expected = Expected {
            op,
            noise: [0, 1].map(|terminal| density(&amplitude, terminal)),
            allowed: [0, 1].map(|terminal| 1e-9 * density(&rough, terminal) + 1e-300),
            flows: [[0.0; 2]; 2],
            w: None,
            unknowns: None,
        };
        Chain { text, expected }
    }
}

/// `count` modules from the seed `seed` on: what is wrong with the compiled modules. The
/// modules of a seed are compiled as one file; where the compiler stops on it, each module
/// is compiled alone, to say which it is.
fn wrong_chains(seed: u64, count: usize, compact: bool) -> Result<Vec<String>> {
    let mut rng = Rng::new(seed);
    let modules: Vec<(String, Chain)> = (0..count)
        .map(|index| {
            let name = format!("chain{index}");
            let chain = Chain::new(&mut rng, &name);
            (name, chain)
        })
        .collect();
    let tmp_dir = Utf8PathBuf::try_from(std::env::temp_dir())?;
    let compile = |names: &[&str], file: &str| {
        let mut text = "`include \"disciplines.vams\"\n".to_owned();
        for (name, chain) in &modules {
            if names.contains(&name.as_str()) {
                text.push_str(&chain.text);
            }
        }
        let root_file = tmp_dir.join(format!("openvaf_noise_chain_{seed}_{compact}_{file}.va"));
        std::fs::write(&root_file, text).unwrap();
        catch_unwind(AssertUnwindSafe(|| compile_and_load_modules(&root_file, compact))).ok()
    };
    let names: Vec<&str> = modules.iter().map(|(name, _)| name.as_str()).collect();
    let all = compile(&names, "all");
    let mut wrong = Vec::new();
    for (name, chain) in &modules {
        let mut said = |what: String| {
            wrong.push(format!("seed {seed}, compact={compact}, {name}, {what}\n{}", chain.text))
        };
        let Some(libs) = all.or_else(|| compile(&[name.as_str()], name)) else {
            said("the compiler stopped".to_owned());
            continue;
        };
        let desc = libs
            .iter()
            .find(|desc| unsafe { osdi_str(desc.name) } == name)
            .unwrap_or_else(|| panic!("module {name} was compiled"));
        match catch_unwind(AssertUnwindSafe(|| reader_differences(desc, &chain.expected))) {
            Ok(found) => {
                let found = found?;
                if !found.is_empty() {
                    said(found.join("\n  "));
                }
            }
            Err(_) => said("the set-up of the instance stopped".to_owned()),
        }
    }
    Ok(wrong)
}

/// Chains of derivatives of a value with noise in it, made by a generator (see [`Chain`]):
/// the densities of the noise of the flows are those that the rules of differentiation
/// give, with `-s` and without.
pub fn readers_generated() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }
    let seeds = std::env::var("NOISE_SEEDS").ok().and_then(|it| it.parse().ok()).unwrap_or(6);
    let mut wrong_ones = Vec::new();
    for seed in 0..seeds {
        for compact in [true, false] {
            wrong_ones.extend(wrong_chains(2000 + seed, 40, compact)?);
        }
    }
    let heads: Vec<&str> =
        wrong_ones.iter().map(|it| it.split("\nmodule ").next().unwrap_or(it)).collect();
    assert!(
        wrong_ones.is_empty(),
        "{} differences:\n{}\nthe first of them:\n{}",
        wrong_ones.len(),
        heads.join("\n"),
        wrong_ones[..wrong_ones.len().min(6)].join("\n")
    );
    Ok(())
}

/// A branch with noise whose flow is an unknown of the module: `stmts`, and in `plain` the
/// same branch written so that its flow is none, with r1 at this value. The branch is a flow
/// or a potential, by a parameter or by the operating point (a switch branch), or it is a
/// flow whose value is read.
struct SwitchCase {
    what: &'static str,
    stmts: &'static str,
    plain: &'static str,
    r1: f64,
}

const SWITCH_CASES: &[SwitchCase] = &[
    SwitchCase {
        what: "a flow with white noise, where the branch can be a potential",
        stmts: "if (r1 > 0.0) I(a, b) <+ V(a, b) / r1 + white_noise(1e-18, \"w\"); \
                else V(a, b) <+ 1e-3; I(b, c) <+ V(b, c) / 4.0;",
        plain: "I(a, b) <+ V(a, b) / r1 + white_noise(1e-18, \"w\"); I(b, c) <+ V(b, c) / 4.0;",
        r1: 2.0,
    },
    SwitchCase {
        what: "a potential with white noise, where the branch can be a flow with noise",
        stmts: "if (r1 > 0.0) I(a, b) <+ V(a, b) / r1 + white_noise(1e-18, \"w\"); \
                else V(a, b) <+ 1e-3 + white_noise(4e-18, \"v\"); I(b, c) <+ V(b, c) / 4.0;",
        plain: "V(a, b) <+ 1e-3 + white_noise(4e-18, \"v\"); I(b, c) <+ V(b, c) / 4.0;",
        r1: 0.0,
    },
    SwitchCase {
        what: "a flow with flicker noise to the reference node, where the branch can be a \
               potential",
        stmts: "if (r1 > 0.0) I(a) <+ V(a) / r1 + flicker_noise(1e-17, 1.0, \"f\"); \
                else V(a) <+ 1e-3; I(a, b) <+ V(a, b) / 4.0;",
        plain: "I(a) <+ V(a) / r1 + flicker_noise(1e-17, 1.0, \"f\"); I(a, b) <+ V(a, b) / 4.0;",
        r1: 2.0,
    },
    SwitchCase {
        what: "a flow with noise, where the operating point makes the branch a flow",
        stmts: "if (V(c) > -10.0) I(a, b) <+ V(a, b) / 2.0 + white_noise(1e-18, \"w\") \
                + flicker_noise(1e-17, 1.5, \"f\"); \
                else V(a, b) <+ 1e-3; I(b, c) <+ V(b, c) / 4.0;",
        plain: "I(a, b) <+ V(a, b) / 2.0 + white_noise(1e-18, \"w\") \
                + flicker_noise(1e-17, 1.5, \"f\"); I(b, c) <+ V(b, c) / 4.0;",
        r1: 0.0,
    },
    SwitchCase {
        what: "a potential with noise, where the branch can be a flow",
        stmts: "if (r1 > 0.0) V(a, b) <+ r1 * I(a, b) + white_noise(4e-18, \"v\"); \
                else I(a, b) <+ 0.5 * V(a, b) + white_noise(1e-18, \"w\"); \
                I(b, c) <+ V(b, c) / 4.0;",
        plain: "V(a, b) <+ r1 * I(a, b) + white_noise(4e-18, \"v\"); I(b, c) <+ V(b, c) / 4.0;",
        r1: 2.0,
    },
    SwitchCase {
        what: "a flow with noise, where the branch can be a potential with noise",
        stmts: "if (r1 > 0.0) V(a, b) <+ r1 * I(a, b) + white_noise(4e-18, \"v\"); \
                else I(a, b) <+ 0.5 * V(a, b) + white_noise(1e-18, \"w\"); \
                I(b, c) <+ V(b, c) / 4.0;",
        plain: "I(a, b) <+ 0.5 * V(a, b) + white_noise(1e-18, \"w\"); I(b, c) <+ V(b, c) / 4.0;",
        r1: 0.0,
    },
    // a flow that is read: its flow is an unknown, and its noise is in the row of that unknown
    SwitchCase {
        what: "a flow with white noise that a variable reads",
        stmts: "I(a, b) <+ V(a, b) / 2.0 + white_noise(1e-18, \"w\"); I(b, c) <+ V(b, c) / 4.0; \
                ia = I(a, b);",
        plain: "I(a, b) <+ V(a, b) / 2.0 + white_noise(1e-18, \"w\"); I(b, c) <+ V(b, c) / 4.0;",
        r1: 0.0,
    },
    SwitchCase {
        what: "a flow with flicker noise to the reference node that a variable reads",
        stmts: "I(a) <+ V(a) / 2.0 + flicker_noise(1e-17, 1.0, \"f\"); I(a, b) <+ V(a, b) / 4.0; \
                ia = I(a);",
        plain: "I(a) <+ V(a) / 2.0 + flicker_noise(1e-17, 1.0, \"f\"); I(a, b) <+ V(a, b) / 4.0;",
        r1: 0.0,
    },
    SwitchCase {
        what: "a flow with noise on a named branch that a condition reads",
        stmts:
            "I(br) <+ V(br) / 2.0 + white_noise(1e-18, \"w\") + flicker_noise(1e-17, 1.5, \"f\"); \
                if (I(br) > -10.0) I(b, c) <+ V(b, c) / 4.0; else I(b, c) <+ V(b, c) / 8.0;",
        plain:
            "I(br) <+ V(br) / 2.0 + white_noise(1e-18, \"w\") + flicker_noise(1e-17, 1.5, \"f\"); \
                I(b, c) <+ V(b, c) / 4.0;",
        r1: 0.0,
    },
    SwitchCase {
        what: "a flow with noise that is in another flow",
        stmts: "I(a, b) <+ V(a, b) / 2.0 + white_noise(1e-18, \"w\"); \
                I(b, c) <+ V(b, c) / 4.0 + 0.5 * I(a, b);",
        plain: "n = white_noise(1e-18, \"w\"); I(a, b) <+ V(a, b) / 2.0 + n; \
                I(b, c) <+ V(b, c) / 4.0 + 0.5 * (V(a, b) / 2.0 + n);",
        r1: 0.0,
    },
    // a potential of zero that stays a branch, for the flow into a port (`I(<a>)`)
    SwitchCase {
        what: "the noise of a series resistance between two ports, where the flow into one of \
               them is read",
        stmts: "if (r1 > 0.0) I(a, b) <+ V(a, b) / r1 + white_noise(1e-18, \"rs\"); \
                else V(a, b) <+ 0.0; I(b, c) <+ V(b, c) / 2.0; ia = I(<a>);",
        plain: "I(a, b) <+ V(a, b) / r1 + white_noise(1e-18, \"rs\"); I(b, c) <+ V(b, c) / 2.0;",
        r1: 2.0,
    },
];

/// The noise of a branch whose flow is an unknown (see [`SwitchCase`]) is the noise of the
/// same branch where its flow is none: in the circuit of the tests of the flow into a port
/// ([`crate::port_flow`]), the densities of the noise at the three terminals are the same
/// for the two modules, in all and for the sources of each name, at three frequencies, for
/// one device and for three in parallel, with `-s` and without.
///
/// The noise of such a branch is in the row of the flow of the branch, which is the flow of
/// one of the devices in parallel. The noise of a flow was multiplied with the root of the
/// multiplier there, as it is where it is in the rows of the nets, which are multiplied
/// with the multiplier: the noise of m devices was that of m * m * m.
pub fn switch_branches() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }
    let tmp_dir = Utf8PathBuf::try_from(std::env::temp_dir())?;
    let mut differences: Vec<String> = Vec::new();
    for compact in [true, false] {
        for (k, case) in SWITCH_CASES.iter().enumerate() {
            let descriptor = |kind: &str, stmts: &str| -> Result<&'static OsdiDescriptor> {
                let root_file =
                    tmp_dir.join(format!("openvaf_noise_switch_{kind}_{compact}_{k}.va"));
                let decls = "branch (a, b) br; real n;";
                std::fs::write(&root_file, crate::port_flow::text(decls, stmts))?;
                let libs = compile_and_load_modules(&root_file, compact);
                Ok(libs.iter().find(|desc| unsafe { osdi_str(desc.name) } == "pf").unwrap())
            };
            let module = descriptor("choice", case.stmts)?;
            let plain = descriptor("plain", case.plain)?;
            for mfactor in [1.0, 3.0] {
                let at = format!(
                    "compact={compact} r1={} $mfactor={mfactor} {}: {}",
                    case.r1, case.what, case.stmts
                );
                let setting = (case.r1, 0.0, mfactor);
                match crate::port_flow::against_twin(module, plain, setting, &[], &at)? {
                    crate::port_flow::Compared::NoOperatingPoint => {
                        differences.push(format!("{at}: the circuit has no operating point"))
                    }
                    crate::port_flow::Compared::Done { differences: wrong, .. } => {
                        differences.extend(wrong)
                    }
                }
            }
        }
    }
    let by_case: Vec<String> = SWITCH_CASES
        .iter()
        .filter_map(|case| {
            let count = differences.iter().filter(|it| it.contains(case.what)).count();
            (count != 0).then(|| format!("{count} of \"{}\"", case.what))
        })
        .collect();
    assert!(
        differences.is_empty(),
        "{} differences ({}), the first of them:\n{}",
        differences.len(),
        by_case.join(", "),
        differences[..differences.len().min(8)].join("\n")
    );
    Ok(())
}
