//! The reference of a stored quantity (`MODULEFLAG_REACT_REF` and `react_ref_off` of the
//! descriptor, see "Reference of a stored quantity" in the header of the osdi crate).
//!
//! The unknown of `idt(expr, ic, assert)` is a running integral that a reset does not set
//! back, and the unknown of `idtmod()` is not wrapped: both grow without bound while the
//! result of the call stays small. A simulator that takes a tolerance from the size of what
//! the module stores for the node, its reactive residual q, loosens it as the unknown grows.
//! The module therefore publishes, for the node of such an unknown, a double r in the
//! instance data, the reference, which eval() writes together with q. q - r is the result
//! of the call in every evaluation: that is the size a tolerance is taken from.
//!
//! - [`descriptor`]: the flag, the member and which nodes have an entry.
//! - [`same_evaluation`]: q and r of one eval() belong together, held and not held, in an
//!   evaluation that is not accepted, with the trigger of an event, for two instances;
//!   accept() leaves the slot alone, the module keeps nothing in it, and eval() writes it
//!   exactly when it writes q.
//! - [`circular`]: the same for `idtmod()`, which keeps no state; its r moves by the modulus
//!   at every wrap, between two iterations of a time point as well.
//! - [`conditional`]: call sites that a parameter switches off.
//! - [`always`]: resets that never change; where the result is always 0 the reference is
//!   the stored quantity itself.
//!
//! The tests `idt_reset`, `idt_reset_accept` and `idt_reset_operator` check q - r against
//! the result after every eval() of theirs with [`check_result`].

use camino::Utf8PathBuf;
use mini_harness::Result;
use stdx::iter::zip;

use crate::compile_and_load_modules;
use crate::load::{
    osdi_str, EvalFlags, OsdiDescriptor, OsdiInstance, OsdiModel, MODULEFLAG_HIDDEN_STATE,
    MODULEFLAG_REACT_REF,
};
use crate::mock_sim::MockSimulation;

const SRC: &str = r#"`include "disciplines.vams"

// Nothing has a reference: integrals without a reset, a derivative, a filter.
module rr_none(in, rst, a, b, c, d);
    inout in, rst, a, b, c, d;
    electrical in, rst, a, b, c, d;
    analog begin
        I(a) <+ idt(V(in)) + 0.0 * V(rst);
        I(b) <+ idt(V(in), 0.5);
        I(c) <+ 1n * ddt(V(in));
        I(d) <+ laplace_nd(V(in), '{1.0}, '{1.0, 2.0});
    end
endmodule

// Two integrals with a reset and two circular integrators among equations that have no
// reference.
module rr_mixed(in, rst, p, r1, f, m1, r2, m2);
    inout in, rst, p, r1, f, m1, r2, m2;
    electrical in, rst, p, r1, f, m1, r2, m2;
    analog begin
        I(p) <+ idt(V(in), 0.5);
        I(r1) <+ idt(V(in), 0.25, V(rst) > 0.5);
        I(f) <+ laplace_nd(V(in), '{1.0}, '{1.0, 2.0});
        I(m1) <+ idtmod(V(in), 0.25, 1.0);
        I(r2) <+ idt(2.0 * V(in), -0.5, V(rst) > 0.5);
        I(m2) <+ idtmod(3.0 * V(in), 0.25, 2.0, -1.0);
    end
endmodule

// Circular integrators only: references, and nothing that accept() has to keep.
module rr_circular(in, a, b);
    inout in, a, b;
    electrical in, a, b;
    analog begin
        I(a) <+ idtmod(V(in), 0.25, 1.0);
        I(b) <+ idtmod(2.0 * V(in), 0.25, 2.0, -1.0);
    end
endmodule

// Call sites that run or do not run by a parameter (Verilog-AMS 2023, 4.5: an analog
// operator may stand in a conditional statement whose condition cannot change during a
// simulation).
module rr_cond(in, rst, out);
    inout in, rst, out;
    electrical in, rst, out;
    parameter real mode = 1.0;
    real y;
    analog begin
        y = 0.0;
        if (mode > 0.5 && mode < 1.5)
            y = idt(V(in), 0.25, V(rst) > 0.5);
        else if (mode > 1.5)
            y = idtmod(V(in), 0.25, 1.0);
        I(out) <+ y;
    end
endmodule

// A reset by an event, by a level, with an initial condition that moves, and a circular
// integrator.
module rr_sites(in, c, rst, hold, ev, lvl, mov, cir);
    inout in, c, rst, hold, ev, lvl, mov, cir;
    electrical in, c, rst, hold, ev, lvl, mov, cir;
    integer hit;
    analog begin
        hit = 0;
        @(timer(1.0, 1.0))
            hit = 1;
        I(ev) <+ idt(V(in), 0.5, hit);
        I(lvl) <+ idt(2.0 * V(in), 0.25, V(rst) > 0.5);
        I(mov) <+ idt(V(in), V(c), V(hold) > 0.5);
        I(cir) <+ idtmod(V(in), 0.25, 1.0, -0.5);
    end
endmodule

