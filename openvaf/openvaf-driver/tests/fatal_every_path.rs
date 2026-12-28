//! A module whose every evaluation runs `$fatal` compiles, with a warning that names it:
//! "$fatal shall generate a run-time fatal assertion error" (Verilog-AMS 2023, 9.7.3), and
//! a stub beside the good modules of a file is the use of it. Before, the module was
//! refused with the words of a loop, "the analog block of module 'm' never ends", and the
//! file got no library.
//!
//! The compiler is run on each text in three modes, with LF and with CRLF line ends. What
//! stays refused has the message that it had: a loop that is never left, also where
//! `$fatal` stands in front of it or is its only way out, and the forms of the tasks that
//! the standard does not have. `$fatal` under a condition has no warning. What the
//! libraries do is in the tests `fatal_paths` of the crate `openvaf`.

mod refused_forms;

use std::path::{Path, PathBuf};
use std::process::Command;

use refused_forms::{compile, compiles, line_ends, MODES};

fn dir() -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("fatal_every_path");
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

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
const ALWAYS: &str = "$fatal(1, \"always\");";

/// The line under the warning
const NOTE: &str = " = $fatal stands on every way through the analog block: an instance of the module ends the simulation with its text, at the set-up of the instance or in its first evaluation";

fn warning(module: &str) -> String {
    format!("warning: every evaluation of module '{module}' runs $fatal")
}

/// `text` compiles in every mode and with both line ends: status 0, a library, no error,
/// and one warning for each of `modules` with its note, counted in one line
fn compiles_with_warnings(name: &str, text: &str, modules: &[&str]) {
    let mut expected: Vec<String> = modules.iter().map(|module| warning(module)).collect();
    expected.push(format!("warning: `{name}.va` generated {} warning", modules.len()));
    for crlf in [false, true] {
        let text = line_ends(text, crlf);
        for mode in MODES {
            let (stderr, code, written) = compile(name, &text, &[], mode);
            let what = format!("{name}, CRLF {crlf}, {mode:?}: {stderr}");
            assert_eq!(code, Some(0), "{what}");
            assert!(written, "{what}: no library was written");
            assert!(!stderr.contains("error") && !stderr.contains("panicked"), "{what}");
            assert!(!stderr.contains("never ends"), "{what}");
            let warnings: Vec<&str> =
                stderr.lines().filter(|line| line.starts_with("warning")).collect();
            assert_eq!(warnings, expected, "{what}");
            let notes = stderr.lines().filter(|line| *line == NOTE).count();
            assert_eq!(notes, modules.len(), "{what}");
        }
    }
}

/// `text` is refused in every mode and with both line ends: status 65, no library, the
/// one error `error` (the whole line), and no word about `$fatal` on every path
fn refused(name: &str, text: &str, error: &str) {
    let summary = format!("error: could not compile `{name}.va` due to 1 previous errors");
    for crlf in [false, true] {
        let text = line_ends(text, crlf);
        for mode in MODES {
            let (stderr, code, written) = compile(name, &text, &[], mode);
            let what = format!("{name}, CRLF {crlf}, {mode:?}: {stderr}");
            assert_eq!(code, Some(65), "{what}");
            assert!(!written, "{what}: a library was written");
            let errors: Vec<&str> =
                stderr.lines().filter(|line| line.starts_with("error")).collect();
            assert_eq!(errors, [error, summary.as_str()], "{what}");
            assert!(!stderr.contains("every evaluation of module"), "{what}");
            assert!(!stderr.contains("panicked"), "{what}");
        }
    }
}

const NEVER_ENDS: &str = "error: the analog block of module 'm' never ends";

