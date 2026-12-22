//! `$monitor` and `$fmonitor` (Verilog-AMS 2023, 9.4.1 and 9.5.2): "for each accepted step,
//! if the variable or an expression in the argument list changes value compared with the
//! last accepted step —with the exception of the $abstime or $realtime system
//! functions—the entire argument list is displayed at the end of the time step as if
//! reported by the $strobe task."
//!
//! Which step is accepted and what was shown last is the simulator's knowledge: the
//! simulator compares, the library keeps nothing. A library in which such a task can run in
//! an evaluation has one more global pointer, `osdi_monitor`, which the simulator sets as it
//! sets `osdi_log` (the header has the contract). Where it is set, the task calls it with
//! the text, whether it is `$fmonitor` and its descriptor, the number of the task in the
//! module (its site) and a key: the values of the argument list in their order without
//! each argument that is `$abstime` itself. Two calls of a site have equal keys exactly
//! when no value of the list changed. Where the pointer is null, the task makes the call
//! of `$strobe` or `$fstrobe`, as before.
//!
//! The mock simulator records every text that it is handed, in the order of the calls
//! ([`SimCall`]). Each module is compiled without `-s`, with it and with `-O 0`, and run
//! with the entry set and with the pointer null; what is expected is written by hand, once
//! for both ([`Exp`]). A test `x` has the entry set, its twin `x_unset` has not.

use std::cell::RefCell;
use std::collections::HashMap;
use std::ffi::CString;

use camino::Utf8PathBuf;
use mini_harness::Result;

use crate::file_tasks::{find, load, module, report, same, MODES};
use crate::load::{
    calls_recorded, provide_file_entries, provide_monitor, record_calls, take_calls, EvalFlags,
    FileEntries, OsdiDescriptor, SimCall, LOG_LVL_DEBUG, LOG_LVL_DISPLAY, LOG_LVL_ERR,
    LOG_LVL_INFO, LOG_LVL_WARN,
};

const TRAN: EvalFlags = EvalFlags::ANALYSIS_TRAN;

/// A value of a key
#[derive(Debug, Clone, Copy)]
enum K<'a> {
    /// A real: its 8 bytes. -0 is given as +0 and a NaN as [`ONE_NAN`].
    R(f64),
    /// An integer: its 4 bytes
    I(i32),
    /// A string: its bytes and a NUL
    S(&'a str),
}
use K::{I, R, S};

/// The NaN that stands for every NaN in a key
const ONE_NAN: u64 = 0x7ff8_0000_0000_0000;

/// The bytes of the values `vals` in their order, nothing between them
fn key(vals: &[K]) -> Vec<u8> {
    let mut key = Vec::new();
    for val in vals {
        match *val {
            R(val) => key.extend_from_slice(&val.to_ne_bytes()),
            I(val) => key.extend_from_slice(&val.to_ne_bytes()),
            S(val) => {
                key.extend_from_slice(val.as_bytes());
                key.push(0);
            }
        }
    }
    key
}

/// What one execution of a task is expected to hand the simulator
#[derive(Debug, Clone)]
enum Exp {
    /// A `$monitor` (`fd` is `None`) or an `$fmonitor` with its descriptor: the number of
    /// the task, its text and its key
    Task { fd: Option<u32>, site: u32, text: String, key: Vec<u8> },
    /// A call of another task, the same with the entry and without
    Other(SimCall),
}

/// A `$monitor`: the task `site` with `text` and the values `vals` in its key
fn mon(site: u32, text: &str, vals: &[K]) -> Exp {
    Exp::Task { fd: None, site, text: text.to_owned(), key: key(vals) }
}

/// An `$fmonitor` to `fd`: its key begins with the 4 bytes of the descriptor
fn fmon(fd: u32, site: u32, text: &str, vals: &[K]) -> Exp {
    let mut bytes = fd.to_ne_bytes().to_vec();
    bytes.extend(key(vals));
    Exp::Task { fd: Some(fd), site, text: text.to_owned(), key: bytes }
}

/// `osdi_log(handle, text, lvl)` of the mock simulator's handle
fn log(lvl: u32, text: &str) -> Exp {
    Exp::Other(SimCall::Log { handle: "foo".to_owned(), lvl, text: text.to_owned() })
}

/// `osdi_fwrite(handle, fd, text, lvl)`
fn write(fd: u32, lvl: u32, text: &str) -> Exp {
    let handle = "foo".to_owned();
    Exp::Other(SimCall::Write { handle, descriptor: fd, lvl, text: text.to_owned() })
}

impl Exp {
    /// The call that is expected: of `osdi_monitor` if the entry is `set`, and otherwise
    /// the call of `$strobe` or `$fstrobe` with the same text
    fn call(&self, set: bool, handle: &str) -> SimCall {
        let handle = handle.to_owned();
        match self {
            Exp::Task { fd, site, text, key } if set => SimCall::Monitor {
                handle,
                file: u32::from(fd.is_some()),
                descriptor: fd.unwrap_or(0),
                text: text.clone(),
                site: *site,
                key: key.clone(),
            },
            Exp::Task { fd: None, text, .. } => {
                SimCall::Log { handle, lvl: LOG_LVL_DISPLAY, text: text.clone() }
            }
            Exp::Task { fd: Some(fd), text, .. } => {
                SimCall::Write { handle, descriptor: *fd, lvl: LOG_LVL_DISPLAY, text: text.clone() }
            }
            Exp::Other(call) => call.clone(),
        }
    }
}

fn calls(exp: &[Exp], set: bool) -> Vec<SimCall> {
    exp.iter().map(|exp| exp.call(set, "foo")).collect()
}

