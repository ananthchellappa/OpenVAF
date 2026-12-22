//! The file tasks: `$fopen`, `$fclose`, `$fdisplay`, `$fwrite`, `$fstrobe`, `$fmonitor` and
//! `$fdebug` (Verilog-AMS 2023, 9.5).
//!
//! The simulator owns the files. A library that uses a file task has three global pointers,
//! `osdi_fopen`, `osdi_fclose` and `osdi_fwrite`, that the simulator fills when it finds
//! them, as it fills `osdi_log`. The library calls them: once for each execution of the
//! statement, in the evaluation in which the statement runs, with the descriptor exactly as
//! the module has it. It keeps no file and no table, does not interpret a descriptor and
//! neither merges nor drops a call. A pointer that the simulator left null is not called:
//! `$fopen` is 0 then, and the other tasks do nothing.
//!
//! The mock simulator records the calls of the three entries in their order
//! ([`FileCall`]) and answers `$fopen` with the numbers that a test chooses. Each module is
//! compiled without `-s`, with it and with `-O 0` ([`MODES`]); the calls that are expected
//! are written by hand. What is refused is in the UI tests `file_task_*.va`.

use std::panic::{catch_unwind, AssertUnwindSafe};

use camino::Utf8PathBuf;
use mini_harness::Result;
use openvaf::{CompilationTermination, LLVMCodeGenOptLevel};

use crate::compile_opts;
use crate::load::{
    files_recorded, load_osdi_lib, osdi_str, provide_file_entries, record_files, record_log,
    take_files, take_log, EvalFlags, FileCall, FileEntries, OsdiDescriptor, OsdiModel,
    LOG_LVL_DEBUG, LOG_LVL_DISPLAY,
};

/// Without `-s`, with it, and with `-O 0`: what it is called, `compact`, and whether the
/// code is not optimized
pub(crate) const MODES: [(&str, bool, bool); 3] =
    [("", true, false), (" (-s)", false, false), (" (-O 0)", true, true)];

/// The module `name` with the ports `p` and `n` and the items `items`
pub(crate) fn module(name: &str, items: &str) -> String {
    format!("module {name}(p, n);\n    inout p, n;\n    electrical p, n;\n{items}endmodule\n")
}

