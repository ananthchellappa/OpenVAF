//! What `%m` and `%M` print below the instance of the simulator: "the hierarchical name of
//! the module, task, function, or named block which invokes the system task" (Verilog-AMS
//! 2023, 9.4.4).
//!
//! The simulator knows the name of its instance and the compiler what stands below it. The
//! text begins with the name that the simulator passes (the name of the compiled module
//! where it passes none), and one `.level` follows for each level between the compiled
//! module and the task, from the outside in: each instance of a module inside the compiled
//! module on the way down to the module whose text holds the task (`x1`, an element of an
//! array as `z[0]`), then the analog function whose text holds the task, then each named
//! block around the task, outermost first. "each module instance and named begin-end block
//! define a new branch of the hierarchy" (6.7). An unnamed block, a conditional, a loop
//! and the statement of an event add nothing. A function adds its own name and not what
//! calls it. The names are those of the source, also where the instances are flattened.
//!
//! The levels are a part of the format, with every `%` doubled: a task with them runs
//! where the same task with a fixed text runs, and as often.
//!
//! Every module is compiled without `-s`, with it and with `-O 0`, and runs with a name
//! from the simulator, with no string parameter and with no parameter block at all. The
//! texts are written by hand, with `NAME` for what the simulator's instance prints.

use std::ptr;

use mini_harness::Result;

use super::{handle, named, said, simulation, Paras, Strs, NONE, NO_STRS};
use crate::file_tasks::{find, load, module, same, MODES};
use crate::load::{
    record_files, record_log, take_files, take_log, EvalFlags, EvalRetFlags, FileCall, LogMessage,
    OsdiDescriptor, OsdiInitInfo, OsdiInstance, OsdiModel, OsdiSimInfo, OsdiSimParas,
    INIT_HIDDEN_STATE, LOG_LVL_DISPLAY, LOG_LVL_ERR, LOG_LVL_INFO, LOG_LVL_WARN,
};
use crate::mock_sim::MockSimulation;

