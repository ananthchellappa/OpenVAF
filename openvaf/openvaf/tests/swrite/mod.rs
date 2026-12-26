//! `$swrite` and `$sformat`: the text of a display task as the value of a string variable
//! (Verilog-AMS 2023, 9.5.3, "Formatting data to a string").
//!
//! `$swrite(s, list)` gives `s` exactly the text that `$write(list)` prints, without a line
//! end. `$sformat(s, format, list)` reads the conversions in `format` alone, which is a
//! string literal here; a string literal among the values of `list` is a value.
//!
//! The text is a value like any other: one that follows from the parameters is made where
//! the instance is set up (and `%m` in it is the name that the set-up is given), one that
//! reads a potential in the evaluation. The library owns the memory of the texts; equal
//! texts that one part of a module makes (the set-up of the model, the set-up of the
//! instance, the evaluation) are one block of it, and nothing is freed while the library is
//! loaded. A call logs nothing and asks the simulator for nothing.
//!
//! Each module is compiled without `-s`, with it, and with `-O 0` in both ([`MODES`]). The
//! texts are written by hand, but for [`texts`] and the lists of [`nulls`], which compare
//! with what `$write` logs. What is refused is in the UI tests `swrite_args.va`,
//! `swrite_null_args.va` and `sformat_format.va`.

use std::collections::BTreeMap;
use std::ffi::{CStr, CString};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::thread;

use camino::Utf8PathBuf;
use libc::c_void;
use mini_harness::Result;
use openvaf::{CompilationTermination, LLVMCodeGenOptLevel};

use crate::compile_opts;
use crate::file_tasks::{find, module, report, same};
use crate::load::{
    load_osdi_lib, record_files, record_log, take_files, take_log, EvalFlags, EvalRetFlags,
    FileCall, OsdiDescriptor, OsdiInstance, OsdiModel, OsdiSimInfo, LOG_LVL_DISPLAY,
};
use crate::mock_sim::MockSimulation;
use crate::percent_m::{handle, named, setup_instance, setup_model, simulation, Paras};

/// Without `-s`, with it, and both with `-O 0`: what it is called, `compact`, and whether
/// the code is not optimized
pub(crate) const MODES: [(&str, bool, bool); 4] = [
    ("", true, false),
    (" (-s)", false, false),
    (" (-O 0)", true, true),
    (" (-s -O 0)", false, true),
];

/// The modules of `text`, compiled in the mode `mode` of [`MODES`] from the file of the
/// case `case` and loaded, and where the library is
pub(crate) fn load(
    case: &str,
    text: &str,
    mode: usize,
) -> Result<(&'static [OsdiDescriptor], Utf8PathBuf)> {
    let (flag, compact, unoptimized) = MODES[mode];
    let file = Utf8PathBuf::try_from(std::env::temp_dir())?
        .join(format!("openvaf_swrite_{case}_{mode}.va"));
    std::fs::write(&file, format!("`include \"disciplines.vams\"\n{text}"))?;
    let mut opts = compile_opts(&file, compact);
    if unoptimized {
        opts.opt_lvl = LLVMCodeGenOptLevel::LLVMCodeGenLevelNone;
    }
    let lib_file = match catch_unwind(AssertUnwindSafe(|| openvaf::compile(&opts))) {
        Ok(Ok(CompilationTermination::Compiled { lib_file })) => lib_file,
        Ok(Ok(CompilationTermination::FatalDiagnostic)) => {
            return Err(format!("{case}{flag}: the file is refused").into())
        }
        Ok(Err(err)) => return Err(format!("{case}{flag}: the file is refused: {err:#}").into()),
        Err(_) => return Err(format!("{case}{flag}: the compiler ends with a panic").into()),
    };
    let libs = unsafe { load_osdi_lib(&lib_file)? };
    Ok((libs, lib_file))
}

/// What the memory allocator of the process has given out, in bytes
#[cfg(all(target_os = "linux", target_env = "gnu"))]
fn allocated() -> usize {
    let info = unsafe { libc::mallinfo2() };
    info.uordblks + info.hblkhd
}

/// Whether [`allocated`] counts
const COUNTS_MEMORY: bool = cfg!(all(target_os = "linux", target_env = "gnu"));

#[cfg(not(all(target_os = "linux", target_env = "gnu")))]
fn allocated() -> usize {
    0
}

pub(crate) const NONE: EvalRetFlags = EvalRetFlags::empty();
pub(crate) const PLAIN: EvalFlags = EvalFlags::empty();

/// A model and one instance of it, set up
pub(crate) struct Device {
    pub(crate) desc: &'static OsdiDescriptor,
    pub(crate) model: OsdiModel,
    pub(crate) instance: OsdiInstance,
    pub(crate) sim: MockSimulation,
    /// The memory that the set-up of the instance took and did not give back
    setup_bytes: usize,
}

impl Device {
    /// Sets a model and an instance of `desc` up, both with the string parameter
    /// `instance` = `name` (handles `hm` and `hi`). `params` gives the model its parameters.
    pub(crate) fn new(
        desc: &'static OsdiDescriptor,
        name: &str,
        params: &dyn Fn(&OsdiModel),
    ) -> Result<Device> {
        let model = desc.new_model();
        params(&model);
        let strs = [("instance", name)];
        setup_model(&model, named(&strs))?;
        let instance = model.new_instance();
        let before = allocated();
        setup_instance(&instance, &model, named(&strs))?;
        let setup_bytes = allocated().saturating_sub(before);
        let sim = simulation(&instance);
        Ok(Device { desc, model, instance, sim, setup_bytes })
    }

    /// An evaluation with the handle `he`, the string parameter `instance` = `name`, the
    /// flags `flags` beside those of a transient analysis and `volts` at `p`
    pub(crate) fn eval(&mut self, name: &str, flags: EvalFlags, volts: f64) -> EvalRetFlags {
        let strs = [("instance", name)];
        self.eval_given(&mut Paras::new(named(&strs)), flags, volts)
    }

    /// As [`eval`](Self::eval), with the simulation parameters `paras`, which the caller
    /// keeps
    fn eval_given(&mut self, paras: &mut Paras, flags: EvalFlags, volts: f64) -> EvalRetFlags {
        self.sim.clear();
        self.sim.set_voltage("p", volts);
        let flags = flags
            | EvalFlags::ANALYSIS_TRAN
            | EvalFlags::CALC_OP
            | EvalFlags::CALC_RESIST_RESIDUAL
            | EvalFlags::CALC_RESIST_JACOBIAN;
        let mut info = OsdiSimInfo {
            paras: paras.raw(),
            abstime: self.sim.abstime,
            prev_solve: self.sim.solve.as_ptr() as *mut f64,
            prev_state: self.sim.state_1.as_mut_ptr(),
            next_state: self.sim.state_2.as_mut_ptr(),
            flags: flags.bits(),
            dt: self.sim.dt,
        };
        let ret = self.desc.eval(handle(c"he"), self.instance.data, self.model.data, &mut info);
        EvalRetFlags::from_bits(ret).unwrap()
    }

    /// The string output variable `name`
    pub(crate) fn text(&self, name: &str) -> &'static str {
        self.instance.str_opvar(&self.model, self.desc.opvar_id(name))
    }

    /// The integer output variable `name`
    pub(crate) fn int(&self, name: &str) -> i32 {
        self.instance.int_opvar(&self.model, self.desc.opvar_id(name))
    }

    /// The real output variable `name`
    pub(crate) fn real(&self, name: &str) -> f64 {
        self.instance.real_opvar(&self.model, self.desc.opvar_id(name))
    }

    /// Where the text of the string output variable `name` is
    pub(crate) fn at(&self, name: &str) -> usize {
        self.text(name).as_ptr() as usize
    }

    /// Whether the text of `name` lies in the data of the instance or of the model
    pub(crate) fn held(&self, name: &str) -> bool {
        let at = self.at(name) as *mut c_void;
        self.instance.holds(at) || self.model.holds(at)
    }
}