/// The modules of `text`, compiled in the mode `mode` of [`MODES`] from the file of the
/// case `case` and loaded with the three entries of the mock simulator, and where the
/// library is
pub(crate) fn load(
    case: &str,
    text: &str,
    mode: usize,
) -> Result<(&'static [OsdiDescriptor], Utf8PathBuf)> {
    let (flag, compact, unoptimized) = MODES[mode];
    let file = Utf8PathBuf::try_from(std::env::temp_dir())?
        .join(format!("openvaf_file_tasks_{case}_{mode}.va"));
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

pub(crate) fn find(libs: &'static [OsdiDescriptor], name: &str) -> Result<&'static OsdiDescriptor> {
    libs.iter()
        .find(|desc| unsafe { osdi_str(desc.name) } == name)
        .ok_or_else(|| format!("no module {name}").into())
}

/// `osdi_fopen(handle, name, type)` with the handle of the mock simulator, answered with
/// `returned`
fn open(name: &str, ty: Option<&str>, returned: u32) -> FileCall {
    FileCall::Open {
        handle: "foo".to_owned(),
        name: name.to_owned(),
        ty: ty.map(str::to_owned),
        returned,
    }
}

/// `osdi_fclose(handle, descriptor)`
fn close(descriptor: u32) -> FileCall {
    FileCall::Close { handle: "foo".to_owned(), descriptor }
}

/// `osdi_fwrite(handle, descriptor, text, LOG_LVL_DISPLAY)`
fn write(descriptor: u32, text: &str) -> FileCall {
    FileCall::Write {
        handle: "foo".to_owned(),
        descriptor,
        text: text.to_owned(),
        lvl: LOG_LVL_DISPLAY,
    }
}

/// `osdi_fwrite(handle, descriptor, text, LOG_LVL_DEBUG)`
fn debug(descriptor: u32, text: &str) -> FileCall {
    FileCall::Write {
        handle: "foo".to_owned(),
        descriptor,
        text: text.to_owned(),
        lvl: LOG_LVL_DEBUG,
    }
}

/// What one instance did
struct Ran {
    /// The calls during the set-up of the model and of the instance
    at_setup: Vec<FileCall>,
    /// The calls of each evaluation
    calls: Vec<Vec<FileCall>>,
    /// The current into `p` of each evaluation
    currents: Vec<f64>,
    /// The integer output variables that were asked for, after each evaluation
    opvars: Vec<Vec<i32>>,
}

/// Sets one instance of `desc` up (`params` gives the model its parameters) and evaluates
/// it once for each of `steps`, the flags and the potential of `p`; each evaluation is
/// accepted. `osdi_fopen` answers with `answers` in turn. `opvars` are integer output
/// variables to read after each evaluation.
fn run(
    desc: &'static OsdiDescriptor,
    answers: &[u32],
    steps: &[(EvalFlags, f64)],
    opvars: &[&str],
    params: &dyn Fn(&OsdiModel),
) -> Result<Ran> {
    let mut ran =
        Ran { at_setup: Vec::new(), calls: Vec::new(), currents: Vec::new(), opvars: Vec::new() };
    let model = desc.new_model();
    params(&model);
    record_files(answers);
    // the number of calls at the end of the set-up and of each evaluation
    let mut ends = Vec::new();
    let mut steps_done = || -> Result<()> {
        model.process_params()?;
        let mut instance = model.new_instance();
        let mut sim = instance.mock_simulation(&model, desc.num_terminals, 300.0)?;
        ends.push(files_recorded());
        for (at, &(flags, v)) in steps.iter().enumerate() {
            sim.clear();
            sim.set_voltage("p", v);
            let ret = instance.eval(&model, &mut sim, flags | EvalFlags::CALC_OP);
            if !ret.is_empty() {
                return Err(format!("evaluation {at} returned {ret:?}").into());
            }
            instance.load_dae(&model, &mut sim);
            ends.push(files_recorded());
            ran.currents.push(sim.read_residual("p").0);
            ran.opvars.push(
                opvars.iter().map(|name| instance.int_opvar(&model, desc.opvar_id(name))).collect(),
            );
            instance.accept(&model, at as f64, 1.0);
        }
        Ok(())
    };
    let done = steps_done();
    let calls = take_files();
    done?;
    ran.at_setup = calls[..ends[0]].to_vec();
    ran.calls = ends.windows(2).map(|ends| calls[ends[0]..ends[1]].to_vec()).collect();
    Ok(ran)
}

const TRAN: EvalFlags = EvalFlags::ANALYSIS_TRAN;

fn no_params(_: &OsdiModel) {}

/// Compares what was found with what was written by hand, and says where they differ
pub(crate) fn same<T: PartialEq + std::fmt::Debug>(
    what: &str,
    found: &T,
    hand: &T,
    wrong: &mut Vec<String>,
) {
    if found != hand {
        wrong.push(format!("{what}:\n   found {found:?}\n by hand {hand:?}"));
    }
}

pub(crate) fn report(wrong: &[String], count: usize) {
    assert!(
        wrong.is_empty(),
        "{} of {count} checks are not as expected:\n{}",
        wrong.len(),
        wrong.iter().take(40).cloned().collect::<Vec<_>>().join("\n")
    );
}

/// The form of the aging code of HiSIM2 and HiSIMHV: `fno = $fopen("degradation.out");`
/// under an `if` in the analog block, then `$fdisplay(fno, ...)`. One open and one write for
/// each evaluation, in that order, none at the set-up; the write has the descriptor that the
/// open of its evaluation returned, the level `LOG_LVL_DISPLAY` and a line end.
pub fn hisim_form() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    let text = module(
        "ft_hisim",
        "    parameter integer coaging = 1;\n    integer fno;\n    real v;\n    analog begin\n        \
         v = V(p, n);\n        if (coaging == 1) begin\n            fno = \
         $fopen(\"degradation.out\");\n            $fdisplay(fno, \".param x=%g\", v);\n        \
         end\n        I(p, n) <+ 2.0 * v;\n    end\n",
    );
    let steps = [(TRAN, 0.25), (TRAN, 0.75)];
    let (mut wrong, mut count) = (Vec::new(), 0);
    for (mode, (flag, ..)) in MODES.into_iter().enumerate() {
        let (libs, _) = load("hisim", &text, mode)?;
        let desc = find(libs, "ft_hisim")?;

        let ran = run(desc, &[2, 4], &steps, &[], &no_params)?;
        let hand = vec![
            vec![open("degradation.out", None, 2), write(2, ".param x=0.25\n")],
            vec![open("degradation.out", None, 4), write(4, ".param x=0.75\n")],
        ];
        same(&format!("ft_hisim{flag}: the set-up"), &ran.at_setup, &Vec::new(), &mut wrong);
        same(&format!("ft_hisim{flag}: the calls"), &ran.calls, &hand, &mut wrong);
        same(&format!("ft_hisim{flag}: the currents"), &ran.currents, &vec![0.5, 1.5], &mut wrong);

        // the condition is false: no call at all
        let off = |model: &OsdiModel| model.set_int_param(desc.param_id("coaging"), 0);
        let ran = run(desc, &[2, 4], &steps, &[], &off)?;
        same(&format!("ft_hisim{flag}, off: the set-up"), &ran.at_setup, &Vec::new(), &mut wrong);
        same(
            &format!("ft_hisim{flag}, off: the calls"),
            &ran.calls,
            &vec![Vec::new(), Vec::new()],
            &mut wrong,
        );
        same(
            &format!("ft_hisim{flag}, off: the currents"),
            &ran.currents,
            &vec![0.5, 1.5],
            &mut wrong,
        );
        count += 6;
    }
    report(&wrong, count);
    Ok(())
}

/// `$fwrite` has no line end, `$fdebug` has the level `LOG_LVL_DEBUG`, `$fstrobe` and
/// `$fmonitor` are as `$fdisplay`; a task without arguments behind the descriptor is a
/// line end alone, and nothing for `$fwrite`. The arguments are known when the module is
/// compiled: each task still runs in every evaluation and not at the set-up.
pub fn kinds() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    let text = module(
        "ft_kinds",
        "    integer k;\n    analog begin\n        k = 7;\n        $fwrite(8, \"w %d\", k);\n        \
         $fdebug(8, \"g %d\", k);\n        $fstrobe(8, \"s %d\", k);\n        $fmonitor(8, \"m \
         %d\", k);\n        $fdisplay(8, \"d %d\", k);\n        $fdisplay(8);\n        \
         $fwrite(8);\n        $fdebug(8);\n        $fstrobe(8);\n        $fmonitor(8);\n        \
         I(p, n) <+ V(p, n);\n    end\n",
    );
    let one = vec![
        write(8, "w 7"),
        debug(8, "g 7\n"),
        write(8, "s 7\n"),
        write(8, "m 7\n"),
        write(8, "d 7\n"),
        write(8, "\n"),
        write(8, ""),
        debug(8, "\n"),
        write(8, "\n"),
        write(8, "\n"),
    ];
    let (mut wrong, mut count) = (Vec::new(), 0);
    for (mode, (flag, ..)) in MODES.into_iter().enumerate() {
        let (libs, _) = load("kinds", &text, mode)?;
        let desc = find(libs, "ft_kinds")?;
        let ran = run(desc, &[], &[(TRAN, 0.25), (TRAN, 0.75), (TRAN, 0.5)], &[], &no_params)?;
        same(&format!("ft_kinds{flag}: the set-up"), &ran.at_setup, &Vec::new(), &mut wrong);
        same(
            &format!("ft_kinds{flag}: the calls"),
            &ran.calls,
            &vec![one.clone(), one.clone(), one.clone()],
            &mut wrong,
        );
        count += 2;
    }
    report(&wrong, count);
    Ok(())
}