/// Wherever the task stands: the first and the last statement, under a condition that is
/// always true, behind and in a loop, in an analog function, in an analog initial block,
/// in a named block, in every arm of a case and in both arms of an if, on a parameter and
/// on a potential, with a value in its text, without arguments
#[test]
fn every_path_compiles_with_one_warning() {
    let function = "analog function real f;\n        input x;\n        real x;\n        begin\n            $fatal(1, \"in function\");\n            f = x;\n        end\n    endfunction";
    let cases: [(&str, &str, String); 22] = [
        ("first", "", format!("{ALWAYS}\n        {CONTRIBUTION}")),
        ("last", "", format!("{CONTRIBUTION}\n        {ALWAYS}")),
        ("if_one", "", format!("{CONTRIBUTION}\n        if (1) {ALWAYS}")),
        (
            "behind_loop",
            "real x;\n    integer i;",
            format!(
                "{CONTRIBUTION}\n        x = 0;\n        for (i = 0; i < 3; i = i + 1) x = x + 1;\n        {ALWAYS}"
            ),
        ),
        (
            "in_loop",
            "integer i;",
            format!("{CONTRIBUTION}\n        for (i = 0; i < 3; i = i + 1) {ALWAYS}"),
        ),
        ("function", function, "I(a, b) <+ f(V(a, b)) / r;".to_owned()),
        ("alone", "", ALWAYS.to_owned()),
        (
            "macro",
            "",
            format!(
                "`ifndef SUPPORTED\n        $fatal(0, \"this variant is not supported\");\n`endif\n        {CONTRIBUTION}"
            ),
        ),
        ("comparison", "", format!("{CONTRIBUTION}\n        if (1 == 1) {ALWAYS}")),
        ("else_of_zero", "real x;", format!("{CONTRIBUTION}\n        if (0) x = 1; else {ALWAYS}")),
        ("behind_finish", "", format!("{CONTRIBUTION}\n        $finish;\n        {ALWAYS}")),
        (
            "named_block",
            "",
            format!(
                "{CONTRIBUTION}\n        begin : blk\n            real y;\n            y = 1.0;\n            {ALWAYS}\n        end"
            ),
        ),
        (
            "behind_strobe",
            "(* desc = \"x\" *) real x;",
            format!(
                "x = V(a, b);\n        {CONTRIBUTION}\n        $strobe(\"before %g\", x);\n        {ALWAYS}"
            ),
        ),
        (
            "kept_variable",
            "real x;",
            format!(
                "x = x + 1.0;\n        {CONTRIBUTION}\n        I(a, b) <+ ddt(1n * V(a, b));\n        {ALWAYS}"
            ),
        ),
        (
            "constant_variable",
            "real x;",
            format!("{CONTRIBUTION}\n        x = 1.0;\n        if (x > 0.5) {ALWAYS}"),
        ),
        (
            "case",
            "",
            format!(
                "{CONTRIBUTION}\n        case (p)\n            0: $fatal(1, \"zero\");\n            1: $fatal(1, \"one\");\n            default: $fatal(1, \"other\");\n        endcase"
            ),
        ),
        (
            "both_arms",
            "",
            format!("{CONTRIBUTION}\n        if (p) $fatal(1, \"a\"); else $fatal(1, \"b\");"),
        ),
        (
            "both_arms_potential",
            "",
            format!(
                "{CONTRIBUTION}\n        if (V(a, b) > 0) $fatal(1, \"pos\"); else $fatal(1, \"neg\");"
            ),
        ),
        ("value", "", format!("$fatal(1, \"v=%g\", V(a, b));\n        {CONTRIBUTION}")),
        ("bare", "", format!("$fatal;\n        {CONTRIBUTION}")),
        ("parentheses", "", format!("$fatal();\n        {CONTRIBUTION}")),
        ("number", "", format!("$fatal(2);\n        {CONTRIBUTION}")),
    ];
    for (name, decls, stmts) in &cases {
        compiles_with_warnings(&format!("every_{name}"), &module(decls, stmts), &["m"]);
    }

    let initial = format!(
        "`include \"disciplines.vams\"\nmodule m(a, b);\n    inout a, b;\n    electrical a, b;\n    parameter real r = 1k from (0:inf);\n    analog initial {ALWAYS}\n    analog begin\n        {CONTRIBUTION}\n    end\nendmodule\n"
    );
    compiles_with_warnings("every_initial", &initial, &["m"]);
    compiles_with_warnings("every_no_ports", "module m;\nanalog $fatal(0);\nendmodule\n", &["m"]);
}