pub(crate) fn no_params(_: &OsdiModel) {}

/// As `same`, for texts that are too long to print
pub(crate) fn same_long(what: &str, found: &str, hand: &str, wrong: &mut Vec<String>) {
    if found != hand {
        let differs = found.bytes().zip(hand.bytes()).position(|(a, b)| a != b);
        wrong.push(format!(
            "{what}: {} characters found, {} by hand, the first difference at {differs:?}",
            found.len(),
            hand.len()
        ));
    }
}

/// The declarations of the string output variables `names`
fn outputs(names: &[String]) -> String {
    names.iter().map(|name| format!("    (* desc = \"t\" *) string {name};\n")).collect()
}

const DECLS: &str = "    parameter integer k = 5;\n    parameter real r = 2.5;\n    parameter \
                     string tag = \"abc\";\n    real v;\n";

/// A module with the parameters `k`, `r` and `tag` and the potential `v`, whose analog
/// block has the statements `stmts`, one line each; `@` in a statement is the string output
/// variable of its own, `a<number of the statement>`.
fn cases_module(name: &str, stmts: &[&str]) -> String {
    let names: Vec<String> = (0..stmts.len()).map(|i| format!("a{i}")).collect();
    let mut items = DECLS.to_owned() + &outputs(&names);
    items += "    analog begin\n        v = V(p, n);\n";
    for (stmt, name) in stmts.iter().zip(&names) {
        items += &format!("        {}\n", stmt.replace('@', name));
    }
    items += "        I(p, n) <+ v;\n    end\n";
    module(name, &items)
}

/// Each statement beside the text that it makes, written by hand: the conversions with
/// their flags, widths and precisions, values without a format, `%%`, a string literal as
/// a value, `%m`, no value at all. `{v}` is the potential (0.25, then 0.75) and `{e}` the
/// name that the evaluation is given (`xe`, then `xf`); the set-up is given `xs`. A text
/// that follows from the parameters has the name of the set-up, one that reads the
/// potential the name of its evaluation. Then with other values of the parameters. No call
/// logs anything.
pub fn formats() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    let cases: &[(&str, &str)] = &[
        ("$swrite(@);", ""),
        ("$swrite(@, k);", " 5"),
        ("$swrite(@, \"n=\", k, \" r=%g|\", r, tag);", "n= 5 r=2.5| abc"),
        ("$swrite(@, \"%d|%5d|%-5d|%05d|%0d\", k, k, k, k, k);", "5|    5|5    |00005|5"),
        ("$swrite(@, \"%h|%H|%o|%b|%08b|%c\", 255, 255, 8, k, k, 65);", "ff|FF|10|101|00000101|A"),
        (
            "$swrite(@, \"%e|%f|%g|%.2f|%10.3e|%r\", r, r, r, r, r, r);",
            "2.500000e+00|2.500000|2.5|2.50| 2.500e+00|2.500000 ",
        ),
        ("$swrite(@, \"%*.*f|%-*g|\", 10, 3, r, 8, r);", "     2.500|2.5     |"),
        ("$swrite(@, \"%s|%6s|%-6s|\", tag, tag, tag);", "abc|   abc|abc   |"),
        ("$swrite(@, \"100%% of %d\", k);", "100% of 5"),
        ("$swrite(@, \"%s|%s\", \"a%d\", \"b\");", "a%d|b"),
        ("$sformat(@, \"%s|%s\", \"a%d\", \"b\");", "a%d|b"),
        ("$sformat(@, \"plain\");", "plain"),
        ("$sformat(@, \"k=%d r=%g %s %d%%\", k, r, \"t=%d\", k);", "k=5 r=2.5 t=%d 5%"),
        ("$swrite(@, \"[%m]\");", "[xs]"),
        ("$sformat(@, \"<%M:%d>\", k);", "<xs:5>"),
        ("$swrite(@, \"v=%g\", v);", "v={v}"),
        ("$sformat(@, \"%m v=%g k=%d\", v, k);", "{e} v={v} k=5"),
        ("$swrite(@, v, k, tag);", " {v} 5 abc"),
        ("$swrite(@, \"a\", \"b\", k, \"c\");", "ab 5c"),
        ("$swrite(@, \"x \", k);", "x 5"),
        ("$swrite(@, \"a%cb\", 0);", "a"),
        ("$sformat(@, \"\");", ""),
    ];
    // the number of a statement and its text with k = -12, r = 0.001 and tag = "long tag"
    let others: &[(usize, &str)] = &[
        (1, " -12"),
        (2, "n= -12 r=0.001| long tag"),
        (3, "-12|  -12|-12  |-0012|-12"),
        (7, "long tag|long tag|long tag|"),
        (12, "k=-12 r=0.001 t=%d -12%"),
        (14, "<xs:-12>"),
        (16, "xe v=0.25 k=-12"),
    ];
    let stmts: Vec<&str> = cases.iter().map(|(stmt, _)| *stmt).collect();
    let text = cases_module("sw_formats", &stmts);
    let (mut wrong, mut count) = (Vec::new(), 0);
    for (mode, (flag, ..)) in MODES.into_iter().enumerate() {
        let (libs, _) = load("formats", &text, mode)?;
        let desc = find(libs, "sw_formats")?;
        record_log();
        let mut dev = Device::new(desc, "xs", &no_params)?;
        for (name, volts) in [("xe", "0.25"), ("xf", "0.75")] {
            let ret = dev.eval(name, PLAIN, volts.parse().unwrap());
            same(&format!("sw_formats{flag}, {name}: returned"), &ret, &NONE, &mut wrong);
            count += 1;
            for (i, (stmt, hand)) in cases.iter().enumerate() {
                let hand = hand.replace("{v}", volts).replace("{e}", name);
                let found = dev.text(&format!("a{i}"));
                same(
                    &format!("sw_formats{flag}, {name}: {stmt}"),
                    &found,
                    &hand.as_str(),
                    &mut wrong,
                );
                count += 1;
            }
        }

        let params = |model: &OsdiModel| {
            model.set_int_param(desc.param_id("k"), -12);
            model.set_real_param(desc.param_id("r"), 1e-3);
            model.set_str_param(desc.param_id("tag"), c"long tag");
        };
        let mut dev = Device::new(desc, "xs", &params)?;
        dev.eval("xe", PLAIN, 0.25);
        for (i, hand) in others {
            let found = dev.text(&format!("a{i}"));
            same(
                &format!("sw_formats{flag}, other values: {}", cases[*i].0),
                &found,
                hand,
                &mut wrong,
            );
            count += 1;
        }
        same(&format!("sw_formats{flag}: logged"), &take_log(), &Vec::new(), &mut wrong);
        count += 1;
    }
    report(&wrong, count);
    Ok(())
}

