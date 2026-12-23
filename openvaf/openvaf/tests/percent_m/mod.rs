//! `%m` and `%M` in the text of a display task and of a file task: "Display hierarchical
//! name" (Verilog-AMS 2023, 9.4.3, Table 9-22).
//!
//! The simulator knows the name of an instance, the compiler does not. The library reads
//! it when the task runs: it is the string simulation parameter `instance` ("The
//! hierarchical name of the instance from which $simparam$str is called.", Table 9-28) of
//! the call in which the task runs, `setup_model`, `setup_instance` or `eval`. Where the
//! simulator passes no such string, or an empty one, the text has the name of the module.
//! A missing string is no error and logs nothing, unlike that of `$simparam$str`.
//!
//! The name is a value of the text and no part of the format: a `%` in it stays as it is.
//! It does not depend on the operating point: a task that the set-up of the instance runs
//! (its other arguments are known there) stays there, and prints the name that the set-up
//! is given. What stands below the instance of the simulator and is known where the
//! module is compiled follows the name: the instances of modules inside the module, the
//! analog function and the named blocks around the task (see [`levels`]).
//!
//! Each call of the mock simulator has its own handle (`hm`, `hi`, `he`) and its own string
//! parameters; what the library logs is compared with texts that are written by hand.
//! Every module is compiled without `-s`, with it and with `-O 0`.

use std::ffi::{c_char, CStr, CString};
use std::ptr;

use libc::c_void;
use mini_harness::Result;

use crate::file_tasks::{find, load, module, report, same, MODES};
use crate::load::{
    record_files, record_log, take_files, take_log, EvalFlags, EvalRetFlags, FileCall, LogMessage,
    OsdiDescriptor, OsdiInitInfo, OsdiInstance, OsdiModel, OsdiSimInfo, OsdiSimParas,
    INIT_HIDDEN_STATE, LOG_LVL_DEBUG, LOG_LVL_DISPLAY, LOG_LVL_ERR, LOG_LVL_FATAL, LOG_LVL_INFO,
    LOG_LVL_WARN,
};
use crate::mock_sim::MockSimulation;

pub mod levels;

/// The string simulation parameters of one call, name and value: `None` for a simulator
/// that passes null pointers for both lists
pub(crate) type Strs<'a> = Option<&'a [(&'a str, &'a str)]>;

/// No string parameter: the two lists have their end and nothing else
const NO_STRS: Strs<'static> = Some(&[]);

/// The string parameters `strs`
pub(crate) fn named<'a>(strs: &'a [(&'a str, &'a str)]) -> Strs<'a> {
    Some(strs)
}

/// The simulation parameters of one call: no real parameter, and the string parameters
/// `strs`. The lists end with a null pointer.
pub(crate) struct Paras {
    _owned: Vec<CString>,
    names: Vec<*mut c_char>,
    vals: Vec<*mut c_char>,
    end: *mut c_char,
    given: bool,
}

impl Paras {
    pub(crate) fn new(strs: Strs) -> Paras {
        let mut paras = Paras {
            _owned: Vec::new(),
            names: Vec::new(),
            vals: Vec::new(),
            end: ptr::null_mut(),
            given: strs.is_some(),
        };
        for (name, val) in strs.unwrap_or(&[]) {
            for (text, list) in [(name, &mut paras.names), (val, &mut paras.vals)] {
                let text = CString::new(*text).unwrap();
                list.push(text.as_ptr() as *mut c_char);
                paras._owned.push(text);
            }
        }
        paras.names.push(ptr::null_mut());
        paras.vals.push(ptr::null_mut());
        paras
    }

    pub(crate) fn raw(&mut self) -> OsdiSimParas {
        let (names_str, vals_str) = if self.given {
            (self.names.as_mut_ptr(), self.vals.as_mut_ptr())
        } else {
            (ptr::null_mut(), ptr::null_mut())
        };
        OsdiSimParas { names: &mut self.end, vals: ptr::null_mut(), names_str, vals_str }
    }
}

pub(crate) fn handle(name: &CStr) -> *mut c_void {
    name.as_ptr() as *mut c_void
}

/// `setup_model` with the handle `hm` and the string parameters `strs`
pub(crate) fn setup_model(model: &OsdiModel, strs: Strs) -> Result<()> {
    let mut paras = Paras::new(strs);
    let mut raw = paras.raw();
    let mut res = OsdiInitInfo { flags: 0, num_errors: 0, errors: ptr::null_mut(), entity_seed: 0 };
    model.descriptor.setup_model(handle(c"hm"), model.data, &mut raw, &mut res);
    Ok(model.descriptor.check_init_result(res)?)
}

/// `setup_instance` with the handle `hi` and the string parameters `strs`
pub(crate) fn setup_instance(instance: &OsdiInstance, model: &OsdiModel, strs: Strs) -> Result<()> {
    let desc = instance.descriptor;
    let mut paras = Paras::new(strs);
    let mut raw = paras.raw();
    let mut res = OsdiInitInfo {
        flags: INIT_HIDDEN_STATE,
        num_errors: 0,
        errors: ptr::null_mut(),
        entity_seed: instance.entity_seed,
    };
    desc.setup_instance(
        handle(c"hi"),
        instance.data,
        model.data,
        300.0,
        desc.num_terminals,
        &mut raw,
        &mut res,
    );
    Ok(desc.check_init_result(res)?)
}

/// The simulation of an instance that is set up
pub(crate) fn simulation(instance: &OsdiInstance) -> MockSimulation {
    let terminals = instance.descriptor.num_terminals;
    instance.mock_nodes(terminals, instance.collapse_nodes(terminals))
}