/// The arguments of the display tasks that `display::formats` and `display::widths` test,
/// and values of each type and of different orders of magnitude
const FORMATS: [&str; 14] = [
    "\"p: %b %B %h %H %o %d %c %s %% %m\", num, 9, 255, 255, 8, -3, 65, tag",
    "\"v: %b|%b|%b|%d\", k, k + 1, -k - 1, k",
    "\"r: %g %.3f %e\", V(p, n), V(p, n), V(p, n)",
    "\"e: %r|%r|%r|%r|%r|%r|%r|%r|%r|%r|%.2r\", 0.0, 1.0, 999.0, 1e3, 4.7e-3, -2e-3, 1e-10, \
     3.3e12, 5e15, 1e-23, 4.7e3",
    "\"w: %r|%.3r\", V(p, n) * 1e-6, -V(p, n)",
    "\"no arguments\"",
    "\"m: %0d|%d|%0h|%0H|%0o|%0b|%0c|%0s|\", j, j, 255, 255, 8, num, 65, tag",
    "\"w: %5d|%-5d|%05d|%-05d|%4h|%-4H|%04o|\", j, j, j, j, 255, 255, 8",
    "\"b: %6b|%-6b|%06b|%2b|%02b|\", num, num, num, num, num",
    "\"s: %6s|%-6s|%06s|%2s|%3c|%-3c|%03c|\", tag, tag, tag, tag, 65, 65, 65",
    "\"c:\", x > 0.5, x > 0.5 && j == 42, !j, 1 == 2",
    "\"f: %d|%3d|%-3d|%g\", x > 0.5, !(x > 0.5), j != 42, x > 0.5",
    "\"n:\", j, , j, ,, \"end\"",
    "\"o: %g %g %g %e %d %s\", 1e-30, 1.0, 1e30, 1e30 * V(p, n), 2147483647, \"text\"",
];

/// Every format that the tests of the display tasks have, through `$fdisplay`: the text is
/// the one that is written by hand there, and it is the text that `$strobe` with the same
/// arguments gives in the same run. (`$strobe` runs at the set-up where the set-up knows
/// its arguments; `$fdisplay` runs in every evaluation.)
pub fn formats() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    let stmts: String = FORMATS
        .iter()
        .map(|args| format!("        $strobe({args});\n        $fdisplay(3, {args});\n"))
        .collect();
    let text = module(
        "ft_formats",
        &format!(
            "    parameter integer num = 5;\n    parameter string tag = \"abc\";\n    integer k, \
             j;\n    real x;\n    analog begin\n        x = V(p, n);\n        k = (V(p, n) > 0.5) \
             ? 6 : 0;\n        j = (V(p, n) > 0.5) ? 42 : -7;\n{stmts}        I(p, n) <+ V(p, \
             n);\n    end\n"
        ),
    );
    let ones = |n: usize| "1".repeat(n);
    let low = [
        "p: 101 1001 ff FF 10 -3 A abc % ft_formats\n".to_owned(),
        format!("v: 0|1|{}|0\n", ones(32)),
        "r: 0.25 0.250 2.500000e-01\n".to_owned(),
        concat!(
            "e: 0.000000 |1.000000 |999.000000 |1.000000k|4.700000m|-2.000000m|",
            "100.000000p|3.300000T|5000.000000T|0.000010a|4.70k\n"
        )
        .to_owned(),
        "w: 250.000000n|-250.000m\n".to_owned(),
        "no arguments\n".to_owned(),
        "m: -7|-7|ff|FF|10|101|A|abc|\n".to_owned(),
        "w:    -7|-7   |-0007|-7   |  ff|FF  |0010|\n".to_owned(),
        "b:    101|101   |000101|101|101|\n".to_owned(),
        "s:    abc|abc   |   abc|abc|  A|A  |  A|\n".to_owned(),
        "c: 0 0 0 0\n".to_owned(),
        "f: 0|  1|1  |0\n".to_owned(),
        "n: -7 -7  end\n".to_owned(),
        "o: 1e-30 1 1e+30 2.500000e+29 2147483647 text\n".to_owned(),
    ];
    let mut high = low.clone();
    high[1] = format!("v: 110|111|{}001|6\n", ones(29));
    high[2] = "r: 0.75 0.750 7.500000e-01\n".to_owned();
    high[4] = "w: 750.000000n|-750.000m\n".to_owned();
    high[6] = "m: 42|42|ff|FF|10|101|A|abc|\n".to_owned();
    high[7] = "w:    42|42   |00042|42   |  ff|FF  |0010|\n".to_owned();
    high[10] = "c: 1 1 0 0\n".to_owned();
    high[11] = "f: 1|  0|0  |1\n".to_owned();
    high[12] = "n: 42 42  end\n".to_owned();
    high[13] = "o: 1e-30 1 1e+30 7.500000e+29 2147483647 text\n".to_owned();
    let hand: Vec<Vec<FileCall>> = [&low, &high]
        .iter()
        .map(|texts| texts.iter().map(|text| write(3, text)).collect())
        .collect();

    let (mut wrong, mut count) = (Vec::new(), 0);
    for (mode, (flag, ..)) in MODES.into_iter().enumerate() {
        let (libs, _) = load("formats", &text, mode)?;
        let desc = find(libs, "ft_formats")?;
        record_log();
        let ran = run(desc, &[], &[(TRAN, 0.25), (TRAN, 0.75)], &[], &no_params)?;
        let log = take_log();
        same(&format!("ft_formats{flag}: the set-up"), &ran.at_setup, &Vec::new(), &mut wrong);
        same(&format!("ft_formats{flag}: the calls"), &ran.calls, &hand, &mut wrong);
        // the texts of the display task are those of the file task, and no other
        let mut shown: Vec<&str> = log.iter().map(|logged| logged.msg.as_str()).collect();
        let mut written: Vec<&str> = ran
            .calls
            .iter()
            .flatten()
            .filter_map(|call| match call {
                FileCall::Write { text, .. } => Some(text.as_str()),
                _ => None,
            })
            .collect();
        shown.sort_unstable();
        shown.dedup();
        written.sort_unstable();
        written.dedup();
        same(&format!("ft_formats{flag}: the texts of $strobe"), &shown, &written, &mut wrong);
        if !log.iter().all(|logged| logged.lvl == LOG_LVL_DISPLAY) {
            wrong.push(format!("ft_formats{flag}: a level of $strobe is not LOG_LVL_DISPLAY"));
        }
        count += 4;
    }
    report(&wrong, count);
    Ok(())
}