// Resets that never change: always active with ic = 0 (the result is 0 and the reference
// is the stored quantity itself), always active with another ic, and never active.
module rr_always(in, zero, half, never);
    inout in, zero, half, never;
    electrical in, zero, half, never;
    analog begin
        I(zero) <+ idt(V(in), 0.0, 1);
        I(half) <+ idt(V(in), 0.5, 1);
        I(never) <+ idt(V(in), 0.25, 0);
    end
endmodule
"#;

fn module(libs: &'static [OsdiDescriptor], name: &str) -> &'static OsdiDescriptor {
    libs.iter()
        .find(|desc| unsafe { osdi_str(desc.name) } == name)
        .unwrap_or_else(|| panic!("no module '{name}'"))
}

/// The modules of [`SRC`], with (`compact`) and without `-s`
fn compile(compact: bool) -> Result<&'static [OsdiDescriptor]> {
    let root_file = Utf8PathBuf::try_from(std::env::temp_dir())?
        .join(format!("openvaf_react_ref_{compact}_test.va"));
    std::fs::write(&root_file, SRC)?;
    Ok(compile_and_load_modules(&root_file, compact))
}

/// The node of the one implicit equation that the current into `out` depends on
fn equation_of(desc: &OsdiDescriptor, out: &str) -> &'static str {
    let nodes = desc.nodes();
    let name = |node: u32| unsafe { osdi_str(nodes[node as usize].name) };
    let mut equations = desc.matrix_entries().iter().filter_map(|entry| {
        let internal = entry.nodes.node_2 >= desc.num_terminals;
        (name(entry.nodes.node_1) == out && internal).then(|| name(entry.nodes.node_2))
    });
    let equation = equations.next().unwrap_or_else(|| panic!("'{out}' depends on no equation"));
    assert!(equations.next().is_none(), "'{out}' depends on several equations");
    equation
}

/// The nodes that have a reference. Checks every entry: only an internal node that has a
/// reactive residual has one, and the reference is a double inside the instance data in a
/// slot of its own. The one exception is a reference that is the stored quantity itself (a
/// result that is always 0): it lies in the slot of the reactive residual of its own node.
/// It shares a slot with nothing else that is stored for a node.
fn referenced(desc: &OsdiDescriptor, what: &str) -> Vec<&'static str> {
    let nodes = desc.nodes();
    let mut names = Vec::new();
    let mut offsets = Vec::new();
    for (i, (node, &offset)) in zip(nodes, desc.react_refs()).enumerate() {
        if offset == u32::MAX {
            continue;
        }
        let name = unsafe { osdi_str(node.name) };
        assert!(i >= desc.num_terminals as usize, "{what}: the terminal {name} has a reference");
        assert_ne!(node.react_residual_off, u32::MAX, "{what}, {name}: no reactive residual");
        assert!(
            offset % 8 == 0 && offset + 8 <= desc.instance_size,
            "{what}, {name}: the reference is at {offset}, the instance has {} bytes",
            desc.instance_size
        );
        assert!(!offsets.contains(&offset), "{what}, {name}: two references at {offset}");
        names.push(name);
        offsets.push(offset);
    }
    for (node, &own) in zip(nodes, desc.react_refs()) {
        let name = unsafe { osdi_str(node.name) };
        for (stored, reactive) in [
            (node.resist_residual_off, false),
            (node.react_residual_off, true),
            (node.resist_limit_rhs_off, false),
            (node.react_limit_rhs_off, false),
        ] {
            assert!(
                !offsets.contains(&stored) || (reactive && stored == own),
                "{what}: a reference shares its slot with what is stored for {name}"
            );
        }
    }
    names
}

/// How far q - r may be from the result where r is the unknown minus the result (a held
/// result, a circular integrator): the rounding of two numbers of the size of q
fn rounding(q: f64, result: f64) -> f64 {
    2.0 * f64::EPSILON * (q.abs() + result.abs())
}

/// What the last eval() stored for `node`, whose unknown was `unknown`: the reactive
/// residual is the unknown itself, and with the reference it leaves the `result` of the
/// call, to the rounding of the unknown
pub fn check_result(instance: &OsdiInstance, node: &str, unknown: f64, result: f64, what: &str) {
    let (q, r) = instance.stored(node).unwrap_or_else(|| panic!("{what}: {node} has no reference"));
    assert!(q == unknown, "{what}, {node}: stores {q} for the unknown {unknown}");
    assert!(
        (q - r - result).abs() <= rounding(q, result),
        "{what}, {node}: q = {q}, r = {r}, q - r = {}, the result is {result}",
        q - r
    );
}