/// In a compact model the statement of `@(initial_step)` and of `@(final_step)` is one of
/// every evaluation. With `-s` it runs at its event: no warning, as before.
#[test]
fn every_path_of_a_compact_model() {
    let cases = [
        ("initial_step", format!("@(initial_step) {ALWAYS}\n        {CONTRIBUTION}")),
        ("final_step", format!("{CONTRIBUTION}\n        @(final_step) {ALWAYS}")),
    ];
    for (name, stmts) in &cases {
        let name = format!("compact_{name}");
        let text = module("", stmts);
        let expected = [warning("m"), format!("warning: `{name}.va` generated 1 warning")];
        let compact: [&[&str]; 2] = [&[], &["-O", "0"]];
        for mode in compact {
            let (stderr, code, written) = compile(&name, &text, &[], mode);
            let what = format!("{name}, {mode:?}: {stderr}");
            assert_eq!(code, Some(0), "{what}");
            assert!(written && !stderr.contains("error"), "{what}");
            let warnings: Vec<&str> =
                stderr.lines().filter(|line| line.starts_with("warning")).collect();
            assert_eq!(warnings, expected, "{what}");
        }
        let (stderr, code, written) = compile(&name, &text, &[], &["-s"]);
        let what = format!("{name}, -s: {stderr}");
        assert_eq!(code, Some(0), "{what}");
        assert!(written && !stderr.contains("error") && !stderr.contains("warning"), "{what}");
    }
}

/// A good module and a stub in one file: a library, and the warning names the stub. Two
/// stubs have a warning each.
#[test]
fn stub_beside_a_good_module() {
    let good = "`include \"disciplines.vams\"\nmodule good(a, b);\n    inout a, b;\n    electrical a, b;\n    analog I(a, b) <+ V(a, b);\nendmodule\n";
    let stub = |name: &str| {
        format!(
            "module {name}(a, b);\n    inout a, b;\n    electrical a, b;\n    analog begin\n        $fatal(0, \"module {name} is not available in this library\");\n        I(a, b) <+ V(a, b);\n    end\nendmodule\n"
        )
    };
    compiles_with_warnings("two_modules", &format!("{good}{}", stub("stub")), &["stub"]);
    let text = format!("{}{good}{}", stub("stub1"), stub("stub2"));
    compiles_with_warnings("two_stubs", &text, &["stub1", "stub2"]);
}

/// `$fatal` that a parameter, the operating point or the time decides: no warning
#[test]
fn fatal_under_a_condition_has_no_warning() {
    let cases = [
        ("parameter", "", "if (p) $fatal(1, \"p is set\");"),
        ("potential", "", "if (V(a, b) > 1.0) $fatal(1, \"v=%g\", V(a, b));"),
        ("parameter_value", "", "if (p) $fatal(1, \"v=%g\", V(a, b));"),
        ("time", "", "if ($abstime > 1m) $fatal(1, \"late\");"),
        ("one_arm", "real x;", "if (p) $fatal(1, \"a\"); else x = 1.0;"),
        (
            "case_without_default",
            "",
            "case (p)\n            0: $fatal(1, \"zero\");\n            1: $fatal(1, \"one\");\n        endcase",
        ),
    ];
    for (name, decls, stmt) in cases {
        let stmts = format!("{CONTRIBUTION}\n        {stmt}");
        compiles(&format!("condition_{name}"), &module(decls, &stmts), &[]);
    }
}