/// `$fopen(name)` asks for a multichannel descriptor: the type is a null pointer. With
/// `$fopen(name, type)` the type string arrives as it is written, also from a parameter.
pub fn types() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    let text = module(
        "ft_types",
        "    parameter string mode = \"w+\";\n    integer f;\n    analog begin\n        f = \
         $fopen(\"one.txt\");\n        f = $fopen(\"two.txt\", \"w\");\n        f = \
         $fopen(\"three.txt\", \"a\");\n        f = $fopen(\"four.txt\", \"r+\");\n        f = \
         $fopen(\"five.txt\", mode);\n        f = $fopen(\"six.txt\", \"\");\n        I(p, n) <+ \
         V(p, n);\n    end\n",
    );
    let one = |from: u32| {
        vec![
            open("one.txt", None, from),
            open("two.txt", Some("w"), from + 1),
            open("three.txt", Some("a"), from + 2),
            open("four.txt", Some("r+"), from + 3),
            open("five.txt", Some("w+"), from + 4),
            open("six.txt", Some(""), from + 5),
        ]
    };
    let answers: Vec<u32> = (100..112).collect();
    let (mut wrong, mut count) = (Vec::new(), 0);
    for (mode, (flag, ..)) in MODES.into_iter().enumerate() {
        let (libs, _) = load("types", &text, mode)?;
        let desc = find(libs, "ft_types")?;
        let ran = run(desc, &answers, &[(TRAN, 0.25), (TRAN, 0.75)], &[], &no_params)?;
        same(&format!("ft_types{flag}: the set-up"), &ran.at_setup, &Vec::new(), &mut wrong);
        same(
            &format!("ft_types{flag}: the calls"),
            &ran.calls,
            &vec![one(100), one(106)],
            &mut wrong,
        );
        count += 2;
    }
    report(&wrong, count);
    Ok(())
}

/// The name of the file: a string literal, a string parameter of the model and of the
/// instance (the default value and a value that is given), and a string variable, also one
/// that an evaluation chooses. `%m` in a name is not expanded.
pub fn names() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    let text = module(
        "ft_names",
        "    parameter string mname = \"model.txt\";\n    (* type = \"instance\" *) parameter \
         string iname = \"inst.txt\";\n    string sname;\n    integer f;\n    analog begin\n        \
         f = $fopen(\"lit %m.txt\");\n        f = $fopen(mname);\n        f = $fopen(iname, \
         \"a\");\n        sname = \"var.txt\";\n        f = $fopen(sname);\n        if (V(p, n) > \
         0.5)\n            sname = \"high.txt\";\n        else\n            sname = \
         \"low.txt\";\n        f = $fopen(sname, \"w\");\n        I(p, n) <+ V(p, n);\n    end\n",
    );
    let one = |mname: &str, iname: &str, sname: &str| {
        vec![
            open("lit %m.txt", None, 1),
            open(mname, None, 1),
            open(iname, Some("a"), 1),
            open("var.txt", None, 1),
            open(sname, Some("w"), 1),
        ]
    };
    let steps = [(TRAN, 0.25), (TRAN, 0.75)];
    let (mut wrong, mut count) = (Vec::new(), 0);
    for (mode, (flag, ..)) in MODES.into_iter().enumerate() {
        let (libs, _) = load("names", &text, mode)?;
        let desc = find(libs, "ft_names")?;
        let ran = run(desc, &[1], &steps, &[], &no_params)?;
        let hand =
            vec![one("model.txt", "inst.txt", "low.txt"), one("model.txt", "inst.txt", "high.txt")];
        same(&format!("ft_names{flag}: the set-up"), &ran.at_setup, &Vec::new(), &mut wrong);
        same(&format!("ft_names{flag}: the calls"), &ran.calls, &hand, &mut wrong);

        // values that are given: the model's for both parameters
        let given = |model: &OsdiModel| {
            model.set_str_param(desc.param_id("mname"), c"given model.txt");
            model.set_str_param(desc.param_id("iname"), c"given/inst.txt");
        };
        let ran = run(desc, &[1], &steps, &[], &given)?;
        let hand = vec![
            one("given model.txt", "given/inst.txt", "low.txt"),
            one("given model.txt", "given/inst.txt", "high.txt"),
        ];
        same(&format!("ft_names{flag}, given: the calls"), &ran.calls, &hand, &mut wrong);

        // the instance's value of its parameter
        let model = desc.new_model();
        model.process_params()?;
        let mut instance = model.new_instance();
        instance.set_str_param(desc.param_id("iname"), c"of the instance.txt");
        record_files(&[1]);
        let mut sim = instance.mock_simulation(&model, desc.num_terminals, 300.0)?;
        sim.set_voltage("p", 0.25);
        instance.eval(&model, &mut sim, TRAN);
        let found = take_files();
        let hand = one("model.txt", "of the instance.txt", "low.txt");
        same(&format!("ft_names{flag}, instance: the calls"), &found, &hand, &mut wrong);
        count += 4;
    }
    report(&wrong, count);
    Ok(())
}