/// The flag, the member and the entries. A module without such an integral has the flag
/// clear and the member NULL ([`OsdiDescriptor::react_refs`] checks that the two agree, for
/// every module whose descriptor a test prints). A module with one has an entry for the
/// node of each integral with a reset and of each circular integrator and for no other
/// node. With and without `-s`.
pub fn descriptor() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    for compact in [true, false] {
        let libs = compile(compact)?;
        let what = |name: &str| format!("compact = {compact}, {name}");

        let none = module(libs, "rr_none");
        assert_eq!(none.module_flags & MODULEFLAG_REACT_REF, 0, "{}", what("rr_none"));
        assert!(none.react_ref_off.is_null(), "{}: the member is not NULL", what("rr_none"));
        assert!(none.react_refs().is_empty(), "{}", what("rr_none"));
        assert!(none.num_nodes > none.num_terminals, "{}: no equation", what("rr_none"));

        let mixed = module(libs, "rr_mixed");
        assert_ne!(mixed.module_flags & MODULEFLAG_REACT_REF, 0, "{}", what("rr_mixed"));
        assert_ne!(mixed.module_flags & MODULEFLAG_HIDDEN_STATE, 0, "{}", what("rr_mixed"));
        assert_eq!(mixed.react_refs().len(), mixed.num_nodes as usize, "{}", what("rr_mixed"));
        let mut expected = ["r1", "m1", "r2", "m2"].map(|out| equation_of(mixed, out)).to_vec();
        expected.sort_unstable();
        let mut got = referenced(mixed, &what("rr_mixed"));
        got.sort_unstable();
        assert_eq!(got, expected, "{}", what("rr_mixed"));
        // the integral without a reset and the states of the filter have none
        assert!(!got.contains(&equation_of(mixed, "p")), "{}", what("rr_mixed"));
        let equations = (mixed.num_nodes - mixed.num_terminals) as usize;
        assert!(equations > got.len() + 1, "{}: {equations} equations", what("rr_mixed"));

        // a circular integrator keeps nothing from one time point to the next
        let circular = module(libs, "rr_circular");
        assert_ne!(circular.module_flags & MODULEFLAG_REACT_REF, 0, "{}", what("rr_circular"));
        assert_eq!(circular.module_flags & MODULEFLAG_HIDDEN_STATE, 0, "{}", what("rr_circular"));
        assert_eq!(referenced(circular, &what("rr_circular")).len(), 2, "{}", what("rr_circular"));

        // a call site that a parameter can switch off has its entry all the same
        let cond = module(libs, "rr_cond");
        assert_ne!(cond.module_flags & MODULEFLAG_REACT_REF, 0, "{}", what("rr_cond"));
        assert_eq!(
            referenced(cond, &what("rr_cond")),
            ["implicit_equation_0", "implicit_equation_1"],
            "{}",
            what("rr_cond")
        );

        let sites = module(libs, "rr_sites");
        assert_ne!(sites.module_flags & MODULEFLAG_REACT_REF, 0, "{}", what("rr_sites"));
        assert_eq!(referenced(sites, &what("rr_sites")).len(), 4, "{}", what("rr_sites"));
    }
    Ok(())
}

const SITES: usize = 4;
const OUT: [&str; SITES] = ["ev", "lvl", "mov", "cir"];
const EV: usize = 0;
const LVL: usize = 1;
const MOV: usize = 2;
const CIR: usize = 3;
const INTEGRAND: f64 = 2.0;
/// A value that no evaluation of these tests writes
const POISON: f64 = -4.5e33;

/// One time point of an instance of `rr_sites`
#[derive(Clone, Copy)]
struct Point {
    flags: EvalFlags,
    time: f64,
    unknowns: [f64; SITES],
    c: f64,
    rst: f64,
    hold: f64,
    fire: bool,
}

/// An instance of `rr_sites` and its simulator
struct Device<'a> {
    model: &'a OsdiModel,
    instance: OsdiInstance,
    sim: MockSimulation,
    /// the nodes of the equations of the four call sites
    eq: [&'static str; SITES],
    what: String,
}

impl<'a> Device<'a> {
    fn new(model: &'a OsdiModel, what: String) -> Result<Self> {
        let desc = model.descriptor;
        let mut instance = model.new_instance();
        let sim = instance.mock_simulation(model, desc.num_terminals, 300.0)?;
        let eq = OUT.map(|out| equation_of(desc, out));
        Ok(Device { model, instance, sim, eq, what })
    }

    fn set(&mut self, point: &Point) {
        self.sim.clear();
        self.sim.abstime = point.time;
        self.sim.dt = if point.time == 0.0 { 0.0 } else { 0.1 };
        self.sim.set_voltage("in", INTEGRAND);
        self.sim.set_voltage("c", point.c);
        self.sim.set_voltage("rst", point.rst);
        self.sim.set_voltage("hold", point.hold);
        for k in 0..SITES {
            self.sim.set_voltage(OUT[k], 0.0);
            self.sim.set_voltage(self.eq[k], point.unknowns[k]);
        }
        self.instance.set_event_trigger(0, i32::from(point.fire));
    }

    /// An eval() that calculates everything: the results of the four calls
    fn eval(&mut self, point: &Point) -> [f64; SITES] {
        self.set(point);
        self.instance.eval(self.model, &mut self.sim, point.flags | EvalFlags::SCHEDULES_EVENTS);
        self.instance.load_dae(self.model, &mut self.sim);
        OUT.map(|out| self.sim.read_residual(out).0)
    }