/// How the mock simulator names the instance
#[derive(Clone, Copy, Debug)]
enum Naming {
    /// The string `instance` of the set-up of the instance and of every evaluation; the
    /// set-up of the model has no instance and no string
    Named(&'static str),
    /// No string parameter in any call
    NoString,
    /// No parameter block: a null pointer for the two set-ups, and null pointers for the
    /// lists of an evaluation
    NoBlock,
}

const NAMINGS: [Naming; 3] = [Naming::Named("X1.n1"), Naming::NoString, Naming::NoBlock];

impl Naming {
    /// What `%m` begins with in the compiled module `module`
    fn printed(self, module: &str) -> String {
        match self {
            Naming::Named(name) => name.to_owned(),
            Naming::NoString | Naming::NoBlock => module.to_owned(),
        }
    }
}

/// What the calls of one instance logged and wrote
#[derive(Debug, Default)]
struct Out {
    /// `setup_model` (handle `hm`)
    model: Vec<LogMessage>,
    /// `setup_instance` (handle `hi`)
    instance: Vec<LogMessage>,
    /// Each `eval` (handle `he`), and what it returned
    evals: Vec<Vec<LogMessage>>,
    rets: Vec<EvalRetFlags>,
    /// The calls of the file entries during all of them, in their order
    files: Vec<FileCall>,
}

/// `setup_model` with the handle `hm`; `None` is a null pointer for the parameter block
fn set_up_model(model: &OsdiModel, block: Option<Strs>) -> Result<()> {
    let mut res = OsdiInitInfo { flags: 0, num_errors: 0, errors: ptr::null_mut(), entity_seed: 0 };
    let mut paras = Paras::new(block.unwrap_or(NO_STRS));
    let mut raw = paras.raw();
    let paras: *mut OsdiSimParas = if block.is_some() { &mut raw } else { ptr::null_mut() };
    model.descriptor.setup_model(handle(c"hm"), model.data, paras, &mut res);
    Ok(model.descriptor.check_init_result(res)?)
}

/// `setup_instance` with the handle `hi`; `None` is a null pointer for the parameter block
fn set_up_instance(instance: &OsdiInstance, model: &OsdiModel, block: Option<Strs>) -> Result<()> {
    let desc = instance.descriptor;
    let mut res = OsdiInitInfo {
        flags: INIT_HIDDEN_STATE,
        num_errors: 0,
        errors: ptr::null_mut(),
        entity_seed: instance.entity_seed,
    };
    let mut paras = Paras::new(block.unwrap_or(NO_STRS));
    let mut raw = paras.raw();
    let paras: *mut OsdiSimParas = if block.is_some() { &mut raw } else { ptr::null_mut() };
    desc.setup_instance(
        handle(c"hi"),
        instance.data,
        model.data,
        300.0,
        desc.num_terminals,
        paras,
        &mut res,
    );
    Ok(desc.check_init_result(res)?)
}

/// `eval` with the handle `he`, the string parameters `strs` and `volts` at `p`, with the
/// flag of the initial step if `initial`
fn eval(
    instance: &OsdiInstance,
    model: &OsdiModel,
    sim: &mut MockSimulation,
    strs: Strs,
    volts: f64,
    initial: bool,
) -> EvalRetFlags {
    sim.clear();
    sim.set_voltage("p", volts);
    let mut paras = Paras::new(strs);
    let mut flags = EvalFlags::ANALYSIS_TRAN
        | EvalFlags::CALC_OP
        | EvalFlags::CALC_RESIST_RESIDUAL
        | EvalFlags::CALC_RESIST_JACOBIAN;
    if initial {
        flags |= EvalFlags::INITIAL_STEP;
    }
    let mut info = OsdiSimInfo {
        paras: paras.raw(),
        abstime: sim.abstime,
        prev_solve: sim.solve.as_ptr() as *mut f64,
        prev_state: sim.state_1.as_mut_ptr(),
        next_state: sim.state_2.as_mut_ptr(),
        flags: flags.bits(),
        dt: sim.dt,
    };
    let ret = instance.descriptor.eval(handle(c"he"), instance.data, model.data, &mut info);
    EvalRetFlags::from_bits(ret).unwrap()
}

/// Sets a model and an instance of `desc` up and evaluates the instance once for each of
/// `steps`: the potential of `p`, and whether it is the initial step. `params` gives the
/// model its parameters.
fn run(
    desc: &'static OsdiDescriptor,
    naming: Naming,
    steps: &[(f64, bool)],
    params: &dyn Fn(&OsdiModel),
) -> Result<Out> {
    let given;
    let (of_model, of_instance, of_eval): (Option<Strs>, Option<Strs>, Strs) = match naming {
        Naming::Named(name) => {
            given = [("instance", name)];
            (Some(NO_STRS), Some(named(&given)), named(&given))
        }
        Naming::NoString => (Some(NO_STRS), Some(NO_STRS), NO_STRS),
        Naming::NoBlock => (None, None, None),
    };
    let mut out = Out::default();
    let model = desc.new_model();
    params(&model);
    record_files(&[]);
    let done = calls(&mut out, &model, [of_model, of_instance], of_eval, steps);
    out.files = take_files();
    done?;
    Ok(out)
}

fn calls(
    out: &mut Out,
    model: &OsdiModel,
    blocks: [Option<Strs>; 2],
    of_eval: Strs,
    steps: &[(f64, bool)],
) -> Result<()> {
    record_log();
    let done = set_up_model(model, blocks[0]);
    out.model = take_log();
    done?;
    let instance = model.new_instance();
    record_log();
    let done = set_up_instance(&instance, model, blocks[1]);
    out.instance = take_log();
    done?;
    let mut sim = simulation(&instance);
    for &(volts, initial) in steps {
        record_log();
        out.rets.push(eval(&instance, model, &mut sim, of_eval, volts, initial));
        out.evals.push(take_log());
    }
    Ok(())
}

fn no_params(_: &OsdiModel) {}

/// Fails with every check that is not as expected: a test of this file is read as a whole
fn report(wrong: &[String], count: usize) {
    assert!(
        wrong.is_empty(),
        "{} of {count} checks are not as expected:\n{}",
        wrong.len(),
        wrong.join("\n")
    );
}

const D: u32 = LOG_LVL_DISPLAY;
const I: u32 = LOG_LVL_INFO;
const W: u32 = LOG_LVL_WARN;
const E: u32 = LOG_LVL_ERR;

/// The messages `lines` (level and text) with the handle `handle`, with `name` for `NAME`
fn logged(handle: &str, name: &str, lines: &[(u32, &str)]) -> Vec<LogMessage> {
    lines.iter().map(|(lvl, text)| said(handle, *lvl, &text.replace("NAME", name))).collect()
}

/// The calls `$fdisplay(1, ...)` of an evaluation with the texts `lines`, with `name` for
/// `NAME`
fn written(name: &str, lines: &[&str]) -> Vec<FileCall> {
    lines
        .iter()
        .map(|text| FileCall::Write {
            handle: "he".to_owned(),
            descriptor: 1,
            text: text.replace("NAME", name),
            lvl: LOG_LVL_DISPLAY,
        })
        .collect()
}

/// One evaluation at 0.25 V, at the initial step
const ONCE: &[(f64, bool)] = &[(0.25, true)];

/// The sources of the tests, each with the name of its case: [`twins`] compiles them once
/// more
fn sources() -> Vec<(&'static str, String)> {
    vec![
        ("pl_examples", examples_text()),
        ("pl_blocks", blocks_text()),
        ("pl_functions", functions_text()),
        ("pl_defaults", defaults_text()),
        ("pl_instances", instances_text()),
        ("pl_user_names", user_names_text()),
        ("pl_escaped", ESCAPED.to_owned()),
        ("pl_counts", counts_text()),
        ("pl_directives", DIRECTIVES.to_owned()),
    ]
}

/// The three tasks of the examples, `$strobe`, `$warning` and `$fdisplay`, each with `%m`
/// and `%M`: `tag` begins the text, `val` is the value
fn three_tasks(tag: &str, val: &str, var: &str) -> String {
    format!(
        "$strobe(\"{tag} s [%m|%M] {var}=%g\", {val});\n$warning(\"{tag} w [%m|%M] {var}=%g\", \
         {val});\n$fdisplay(1, \"{tag} d [%m|%M] {var}=%g\", {val});\n"
    )
}

fn examples_text() -> String {
    let v = "V(p, n)";
    module(
        "pe_leaf",
        &format!(
            "    real y;\n    analog function real f;\n        input x;\n        real x;\n        \
             begin\n{}begin : b\n{}end\n            f = x;\n        end\n    endfunction\n    \
             analog begin\n{}begin : blk\n{}end\nbegin : a\nbegin : b\n{}end\nend\n        y = \
             f(V(p, n));\n        I(p, n) <+ y;\n    end\n",
            three_tasks("f", "x", "x"),
            three_tasks("f.b", "x", "x"),
            three_tasks("top", v, "v"),
            three_tasks("blk", v, "v"),
            three_tasks("a.b", v, "v"),
        ),
    ) + &module("pe_mid", "    pe_leaf x1(p, n);\n")
        + &module("pe_two", "    pe_mid y1(p, n);\n")
        + &module("pe_arr", "    pe_leaf z[0:1](p, n);\n")
}

/// The examples of what is printed: directly in the analog block, in `begin : blk`, in `a`
/// then `b`, in the function `f` and in the block `b` of `f`; the same in the module of an
/// instance `x1`, two levels down (`y1.x1`) and in an array of instances (`z[0]`, `z[1]`).
/// With `%m` and `%M`, in `$strobe`, in `$warning` and in `$fdisplay`.
pub fn examples() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    // the module, and what follows the name of the simulator for each of its leaves
    let rows: [(&str, &[&str]); 4] = [
        ("pe_leaf", &[""]),
        ("pe_mid", &[".x1"]),
        ("pe_two", &[".y1.x1"]),
        ("pe_arr", &[".z[0]", ".z[1]"]),
    ];
    // the texts of one leaf at 0.25 V, with NAME for the name of the leaf
    let log: [(u32, &str); 10] = [
        (D, "top s [NAME|NAME] v=0.25\n"),
        (W, "top w [NAME|NAME] v=0.25\n"),
        (D, "blk s [NAME.blk|NAME.blk] v=0.25\n"),
        (W, "blk w [NAME.blk|NAME.blk] v=0.25\n"),
        (D, "a.b s [NAME.a.b|NAME.a.b] v=0.25\n"),
        (W, "a.b w [NAME.a.b|NAME.a.b] v=0.25\n"),
        (D, "f s [NAME.f|NAME.f] x=0.25\n"),
        (W, "f w [NAME.f|NAME.f] x=0.25\n"),
        (D, "f.b s [NAME.f.b|NAME.f.b] x=0.25\n"),
        (W, "f.b w [NAME.f.b|NAME.f.b] x=0.25\n"),
    ];
    let files: [&str; 5] = [
        "top d [NAME|NAME] v=0.25\n",
        "blk d [NAME.blk|NAME.blk] v=0.25\n",
        "a.b d [NAME.a.b|NAME.a.b] v=0.25\n",
        "f d [NAME.f|NAME.f] x=0.25\n",
        "f.b d [NAME.f.b|NAME.f.b] x=0.25\n",
    ];
    let text = examples_text();
    let (mut wrong, mut count) = (Vec::new(), 0);
    for (mode, (flag, ..)) in MODES.into_iter().enumerate() {
        let (libs, _) = load("pl_examples", &text, mode)?;
        for (name, leaves) in rows {
            let desc = find(libs, name)?;
            for naming in NAMINGS {
                let out = run(desc, naming, ONCE, &no_params)?;
                let what = format!("{name}{flag}, {naming:?}");
                let leaf = |below: &&str| naming.printed(name) + *below;
                let hand: Vec<LogMessage> =
                    leaves.iter().flat_map(|below| logged("he", &leaf(below), &log)).collect();
                same(&format!("{what}: the evaluation"), &out.evals, &vec![hand], &mut wrong);
                let hand: Vec<FileCall> =
                    leaves.iter().flat_map(|below| written(&leaf(below), &files)).collect();
                same(&format!("{what}: the file"), &out.files, &hand, &mut wrong);
                same(
                    &format!("{what}: the set-ups"),
                    &(&out.model, &out.instance),
                    &(&Vec::new(), &Vec::new()),
                    &mut wrong,
                );
                same(&format!("{what}: returned"), &out.rets, &vec![NONE], &mut wrong);
                count += 4;
            }
        }
    }
    report(&wrong, count);
    Ok(())
}