/// One evaluation with `INITIAL_STEP`, three without, one with `FINAL_STEP`
const ANALYSIS: [(EvalFlags, f64); 5] = [
    (TRAN.union(EvalFlags::INITIAL_STEP), 1.0),
    (TRAN, 2.0),
    (TRAN, 3.0),
    (TRAN, 4.0),
    (TRAN.union(EvalFlags::FINAL_STEP), 5.0),
];

/// The file is opened under `@(initial_step)`, written to in the analog block and closed
/// under `@(final_step)`. With `-s` the statement of an event runs at its event: one open
/// in the first evaluation, a write in each of the five, one close in the last, and the
/// descriptor is kept from one evaluation to the next, whatever its bits are. Without
/// `-s` the statement of an event runs in every evaluation: an open, a write and a close in
/// each.
pub fn events() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    let text = module(
        "ft_events",
        "    integer fd;\n    analog begin\n        @(initial_step) fd = $fopen(\"ev.out\", \
         \"w\");\n        $fdisplay(fd, \"v=%g\", V(p, n));\n        @(final_step) \
         $fclose(fd);\n        I(p, n) <+ V(p, n);\n    end\n",
    ) + &module(
        // the open beside a value that the set-up could know: the statement runs once
        "ft_events_block",
        "    parameter real r = 3.0;\n    integer fd;\n    real g;\n    analog begin\n        \
         @(initial_step) begin\n            fd = $fopen(\"block.out\");\n            g = 2.0 * \
         r;\n        end\n        I(p, n) <+ g * V(p, n);\n    end\n",
    ) + &module(
        // a write and a close beside such a value: they run at the event
        "ft_events_task",
        "    parameter real r = 3.0;\n    real g;\n    analog begin\n        @(initial_step) \
         begin\n            g = 2.0 * r;\n            $fdisplay(4, \"g=%g\", g);\n            \
         $fclose(4);\n        end\n        I(p, n) <+ g * V(p, n);\n    end\n",
    );
    let (mut wrong, mut count) = (Vec::new(), 0);
    for (mode, (flag, compact, _)) in MODES.into_iter().enumerate() {
        let (libs, _) = load("events", &text, mode)?;
        let texts = ["v=1\n", "v=2\n", "v=3\n", "v=4\n", "v=5\n"];

        // one bit, several bits, bit 30, bit 31 with others, every bit
        for first in [16u32, 0x16, 0x4000_0000, 0x8000_0003, 0xffff_ffff] {
            let desc = find(libs, "ft_events")?;
            let answers = [first, 32, 64, 128, 256];
            let ran = run(desc, &answers, &ANALYSIS, &[], &no_params)?;
            let hand: Vec<Vec<FileCall>> = if compact {
                (0..5)
                    .map(|at| {
                        let fd = answers[at];
                        vec![open("ev.out", Some("w"), fd), write(fd, texts[at]), close(fd)]
                    })
                    .collect()
            } else {
                vec![
                    vec![open("ev.out", Some("w"), first), write(first, texts[0])],
                    vec![write(first, texts[1])],
                    vec![write(first, texts[2])],
                    vec![write(first, texts[3])],
                    vec![write(first, texts[4]), close(first)],
                ]
            };
            let what = format!("ft_events{flag}, {first:#x}");
            same(&format!("{what}: the set-up"), &ran.at_setup, &Vec::new(), &mut wrong);
            same(&format!("{what}: the calls"), &ran.calls, &hand, &mut wrong);
            count += 2;
        }

        let desc = find(libs, "ft_events_block")?;
        let ran = run(desc, &[8, 9, 10, 11, 12], &ANALYSIS, &[], &no_params)?;
        let hand: Vec<Vec<FileCall>> = if compact {
            (0..5).map(|at| vec![open("block.out", None, 8 + at)]).collect()
        } else {
            vec![vec![open("block.out", None, 8)], Vec::new(), Vec::new(), Vec::new(), Vec::new()]
        };
        same(&format!("ft_events_block{flag}: the set-up"), &ran.at_setup, &Vec::new(), &mut wrong);
        same(&format!("ft_events_block{flag}: the calls"), &ran.calls, &hand, &mut wrong);
        same(
            &format!("ft_events_block{flag}: the currents"),
            &ran.currents,
            &vec![6.0, 12.0, 18.0, 24.0, 30.0],
            &mut wrong,
        );

        let desc = find(libs, "ft_events_task")?;
        let ran = run(desc, &[], &ANALYSIS, &[], &no_params)?;
        let event = vec![write(4, "g=6\n"), close(4)];
        let hand: Vec<Vec<FileCall>> = if compact {
            vec![event.clone(); 5]
        } else {
            vec![event, Vec::new(), Vec::new(), Vec::new(), Vec::new()]
        };
        same(&format!("ft_events_task{flag}: the set-up"), &ran.at_setup, &Vec::new(), &mut wrong);
        same(&format!("ft_events_task{flag}: the calls"), &ran.calls, &hand, &mut wrong);
        same(
            &format!("ft_events_task{flag}: the currents"),
            &ran.currents,
            &vec![6.0, 12.0, 18.0, 24.0, 30.0],
            &mut wrong,
        );
        count += 6;
    }
    report(&wrong, count);
    Ok(())
}