/// The argument lists of [`texts`] that follow from the parameters, and whether the list
/// is a format and exactly its values (`$sformat` takes it then)
fn setup_lists() -> Vec<(String, bool)> {
    let many = |n: usize| (vec!["%d"; n].join(","), vec!["k"; n].join(", "));
    let (fmt64, vals64) = many(64);
    vec![
        ("k".to_owned(), false),
        ("k, r, tag".to_owned(), false),
        ("\"k=%d r=%g tag=%s\", k, r, tag".to_owned(), true),
        (
            "\"%d|%5d|%-5d|%05d|%0d|%h|%H|%o|%O|%b|%B|%08b|%c|%C\", k, k, k, k, k, 255, 255, 8, \
             8, k, k, k, 65, 66"
                .to_owned(),
            true,
        ),
        (
            "\"%e|%E|%f|%F|%g|%G|%r|%R|%.3r|%.2f|%10.3e|%-12.4g|%+.1f|%*.*f|\", r, r, r, r, r, \
             r, r, r, r, r, r, r, r, 9, 2, r"
                .to_owned(),
            true,
        ),
        ("\"%s|%S|%10s|%-10s|\", tag, tag, tag, tag".to_owned(), true),
        ("\"%m|%M|%l|%L|%%\"".to_owned(), true),
        ("\"a\", \"b\", k, \"c \", r, tag, \"%s\", tag".to_owned(), false),
        ("k, k, k, k, k, k, k, k".to_owned(), false),
        (format!("\"{fmt64}\", {vals64}"), true),
        ("\"%s|%s\", \"a%d\", \"b\"".to_owned(), true),
        ("\"tab\\tquote\\\"back\\\\ %d\", k".to_owned(), true),
        ("\"%d\", k, \" and %g\", r".to_owned(), false),
    ]
}

/// As [`setup_lists`], for lists that read the potential `v`
fn eval_lists() -> Vec<(String, bool)> {
    let fmt64 = vec!["%g"; 64].join(",");
    let vals64 = vec!["v"; 64].join(", ");
    vec![
        ("v".to_owned(), false),
        ("\"v=%g k=%d %s %m\", v, k, tag".to_owned(), true),
        ("v, k, tag, v".to_owned(), false),
        ("\"%e|%f|%g|%r|%.3r|%10.4f|%-10.2e|\", v, v, v, v, v, v, v".to_owned(), true),
        ("\"%s:%g\", tag, v".to_owned(), true),
        ("v, v, v, v, v, v, v, v".to_owned(), false),
        (format!("\"{fmt64}\", {vals64}"), true),
        ("\"%g\", v, \" then %g|\", 2.0 * v, k".to_owned(), false),
        ("\"%m.%M %d\", k, v".to_owned(), false),
    ]
}

/// A module that gives `t<i>` the text of `$swrite` with the list `i`, prints the same list
/// with `$write`, and gives `u<i>` the text of `$sformat` where the list is a format and
/// its values
fn lists_module(name: &str, lists: &[(String, bool)]) -> String {
    let mut names = Vec::new();
    let mut stmts = String::new();
    for (i, (list, exact)) in lists.iter().enumerate() {
        names.push(format!("t{i}"));
        stmts += &format!("        $swrite(t{i}, {list});\n        $write({list});\n");
        if *exact {
            names.push(format!("u{i}"));
            stmts += &format!("        $sformat(u{i}, {list});\n");
        }
    }
    let items = format!(
        "{DECLS}{}    analog begin\n        v = V(p, n);\n{stmts}        I(p, n) <+ v;\n    end\n",
        outputs(&names)
    );
    module(name, &items)
}

/// Compares the texts of the lists `lists` (see [`lists_module`]) with the messages `log`
/// of their `$write`, and returns the number of comparisons
fn compare(
    what: &str,
    dev: &Device,
    lists: &[(String, bool)],
    log: &[String],
    wrong: &mut Vec<String>,
) -> usize {
    same(&format!("{what}: messages"), &log.len(), &lists.len(), wrong);
    let mut count = 1;
    for (i, ((list, exact), msg)) in lists.iter().zip(log).enumerate() {
        let found = dev.text(&format!("t{i}"));
        same(&format!("{what}: $swrite(t{i}, {list})"), &found, &msg.as_str(), wrong);
        count += 1;
        if *exact {
            let found = dev.text(&format!("u{i}"));
            same(&format!("{what}: $sformat(u{i}, {list})"), &found, &msg.as_str(), wrong);
            count += 1;
        }
    }
    count
}

/// `$swrite(s, list)` makes the text that `$write(list)` logs, character for character,
/// and `$sformat` the same where the list is a format and its values: lists that the set-up
/// of the instance prints (`sw_setup`: the text is made there as well) and lists that each
/// evaluation prints (`sw_eval`), with 1, 8 and 64 values, every conversion, `%m`, string
/// literals behind values, and other values of the parameters.
pub fn texts() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    let (at_setup, at_eval) = (setup_lists(), eval_lists());
    let text = lists_module("sw_setup", &at_setup) + &lists_module("sw_eval", &at_eval);
    let other = |desc: &'static OsdiDescriptor| {
        move |model: &OsdiModel| {
            model.set_int_param(desc.param_id("k"), -77);
            model.set_real_param(desc.param_id("r"), 12345.678);
            model.set_str_param(desc.param_id("tag"), c"a%sb 100%");
        }
    };
    let (mut wrong, mut count) = (Vec::new(), 0);
    let msgs = || take_log().into_iter().map(|msg| msg.msg).collect::<Vec<_>>();
    for (mode, (flag, ..)) in MODES.into_iter().enumerate() {
        let (libs, _) = load("texts", &text, mode)?;
        let desc = find(libs, "sw_setup")?;
        let other_params = other(desc);
        let all: [&dyn Fn(&OsdiModel); 2] = [&no_params, &other_params];
        for (set, params) in all.into_iter().enumerate() {
            record_log();
            let mut dev = Device::new(desc, "xs", params)?;
            let log = msgs();
            record_log();
            dev.eval("xe", PLAIN, 0.25);
            let none: Vec<String> = Vec::new();
            same(&format!("sw_setup{flag}: the evaluation logs"), &msgs(), &none, &mut wrong);
            let what = format!("sw_setup{flag}, parameters {set}");
            count += 1 + compare(&what, &dev, &at_setup, &log, &mut wrong);
        }

        let desc = find(libs, "sw_eval")?;
        let other_params = other(desc);
        let all: [&dyn Fn(&OsdiModel); 2] = [&no_params, &other_params];
        for (set, params) in all.into_iter().enumerate() {
            let mut dev = Device::new(desc, "xs", params)?;
            for volts in [0.25, -1.5e-7, 123456.0] {
                record_log();
                dev.eval("xe", PLAIN, volts);
                let what = format!("sw_eval{flag}, parameters {set}, {volts} V");
                count += compare(&what, &dev, &at_eval, &msgs(), &mut wrong);
            }
        }
    }
    report(&wrong, count);
    Ok(())
}

/// Texts of 0, 1, 100, 4095, 100000 and 200002 characters, and one of 100005 that reads
/// the potential: no length is cut. The longest conversion is 4095 characters wide; the
/// long texts come from a string parameter of 100000 characters.
pub fn lengths() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    let names = ["l0", "l1", "l100", "l4095", "lps", "lbig", "lv"].map(str::to_owned);
    let items = format!(
        "    parameter string ps = \"\";\n    parameter integer k = 5;\n{}    analog begin\n        \
         $swrite(l0, \"\");\n        $swrite(l1, \"%d\", k);\n        $swrite(l100, \"%0100d\", \
         k);\n        $sformat(l4095, \"%04095d\", k);\n        $swrite(lps, \"%s\", ps);\n        \
         $sformat(lbig, \"%s%s|%d\", ps, ps, k);\n        $swrite(lv, \"%s|%g\", ps, V(p, \
         n));\n        I(p, n) <+ V(p, n);\n    end\n",
        outputs(&names)
    );
    let text = module("sw_lengths", &items);
    let long = "x".repeat(100000);
    let ps: &'static std::ffi::CStr =
        Box::leak(CString::new(long.clone()).unwrap().into_boxed_c_str());
    let hand = [
        String::new(),
        "5".to_owned(),
        "0".repeat(99) + "5",
        "0".repeat(4094) + "5",
        long.clone(),
        format!("{long}{long}|5"),
        format!("{long}|0.25"),
    ];
    let (mut wrong, mut count) = (Vec::new(), 0);
    for (mode, (flag, ..)) in MODES.into_iter().enumerate() {
        let (libs, _) = load("lengths", &text, mode)?;
        let desc = find(libs, "sw_lengths")?;
        let params = |model: &OsdiModel| model.set_str_param(desc.param_id("ps"), ps);
        let mut dev = Device::new(desc, "xs", &params)?;
        dev.eval("xe", PLAIN, 0.25);
        for (name, hand) in names.iter().zip(&hand) {
            same_long(&format!("sw_lengths{flag}: {name}"), dev.text(name), hand, &mut wrong);
            count += 1;
        }
    }
    report(&wrong, count);
    Ok(())
}