fn blocks_text() -> String {
    module(
        "pl_blk",
        r#"    parameter integer sel = 1;
    integer i;
    genvar gi;
    real w;
    analog initial begin : ai
        $strobe("ai [%m]");
    end
    analog begin
        begin : cst
            $strobe("cst [%m|%M]");
            begin : par
                $strobe("cst par %d [%M]", sel);
            end
        end
        $strobe("top [%m|%M] v=%g", V(p, n));
        begin : a
            $strobe("a [%m] v=%g", V(p, n));
            begin : b
                $strobe("ab [%m] v=%g", V(p, n));
                begin : c
                    $strobe("abc [%M] v=%g", V(p, n));
                end
            end
        end
        begin : decl
            integer t;
            t = 5;
            $strobe("decl %d [%m] v=%g", t, V(p, n));
        end
        begin
            begin : inun
                $strobe("named in unnamed [%m] v=%g", V(p, n));
            end
        end
        begin : outn
            begin
                $strobe("unnamed in named [%m] v=%g", V(p, n));
                begin : deep
                    $strobe("deep [%m] v=%g", V(p, n));
                end
            end
        end
        if (sel > 0) begin : pthen
            $strobe("pthen [%m] v=%g", V(p, n));
        end else begin : pelse
            $strobe("pelse [%m] v=%g", V(p, n));
        end
        if (V(p, n) > 0.5) begin : vthen
            $strobe("vthen [%m] v=%g", V(p, n));
        end else begin : velse
            $strobe("velse [%m] v=%g", V(p, n));
        end
        for (i = 0; i < 2; i = i + 1) begin : lp
            $strobe("lp %d [%m] v=%g", i, V(p, n));
        end
        for (gi = 0; gi < 2; gi = gi + 1) begin : gl
            $strobe("gl %d [%m] v=%g", gi, V(p, n));
        end
        w = 0.0;
        while (w < 1.5) begin : wl
            $strobe("wl %g [%M] v=%g", w, V(p, n));
            w = w + 1.0;
        end
        @(initial_step) begin : ini
            $strobe("ini [%m] v=%g", V(p, n));
        end
        I(p, n) <+ V(p, n);
    end
"#,
    )
}

/// Named blocks of a module without instances: nested three deep, a block that declares a
/// variable and blocks that declare nothing, a named block in an unnamed one and the
/// reverse, in each arm of a conditional that a parameter decides and of one that a
/// voltage decides, in a loop (`for`, `while`, and an analog loop over a genvar, whose
/// block has no index), in the statement of `@(initial_step)` and in `analog initial`.
/// Tasks without a voltage run in the set-up of the instance, with the levels.
pub fn blocks() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    // the evaluation at 0.25 V with sel = 1, in front of the text of `@(initial_step)`
    let at_025: [(u32, &str); 16] = [
        (D, "top [NAME|NAME] v=0.25\n"),
        (D, "a [NAME.a] v=0.25\n"),
        (D, "ab [NAME.a.b] v=0.25\n"),
        (D, "abc [NAME.a.b.c] v=0.25\n"),
        (D, "decl 5 [NAME.decl] v=0.25\n"),
        (D, "named in unnamed [NAME.inun] v=0.25\n"),
        (D, "unnamed in named [NAME.outn] v=0.25\n"),
        (D, "deep [NAME.outn.deep] v=0.25\n"),
        (D, "pthen [NAME.pthen] v=0.25\n"),
        (D, "velse [NAME.velse] v=0.25\n"),
        (D, "lp 0 [NAME.lp] v=0.25\n"),
        (D, "lp 1 [NAME.lp] v=0.25\n"),
        (D, "gl 0 [NAME.gl] v=0.25\n"),
        (D, "gl 1 [NAME.gl] v=0.25\n"),
        (D, "wl 0 [NAME.wl] v=0.25\n"),
        (D, "wl 1 [NAME.wl] v=0.25\n"),
    ];
    // the same at 0.75 V
    let at_075: [(u32, &str); 16] = [
        (D, "top [NAME|NAME] v=0.75\n"),
        (D, "a [NAME.a] v=0.75\n"),
        (D, "ab [NAME.a.b] v=0.75\n"),
        (D, "abc [NAME.a.b.c] v=0.75\n"),
        (D, "decl 5 [NAME.decl] v=0.75\n"),
        (D, "named in unnamed [NAME.inun] v=0.75\n"),
        (D, "unnamed in named [NAME.outn] v=0.75\n"),
        (D, "deep [NAME.outn.deep] v=0.75\n"),
        (D, "pthen [NAME.pthen] v=0.75\n"),
        (D, "vthen [NAME.vthen] v=0.75\n"),
        (D, "lp 0 [NAME.lp] v=0.75\n"),
        (D, "lp 1 [NAME.lp] v=0.75\n"),
        (D, "gl 0 [NAME.gl] v=0.75\n"),
        (D, "gl 1 [NAME.gl] v=0.75\n"),
        (D, "wl 0 [NAME.wl] v=0.75\n"),
        (D, "wl 1 [NAME.wl] v=0.75\n"),
    ];
    let text = blocks_text();
    let (mut wrong, mut count) = (Vec::new(), 0);
    for (mode, (flag, compact, _)) in MODES.into_iter().enumerate() {
        let (libs, _) = load("pl_blocks", &text, mode)?;
        let desc = find(libs, "pl_blk")?;
        for naming in NAMINGS {
            for sel in [1, 0] {
                let given = |model: &OsdiModel| model.set_int_param(desc.param_id("sel"), sel);
                let out = run(desc, naming, &[(0.25, true), (0.75, false)], &given)?;
                let name = naming.printed("pl_blk");
                let what = format!("pl_blk{flag}, {naming:?}, sel={sel}");
                same(&format!("{what}: setup_model"), &out.model, &Vec::new(), &mut wrong);
                let hand = logged(
                    "hi",
                    &name,
                    &[
                        (D, "ai [NAME.ai]\n"),
                        (D, "cst [NAME.cst|NAME.cst]\n"),
                        (D, &format!("cst par {sel} [NAME.cst.par]\n")),
                    ],
                );
                same(&format!("{what}: setup_instance"), &out.instance, &hand, &mut wrong);
                // the arm that the parameter selects
                let arm = |lines: &[(u32, &str)]| -> Vec<LogMessage> {
                    let lines = logged("he", &name, lines);
                    if sel == 1 {
                        return lines;
                    }
                    let other = |line: LogMessage| LogMessage {
                        msg: line.msg.replace("pthen", "pelse"),
                        ..line
                    };
                    lines.into_iter().map(other).collect()
                };
                let mut first = arm(&at_025);
                first.extend(logged("he", &name, &[(D, "ini [NAME.ini] v=0.25\n")]));
                let mut second = arm(&at_075);
                // without `-s` the statement of the event runs in every evaluation
                if compact {
                    second.extend(logged("he", &name, &[(D, "ini [NAME.ini] v=0.75\n")]));
                }
                same(
                    &format!("{what}: the evaluations"),
                    &out.evals,
                    &vec![first, second],
                    &mut wrong,
                );
                same(&format!("{what}: returned"), &out.rets, &vec![NONE, NONE], &mut wrong);
                count += 4;
            }
        }
    }
    report(&wrong, count);
    Ok(())
}