type Lib = (&'static [OsdiDescriptor], Utf8PathBuf);

thread_local! {
    /// The libraries that were compiled and loaded: a test and its twin use one
    static LIBS: RefCell<HashMap<(String, usize), Lib>> = RefCell::new(HashMap::new());
}

/// The modules of `text`, compiled once in the mode `mode` of [`MODES`] under the name
/// `case`, and where the library is
fn lib(case: &str, text: &str, mode: usize) -> Result<Lib> {
    let at = (case.to_owned(), mode);
    if let Some(lib) = LIBS.with(|libs| libs.borrow().get(&at).cloned()) {
        return Ok(lib);
    }
    let lib = load(&format!("mon_{case}"), text, mode)?;
    LIBS.with(|libs| libs.borrow_mut().insert(at, lib.clone()));
    Ok(lib)
}

/// One evaluation
#[derive(Debug, Clone, Copy)]
struct Step {
    flags: EvalFlags,
    /// The potential of `p`
    v: f64,
    /// The time
    t: f64,
    /// The monitored events of the module are raised, as by a simulator that schedules them
    fire: bool,
}

/// An evaluation of a transient analysis with `v` at `p`, at the time `t`
fn at(v: f64, t: f64) -> Step {
    Step { flags: TRAN, v, t, fire: false }
}

/// What one instance handed the mock simulator
struct Ran {
    /// During the set-up of the model and of the instance
    at_setup: Vec<SimCall>,
    /// In each evaluation
    evals: Vec<Vec<SimCall>>,
}

/// Sets one instance of `desc` up and evaluates it once for each of `steps`; each
/// evaluation is accepted. `name` is the name of the instance that the simulator passes
/// to an evaluation (the string simulation parameter `instance`), if it passes one.
fn run(desc: &'static OsdiDescriptor, steps: &[Step], name: Option<&str>) -> Result<Ran> {
    let model = desc.new_model();
    record_calls();
    // the number of calls at the end of the set-up and of each evaluation
    let mut ends = Vec::new();
    let mut steps_done = || -> Result<()> {
        model.process_params()?;
        let mut instance = model.new_instance();
        let mut sim = instance.mock_simulation(&model, desc.num_terminals, 300.0)?;
        if let Some(name) = name {
            sim.simparams_str.push((CString::new("instance")?, CString::new(name)?));
        }
        ends.push(calls_recorded());
        let events = desc.events().len();
        for (k, step) in steps.iter().enumerate() {
            sim.clear();
            sim.abstime = step.t;
            sim.set_voltage("p", step.v);
            let mut flags = step.flags | EvalFlags::CALC_OP;
            if events != 0 {
                flags |= EvalFlags::SCHEDULES_EVENTS;
            }
            for event in 0..events {
                instance.set_event_trigger(event, i32::from(step.fire));
            }
            let ret = instance.eval(&model, &mut sim, flags);
            if !ret.is_empty() {
                return Err(format!("evaluation {k} returned {ret:?}").into());
            }
            ends.push(calls_recorded());
            instance.accept(&model, step.t, 1.0);
        }
        Ok(())
    };
    let done = steps_done();
    let calls = take_calls();
    done?;
    Ok(Ran {
        at_setup: calls[..ends[0]].to_vec(),
        evals: ends.windows(2).map(|ends| calls[ends[0]..ends[1]].to_vec()).collect(),
    })
}

/// A module, how it is run and what it is expected to hand over
struct Row {
    module: &'static str,
    /// The name of the instance that the simulator passes, see [`run`]
    name: Option<&'static str>,
    steps: Vec<Step>,
    /// At the set-up, and in each evaluation
    setup: Vec<Exp>,
    evals: Vec<Vec<Exp>>,
}

fn row(module: &'static str, steps: Vec<Step>, evals: Vec<Vec<Exp>>) -> Row {
    Row { module, name: None, steps, setup: Vec::new(), evals }
}

/// Compiles `text` in each mode under the name `case` and runs the modules of `rows`, which
/// are given whether the mode is without `-s`: with the entry of the mock simulator if
/// `set`, and with a null pointer otherwise. `symbol` is whether the library has
/// `osdi_monitor`.
fn drive(
    case: &str,
    text: &str,
    symbol: bool,
    rows: &dyn Fn(bool) -> Vec<Row>,
    set: bool,
) -> Result<()> {
    let (mut wrong, mut count) = (Vec::new(), 0);
    for (mode, (flag, compact, _)) in MODES.into_iter().enumerate() {
        let (libs, lib_file) = lib(case, text, mode)?;
        let has = unsafe { provide_monitor(&lib_file, set)? };
        // the twin with a null pointer tells what the library does, not what it has
        if set || !symbol {
            same(&format!("{case}{flag}: the library has osdi_monitor"), &has, &symbol, &mut wrong);
            count += 1;
        }
        for row in rows(compact) {
            let ran = find(libs, row.module).and_then(|desc| run(desc, &row.steps, row.name));
            let ran = match ran {
                Ok(ran) => ran,
                Err(err) => {
                    unsafe { provide_monitor(&lib_file, false)? };
                    return Err(err);
                }
            };
            let what = match row.name {
                Some(name) => format!("{}{flag}, instance {name}", row.module),
                None => format!("{}{flag}", row.module),
            };
            // a library without the symbol makes today's calls whatever the simulator has
            let set = set && symbol;
            same(
                &format!("{what}: the set-up"),
                &ran.at_setup,
                &calls(&row.setup, set),
                &mut wrong,
            );
            let hand: Vec<Vec<SimCall>> = row.evals.iter().map(|exp| calls(exp, set)).collect();
            same(
                &format!("{what}: the number of evaluations"),
                &ran.evals.len(),
                &hand.len(),
                &mut wrong,
            );
            for (k, (found, hand)) in ran.evals.iter().zip(&hand).enumerate() {
                same(&format!("{what}: evaluation {k}"), found, hand, &mut wrong);
            }
            count += 2 + hand.len();
        }
        // every other test finds the pointer null
        unsafe { provide_monitor(&lib_file, false)? };
    }
    report(&wrong, count);
    Ok(())
}

/// `%g` of the potentials and of the times that the tests use
fn g(val: f64) -> String {
    let texts = [(0.0, "0"), (1e-9, "1e-09"), (2e-9, "2e-09"), (4e-9, "4e-09")];
    match texts.iter().find(|(known, _)| *known == val) {
        Some((_, text)) => (*text).to_owned(),
        None => format!("{val}"),
    }
}

const VALUES: &str = r#"    integer k;
    string s;
    real x;
    analog begin
        x = V(p, n);
        k = (V(p, n) > 0.5) ? 7 : -3;
        if (V(p, n) > 0.5)
            s = "high";
        else
            s = "";
        $monitor("r=%g", x);
        $monitor("i=%d", k);
        $monitor("s=%s", s);
        $fmonitor(8, "r=%g", x);
        $fmonitor(8, "i=%d", k);
        $fmonitor(8, "s=%s", s);
        I(p, n) <+ V(p, n);
    end
"#;

fn values_rows(_: bool) -> Vec<Row> {
    let one = |v: f64, k: i32, s: &str| {
        vec![
            mon(0, &format!("r={v}\n"), &[R(v)]),
            mon(1, &format!("i={k}\n"), &[I(k)]),
            mon(2, &format!("s={s}\n"), &[S(s)]),
            fmon(8, 3, &format!("r={v}\n"), &[R(v)]),
            fmon(8, 4, &format!("i={k}\n"), &[I(k)]),
            fmon(8, 5, &format!("s={s}\n"), &[S(s)]),
        ]
    };
    // the third evaluation changes nothing: the same calls with the same keys
    let steps = vec![at(0.25, 0.0), at(0.75, 1e-9), at(0.75, 2e-9)];
    vec![row(
        "mon_values",
        steps,
        vec![one(0.25, -3, ""), one(0.75, 7, "high"), one(0.75, 7, "high")],
    )]
}

/// One real, one integer and one string argument, of `$monitor` and of `$fmonitor`: the
/// text of `$strobe`, the task's number in the order of the statements, and the key: 8
/// bytes of the real, 4 of the integer, the bytes of the string and a NUL, behind the 4
/// bytes of the descriptor for `$fmonitor`. An evaluation in which nothing changed gives
/// the same calls: the library drops nothing.
pub fn values() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }
    drive("values", &module("mon_values", VALUES), true, &values_rows, true)
}

/// With the pointer null: `osdi_log` with `LOG_LVL_DISPLAY` and `osdi_fwrite` with the
/// descriptor, in every evaluation
pub fn values_unset() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }
    drive("values", &module("mon_values", VALUES), true, &values_rows, false)
}

/// The 64 arguments of the long lists: a real, an integer and a string in turn
fn args64() -> String {
    let arg = |j: usize| match j % 3 {
        0 => format!("x + {j}.0"),
        1 => format!("k + {j}"),
        _ => "tag".to_owned(),
    };
    (0..64).map(arg).collect::<Vec<_>>().join(", ")
}

