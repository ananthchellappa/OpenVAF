//! `if (ok) ...; else $fatal(...);`: the check of a parameter as a model has it, behind a
//! statement that branches, in a `case` item, in a loop, in an analog function, on a
//! potential and under one.
//!
//! "If the expression evaluates to True (that is, has a non-zero value), the analog
//! statements specified as part of the true conditional shall be executed." (Verilog-AMS
//! 2023, 5.8.1), and "$fatal shall generate a run-time fatal assertion error" (9.7.3):
//! where the check holds, the module is the module without the task, and where it does
//! not, the simulation ends with the text of the task.
//!
//! With the task in the first arm (`if (!ok) $fatal(...); else ...`) that was so. With
//! the task in the `else` it was not where the block that ends with the branch of the
//! check holds nothing else that a function still works out: the block behind a statement
//! that branches (`if`, `?:`, `min()`, `abs()`, another check), once the set-up has taken
//! what it knows. A branch that nothing needs becomes a jump, and this one became the
//! jump to its else destination, the block of the task:
//!
//! * the evaluation ended there on every path, and the code generation read the results
//!   of a block that nothing led to: the compiler stopped, "attempted to read undefined
//!   value" ([`parameter_check`], [`two_tasks`], [`in_a_function`]);
//! * in a `case` item or the block of an `if` the whole item led to that end and nowhere
//!   else, and the branch around the item was taken for one around a block that is never
//!   reached. A compiler built with its checks stopped ("index out of bounds", "found use
//!   in detachted inst"); one built without them stopped at the second of these or made a
//!   library that gave the current of the module without the item ([`in_an_item`],
//!   [`nested`]);
//! * the set-up of the instance took the same jump where the potential decides the check
//!   or the statement around it, and ended in front of what stands behind the check: the
//!   compiler stopped at a value that the set-up no longer had ("called
//!   `Option::unwrap()` on a `None` value"), or the library gave no current, or a check
//!   of a parameter behind it never ran ([`on_a_potential`], [`under_a_potential`]).
//!
//! A branch between two tasks, one that the set-up runs and one that the evaluation runs,
//! is needed by both functions. It was written over as the jump to the task that the
//! function runs with its condition still in the list of the uses: a compiler built with
//! its checks stopped ("index out of bounds"), the other one was right (`mixed_arms` of
//! [`task_taken`]).
//!
//! A source of this file with the mark `CHECK{ok}{statement}{task}` is compiled twice,
//! as `if (ok) statement else task` and as `if (!(ok)) task else statement`, and both
//! have to do the same. The checks in a loop ([`in_a_loop`]) and with a text of the
//! operating point ([`task_taken`]) worked in both forms, the one in the statement of an
//! event with `-s`.

use std::panic::{catch_unwind, AssertUnwindSafe};

use camino::Utf8PathBuf;
use mini_harness::Result;
use openvaf::CompilationTermination;

use crate::compile_opts;
use crate::load::{
    load_osdi_lib, osdi_str, record_log, take_log, EvalFlags, EvalRetFlags, OsdiDescriptor,
    LOG_LVL_FATAL,
};

/// The module `name` between `a` and `b` with the declarations and the analog block of
/// `body`
fn source(name: &str, body: &str) -> String {
    format!(
        "`include \"disciplines.vams\"\nmodule {name}(a, b);\n    inout a, b;\n    electrical a, b;\n{}endmodule\n",
        body.trim_start_matches('\n')
    )
}

/// The next `{part}` of a `CHECK` mark, and what follows it
fn part(rest: &str) -> (&str, &str) {
    let end = rest.find('}').expect("a part of CHECK ends");
    assert!(rest.starts_with('{'), "a part of CHECK starts");
    (&rest[1..end], &rest[end + 1..])
}

/// `body` with each `CHECK{ok}{statement}{task}` written as `if (ok) statement else task`
/// (`task_in_else`) or as `if (!(ok)) task else statement`
fn with_checks(body: &str, task_in_else: bool) -> String {
    let mut text = String::new();
    let mut rest = body;
    while let Some(at) = rest.find("CHECK{") {
        text.push_str(&rest[..at]);
        let (ok, behind) = part(&rest[at + "CHECK".len()..]);
        let (statement, behind) = part(behind);
        let (task, behind) = part(behind);
        if task_in_else {
            text.push_str(&format!("if ({ok}) {statement} else {task}"));
        } else {
            text.push_str(&format!("if (!({ok})) {task} else {statement}"));
        }
        rest = behind;
    }
    text.push_str(rest);
    text
}

