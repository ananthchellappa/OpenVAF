//! `$fatal` on every path through the analog block, `$fatal` with a text of the operating
//! point, and `$fatal` without arguments.
//!
//! "$fatal shall generate a run-time fatal assertion error, which terminates the simulation
//! with an errorcode." (Verilog-AMS 2023, 9.7.3): a run-time error, so a module whose every
//! evaluation comes to the task is a module like any other. It is compiled, and an
//! instance of it ends the simulation with the text of the task: at its set-up where the
//! text is known there ([`every_path_compiles`]), in its first evaluation where the text
//! or the choice of the task depends on the operating point ([`every_path_in_evaluation`]).
//! A stub beside the modules of a library is the use of it: the other modules work.
//!
//! No call ends with the error and without the text ([`text_with_value`]): where the text
//! of a task depends on the operating point, the first evaluation says it and ends with
//! the error, also where nothing but a parameter decides whether the task runs. The set-up
//! ends at such a task without an error, so that nothing behind the task runs there either.
//!
//! "fatal_message_task ::= $fatal [ ( finish_number [ , message_argument { ,
//! message_argument } ] ) ] ;" (Syntax 9-7): the task without arguments, with and without
//! parentheses, is the task with the finish number alone ([`without_arguments`]).

use camino::Utf8PathBuf;
use mini_harness::Result;
use openvaf::CompilationTermination;

use crate::compile_opts;
use crate::load::{
    load_osdi_lib, osdi_str, record_log, take_log, EvalFlags, EvalRetFlags, OsdiDescriptor,
    LOG_LVL_DISPLAY, LOG_LVL_FATAL,
};

/// The module `m` between `a` and `b`, a resistor, with the declarations `decls` and the
/// statements `stmts` of its analog block
fn module(decls: &str, stmts: &str) -> String {
    format!(
        "`include \"disciplines.vams\"\n\
         module m(a, b);\n\
         \x20   inout a, b;\n\
         \x20   electrical a, b;\n\
         \x20   parameter real r = 1k from (0:inf);\n\
         \x20   parameter integer p = 1;\n\
         \x20   {decls}\n\
         \x20   analog begin\n\
         \x20       {stmts}\n\
         \x20   end\n\
         endmodule\n"
    )
}

const CONTRIBUTION: &str = "I(a, b) <+ V(a, b) / r;";

/// The modules of `text`, compiled as the file `name` of this test, or why not. Each
/// name is used once: a library that is loaded stays as it is.
fn library(
    name: &str,
    text: &str,
    compact: bool,
) -> std::result::Result<&'static [OsdiDescriptor], String> {
    let root_file = Utf8PathBuf::try_from(std::env::temp_dir())
        .map_err(|err| err.to_string())?
        .join(format!("openvaf_fatal_paths_{name}_{compact}.va"));
    std::fs::write(&root_file, text).map_err(|err| err.to_string())?;
    match openvaf::compile(&compile_opts(&root_file, compact)) {
        Ok(CompilationTermination::Compiled { lib_file }) => {
            unsafe { load_osdi_lib(&lib_file) }.map_err(|err| format!("not loaded: {err}"))
        }
        Ok(CompilationTermination::FatalDiagnostic) => Err("not compiled".to_owned()),
        Err(err) => Err(format!("not compiled: {err}")),
    }
}