/// `eval` with the handle `with`, the string parameters `strs` and `volts` at `p`
fn eval(
    instance: &OsdiInstance,
    model: &OsdiModel,
    sim: &mut MockSimulation,
    with: &CStr,
    strs: Strs,
    volts: f64,
) -> EvalRetFlags {
    sim.clear();
    sim.set_voltage("p", volts);
    let mut paras = Paras::new(strs);
    let flags = EvalFlags::ANALYSIS_TRAN
        | EvalFlags::CALC_OP
        | EvalFlags::CALC_RESIST_RESIDUAL
        | EvalFlags::CALC_RESIST_JACOBIAN;
    let mut info = OsdiSimInfo {
        paras: paras.raw(),
        abstime: sim.abstime,
        prev_solve: sim.solve.as_ptr() as *mut f64,
        prev_state: sim.state_1.as_mut_ptr(),
        next_state: sim.state_2.as_mut_ptr(),
        flags: flags.bits(),
        dt: sim.dt,
    };
    let ret = instance.descriptor.eval(handle(with), instance.data, model.data, &mut info);
    EvalRetFlags::from_bits(ret).unwrap()
}

/// What the calls of one instance logged
#[derive(Debug, Default)]
struct Ran {
    /// `setup_model`
    model: Vec<LogMessage>,
    /// `setup_instance`
    instance: Vec<LogMessage>,
    /// Each `eval`, and what it returned
    evals: Vec<Vec<LogMessage>>,
    rets: Vec<EvalRetFlags>,
}

/// Sets a model and an instance of `desc` up and evaluates the instance at each of `volts`
/// (handle `he`). `strs` are the string parameters of `setup_model`, of `setup_instance`
/// and of every `eval`. `params` gives the model its parameters.
fn run(
    desc: &'static OsdiDescriptor,
    strs: [Strs; 3],
    volts: &[f64],
    params: &dyn Fn(&OsdiModel),
) -> Result<Ran> {
    let mut ran = Ran::default();
    let model = desc.new_model();
    params(&model);
    record_log();
    let done = setup_model(&model, strs[0]);
    ran.model = take_log();
    done?;
    let instance = model.new_instance();
    record_log();
    let done = setup_instance(&instance, &model, strs[1]);
    ran.instance = take_log();
    done?;
    let mut sim = simulation(&instance);
    for &volts in volts {
        record_log();
        ran.rets.push(eval(&instance, &model, &mut sim, c"he", strs[2], volts));
        ran.evals.push(take_log());
    }
    Ok(ran)
}

fn no_params(_: &OsdiModel) {}

/// A message with the handle `handle` and the level `lvl`
fn said(handle: &str, lvl: u32, msg: &str) -> LogMessage {
    LogMessage { handle: handle.to_owned(), lvl, msg: msg.to_owned() }
}

/// The messages of `$strobe` with the handle `handle`
fn shown(handle: &str, texts: &[&str]) -> Vec<LogMessage> {
    texts.iter().map(|text| said(handle, LOG_LVL_DISPLAY, text)).collect()
}

const NONE: EvalRetFlags = EvalRetFlags::empty();

/// `$strobe("%m|%M")`, which the set-up of the instance runs, and the same with a voltage,
/// which every evaluation runs: the name is the `instance` string of the call. The name of
/// the module where the simulator passes no such string (no string at all, null pointers
/// for the lists, other strings, names that only begin like it or are longer) or an empty
/// one. A `%` in the name stays; the first of two `instance` strings is the name.
pub fn names() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    let text = module(
        "pm_plain",
        "    analog begin\n        $strobe(\"%m|%M\");\n        $strobe(\"%m|%M v=%g\", V(p, \
         n));\n        I(p, n) <+ V(p, n);\n    end\n",
    );
    let long = "n.".repeat(150) + "n1";
    let long_strs = [("instance", long.as_str())];
    // the string parameters of the set-up of the instance and of the evaluations, and the
    // name that is printed
    let cases: Vec<(Strs, &str)> = vec![
        (named(&[("instance", "x1.n1")]), "x1.n1"),
        (NO_STRS, "pm_plain"),
        (None, "pm_plain"),
        (named(&[("instance", "")]), "pm_plain"),
        (named(&[("instance", "a%db%%c")]), "a%db%%c"),
        (named(&[("module", "zzz"), ("path", "yyy")]), "pm_plain"),
        // the six strings of ngspice
        (
            named(&[
                ("analysis_name", "op1"),
                ("analysis_type", "dc"),
                ("cwd", "/tmp"),
                ("module", "pm_plain"),
                ("instance", "n.x2.x1.n1"),
                ("path", "n.x2.x1.n1"),
            ]),
            "n.x2.x1.n1",
        ),
        (
            named(&[("inst", "no"), ("instances", "no"), ("Instance", "no"), ("instance ", "no")]),
            "pm_plain",
        ),
        (named(&[("instances", "no"), ("instance", "yes"), ("instance", "later")]), "yes"),
        (named(&[("instance", "x 1\t[2] \u{b5}")]), "x 1\t[2] \u{b5}"),
        (named(&long_strs), &long),
    ];
    let (mut wrong, mut count) = (Vec::new(), 0);
    for (mode, (flag, ..)) in MODES.into_iter().enumerate() {
        let (libs, _) = load("pm_names", &text, mode)?;
        let desc = find(libs, "pm_plain")?;
        for (at, (strs, name)) in cases.iter().enumerate() {
            let ran = run(desc, [NO_STRS, *strs, *strs], &[0.25, 0.75], &no_params)?;
            let what = format!("pm_plain{flag}, case {at}");
            same(&format!("{what}: setup_model"), &ran.model, &Vec::new(), &mut wrong);
            let hand = shown("hi", &[&format!("{name}|{name}\n")]);
            same(&format!("{what}: setup_instance"), &ran.instance, &hand, &mut wrong);
            let hand = vec![
                shown("he", &[&format!("{name}|{name} v=0.25\n")]),
                shown("he", &[&format!("{name}|{name} v=0.75\n")]),
            ];
            same(&format!("{what}: the evaluations"), &ran.evals, &hand, &mut wrong);
            same(&format!("{what}: returned"), &ran.rets, &vec![NONE, NONE], &mut wrong);
            count += 4;
        }
    }
    report(&wrong, count);
    Ok(())
}