/// The modules of `text`, compiled as the file `name` of this test, or why not: also
/// where the compiler stops. Each name is used once: a library that is loaded stays as
/// it is.
fn library(
    name: &str,
    text: &str,
    compact: bool,
) -> std::result::Result<&'static [OsdiDescriptor], String> {
    let root_file = Utf8PathBuf::try_from(std::env::temp_dir())
        .map_err(|err| err.to_string())?
        .join(format!("openvaf_fatal_else_{name}_{compact}.va"));
    std::fs::write(&root_file, text).map_err(|err| err.to_string())?;
    let opts = compile_opts(&root_file, compact);
    match catch_unwind(AssertUnwindSafe(|| openvaf::compile(&opts))) {
        Ok(Ok(CompilationTermination::Compiled { lib_file })) => {
            unsafe { load_osdi_lib(&lib_file) }.map_err(|err| format!("not loaded: {err}"))
        }
        Ok(Ok(CompilationTermination::FatalDiagnostic)) => Err("not compiled".to_owned()),
        Ok(Err(err)) => Err(format!("not compiled: {err}")),
        Err(panic) => {
            let why = panic
                .downcast_ref::<String>()
                .map(String::as_str)
                .or_else(|| panic.downcast_ref::<&str>().copied())
                .unwrap_or("without a text");
            Err(format!("the compiler stopped: {why}"))
        }
    }
}