/// The text of the 64 arguments behind `64:`, each after a space, and their key
fn list64(v: f64, k: i32) -> (String, Vec<K<'static>>) {
    let mut text = "64:".to_owned();
    let mut vals = Vec::new();
    for j in 0..64 {
        match j % 3 {
            0 => {
                text += &format!(" {}", v + j as f64);
                vals.push(R(v + j as f64));
            }
            1 => {
                text += &format!(" {}", k + j);
                vals.push(I(k + j));
            }
            _ => {
                text += " abc";
                vals.push(S("abc"));
            }
        }
    }
    (text + "\n", vals)
}

fn lists_text() -> String {
    let args = args64();
    module(
        "mon_lists",
        &format!(
            r#"    parameter string tag = "abc";
    integer k;
    real x;
    analog begin
        x = V(p, n);
        k = (V(p, n) > 0.5) ? 42 : -7;
        $monitor("8: %g %d %s %e %5d|%-6s|%.3f %h", x, k, tag, 2.0 * x, k, tag, x, 255);
        $fmonitor(4, "8: %g %d %s %e %5d|%-6s|%.3f %h", x, k, tag, 2.0 * x, k, tag, x, 255);
        $monitor("m: %m %% %05d|%8.3f|%-4s|%M", k, x, tag);
        $monitor("n:", k, , x, , tag);
        $monitor("u: %d", k, x, tag);
        $monitor("w: %*.*g|%+08.3f", 10, 3, x, x);
        $monitor("b: %b|%c|%r|%h", k + 12, 65, x, k);
        if (V(p, n) > 0.5) begin
            $monitor;
            $monitor();
            $fmonitor(8);
        end
        $monitor("64:", {args});
        $fmonitor(2, "64:", {args});
        I(p, n) <+ V(p, n);
    end
"#
        ),
    )
}

fn lists_rows(_: bool) -> Vec<Row> {
    // the texts at 0.25 V (k is -7) and at 0.75 V (k is 42), with the name that %m prints
    let low = |name: &str| {
        let (v, k) = (0.25, -7);
        let eight = "8: 0.25 -7 abc 5.000000e-01    -7|abc   |0.250 ff\n";
        let eight_key = [R(v), I(k), S("abc"), R(0.5), I(k), S("abc"), R(v), I(255)];
        let (text64, key64) = list64(v, k);
        vec![
            mon(0, eight, &eight_key),
            fmon(4, 1, eight, &eight_key),
            // %m, %% and the widths: the name of the instance is no value of the key
            mon(2, &format!("m: {name} % -0007|   0.250|abc |{name}\n"), &[I(k), R(v), S("abc")]),
            // null arguments add nothing
            mon(3, "n: -7 0.25 abc\n", &[I(k), R(v), S("abc")]),
            // arguments that the format does not use
            mon(4, "u: -7 0.25 abc\n", &[I(k), R(v), S("abc")]),
            // a width and a precision that are arguments
            mon(5, "w:       0.25|+000.250\n", &[I(10), I(3), R(v), R(v)]),
            mon(6, "b: 101|A|250.000000m|fffffff9\n", &[I(5), I(65), R(v), I(k)]),
            mon(10, &text64, &key64),
            fmon(2, 11, &text64, &key64),
        ]
    };
    let high = |name: &str| {
        let (v, k) = (0.75, 42);
        let eight = "8: 0.75 42 abc 1.500000e+00    42|abc   |0.750 ff\n";
        let eight_key = [R(v), I(k), S("abc"), R(1.5), I(k), S("abc"), R(v), I(255)];
        let (text64, key64) = list64(v, k);
        vec![
            mon(0, eight, &eight_key),
            fmon(4, 1, eight, &eight_key),
            mon(2, &format!("m: {name} % 00042|   0.750|abc |{name}\n"), &[I(k), R(v), S("abc")]),
            mon(3, "n: 42 0.75 abc\n", &[I(k), R(v), S("abc")]),
            mon(4, "u: 42 0.75 abc\n", &[I(k), R(v), S("abc")]),
            mon(5, "w:       0.75|+000.750\n", &[I(10), I(3), R(v), R(v)]),
            mon(6, "b: 110110|A|750.000000m|2a\n", &[I(54), I(65), R(v), I(k)]),
            // no argument: a line end, and an empty key (the descriptor alone in a file)
            mon(7, "\n", &[]),
            mon(8, "\n", &[]),
            fmon(8, 9, "\n", &[]),
            mon(10, &text64, &key64),
            fmon(2, 11, &text64, &key64),
        ]
    };
    let steps = vec![at(0.25, 0.0), at(0.75, 1e-9)];
    vec![
        row("mon_lists", steps.clone(), vec![low("mon_lists"), high("mon_lists")]),
        Row { name: Some("x1.m2"), ..row("mon_lists", steps, vec![low("x1.m2"), high("x1.m2")]) },
    ]
}

/// Lists of 8 and of 64 arguments of the three types, `%m`, `%%`, widths, a width and a
/// precision that are arguments, `%b`, `%c`, `%r`, null arguments, arguments without a
/// format, and tasks without an argument. Every value of the list is in the key in the
/// order of the list; a literal format string, a null argument and `%m` add nothing.
pub fn lists() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }
    drive("lists", &lists_text(), true, &lists_rows, true)
}

pub fn lists_unset() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }
    drive("lists", &lists_text(), true, &lists_rows, false)
}

const TIME: &str = r#"    real x;
    analog begin
        x = V(p, n);
        $monitor("alone %g", $abstime);
        $monitor("first %g %g", $abstime, x);
        $monitor("last %g %g", x, $abstime);
        $monitor("mid %g %g %d", x, $abstime, 3);
        $monitor("expr %g", $abstime * 2);
        $monitor("sum %g", x + $abstime);
        $monitor("twice %g %g %g", $abstime, x, $abstime);
        $monitor("paren %g", ($abstime));
        $monitor("none", $abstime);
        $monitor("r %r", $abstime);
        $fmonitor(8, "f %g %g", $abstime, x);
        $fmonitor(8, "falone %g", $abstime);
        I(p, n) <+ V(p, n);
    end
"#;

fn time_rows(_: bool) -> Vec<Row> {
    // the potential, the time and the text of the time with `%r`
    let one = |v: f64, t: f64, r: &str| {
        let time = g(t);
        vec![
            // the time alone: the text has it, the key is empty
            mon(0, &format!("alone {time}\n"), &[]),
            mon(1, &format!("first {time} {v}\n"), &[R(v)]),
            mon(2, &format!("last {v} {time}\n"), &[R(v)]),
            mon(3, &format!("mid {v} {time} 3\n"), &[R(v), I(3)]),
            // an expression with the time in it is an expression that changes
            mon(4, &format!("expr {}\n", g(t * 2.0)), &[R(t * 2.0)]),
            mon(5, &format!("sum {v}\n"), &[R(v + t)]),
            mon(6, &format!("twice {time} {v} {time}\n"), &[R(v)]),
            // parentheses do not make another expression of it
            mon(7, &format!("paren {time}\n"), &[]),
            mon(8, &format!("none {time}\n"), &[]),
            mon(9, &format!("r {r}\n"), &[]),
            fmon(8, 10, &format!("f {time} {v}\n"), &[R(v)]),
            fmon(8, 11, &format!("falone {time}\n"), &[]),
        ]
    };
    let steps = vec![at(0.25, 0.0), at(0.25, 1e-9), at(0.75, 2e-9)];
    let evals = vec![
        one(0.25, 0.0, "0.000000 "),
        one(0.25, 1e-9, "1.000000n"),
        one(0.75, 2e-9, "2.000000n"),
    ];
    vec![row("mon_time", steps, evals)]
}