fn functions_text() -> String {
    module(
        "pl_fn",
        r#"    real y1, y2, y3, y4;
    analog function real f;
        input x;
        real x;
        begin
            $strobe("f [%m|%M] x=%g", x);
            f = 2.0 * x;
        end
    endfunction
    analog function real h;
        input x;
        real x;
        begin
            begin : hb
                $strobe("hb [%m] x=%g", x);
                begin : hc
                    $error("hc [%M] x=%g", x);
                    $fdisplay(1, "hc file [%m] x=%g", x);
                end
            end
            h = x;
        end
    endfunction
    analog function real k;
        input x;
        real x;
        begin
            $strobe("k [%m] x=%g", x);
            begin : kb
                k = f(x) + 1.0;
            end
        end
    endfunction
    analog begin
        begin : one
            y1 = f(V(p, n));
        end
        begin : two
            begin : three
                y2 = f(2.0 * V(p, n));
            end
        end
        y3 = h(V(p, n));
        y4 = k(4.0 * V(p, n));
        I(p, n) <+ y1 + y2 + y3 + y4;
    end
"#,
    )
}

/// Analog functions of a module without instances: a function that two different named
/// blocks call prints the same text both times, its own name; blocks of a function follow
/// its name; a function that a block of another function calls prints its own name
/// alone.
pub fn functions() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    let log: [(u32, &str); 6] = [
        (D, "f [NAME.f|NAME.f] x=0.25\n"),
        (D, "f [NAME.f|NAME.f] x=0.5\n"),
        (D, "hb [NAME.h.hb] x=0.25\n"),
        (E, "hc [NAME.h.hb.hc] x=0.25\n"),
        (D, "k [NAME.k] x=1\n"),
        (D, "f [NAME.f|NAME.f] x=1\n"),
    ];
    let files: [&str; 1] = ["hc file [NAME.h.hb.hc] x=0.25\n"];
    let text = functions_text();
    let (mut wrong, mut count) = (Vec::new(), 0);
    for (mode, (flag, ..)) in MODES.into_iter().enumerate() {
        let (libs, _) = load("pl_functions", &text, mode)?;
        let desc = find(libs, "pl_fn")?;
        for naming in NAMINGS {
            let out = run(desc, naming, ONCE, &no_params)?;
            let name = naming.printed("pl_fn");
            let what = format!("pl_fn{flag}, {naming:?}");
            let hand = vec![logged("he", &name, &log)];
            same(&format!("{what}: the evaluation"), &out.evals, &hand, &mut wrong);
            same(&format!("{what}: the file"), &out.files, &written(&name, &files), &mut wrong);
            same(
                &format!("{what}: the set-ups"),
                &(&out.model, &out.instance),
                &(&Vec::new(), &Vec::new()),
                &mut wrong,
            );
            same(&format!("{what}: returned"), &out.rets, &vec![NONE], &mut wrong);
            count += 4;
        }
    }
    report(&wrong, count);
    Ok(())
}

fn defaults_text() -> String {
    module(
        "pl_def",
        r#"    analog function real pf;
        input x;
        real x;
        begin
            $strobe("pf [%m|%M] x=%g", x);
            begin : pb
                $strobe("pb [%M] x=%g", x);
            end
            pf = 2.0 * x;
        end
    endfunction
    parameter real q = pf(1.5);
    (* type = "instance" *) parameter real r = pf(2.5);
    analog begin
        begin : uses
            $strobe("uses [%m] q=%g r=%g", q, r);
        end
        I(p, n) <+ q * r * V(p, n);
    end
"#,
    )
}

/// A function, and a block of it, that the default value of a parameter calls. The default
/// of a parameter of the model is worked out by `setup_model`, where there is no instance:
/// the name of the module, then the function. That of a parameter of the instance is
/// worked out by `setup_instance`: the name of the instance, then the function.
pub fn defaults() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    let text = defaults_text();
    let (mut wrong, mut count) = (Vec::new(), 0);
    for (mode, (flag, ..)) in MODES.into_iter().enumerate() {
        let (libs, _) = load("pl_defaults", &text, mode)?;
        let desc = find(libs, "pl_def")?;
        for naming in NAMINGS {
            let out = run(desc, naming, ONCE, &no_params)?;
            let name = naming.printed("pl_def");
            let what = format!("pl_def{flag}, {naming:?}");
            let hand = logged(
                "hm",
                "pl_def",
                &[(D, "pf [NAME.pf|NAME.pf] x=1.5\n"), (D, "pb [NAME.pf.pb] x=1.5\n")],
            );
            same(&format!("{what}: setup_model"), &out.model, &hand, &mut wrong);
            let hand = logged(
                "hi",
                &name,
                &[
                    (D, "pf [NAME.pf|NAME.pf] x=2.5\n"),
                    (D, "pb [NAME.pf.pb] x=2.5\n"),
                    (D, "uses [NAME.uses] q=3 r=5\n"),
                ],
            );
            same(&format!("{what}: setup_instance"), &out.instance, &hand, &mut wrong);
            same(&format!("{what}: the evaluation"), &out.evals, &vec![Vec::new()], &mut wrong);
            count += 3;
        }
    }
    report(&wrong, count);
    Ok(())
}