/// A text is a value: a variable that was given the text of another keeps it when the
/// other gets a new one; the destination may be among the values, where its old text is
/// read (a loop that appends); elements of an array that an index of a loop selects; the
/// comparison of strings reads the texts. With values of the parameters and with the
/// potential.
pub fn values() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    let hand: &[(&str, &str)] = &[
        ("o_s", "b5"),
        ("o_t", "a5"),
        ("o_acc", "0,1,2,3,"),
        ("o_u", "b5+a5"),
        ("o_e0", "e0"),
        ("o_e1", "e5"),
        ("o_e2", "e10"),
        ("o_av", "0.25;1.25;2.25;"),
        ("o_self", "<>"),
        ("o_vt", "w0.25"),
        ("o_vs", "x0.25"),
    ];
    let names: Vec<String> = hand.iter().map(|(name, _)| (*name).to_owned()).collect();
    let items = format!(
        "    parameter integer k = 5;\n    string s, t, acc, av, vs, vt;\n    string sa[0:2];\n    \
         integer i;\n    real v;\n{}    (* desc = \"eq\" *) integer eq;\n    (* desc = \"ne\" *) \
         integer ne;\n    (* desc = \"veq\" *) integer veq;\n{}",
        outputs(&names),
        r#"    analog begin
        v = V(p, n);
        $swrite(s, "a%d", k);
        t = s;
        $swrite(s, "b%d", k);
        acc = "";
        for (i = 0; i < 4; i = i + 1)
            $swrite(acc, "%s%d,", acc, i);
        $sformat(o_u, "%s+%s", s, t);
        for (i = 0; i < 3; i = i + 1)
            $swrite(sa[i], "e%d", i * k);
        o_e0 = sa[0];
        o_e1 = sa[1];
        o_e2 = sa[2];
        av = "";
        for (i = 0; i < 3; i = i + 1)
            $swrite(av, "%s%g;", av, v + i);
        o_s = s;
        o_t = t;
        o_acc = acc;
        o_av = av;
        $swrite(o_self, "<%s>", o_self);
        eq = (s == "b5") ? 1 : 0;
        ne = (t == s) ? 1 : 0;
        $swrite(vs, "w%g", v);
        vt = vs;
        $sformat(vs, "x%g", v);
        o_vt = vt;
        o_vs = vs;
        veq = (vt == "w0.25") ? 1 : 0;
        I(p, n) <+ v;
    end
"#
    );
    let text = module("sw_values", &items);
    let (mut wrong, mut count) = (Vec::new(), 0);
    for (mode, (flag, ..)) in MODES.into_iter().enumerate() {
        let (libs, _) = load("values", &text, mode)?;
        let desc = find(libs, "sw_values")?;
        let mut dev = Device::new(desc, "xs", &no_params)?;
        dev.eval("xe", PLAIN, 0.25);
        for (name, hand) in hand {
            same(&format!("sw_values{flag}: {name}"), &dev.text(name), hand, &mut wrong);
        }
        let ints = [dev.int("eq"), dev.int("ne"), dev.int("veq")];
        same(&format!("sw_values{flag}: eq, ne, veq"), &ints, &[1, 0, 1], &mut wrong);
        // another potential: the texts that read it follow, the comparison too
        dev.eval("xe", PLAIN, 0.5);
        let found = [dev.text("o_av"), dev.text("o_vt"), dev.text("o_vs"), dev.text("o_acc")];
        let by_hand = ["0.5;1.5;2.5;", "w0.5", "x0.5", "0,1,2,3,"];
        same(&format!("sw_values{flag}, 0.5 V"), &found, &by_hand, &mut wrong);
        same(&format!("sw_values{flag}, 0.5 V: veq"), &dev.int("veq"), &0, &mut wrong);
        count += hand.len() + 3;
    }
    report(&wrong, count);
    Ok(())
}

/// Everything of the type string that an assignment can write is a destination: a variable,
/// an element of an array with a constant and with a variable index, a variable of a named
/// block by its name and by its path, a variable by the path from the module, the name of
/// a function inside the function, an output argument. With values of the parameters and
/// with the potential.
pub fn destinations() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    let hand: &[(&str, &str)] = &[
        ("o_var", "var 3"),
        ("o_elem", "elem 3"),
        ("o_idx", "idx 1"),
        ("o_blk", "blk 3"),
        ("o_path", "path 3"),
        ("o_mod", "mod 3"),
        ("o_fun", "n=3"),
        ("o_out", "o=4"),
        ("o_v", "v 0.25"),
        ("o_vi", "vi 0.25"),
        ("o_vf", "x=0.25"),
        ("o_vo", "y=0.5"),
        ("o_direct", "direct 0.25"),
    ];
    let names: Vec<String> = hand.iter().map(|(name, _)| (*name).to_owned()).collect();
    let items = format!(
        "    parameter integer k = 3;\n    string s;\n    string sa[0:2];\n    integer i;\n{}{}",
        outputs(&names),
        r#"    analog function string f;
        input x;
        output o;
        integer x;
        string o;
        begin
            $swrite(f, "n=%d", x);
            $sformat(o, "o=%d", x + 1);
        end
    endfunction
    analog function string fv;
        input x;
        output o;
        real x;
        string o;
        begin
            $swrite(fv, "x=%g", x);
            $swrite(o, "y=%g", 2.0 * x);
        end
    endfunction
    analog begin
        i = k - 2;
        $swrite(s, "var %d", k);
        o_var = s;
        $swrite(sa[0], "elem %d", k);
        o_elem = sa[0];
        $sformat(sa[i], "idx %d", i);
        o_idx = sa[i];
        begin : blk
            string t;
            $swrite(t, "blk %d", k);
            o_blk = t;
            $sformat(blk.t, "path %d", k);
            o_path = t;
        end
        $swrite(sw_dsts.s, "mod %d", k);
        o_mod = s;
        o_fun = f(k, sa[2]);
        o_out = sa[2];
        $swrite(s, "v %g", V(p, n));
        o_v = s;
        $sformat(sa[i], "vi %g", V(p, n));
        o_vi = sa[1];
        o_vf = fv(V(p, n), sa[0]);
        o_vo = sa[0];
        $swrite(o_direct, "direct %g", V(p, n));
        I(p, n) <+ V(p, n);
    end
"#
    );
    let text = module("sw_dsts", &items);
    let (mut wrong, mut count) = (Vec::new(), 0);
    for (mode, (flag, ..)) in MODES.into_iter().enumerate() {
        let (libs, _) = load("destinations", &text, mode)?;
        let desc = find(libs, "sw_dsts")?;
        let mut dev = Device::new(desc, "xs", &no_params)?;
        dev.eval("xe", PLAIN, 0.25);
        for (name, hand) in hand {
            same(&format!("sw_dsts{flag}: {name}"), &dev.text(name), hand, &mut wrong);
        }
        count += hand.len();
    }
    report(&wrong, count);
    Ok(())
}