/// `$abstime` as an argument is in the text and not in the key: alone, first, last and in
/// the middle of the list, twice, in parentheses, without a format and with `%r`. An
/// expression that contains it (`$abstime * 2`, `x + $abstime`) is a value of the key.
pub fn time() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }
    drive("time", &module("mon_time", TIME), true, &time_rows, true)
}

pub fn time_unset() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }
    drive("time", &module("mon_time", TIME), true, &time_rows, false)
}

const BITS: &str = r#"    integer k;
    string s;
    analog begin
        k = (V(p) > 0.5) ? 2147483647 : -2147483647 - 1;
        if (V(p) > 0.5)
            s = "100%";
        else
            s = "";
        $monitor("x=%g", V(p));
        $monitor("k=%d", k);
        $monitor("s=%s|", s);
        $fmonitor(k, "to k");
        I(p, n) <+ V(p, n);
    end
"#;

/// The bits of the potential of `p`, its text with `%g`, and the bits of the real in the
/// key
const BIT_CASES: [(u64, &str, u64); 13] = [
    (0x3ff0_0000_0000_0000, "1", 0x3ff0_0000_0000_0000),
    // one bit more: the text is the same, the key is not
    (0x3ff0_0000_0000_0001, "1", 0x3ff0_0000_0000_0001),
    // +0 and -0 are one value
    (0x0000_0000_0000_0000, "0", 0),
    (0x8000_0000_0000_0000, "-0", 0),
    // every NaN is one NaN: quiet and signalling, either sign, any payload
    (0x7ff8_0000_0000_0000, "nan", ONE_NAN),
    (0xfff8_0000_0000_0001, "-nan", ONE_NAN),
    (0x7ff0_0000_0000_0001, "nan", ONE_NAN),
    (0xffff_ffff_ffff_ffff, "-nan", ONE_NAN),
    (0x7ff0_0000_0000_0000, "inf", 0x7ff0_0000_0000_0000),
    (0xfff0_0000_0000_0000, "-inf", 0xfff0_0000_0000_0000),
    // the smallest and the largest real
    (0x0000_0000_0000_0001, "4.94066e-324", 1),
    (0x7fef_ffff_ffff_ffff, "1.79769e+308", 0x7fef_ffff_ffff_ffff),
    (0x3fe8_0000_0000_0000, "0.75", 0x3fe8_0000_0000_0000),
];

fn bits_rows(_: bool) -> Vec<Row> {
    let mut steps = Vec::new();
    let mut evals = Vec::new();
    for (bits, text, in_key) in BIT_CASES {
        let v = f64::from_bits(bits);
        steps.push(at(v, 0.0));
        // the largest and the smallest integer, a string with a % and the empty string
        let (k, s) = if v > 0.5 { (i32::MAX, "100%") } else { (i32::MIN, "") };
        evals.push(vec![
            mon(0, &format!("x={text}\n"), &[R(f64::from_bits(in_key))]),
            mon(1, &format!("k={k}\n"), &[I(k)]),
            mon(2, &format!("s={s}|\n"), &[S(s)]),
            // the descriptor, bit 31 too, is the argument and the first 4 bytes of the key
            fmon(k as u32, 3, "to k\n", &[]),
        ]);
    }
    // the keys of the first evaluation, byte for byte
    if cfg!(target_endian = "little") {
        let bytes = |site: u32, text: &str, key: &[u8]| Exp::Task {
            fd: None,
            site,
            text: text.to_owned(),
            key: key.to_vec(),
        };
        evals[0] = vec![
            bytes(0, "x=1\n", &[0, 0, 0, 0, 0, 0, 0xf0, 0x3f]),
            bytes(1, "k=2147483647\n", &[0xff, 0xff, 0xff, 0x7f]),
            bytes(2, "s=100%|\n", b"100%\0"),
            Exp::Task {
                fd: Some(0x7fff_ffff),
                site: 3,
                text: "to k\n".to_owned(),
                key: vec![0xff, 0xff, 0xff, 0x7f],
            },
        ];
    }
    vec![row("mon_bits", steps, evals)]
}

/// The key byte for byte: a real that differs in its last bit has another key though its
/// text is the same; +0 and -0 have one key; four different NaNs have one key; infinity,
/// the smallest and the largest real; the largest and the smallest integer; an empty
/// string and one with a `%`; and the descriptor of `$fmonitor`, which is 0x80000000 and
/// 0x7fffffff here.
pub fn bits() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }
    drive("bits", &module("mon_bits", BITS), true, &bits_rows, true)
}

pub fn bits_unset() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }
    drive("bits", &module("mon_bits", BITS), true, &bits_rows, false)
}

fn sites_text() -> String {
    let function = r#"    analog function real logged;
        input x;
        real x;
        begin
            $monitor("fn x=%g", x);
            $fmonitor(8, "fn x=%g", x);
            logged = 2.0 * x;
        end
    endfunction
"#;
    module(
        "mon_same",
        r#"    analog begin
        $monitor("M v=%g", V(p, n));
        $monitor("M v=%g", V(p, n));
        $strobe("S v=%g", V(p, n));
        $monitor("M v=%g", V(p, n));
        $fmonitor(8, "M v=%g", V(p, n));
        $fmonitor(8, "M v=%g", V(p, n));
        I(p, n) <+ V(p, n);
    end
"#,
    ) + &module(
        "mon_function",
        &format!(
            "{function}    real y;\n    analog begin\n        y = logged(V(p, n)) + logged(2.0 * \
             V(p, n));\n        I(p, n) <+ y;\n    end\n"
        ),
    ) + &module(
        "mon_genvar",
        r#"    genvar j;
    analog begin
        for (j = 0; j < 3; j = j + 1)
            $monitor("g j=%d v=%g", j, V(p, n));
        I(p, n) <+ V(p, n);
    end
"#,
    ) + &module(
        "mon_loop",
        r#"    integer i;
    analog begin
        for (i = 0; i < 3; i = i + 1)
            $monitor("l i=%d v=%g", i, V(p, n));
        i = 0;
        while (i < 2) begin
            $fmonitor(8, "w i=%d", i);
            i = i + 1;
        end
        I(p, n) <+ V(p, n);
    end
"#,
    ) + &module(
        "mon_cond",
        r#"    analog begin
        if (V(p, n) > 0.5)
            $monitor("high v=%g", V(p, n));
        else
            $fmonitor(2, "low v=%g", V(p, n));
        I(p, n) <+ V(p, n);
    end
"#,
    ) + &module(
        "mon_named",
        r#"    analog begin
        begin : blk
            integer t;
            t = 5;
            $monitor("blk %d v=%g %m", t, V(p, n));
        end
        I(p, n) <+ V(p, n);
    end
"#,
    ) + &module(
        "mon_leaf",
        r#"    parameter integer id = 1;
    analog begin
        $monitor("leaf %d v=%g", id, V(p, n));
        $fmonitor(8, "leaf %d", id);
        I(p, n) <+ V(p, n);
    end
"#,
    ) + &module("mon_mid", "    mon_leaf #(.id(21)) x1(p, n);\n    mon_leaf #(.id(22)) x2(p, n);\n")
        + &module("mon_top", "    mon_mid y1(p, n);\n")
}