/// A module whose escaped name has `%` in it: the name is printed as it is, and the rest
/// of the text is not lost. So is the name of an instance beside it.
pub fn escaped() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    let text = "module \\pc%d_100%% (p, n);\n    inout p, n;\n    electrical p, n;\n    analog \
                begin\n        $strobe(\"c7 [%m] v=%g\", V(p, n));\n        $strobe(\"set-up [%M] \
                end\");\n        I(p, n) <+ 1e-3 * V(p, n);\n    end\nendmodule\n";
    let (mut wrong, mut count) = (Vec::new(), 0);
    for (mode, (flag, ..)) in MODES.into_iter().enumerate() {
        let (libs, _) = load("pm_escaped", text, mode)?;
        let desc = find(libs, "pc%d_100%%")?;
        for (strs, name) in [
            (NO_STRS, "pc%d_100%%"),
            (named(&[("instance", "n%s1")]), "n%s1"),
            (None, "pc%d_100%%"),
        ] {
            let ran = run(desc, [NO_STRS, strs, strs], &[0.25], &no_params)?;
            let what = format!("pc%d_100%%{flag}, {strs:?}");
            let hand = shown("hi", &[&format!("set-up [{name}] end\n")]);
            same(&format!("{what}: setup_instance"), &ran.instance, &hand, &mut wrong);
            let hand = vec![shown("he", &[&format!("c7 [{name}] v=0.25\n")])];
            same(&format!("{what}: the evaluation"), &ran.evals, &hand, &mut wrong);
            count += 2;
        }
    }
    report(&wrong, count);
    Ok(())
}

/// Two instances of one module with their own `instance` strings, evaluated in turn: each
/// prints its own. And each call reads its own string: the set-up of an instance prints
/// the name it is given, an evaluation the one it is given, also another one than the
/// evaluation before.
pub fn instances() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    let text = module(
        "pm_two",
        "    analog begin\n        $strobe(\"%m|%M\");\n        $strobe(\"%m|%M v=%g\", V(p, \
         n));\n        I(p, n) <+ V(p, n);\n    end\n",
    );
    let (mut wrong, mut count) = (Vec::new(), 0);
    for (mode, (flag, ..)) in MODES.into_iter().enumerate() {
        let (libs, _) = load("pm_instances", &text, mode)?;
        let desc = find(libs, "pm_two")?;
        let model = desc.new_model();
        setup_model(&model, NO_STRS)?;
        let (first, second) = (model.new_instance(), model.new_instance());
        record_log();
        setup_instance(&first, &model, named(&[("instance", "x1.n1")]))?;
        setup_instance(&second, &model, named(&[("instance", "x2.n1")]))?;
        let found = take_log();
        let hand = shown("hi", &["x1.n1|x1.n1\n", "x2.n1|x2.n1\n"]);
        same(&format!("pm_two{flag}: the set-ups"), &found, &hand, &mut wrong);

        let (mut sim1, mut sim2) = (simulation(&first), simulation(&second));
        record_log();
        eval(&first, &model, &mut sim1, c"h1", named(&[("instance", "x1.n1")]), 0.25);
        eval(&second, &model, &mut sim2, c"h2", named(&[("instance", "x2.n1")]), 0.5);
        eval(&first, &model, &mut sim1, c"h1", named(&[("instance", "x1.n1")]), 0.75);
        // the name of the call, not one that an earlier call left
        eval(&second, &model, &mut sim2, c"h2", named(&[("instance", "other")]), 1.0);
        eval(&second, &model, &mut sim2, c"h2", NO_STRS, 2.0);
        eval(&first, &model, &mut sim1, c"h1", named(&[("instance", "")]), 3.0);
        let found = take_log();
        let hand = [
            shown("h1", &["x1.n1|x1.n1 v=0.25\n"]),
            shown("h2", &["x2.n1|x2.n1 v=0.5\n"]),
            shown("h1", &["x1.n1|x1.n1 v=0.75\n"]),
            shown("h2", &["other|other v=1\n"]),
            shown("h2", &["pm_two|pm_two v=2\n"]),
            shown("h1", &["pm_two|pm_two v=3\n"]),
        ]
        .concat();
        same(&format!("pm_two{flag}: the evaluations"), &found, &hand, &mut wrong);
        count += 2;
    }
    report(&wrong, count);
    Ok(())
}