/// Where a call stands: under a condition, in an arm of a `case`, in a `while`, in a named
/// block (`%m` has its name), in an analog function (`%m` has the name of the function), in
/// the `analog initial` block, in a function that the first value of a variable calls and
/// in one that the value of a parameter calls (the set-up of the model makes that text, with
/// the name that it is given), and in the instance of a module below the top (`%m` has the
/// name of that instance).
pub fn places() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    let names = ["o_if", "o_blk", "o_fun", "o_ini", "o_first", "o_pg", "o_pm", "o_case", "o_while"];
    let hand = [
        ["big 5", "xs.blk", "xs.f:5", "ini 5 xs", "g8", "g6", "xs.f:7", "five", "012"],
        ["small 1", "xs.blk", "xs.f:1", "ini 1 xs", "g4", "g2", "xs.f:3", "other 1", "012"],
    ];
    let items = format!(
        "{}{}",
        r#"    analog function string f;
        input x;
        integer x;
        begin
            $swrite(f, "%m:%d", x);
        end
    endfunction
    analog function string g;
        input x;
        integer x;
        begin
            $sformat(g, "g%d", x);
        end
    endfunction
    parameter integer k = 5;
    parameter string pg = g(k + 1);
    parameter string pm = f(k + 2);
    string first = g(k + 3);
    string si;
    integer i;
"#,
        outputs(&names.map(str::to_owned))
    ) + r#"    analog initial begin
        $swrite(si, "ini %d %m", k);
    end
    analog begin
        if (k > 2)
            $swrite(o_if, "big %d", k);
        else
            $swrite(o_if, "small %d", k);
        begin : blk
            $swrite(o_blk, "%m");
        end
        o_fun = f(k);
        o_ini = si;
        o_first = first;
        o_pg = pg;
        o_pm = pm;
        case (k)
            5: $sformat(o_case, "five");
            default: $sformat(o_case, "other %d", k);
        endcase
        i = 0;
        o_while = "";
        while (i < 3) begin
            $swrite(o_while, "%s%d", o_while, i);
            i = i + 1;
        end
        I(p, n) <+ V(p, n);
    end
"#;
    let leaf =
        "    string s;\n    analog begin\n        $swrite(s, \"%m v=%g\", V(p, n));\n        \
                $strobe(\"%s|\", s);\n        I(p, n) <+ V(p, n);\n    end\n";
    let text = module("sw_places", &items)
        + &module("sw_leaf", leaf)
        + &module("sw_top", "    sw_leaf x1(p, n);\n    sw_leaf x2(p, n);\n");
    let (mut wrong, mut count) = (Vec::new(), 0);
    for (mode, (flag, ..)) in MODES.into_iter().enumerate() {
        let (libs, _) = load("places", &text, mode)?;
        let desc = find(libs, "sw_places")?;
        let one = |model: &OsdiModel| model.set_int_param(desc.param_id("k"), 1);
        let all: [&dyn Fn(&OsdiModel); 2] = [&no_params, &one];
        for (params, hand) in all.into_iter().zip(hand) {
            let mut dev = Device::new(desc, "xs", params)?;
            dev.eval("xe", PLAIN, 0.25);
            let found = names.map(|name| dev.text(name));
            same(&format!("sw_places{flag}"), &found, &hand, &mut wrong);
            count += 1;
        }

        let desc = find(libs, "sw_top")?;
        let mut dev = Device::new(desc, "xs", &no_params)?;
        record_log();
        dev.eval("xe", PLAIN, 0.25);
        let found: Vec<String> = take_log().into_iter().map(|msg| msg.msg).collect();
        let by_hand = vec!["xe.x1 v=0.25|\n".to_owned(), "xe.x2 v=0.25|\n".to_owned()];
        same(&format!("sw_top{flag}"), &found, &by_hand, &mut wrong);
        count += 1;
    }
    report(&wrong, count);
    Ok(())
}

const OWN: &str = r#"    parameter integer k = 5;
    parameter integer len = 0;
    parameter integer base = 0;
    (* desc = "t" *) string o_set;
    (* desc = "t" *) string o_ev;
    (* desc = "t" *) string o_last;
    string s;
    integer i;
    analog begin
        $swrite(o_set, "set %d", k);
        $swrite(o_ev, "ev %g", V(p, n));
        s = "";
        for (i = 0; i < 1000; i = i + 1) begin
            if (len == 10)
                $swrite(s, "%010d", base + i);
            else if (len == 100)
                $swrite(s, "%0100d", base + i);
            else if (len == 1000)
                $swrite(s, "%01000d", base + i);
        end
        o_last = s;
        I(p, n) <+ V(p, n);
    end
"#;

/// The library owns the texts. The pointer of a text lies neither in the data of the
/// instance nor in that of the model. A text stays valid and unchanged while other texts
/// are made (1000 of them). Equal texts are one block: those of two instances, and the text
/// that an instance makes again. 100000 evaluations with the same values make one text and
/// take no memory. 1000 texts of 10, 100 and 1000 characters take their length and at most
/// 64 bytes each, and less than a hundredth of that when they are made again (counted where
/// the allocator of the system tells: glibc).
pub fn ownership() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    let text = module("sw_own", OWN);
    let (mut wrong, mut count) = (Vec::new(), 0);
    for (mode, (flag, ..)) in MODES.into_iter().enumerate() {
        let (libs, _) = load("ownership", &text, mode)?;
        let desc = find(libs, "sw_own")?;
        let what = format!("sw_own{flag}");
        let mut a = Device::new(desc, "xa", &no_params)?;
        let mut b = Device::new(desc, "xb", &no_params)?;
        a.eval("xa", PLAIN, 0.25);
        b.eval("xb", PLAIN, 0.25);
        let first = [a.text("o_set"), a.text("o_ev")];
        let first_at = [a.at("o_set"), a.at("o_ev")];
        same(&format!("{what}: the texts"), &first, &["set 5", "ev 0.25"], &mut wrong);
        let held = [a.held("o_set"), a.held("o_ev"), a.held("o_last")];
        same(&format!("{what}: in the data of the instance"), &held, &[false; 3], &mut wrong);
        same(
            &format!("{what}: the texts of b"),
            &[b.at("o_set"), b.at("o_ev")],
            &first_at,
            &mut wrong,
        );

        // 1000 other texts
        for step in 1..=1000 {
            a.eval("xa", PLAIN, 0.001 * f64::from(step) + 1.0);
        }
        same(&format!("{what}: the last of 1000"), &a.text("o_ev"), &"ev 2", &mut wrong);
        same(&format!("{what}: the first texts"), &first, &["set 5", "ev 0.25"], &mut wrong);
        let of_b = [b.text("o_set"), b.text("o_ev")];
        same(&format!("{what}: the texts of b, later"), &of_b, &["set 5", "ev 0.25"], &mut wrong);
        same(
            &format!("{what}: where b has them"),
            &[b.at("o_set"), b.at("o_ev")],
            &first_at,
            &mut wrong,
        );
        a.eval("xa", PLAIN, 0.25);
        same(
            &format!("{what}: the text again"),
            &[a.at("o_set"), a.at("o_ev")],
            &first_at,
            &mut wrong,
        );

        // the same values 100000 times
        let before = allocated();
        let mut moved = 0;
        for _ in 0..100000 {
            a.eval("xa", PLAIN, 0.25);
            moved += usize::from(a.at("o_ev") != first_at[1]);
        }
        let grown = allocated().saturating_sub(before);
        same(&format!("{what}: the text is elsewhere"), &moved, &0, &mut wrong);
        same(
            &format!("{what}: 100000 evaluations took over 256 bytes"),
            &(grown > 256),
            &false,
            &mut wrong,
        );
        count += 9;

        // the memory of 1000 texts, and of the same texts again
        for (len, base) in [(10, 1000), (100, 3000), (1000, 5000)] {
            let params = |model: &OsdiModel| {
                model.set_int_param(desc.param_id("len"), len);
                model.set_int_param(desc.param_id("base"), base);
            };
            let mut dev = Device::new(desc, "xa", &params)?;
            dev.eval("xa", PLAIN, 0.25);
            let hand = format!("{:0width$}", base + 999, width = len as usize);
            same(
                &format!("{what}, {len}: the last text"),
                &dev.text("o_last"),
                &hand.as_str(),
                &mut wrong,
            );
            let again = Device::new(desc, "xa", &params)?;
            count += 1;
            if COUNTS_MEMORY {
                let each = dev.setup_bytes / 1000;
                let fits = each > len as usize && each <= len as usize + 64;
                eprintln!("{what}: a text of {len} characters takes {each} bytes");
                same(&format!("{what}, {len}: {each} bytes a text"), &fits, &true, &mut wrong);
                // the allocator keeps some blocks that were freed for the next request
                let none = again.setup_bytes * 100 <= dev.setup_bytes;
                let what = format!("{what}, {len}: again {} bytes", again.setup_bytes);
                same(&what, &none, &true, &mut wrong);
                count += 2;
            }
        }
    }
    report(&wrong, count);
    Ok(())
}