    /// An eval() with exactly the flags of `point`
    fn eval_exact(&mut self, point: &Point) {
        self.set(point);
        let flags = point.flags | EvalFlags::SCHEDULES_EVENTS;
        self.instance.eval_exact(self.model, &mut self.sim, flags);
    }

    fn accept(&self, point: &Point) {
        self.instance.accept(self.model, point.time, self.sim.dt);
    }

    /// q and r of the four nodes as the instance data holds them
    fn stored(&self) -> [(f64, f64); SITES] {
        self.eq.map(|eq| {
            self.instance
                .stored(eq)
                .unwrap_or_else(|| panic!("{}: {eq} has no reference", self.what))
        })
    }

    /// Overwrites the four references
    fn poison(&self) {
        for eq in self.eq {
            let (_, r) = self.instance.stored_offsets(eq).unwrap();
            self.instance.write_f64(r, POISON);
        }
    }

    /// q is the unknown of `point`, and q - r is the result of the call: `results` are
    /// those of the eval(), if it calculated them, and `expected` the numbers worked out by
    /// hand. Where a result is not held (`held`) the module subtracts the same two numbers,
    /// so q - r is the result to the last bit; the circular integrator and a held result
    /// are within the rounding of q.
    fn check(
        &self,
        step: &str,
        point: &Point,
        results: Option<[f64; SITES]>,
        expected: [f64; SITES],
        held: [bool; SITES],
    ) {
        let what = &self.what;
        let stored = self.stored();
        for k in 0..SITES {
            let (q, r) = stored[k];
            let (site, unknown) = (OUT[k], point.unknowns[k]);
            assert!(q == unknown, "{what}, {step}, {site}: stores {q} for the unknown {unknown}");
            assert!(r.is_finite() && r != POISON, "{what}, {step}, {site}: r = {r}");
            let diff = q - r;
            let by_hand = expected[k];
            let Some(results) = results else {
                assert!(
                    (diff - by_hand).abs() <= 4.0 * rounding(q, by_hand),
                    "{what}, {step}, {site}: q = {q}, r = {r}, q - r = {diff}, expected {by_hand}"
                );
                continue;
            };
            let result = results[k];
            let same = if held[k] || k == CIR {
                (diff - result).abs() <= rounding(q, result)
            } else {
                diff == result
            };
            assert!(
                same,
                "{what}, {step}, {site}: q = {q}, r = {r}, q - r = {diff}, the result is {result}"
            );
            assert!(
                (result - by_hand).abs() <= 4.0 * rounding(q, by_hand),
                "{what}, {step}, {site}: the result is {result}, expected {by_hand}"
            );
        }
    }
}

fn bits(stored: [(f64, f64); SITES]) -> [(u64, u64); SITES] {
    stored.map(|(q, r)| (q.to_bits(), r.to_bits()))
}

/// The circular integrator of `rr_sites`: within [-0.5, 0.5)
fn wrap(integral: f64) -> f64 {
    integral - (integral + 0.5).floor()
}