fn instances_text() -> String {
    module(
        "pl_leaf",
        r#"    parameter integer id = 1;
    real y;
    analog function real lf;
        input x;
        real x;
        begin
            $strobe("lf [%m] x=%g", x);
            begin : fb
                $strobe("lf.fb [%M] x=%g", x);
            end
            lf = x;
        end
    endfunction
    analog begin
        $strobe("leaf %d [%m|%M] v=%g", id, V(p, n));
        begin : sb
            $strobe("leaf set-up %d [%m]", id);
        end
        begin : blk
            $strobe("leaf blk [%m] v=%g", V(p, n));
            begin : inner
                $info("leaf inner [%M] v=%g", V(p, n));
                $fdisplay(1, "leaf file %d [%m] v=%g", id, V(p, n));
            end
        end
        y = lf(V(p, n));
        I(p, n) <+ y;
    end
"#,
    ) + &module(
        "pl_one",
        r#"    analog begin
        $strobe("one before [%m] v=%g", V(p, n));
    end
    pl_leaf #(.id(11)) x1(p, n);
    analog begin
        $strobe("one after [%m] v=%g", V(p, n));
        begin : ob
            $strobe("one ob [%M] v=%g", V(p, n));
            $strobe("one set-up [%m]");
        end
    end
"#,
    ) + &module("pl_pair", "    pl_leaf #(.id(21)) x1(p, n);\n    pl_leaf #(.id(22)) x2(p, n);\n")
        + &module(
            "pl_two",
            "    pl_one y1(p, n);\n    analog begin\n        $strobe(\"two [%m] v=%g\", V(p, \
             n));\n    end\n",
        )
        + &module("pl_three", "    pl_two w1(p, n);\n    pl_pair w2(p, n);\n")
        + &module("pl_arr", "    pl_leaf #(.id(31)) z[0:1](p, n);\n")
        + &module("pl_neg", "    pl_one q[-1:0](p, n);\n")
}

/// What one instance of `pl_leaf` with the parameter `id` prints, `at` being what `%m`
/// prints directly in its analog block: in the evaluation at 0.25 V, in the set-up of the
/// instance, and into the file
fn leaf(at: &str, id: u32) -> (Vec<LogMessage>, Vec<LogMessage>, Vec<FileCall>) {
    let eval = logged(
        "he",
        at,
        &[
            (D, &format!("leaf {id} [NAME|NAME] v=0.25\n")),
            (D, "leaf blk [NAME.blk] v=0.25\n"),
            (I, "leaf inner [NAME.blk.inner] v=0.25\n"),
            (D, "lf [NAME.lf] x=0.25\n"),
            (D, "lf.fb [NAME.lf.fb] x=0.25\n"),
        ],
    );
    let set_up = logged("hi", at, &[(D, &format!("leaf set-up {id} [NAME.sb]\n"))]);
    let file = written(at, &[&format!("leaf file {id} [NAME.blk.inner] v=0.25\n")]);
    (eval, set_up, file)
}

/// What one instance of `pl_one` prints, `at` being what `%m` prints directly in its
/// analog blocks: its own texts around those of its instance `x1` of `pl_leaf`
fn one(at: &str) -> (Vec<LogMessage>, Vec<LogMessage>, Vec<FileCall>) {
    let (leaf_eval, leaf_set_up, file) = leaf(&format!("{at}.x1"), 11);
    let eval = [
        logged("he", at, &[(D, "one before [NAME] v=0.25\n")]),
        leaf_eval,
        logged("he", at, &[(D, "one after [NAME] v=0.25\n"), (D, "one ob [NAME.ob] v=0.25\n")]),
    ]
    .concat();
    let set_up = [leaf_set_up, logged("hi", at, &[(D, "one set-up [NAME.ob]\n")])].concat();
    (eval, set_up, file)
}

/// Instances below the compiled module: one, two and three levels down, two instances of
/// one module (each prints its own path), an array `[0:1]` and one with a negative index,
/// a block and a function of the instance, and `%m` directly in the module beside its
/// instance. The names are those of the source: `x1.blk`, not the name that the block has
/// where the instances are flattened.
pub fn instances() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    type Parts = (Vec<LogMessage>, Vec<LogMessage>, Vec<FileCall>);
    // what the instances of the module print, in their order, NAME being the name of the
    // simulator's instance
    let rows: [(&str, &dyn Fn(&str) -> Vec<Parts>); 7] = [
        ("pl_leaf", &|name: &str| vec![leaf(name, 1)]),
        ("pl_one", &|name: &str| vec![one(name)]),
        ("pl_pair", &|name: &str| {
            vec![leaf(&format!("{name}.x1"), 21), leaf(&format!("{name}.x2"), 22)]
        }),
        ("pl_two", &|name: &str| {
            let two = logged("he", name, &[(D, "two [NAME] v=0.25\n")]);
            vec![one(&format!("{name}.y1")), (two, Vec::new(), Vec::new())]
        }),
        ("pl_three", &|name: &str| {
            let two = logged("he", name, &[(D, "two [NAME.w1] v=0.25\n")]);
            vec![
                one(&format!("{name}.w1.y1")),
                (two, Vec::new(), Vec::new()),
                leaf(&format!("{name}.w2.x1"), 21),
                leaf(&format!("{name}.w2.x2"), 22),
            ]
        }),
        ("pl_arr", &|name: &str| {
            vec![leaf(&format!("{name}.z[0]"), 31), leaf(&format!("{name}.z[1]"), 31)]
        }),
        ("pl_neg", &|name: &str| vec![one(&format!("{name}.q[-1]")), one(&format!("{name}.q[0]"))]),
    ];
    let text = instances_text();
    let (mut wrong, mut count) = (Vec::new(), 0);
    for (mode, (flag, ..)) in MODES.into_iter().enumerate() {
        let (libs, _) = load("pl_instances", &text, mode)?;
        for (name, parts) in rows {
            let desc = find(libs, name)?;
            for naming in NAMINGS {
                let out = run(desc, naming, ONCE, &no_params)?;
                let what = format!("{name}{flag}, {naming:?}");
                let (mut eval, mut set_up, mut file) = (Vec::new(), Vec::new(), Vec::new());
                for (part_eval, part_set_up, part_file) in parts(&naming.printed(name)) {
                    eval.extend(part_eval);
                    set_up.extend(part_set_up);
                    file.extend(part_file);
                }
                same(&format!("{what}: setup_model"), &out.model, &Vec::new(), &mut wrong);
                same(&format!("{what}: setup_instance"), &out.instance, &set_up, &mut wrong);
                same(&format!("{what}: the evaluation"), &out.evals, &vec![eval], &mut wrong);
                same(&format!("{what}: the file"), &out.files, &file, &mut wrong);
                count += 4;
            }
        }
    }
    report(&wrong, count);
    Ok(())
}