fn sites_rows(_: bool) -> Vec<Row> {
    let same_text = |v: f64| {
        let text = format!("M v={v}\n");
        vec![
            // two tasks with the same text are two tasks
            mon(0, &text, &[R(v)]),
            mon(1, &text, &[R(v)]),
            log(LOG_LVL_DISPLAY, &format!("S v={v}\n")),
            mon(2, &text, &[R(v)]),
            fmon(8, 3, &text, &[R(v)]),
            fmon(8, 4, &text, &[R(v)]),
        ]
    };
    // each call of the function has its own tasks
    let function = |v: f64| {
        let (first, second) = (format!("fn x={v}\n"), format!("fn x={}\n", 2.0 * v));
        vec![
            mon(0, &first, &[R(v)]),
            fmon(8, 1, &first, &[R(v)]),
            mon(2, &second, &[R(2.0 * v)]),
            fmon(8, 3, &second, &[R(2.0 * v)]),
        ]
    };
    // each turn of a loop over a genvar is a task
    let genvar = |v: f64| {
        (0..3).map(|j| mon(j as u32, &format!("g j={j} v={v}\n"), &[I(j), R(v)])).collect()
    };
    // a loop that runs when the module runs is one task, called once for each turn
    let looped = |v: f64| {
        let mut exp: Vec<Exp> =
            (0..3).map(|i| mon(0, &format!("l i={i} v={v}\n"), &[I(i), R(v)])).collect();
        exp.extend((0..2).map(|i| fmon(8, 1, &format!("w i={i}\n"), &[I(i)])));
        exp
    };
    let named = |v: f64| vec![mon(0, &format!("blk 5 v={v} mon_named.blk\n"), &[I(5), R(v)])];
    let leaf = |id: i32, first: u32, v: f64| {
        vec![
            mon(first, &format!("leaf {id} v={v}\n"), &[I(id), R(v)]),
            fmon(8, first + 1, &format!("leaf {id}\n"), &[I(id)]),
        ]
    };
    // each instance of a module below the top has its own tasks
    let mid = |v: f64| [leaf(21, 0, v), leaf(22, 2, v)].concat();
    let steps = vec![at(0.25, 0.0), at(0.75, 1e-9)];
    let both = |of: &dyn Fn(f64) -> Vec<Exp>| vec![of(0.25), of(0.75)];
    vec![
        row("mon_same", steps.clone(), both(&same_text)),
        row("mon_function", steps.clone(), both(&function)),
        row("mon_genvar", steps.clone(), both(&genvar)),
        row("mon_loop", steps.clone(), both(&looped)),
        // a task that an evaluation does not reach is not called in it
        row(
            "mon_cond",
            steps.clone(),
            vec![
                vec![fmon(2, 1, "low v=0.25\n", &[R(0.25)])],
                vec![mon(0, "high v=0.75\n", &[R(0.75)])],
            ],
        ),
        row("mon_named", steps.clone(), both(&named)),
        row("mon_leaf", steps.clone(), both(&|v| leaf(1, 0, v))),
        row("mon_mid", steps.clone(), both(&mid)),
        row("mon_top", steps, both(&mid)),
    ]
}

/// The number of a task: two tasks with the same text, a task in a function that is
/// called twice, in a loop over a genvar, in a loop that runs when the module runs (one
/// task, a call for each turn, in their order), under a condition, in a named block, and
/// in a module that is instantiated twice, one and two levels below the top. The numbers
/// are those of the statements in their order, from 0 and without a gap.
pub fn sites() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }
    drive("sites", &sites_text(), true, &sites_rows, true)
}

pub fn sites_unset() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }
    drive("sites", &sites_text(), true, &sites_rows, false)
}

/// A second compilation of the same text gives the same numbers and the same keys
pub fn sites_again() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }
    drive("sites_again", &sites_text(), true, &sites_rows, true)
}

fn events_text() -> String {
    module(
        "mon_event",
        r#"    analog begin
        @(initial_step) $monitor("init v=%g", V(p, n));
        $monitor("body v=%g", V(p, n));
        @(final_step) $fmonitor(8, "final v=%g", V(p, n));
        I(p, n) <+ V(p, n);
    end
"#,
    ) + &module(
        "mon_cross",
        r#"    analog begin
        @(cross(V(p, n) - 0.5, +1)) $monitor("cross v=%g", V(p, n));
        $monitor("body v=%g", V(p, n));
        I(p, n) <+ V(p, n);
    end
"#,
    )
}

fn events_rows(compact: bool) -> Vec<Row> {
    let init = |v: f64| mon(0, &format!("init v={v}\n"), &[R(v)]);
    let body = |v: f64| mon(1, &format!("body v={v}\n"), &[R(v)]);
    let last = |v: f64| fmon(8, 2, &format!("final v={v}\n"), &[R(v)]);
    let steps = vec![
        Step { flags: TRAN | EvalFlags::INITIAL_STEP, ..at(1.0, 0.0) },
        at(2.0, 1e-9),
        Step { flags: TRAN | EvalFlags::FINAL_STEP, ..at(3.0, 2e-9) },
    ];
    // without -s the statement of a global event runs in every evaluation, with -s at
    // its event
    let evals = if compact {
        [1.0, 2.0, 3.0].iter().map(|&v| vec![init(v), body(v), last(v)]).collect()
    } else {
        vec![vec![init(1.0), body(1.0)], vec![body(2.0)], vec![body(3.0), last(3.0)]]
    };
    // a monitored event: its statement runs in the evaluation in which the simulator
    // raised it
    let steps_cross = vec![at(0.25, 0.0), Step { fire: true, ..at(0.75, 1e-9) }, at(0.75, 2e-9)];
    let evals_cross = vec![
        vec![body(0.25)],
        vec![mon(0, "cross v=0.75\n", &[R(0.75)]), body(0.75)],
        vec![body(0.75)],
    ];
    vec![row("mon_event", steps, evals), row("mon_cross", steps_cross, evals_cross)]
}

/// A task in the statement of `initial_step`, of `final_step` and of a monitored event: it
/// is called in the evaluations in which the statement runs
pub fn events() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }
    drive("events", &events_text(), true, &events_rows, true)
}

pub fn events_unset() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }
    drive("events", &events_text(), true, &events_rows, false)
}

const CONSTANTS: &str = r#"    parameter real g = 2.0;
    parameter string tag = "abc";
    analog begin
        $monitor("const g=%g %s", g, tag);
        $monitor("text");
        $monitor;
        $monitor("temp %g", $temperature);
        if (0)
            $monitor("never v=%g", V(p, n));
        I(p, n) <+ g * V(p, n);
    end
"#;

fn constants_rows(_: bool) -> Vec<Row> {
    let setup = vec![
        log(LOG_LVL_DISPLAY, "const g=2 abc\n"),
        log(LOG_LVL_DISPLAY, "text\n"),
        log(LOG_LVL_DISPLAY, "\n"),
        log(LOG_LVL_DISPLAY, "temp 300\n"),
    ];
    let steps = vec![at(0.25, 0.0), at(0.75, 1e-9)];
    vec![Row { setup, ..row("mon_const", steps, vec![Vec::new(), Vec::new()]) }]
}