fn find(libs: &'static [OsdiDescriptor], name: &str) -> &'static OsdiDescriptor {
    libs.iter()
        .find(|desc| unsafe { osdi_str(desc.name) } == name)
        .unwrap_or_else(|| panic!("module {name} was compiled"))
}

/// What a call said: the level and the text of each message
type Said = Vec<(u32, String)>;

fn said() -> Said {
    take_log().into_iter().map(|msg| (msg.lvl, msg.msg)).collect()
}

fn fatal(text: &str) -> Said {
    vec![(LOG_LVL_FATAL, text.to_owned())]
}

/// What an instance did
#[derive(Debug, PartialEq)]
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
fn stops_in_evaluation(text: &str, current: f64) -> Ran {
    Ran::Evaluated(Vec::new(), true, fatal(text), current)
}

/// Nothing ended and nothing was said: the current of the resistor
fn runs(current: f64) -> Ran {
    Ran::Evaluated(Vec::new(), false, Vec::new(), current)
}

/// An instance of `desc` with the parameter `p` as given, set up and, if that went
/// through, evaluated once with `v` volts from `a` to `b` and the flags `flags`
fn run(desc: &'static OsdiDescriptor, p: Option<i32>, v: f64, flags: EvalFlags) -> Ran {
    let model = desc.new_model();
    if let Some(p) = p {
        model.set_int_param(desc.param_id("p"), p);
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
    sim.set_voltage("a", v);
    sim.set_voltage("b", 0.0);
    record_log();
    let ret = instance.eval(&model, &mut sim, flags);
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

/// `module` of the file `name` compiles in both modes, and an instance of it does
/// `expected` for each `(p, v, flags)`; what differs goes to `wrong`
fn check(
    wrong: &mut Vec<String>,
    name: &str,
    text: &str,
    module: &str,
    expected: &[(Option<i32>, f64, EvalFlags, Ran)],
) {
    for compact in [true, false] {
        check_in(wrong, name, text, module, compact, expected)
    }
}

fn check_in(
    wrong: &mut Vec<String>,
    name: &str,
    text: &str,
    module: &str,
    compact: bool,
    expected: &[(Option<i32>, f64, EvalFlags, Ran)],
) {
    let libs = match library(name, text, compact) {
        Ok(libs) => libs,
        Err(why) => {
            wrong.push(format!("{name} compact={compact}: {why}"));
            return;
        }
    };
    let desc = find(libs, module);
    for (p, v, flags, expected) in expected {
        let ran = run(desc, *p, *v, *flags);
        if !ran.is(expected) {
            wrong.push(format!(
                "{name} compact={compact} {module} p={p:?} v={v} {flags:?}:\n    {ran:?}\n    \
                 expected {expected:?}"
            ));
        }
    }
}

fn report(wrong: Vec<String>) {
    assert!(wrong.is_empty(), "{} are not as expected:\n{}", wrong.len(), wrong.join("\n"));
}

const DC: EvalFlags = EvalFlags::ANALYSIS_DC;

/// The statement of an event of the evaluation with full Verilog-A semantics: it runs
/// where the simulator sets `flag`, and not without it
fn at_event(flag: EvalFlags) -> [(Option<i32>, f64, EvalFlags, Ran); 2] {
    [(None, 0.5, DC | flag, stops_in_evaluation("always\n", 0.0)), (None, 0.5, DC, runs(0.5e-3))]
}

/// A module whose every evaluation runs `$fatal` compiles, wherever the task stands, and
/// the set-up of an instance ends with the error and the one text of the task that the
/// parameters select. Before, each was refused: "the analog block of module 'm' never
/// ends". A good module beside a stub works.
pub fn every_path_compiles() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    let always = "$fatal(1, \"always\");";
    let function = "analog function real f;\n        input x;\n        real x;\n        begin\n            $fatal(1, \"in function\");\n            f = x;\n        end\n    endfunction";
    // the name, the declarations, the statements, the text
    let cases: [(&str, &str, String, &str); 15] = [
        ("first", "", format!("{always}\n        {CONTRIBUTION}"), "always\n"),
        ("last", "", format!("{CONTRIBUTION}\n        {always}"), "always\n"),
        ("if_one", "", format!("{CONTRIBUTION}\n        if (1) {always}"), "always\n"),
        (
            "behind_loop",
            "real x;\n    integer i;",
            format!(
                "{CONTRIBUTION}\n        x = 0;\n        for (i = 0; i < 3; i = i + 1) x = x + 1;\n        {always}"
            ),
            "always\n",
        ),
        (
            "in_loop",
            "integer i;",
            format!("{CONTRIBUTION}\n        for (i = 0; i < 3; i = i + 1) {always}"),
            "always\n",
        ),
        ("function", function, "I(a, b) <+ f(V(a, b)) / r;".to_owned(), "in function\n"),
        ("alone", "", always.to_owned(), "always\n"),
        (
            "macro",
            "",
            format!(
                "`ifndef SUPPORTED\n        $fatal(0, \"this variant is not supported\");\n`endif\n        {CONTRIBUTION}"
            ),
            "this variant is not supported\n",
        ),
        ("comparison", "", format!("{CONTRIBUTION}\n        if (1 == 1) {always}"), "always\n"),
        (
            "else_of_zero",
            "real x;",
            format!("{CONTRIBUTION}\n        if (0) x = 1; else {always}"),
            "always\n",
        ),
        ("behind_finish", "", format!("{CONTRIBUTION}\n        $finish;\n        {always}"), "always\n"),
        (
            "named_block",
            "",
            format!(
                "{CONTRIBUTION}\n        begin : blk\n            real y;\n            y = 1.0;\n            {always}\n        end"
            ),
            "always\n",
        ),
        (
            "behind_strobe",
            "(* desc = \"x\" *) real x;",
            format!(
                "x = V(a, b);\n        {CONTRIBUTION}\n        $strobe(\"before %g\", x);\n        {always}"
            ),
            "always\n",
        ),
        (
            "kept_variable",
            "real x;",
            format!(
                "x = x + 1.0;\n        {CONTRIBUTION}\n        I(a, b) <+ ddt(1n * V(a, b));\n        {always}"
            ),
            "always\n",
        ),
        (
            "constant_variable",
            "real x;",
            format!("{CONTRIBUTION}\n        x = 1.0;\n        if (x > 0.5) {always}"),
            "always\n",
        ),
    ];
    let mut wrong = Vec::new();
    for (name, decls, stmts, text) in &cases {
        let expected =
            [(None, 0.5, DC, stops_at_setup(text)), (Some(0), 0.5, DC, stops_at_setup(text))];
        check(&mut wrong, &format!("every_{name}"), &module(decls, stmts), "m", &expected);
    }

    // in an analog initial block, and the only statement of a module without ports
    let initial = format!(
        "`include \"disciplines.vams\"\nmodule m(a, b);\n    inout a, b;\n    electrical a, b;\n    parameter real r = 1k from (0:inf);\n    analog initial {always}\n    analog begin\n        {CONTRIBUTION}\n    end\nendmodule\n"
    );
    check(
        &mut wrong,
        "every_initial",
        &initial,
        "m",
        &[(None, 0.5, DC, stops_at_setup("always\n"))],
    );
    for compact in [true, false] {
        match library("every_no_ports", "module m;\nanalog $fatal(0);\nendmodule\n", compact) {
            Ok(libs) => {
                let desc = find(libs, "m");
                let model = desc.new_model();
                record_log();
                let res = model
                    .process_params()
                    .map_err(|err| format!("the model: {err}"))
                    .and_then(|()| {
                        let mut instance = model.new_instance();
                        let res = instance.mock_simulation(&model, desc.num_terminals, 300.0);
                        res.map(|_| ()).map_err(|err| err.to_string())
                    });
                let found = (res, said());
                let expected = (Err(SETUP_ERROR.to_owned()), fatal("\n"));
                if found != expected {
                    wrong.push(format!("every_no_ports compact={compact}: {found:?}"));
                }
            }
            Err(why) => wrong.push(format!("every_no_ports compact={compact}: {why}")),
        }
    }

    // a parameter selects the task: every arm of a case, both arms of an if
    let case = format!(
        "{CONTRIBUTION}\n        case (p)\n            0: $fatal(1, \"zero\");\n            1: $fatal(1, \"one\");\n            default: $fatal(1, \"other\");\n        endcase"
    );
    let expected = [
        (Some(0), 0.5, DC, stops_at_setup("zero\n")),
        (Some(1), 0.5, DC, stops_at_setup("one\n")),
        (Some(2), 0.5, DC, stops_at_setup("other\n")),
        (None, 0.5, DC, stops_at_setup("one\n")),
    ];
    check(&mut wrong, "every_case", &module("", &case), "m", &expected);
    let both = format!("{CONTRIBUTION}\n        if (p) $fatal(1, \"a\"); else $fatal(1, \"b\");");
    let expected =
        [(Some(1), 0.5, DC, stops_at_setup("a\n")), (Some(0), 0.5, DC, stops_at_setup("b\n"))];
    check(&mut wrong, "every_both_arms", &module("", &both), "m", &expected);

    // a good module and a stub in one file
    let two = "`include \"disciplines.vams\"\nmodule good(a, b);\n    inout a, b;\n    electrical a, b;\n    analog I(a, b) <+ V(a, b);\nendmodule\nmodule stub(a, b);\n    inout a, b;\n    electrical a, b;\n    analog begin\n        $fatal(0, \"module stub is not available in this library\");\n        I(a, b) <+ V(a, b);\n    end\nendmodule\n";
    for compact in [true, false] {
        match library("every_two_modules", two, compact) {
            Ok(libs) => {
                let good = run(find(libs, "good"), None, 1.0, DC);
                if !good.is(&runs(1.0)) {
                    wrong.push(format!("every_two_modules compact={compact} good: {good:?}"));
                }
                let stub = run(find(libs, "stub"), None, 1.0, DC);
                let expected = stops_at_setup("module stub is not available in this library\n");
                if stub != expected {
                    wrong.push(format!("every_two_modules compact={compact} stub: {stub:?}"));
                }
            }
            Err(why) => wrong.push(format!("every_two_modules compact={compact}: {why}")),
        }
    }
    report(wrong);
    Ok(())
}

/// Where the operating point selects the task, or an event of the evaluation does, the
/// set-up goes through and the evaluation ends with the error and the text. In a compact
/// model the statement of `@(initial_step)` and of `@(final_step)` is one of every
/// evaluation and its text is known at the set-up; with `-s` it runs at its event, as it
/// did.
pub fn every_path_in_evaluation() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    let mut wrong = Vec::new();
    let arms = format!(
        "{CONTRIBUTION}\n        if (V(a, b) > 0) $fatal(1, \"pos\"); else $fatal(1, \"neg\");"
    );
    let expected = [
        (None, 0.5, DC, stops_in_evaluation("pos\n", 0.0)),
        (None, -0.5, DC, stops_in_evaluation("neg\n", 0.0)),
        (None, 1e-9, DC, stops_in_evaluation("pos\n", 0.0)),
        (None, 0.0, DC, stops_in_evaluation("neg\n", 0.0)),
        (None, -1e3, DC, stops_in_evaluation("neg\n", 0.0)),
    ];
    check(&mut wrong, "eval_both_arms", &module("", &arms), "m", &expected);

    // every arm of a case on the sign of the potential, in an analog function
    let function = "analog function real sign;\n        input x;\n        real x;\n        begin\n            sign = 0.0;\n            if (x > 0)\n                $fatal(1, \"above\");\n            else if (x < 0)\n                $fatal(1, \"below\");\n            else\n                $fatal(1, \"at zero\");\n        end\n    endfunction";
    let expected = [
        (None, 2.0, DC, stops_in_evaluation("above\n", 0.0)),
        (None, -2.0, DC, stops_in_evaluation("below\n", 0.0)),
        (None, 0.0, DC, stops_in_evaluation("at zero\n", 0.0)),
    ];
    check(
        &mut wrong,
        "eval_function",
        &module(function, "I(a, b) <+ sign(V(a, b)) / r;"),
        "m",
        &expected,
    );

    let initial_step = format!("@(initial_step) $fatal(1, \"always\");\n        {CONTRIBUTION}");
    let final_step = format!("{CONTRIBUTION}\n        @(final_step) $fatal(1, \"always\");");
    let at_setup = [(None, 0.5, DC, stops_at_setup("always\n"))];
    check_in(&mut wrong, "eval_initial_step", &module("", &initial_step), "m", true, &at_setup);
    check_in(&mut wrong, "eval_final_step", &module("", &final_step), "m", true, &at_setup);
    // with -s: at the event, and nothing without it
    let step = at_event(EvalFlags::INITIAL_STEP);
    check_in(&mut wrong, "eval_initial_step", &module("", &initial_step), "m", false, &step);
    let step = at_event(EvalFlags::FINAL_STEP);
    check_in(&mut wrong, "eval_final_step", &module("", &final_step), "m", false, &step);
    report(wrong);
    Ok(())
}

/// A text with a value of the operating point is said by the evaluation that ends with
/// the error, once, also where a parameter alone decides whether the task runs: before,
/// the set-up ended with the error and no text. Nothing behind the task runs, in the
/// set-up either. A task whose text the set-up knows ends the set-up, as it did.
pub fn text_with_value() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    let mut wrong = Vec::new();
    // on every path
    let first = format!("$fatal(1, \"v=%g\", V(a, b));\n        {CONTRIBUTION}");
    let expected = [
        (None, 0.5, DC, stops_in_evaluation("v=0.5\n", 0.0)),
        (Some(0), -2.0, DC, stops_in_evaluation("v=-2\n", 0.0)),
        (None, 1e-12, DC, stops_in_evaluation("v=1e-12\n", 0.0)),
    ];
    check(&mut wrong, "text_first", &module("", &first), "m", &expected);
    let both = format!(
        "{CONTRIBUTION}\n        if (p) $fatal(1, \"a %g\", V(a, b)); else $fatal(1, \"b %g\", V(a, b));"
    );
    let expected = [
        (Some(1), 0.5, DC, stops_in_evaluation("a 0.5\n", 0.0)),
        (Some(0), 0.5, DC, stops_in_evaluation("b 0.5\n", 0.0)),
    ];
    check(&mut wrong, "text_both_arms", &module("", &both), "m", &expected);
    // one arm with a text that the set-up knows
    let mixed = format!(
        "{CONTRIBUTION}\n        if (p) $fatal(1, \"plain\"); else $fatal(1, \"v=%g\", V(a, b));"
    );
    let expected = [
        (Some(1), 0.5, DC, stops_at_setup("plain\n")),
        (Some(0), 0.5, DC, stops_in_evaluation("v=0.5\n", 0.0)),
    ];
    check(&mut wrong, "text_mixed_arms", &module("", &mixed), "m", &expected);

    // under a parameter
    let under = format!("{CONTRIBUTION}\n        if (p) $fatal(1, \"v=%g\", V(a, b));");
    let expected = [
        (None, 0.5, DC, stops_in_evaluation("v=0.5\n", 0.0)),
        (Some(1), 250.0, DC, stops_in_evaluation("v=250\n", 0.0)),
        (Some(0), 0.5, DC, runs(0.5e-3)),
    ];
    check(&mut wrong, "text_under_parameter", &module("", &under), "m", &expected);
    let variable =
        format!("{CONTRIBUTION}\n        x = 2.0 * V(a, b);\n        if (p) $fatal(1, \"x=%g n=%d\", x, 3);");
    let expected = [
        (Some(1), 0.5, DC, stops_in_evaluation("x=1 n=3\n", 0.0)),
        (Some(0), 0.5, DC, runs(0.5e-3)),
    ];
    check(&mut wrong, "text_variable", &module("real x;", &variable), "m", &expected);
    let time = format!("{CONTRIBUTION}\n        if (p) $fatal(1, \"t=%g\", $abstime);");
    let expected =
        [(Some(1), 0.5, DC, stops_in_evaluation("t=0\n", 0.0)), (Some(0), 0.5, DC, runs(0.5e-3))];
    check(&mut wrong, "text_time", &module("", &time), "m", &expected);
    let nested = format!(
        "{CONTRIBUTION}\n        if (p) begin\n            if (r > 500)\n                $fatal(1, \"big %g\", V(a, b));\n            else\n                $fatal(1, \"small %g\", V(a, b));\n        end"
    );
    let expected = [
        (Some(1), 0.5, DC, stops_in_evaluation("big 0.5\n", 0.0)),
        (Some(0), 0.5, DC, runs(0.5e-3)),
    ];
    check(&mut wrong, "text_nested", &module("", &nested), "m", &expected);
    let function = "analog function real chk;\n        input x;\n        real x;\n        begin\n            if (p > 0)\n                $fatal(1, \"chk %g\", x);\n            chk = x;\n        end\n    endfunction";
    let expected = [
        (Some(1), 0.5, DC, stops_in_evaluation("chk 0.5\n", 0.0)),
        (Some(0), 0.5, DC, runs(0.5e-3)),
    ];
    check(
        &mut wrong,
        "text_function",
        &module(function, "I(a, b) <+ chk(V(a, b)) / r;"),
        "m",
        &expected,
    );

    // two tasks: only the one with the value waits for the evaluation
    let two = format!(
        "{CONTRIBUTION}\n        if (p == 1) $fatal(1, \"one\");\n        if (p == 2) $fatal(1, \"two %g\", V(a, b));"
    );
    let expected = [
        (Some(1), 0.5, DC, stops_at_setup("one\n")),
        (Some(2), 0.5, DC, stops_in_evaluation("two 0.5\n", 0.0)),
        (Some(0), 0.5, DC, runs(0.5e-3)),
    ];
    check(&mut wrong, "text_two_tasks", &module("", &two), "m", &expected);

    // nothing behind the task runs: the text of the set-up behind it is not said
    let behind = format!(
        "{CONTRIBUTION}\n        if (p) $fatal(1, \"v=%g\", V(a, b));\n        $strobe(\"behind\");"
    );
    let expected = [
        (Some(1), 0.5, DC, stops_in_evaluation("v=0.5\n", 0.0)),
        (
            Some(0),
            0.5,
            DC,
            Ran::Evaluated(
                vec![(LOG_LVL_DISPLAY, "behind\n".to_owned())],
                false,
                Vec::new(),
                0.5e-3,
            ),
        ),
    ];
    check(&mut wrong, "text_behind", &module("", &behind), "m", &expected);
    // a text of the evaluation in front of the task, in its block
    let in_front = format!(
        "{CONTRIBUTION}\n        if (p) begin\n            $strobe(\"s %g\", V(a, b));\n            $fatal(1, \"f %g\", V(a, b));\n        end"
    );
    let expected = [
        (
            Some(1),
            0.5,
            DC,
            Ran::Evaluated(
                Vec::new(),
                true,
                vec![
                    (LOG_LVL_DISPLAY, "s 0.5\n".to_owned()),
                    (LOG_LVL_FATAL, "f 0.5\n".to_owned()),
                ],
                0.0,
            ),
        ),
        (Some(0), 0.5, DC, runs(0.5e-3)),
    ];
    check(&mut wrong, "text_in_front", &module("", &in_front), "m", &expected);

    // as it was: the task under the operating point, with a text and with a value
    let under_potential =
        format!("{CONTRIBUTION}\n        if (V(a, b) > 1.0) $fatal(1, \"v=%g\", V(a, b));");
    let expected =
        [(None, 2.0, DC, stops_in_evaluation("v=2\n", 0.0)), (None, 0.5, DC, runs(0.5e-3))];
    check(&mut wrong, "text_under_potential", &module("", &under_potential), "m", &expected);
    // and the task under a parameter with a text that the set-up knows
    let plain = format!("{CONTRIBUTION}\n        if (p) $fatal(1, \"p is set\");");
    let expected =
        [(Some(1), 0.5, DC, stops_at_setup("p is set\n")), (Some(0), 0.5, DC, runs(0.5e-3))];
    check(&mut wrong, "text_plain", &module("", &plain), "m", &expected);
    report(wrong);
    Ok(())
}

/// `$fatal;` and `$fatal();` compile, and say what `$fatal(0);` says: an empty line.
/// Before, both were refused for the number of their arguments.
pub fn without_arguments() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    let mut wrong = Vec::new();
    for (name, task) in
        [("bare", "$fatal;"), ("parentheses", "$fatal();"), ("number", "$fatal(0);")]
    {
        let under = format!("{CONTRIBUTION}\n        if (V(a, b) > 1.0) {task}");
        let expected =
            [(None, 2.0, DC, stops_in_evaluation("\n", 0.0)), (None, 0.5, DC, runs(0.5e-3))];
        check(&mut wrong, &format!("without_{name}"), &module("", &under), "m", &expected);
        let first = format!("{task}\n        {CONTRIBUTION}");
        let expected = [(None, 0.5, DC, stops_at_setup("\n"))];
        check(&mut wrong, &format!("without_{name}_first"), &module("", &first), "m", &expected);
    }
    report(wrong);
    Ok(())
}