/// A loop that is never left is refused with the words that it had, also where `$fatal`
/// stands in front of it, is its only way out, or ends the other ways through the block
#[test]
fn stays_refused() {
    let loops = [
        ("loop_alone", "x = 0.0;\n        while (1 == 1) x = x + 1.0;"),
        ("loop_or_fatal", "x = 0.0;\n        if (p) $fatal(1, \"always\"); else while (1 == 1) x = x + 1.0;"),
        ("loop_behind_fatal", "x = 0.0;\n        $fatal(1, \"always\");\n        while (1 == 1) x = x + 1.0;"),
        ("loop_with_fatal", "while (1 == 1) if (V(a, b) > 1.0) $fatal(1, \"in loop\");"),
        ("loop_left_by_fatal", "while (1 == 1) $fatal(1, \"only way out\");"),
        (
            "loop_with_fatal_or_fatal",
            "if (p) $fatal(1, \"a\"); else while (1 == 1) begin if (V(a, b) > 1.0) $fatal(1, \"in loop\"); end",
        ),
        (
            "loop_in_front_of_fatal",
            "x = 0.0;\n        if (p) while (1 == 1) x = x + 1.0;\n        $fatal(1, \"always\");",
        ),
    ];
    for (name, stmt) in loops {
        let stmts = format!("{CONTRIBUTION}\n        {stmt}");
        refused(name, &module("real x;", &stmts), NEVER_ENDS);
    }

    let under =
        |task: &str| module("", &format!("{CONTRIBUTION}\n        if (V(a, b) > 1.0) {task}"));
    let literal =
        |found: &str| format!("error: type mismatch: expected integer value but found {found}");
    refused("fatal_text_only", &under("$fatal(\"text only\");"), &literal("string literal"));
    refused("fatal_real", &under("$fatal(1.5);"), &literal("real literal"));
    refused("finish_text", &under("$finish(\"text\");"), &literal("string literal"));
    refused("stop_text", &under("$stop(\"text\");"), &literal("string literal"));
    let count = "error: invalid argument count: expected at most 1 arguments but found 2";
    refused("finish_two", &under("$finish(1, \"text\");"), count);

    let text = module("", &format!("{CONTRIBUTION}\n        while (1) {ALWAYS}"));
    refused("while_one", &text, "error[L021]: the loop is never left");
    let text = "`include \"disciplines.vams\"\nmodule m(a, b);\n    inout a, b;\n    electrical a, b;\n    parameter real r = 1k from (0:inf);\n    analog initial $stop;\n    analog begin\n        I(a, b) <+ V(a, b) / r;\n    end\nendmodule\n";
    refused("initial_stop", text, "error: '$stop' is not allowed in analog initial block");
    let bound = "analog function real need;\n        input x;\n        real x;\n        begin\n            $fatal(1, \"need\");\n            need = x;\n        end\n    endfunction\n    parameter real q = 1.0 from [0:need(2.0));";
    let always = "error: the value or the range of parameter 'q' of module 'm' always runs $fatal";
    refused("bound", &module(bound, CONTRIBUTION), always);
}

/// What the compiler wrote to stdout and to stderr for `text` with the options `args`,
/// and its exit code
fn dumped(name: &str, text: &str, args: &[&str]) -> (String, String, Option<i32>) {
    let source = dir().join(format!("{name}.va"));
    let lib = dir().join(format!("{name}.osdi"));
    std::fs::write(&source, text).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_openvaf-r"))
        .args(args)
        .arg("-o")
        .arg(&lib)
        .arg(&source)
        .output()
        .unwrap();
    let _ = std::fs::remove_file(&lib);
    let _ = std::fs::remove_file(&source);
    let text = |bytes: &[u8]| String::from_utf8_lossy(bytes).into_owned();
    (text(&out.stdout), text(&out.stderr), out.status.code())
}

/// Each dump is printed once, and is of the module that is compiled: a variable that is
/// assigned behind the task is kept from one evaluation to the next there. No value of
/// the set-up is left without its place.
#[test]
fn dumps_are_printed_once() {
    const HIDDEN: &str = "Hidden state of m\n";
    const UNOPT: &str = "Unoptimized MIR (no DAE) of m\n";
    const WITH_DAE: &str = "Partially optimized MIR (with DAE) of m\n";
    const DUMPS: [&str; 3] = [
        "Optimized model setup MIR of m\n",
        "Optimized instance setup MIR of m\n",
        "Optimized evaluation MIR of m\n",
    ];
    let all = ["-s", "--dump-hs", "--dump-unopt-mir", "--dump-mir"];
    let compact = ["--dump-unopt-mir", "--dump-mir"];

    let stmts = format!("{ALWAYS}\n        x = x + 1.0;\n        I(a, b) <+ x * V(a, b) / r;");
    let (stdout, stderr, code) = dumped("dump_every", &module("real x;", &stmts), &all);
    let what = format!("dump_every: {stderr}\n{stdout}");
    assert_eq!(code, Some(0), "{what}");
    assert_eq!(stdout.matches(HIDDEN).count(), 1, "{what}");
    assert!(stdout.contains("Hidden state of m\n  x\n"), "{what}");
    for header in [UNOPT, WITH_DAE].into_iter().chain(DUMPS) {
        assert_eq!(stdout.matches(header).count(), 1, "{header}{what}");
    }
    assert!(!stdout.contains("undefined in cache"), "{what}");
    let (stdout, stderr, code) = dumped("dump_every_compact", &module("real x;", &stmts), &compact);
    let what = format!("dump_every_compact: {stderr}\n{stdout}");
    assert_eq!(code, Some(0), "{what}");
    for header in [UNOPT, WITH_DAE].into_iter().chain(DUMPS) {
        assert_eq!(stdout.matches(header).count(), 1, "{header}{what}");
    }
    assert!(!stdout.contains("undefined in cache"), "{what}");

    // as it was: the task under a parameter, and a module that is refused
    let stmts =
        format!("{CONTRIBUTION}\n        x = x + 1.0;\n        if (p) $fatal(1, \"p is set\");");
    let (stdout, stderr, code) = dumped("dump_condition", &module("real x;", &stmts), &all);
    let what = format!("dump_condition: {stderr}\n{stdout}");
    assert_eq!(code, Some(0), "{what}");
    assert_eq!(stdout.matches(HIDDEN).count(), 1, "{what}");
    for header in [UNOPT, WITH_DAE].into_iter().chain(DUMPS) {
        assert_eq!(stdout.matches(header).count(), 1, "{header}{what}");
    }
    for (name, stmt) in [
        ("dump_loop_or_fatal", "if (p) $fatal(1, \"always\"); else while (1 == 1) x = x + 1.0;"),
        ("dump_loop_behind_fatal", "$fatal(1, \"always\");\n        while (1 == 1) x = x + 1.0;"),
    ] {
        let stmts = format!("{CONTRIBUTION}\n        x = 0.0;\n        {stmt}");
        let (stdout, stderr, code) = dumped(name, &module("real x;", &stmts), &all);
        let what = format!("{name}: {stderr}\n{stdout}");
        assert_eq!(code, Some(65), "{what}");
        assert_eq!(stdout.matches(HIDDEN).count(), 1, "{what}");
        assert_eq!(stdout.matches(UNOPT).count(), 1, "{what}");
        assert_eq!(stdout.matches(WITH_DAE).count(), 0, "{what}");
    }
}