const STATE: &str = r#"    string s;
    integer count;
    (* desc = "seen" *) string seen;
    (* desc = "start" *) integer is_start;
    (* desc = "kept" *) string kept;
    analog begin
        @(initial_step) begin
            count = 0;
            $sformat(s, "start %d", 7);
            $sformat(kept, "first");
        end
        @(cross(V(p, n) - 0.5, +1)) begin
            count = count + 1;
            $swrite(s, "cross %d at %g", count, V(p, n));
            $swrite(kept, "c%d", count);
        end
        seen = s;
        is_start = (s == "start 7") ? 1 : 0;
        I(p, n) <+ V(p, n);
    end
"#;

const INITIAL: &str = r#"    parameter integer k = 5;
    string s, m;
    (* desc = "o" *) string o;
    (* desc = "om" *) string om;
    analog begin
        @(initial_step) begin
            $sformat(s, "k=%d", k);
            $swrite(m, "%m k=%d", k);
        end
        o = s;
        om = m;
        I(p, n) <+ V(p, n);
    end
"#;

/// A step of [`state`]: the first point of an analysis, whether the crossing occurs, the
/// potential, whether the evaluation is accepted
type Step = (bool, bool, f64, bool);

/// The statement of an event gives a variable its text. With `-s` the variable keeps it
/// from one accepted evaluation to the next (`s`, and the output variable `kept`, which the
/// statements of two events assign); an evaluation that is not accepted leaves the accepted
/// text, so the count of the next one is the same. The data of the instance, copied after
/// an accept and put back later, has the texts of that time, and the comparison of strings
/// reads them. Without `-s` nothing is kept and `@(initial_step)` runs in every evaluation.
///
/// A text that `@(initial_step)` makes from the parameters at the top of the analog block is
/// made at the set-up, with `-s` and without (`sw_initial`): an evaluation that no first
/// point preceded has it, and `%m` in it is the name of the set-up.
pub fn state() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    let text = module("sw_state", STATE) + &module("sw_initial", INITIAL);
    let steps: [Step; 6] = [
        (true, false, 0.25, true),
        (false, false, 0.25, true),
        // the data of the instance is copied here
        (false, true, 0.75, false),
        (false, true, 0.8, true),
        (false, true, 0.9, true),
        (false, false, 0.3, true),
    ];
    // and the copy is put back in front of these
    let later: [Step; 2] = [(false, false, 0.3, true), (false, true, 0.6, true)];
    // `seen`, `is_start` and `kept` behind each step
    type Seen = Vec<(&'static str, i32, &'static str)>;
    let kept: Seen = vec![
        ("start 7", 1, "first"),
        ("start 7", 1, "first"),
        ("cross 1 at 0.75", 0, "c1"),
        ("cross 1 at 0.8", 0, "c1"),
        ("cross 2 at 0.9", 0, "c2"),
        ("cross 2 at 0.9", 0, "c2"),
        ("start 7", 1, "first"),
        ("cross 1 at 0.6", 0, "c1"),
    ];
    let lost: Seen = vec![
        ("start 7", 1, "first"),
        ("start 7", 1, "first"),
        ("cross 1 at 0.75", 0, "c1"),
        ("cross 1 at 0.8", 0, "c1"),
        ("cross 1 at 0.9", 0, "c1"),
        ("start 7", 1, "first"),
        ("start 7", 1, "first"),
        ("cross 1 at 0.6", 0, "c1"),
    ];
    let (mut wrong, mut count) = (Vec::new(), 0);
    for (mode, (flag, compact, _)) in MODES.into_iter().enumerate() {
        let (libs, _) = load("state", &text, mode)?;
        let desc = find(libs, "sw_state")?;
        assert_eq!(desc.events().len(), 1, "sw_state{flag}: the events");
        let mut dev = Device::new(desc, "xs", &no_params)?;
        let size = desc.instance_size as usize;
        let mut copy = Vec::new();
        let mut found: Seen = Vec::new();
        let mut time = 0.0;
        for (at, (first, crossing, volts, accept)) in steps.into_iter().chain(later).enumerate() {
            if at == 2 {
                copy = unsafe { std::slice::from_raw_parts(dev.instance.data as *const u8, size) }
                    .to_vec();
            }
            if at == steps.len() {
                let data = dev.instance.data as *mut u8;
                unsafe { std::ptr::copy_nonoverlapping(copy.as_ptr(), data, size) };
            }
            dev.instance.set_event_trigger(0, i32::from(crossing));
            let mut flags = EvalFlags::SCHEDULES_EVENTS;
            if first {
                flags |= EvalFlags::INITIAL_STEP;
            }
            let ret = dev.eval("xe", flags, volts);
            same(&format!("sw_state{flag}, step {at}: returned"), &ret, &NONE, &mut wrong);
            found.push((dev.text("seen"), dev.int("is_start"), dev.text("kept")));
            if accept {
                time += 1e-9;
                dev.instance.accept(&dev.model, time, 1e-9);
            }
        }
        let hand = if compact { &lost } else { &kept };
        same(&format!("sw_state{flag}"), &found, hand, &mut wrong);
        count += 9;

        let desc = find(libs, "sw_initial")?;
        let mut dev = Device::new(desc, "xs", &no_params)?;
        let mut found = Vec::new();
        for first in [false, true, false] {
            let flags = if first { EvalFlags::INITIAL_STEP } else { PLAIN };
            dev.eval("xe", flags, 0.25);
            found.push([dev.text("o"), dev.text("om")]);
            dev.instance.accept(&dev.model, 0.0, 0.0);
        }
        same(&format!("sw_initial{flag}"), &found, &vec![["k=5", "xs k=5"]; 3], &mut wrong);
        count += 1;
    }
    report(&wrong, count);
    Ok(())
}