/// `%m` in the text of a file task (`$fdisplay`, `$fwrite`, `$fdebug`, `$fstrobe`,
/// `$fmonitor`): the text of `osdi_fwrite` has the name, and it is the text that the
/// display task with the same arguments gives in the same run. The descriptor has one bit,
/// several bits or bit 31. `%m` in the name of the file of `$fopen` is not expanded.
pub fn file_tasks() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    let text = module(
        "pm_files",
        "    integer fd;\n    analog begin\n        fd = $fopen(\"lit %m.txt\");\n        \
         $fdisplay(fd, \"d [%m] v=%g\", V(p, n));\n        $fwrite(fd, \"w [%M]\");\n        \
         $fdebug(fd, \"g [%m|%M] %d\", 7);\n        $fstrobe(fd, \"s %m\");\n        \
         $fmonitor(fd, \"%m m\");\n        $strobe(\"d [%m] v=%g\", V(p, n));\n        \
         $write(\"w [%M]\");\n        $debug(\"g [%m|%M] %d\", 7);\n        I(p, n) <+ V(p, \
         n);\n    end\n",
    );
    let (mut wrong, mut count) = (Vec::new(), 0);
    for (mode, (flag, ..)) in MODES.into_iter().enumerate() {
        let (libs, _) = load("pm_files", &text, mode)?;
        let desc = find(libs, "pm_files")?;
        for (strs, name) in [(named(&[("instance", "x1.n1")]), "x1.n1"), (NO_STRS, "pm_files")] {
            for fd in [1u32, 0x16, 0x8000_0003] {
                record_files(&[fd]);
                let ran = run(desc, [NO_STRS, strs, strs], &[0.25], &no_params);
                let calls = take_files();
                let ran = ran?;
                let what = format!("pm_files{flag}, {name}, {fd:#x}");
                let write = |text: String, lvl: u32| FileCall::Write {
                    handle: "he".to_owned(),
                    descriptor: fd,
                    text,
                    lvl,
                };
                let texts = [
                    format!("d [{name}] v=0.25\n"),
                    format!("w [{name}]"),
                    format!("g [{name}|{name}] 7\n"),
                ];
                let hand = vec![
                    FileCall::Open {
                        handle: "he".to_owned(),
                        name: "lit %m.txt".to_owned(),
                        ty: None,
                        returned: fd,
                    },
                    write(texts[0].clone(), LOG_LVL_DISPLAY),
                    write(texts[1].clone(), LOG_LVL_DISPLAY),
                    write(texts[2].clone(), LOG_LVL_DEBUG),
                    write(format!("s {name}\n"), LOG_LVL_DISPLAY),
                    write(format!("{name} m\n"), LOG_LVL_DISPLAY),
                ];
                same(&format!("{what}: the calls"), &calls, &hand, &mut wrong);
                // the display tasks: the set-up of the instance runs those without a voltage
                let hand = vec![
                    said("hi", LOG_LVL_DISPLAY, &texts[1]),
                    said("hi", LOG_LVL_DEBUG, &texts[2]),
                ];
                same(&format!("{what}: setup_instance"), &ran.instance, &hand, &mut wrong);
                let hand = vec![shown("he", &[&texts[0]])];
                same(&format!("{what}: the evaluation"), &ran.evals, &hand, &mut wrong);
                // the texts of the display tasks are the first three of the file
                let displayed: Vec<&str> = [&ran.evals[0], &ran.instance]
                    .iter()
                    .flat_map(|log| log.iter())
                    .map(|it| it.msg.as_str())
                    .collect();
                let written: Vec<&str> = calls
                    .iter()
                    .filter_map(|call| match call {
                        FileCall::Write { text, .. } => Some(text.as_str()),
                        _ => None,
                    })
                    .take(3)
                    .collect();
                same(&format!("{what}: display and file texts"), &displayed, &written, &mut wrong);
                count += 4;
            }
        }
    }
    report(&wrong, count);
    Ok(())
}

/// A task with `%m` whose other arguments are parameters runs in the set-up of the
/// instance, once for each set-up, with the name and through the handle that the set-up is
/// given, and an evaluation logs nothing of it: the name does not depend on the operating
/// point. The same task with a voltage among its arguments logs in every evaluation. With a
/// real parameter of 1e-30, 1 and 1e30, an integer and a string.
pub fn setup() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    let text = module(
        "pm_setup",
        "    parameter real g = 1.0;\n    parameter integer k = 3;\n    parameter string tag = \
         \"abc\";\n    analog begin\n        $strobe(\"%m: g=%g k=%d tag=%s\", g, k, tag);\n        \
         $strobe(\"%m: g=%g v=%g\", g, V(p, n));\n        I(p, n) <+ g * V(p, n);\n    end\n",
    );
    let strs: [Strs; 3] = [
        named(&[("instance", "")]),
        named(&[("instance", "S.n1")]),
        named(&[("instance", "E.n1")]),
    ];
    let (mut wrong, mut count) = (Vec::new(), 0);
    for (mode, (flag, ..)) in MODES.into_iter().enumerate() {
        let (libs, _) = load("pm_setup", &text, mode)?;
        let desc = find(libs, "pm_setup")?;
        for (g, shown_g) in [(1e-30, "1e-30"), (1.0, "1"), (1e30, "1e+30")] {
            let given = |model: &OsdiModel| model.set_real_param(desc.param_id("g"), g);
            let ran = run(desc, strs, &[0.25, 0.75], &given)?;
            let what = format!("pm_setup{flag}, g={shown_g}");
            same(&format!("{what}: setup_model"), &ran.model, &Vec::new(), &mut wrong);
            let hand = shown("hi", &[&format!("S.n1: g={shown_g} k=3 tag=abc\n")]);
            same(&format!("{what}: setup_instance"), &ran.instance, &hand, &mut wrong);
            let hand = vec![
                shown("he", &[&format!("E.n1: g={shown_g} v=0.25\n")]),
                shown("he", &[&format!("E.n1: g={shown_g} v=0.75\n")]),
            ];
            same(&format!("{what}: the evaluations"), &ran.evals, &hand, &mut wrong);
            count += 3;
        }

        // one text for each set-up of the instance, with the name of that set-up; where the
        // simulator passes no name, that of the module
        let model = desc.new_model();
        setup_model(&model, NO_STRS)?;
        let instance = model.new_instance();
        record_log();
        setup_instance(&instance, &model, named(&[("instance", "first")]))?;
        setup_instance(&instance, &model, named(&[("instance", "second")]))?;
        setup_instance(&instance, &model, NO_STRS)?;
        let found = take_log();
        let hand = shown(
            "hi",
            &[
                "first: g=1 k=3 tag=abc\n",
                "second: g=1 k=3 tag=abc\n",
                "pm_setup: g=1 k=3 tag=abc\n",
            ],
        );
        same(&format!("pm_setup{flag}: three set-ups"), &found, &hand, &mut wrong);
        count += 1;
    }
    report(&wrong, count);
    Ok(())
}