/// A parameter of the model of the instance and its value
#[derive(Clone, Copy, Debug)]
enum Par {
    Real(&'static str, f64),
    Int(&'static str, i32),
}

use Par::{Int, Real};

/// What a call said: the level and the text of each message
type Said = Vec<(u32, String)>;

fn said() -> Said {
    take_log().into_iter().map(|msg| (msg.lvl, msg.msg)).collect()
}

fn fatal(text: &str) -> Said {
    vec![(LOG_LVL_FATAL, text.to_owned())]
}

/// What an instance did
#[derive(Clone, Debug, PartialEq)]
enum Ran {
    /// The set-up of the model ended with this error, having said this
    ModelSetup(String, Said),
    /// The same for the set-up of the instance, behind that of the model
    InstanceSetup(String, Said),
    /// Both set-ups went through and said this (the first list). Then one evaluation:
    /// whether it ended with the fatal error, what it said, and the current from `a` to
    /// `b` that it left
    Evaluated(Said, bool, Said, f64),
}

impl Ran {
    /// The same calls with the same texts, and the same current but for its last digits
    fn is(&self, expected: &Ran) -> bool {
        match (self, expected) {
            (
                Ran::Evaluated(setup, ended, eval, i),
                Ran::Evaluated(setup_e, ended_e, eval_e, i_e),
            ) => {
                (setup, ended, eval) == (setup_e, ended_e, eval_e)
                    && (i - i_e).abs() <= 1e-12 * i_e.abs()
            }
            _ => self == expected,
        }
    }
}

const SETUP_ERROR: &str = "Verilog-A $fatal was called";

/// The set-up of the instance ended with the fatal error and said the one text
fn stops_at_setup(text: &str) -> Ran {
    Ran::InstanceSetup(SETUP_ERROR.to_owned(), fatal(text))
}

/// The set-up said nothing, and the evaluation ended with the fatal error and said the
/// one text
fn stops_in_evaluation(text: &str) -> Ran {
    Ran::Evaluated(Vec::new(), true, fatal(text), 0.0)
}

/// Nothing ended and nothing was said: the current of the module
fn runs(current: f64) -> Ran {
    Ran::Evaluated(Vec::new(), false, Vec::new(), current)
}

const DC: EvalFlags = EvalFlags::ANALYSIS_DC;

/// An instance with the parameters `params`, `v` volts from `a` to `b` and the flags
/// `flags` of its one evaluation, and what it has to do
struct Case {
    params: Vec<Par>,
    v: f64,
    flags: EvalFlags,
    expected: Ran,
}

fn at(params: &[Par], v: f64, expected: Ran) -> Case {
    Case { params: params.to_vec(), v, flags: DC, expected }
}

/// An instance of `desc` as `case` says: set up and, if that went through, evaluated once
fn run(desc: &'static OsdiDescriptor, case: &Case) -> Ran {
    let model = desc.new_model();
    for par in &case.params {
        match *par {
            Par::Real(name, val) => model.set_real_param(desc.param_id(name), val),
            Par::Int(name, val) => model.set_int_param(desc.param_id(name), val),
        }
    }
    record_log();
    let res = model.process_params();
    let model_said = said();
    if let Err(err) = res {
        return Ran::ModelSetup(err.to_string(), model_said);
    }
    let mut instance = model.new_instance();
    record_log();
    let res = instance.mock_simulation(&model, desc.num_terminals, 300.0);
    let mut setup_said = model_said;
    setup_said.extend(said());
    let mut sim = match res {
        Ok(sim) => sim,
        Err(err) => return Ran::InstanceSetup(err.to_string(), setup_said),
    };
    sim.set_voltage("a", case.v);
    sim.set_voltage("b", 0.0);
    record_log();
    let ret = instance.eval(&model, &mut sim, case.flags);
    let eval_said = said();
    let ended = ret.contains(EvalRetFlags::EVAL_RET_FLAG_FATAL);
    let current = if ended {
        // nothing is loaded of an evaluation that ended
        0.0
    } else {
        instance.load_dae(&model, &mut sim);
        sim.read_residual("a").0
    };
    Ran::Evaluated(setup_said, ended, eval_said, current)
}

/// The module `name` of `body` compiles with `-s` (`compact` is false) or without, and
/// an instance of it does what each of `cases` says; what differs goes to `wrong`
fn check_in(wrong: &mut Vec<String>, name: &str, body: &str, compact: bool, cases: &[Case]) {
    let libs = match library(name, &source(name, body), compact) {
        Ok(libs) => libs,
        Err(why) => {
            wrong.push(format!("{name} compact={compact}: {why}"));
            return;
        }
    };
    let desc = libs
        .iter()
        .find(|desc| unsafe { osdi_str(desc.name) } == name)
        .unwrap_or_else(|| panic!("module {name} was compiled"));
    for case in cases {
        let ran = run(desc, case);
        if !ran.is(&case.expected) {
            wrong.push(format!(
                "{name} compact={compact} {:?} v={} {:?}:\n    {ran:?}\n    expected {:?}",
                case.params, case.v, case.flags, case.expected
            ));
        }
    }
}

/// [`check_in`] with `-s` and without
fn check(wrong: &mut Vec<String>, name: &str, body: &str, cases: &[Case]) {
    for compact in [true, false] {
        check_in(wrong, name, body, compact, cases)
    }
}

/// [`check`] for a source with `CHECK` marks: as the module `name` with the task in the
/// `else`, and as the module `name_t` with the task in the first arm
fn check_both(wrong: &mut Vec<String>, name: &str, body: &str, cases: &[Case]) {
    check(wrong, name, &with_checks(body, true), cases);
    check(wrong, &format!("{name}_t"), &with_checks(body, false), cases);
}

fn report(wrong: Vec<String>) {
    assert!(wrong.is_empty(), "{} are not as expected:\n{}", wrong.len(), wrong.join("\n"));
}

const R_TEXT: &str = "r must be positive\n";

/// The check of a model: an `if` with two arms in front of it. The compiler stopped
/// ("attempted to read undefined value").
const Q2: &str = r#"
    parameter real r = 1k;
    parameter integer pol = 1;
    real sgn, g;
    analog begin
        if (pol == 1)
            sgn = 1.0;
        else
            sgn = -1.0;
        if (r > 0.0)
            g = 1.0 / r;
        else
            $fatal(0, "r must be positive");
        I(a, b) <+ sgn * g * V(a, b);
    end
"#;

/// The same with a selection in front
const Q5: &str = r#"
    parameter real r = 1k;
    parameter integer pol = 1;
    real sgn, g;
    analog begin
        sgn = (pol == 1) ? 1.0 : -1.0;
        if (r > 0.0)
            g = 1.0 / r;
        else
            $fatal(0, "r must be positive");
        I(a, b) <+ sgn * g * V(a, b);
    end
"#;

/// The same with `abs()` in front
const Q9: &str = r#"
    parameter real r = 1k;
    parameter integer pol = 1;
    real sgn, g;
    analog begin
        sgn = abs(1.0 * pol);
        if (r > 0.0)
            g = 1.0 / r;
        else
            $fatal(0, "r must be positive");
        I(a, b) <+ sgn * g * V(a, b);
    end
"#;

/// The current of `q2` and `q5`: that of the resistor `r`, with the sign of `pol`
fn resistor_with_sign() -> Vec<Case> {
    vec![
        at(&[], 1.0, runs(1e-3)),
        at(&[], -3.0, runs(-3e-3)),
        at(&[Int("pol", 0)], 1.0, runs(-1e-3)),
        at(&[Int("pol", -7)], 0.5, runs(-0.5e-3)),
        at(&[Real("r", 2.0)], 0.5, runs(0.25)),
        at(&[Real("r", 1e6)], 250.0, runs(2.5e-4)),
        at(&[Real("r", 1e-3), Int("pol", 2)], 1e-6, runs(-1e-3)),
        at(&[Real("r", -1.0)], 1.0, stops_at_setup(R_TEXT)),
        at(&[Real("r", 0.0), Int("pol", 0)], 1.0, stops_at_setup(R_TEXT)),
    ]
}

/// `if (r > 0.0) g = 1.0 / r; else $fatal(0, "r must be positive");` behind an `if`, a
/// selection or `abs()` compiles, gives the current of the resistor, and ends the set-up
/// with the text where `r` is not positive. Before, the compiler stopped at each.
pub fn parameter_check() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    let mut wrong = Vec::new();
    check(&mut wrong, "q2", Q2, &resistor_with_sign());
    check(&mut wrong, "q5", Q5, &resistor_with_sign());
    let cases = [
        at(&[], 1.0, runs(1e-3)),
        at(&[Int("pol", -3)], 1.0, runs(3e-3)),
        at(&[Int("pol", 0)], 1.0, runs(0.0)),
        at(&[Real("r", 4.0), Int("pol", 2)], 0.5, runs(0.25)),
        at(&[Real("r", -1.0)], 1.0, stops_at_setup(R_TEXT)),
    ];
    check(&mut wrong, "q9", Q9, &cases);
    report(wrong);
    Ok(())
}

/// Two checks, the second with the task in the `else`
const F1A: &str = r#"
    parameter real p = 1.0;
    real g;
    analog begin
        g = 1m;
        if (p > 1000.0)
            $fatal(0, "p is too large");
        if (p > 0.0) begin
        end else begin
            $fatal(0, "p must be positive");
        end
        I(a, b) <+ g * V(a, b);
    end
"#;

/// Two checks in a row, each with a statement in its first arm
const TWICE: &str = r#"
    parameter real r = 1k;
    parameter real c = 1.0;
    real g, h;
    analog begin
        CHECK{r > 0.0}{g = 1.0 / r;}{$fatal(0, "r must be positive");}
        CHECK{c >= 0.0}{h = 1.0 + c;}{$fatal(0, "c must not be negative");}
        I(a, b) <+ g * h * V(a, b);
    end
"#;

/// A check behind another check: the first one is the statement that branches. Each
/// task ends the set-up with its own text, and the first one that runs is the only one.
pub fn two_tasks() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    let mut wrong = Vec::new();
    let cases = [
        at(&[], 1.0, runs(1e-3)),
        at(&[Real("p", 1000.0)], 2.0, runs(2e-3)),
        at(&[Real("p", 1e-9)], -0.5, runs(-0.5e-3)),
        at(&[Real("p", 1000.5)], 1.0, stops_at_setup("p is too large\n")),
        at(&[Real("p", 1e9)], 1.0, stops_at_setup("p is too large\n")),
        at(&[Real("p", 0.0)], 1.0, stops_at_setup("p must be positive\n")),
        at(&[Real("p", -2.5)], 1.0, stops_at_setup("p must be positive\n")),
    ];
    check(&mut wrong, "f1a", F1A, &cases);
    let cases = [
        at(&[], 1.0, runs(2e-3)),
        at(&[Real("c", 0.0)], 3.0, runs(3e-3)),
        at(&[Real("r", 2.0), Real("c", 3.0)], 0.25, runs(0.5)),
        at(&[Real("r", 1e6), Real("c", 1e3)], 1.0, runs(1.001e-3)),
        at(&[Real("r", -1.0)], 1.0, stops_at_setup(R_TEXT)),
        at(&[Real("c", -0.5)], 1.0, stops_at_setup("c must not be negative\n")),
        at(&[Real("r", 0.0), Real("c", -1.0)], 1.0, stops_at_setup(R_TEXT)),
    ];
    check_both(&mut wrong, "twice", TWICE, &cases);
    report(wrong);
    Ok(())
}