fn user_names_text() -> String {
    module(
        "pl_uleaf",
        r#"    real y;
    analog function real x1__fn;
        input x;
        real x;
        begin
            $strobe("ufn [%m] x=%g", x);
            x1__fn = x;
        end
    endfunction
    analog begin
        begin : lb
            $strobe("ulb [%m] v=%g", V(p, n));
            begin : x1__in
                $strobe("uin [%m] v=%g", V(p, n));
            end
        end
        begin : x1__lb
            $strobe("uxlb [%m] v=%g", V(p, n));
        end
        y = x1__fn(V(p, n));
        I(p, n) <+ y;
    end
"#,
    ) + &module(
        "pl_own",
        r#"    analog begin
        begin : x1__blk
            $strobe("own [%m] v=%g", V(p, n));
            begin : x1__x1__in
                $strobe("own in [%M] v=%g", V(p, n));
            end
        end
        I(p, n) <+ V(p, n);
    end
"#,
    ) + &module(
        "pl_ownx",
        r#"    pl_uleaf x1(p, n);
    analog begin
        begin : x1__blk
            $strobe("ownx [%m] v=%g", V(p, n));
        end
    end
"#,
    )
}

/// Names of the user that look like the names that the flattening makes (`x1__blk`): in a
/// module without an instance, in a module beside its instance `x1`, and in the module of
/// that instance (a block, a block in a block and a function). Each is printed as it is
/// written; the path of the instance is what the flattening knows, and no part of a name
/// is cut off.
pub fn user_names() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    let rows: [(&str, &[(u32, &str)]); 3] = [
        (
            "pl_uleaf",
            &[
                (D, "ulb [NAME.lb] v=0.25\n"),
                (D, "uin [NAME.lb.x1__in] v=0.25\n"),
                (D, "uxlb [NAME.x1__lb] v=0.25\n"),
                (D, "ufn [NAME.x1__fn] x=0.25\n"),
            ],
        ),
        (
            "pl_own",
            &[(D, "own [NAME.x1__blk] v=0.25\n"), (D, "own in [NAME.x1__blk.x1__x1__in] v=0.25\n")],
        ),
        (
            "pl_ownx",
            &[
                (D, "ulb [NAME.x1.lb] v=0.25\n"),
                (D, "uin [NAME.x1.lb.x1__in] v=0.25\n"),
                (D, "uxlb [NAME.x1.x1__lb] v=0.25\n"),
                (D, "ufn [NAME.x1.x1__fn] x=0.25\n"),
                (D, "ownx [NAME.x1__blk] v=0.25\n"),
            ],
        ),
    ];
    let text = user_names_text();
    let (mut wrong, mut count) = (Vec::new(), 0);
    for (mode, (flag, ..)) in MODES.into_iter().enumerate() {
        let (libs, _) = load("pl_user_names", &text, mode)?;
        for (name, log) in rows {
            let desc = find(libs, name)?;
            for naming in NAMINGS {
                let out = run(desc, naming, ONCE, &no_params)?;
                let what = format!("{name}{flag}, {naming:?}");
                let hand = vec![logged("he", &naming.printed(name), log)];
                same(&format!("{what}: the evaluation"), &out.evals, &hand, &mut wrong);
                same(
                    &format!("{what}: the set-ups"),
                    &(&out.model, &out.instance),
                    &(&Vec::new(), &Vec::new()),
                    &mut wrong,
                );
                count += 2;
            }
        }
    }
    report(&wrong, count);
    Ok(())
}

/// Escaped identifiers with `%`, `%s`, `%d` and `%%` in them as the names of a block, of
/// a block in a block, of a function, of a block of a function, of an instance and of an
/// array of instances, in modules with such names
const ESCAPED: &str = r#"module \pl%d_leaf (p, n);
    inout p, n;
    electrical p, n;
    real y;
    analog function real \f%s ;
        input x;
        real x;
        begin
            $strobe("ef [%m] x=%g", x);
            begin : \fb%%
                $strobe("efb [%M] x=%g", x);
            end
            \f%s = x;
        end
    endfunction
    analog begin
        $strobe("el [%m] v=%g", V(p, n));
        begin : \b%s
            $strobe("eb [%m] v=%g", V(p, n));
            begin : \100%
                $strobe("ebb [%m|%M] v=%g", V(p, n));
            end
        end
        y = \f%s (V(p, n));
        I(p, n) <+ y;
    end
endmodule

module \pl%%top (p, n);
    inout p, n;
    electrical p, n;
    \pl%d_leaf \x%1 (p, n);
    \pl%d_leaf \z%s%% [0:1](p, n);
    analog begin
        begin : \t%%s
            $strobe("et [%m] v=%g", V(p, n));
        end
    end
endmodule
"#;

/// A level whose name is an escaped identifier is printed without the backslash and the
/// white space, as the name of a module is, and a `%` in it is printed as it is: `%s` in
/// the name of a block takes no value of the task, and `%%` stays two characters. The
/// same with a `%` in the name that the simulator passes.
pub fn escaped() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    // what one instance of the leaf prints, NAME being the name of the instance
    let leaf: [(u32, &str); 5] = [
        (D, "el [NAME] v=0.25\n"),
        (D, "eb [NAME.b%s] v=0.25\n"),
        (D, "ebb [NAME.b%s.100%|NAME.b%s.100%] v=0.25\n"),
        (D, "ef [NAME.f%s] x=0.25\n"),
        (D, "efb [NAME.f%s.fb%%] x=0.25\n"),
    ];
    let namings = [Naming::Named("X1.n%s1"), Naming::NoString, Naming::NoBlock];
    let (mut wrong, mut count) = (Vec::new(), 0);
    for (mode, (flag, ..)) in MODES.into_iter().enumerate() {
        let (libs, _) = load("pl_escaped", ESCAPED, mode)?;
        for naming in namings {
            let desc = find(libs, "pl%d_leaf")?;
            let out = run(desc, naming, ONCE, &no_params)?;
            let hand = vec![logged("he", &naming.printed("pl%d_leaf"), &leaf)];
            let what = format!("pl%d_leaf{flag}, {naming:?}");
            same(&format!("{what}: the evaluation"), &out.evals, &hand, &mut wrong);

            let desc = find(libs, "pl%%top")?;
            let out = run(desc, naming, ONCE, &no_params)?;
            let name = naming.printed("pl%%top");
            let hand = vec![[
                logged("he", &format!("{name}.x%1"), &leaf),
                logged("he", &format!("{name}.z%s%%[0]"), &leaf),
                logged("he", &format!("{name}.z%s%%[1]"), &leaf),
                logged("he", &name, &[(D, "et [NAME.t%%s] v=0.25\n")]),
            ]
            .concat()];
            let what = format!("pl%%top{flag}, {naming:?}");
            same(&format!("{what}: the evaluation"), &out.evals, &hand, &mut wrong);
            count += 2;
        }
    }
    report(&wrong, count);
    Ok(())
}