/// q - r of one eval() is the result of the call.
///
/// The unknowns are large, as after many resets (1e6 and more), and the results are small.
/// An integral with a reset that is not held returns the unknown minus the offset of the
/// last accepted point, and r is that offset; one that is held returns ic, and r is the
/// unknown minus ic, the offset that accept() would keep. The circular integrator has r =
/// the unknown minus what it returns.
///
/// - An evaluation that is not accepted changes r and leaves no trace: the next eval()
///   starts from the accepted state.
/// - accept() does not write the slot.
/// - The module keeps nothing in the slot: whatever is in it, the next evaluations are
///   the same.
/// - eval() writes r when it writes the reactive residual (`CALC_REACT_RESIDUAL`) and
///   leaves both alone when it does not, so that the two always belong to one eval(): an
///   operating point evaluation that asks for no reactive part is one of these.
/// - Each instance has its own.
pub fn same_evaluation() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    for compact in [true, false] {
        let libs = compile(compact)?;
        let desc = module(libs, "rr_sites");
        let model = desc.new_model();
        model.process_params()?;
        let mut a = Device::new(&model, format!("compact = {compact}, instance a"))?;
        let mut b = Device::new(&model, format!("compact = {compact}, instance b"))?;
        let none = [false; SITES];
        let all = [true, true, true, false];

        // The initial condition, on the way to its solution and solved: every integral
        // with a reset is held at ic.
        let ic = |c: f64| [0.5, 0.25, c, 0.25];
        let start = Point {
            flags: EvalFlags::ANALYSIS_IC,
            time: 0.0,
            unknowns: [3.0, -2.0, 1e3, 7.0],
            c: 0.7,
            rst: 0.0,
            hold: 0.0,
            fire: false,
        };
        let results = a.eval(&start);
        a.check(
            "on the way to the initial condition",
            &start,
            Some(results),
            [0.5, 0.25, 0.7, 0.0],
            all,
        );
        let start = Point { unknowns: ic(0.7), ..start };
        let results = a.eval(&start);
        a.check("the initial condition", &start, Some(results), ic(0.7), all);
        a.accept(&start);

        // The other instance starts elsewhere and is evaluated between the steps of the
        // first one, whose slots it leaves alone.
        let b_start = Point { unknowns: [-40.5, 17.25, 0.125, -3.25], c: 0.125, ..start };
        let before = bits(a.stored());
        let results = b.eval(&b_start);
        b.check("the initial condition", &b_start, Some(results), [0.5, 0.25, 0.125, -0.25], all);
        b.accept(&b_start);
        assert_eq!(bits(a.stored()), before, "compact = {compact}: an eval() of instance b");

        // The integration, far from the start: ic + what the unknown has moved.
        let far = [1e6 + 0.1, 2e6 + 0.3, 1e3 + 0.7, 5e5 + 0.4];
        let tran = |time: f64, moved: [f64; SITES]| Point {
            flags: EvalFlags::ANALYSIS_TRAN,
            time,
            unknowns: std::array::from_fn(|k| ic(0.7)[k] + moved[k]),
            c: 3.0,
            rst: 0.0,
            hold: 0.0,
            fire: false,
        };
        let point = tran(0.1, far);
        let results = a.eval(&point);
        let expected = [0.5 + far[EV], 0.25 + far[LVL], 0.7 + far[MOV], wrap(0.25 + far[CIR])];
        a.check("no reset", &point, Some(results), expected, none);
        a.accept(&point);

        // A reset of all three at that point, accepted: the offsets are now of the size of
        // the unknowns.
        let reset = Point { time: 0.2, rst: 1.0, hold: 1.0, fire: true, ..point };
        let results = a.eval(&reset);
        let at_reset = [0.5, 0.25, 3.0, expected[CIR]];
        a.check("the reset", &reset, Some(results), at_reset, all);
        a.accept(&reset);
        // the offsets that accept() has kept, as the reference showed them
        let kept = a.stored().map(|(_, r)| r);

        // The results are small again, the difference of two large numbers. r is the
        // offset that was accepted.
        let moved = |by: [f64; SITES]| -> [f64; SITES] { std::array::from_fn(|k| far[k] + by[k]) };
        let small = [0.001, 0.002, 0.003, 0.004];
        let point = tran(0.3, moved(small));
        let results = a.eval(&point);
        let after = |by: [f64; SITES]| -> [f64; SITES] {
            [0.5 + by[EV], 0.25 + by[LVL], 3.0 + by[MOV], wrap(0.25 + (far[CIR] + by[CIR]))]
        };
        a.check("after the reset", &point, Some(results), after(small), none);
        for k in [EV, LVL, MOV] {
            let r = a.stored()[k].1;
            assert!(r == kept[k], "compact = {compact}, {}: r = {r}, kept {}", OUT[k], kept[k]);
        }
        a.accept(&point);

        // instance b in between: a reset of its own, not accepted
        let before = bits(a.stored());
        let b_point = Point {
            flags: EvalFlags::ANALYSIS_TRAN,
            time: 0.1,
            unknowns: [-39.0, 20.0, 0.5, -3.0],
            rst: 1.0,
            ..b_start
        };
        let results = b.eval(&b_point);
        let b_held = [false, true, false, false];
        b.check("a reset", &b_point, Some(results), [2.0, 0.25, 0.5, 0.0], b_held);
        assert_eq!(bits(a.stored()), before, "compact = {compact}: an eval() of instance b");

        // An evaluation that is not accepted (an iteration on the way, a rejected time
        // point): r of a held result is the unknown minus ic, not the accepted offset.
        let larger = [0.011, 0.012, 0.013, 0.014];
        let rejected = Point { rst: 1.0, ..tran(0.4, moved(larger)) };
        let results = a.eval(&rejected);
        let mut expected = after(larger);
        expected[LVL] = 0.25;
        a.check(
            "a reset that is not accepted",
            &rejected,
            Some(results),
            expected,
            [false, true, false, false],
        );
        let r = a.stored()[LVL].1;
        assert!(r != kept[LVL], "compact = {compact}: r = {r} in a reset, as without one");
        // It leaves no trace: the same point without the reset starts from the accepted
        // state, and r is the accepted offset again.
        let point = tran(0.4, moved(larger));
        let results = a.eval(&point);
        a.check("after a reset that was not accepted", &point, Some(results), after(larger), none);
        let r = a.stored()[LVL].1;
        assert!(
            r == kept[LVL],
            "compact = {compact}: r = {r}, the accepted offset is {}",
            kept[LVL]
        );

        // accept() does not write the slot: not what eval() left there, and not what
        // anybody else did.
        let before = bits(a.stored());
        a.accept(&point);
        assert_eq!(bits(a.stored()), before, "compact = {compact}: accept() wrote a reference");
        let hold = Point { rst: 1.0, hold: 1.0, c: 5.0, ..tran(0.5, moved(larger)) };
        let results = a.eval(&hold);
        let mut expected = after(larger);
        (expected[LVL], expected[MOV]) = (0.25, 5.0);
        a.check("a reset of two", &hold, Some(results), expected, [false, true, true, false]);
        a.poison();
        a.accept(&hold);
        for (q, r) in a.stored() {
            assert!(r == POISON, "compact = {compact}: accept() wrote a reference ({q}, {r})");
        }
        // The module keeps nothing in the slot: the results go on from the reset that was
        // accepted, and eval() writes the references anew.
        let further = [0.021, 0.022, 0.023, 0.024];
        let point = tran(0.6, moved(further));
        let results = a.eval(&point);
        let mut expected = after(further);
        expected[LVL] = 0.25 + further[LVL] - larger[LVL];
        expected[MOV] = 5.0 + further[MOV] - larger[MOV];
        a.check("after a reset with the slots overwritten", &point, Some(results), expected, none);
        a.accept(&point);

        // The trigger of the event: its statement runs in that evaluation, which is held.
        let at_event = [0.031, 0.032, 0.033, 0.034];
        let event = Point { fire: true, ..tran(0.7, moved(at_event)) };
        let results = a.eval(&event);
        let mut expected = after(at_event);
        expected[EV] = 0.5;
        expected[LVL] = 0.25 + at_event[LVL] - larger[LVL];
        expected[MOV] = 5.0 + at_event[MOV] - larger[MOV];
        a.check("the event", &event, Some(results), expected, [true, false, false, false]);
        a.accept(&event);
        let last = [0.041, 0.042, 0.043, 0.044];
        let point = tran(0.8, moved(last));
        let results = a.eval(&point);
        let mut expected = after(last);
        expected[EV] = 0.5 + last[EV] - at_event[EV];
        expected[LVL] = 0.25 + last[LVL] - larger[LVL];
        expected[MOV] = 5.0 + last[MOV] - larger[MOV];
        a.check("after the event", &point, Some(results), expected, none);
        a.accept(&point);

        // An eval() that does not write the reactive residual: q and r stay those of the
        // eval() before, at other unknowns and with a reset.
        let before = bits(a.stored());
        let resistive = EvalFlags::CALC_RESIST_RESIDUAL | EvalFlags::CALC_RESIST_JACOBIAN;
        let elsewhere = [0.5, 0.6, 0.7, 0.8];
        let other = Point { rst: 1.0, ..tran(0.9, moved(elsewhere)) };
        a.eval_exact(&Point {
            flags: EvalFlags::ANALYSIS_TRAN | resistive | EvalFlags::CALC_REACT_JACOBIAN,
            ..other
        });
        assert_eq!(
            bits(a.stored()),
            before,
            "compact = {compact}: an eval() without CALC_REACT_RESIDUAL wrote q or r"
        );
        // an operating point evaluation asks for nothing reactive and holds every result
        a.eval_exact(&Point {
            flags: EvalFlags::ANALYSIS_DC
                | EvalFlags::ANALYSIS_STATIC
                | resistive
                | EvalFlags::CALC_OP,
            ..other
        });
        assert_eq!(
            bits(a.stored()),
            before,
            "compact = {compact}: an operating point evaluation wrote q or r"
        );
        // One that asks for the reactive residual and nothing else writes both. The
        // module does not integrate without CALC_REACT_JACOBIAN: every result is held.
        a.poison();
        a.eval_exact(&Point {
            flags: EvalFlags::ANALYSIS_TRAN | EvalFlags::CALC_REACT_RESIDUAL,
            ..other
        });
        let expected = [0.5, 0.25, 3.0, after(elsewhere)[CIR]];
        a.check("the reactive residual alone", &other, None, expected, all);
        // and with the reactive Jacobian it integrates: the reset of V(rst) holds one
        a.poison();
        let reactive = EvalFlags::CALC_REACT_RESIDUAL | EvalFlags::CALC_REACT_JACOBIAN;
        a.eval_exact(&Point { flags: EvalFlags::ANALYSIS_TRAN | reactive, ..other });
        let mut expected = after(elsewhere);
        expected[EV] = 0.5 + elsewhere[EV] - at_event[EV];
        expected[LVL] = 0.25;
        expected[MOV] = 5.0 + elsewhere[MOV] - larger[MOV];
        a.check("the reactive part alone", &other, None, expected, [false, true, false, false]);

        // instance b went on from its own accepted state all the while
        let b_point = Point { rst: 0.0, ..b_point };
        let results = b.eval(&b_point);
        b.check(
            "after a reset that was not accepted",
            &b_point,
            Some(results),
            [2.0, 3.0, 0.5, 0.0],
            none,
        );
    }
    Ok(())
}