/// A `$monitor` whose arguments the set-up knows runs in the set-up of the instance and
/// gives its text through `osdi_log` there, once, as `$strobe` does: no call in an
/// evaluation, none of `osdi_monitor`, and a library whose only monitors are such has no
/// `osdi_monitor`. The same with a simulator that would set the entry.
pub fn constants() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }
    drive("const", &module("mon_const", CONSTANTS), false, &constants_rows, true)?;
    drive("const", &module("mon_const", CONSTANTS), false, &constants_rows, false)
}

const MIXED: &str = r#"    parameter real g = 2.0;
    analog begin
        $monitor("const g=%g", g);
        $monitor("v=%g", V(p, n));
        if (V(p, n) > 0.5)
            $monitor("reached g=%g", g);
        I(p, n) <+ g * V(p, n);
    end
"#;

fn mixed_rows(_: bool) -> Vec<Row> {
    let steps = vec![at(0.25, 0.0), at(0.75, 1e-9)];
    let evals = vec![
        vec![mon(1, "v=0.25\n", &[R(0.25)])],
        // constant arguments under a condition that an evaluation decides: in the
        // evaluations that reach it, with a key that never changes
        vec![mon(1, "v=0.75\n", &[R(0.75)]), mon(2, "reached g=2\n", &[R(2.0)])],
    ];
    vec![Row { setup: vec![log(LOG_LVL_DISPLAY, "const g=2\n")], ..row("mon_mixed", steps, evals) }]
}

/// A monitor of the set-up beside monitors of the evaluation: the first stays where it
/// is, through `osdi_log`; it is a task of the module and has its number, which no call
/// shows
pub fn mixed() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }
    drive("mixed", &module("mon_mixed", MIXED), true, &mixed_rows, true)
}

pub fn mixed_unset() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }
    drive("mixed", &module("mon_mixed", MIXED), true, &mixed_rows, false)
}

const BESIDE: &str = r#"    analog begin
        $strobe("strobe v=%g", V(p, n));
        $monitor("monitor v=%g", V(p, n));
        $display("display v=%g", V(p, n));
        $write("write v=%g", V(p, n));
        $debug("debug v=%g", V(p, n));
        $info("info v=%g", V(p, n));
        $warning("warning v=%g", V(p, n));
        $error("error v=%g", V(p, n));
        $fstrobe(8, "fstrobe v=%g", V(p, n));
        $fmonitor(8, "fmonitor v=%g", V(p, n));
        $fdisplay(8, "fdisplay v=%g", V(p, n));
        $fwrite(8, "fwrite v=%g", V(p, n));
        $fdebug(8, "fdebug v=%g", V(p, n));
        I(p, n) <+ V(p, n);
    end
"#;

fn beside_rows(_: bool) -> Vec<Row> {
    let one = |v: f64| {
        vec![
            log(LOG_LVL_DISPLAY, &format!("strobe v={v}\n")),
            mon(0, &format!("monitor v={v}\n"), &[R(v)]),
            log(LOG_LVL_DISPLAY, &format!("display v={v}\n")),
            log(LOG_LVL_DISPLAY, &format!("write v={v}")),
            log(LOG_LVL_DEBUG, &format!("debug v={v}\n")),
            log(LOG_LVL_INFO, &format!("info v={v}\n")),
            log(LOG_LVL_WARN, &format!("warning v={v}\n")),
            log(LOG_LVL_ERR, &format!("error v={v}\n")),
            write(8, LOG_LVL_DISPLAY, &format!("fstrobe v={v}\n")),
            fmon(8, 1, &format!("fmonitor v={v}\n"), &[R(v)]),
            write(8, LOG_LVL_DISPLAY, &format!("fdisplay v={v}\n")),
            write(8, LOG_LVL_DISPLAY, &format!("fwrite v={v}")),
            write(8, LOG_LVL_DEBUG, &format!("fdebug v={v}\n")),
        ]
    };
    vec![row("mon_beside", vec![at(0.25, 0.0), at(0.75, 1e-9)], vec![one(0.25), one(0.75)])]
}

/// The other display tasks and file tasks beside the monitors: their calls are what they
/// were, in the order of the statements
pub fn beside() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }
    drive("beside", &module("mon_beside", BESIDE), true, &beside_rows, true)
}

pub fn beside_unset() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }
    drive("beside", &module("mon_beside", BESIDE), true, &beside_rows, false)
}

/// The module of `file_tasks::kinds`, and the tasks of `percent_m::kinds` that run in an
/// evaluation without an end
fn twins_text() -> String {
    module(
        "mon_kinds",
        "    integer k;\n    analog begin\n        k = 7;\n        $fwrite(8, \"w %d\", k);\n        \
         $fdebug(8, \"g %d\", k);\n        $fstrobe(8, \"s %d\", k);\n        $fmonitor(8, \"m \
         %d\", k);\n        $fdisplay(8, \"d %d\", k);\n        $fdisplay(8);\n        \
         $fwrite(8);\n        $fdebug(8);\n        $fstrobe(8);\n        $fmonitor(8);\n        \
         I(p, n) <+ V(p, n);\n    end\n",
    ) + &module(
        "mon_pm_kinds",
        "    analog begin\n        $display(\"display %m v=%g\", V(p, n));\n        \
         $write(\"write %m v=%g\", V(p, n));\n        $strobe(\"strobe %m v=%g\", V(p, n));\n        \
         $monitor(\"monitor %m v=%g\", V(p, n));\n        $debug(\"debug %m v=%g\", V(p, n));\n        \
         I(p, n) <+ V(p, n);\n    end\n",
    )
}

fn twins_rows(_: bool) -> Vec<Row> {
    let one = vec![
        write(8, LOG_LVL_DISPLAY, "w 7"),
        write(8, LOG_LVL_DEBUG, "g 7\n"),
        write(8, LOG_LVL_DISPLAY, "s 7\n"),
        // the arguments are known when the module is compiled: a file task still runs in
        // every evaluation
        fmon(8, 0, "m 7\n", &[I(7)]),
        write(8, LOG_LVL_DISPLAY, "d 7\n"),
        write(8, LOG_LVL_DISPLAY, "\n"),
        write(8, LOG_LVL_DISPLAY, ""),
        write(8, LOG_LVL_DEBUG, "\n"),
        write(8, LOG_LVL_DISPLAY, "\n"),
        fmon(8, 1, "\n", &[]),
    ];
    let kinds = row(
        "mon_kinds",
        vec![at(0.25, 0.0), at(0.75, 1e-9), at(0.5, 2e-9)],
        vec![one.clone(), one.clone(), one],
    );
    let pm = |name: &str| {
        vec![vec![
            log(LOG_LVL_DISPLAY, &format!("display {name} v=0.25\n")),
            log(LOG_LVL_DISPLAY, &format!("write {name} v=0.25")),
            log(LOG_LVL_DISPLAY, &format!("strobe {name} v=0.25\n")),
            mon(0, &format!("monitor {name} v=0.25\n"), &[R(0.25)]),
            log(LOG_LVL_DEBUG, &format!("debug {name} v=0.25\n")),
        ]]
    };
    vec![
        kinds,
        Row { name: Some("x1"), ..row("mon_pm_kinds", vec![at(0.25, 0.0)], pm("x1")) },
        row("mon_pm_kinds", vec![at(0.25, 0.0)], pm("mon_pm_kinds")),
    ]
}