// Added after the seal of this file, which is the 379 lines above: guards of what the
// compiler refuses today, written when probes of the change showed what could let them
// through. Their expectation is today's refusal.

/// A loop that goes round for ever where no `$fatal` has run stays refused, also where
/// every other way through the block ends with the task. What stands behind a `$fatal`
/// does not run: an assignment there leaves no loop.
#[test]
fn loop_beside_fatal_stays_refused() {
    let arm = "if (p) begin $fatal(1, \"always\"); x = 1.0; end";
    let loops = [
        // without the task the loop is reached with x = 0
        (
            "loop_behind_arm",
            "integer i;\n    real x;",
            format!("x = 0.0;\n        {arm}\n        while (x < 0.5) i = i + 1;"),
        ),
        // the same loop, which a `$fatal` of its own leaves
        (
            "loop_with_fatal_behind_arm",
            "real x;",
            format!(
                "x = 0.0;\n        {arm}\n        while (x < 0.5) begin if (V(a, b) > 1.0) $fatal(1, \"in loop\"); end"
            ),
        ),
        // the assignment that would leave the loop stands behind the task
        (
            "loop_left_behind_fatal",
            "integer i;",
            "i = 0;\n        while (i == 0) begin\n            if (p) begin $fatal(1, \"a\"); i = 1; end\n        end"
                .to_owned(),
        ),
    ];
    for (name, decls, stmt) in &loops {
        let stmts = format!("{CONTRIBUTION}\n        {stmt}");
        refused(name, &module(decls, &stmts), NEVER_ENDS);
    }
}