/// An analog function with `%m` that the default value of a parameter calls. The default
/// of a parameter of the model is worked out by `setup_model`, where there is no instance:
/// the name of the module. That of a parameter of the instance is worked out by
/// `setup_instance`: the name of the instance. The name of the function follows either.
pub fn defaults() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    let text = module(
        "pm_def",
        "    analog function real f;\n        input x;\n        real x;\n        begin\n            \
         $strobe(\"fn [%m] x=%g\", x);\n            f = 2.0 * x;\n        end\n    endfunction\n    \
         parameter real q = f(1.5);\n    (* type = \"instance\" *) parameter real r = f(2.5);\n    \
         parameter real g = 1e-3;\n    analog begin\n        $strobe(\"const [%m|%M]\");\n        \
         $strobe(\"par [%m] g=%g\", g);\n        $strobe(\"volt [%M] v=%g\", V(p, n));\n        \
         I(p, n) <+ g * q * r * V(p, n);\n    end\n",
    );
    // the strings of setup_model, of setup_instance and of the evaluation, and the names
    // that the three print
    let cases: [([Strs; 3], [&str; 3]); 4] = [
        (
            [
                named(&[("instance", "")]),
                named(&[("instance", "S.n1")]),
                named(&[("instance", "E.n1")]),
            ],
            ["pm_def", "S.n1", "E.n1"],
        ),
        (
            [NO_STRS, named(&[("instance", "n.x1.n1")]), named(&[("instance", "n.x1.n1")])],
            ["pm_def", "n.x1.n1", "n.x1.n1"],
        ),
        ([None, named(&[("instance", "S")]), NO_STRS], ["pm_def", "S", "pm_def"]),
        ([NO_STRS, NO_STRS, NO_STRS], ["pm_def", "pm_def", "pm_def"]),
    ];
    let (mut wrong, mut count) = (Vec::new(), 0);
    for (mode, (flag, ..)) in MODES.into_iter().enumerate() {
        let (libs, _) = load("pm_defaults", &text, mode)?;
        let desc = find(libs, "pm_def")?;
        for (at, (strs, [of_model, of_instance, of_eval])) in cases.iter().enumerate() {
            let ran = run(desc, *strs, &[0.25], &no_params)?;
            let what = format!("pm_def{flag}, case {at}");
            let hand = shown("hm", &[&format!("fn [{of_model}.f] x=1.5\n")]);
            same(&format!("{what}: setup_model"), &ran.model, &hand, &mut wrong);
            let hand = shown(
                "hi",
                &[
                    &format!("fn [{of_instance}.f] x=2.5\n"),
                    &format!("const [{of_instance}|{of_instance}]\n"),
                    &format!("par [{of_instance}] g=0.001\n"),
                ],
            );
            same(&format!("{what}: setup_instance"), &ran.instance, &hand, &mut wrong);
            let hand = vec![shown("he", &[&format!("volt [{of_eval}] v=0.25\n")])];
            same(&format!("{what}: the evaluation"), &ran.evals, &hand, &mut wrong);
            count += 3;
        }
    }
    report(&wrong, count);
    Ok(())
}

/// A simulator that passes a null pointer for the simulation parameters of `setup_model`
/// and of `setup_instance` (a module without `$simparam` never read them there): the name
/// of the module, as where the string is missing.
pub fn no_paras() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    let text = module(
        "pm_nopar",
        "    analog function real f;\n        input x;\n        real x;\n        begin\n            \
         $strobe(\"fn [%m] x=%g\", x);\n            f = 2.0 * x;\n        end\n    endfunction\n    \
         parameter real q = f(1.5);\n    parameter real g = 1e-3;\n    analog begin\n        \
         $strobe(\"par [%m] g=%g\", g);\n        I(p, n) <+ g * q * V(p, n);\n    end\n",
    );
    let (mut wrong, mut count) = (Vec::new(), 0);
    for (mode, (flag, ..)) in MODES.into_iter().enumerate() {
        let (libs, _) = load("pm_no_paras", &text, mode)?;
        let desc = find(libs, "pm_nopar")?;
        let model = desc.new_model();
        let mut res =
            OsdiInitInfo { flags: 0, num_errors: 0, errors: ptr::null_mut(), entity_seed: 0 };
        record_log();
        desc.setup_model(handle(c"hm"), model.data, ptr::null_mut(), &mut res);
        let found = take_log();
        desc.check_init_result(res)?;
        let hand = shown("hm", &["fn [pm_nopar.f] x=1.5\n"]);
        same(&format!("pm_nopar{flag}: setup_model"), &found, &hand, &mut wrong);

        let instance = model.new_instance();
        let mut res = OsdiInitInfo {
            flags: INIT_HIDDEN_STATE,
            num_errors: 0,
            errors: ptr::null_mut(),
            entity_seed: instance.entity_seed,
        };
        record_log();
        desc.setup_instance(
            handle(c"hi"),
            instance.data,
            model.data,
            300.0,
            desc.num_terminals,
            ptr::null_mut(),
            &mut res,
        );
        let found = take_log();
        desc.check_init_result(res)?;
        let hand = shown("hi", &["par [pm_nopar] g=0.001\n"]);
        same(&format!("pm_nopar{flag}: setup_instance"), &found, &hand, &mut wrong);
        count += 2;
    }
    report(&wrong, count);
    Ok(())
}