/// A descriptor is a pattern of 32 bits in an integer. What `osdi_fopen` returns is the
/// value of `$fopen` and of the variable, bit for bit; a descriptor reaches `osdi_fwrite`
/// and `osdi_fclose` as the module has it, also several descriptors that are or-ed
/// together, bit 31 (a negative integer in the module) and every bit.
pub fn descriptors() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    let text = module(
        "ft_desc",
        "    (* desc = \"fd\" *) integer fd;\n    (* desc = \"both\" *) integer both;\n    (* desc \
         = \"neg\" *) integer neg;\n    integer fd2;\n    analog begin\n        fd = \
         $fopen(\"a.txt\");\n        fd2 = $fopen(\"b.txt\");\n        both = fd | fd2;\n        \
         neg = (fd < 0) ? 1 : 0;\n        $fdisplay(both, \"both\");\n        $fdisplay(fd, \
         \"one\");\n        $fdisplay(fd | 1, \"with 1\");\n        $fclose(both);\n        \
         $fclose(fd2);\n        I(p, n) <+ V(p, n);\n    end\n",
    );
    let pairs: [(u32, u32); 8] = [
        (1, 2),
        (2, 0x4000_0000),
        (0x4000_0000, 1),
        (0x8000_0003, 0),
        (0xffff_ffff, 0),
        (0x8000_0003, 0x8000_0004),
        (0, 0),
        (0x7fff_ffff, 0x8000_0000),
    ];
    let (mut wrong, mut count) = (Vec::new(), 0);
    for (mode, (flag, ..)) in MODES.into_iter().enumerate() {
        let (libs, _) = load("desc", &text, mode)?;
        let desc = find(libs, "ft_desc")?;
        for (a, b) in pairs {
            let ran = run(desc, &[a, b], &[(TRAN, 0.25)], &["fd", "both", "neg"], &no_params)?;
            let hand = vec![vec![
                open("a.txt", None, a),
                open("b.txt", None, b),
                write(a | b, "both\n"),
                write(a, "one\n"),
                write(a | 1, "with 1\n"),
                close(a | b),
                close(b),
            ]];
            let what = format!("ft_desc{flag}, {a:#x} and {b:#x}");
            same(&format!("{what}: the set-up"), &ran.at_setup, &Vec::new(), &mut wrong);
            same(&format!("{what}: the calls"), &ran.calls, &hand, &mut wrong);
            let vars = vec![vec![a as i32, (a | b) as i32, i32::from(a >= 0x8000_0000)]];
            same(&format!("{what}: the variables"), &ran.opvars, &vars, &mut wrong);
            count += 3;
        }
    }
    report(&wrong, count);
    Ok(())
}

/// The modules of [`places`]
fn places_text() -> String {
    let leaf = module(
        "ft_leaf",
        "    parameter integer id = 1;\n    integer f;\n    analog begin\n        f = \
         $fopen(\"leaf.txt\");\n        $fdisplay(f, \"leaf %d\", id);\n        I(p, n) <+ V(p, \
         n);\n    end\n",
    );
    let function = "    analog function real logged;\n        input x;\n        real x;\n        \
                    integer f;\n        begin\n            f = $fopen(\"fn.txt\", \"a\");\n            \
                    $fdisplay(f, \"fn %g\", x);\n            $fclose(f);\n            logged = 2.0 \
                    * x;\n        end\n    endfunction\n";
    leaf + &module(
        "ft_cond",
        "    analog begin\n        if (V(p, n) > 0.5)\n            $fdisplay(1, \"high\");\n        \
         else begin\n            $fwrite(2, \"low\");\n            $fclose(2);\n        end\n        \
         I(p, n) <+ V(p, n);\n    end\n",
    ) + &module(
        "ft_loop",
        "    integer i;\n    analog begin\n        for (i = 0; i < 64; i = i + 1)\n            \
         $fwrite(2, \"%d,\", i);\n        i = 0;\n        while (i < 3) begin\n            \
         $fdebug(i, \"w%d\", i);\n            i = i + 1;\n        end\n        I(p, n) <+ V(p, \
         n);\n    end\n",
    ) + &module(
        "ft_named",
        "    analog begin\n        begin : blk\n            integer t;\n            t = 5;\n            \
         $fdisplay(4, \"blk %d\", t);\n        end\n        I(p, n) <+ V(p, n);\n    end\n",
    ) + &module(
        "ft_function",
        &format!(
            "{function}    real y;\n    analog begin\n        y = logged(V(p, n)) + logged(2.0 * \
             V(p, n));\n        I(p, n) <+ y;\n    end\n"
        ),
    ) + &module("ft_one", "    ft_leaf #(.id(11)) x1(p, n);\n")
        + &module(
            "ft_mid",
            "    parameter integer h = 20;\n    ft_leaf #(.id(h + 1)) x1(p, n);\n    ft_leaf \
             #(.id(h + 2)) x2(p, n);\n",
        )
        + &module("ft_two", "    ft_mid #(.h(30)) y1(p, n);\n")
        + &module("ft_three", "    ft_two z1(p, n);\n    ft_one z2(p, n);\n")
}