/// The check in a `case` item, behind `min()`. A compiler without its checks made a
/// library that gave no current for `kind = 0`.
const F2A: &str = r#"
    parameter integer kind = 0;
    parameter real r = 1.0;
    real g, t;
    analog begin
        g = 0.0;
        case (kind)
            0: begin
                t = min(r, 2.0);
                if (r > 0.0)
                    g = t * V(a, b);
                else
                    $fatal(0, "r must be positive");
            end
        endcase
        I(a, b) <+ 1m * g;
    end
"#;

/// The same in the block of an `if`
const F2C: &str = r#"
    parameter integer kind = 0;
    parameter real r = 1.0;
    real g, t;
    analog begin
        g = 0.0;
        if (kind == 0) begin
            t = min(r, 2.0);
            if (r > 0.0)
                g = t * V(a, b);
            else
                $fatal(0, "r must be positive");
        end
        I(a, b) <+ 1m * g;
    end
"#;

/// The same with a default item: its current was that of every `kind`
const F2E: &str = r#"
    parameter integer kind = 0;
    parameter real r = 1.0;
    real g, t;
    analog begin
        g = 0.0;
        case (kind)
            0: begin
                t = min(r, 2.0);
                if (r > 0.0)
                    g = t * V(a, b);
                else
                    $fatal(0, "r must be positive");
            end
            default: g = 2.0 * V(a, b);
        endcase
        I(a, b) <+ 1m * g;
    end
"#;

/// The same with a selection in front of the check
const F2I: &str = r#"
    parameter integer kind = 0;
    parameter real r = 1.0;
    real g, t;
    analog begin
        g = 0.0;
        case (kind)
            0: begin
                t = (r > 2.0) ? 2.0 : r;
                if (r > 0.0)
                    g = t * V(a, b);
                else
                    $fatal(0, "r must be positive");
            end
        endcase
        I(a, b) <+ 1m * g;
    end