/// The reference of a circular integrator: the unknown minus what `idtmod()` returns, at
/// unknowns of every size and sign and in an analysis that does not integrate. The module
/// keeps no state, so accept() has nothing to do, and it does not write the slot.
pub fn circular() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    // (output, modulus, offset)
    const CALLS: [(&str, f64, f64); 2] = [("a", 1.0, 0.0), ("b", 2.0, -1.0)];
    const UNKNOWNS: [f64; 10] =
        [0.3, -0.3, 1.75, -7.25, 1000.125, -1e6 - 0.625, 123456789.375, 1e12 + 0.5, -3e15, 0.0];

    for compact in [true, false] {
        let libs = compile(compact)?;
        let desc = module(libs, "rr_circular");
        let model = desc.new_model();
        model.process_params()?;
        let mut instance = model.new_instance();
        let mut sim = instance.mock_simulation(&model, desc.num_terminals, 300.0)?;
        let eq = CALLS.map(|(out, ..)| equation_of(desc, out));

        for flags in [EvalFlags::ANALYSIS_IC, EvalFlags::ANALYSIS_TRAN] {
            for (i, unknown) in UNKNOWNS.into_iter().enumerate() {
                sim.clear();
                sim.abstime = 0.1 * i as f64;
                sim.dt = 0.1;
                sim.set_voltage("in", INTEGRAND);
                for (k, (out, ..)) in CALLS.into_iter().enumerate() {
                    sim.set_voltage(out, 0.0);
                    // the two unknowns differ
                    sim.set_voltage(eq[k], unknown * (k + 1) as f64);
                }
                instance.eval(&model, &mut sim, flags);
                instance.load_dae(&model, &mut sim);
                let stored = eq.map(|eq| instance.stored(eq).unwrap());
                instance.accept(&model, sim.abstime, sim.dt);
                for (k, (out, modulus, offset)) in CALLS.into_iter().enumerate() {
                    let what = format!("compact = {compact}, {flags:?}, {out}");
                    let unknown = unknown * (k + 1) as f64;
                    let result = sim.read_residual(out).0;
                    assert!(
                        (offset..offset + modulus).contains(&result),
                        "{what}: {result} for {unknown}"
                    );
                    let turns = ((unknown - offset) / modulus).floor();
                    let by_hand = unknown - turns * modulus;
                    assert!(
                        (result - by_hand).abs() <= 4.0 * rounding(unknown, modulus),
                        "{what}: {result} for {unknown}, expected {by_hand}"
                    );
                    check_result(&instance, eq[k], unknown, result, &what);
                    let (q, r) = stored[k];
                    assert!(r == q - result, "{what}: r = {r} for q = {q} and the result {result}");
                    let kept = instance.stored(eq[k]).unwrap();
                    assert!(kept == (q, r), "{what}: accept() wrote {kept:?} over ({q}, {r})");
                }
            }
        }

        // r moves by the modulus where the unknown passes a wrap: with no reset and no
        // event, and from one evaluation of a time point to the next (two iterations) as
        // from one time point to the next. q is the unknown, which is continuous; q - r,
        // the result, is a sawtooth. Whoever uses r has to take it from the eval() that
        // gave q.
        // (the unknowns of the two calls, by how many moduli each r moves on the way there)
        let steps = [
            ([1e6 + 0.375, 2e6 + 0.5], [0.0, 0.0]),
            ([1e6 + 0.875, 2e6 + 1.25], [0.0, 1.0]),
            ([1e6 + 1.125, 2e6 + 1.5], [1.0, 0.0]),
            ([1e6 + 0.875, 2e6 + 0.75], [-1.0, -1.0]),
            ([1e6 + 3.5, 2e6 - 4.5], [3.0, -2.0]),
        ];
        let mut last: Option<[f64; 2]> = None;
        for (i, (unknowns, wraps)) in steps.into_iter().enumerate() {
            sim.clear();
            sim.abstime = 2.0;
            sim.dt = 0.1;
            sim.set_voltage("in", INTEGRAND);
            for (k, (out, ..)) in CALLS.into_iter().enumerate() {
                sim.set_voltage(out, 0.0);
                sim.set_voltage(eq[k], unknowns[k]);
            }
            instance.eval(&model, &mut sim, EvalFlags::ANALYSIS_TRAN);
            instance.load_dae(&model, &mut sim);
            let mut now = [0.0; 2];
            for (k, (out, modulus, _)) in CALLS.into_iter().enumerate() {
                let what = format!("compact = {compact}, iteration {i}, {out}");
                let result = sim.read_residual(out).0;
                check_result(&instance, eq[k], unknowns[k], result, &what);
                let (q, r) = instance.stored(eq[k]).unwrap();
                now[k] = r;
                if let Some(last) = last {
                    let moved = r - last[k];
                    assert!(
                        (moved - wraps[k] * modulus).abs() <= rounding(q, modulus),
                        "{what}: r moved by {moved}, expected {} moduli of {modulus}",
                        wraps[k]
                    );
                }
            }
            last = Some(now);
        }
    }
    Ok(())
}