/// The file tasks under a condition, in a `for` loop (64 writes) and a `while` loop, in a
/// named block, in an analog function that is called twice, and in a module that is
/// instantiated one, two and three levels down. The instances of a module are part of the
/// one instance that the simulator has: their calls come with its handle, in the order of
/// the instances.
pub fn places() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    let text = places_text();
    let leaf =
        |id: u32, fd: u32| vec![open("leaf.txt", None, fd), write(fd, &format!("leaf {id}\n"))];
    let function = |x: &str, fd: u32| {
        vec![open("fn.txt", Some("a"), fd), write(fd, &format!("fn {x}\n")), close(fd)]
    };
    let mut loops: Vec<FileCall> = (0..64).map(|i| write(2, &format!("{i},"))).collect();
    loops.extend((0..3).map(|i| debug(i, &format!("w{i}\n"))));
    // the module, the calls of the evaluation at 0.25 V and at 0.75 V, the current at 1 V
    let rows: Vec<(&str, Vec<FileCall>, Vec<FileCall>, f64)> = vec![
        ("ft_leaf", leaf(1, 50), leaf(1, 51), 1.0),
        ("ft_cond", vec![write(2, "low"), close(2)], vec![write(1, "high\n")], 1.0),
        ("ft_loop", loops.clone(), loops, 1.0),
        ("ft_named", vec![write(4, "blk 5\n")], vec![write(4, "blk 5\n")], 1.0),
        (
            "ft_function",
            [function("0.25", 50), function("0.5", 51)].concat(),
            [function("0.75", 52), function("1.5", 53)].concat(),
            6.0,
        ),
        ("ft_one", leaf(11, 50), leaf(11, 51), 1.0),
        (
            "ft_mid",
            [leaf(21, 50), leaf(22, 51)].concat(),
            [leaf(21, 52), leaf(22, 53)].concat(),
            2.0,
        ),
        (
            "ft_two",
            [leaf(31, 50), leaf(32, 51)].concat(),
            [leaf(31, 52), leaf(32, 53)].concat(),
            2.0,
        ),
        (
            "ft_three",
            [leaf(31, 50), leaf(32, 51), leaf(11, 52)].concat(),
            [leaf(31, 53), leaf(32, 54), leaf(11, 55)].concat(),
            3.0,
        ),
    ];
    let answers: Vec<u32> = (50..60).collect();
    let (mut wrong, mut count) = (Vec::new(), 0);
    for (mode, (flag, ..)) in MODES.into_iter().enumerate() {
        let (libs, _) = load("places", &text, mode)?;
        for (name, low, high, siemens) in &rows {
            let desc = find(libs, name)?;
            let steps = [(TRAN, 0.25), (TRAN, 0.75), (TRAN, 1.0)];
            let ran = run(desc, &answers, &steps, &[], &no_params)?;
            same(&format!("{name}{flag}: the set-up"), &ran.at_setup, &Vec::new(), &mut wrong);
            same(&format!("{name}{flag}: the calls at 0.25 V"), &ran.calls[0], low, &mut wrong);
            same(&format!("{name}{flag}: the calls at 0.75 V"), &ran.calls[1], high, &mut wrong);
            same(
                &format!("{name}{flag}: the current at 1 V"),
                &ran.currents[2],
                siemens,
                &mut wrong,
            );
            count += 4;
        }
    }
    report(&wrong, count);
    Ok(())
}

/// A task once, 8 times and 64 times in one module: each is a call, in the order of the
/// statements. Two `$fopen` of one name in a row are two calls, and a `$fopen` whose value
/// nothing reads is a call.
pub fn counts() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    let mut text = String::new();
    let sizes = [1usize, 8, 64];
    for n in sizes {
        let stmts: String = (0..n)
            .map(|k| {
                format!(
                    "        f = $fopen(\"f{k}.txt\");\n        $fdisplay(f, \"line %d of %s\", \
                     {k}, \"{n}\");\n        $fclose(f);\n"
                )
            })
            .collect();
        text += &module(
            &format!("ft_count{n}"),
            &format!(
                "    integer f;\n    analog begin\n{stmts}        I(p, n) <+ V(p, n);\n    end\n"
            ),
        );
    }
    text += &module(
        "ft_twice",
        "    integer f, g;\n    analog begin\n        f = $fopen(\"same.txt\");\n        g = \
         $fopen(\"same.txt\");\n        $fopen(\"unread.txt\");\n        $fopen(\"same.txt\");\n        \
         $fdisplay(f, \"x\");\n        $fdisplay(f, \"x\");\n        $fclose(g);\n        \
         $fclose(g);\n        I(p, n) <+ V(p, n);\n    end\n",
    );
    let (mut wrong, mut count) = (Vec::new(), 0);
    for (mode, (flag, ..)) in MODES.into_iter().enumerate() {
        let (libs, _) = load("counts", &text, mode)?;
        for n in sizes {
            let desc = find(libs, &format!("ft_count{n}"))?;
            let answers: Vec<u32> = (0..2 * n as u32).map(|k| 1000 + k).collect();
            let ran = run(desc, &answers, &[(TRAN, 0.25), (TRAN, 0.75)], &[], &no_params)?;
            let hand: Vec<Vec<FileCall>> = (0..2)
                .map(|at| {
                    (0..n)
                        .flat_map(|k| {
                            let fd = 1000 + (at * n + k) as u32;
                            [
                                open(&format!("f{k}.txt"), None, fd),
                                write(fd, &format!("line {k} of {n}\n")),
                                close(fd),
                            ]
                        })
                        .collect()
                })
                .collect();
            same(&format!("ft_count{n}{flag}: the set-up"), &ran.at_setup, &Vec::new(), &mut wrong);
            same(&format!("ft_count{n}{flag}: the calls"), &ran.calls, &hand, &mut wrong);
            count += 2;
        }
        let desc = find(libs, "ft_twice")?;
        let ran = run(desc, &[7, 8, 9, 10], &[(TRAN, 0.25)], &[], &no_params)?;
        let hand = vec![vec![
            open("same.txt", None, 7),
            open("same.txt", None, 8),
            open("unread.txt", None, 9),
            open("same.txt", None, 10),
            write(7, "x\n"),
            write(7, "x\n"),
            close(8),
            close(8),
        ]];
        same(&format!("ft_twice{flag}: the set-up"), &ran.at_setup, &Vec::new(), &mut wrong);
        same(&format!("ft_twice{flag}: the calls"), &ran.calls, &hand, &mut wrong);
        count += 2;
    }
    report(&wrong, count);
    Ok(())
}