"#;

/// The check in a `case` item and in the block of an `if`, behind `min()` or a
/// selection: for `kind = 0` the current is that of the item, 1 mA at 1 V, and the task
/// runs where `r` is not positive; for another `kind` the item does not run, and its
/// task does not either. Before, a compiler with its checks stopped ("index out of
/// bounds"), and one without them gave the current of the module without the item.
pub fn in_an_item() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    let mut wrong = Vec::new();
    let item = |other: f64| {
        vec![
            at(&[], 1.0, runs(1e-3)),
            at(&[Real("r", 5.0)], 1.0, runs(2e-3)),
            at(&[Real("r", 0.5)], -4.0, runs(-2e-3)),
            at(&[Real("r", 1e-6)], 250.0, runs(2.5e-7)),
            at(&[Int("kind", 1)], 1.0, runs(other)),
            at(&[Int("kind", -1), Real("r", -1.0)], 1.0, runs(other)),
            at(&[Real("r", -1.0)], 1.0, stops_at_setup(R_TEXT)),
            at(&[Real("r", 0.0)], 1.0, stops_at_setup(R_TEXT)),
        ]
    };
    check(&mut wrong, "f2a", F2A, &item(0.0));
    check(&mut wrong, "f2c", F2C, &item(0.0));
    check(&mut wrong, "f2i", F2I, &item(0.0));
    let mut cases = item(2e-3);
    cases.push(at(&[Int("kind", 3), Real("r", -1.0)], 0.5, runs(1e-3)));
    cases.push(at(&[Int("kind", -2)], -1.0, runs(-2e-3)));
    check(&mut wrong, "f2e", F2E, &cases);
    report(wrong);
    Ok(())
}

/// The check two levels down, behind a selection
const NESTED: &str = r#"
    parameter real r = 1k;
    parameter integer kind = 0;
    parameter integer lvl = 1;
    real g, s;
    analog begin
        g = 0.0;
        if (lvl > 0) begin
            if (kind == 0 || kind == 2) begin
                s = (kind == 2) ? 2.0 : 1.0;
                CHECK{r > 0.0}{g = s * V(a, b) / r;}{$fatal(0, "r must be positive");}
            end
        end
        I(a, b) <+ g;
    end
"#;

/// The task as the last arm of a chain, behind `max()`
const CHAIN: &str = r#"
    parameter real r = 1k;
    parameter integer kind = 0;
    real g, t;
    analog begin
        if (kind == 0)
            g = V(a, b) / r;
        else begin
            t = max(r, 10.0);
            CHECK{kind == 1}{g = V(a, b) / t;}{$fatal(0, "kind %d is not known", kind);}
        end
        I(a, b) <+ g;
    end
"#;

/// The task as the default item, behind a selection
const DEFAULT_ITEM: &str = r#"
    parameter real r = 1k;
    parameter integer kind = 0;
    real g, t;
    analog begin
        t = (r > 100.0) ? r : 100.0;
        case (kind)
            0: g = V(a, b) / t;
            1, 2: g = 2.0 * V(a, b) / t;
            default: $fatal(0, "kind %d is not known", kind);
        endcase
        I(a, b) <+ g;
    end
"#;

/// The check inside of nested conditional statements: the current of the arm that the
/// parameters select, the task where they select it, and no task where its arm does not
/// run.
pub fn nested() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    let mut wrong = Vec::new();
    let cases = [
        at(&[], 1.0, runs(1e-3)),
        at(&[Int("kind", 2)], 1.0, runs(2e-3)),
        at(&[Int("kind", 2), Real("r", 4.0)], 0.5, runs(0.25)),
        at(&[Int("kind", 1)], 1.0, runs(0.0)),
        at(&[Int("lvl", 0)], 1.0, runs(0.0)),
        at(&[Real("r", -1.0)], 1.0, stops_at_setup(R_TEXT)),
        at(&[Real("r", 0.0), Int("kind", 2)], 1.0, stops_at_setup(R_TEXT)),
        at(&[Real("r", -1.0), Int("kind", 1)], 1.0, runs(0.0)),
        at(&[Real("r", -1.0), Int("kind", 2), Int("lvl", 0)], 1.0, runs(0.0)),
    ];
    check_both(&mut wrong, "nested", NESTED, &cases);
    let cases = [
        at(&[], 1.0, runs(1e-3)),
        at(&[Int("kind", 1)], 1.0, runs(1e-3)),
        at(&[Int("kind", 1), Real("r", 2.0)], 5.0, runs(0.5)),
        at(&[Int("kind", 1), Real("r", -3.0)], 1.0, runs(0.1)),
        at(&[Int("kind", 2)], 1.0, stops_at_setup("kind 2 is not known\n")),
        at(&[Int("kind", -1)], 1.0, stops_at_setup("kind -1 is not known\n")),
    ];
    check_both(&mut wrong, "chain", CHAIN, &cases);
    let cases = [
        at(&[], 1.0, runs(1e-3)),
        at(&[Int("kind", 1)], 1.0, runs(2e-3)),
        at(&[Int("kind", 2), Real("r", 1.0)], 5.0, runs(0.1)),
        at(&[Int("kind", 3)], 1.0, stops_at_setup("kind 3 is not known\n")),
        at(&[Int("kind", -1), Real("r", 1.0)], 1.0, stops_at_setup("kind -1 is not known\n")),
    ];
    check(&mut wrong, "default_item", DEFAULT_ITEM, &cases);
    report(wrong);
    Ok(())
}