const SIZES: [usize; 3] = [1, 8, 64];

/// Where the task `k` of the modules of [`counts`] stands: in a block, in a block of a
/// block, in a function, directly in the analog block
fn place(k: usize) -> usize {
    (k + 1) % 4
}

fn counts_text() -> String {
    let mut text = String::new();
    for n in SIZES {
        let (mut functions, mut stmts) = (String::new(), String::new());
        for k in 0..n {
            let tasks = format!(
                "        $strobe(\"c %d [%m] v=%g\", {k}, V(p, n));\n        $strobe(\"s %d \
                 [%M]\", {k});\n"
            );
            match place(k) {
                1 => stmts += &format!("        begin : b{k}\n{tasks}        end\n"),
                2 => {
                    stmts += &format!(
                        "        begin : o{k}\n        begin : i{k}\n{tasks}        end\n        \
                         end\n"
                    )
                }
                3 => {
                    functions += &format!(
                        "    analog function real fn{k};\n        input x;\n        real x;\n        \
                         begin\n            $strobe(\"c %d [%m] v=%g\", {k}, x);\n            fn{k} \
                         = x;\n        end\n    endfunction\n"
                    );
                    stmts += &format!("        y = y + fn{k}(V(p, n));\n");
                }
                _ => stmts += &tasks,
            }
        }
        text += &module(
            &format!("pl_count{n}"),
            &format!(
                "    real y;\n{functions}    analog begin\n        y = 0.0;\n{stmts}        I(p, \
                 n) <+ V(p, n) + y;\n    end\n"
            ),
        );
    }
    text
}

/// A task with `%m` once, 8 times and 64 times in one module, in different places (a
/// block, a block of a block, a function, the analog block), with a voltage (every
/// evaluation) and without (the set-up of the instance): each is one text with its
/// levels, in the order of the statements.
pub fn counts() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    // what follows the name of the instance in the text of the task `k`
    let below = |k: usize| match place(k) {
        1 => format!(".b{k}"),
        2 => format!(".o{k}.i{k}"),
        3 => format!(".fn{k}"),
        _ => String::new(),
    };
    let text = counts_text();
    let (mut wrong, mut count) = (Vec::new(), 0);
    for (mode, (flag, ..)) in MODES.into_iter().enumerate() {
        let (libs, _) = load("pl_counts", &text, mode)?;
        for n in SIZES {
            let module = format!("pl_count{n}");
            let desc = find(libs, &module)?;
            for naming in NAMINGS {
                let out = run(desc, naming, &[(0.25, true), (0.75, false)], &no_params)?;
                let name = naming.printed(&module);
                let lines = |v: &str| -> Vec<LogMessage> {
                    (0..n)
                        .map(|k| said("he", D, &format!("c {k} [{name}{}] v={v}\n", below(k))))
                        .collect()
                };
                // a function has no task without a voltage
                let consts: Vec<LogMessage> = (0..n)
                    .filter(|&k| place(k) != 3)
                    .map(|k| said("hi", D, &format!("s {k} [{name}{}]\n", below(k))))
                    .collect();
                let what = format!("{module}{flag}, {naming:?}");
                same(&format!("{what}: the set-up"), &out.instance, &consts, &mut wrong);
                same(
                    &format!("{what}: the evaluations"),
                    &out.evals,
                    &vec![lines("0.25"), lines("0.75")],
                    &mut wrong,
                );
                count += 2;
            }
        }
    }
    report(&wrong, count);
    Ok(())
}