/// A simulator that has no such entry leaves the pointer null. With each of the eight
/// choices of the three entries: no crash; `$fopen` is 0 without `osdi_fopen`; without
/// `osdi_fwrite` nothing is written and without `osdi_fclose` nothing is closed; the
/// entries that are there are called as ever; and the currents are those of the twin
/// without file tasks.
pub fn entries_unset() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    let text = module(
        "ft_unset",
        "    (* desc = \"fd\" *) integer fd;\n    analog begin\n        fd = \
         $fopen(\"u.txt\");\n        $fdisplay(fd, \"d %g\", V(p, n));\n        $fwrite(fd, \
         \"w\");\n        $fdebug(fd, \"g\");\n        $fclose(fd);\n        fd = fd + \
         $fopen(\"v.txt\", \"a\");\n        I(p, n) <+ 3.0 * V(p, n);\n    end\n",
    ) + &module(
        "ft_unset_twin",
        "    (* desc = \"fd\" *) integer fd;\n    analog begin\n        fd = 0;\n        I(p, n) <+ \
         3.0 * V(p, n);\n    end\n",
    );
    let steps = [(TRAN, 0.25), (TRAN, 0.75)];
    let (mut wrong, mut count) = (Vec::new(), 0);
    for (mode, (flag, ..)) in MODES.into_iter().enumerate() {
        let (libs, lib_file) = load("unset", &text, mode)?;
        let desc = find(libs, "ft_unset")?;
        let twin = run(find(libs, "ft_unset_twin")?, &[], &steps, &["fd"], &no_params)?;
        same(
            &format!("ft_unset_twin{flag}: the currents"),
            &twin.currents,
            &vec![0.75, 2.25],
            &mut wrong,
        );
        for choice in 0..8u32 {
            let given = FileEntries {
                open: choice & 1 != 0,
                close: choice & 2 != 0,
                write: choice & 4 != 0,
            };
            let has = unsafe { provide_file_entries(&lib_file, given)? };
            same(&format!("ft_unset{flag}: the symbols"), &has, &FileEntries::ALL, &mut wrong);
            let ran = run(desc, &[5, 2, 5, 2], &steps, &["fd"], &no_params);
            // every later test finds the three entries
            unsafe { provide_file_entries(&lib_file, FileEntries::ALL)? };
            let ran = ran?;
            let hand: Vec<Vec<FileCall>> = [0.25, 0.75]
                .iter()
                .map(|v| {
                    let fd = if given.open { 5 } else { 0 };
                    let mut calls = Vec::new();
                    if given.open {
                        calls.push(open("u.txt", None, 5));
                    }
                    if given.write {
                        calls.push(write(fd, &format!("d {v}\n")));
                        calls.push(write(fd, "w"));
                        calls.push(debug(fd, "g\n"));
                    }
                    if given.close {
                        calls.push(close(fd));
                    }
                    if given.open {
                        calls.push(open("v.txt", Some("a"), 2));
                    }
                    calls
                })
                .collect();
            let what = format!("ft_unset{flag}, {given:?}");
            same(&format!("{what}: the set-up"), &ran.at_setup, &Vec::new(), &mut wrong);
            same(&format!("{what}: the calls"), &ran.calls, &hand, &mut wrong);
            let fd = if given.open { 7 } else { 0 };
            same(
                &format!("{what}: the variable"),
                &ran.opvars,
                &vec![vec![fd], vec![fd]],
                &mut wrong,
            );
            same(&format!("{what}: the currents"), &ran.currents, &twin.currents, &mut wrong);
            count += 5;
        }
        count += 1;
    }
    report(&wrong, count);
    Ok(())
}

/// A library has the three symbols only if one of its modules uses a file task: with one
/// write to the standard output it has all three, without a file task none.
pub fn symbols() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    let with = module(
        "ft_sym_with",
        "    analog begin\n        $fdisplay(1, \"x\");\n        I(p, n) <+ V(p, n);\n    end\n",
    );
    let without = module(
        "ft_sym_without",
        "    analog begin\n        $strobe(\"x\");\n        I(p, n) <+ V(p, n);\n    end\n",
    );
    // two modules, of which the second one uses a file task
    let both = module("ft_sym_first", "    analog I(p, n) <+ V(p, n);\n")
        + &module(
            "ft_sym_second",
            "    integer f;\n    analog begin\n        f = $fopen(\"x\");\n        I(p, n) <+ V(p, \
             n);\n    end\n",
        );
    let (mut wrong, mut count) = (Vec::new(), 0);
    for (mode, (flag, ..)) in MODES.into_iter().enumerate() {
        // the one without first: it compiles before this batch too
        for (case, text, hand) in [
            ("sym_without", &without, FileEntries::NONE),
            ("sym_with", &with, FileEntries::ALL),
            ("sym_both", &both, FileEntries::ALL),
        ] {
            let (_, lib_file) = load(case, text, mode)?;
            let has = unsafe { provide_file_entries(&lib_file, FileEntries::ALL)? };
            same(&format!("{case}{flag}: the symbols"), &has, &hand, &mut wrong);
            count += 1;
        }
    }
    report(&wrong, count);
    Ok(())
}

/// The handle of a call is the handle of the evaluation in which the statement runs: two
/// instances of one module that are evaluated in turn, each with its own.
pub fn handles() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    let text = module(
        "ft_handles",
        "    integer f;\n    analog begin\n        f = $fopen(\"h.txt\", \"w\");\n        \
         $fdisplay(f, \"v=%g\", V(p, n));\n        $fclose(f);\n        I(p, n) <+ V(p, n);\n    \
         end\n",
    );
    let (mut wrong, mut count) = (Vec::new(), 0);
    for (mode, (flag, ..)) in MODES.into_iter().enumerate() {
        let (libs, _) = load("handles", &text, mode)?;
        let desc = find(libs, "ft_handles")?;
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
        record_files(&[3, 5, 9]);
        first.eval(&model, &mut sim1, TRAN);
        second.eval(&model, &mut sim2, TRAN);
        first.eval(&model, &mut sim1, TRAN);
        let found = take_files();
        let of = |handle: &str, fd: u32, text: &str| {
            let handle = handle.to_owned();
            vec![
                FileCall::Open {
                    handle: handle.clone(),
                    name: "h.txt".to_owned(),
                    ty: Some("w".to_owned()),
                    returned: fd,
                },
                FileCall::Write {
                    handle: handle.clone(),
                    descriptor: fd,
                    text: text.to_owned(),
                    lvl: LOG_LVL_DISPLAY,
                },
                FileCall::Close { handle, descriptor: fd },
            ]
        };
        let hand = [of("x1", 3, "v=1\n"), of("x2.sub", 5, "v=2\n"), of("x1", 9, "v=1\n")].concat();
        same(&format!("ft_handles{flag}: the calls"), &found, &hand, &mut wrong);
        count += 1;
    }
    report(&wrong, count);
    Ok(())
}