/// The check in the body of a loop that adds a current
const IN_LOOP: &str = r#"
    parameter real r = 1k;
    parameter integer n = 3;
    real g, s;
    integer i;
    analog begin
        g = 0.0;
        for (i = 0; i < n; i = i + 1) begin
            s = (i == 0) ? 1.0 : 0.5;
            CHECK{r > 0.0}{g = g + s * V(a, b) / r;}{$fatal(0, "r must be positive");}
        end
        I(a, b) <+ g;
    end
"#;

/// The check in the body of a loop that the set-up runs
const IN_LOOP_SETUP: &str = r#"
    parameter real r = 1k;
    parameter integer n = 3;
    real g, s;
    integer i;
    analog begin
        g = 0.0;
        for (i = 0; i < n; i = i + 1) begin
            s = (i == 0) ? 1.0 : 0.5;
            CHECK{r > 0.0}{g = g + s / r;}{$fatal(0, "r must be positive");}
        end
        I(a, b) <+ g * V(a, b);
    end
"#;

/// The check in the body of a loop: the sum of the passes, the task in the first pass
/// that comes to it, and no task where the body does not run. A loop that works with a
/// potential belongs to the evaluation, with its task.
pub fn in_a_loop() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    let mut wrong = Vec::new();
    let sum = |stops: Ran| {
        vec![
            at(&[], 1.0, runs(2e-3)),
            at(&[Int("n", 1)], 2.0, runs(2e-3)),
            at(&[Int("n", 0)], 1.0, runs(0.0)),
            at(&[Int("n", 5), Real("r", 2.0)], 0.5, runs(0.75)),
            at(&[Int("n", 100), Real("r", 1e6)], 1.0, runs(5.05e-5)),
            at(&[Int("n", 0), Real("r", -1.0)], 1.0, runs(0.0)),
            at(&[Real("r", -1.0)], 1.0, stops.clone()),
            at(&[Int("n", 100), Real("r", 0.0)], 0.5, stops),
        ]
    };
    check_both(&mut wrong, "in_loop", IN_LOOP, &sum(stops_in_evaluation(R_TEXT)));
    check_both(&mut wrong, "in_loop_setup", IN_LOOP_SETUP, &sum(stops_at_setup(R_TEXT)));
    report(wrong);
    Ok(())
}

/// The check in an analog function that is called twice, behind a selection
const IN_FUNCTION: &str = r#"
    parameter real r = 1k;
    parameter integer pol = 1;
    analog function real cond;
        input x, rr;
        real x, rr, s;
        begin
            s = (pol == 1) ? 1.0 : -1.0;
            CHECK{rr > 0.0}{cond = s * x / rr;}{$fatal(0, "r must be positive");}
        end
    endfunction
    analog begin
        I(a, b) <+ cond(V(a, b), r) + cond(V(a, b), 4.0 * r);
    end
"#;

/// The check in an analog function: the value of the function at each call, and the
/// task once, at the set-up.
pub fn in_a_function() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    let mut wrong = Vec::new();
    let cases = [
        at(&[], 1.0, runs(1.25e-3)),
        at(&[Int("pol", 0)], 1.0, runs(-1.25e-3)),
        at(&[Real("r", 4.0)], -2.0, runs(-0.625)),
        at(&[Real("r", 1e6), Int("pol", 3)], 250.0, runs(-3.125e-4)),
        at(&[Real("r", -1.0)], 1.0, stops_at_setup(R_TEXT)),
        at(&[Real("r", 0.0), Int("pol", 0)], 1.0, stops_at_setup(R_TEXT)),
    ];
    check_both(&mut wrong, "in_function", IN_FUNCTION, &cases);
    report(wrong);
    Ok(())
}

/// The check of `q2` with a text of the operating point: the evaluation says it
const TEXT_VALUE: &str = r#"
    parameter real r = 1k;
    parameter integer pol = 1;
    real sgn, g;
    analog begin
        if (pol == 1)
            sgn = 1.0;
        else
            sgn = -1.0;
        CHECK{r > 0.0}{g = 1.0 / r;}{$fatal(0, "r=%g at v=%g", r, V(a, b));}
        I(a, b) <+ sgn * g * V(a, b);
    end