/// `%m` in a named block, in an analog function and in a module that the module
/// instantiates one, two and three levels down: the name of the instance of the simulator
/// (the name of the module that the simulator instantiates where it passes none), and
/// behind it the instances, the function and the blocks down to the task.
pub fn places() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    let text = module(
        "pm_leaf",
        "    parameter integer id = 1;\n    analog begin\n        $strobe(\"leaf %d [%m] v=%g\", \
         id, V(p, n));\n        I(p, n) <+ V(p, n);\n    end\n",
    ) + &module(
        "pm_named",
        "    analog begin\n        begin : blk\n            integer t;\n            t = 5;\n            \
         $strobe(\"blk %d [%m] v=%g\", t, V(p, n));\n            begin : inner\n                \
         $strobe(\"inner [%M] v=%g\", V(p, n));\n            end\n        end\n        I(p, n) <+ \
         V(p, n);\n    end\n",
    ) + &module(
        "pm_function",
        "    analog function real logged;\n        input x;\n        real x;\n        begin\n            \
         $strobe(\"fn [%m] x=%g\", x);\n            logged = 2.0 * x;\n        end\n    \
         endfunction\n    real y;\n    analog begin\n        y = logged(V(p, n)) + logged(2.0 * \
         V(p, n));\n        I(p, n) <+ y;\n    end\n",
    ) + &module("pm_one", "    pm_leaf #(.id(11)) x1(p, n);\n")
        + &module(
            "pm_mid",
            "    parameter integer h = 20;\n    pm_leaf #(.id(h + 1)) x1(p, n);\n    pm_leaf \
             #(.id(h + 2)) x2(p, n);\n",
        )
        + &module("pm_down2", "    pm_mid #(.h(30)) y1(p, n);\n")
        + &module("pm_down3", "    pm_down2 z1(p, n);\n    pm_one z2(p, n);\n");
    // the module and its texts at 0.25 V, with NAME for the name
    let rows: [(&str, &[&str]); 7] = [
        ("pm_leaf", &["leaf 1 [NAME] v=0.25\n"]),
        ("pm_named", &["blk 5 [NAME.blk] v=0.25\n", "inner [NAME.blk.inner] v=0.25\n"]),
        ("pm_function", &["fn [NAME.logged] x=0.25\n", "fn [NAME.logged] x=0.5\n"]),
        ("pm_one", &["leaf 11 [NAME.x1] v=0.25\n"]),
        ("pm_mid", &["leaf 21 [NAME.x1] v=0.25\n", "leaf 22 [NAME.x2] v=0.25\n"]),
        ("pm_down2", &["leaf 31 [NAME.y1.x1] v=0.25\n", "leaf 32 [NAME.y1.x2] v=0.25\n"]),
        (
            "pm_down3",
            &[
                "leaf 31 [NAME.z1.y1.x1] v=0.25\n",
                "leaf 32 [NAME.z1.y1.x2] v=0.25\n",
                "leaf 11 [NAME.z2.x1] v=0.25\n",
            ],
        ),
    ];
    let (mut wrong, mut count) = (Vec::new(), 0);
    for (mode, (flag, ..)) in MODES.into_iter().enumerate() {
        let (libs, _) = load("pm_places", &text, mode)?;
        for (name, texts) in rows {
            let desc = find(libs, name)?;
            for (strs, printed) in [(named(&[("instance", "n.x1.n1")]), "n.x1.n1"), (NO_STRS, name)]
            {
                let ran = run(desc, [NO_STRS, strs, strs], &[0.25], &no_params)?;
                let texts: Vec<String> =
                    texts.iter().map(|text| text.replace("NAME", printed)).collect();
                let texts: Vec<&str> = texts.iter().map(String::as_str).collect();
                let what = format!("{name}{flag}, {printed}");
                same(&format!("{what}: the set-up"), &ran.instance, &Vec::new(), &mut wrong);
                same(
                    &format!("{what}: the evaluation"),
                    &ran.evals,
                    &vec![shown("he", &texts)],
                    &mut wrong,
                );
                count += 2;
            }
        }
    }
    report(&wrong, count);
    Ok(())
}