/// A call site in a conditional statement whose condition is a parameter. The node of its
/// equation has an entry whatever the parameter is. Where the call site runs, q - r is its
/// result; where it does not, the node is collapsed and nothing but zeros is stored for it.
pub fn conditional() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    const EQ: [&str; 2] = ["implicit_equation_0", "implicit_equation_1"];
    for compact in [true, false] {
        let libs = compile(compact)?;
        let desc = module(libs, "rr_cond");
        // (the parameter, the equation whose call site runs)
        for (mode, runs) in [(1.0, Some(0)), (2.0, Some(1)), (0.0, None)] {
            let what = format!("compact = {compact}, mode = {mode}");
            let model = desc.new_model();
            model.set_real_param(desc.param_id("mode"), mode);
            model.process_params()?;
            let mut instance = model.new_instance();
            let mut sim = instance.mock_simulation(&model, desc.num_terminals, 300.0)?;
            for (k, eq) in EQ.into_iter().enumerate() {
                assert_eq!(sim.nodes.contains(eq), runs == Some(k), "{what}: the node {eq}");
            }
            // (analysis, the unknown, V(rst))
            let points = [
                (EvalFlags::ANALYSIS_IC, 0.25, 0.0),
                (EvalFlags::ANALYSIS_TRAN, 1e6 + 0.375, 0.0),
                (EvalFlags::ANALYSIS_TRAN, 1e6 + 0.5, 1.0),
                (EvalFlags::ANALYSIS_TRAN, 1e6 + 0.625, 0.0),
            ];
            // what the result is: the integral from the reset, the circular integrator, 0
            let expected = [[0.25, 1e6 + 0.375, 0.25, 0.375], [0.25, 0.375, 0.5, 0.625], [0.0; 4]];
            for (i, (flags, unknown, rst)) in points.into_iter().enumerate() {
                sim.clear();
                sim.abstime = 0.1 * i as f64;
                sim.dt = if i == 0 { 0.0 } else { 0.1 };
                sim.set_voltage("in", INTEGRAND);
                sim.set_voltage("rst", rst);
                sim.set_voltage("out", 0.0);
                if let Some(k) = runs {
                    sim.set_voltage(EQ[k], unknown);
                }
                instance.eval(&model, &mut sim, flags);
                instance.load_dae(&model, &mut sim);
                let result = sim.read_residual("out").0;
                let by_hand = expected[runs.unwrap_or(2)][i];
                assert!(
                    (result - by_hand).abs() <= 4.0 * rounding(unknown, by_hand),
                    "{what}, point {i}: {result}, expected {by_hand}"
                );
                for (k, eq) in EQ.into_iter().enumerate() {
                    if runs == Some(k) {
                        check_result(&instance, eq, unknown, result, &format!("{what}, point {i}"));
                    } else {
                        let stored = instance.stored(eq).unwrap();
                        assert!(stored == (0.0, 0.0), "{what}, point {i}, {eq}: {stored:?}");
                    }
                }
                instance.accept(&model, sim.abstime, sim.dt);
            }
        }
    }
    Ok(())
}