/// A variable that keeps its value from one evaluation to the next and that a task reads,
/// or the condition of a task: with `-s` the search for the hidden state came to the
/// module without an end and looked for the final value of the variable, which no block
/// makes. The compiler panicked there, in front of the check of the end. The final value
/// has no reader: no evaluation follows one that does not end.
///
/// What makes this test red: on a compiler that refuses `$fatal` on every path it is the
/// refusal "the analog block of module 'm' never ends" of the first run, which is without
/// `-s`, and not the panic. The panic (status 101 of the runs with `-s`) makes it red
/// where such a module compiles and the search still looks for that final value.
#[test]
fn every_path_with_hidden_state() {
    let cases = [
        (
            "read_by_strobe",
            "real x;",
            format!("{CONTRIBUTION}\n        $strobe(\"%g\", x);\n        x = x + 1.0;\n        {ALWAYS}"),
        ),
        (
            "condition_of_strobe",
            "real x;",
            format!(
                "if (x > 0.5) $strobe(\"big\");\n        x = V(a, b);\n        {CONTRIBUTION}\n        {ALWAYS}"
            ),
        ),
        (
            "condition_of_fatal",
            "real x;",
            format!(
                "{CONTRIBUTION}\n        if (x > 0.5) $fatal(1, \"a\"); else begin x = V(a, b); $fatal(1, \"b\"); end"
            ),
        ),
        (
            "read_by_fatal",
            "real x;",
            format!("{CONTRIBUTION}\n        $fatal(1, \"x=%g\", x);\n        x = V(a, b);"),
        ),
        (
            "counted",
            "integer n;",
            format!(
                "{CONTRIBUTION}\n        n = n + 1;\n        if (n > 3) $strobe(\"n=%d\", n);\n        {ALWAYS}"
            ),
        ),
        (
            "counted_text",
            "real x;",
            format!("{CONTRIBUTION}\n        x = x + 1.0;\n        $fatal(1, \"x=%g\", x);"),
        ),
    ];
    for (name, decls, stmts) in &cases {
        compiles_with_warnings(&format!("hidden_{name}"), &module(decls, stmts), &["m"]);
    }

    // a loop that is never left, where the same search panicked: refused like any other
    let stmts = format!(
        "if (x > 0.5) $strobe(\"big\");\n        x = V(a, b);\n        {CONTRIBUTION}\n        while (1 == 1) x = x + 1.0;"
    );
    refused("hidden_loop", &module("real x;", &stmts), NEVER_ENDS);
}

// Added at the merge of the batch, for two places that the review of the change found
// without a test.

/// Refused in every mode, alone in the analog block and behind a contribution
fn loop_in_one_arm(name: &str, stmt: &str) {
    refused(name, &module("real x;", stmt), NEVER_ENDS);
    let stmts = format!("{CONTRIBUTION}\n        {stmt}");
    refused(&format!("{name}_contribution"), &module("real x;", &stmts), NEVER_ENDS);
}

/// Two loops that only the search for a way to the end without `$fatal` refuses
/// (`Context::ends_without_fatal`; the later check of the end, which refuses the loops of
/// `stays_refused`, comes too late for them). The first: a loop that the task alone
/// leaves in one arm, where the other arm ends with the task. Without that search the
/// compiler ended with a panic in the code generation.
#[test]
fn loop_left_by_fatal_in_one_arm_stays_refused() {
    let stmt = "if (p > 0) begin while (1 == 1) $fatal(0, \"a\"); end else $fatal(0, \"b\");";
    loop_in_one_arm("loop_left_by_fatal_in_one_arm", stmt);
}

/// The second: a loop behind the task in one arm. Without that search the module
/// compiled, with the warning of a module whose every evaluation runs the task.
#[test]
fn loop_behind_fatal_in_one_arm_stays_refused() {
    let stmt = "x = 0.0;\n        if (p > 0) $fatal(0, \"a\"); else begin $fatal(0, \"b\"); while (1 == 1) x = x + 1.0; end";
    loop_in_one_arm("loop_behind_fatal_in_one_arm", stmt);
}

/// With `-s` a variable that a statement of `@(initial_step)` behind the task sets is no
/// hidden state: the statements of the set-up are looked for in the module as it is
/// compiled, where the flow goes on behind the task, as in the module with the task
/// under a parameter. Looked for in the module that ends at the task, the statement is
/// not found, and the variable is kept from one evaluation to the next.
#[test]
fn initial_step_behind_the_task_keeps_no_state() {
    const HIDDEN: &str = "Hidden state of m\n";
    let behind = "@(initial_step) x = 3.0;\n        I(a, b) <+ x * V(a, b) / r;";
    let dump = |name: &str, task: &str| {
        let stmts = format!("{task}\n        {behind}");
        let (stdout, stderr, code) = dumped(name, &module("real x;", &stmts), &["-s", "--dump-hs"]);
        let what = format!("{name}: {stderr}\n{stdout}");
        assert_eq!(code, Some(0), "{what}");
        assert_eq!(stdout.matches(HIDDEN).count(), 1, "{what}");
        assert!(!stdout.contains("Hidden state of m\n  x\n"), "x is hidden state: {what}");
        stdout
    };
    let every = dump("initial_behind", ALWAYS);
    let under = dump("initial_behind_parameter", "if (p) $fatal(1, \"p is set\");");
    assert_eq!(every, under, "the hidden state with the task on every path and under a parameter");
}