"#;

/// The check in the statement of `@(initial_step)`, where models have it
const AT_EVENT: &str = r#"
    parameter real r = 1k;
    parameter integer pol = 1;
    real sgn, g;
    analog begin
        @(initial_step) begin
            sgn = (pol == 1) ? 1.0 : -1.0;
            CHECK{r > 0.0}{g = 1.0 / r;}{$fatal(0, "r must be positive");}
        end
        I(a, b) <+ sgn * g * V(a, b);
    end
"#;

/// One arm with a text that the set-up knows, the other with a text of the operating
/// point, under a parameter
const MIXED_ARMS: &str = r#"
    parameter real r = 1k;
    parameter integer q = 0;
    parameter integer p = 1;
    analog begin
        I(a, b) <+ V(a, b) / r;
        if (q) begin
            if (p)
                $fatal(0, "plain");
            else
                $fatal(0, "v=%g", V(a, b));
        end
    end
"#;

/// The task that runs says its text and ends the simulation as it did: at the set-up
/// where the set-up knows the text, in the first evaluation where the text has a value
/// of the operating point or the task stands in the statement of an event.
pub fn task_taken() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    let mut wrong = Vec::new();
    let cases = [
        at(&[], 1.0, runs(1e-3)),
        at(&[Int("pol", 0)], 0.5, runs(-0.5e-3)),
        at(&[Real("r", -2.0)], 0.5, stops_in_evaluation("r=-2 at v=0.5\n")),
        at(&[Real("r", 0.0), Int("pol", 0)], -3.0, stops_in_evaluation("r=0 at v=-3\n")),
    ];
    check_both(&mut wrong, "text_value", TEXT_VALUE, &cases);

    // without -s the statement of the event is one of every evaluation
    let cases = [
        at(&[], 1.0, runs(1e-3)),
        at(&[Int("pol", 0), Real("r", 4.0)], 0.5, runs(-0.125)),
        at(&[Real("r", -1.0)], 1.0, stops_at_setup(R_TEXT)),
    ];
    // with -s it runs at its event, and the variables are zero before it
    let at_event = |params: &[Par], v: f64, step: bool, expected: Ran| {
        let flags = if step { DC | EvalFlags::INITIAL_STEP } else { DC };
        Case { params: params.to_vec(), v, flags, expected }
    };
    let cases_s = [
        at_event(&[], 1.0, true, runs(1e-3)),
        at_event(&[Int("pol", 0), Real("r", 4.0)], 0.5, true, runs(-0.125)),
        at_event(&[], 1.0, false, runs(0.0)),
        at_event(&[Real("r", -1.0)], 1.0, true, stops_in_evaluation(R_TEXT)),
        at_event(&[Real("r", -1.0)], 1.0, false, runs(0.0)),
    ];
    for (name, task_in_else) in [("at_event", true), ("at_event_t", false)] {
        let body = with_checks(AT_EVENT, task_in_else);
        check_in(&mut wrong, name, &body, true, &cases);
        check_in(&mut wrong, name, &body, false, &cases_s);
    }

    let cases = [
        at(&[], 1.0, runs(1e-3)),
        at(&[Int("p", 0)], 2.0, runs(2e-3)),
        at(&[Int("q", 1)], 1.0, stops_at_setup("plain\n")),
        at(&[Int("q", 1), Int("p", 0)], 0.5, stops_in_evaluation("v=0.5\n")),
        at(&[Int("q", -4), Int("p", 0), Real("r", 2.0)], -250.0, stops_in_evaluation("v=-250\n")),
    ];
    check(&mut wrong, "mixed_arms", MIXED_ARMS, &cases);
    report(wrong);
    Ok(())
}

/// A check of the potential, with a value behind it that the set-up works out
const ON_POTENTIAL: &str = r#"
    parameter real r = 1k;
    parameter real vmax = 10.0;
    parameter integer pol = 1;
    real g, h;
    analog begin
        CHECK{V(a, b) < vmax}{g = 1.0 / r;}{$fatal(0, "v is too large");}
        h = (pol == 1) ? 1.0 : -1.0;
        I(a, b) <+ h * g * V(a, b);
    end
"#;

/// A check of the potential, with a check of a parameter behind it
const BEHIND_POTENTIAL: &str = r#"
    parameter real r = 1k;
    parameter real vmax = 10.0;
    real g;
    analog begin
        CHECK{V(a, b) < vmax}{g = 2.0;}{$fatal(0, "v is too large");}
        if (r <= 0.0)
            $fatal(0, "r must be positive");
        I(a, b) <+ g * V(a, b) / r;
    end
"#;