/// Resets that never change. An integral that is always held at ic = 0 returns 0, and the
/// unknown runs on behind it: its reference is the unknown, which is what is stored for the
/// node anyway. q - r is the result of the call for each of the three.
pub fn always() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    const EQ: [&str; 3] = ["implicit_equation_0", "implicit_equation_1", "implicit_equation_2"];
    const OUT: [&str; 3] = ["zero", "half", "never"];
    for compact in [true, false] {
        let libs = compile(compact)?;
        let desc = module(libs, "rr_always");
        let what = format!("compact = {compact}, rr_always");
        assert_ne!(desc.module_flags & MODULEFLAG_REACT_REF, 0, "{what}");
        assert_eq!(referenced(desc, &what), EQ, "{what}");

        let model = desc.new_model();
        model.process_params()?;
        let mut instance = model.new_instance();
        let mut sim = instance.mock_simulation(&model, desc.num_terminals, 300.0)?;
        // (analysis, how far the three unknowns are from where they started)
        let points = [
            (EvalFlags::ANALYSIS_IC, 0.0),
            (EvalFlags::ANALYSIS_TRAN, 0.375),
            (EvalFlags::ANALYSIS_TRAN, 1e6 + 0.625),
            (EvalFlags::ANALYSIS_TRAN, -3e9 - 0.125),
        ];
        let start = [0.0, 0.5, 0.25];
        for (i, (flags, moved)) in points.into_iter().enumerate() {
            sim.clear();
            sim.abstime = 0.1 * i as f64;
            sim.dt = if i == 0 { 0.0 } else { 0.1 };
            sim.set_voltage("in", INTEGRAND);
            for k in 0..3 {
                sim.set_voltage(OUT[k], 0.0);
                sim.set_voltage(EQ[k], start[k] + moved);
            }
            instance.eval(&model, &mut sim, flags);
            instance.load_dae(&model, &mut sim);
            let expected = [0.0, 0.5, 0.25 + moved];
            for k in 0..3 {
                let what = format!("{what}, point {i}, {}", OUT[k]);
                let unknown = start[k] + moved;
                let result = sim.read_residual(OUT[k]).0;
                assert!(
                    (result - expected[k]).abs() <= 4.0 * rounding(unknown, expected[k]),
                    "{what}: {result}, expected {}",
                    expected[k]
                );
                check_result(&instance, EQ[k], unknown, result, &what);
            }
            // held at 0: r is q, the same number
            let (q, r) = instance.stored(EQ[0]).unwrap();
            assert!(q.to_bits() == r.to_bits(), "{what}, point {i}: q = {q}, r = {r}");
            instance.accept(&model, sim.abstime, sim.dt);
        }
    }
    Ok(())
}