/// The twins of the tests that fix what `$fmonitor` and `$monitor` did before
/// (`file_tasks::kinds`, `percent_m::kinds`), with the entry set
pub fn twins() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }
    drive("twins", &twins_text(), true, &twins_rows, true)
}

pub fn twins_unset() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }
    drive("twins", &twins_text(), true, &twins_rows, false)
}

const SIZES: [usize; 3] = [1, 8, 64];

fn counts_text() -> String {
    let mut text = String::new();
    for n in SIZES {
        let stmts: String = (0..n)
            .map(|k| {
                let task = if k % 2 == 0 { "$monitor(" } else { "$fmonitor(8, " };
                format!("        {task}\"line %d of %d v=%g\", {k}, {n}, V(p, n));\n")
            })
            .collect();
        text += &module(
            &format!("mon_count{n}"),
            &format!("    analog begin\n{stmts}        I(p, n) <+ V(p, n);\n    end\n"),
        );
    }
    text
}

fn counts_rows(_: bool) -> Vec<Row> {
    let names = ["mon_count1", "mon_count8", "mon_count64"];
    let one = |n: usize, v: f64| -> Vec<Exp> {
        (0..n)
            .map(|k| {
                let text = format!("line {k} of {n} v={v}\n");
                let vals = [I(k as i32), I(n as i32), R(v)];
                if k % 2 == 0 {
                    mon(k as u32, &text, &vals)
                } else {
                    fmon(8, k as u32, &text, &vals)
                }
            })
            .collect()
    };
    let steps = vec![at(0.25, 0.0), at(0.75, 1e-9)];
    SIZES
        .iter()
        .zip(names)
        .map(|(&n, name)| row(name, steps.clone(), vec![one(n, 0.25), one(n, 0.75)]))
        .collect()
}

/// A task once, 8 times and 64 times in one module, `$monitor` and `$fmonitor` in turn:
/// each has its number, in the order of the statements
pub fn counts() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }
    drive("counts", &counts_text(), true, &counts_rows, true)
}

pub fn counts_unset() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }
    drive("counts", &counts_text(), true, &counts_rows, false)
}

const HANDLES: &str = r#"    analog begin
        $monitor("v=%g", V(p, n));
        $fmonitor(8, "v=%g", V(p, n));
        I(p, n) <+ V(p, n);
    end
"#;

/// Two instances of one module, evaluated in turn, each with its own handle
fn handles_of(set: bool) -> Result<()> {
    let text = module("mon_handles", HANDLES);
    let (mut wrong, mut count) = (Vec::new(), 0);
    for (mode, (flag, ..)) in MODES.into_iter().enumerate() {
        let (libs, lib_file) = lib("handles", &text, mode)?;
        let desc = find(libs, "mon_handles")?;
        let model = desc.new_model();
        model.process_params()?;
        let mut first = model.new_instance();
        let mut second = model.new_instance();
        let mut sim1 = first.mock_simulation(&model, desc.num_terminals, 300.0)?;
        let mut sim2 = second.mock_simulation(&model, desc.num_terminals, 300.0)?;
        sim1.handle = c"x1";
        sim2.handle = c"x2.sub";
        sim1.set_voltage("p", 1.0);
        sim2.set_voltage("p", 2.0);
        let has = unsafe { provide_monitor(&lib_file, set)? };
        record_calls();
        first.eval(&model, &mut sim1, TRAN);
        second.eval(&model, &mut sim2, TRAN);
        first.eval(&model, &mut sim1, TRAN);
        let found = take_calls();
        unsafe { provide_monitor(&lib_file, false)? };
        let of = |handle: &str, v: f64| {
            let text = format!("v={v}\n");
            [mon(0, &text, &[R(v)]).call(set, handle), fmon(8, 1, &text, &[R(v)]).call(set, handle)]
        };
        let hand = [of("x1", 1.0), of("x2.sub", 2.0), of("x1", 1.0)].concat();
        if set {
            same(&format!("mon_handles{flag}: the symbol"), &has, &true, &mut wrong);
            count += 1;
        }
        same(&format!("mon_handles{flag}: the calls"), &found, &hand, &mut wrong);
        count += 1;
    }
    report(&wrong, count);
    Ok(())
}

/// The handle of a call of `osdi_monitor` is the handle of the evaluation in which the
/// task runs. The site is the task's number in the module: the two instances have the
/// same numbers, and the simulator tells them apart.
pub fn handles() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }
    handles_of(true)
}

pub fn handles_unset() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }
    handles_of(false)
}

const ENTRIES: &str = r#"    analog begin
        $fmonitor(8, "m v=%g", V(p, n));
        $fstrobe(8, "s v=%g", V(p, n));
        $monitor("d v=%g", V(p, n));
        I(p, n) <+ V(p, n);
    end
"#;

/// The module of [`entries`] with `osdi_monitor` set or not (`set`), and `osdi_fwrite`
/// set and then null
fn entries_of(set: bool) -> Result<()> {
    let text = module("mon_entries", ENTRIES);
    let (mut wrong, mut count) = (Vec::new(), 0);
    for (mode, (flag, ..)) in MODES.into_iter().enumerate() {
        let (libs, lib_file) = lib("entries", &text, mode)?;
        let desc = find(libs, "mon_entries")?;
        for with_write in [true, false] {
            let given = FileEntries { write: with_write, ..FileEntries::ALL };
            let has_files = unsafe { provide_file_entries(&lib_file, given)? };
            let has = unsafe { provide_monitor(&lib_file, set)? };
            let ran = run(desc, &[at(0.25, 0.0)], None);
            // every other test finds the three file entries and no monitor entry
            unsafe { provide_file_entries(&lib_file, FileEntries::ALL)? };
            unsafe { provide_monitor(&lib_file, false)? };
            let ran = ran?;
            let mut hand = Vec::new();
            // with the entry `$fmonitor` asks for nothing else; without it, it is
            // `$fstrobe`, which does nothing without `osdi_fwrite`
            if set || with_write {
                hand.push(fmon(8, 0, "m v=0.25\n", &[R(0.25)]));
            }
            if with_write {
                hand.push(write(8, LOG_LVL_DISPLAY, "s v=0.25\n"));
            }
            hand.push(mon(1, "d v=0.25\n", &[R(0.25)]));
            let what = format!("mon_entries{flag}, osdi_fwrite {with_write}");
            same(&format!("{what}: the file entries"), &has_files, &FileEntries::ALL, &mut wrong);
            if set {
                same(&format!("{what}: the symbol"), &has, &true, &mut wrong);
                count += 1;
            }
            same(&format!("{what}: the set-up"), &ran.at_setup, &Vec::new(), &mut wrong);
            same(&format!("{what}: the calls"), &ran.evals, &vec![calls(&hand, set)], &mut wrong);
            count += 3;
        }
    }
    report(&wrong, count);
    Ok(())
}

/// A simulator that sets `osdi_monitor` and not `osdi_fwrite`: `$fmonitor` calls
/// `osdi_monitor`, `$fstrobe` does nothing
pub fn entries() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }
    entries_of(true)
}