/// The check where the potential decides it: the evaluation runs the task, and what
/// stands behind the check is worked out as without it. Before, the set-up of the
/// instance ended in front of what stands behind the check.
pub fn on_a_potential() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    let mut wrong = Vec::new();
    let too_large = stops_in_evaluation("v is too large\n");
    let cases = [
        at(&[], 1.0, runs(1e-3)),
        at(&[Int("pol", 0)], 2.0, runs(-2e-3)),
        at(&[Real("vmax", 0.5)], 0.25, runs(0.25e-3)),
        at(&[Real("r", 2.0), Real("vmax", 1e3)], 250.0, runs(125.0)),
        at(&[], 10.0, too_large.clone()),
        at(&[Real("vmax", -1.0), Int("pol", 0)], 0.0, too_large.clone()),
    ];
    check_both(&mut wrong, "on_potential", ON_POTENTIAL, &cases);
    let cases = [
        at(&[], 1.0, runs(2e-3)),
        at(&[Real("r", 4.0)], 0.5, runs(0.25)),
        at(&[], 20.0, too_large),
        at(&[Real("r", -1.0)], 1.0, stops_at_setup(R_TEXT)),
        at(&[Real("r", -2.0), Real("vmax", 0.5)], 1.0, stops_at_setup(R_TEXT)),
    ];
    check_both(&mut wrong, "behind_potential", BEHIND_POTENTIAL, &cases);
    report(wrong);
    Ok(())
}

/// The check of a parameter in the `else` of an `if` on the potential, with a value
/// behind it that the set-up works out
const UNDER_POTENTIAL: &str = r#"
    parameter real r = 1k;
    parameter real p = 1.0;
    parameter integer k = 0;
    real w, g, h;
    analog begin
        g = 1.0 / r;
        if (V(a, b) > 1.0) begin
            w = 2.0;
        end else begin
            CHECK{p < 1000.0}{w = 1.0;}{$fatal(0, "p is too large");}
        end
        h = (k == 2) ? 3.0 : p;
        I(a, b) <+ w * h * g * V(a, b);
    end
"#;

/// A module of a study of random modules, as its reducer left it: the compiler stopped
/// ("called `Option::unwrap()` on a `None` value").
const S126: &str = r#"
    parameter real p = 1.0;
    parameter integer k = 0;
    (* desc = "second output variable" *) real ov1;
    real w1, w2, w3, w4, w5;
    real acc, xv;
    integer i0, i1, i2;
    analog function real f2;
        input a;
        output b;
        real a, b;
        real t;
        begin
            t = a + 1.0;
            b = t;
            if (a > 1.0) b = t * 0.5;
            f2 = a - t * 0.25;
        end
    endfunction
    analog begin
        xv = 0.7421875 * V(a, b);
        acc = 0.0;
        w3 = f2(((xv > 1.0) ? p : w2), w4);
        if (xv > 1.0) begin
        end else begin
            if (p < 1000.0) begin
            end else begin
                $fatal(1, "never");
            end
        end
        w4 = ((k == 2) ? w5 : p);
        ov1 = ((k == 1) ? w1 : 0.5);
        I(a, b) <+ 1m * (acc + w3 + w4);
    end
"#;

/// The check of a parameter under a potential: the task runs in the evaluation that
/// comes to it, and the set-up works out what stands behind the `if`.
pub fn under_a_potential() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    let mut wrong = Vec::new();
    let cases = [
        at(&[], 0.5, runs(0.5e-3)),
        at(&[], 2.0, runs(4e-3)),
        at(&[Real("p", 0.25)], 1.0, runs(0.25e-3)),
        at(&[Int("k", 2)], 4.0, runs(24e-3)),
        at(&[Real("p", 2000.0)], 2.0, runs(8.0)),
        at(&[Real("p", 2000.0), Int("k", 2)], 3.0, runs(18e-3)),
        at(&[Real("p", 2000.0)], 0.5, stops_in_evaluation("p is too large\n")),
        at(&[Real("p", 1000.0), Int("k", 2)], -1.0, stops_in_evaluation("p is too large\n")),
    ];
    check_both(&mut wrong, "under_potential", UNDER_POTENTIAL, &cases);
    // 0.7421875 * v is above 1.0 at 2 V: the function gets p and gives 0.75 * p - 0.25
    let cases = [
        at(&[], 1.0, runs(0.75e-3)),
        at(&[Real("p", 0.25), Int("k", 1)], 1.0, runs(0.0)),
        at(&[Real("p", 2.5), Int("k", 3)], 1.0, runs(2.25e-3)),
        at(&[Real("p", 0.75), Int("k", 2)], 1.0, runs(-0.25e-3)),
        at(&[], 2.0, runs(1.5e-3)),
        at(&[Real("p", 0.75), Int("k", 2)], 2.0, runs(0.3125e-3)),
        at(&[Real("p", 1000.0)], 2.0, runs(1.74975)),
        at(&[Real("p", 1000.0)], 1.0, stops_in_evaluation("never\n")),
    ];
    check(&mut wrong, "s126", S126, &cases);
    report(wrong);
    Ok(())
}