/// `$simparam$str("instance")` beside `%m`: with the string both are the name. Without it
/// `$simparam$str` is the error that it was (the evaluation returns the fatal flag and logs
/// the unknown name) and `%m` is the name of the module; a module with `%m` alone returns
/// no flag and logs nothing but its text. A task with `$simparam$str` runs in every
/// evaluation as before, one with `%m` alone in the set-up.
pub fn beside_simparam_str() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    let text = module(
        "pm_both",
        "    analog begin\n        $strobe(\"both [%m] [%s] v=%g\", $simparam$str(\"instance\"), \
         V(p, n));\n        I(p, n) <+ V(p, n);\n    end\n",
    ) + &module(
        "pm_both_const",
        "    analog begin\n        $strobe(\"c [%m] [%s]\", $simparam$str(\"instance\"));\n        \
         I(p, n) <+ V(p, n);\n    end\n",
    ) + &module(
        "pm_only",
        "    analog begin\n        $strobe(\"only [%m] v=%g\", V(p, n));\n        $strobe(\"once \
         [%m]\");\n        I(p, n) <+ V(p, n);\n    end\n",
    );
    let given: Strs = named(&[("instance", "x1.n1")]);
    let fatal = EvalRetFlags::EVAL_RET_FLAG_FATAL;
    let unknown = said("he", LOG_LVL_FATAL, "unknown $simparam_strinstance");
    // the module, with the string: the set-up and the evaluation; without it: the set-up,
    // the evaluation and what it returns
    type Row<'a> = (&'a str, [Vec<LogMessage>; 2], [Vec<LogMessage>; 2], EvalRetFlags);
    let rows: Vec<Row> = vec![
        (
            "pm_both",
            [Vec::new(), shown("he", &["both [x1.n1] [x1.n1] v=0.25\n"])],
            [
                Vec::new(),
                [vec![unknown.clone()], shown("he", &["both [pm_both] [\u{fffd}] v=0.25\n"])]
                    .concat(),
            ],
            fatal,
        ),
        (
            "pm_both_const",
            [Vec::new(), shown("he", &["c [x1.n1] [x1.n1]\n"])],
            [
                Vec::new(),
                [vec![unknown.clone()], shown("he", &["c [pm_both_const] [\u{fffd}]\n"])].concat(),
            ],
            fatal,
        ),
        (
            "pm_only",
            [shown("hi", &["once [x1.n1]\n"]), shown("he", &["only [x1.n1] v=0.25\n"])],
            [shown("hi", &["once [pm_only]\n"]), shown("he", &["only [pm_only] v=0.25\n"])],
            NONE,
        ),
    ];
    let (mut wrong, mut count) = (Vec::new(), 0);
    for (mode, (flag, ..)) in MODES.into_iter().enumerate() {
        let (libs, _) = load("pm_both", &text, mode)?;
        for (name, with, without, returned) in &rows {
            let desc = find(libs, name)?;
            let ran = run(desc, [NO_STRS, given, given], &[0.25], &no_params)?;
            let what = format!("{name}{flag}, with the string");
            same(&format!("{what}: the set-up"), &ran.instance, &with[0], &mut wrong);
            same(
                &format!("{what}: the evaluation"),
                &ran.evals,
                &vec![with[1].clone()],
                &mut wrong,
            );
            same(&format!("{what}: returned"), &ran.rets, &vec![NONE], &mut wrong);

            let ran = run(desc, [NO_STRS, NO_STRS, NO_STRS], &[0.25], &no_params)?;
            let what = format!("{name}{flag}, without the string");
            same(&format!("{what}: the set-up"), &ran.instance, &without[0], &mut wrong);
            same(
                &format!("{what}: the evaluation"),
                &ran.evals,
                &vec![without[1].clone()],
                &mut wrong,
            );
            same(&format!("{what}: returned"), &ran.rets, &vec![*returned], &mut wrong);
            count += 6;
        }
    }
    report(&wrong, count);
    Ok(())
}

/// A task with `%m` once, 8 times and 64 times in one module, with a voltage (every
/// evaluation) and without (the set-up): each is a text with the name, in the order of the
/// statements.
pub fn counts() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    let sizes = [1usize, 8, 64];
    let mut text = String::new();
    for n in sizes {
        let stmts: String = (0..n)
            .map(|k| {
                format!(
                    "        $strobe(\"line %d of %s [%m] v=%g\", {k}, \"{n}\", V(p, n));\n        \
                     $strobe(\"c %d [%M]\", {k});\n"
                )
            })
            .collect();
        text += &module(
            &format!("pm_count{n}"),
            &format!("    analog begin\n{stmts}        I(p, n) <+ V(p, n);\n    end\n"),
        );
    }
    let strs: [Strs; 3] = [NO_STRS, named(&[("instance", "S.n1")]), named(&[("instance", "E.n1")])];
    let (mut wrong, mut count) = (Vec::new(), 0);
    for (mode, (flag, ..)) in MODES.into_iter().enumerate() {
        let (libs, _) = load("pm_counts", &text, mode)?;
        for n in sizes {
            let desc = find(libs, &format!("pm_count{n}"))?;
            let ran = run(desc, strs, &[0.25, 0.75], &no_params)?;
            let lines = |v: &str| -> Vec<LogMessage> {
                (0..n)
                    .map(|k| {
                        said("he", LOG_LVL_DISPLAY, &format!("line {k} of {n} [E.n1] v={v}\n"))
                    })
                    .collect()
            };
            let consts: Vec<LogMessage> =
                (0..n).map(|k| said("hi", LOG_LVL_DISPLAY, &format!("c {k} [S.n1]\n"))).collect();
            let what = format!("pm_count{n}{flag}");
            same(&format!("{what}: the set-up"), &ran.instance, &consts, &mut wrong);
            same(
                &format!("{what}: the evaluations"),
                &ran.evals,
                &vec![lines("0.25"), lines("0.75")],
                &mut wrong,
            );
            count += 2;
        }
    }
    report(&wrong, count);
    Ok(())
}