/// A descriptor is constant data and code of a loaded library, threads may share it
pub(crate) struct Shared(pub(crate) &'static OsdiDescriptor);
// SAFETY: a descriptor is not written to
unsafe impl Sync for Shared {}

impl Shared {
    pub(crate) fn desc(&self) -> &'static OsdiDescriptor {
        self.0
    }
}

/// Eight threads, each with an instance of its own, make the same fifty texts over and over
/// at the same time: every evaluation has its text, and a text is one block for all
/// threads.
pub fn threads() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    const THREADS: usize = 8;
    const EVALS: usize = 4000;
    let text = module(
        "sw_threads",
        "    (* desc = \"t\" *) string o;\n    analog begin\n        $swrite(o, \"text %.0f of \
         fifty\", V(p, n));\n        I(p, n) <+ V(p, n);\n    end\n",
    );
    for (mode, (flag, ..)) in MODES.into_iter().enumerate() {
        let (libs, _) = load("threads", &text, mode)?;
        let shared = Shared(find(libs, "sw_threads")?);
        let found: Vec<BTreeMap<usize, usize>> = thread::scope(|scope| {
            let running: Vec<_> = (0..THREADS)
                .map(|id| {
                    let shared = &shared;
                    scope.spawn(move || {
                        let Ok(mut dev) = Device::new(shared.desc(), "xt", &no_params) else {
                            panic!("thread {id}: the set-up fails")
                        };
                        // the number of a text, and where it is
                        let mut places = BTreeMap::new();
                        for step in 0..EVALS {
                            let n = (step * 7 + id) % 50;
                            dev.eval("xt", PLAIN, n as f64);
                            assert_eq!(dev.text("o"), format!("text {n} of fifty"));
                            let at = dev.at("o");
                            assert_eq!(*places.entry(n).or_insert(at), at, "text {n} moved");
                        }
                        places
                    })
                })
                .collect();
            running.into_iter().map(|running| running.join().unwrap()).collect()
        });
        for places in &found {
            assert_eq!(places.len(), 50, "sw_threads{flag}");
            assert_eq!(places, &found[0], "sw_threads{flag}: one block for each text");
        }
    }
    Ok(())
}

/// A text that nothing reads is not made: the library of such a module does not call the
/// formatting function of C at all, the library of the same module with an output variable
/// for the text does (default optimization, with `-s` and without).
pub fn unread() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    let stmts = "    analog begin\n        $swrite(s, \"x=%g\", V(p, n));\n        $sformat(s, \
                 \"k=%d\", 3);\n        I(p, n) <+ V(p, n);\n    end\n";
    let unread = module("sw_unread", &format!("    string s;\n{stmts}"));
    let read = module("sw_read", &format!("    (* desc = \"t\" *) string s;\n{stmts}"));
    let uses = |lib_file: &Utf8PathBuf| -> Result<bool> {
        let bytes = std::fs::read(lib_file)?;
        Ok(bytes.windows(8).any(|window| window == b"snprintf"))
    };
    for mode in 0..2 {
        let flag = MODES[mode].0;
        let (libs, lib_file) = load("unread", &unread, mode)?;
        find(libs, "sw_unread")?;
        assert!(!uses(&lib_file)?, "sw_unread{flag}: the library formats a text");
        let (libs, lib_file) = load("read", &read, mode)?;
        let desc = find(libs, "sw_read")?;
        assert!(uses(&lib_file)?, "sw_read{flag}: the library formats no text");
        let mut dev = Device::new(desc, "xs", &no_params)?;
        dev.eval("xe", PLAIN, 0.25);
        assert_eq!(dev.text("s"), "k=3", "sw_read{flag}");
    }
    Ok(())
}

/// The use that the standard names: the name of a file from a text. The text follows from
/// the parameters and the name of the instance; `$fopen` gets it in every evaluation, and
/// `$fstrobe` writes it.
pub fn file_name() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    let text = module(
        "sw_file",
        "    parameter integer k = 3;\n    string name;\n    integer fd;\n    analog begin\n        \
         $sformat(name, \"out_%m_%d.txt\", k);\n        fd = $fopen(name, \"w\");\n        \
         $fstrobe(fd, \"%s\", name);\n        I(p, n) <+ V(p, n);\n    end\n",
    );
    let calls = |descriptor: u32| {
        vec![
            FileCall::Open {
                handle: "he".to_owned(),
                name: "out_xs_3.txt".to_owned(),
                ty: Some("w".to_owned()),
                returned: descriptor,
            },
            FileCall::Write {
                handle: "he".to_owned(),
                descriptor,
                text: "out_xs_3.txt\n".to_owned(),
                lvl: LOG_LVL_DISPLAY,
            },
        ]
    };
    let (mut wrong, mut count) = (Vec::new(), 0);
    for (mode, (flag, ..)) in MODES.into_iter().enumerate() {
        let (libs, _) = load("file_name", &text, mode)?;
        let desc = find(libs, "sw_file")?;
        record_files(&[2, 4]);
        let made = Device::new(desc, "xs", &no_params);
        let at_setup = take_files();
        let mut dev = made?;
        same(&format!("sw_file{flag}: the set-up"), &at_setup, &Vec::new(), &mut wrong);
        let mut found = Vec::new();
        record_files(&[2, 4]);
        for volts in [0.25, 0.75] {
            dev.eval("xe", PLAIN, volts);
        }
        found.extend(take_files());
        let hand: Vec<FileCall> = calls(2).into_iter().chain(calls(4)).collect();
        same(&format!("sw_file{flag}: the calls"), &found, &hand, &mut wrong);
        count += 2;
    }
    report(&wrong, count);
    Ok(())
}