/// A task that a macro writes, in modules that follow a `` `default_transition ``: the
/// file where the instances are flattened has that directive again, and the places of
/// its text are not those of the syntax tree
const DIRECTIVES: &str = r#"`define PLMSG(tag, x) $strobe("%s [%m] v=%g", tag, x)
`default_transition 1n
module pl_dleaf(p, n);
    inout p, n;
    electrical p, n;
    analog begin
        `PLMSG("dl", V(p, n));
        begin : db
            `PLMSG("dl db", V(p, n));
        end
        I(p, n) <+ V(p, n);
    end
endmodule
`default_transition 2n
module pl_dtop(p, n);
    inout p, n;
    electrical p, n;
    pl_dleaf x1(p, n);
    pl_dleaf x2(p, n);
    analog begin : tb
        `PLMSG("dt", V(p, n));
    end
endmodule
"#;

/// The levels of a task that comes from a macro, in a file with compiler directives
/// between its modules, and a named block that is the statement of `analog` itself
pub fn directives() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    let rows: [(&str, &[(u32, &str)]); 2] = [
        ("pl_dleaf", &[(D, "dl [NAME] v=0.25\n"), (D, "dl db [NAME.db] v=0.25\n")]),
        (
            "pl_dtop",
            &[
                (D, "dl [NAME.x1] v=0.25\n"),
                (D, "dl db [NAME.x1.db] v=0.25\n"),
                (D, "dl [NAME.x2] v=0.25\n"),
                (D, "dl db [NAME.x2.db] v=0.25\n"),
                (D, "dt [NAME.tb] v=0.25\n"),
            ],
        ),
    ];
    let (mut wrong, mut count) = (Vec::new(), 0);
    for (mode, (flag, ..)) in MODES.into_iter().enumerate() {
        let (libs, _) = load("pl_directives", DIRECTIVES, mode)?;
        for (name, log) in rows {
            let desc = find(libs, name)?;
            for naming in NAMINGS {
                let out = run(desc, naming, ONCE, &no_params)?;
                let what = format!("{name}{flag}, {naming:?}");
                let hand = vec![logged("he", &naming.printed(name), log)];
                same(&format!("{what}: the evaluation"), &out.evals, &hand, &mut wrong);
                count += 1;
            }
        }
    }
    report(&wrong, count);
    Ok(())
}

/// Names that the flattening writes with a new name of its own, and names with a
/// character that begins a string or a comment. The leaf `pr_leaf` has a block `p` in its
/// block `blk`, and its port `q` is the net `p` of `pr_top`: the block is `x1__p__h0`
/// there. `pr_top` has such a block itself, around a path to the port of its instance.
/// A comment and a string have a character of two bytes in front of the tasks.
const RENAMED: &str = r#"module pr_leaf(q, r);
    inout q, r;
    electrical q, r;
    analog begin
        // µ µ µ
        begin : blk
            begin : p
                $strobe("rp µ [%m] v=%g", V(q, r));
            end
        end
        I(q, r) <+ V(q, r);
    end
endmodule

module pr_top(p, n);
    inout p, n;
    electrical p, n;
    pr_leaf x1(p, n);
    analog begin
        begin : tb
            begin : p
                $strobe("tp [%m] v=%g", V(x1.q, n));
            end
        end
    end
endmodule

module pr_qleaf(p, n);
    inout p, n;
    electrical p, n;
    real y;
    analog function real \f"g ;
        input x;
        real x;
        begin
            $strobe("qf [%m] x=%g", x);
            \f"g = x;
        end
    endfunction
    analog begin
        begin : \a"b
            $strobe("qa [%m] v=%g", V(p, n));
        end
        begin : \c//d
            $strobe("qc [%m] v=%g", V(p, n));
        end
        y = \f"g (V(p, n));
        I(p, n) <+ y;
    end
endmodule

module pr_qtop(p, n);
    inout p, n;
    electrical p, n;
    pr_qleaf \i"1 (p, n);
    pr_qleaf \j//2 [0:1](p, n);
endmodule
"#;

/// A block that the flattening gives a new name (not the name of the instance in front of
/// its own) is printed with the name of the source, in the module of an instance and in
/// the module that has the instance. So are names with `"` and `//` in them, which are no
/// string and no comment there.
pub fn renamed() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    // what one instance of `pr_qleaf` prints, NAME being the name of the instance
    let qleaf: [(u32, &str); 3] = [
        (D, "qa [NAME.a\"b] v=0.25\n"),
        (D, "qc [NAME.c//d] v=0.25\n"),
        (D, "qf [NAME.f\"g] x=0.25\n"),
    ];
    let (mut wrong, mut count) = (Vec::new(), 0);
    for (mode, (flag, ..)) in MODES.into_iter().enumerate() {
        let (libs, _) = load("pl_renamed", RENAMED, mode)?;
        for naming in NAMINGS {
            let out = run(find(libs, "pr_top")?, naming, ONCE, &no_params)?;
            let hand = vec![logged(
                "he",
                &naming.printed("pr_top"),
                &[(D, "rp µ [NAME.x1.blk.p] v=0.25\n"), (D, "tp [NAME.tb.p] v=0.25\n")],
            )];
            let what = format!("pr_top{flag}, {naming:?}");
            same(&format!("{what}: the evaluation"), &out.evals, &hand, &mut wrong);

            let out = run(find(libs, "pr_qleaf")?, naming, ONCE, &no_params)?;
            let hand = vec![logged("he", &naming.printed("pr_qleaf"), &qleaf)];
            let what = format!("pr_qleaf{flag}, {naming:?}");
            same(&format!("{what}: the evaluation"), &out.evals, &hand, &mut wrong);

            let out = run(find(libs, "pr_qtop")?, naming, ONCE, &no_params)?;
            let name = naming.printed("pr_qtop");
            let hand = vec![[
                logged("he", &format!("{name}.i\"1"), &qleaf),
                logged("he", &format!("{name}.j//2[0]"), &qleaf),
                logged("he", &format!("{name}.j//2[1]"), &qleaf),
            ]
            .concat()];
            let what = format!("pr_qtop{flag}, {naming:?}");
            same(&format!("{what}: the evaluation"), &out.evals, &hand, &mut wrong);
            count += 3;
        }
    }
    report(&wrong, count);
    Ok(())
}

/// The handle and the level of each message
fn shape(log: &[LogMessage]) -> Vec<(String, u32)> {
    log.iter().map(|line| (line.handle.clone(), line.lvl)).collect()
}

/// The levels move no task and make no call into two: each source of this file once more
/// with a fixed text in the place of every `%m` and `%M` (its twin). Every module of the
/// two logs as many messages through the handle of `setup_model`, of `setup_instance` and
/// of each evaluation, with the same levels in the same order, and writes as often to a
/// file.
pub fn twins() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    // the modules of each source
    let modules: [(&str, &[&str]); 9] = [
        ("pl_examples", &["pe_leaf", "pe_mid", "pe_two", "pe_arr"]),
        ("pl_blocks", &["pl_blk"]),
        ("pl_functions", &["pl_fn"]),
        ("pl_defaults", &["pl_def"]),
        (
            "pl_instances",
            &["pl_leaf", "pl_one", "pl_pair", "pl_two", "pl_three", "pl_arr", "pl_neg"],
        ),
        ("pl_user_names", &["pl_uleaf", "pl_own", "pl_ownx"]),
        ("pl_escaped", &["pl%d_leaf", "pl%%top"]),
        ("pl_counts", &["pl_count1", "pl_count8", "pl_count64"]),
        ("pl_directives", &["pl_dleaf", "pl_dtop"]),
    ];
    let sources = sources();
    let steps = [(0.25, true), (0.75, false)];
    let (mut wrong, mut count, mut messages) = (Vec::new(), 0, 0);
    for (mode, (flag, ..)) in MODES.into_iter().enumerate() {
        for ((case, text), (of, names)) in sources.iter().zip(modules) {
            assert_eq!(*case, of);
            let twin = text.replace("%m", "twin").replace("%M", "twin");
            assert!(*text != twin && !twin.contains("%m") && !twin.contains("%M"));
            let (libs, _) = load(&format!("{case}_levels"), text, mode)?;
            let (twin_libs, _) = load(&format!("{case}_twin"), &twin, mode)?;
            for name in names {
                let (desc, twin_desc) = (find(libs, name)?, find(twin_libs, name)?);
                for naming in NAMINGS {
                    let out = run(desc, naming, &steps, &no_params)?;
                    let twin = run(twin_desc, naming, &steps, &no_params)?;
                    let shapes = |out: &Out| {
                        let evals: Vec<_> = out.evals.iter().map(|log| shape(log)).collect();
                        (shape(&out.model), shape(&out.instance), evals, out.files.len())
                    };
                    let what = format!("{name}{flag}, {naming:?}");
                    same(&format!("{what}: the calls"), &shapes(&out), &shapes(&twin), &mut wrong);
                    same(&format!("{what}: returned"), &out.rets, &twin.rets, &mut wrong);
                    count += 2;
                    messages += out.model.len() + out.instance.len() + out.files.len();
                    messages += out.evals.iter().map(Vec::len).sum::<usize>();
                }
            }
        }
    }
    // the sources have tasks: 3 modes and 3 namings of each
    assert!(messages > 9 * 100, "{messages} messages");
    report(&wrong, count);
    Ok(())
}