/// Every display task with `%m`, each with its level, and `$fatal`, which also ends the
/// evaluation with the fatal flag.
pub fn kinds() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    let text = module(
        "pm_kinds",
        "    analog begin\n        $display(\"display %m v=%g\", V(p, n));\n        \
         $write(\"write %m v=%g\", V(p, n));\n        $strobe(\"strobe %m v=%g\", V(p, n));\n        \
         $monitor(\"monitor %m v=%g\", V(p, n));\n        $debug(\"debug %m v=%g\", V(p, n));\n        \
         $info(\"info %m v=%g\", V(p, n));\n        $warning(\"warning %m v=%g\", V(p, n));\n        \
         $error(\"error %m v=%g\", V(p, n));\n        I(p, n) <+ V(p, n);\n    end\n",
    ) + &module(
        "pm_fatal",
        "    analog begin\n        if (V(p, n) > 0.5)\n            $fatal(0, \"fatal %m v=%g\", V(p, \
         n));\n        I(p, n) <+ V(p, n);\n    end\n",
    );
    let (mut wrong, mut count) = (Vec::new(), 0);
    for (mode, (flag, ..)) in MODES.into_iter().enumerate() {
        let (libs, _) = load("pm_kinds", &text, mode)?;
        for (strs, name) in [(named(&[("instance", "x1")]), "x1"), (NO_STRS, "MODULE")] {
            let desc = find(libs, "pm_kinds")?;
            let name_of =
                |module: &str| if name == "MODULE" { module.to_owned() } else { name.to_owned() };
            let ran = run(desc, [NO_STRS, strs, strs], &[0.25], &no_params)?;
            let printed = name_of("pm_kinds");
            let hand = vec![vec![
                said("he", LOG_LVL_DISPLAY, &format!("display {printed} v=0.25\n")),
                said("he", LOG_LVL_DISPLAY, &format!("write {printed} v=0.25")),
                said("he", LOG_LVL_DISPLAY, &format!("strobe {printed} v=0.25\n")),
                said("he", LOG_LVL_DISPLAY, &format!("monitor {printed} v=0.25\n")),
                said("he", LOG_LVL_DEBUG, &format!("debug {printed} v=0.25\n")),
                said("he", LOG_LVL_INFO, &format!("info {printed} v=0.25\n")),
                said("he", LOG_LVL_WARN, &format!("warning {printed} v=0.25\n")),
                said("he", LOG_LVL_ERR, &format!("error {printed} v=0.25\n")),
            ]];
            same(
                &format!("pm_kinds{flag}, {printed}: the evaluation"),
                &ran.evals,
                &hand,
                &mut wrong,
            );
            same(
                &format!("pm_kinds{flag}, {printed}: returned"),
                &ran.rets,
                &vec![NONE],
                &mut wrong,
            );

            let desc = find(libs, "pm_fatal")?;
            let ran = run(desc, [NO_STRS, strs, strs], &[0.25, 0.75], &no_params)?;
            let printed = name_of("pm_fatal");
            let hand = vec![
                Vec::new(),
                vec![said("he", LOG_LVL_FATAL, &format!("fatal {printed} v=0.75\n"))],
            ];
            same(
                &format!("pm_fatal{flag}, {printed}: the evaluations"),
                &ran.evals,
                &hand,
                &mut wrong,
            );
            let hand = vec![NONE, EvalRetFlags::EVAL_RET_FLAG_FATAL];
            same(&format!("pm_fatal{flag}, {printed}: returned"), &ran.rets, &hand, &mut wrong);
            count += 4;
        }
    }
    report(&wrong, count);
    Ok(())
}

/// `%m` among the other conversions, in front of them, between them and behind them: each
/// value stays with its conversion (`%r` and `%b` have their own, `%*g` takes two
/// arguments, `%%` and `%l` none). Several format texts in one task, and values of
/// different orders of magnitude.
pub fn among_conversions() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    let text = module(
        "pm_mixed",
        "    parameter integer num = 5;\n    parameter string tag = \"abc\";\n    analog begin\n        \
         $strobe(\"%m: %d %s %r %b %*g %% %m end %M|%l\", -3, tag, 4.7e-3, num, 6, 2.5);\n        \
         $strobe(\"%d %m %g %M %s %m\", 2147483647, 1e30 * V(p, n), \"text\");\n        \
         $strobe(\"%r|%m|%b|%m|%c\", V(p, n) * 1e-6, num + 1, 65);\n        $strobe(\"a\", V(p, \
         n), \"%m b %g\", 1e-30, \"c %M\");\n        $strobe(\"%M%m%M\", V(p, n));\n        I(p, n) \
         <+ V(p, n);\n    end\n",
    );
    let (mut wrong, mut count) = (Vec::new(), 0);
    for (mode, (flag, ..)) in MODES.into_iter().enumerate() {
        let (libs, _) = load("pm_mixed", &text, mode)?;
        let desc = find(libs, "pm_mixed")?;
        for (strs, name) in [(named(&[("instance", "x1.n1")]), "x1.n1"), (NO_STRS, "pm_mixed")] {
            let ran = run(desc, [NO_STRS, strs, strs], &[0.25], &no_params)?;
            let what = format!("pm_mixed{flag}, {name}");
            let hand = shown(
                "hi",
                &[&format!("{name}: -3 abc 4.700000m 101    2.5 % {name} end {name}|__.__\n")],
            );
            same(&format!("{what}: setup_instance"), &ran.instance, &hand, &mut wrong);
            let hand = vec![shown(
                "he",
                &[
                    &format!("2147483647 {name} 2.5e+29 {name} text {name}\n"),
                    &format!("250.000000n|{name}|110|{name}|A\n"),
                    &format!("a 0.25{name} b 1e-30c {name}\n"),
                    &format!("{name}{name}{name} 0.25\n"),
                ],
            )];
            same(&format!("{what}: the evaluation"), &ran.evals, &hand, &mut wrong);
            count += 2;
        }
    }
    report(&wrong, count);
    Ok(())
}

/// A field width, a flag or a precision in front of `m` is refused, as it was
pub fn width_refused() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    let (mut wrong, mut count) = (Vec::new(), 0);
    for (mode, (flag, ..)) in MODES.into_iter().enumerate() {
        for (at, spec) in ["%5m", "%-8M", "%05m", "%.3m"].iter().enumerate() {
            let text = module(
                "pm_width",
                &format!(
                    "    analog begin\n        $strobe(\"a [{spec}] v=%g\", V(p, n));\n        I(p, \
                     n) <+ V(p, n);\n    end\n"
                ),
            );
            let refused = match load(&format!("pm_width{at}"), &text, mode) {
                Ok(_) => "compiled".to_owned(),
                Err(err) => format!("{err:?}"),
            };
            let hand = format!("Failed {{ msg: \"pm_width{at}{flag}: the file is refused\" }}");
            same(&format!("pm_width{flag}, {spec}"), &refused, &hand, &mut wrong);
            count += 1;
        }
    }
    report(&wrong, count);
    Ok(())
}