/// A null argument of `$swrite` is the one space that it is in `$write` ("Any null argument
/// produces a single space character in the display.", Verilog-AMS 2023, 9.4.1): between two
/// strings, between two values of different types (a value without a format has no space of
/// its own behind a space), in front of the first value and behind a format with its values.
/// One comma behind the last argument is ignored, as in every call, and a null argument
/// behind a null argument is a space. The texts by hand (`sw_nulls`; `{v}` and `{e}` as in
/// [`formats`]), and lists with null arguments against what `$write` logs for them, at the
/// set-up (`sw_null_setup`) and in each evaluation (`sw_null_eval`).
pub fn nulls() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    let cases: &[(&str, &str)] = &[
        ("$swrite(@, \"a\", , \"b\");", "a b"),
        ("$swrite(@, k, , r);", " 5 2.5"),
        ("$swrite(@, k, , r, );", " 5 2.5"),
        ("$swrite(@, k, , r, , );", " 5 2.5  "),
        ("$swrite(@, , k);", " 5"),
        ("$swrite(@, , );", "  "),
        ("$swrite(@, );", ""),
        ("$swrite(@, \"%d\", k, , tag);", "5 abc"),
        ("$swrite(@, \"%d|\", k, , \"|%s\", tag);", "5| |abc"),
        ("$swrite(@, \"v=%g\", v, , k);", "v={v} 5"),
        ("$swrite(@, v, , tag, );", " {v} abc"),
        ("$swrite(@, \"[%m]\", , \"%g\", v, , );", "[{e}] {v}  "),
    ];
    let stmts: Vec<&str> = cases.iter().map(|(stmt, _)| *stmt).collect();
    let list = |list: &str| (list.to_owned(), false);
    let at_setup = [
        list("\"a\", , \"b\""),
        list("k, , r, "),
        list(", k"),
        list("k, , tag, , r"),
        list("\"%d|\", k, , \"%s\", tag"),
        list(", "),
        list("tag, , , k, , "),
    ];
    let at_eval =
        [list("v, , k, "), list("\"%g\", v, , tag"), list(", v, , "), list("\"%m\", , v")];
    let text = cases_module("sw_nulls", &stmts)
        + &lists_module("sw_null_setup", &at_setup)
        + &lists_module("sw_null_eval", &at_eval);
    let (mut wrong, mut count) = (Vec::new(), 0);
    let msgs = || take_log().into_iter().map(|msg| msg.msg).collect::<Vec<_>>();
    for (mode, (flag, ..)) in MODES.into_iter().enumerate() {
        let (libs, _) = load("nulls", &text, mode)?;
        let desc = find(libs, "sw_nulls")?;
        let mut dev = Device::new(desc, "xs", &no_params)?;
        for (name, volts) in [("xe", "0.25"), ("xf", "0.75")] {
            dev.eval(name, PLAIN, volts.parse().unwrap());
            for (i, (stmt, hand)) in cases.iter().enumerate() {
                let hand = hand.replace("{v}", volts).replace("{e}", name);
                let found = dev.text(&format!("a{i}"));
                same(
                    &format!("sw_nulls{flag}, {name}: {stmt}"),
                    &found,
                    &hand.as_str(),
                    &mut wrong,
                );
                count += 1;
            }
        }

        let desc = find(libs, "sw_null_setup")?;
        record_log();
        let mut dev = Device::new(desc, "xs", &no_params)?;
        let log = msgs();
        dev.eval("xe", PLAIN, 0.25);
        count += compare(&format!("sw_null_setup{flag}"), &dev, &at_setup, &log, &mut wrong);

        let desc = find(libs, "sw_null_eval")?;
        let mut dev = Device::new(desc, "xs", &no_params)?;
        for volts in [0.25, -1.5e-7] {
            record_log();
            dev.eval("xe", PLAIN, volts);
            let what = format!("sw_null_eval{flag}, {volts} V");
            count += compare(&what, &dev, &at_eval, &msgs(), &mut wrong);
        }
    }
    report(&wrong, count);
    Ok(())
}

/// The object file that the address `at` lies in, by where it is loaded: that of the library
/// for the address of a literal of it, 0 for an address that no object file has (a block of
/// the allocator)
#[cfg(unix)]
fn object_of(at: usize) -> usize {
    let mut info = std::mem::MaybeUninit::<libc::Dl_info>::zeroed();
    // SAFETY: `dladdr` looks the address up and reads nothing there
    unsafe {
        match libc::dladdr(at as *const c_void, info.as_mut_ptr()) {
            0 => 0,
            _ => info.assume_init().dli_fbase as usize,
        }
    }
}

/// Whether [`object_of`] tells
const KNOWS_OBJECTS: bool = cfg!(unix);

#[cfg(not(unix))]
fn object_of(_: usize) -> usize {
    0
}

const OWNERS: &str = r#"    parameter integer k = 5;
    parameter string tag = "abc";
    (* desc = "t" *) string o_made;
    (* desc = "t" *) string o_ev;
    (* desc = "t" *) string o_lit;
    (* desc = "t" *) string o_par;
    (* desc = "t" *) string o_sim;
    (* desc = "t" *) string o_sel;
    analog begin
        $swrite(o_made, "made %d", k);
        $sformat(o_ev, "ev %g", V(p, n));
        o_lit = "lit";
        o_par = tag;
        o_sim = $simparam$str("instance");
        o_sel = (V(p, n) > 0.5) ? tag : "other";
        I(p, n) <+ V(p, n);
    end
"#;

/// Whose text the string of an output variable is, as the header of the interface says it
/// (`osdi_0_5.h`, in front of the descriptor). A text that `$swrite` or `$sformat` made is
/// the library's: it lies in no object file, not in the data of the instance and not in that
/// of the model; it is there and unchanged when the instance and the model are freed and
/// 1000 other texts were made, and an instance that makes it again gets the same pointer.
/// The string of `$simparam$str` is a text of the library as well, its copy of the text
/// that the simulator gave to the evaluation: it lies neither where the simulator has its
/// text nor in the data of the instance. Any other string is what it was: a literal is a
/// part of the library, and a string parameter is the pointer that the simulator stored.
pub fn owners() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    static TAG: &CStr = c"the simulator's";
    let text = module("sw_owners", OWNERS);
    let (mut wrong, mut count) = (Vec::new(), 0);
    for (mode, (flag, ..)) in MODES.into_iter().enumerate() {
        let (libs, _) = load("owners", &text, mode)?;
        let desc = find(libs, "sw_owners")?;
        let what = format!("sw_owners{flag}");
        let library = object_of(desc as *const OsdiDescriptor as usize);
        let params = |model: &OsdiModel| model.set_str_param(desc.param_id("tag"), TAG);
        let mut dev = Device::new(desc, "xs", &params)?;
        // the string parameters of the simulation stay while the strings are read
        let strs = [("instance", "xe")];
        let mut paras = Paras::new(named(&strs));
        let given = unsafe { *paras.raw().vals_str } as usize;
        dev.eval_given(&mut paras, PLAIN, 0.25);

        let made = [dev.text("o_made"), dev.text("o_ev")];
        let made_at = [dev.at("o_made"), dev.at("o_ev")];
        same(
            &format!("{what}: the texts that were made"),
            &made,
            &["made 5", "ev 0.25"],
            &mut wrong,
        );
        let others = [dev.text("o_lit"), dev.text("o_par"), dev.text("o_sim"), dev.text("o_sel")];
        let hand = ["lit", "the simulator's", "xe", "other"];
        same(&format!("{what}: the other strings"), &others, &hand, &mut wrong);
        let held = [dev.held("o_made"), dev.held("o_ev")];
        same(&format!("{what}: a made text in the instance"), &held, &[false; 2], &mut wrong);
        same(
            &format!("{what}: a string parameter is where the simulator has it"),
            &dev.at("o_par"),
            &(TAG.as_ptr() as usize),
            &mut wrong,
        );
        same(
            &format!("{what}: $simparam$str is where the simulator has it, in the instance"),
            &(dev.at("o_sim") == given, dev.held("o_sim")),
            &(false, false),
            &mut wrong,
        );
        count += 5;
        if KNOWS_OBJECTS {
            let found = [made_at[0], made_at[1], dev.at("o_lit"), dev.at("o_sel")].map(object_of);
            let hand = [0, 0, library, library];
            same(&format!("{what}: the object files of the strings"), &found, &hand, &mut wrong);
            same(
                &format!("{what}: no object file has the descriptor"),
                &(library == 0),
                &false,
                &mut wrong,
            );
            count += 2;
        }
        dev.eval_given(&mut paras, PLAIN, 0.75);
        same(
            &format!("{what}: the parameter that a potential selects"),
            &dev.at("o_sel"),
            &(TAG.as_ptr() as usize),
            &mut wrong,
        );

        // the instance and the model are gone, and 1000 other texts are made
        drop(dev);
        let mut other = Device::new(desc, "xs", &params)?;
        for step in 1..=1000 {
            other.eval("xe", PLAIN, 0.001 * f64::from(step) + 1.0);
        }
        drop(other);
        same(&format!("{what}: the texts afterwards"), &made, &["made 5", "ev 0.25"], &mut wrong);
        let mut again = Device::new(desc, "xs", &params)?;
        again.eval("xe", PLAIN, 0.25);
        let again_at = [again.at("o_made"), again.at("o_ev")];
        same(&format!("{what}: the texts made again"), &again_at, &made_at, &mut wrong);
        count += 3;
    }
    report(&wrong, count);
    Ok(())
}