/// A simulator that sets neither: `$fmonitor` does what `$fstrobe` does, nothing
pub fn entries_unset() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }
    entries_of(false)
}

/// A library has `osdi_monitor` exactly if a `$monitor` or `$fmonitor` of one of its
/// modules can run in an evaluation, and the three entries of the file tasks as before
pub fn symbols() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    let block = |stmt: &str| {
        format!("    parameter real g = 1.0;\n    analog begin\n        {stmt}\n        I(p, n) <+ g * V(p, n);\n    end\n")
    };
    let one = |name: &str, stmt: &str| module(name, &block(stmt));
    let cases = [
        // the library, whether it has osdi_monitor, and whether it has the file entries
        ("sym_strobe", one("mon_sym_strobe", "$strobe(\"v=%g\", V(p, n));"), false, false),
        ("sym_monitor", one("mon_sym_monitor", "$monitor(\"v=%g\", V(p, n));"), true, false),
        ("sym_fmonitor", one("mon_sym_fmonitor", "$fmonitor(8, \"x\");"), true, true),
        ("sym_fstrobe", one("mon_sym_fstrobe", "$fstrobe(8, \"x\");"), false, true),
        // a monitor that the set-up runs, and one that no evaluation can reach
        ("sym_setup", one("mon_sym_setup", "$monitor(\"g=%g\", g);"), false, false),
        ("sym_never", one("mon_sym_never", "if (0) $monitor(\"v=%g\", V(p, n));"), false, false),
        // two modules, of which the second one has the task
        (
            "sym_second",
            one("mon_sym_first", "$strobe(\"v=%g\", V(p, n));")
                + &one("mon_sym_second", "if (V(p, n) > 0.5) $monitor(\"g=%g\", g);"),
            true,
            false,
        ),
    ];
    let (mut wrong, mut count) = (Vec::new(), 0);
    for (mode, (flag, ..)) in MODES.into_iter().enumerate() {
        for (case, text, monitor, files) in &cases {
            let (_, lib_file) = lib(case, text, mode)?;
            let has = unsafe { provide_monitor(&lib_file, false)? };
            let has_files = unsafe { provide_file_entries(&lib_file, FileEntries::ALL)? };
            let files = if *files { FileEntries::ALL } else { FileEntries::NONE };
            same(&format!("{case}{flag}: the library has osdi_monitor"), &has, monitor, &mut wrong);
            same(&format!("{case}{flag}: the file entries"), &has_files, &files, &mut wrong);
            count += 2;
        }
    }
    report(&wrong, count);
    Ok(())
}

const SWEEP: &str = r#"    analog begin
        $monitor("v=%g", V(p, n));
        $monitor("t=%g v=%g", $abstime, V(p, n));
        $strobe("s v=%g", V(p, n));
        $fmonitor(8, "t=%g v=%g", $abstime, V(p, n));
        if (V(p, n) > 0.5)
            $monitor("high t=%g", $abstime);
        I(p, n) <+ V(p, n);
    end
"#;

/// The lines that a simulator shows of the calls of `osdi_monitor` in `evals`, each an
/// accepted step, for each site: a text is shown if no key is stored for (site, how many
/// calls of the site came before in the evaluation) or the stored key differs, and the key
/// is stored (the simulator's half of the contract in the header)
fn shown(evals: &[Vec<SimCall>]) -> HashMap<u32, usize> {
    let mut stored: HashMap<(u32, usize), Vec<u8>> = HashMap::new();
    let mut lines: HashMap<u32, usize> = HashMap::new();
    for eval in evals {
        let mut before: HashMap<u32, usize> = HashMap::new();
        for call in eval {
            let SimCall::Monitor { site, key, .. } = call else { continue };
            let nth = before.entry(*site).or_insert(0);
            if stored.get(&(*site, *nth)) != Some(key) {
                stored.insert((*site, *nth), key.clone());
                *lines.entry(*site).or_insert(0) += 1;
            }
            *nth += 1;
        }
    }
    lines
}

/// The potential of step `k` of `n`: one that changes at every step, at one step, never
fn wave(shape: &str, k: usize, n: usize) -> f64 {
    match shape {
        "ramp" => (k + 1) as f64 / n as f64,
        "edge" if 2 * k >= n => 0.75,
        _ => 0.25,
    }
}

fn sweep_of(set: bool) -> Result<()> {
    let text = module("mon_sweep", SWEEP);
    let (mut wrong, mut count) = (Vec::new(), 0);
    for (mode, (flag, ..)) in MODES.into_iter().enumerate() {
        let (libs, lib_file) = lib("sweep", &text, mode)?;
        let desc = find(libs, "mon_sweep")?;
        for n in [10usize, 100, 1000] {
            for shape in ["ramp", "edge", "never"] {
                let steps: Vec<Step> =
                    (0..n).map(|k| at(wave(shape, k, n), k as f64 * 1e-9)).collect();
                let has = unsafe { provide_monitor(&lib_file, set)? };
                let ran = run(desc, &steps, None);
                unsafe { provide_monitor(&lib_file, false)? };
                let ran = ran?;
                let what = format!("mon_sweep{flag}, {n} steps, {shape}");
                if set {
                    same(&format!("{what}: the symbol"), &has, &true, &mut wrong);
                    count += 1;
                }
                // the evaluations above 0.5 V reach the last task
                let high = steps.iter().filter(|step| step.v > 0.5).count();
                let all: Vec<&SimCall> = ran.evals.iter().flatten().collect();
                let logged = all.iter().filter(|call| matches!(call, SimCall::Log { .. })).count();
                let written =
                    all.iter().filter(|call| matches!(call, SimCall::Write { .. })).count();
                let handed =
                    all.iter().filter(|call| matches!(call, SimCall::Monitor { .. })).count();
                // the library hands over every execution, with the entry and without
                let hand = if set { (n, 0, 3 * n + high) } else { (3 * n + high, n, 0) };
                same(
                    &format!("{what}: the calls of osdi_log, osdi_fwrite and osdi_monitor"),
                    &(logged, written, handed),
                    &hand,
                    &mut wrong,
                );
                count += 1;
                if !set {
                    continue;
                }
                // what the simulator shows of them: a line of each monitor where the
                // potential changed, and one of the last task, whose key is empty, at the
                // first step that reaches it; the time in the list changes nothing
                let changes = match shape {
                    "ramp" => n,
                    "edge" => 2,
                    _ => 1,
                };
                let mut lines: Vec<(u32, usize)> = shown(&ran.evals).into_iter().collect();
                lines.sort_unstable();
                let mut hand = vec![(0, changes), (1, changes), (2, changes)];
                if high != 0 {
                    hand.push((3, 1));
                }
                same(
                    &format!("{what}: the lines that a simulator shows"),
                    &lines,
                    &hand,
                    &mut wrong,
                );
                count += 1;
            }
        }
    }
    report(&wrong, count);
    Ok(())
}

/// 10, 100 and 1000 accepted steps with a potential that changes at every step, at one
/// step and never: the library calls in every evaluation, and a simulator that compares
/// the keys as the header says shows a line of each monitor for each change of the
/// potential, whatever the time is, where `$strobe` has a line for each step
pub fn sweep() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }
    sweep_of(true)
}

/// With the pointer null every evaluation gives every text, as before
pub fn sweep_unset() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }
    sweep_of(false)
}
