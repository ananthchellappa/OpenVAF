use std::path::Path;

use basedb::lints::LintLevel;
use basedb::AbsPathBuf;
use expect_test::expect_file;
use hir::CompilationDB;
use mini_harness::{harness, Result};
use stdx::{ignore_dev_tests, ignore_never, is_va_file, openvaf_test_data, project_root};

fn integration_test(dir: &Path) -> Result {
    let name = dir.file_name().unwrap().to_str().unwrap().to_lowercase();
    let main_file = dir.join(format!("{name}.va"));

    let db =
        CompilationDB::new_fs(AbsPathBuf::assert(main_file.canonicalize().unwrap()), &[], &[], &[])
            .unwrap();
    expect_file![dir.join("frontend.log")].assert_eq(&db.compilation_unit().test_diagnostics(&db));

    Ok(())
}

/// Lint levels a UI test sets the way the command line does (`--warn <lint>` etc.),
/// for lints that are off by default.
fn cli_lints(file: &Path) -> Vec<(String, LintLevel)> {
    match file.file_stem().and_then(|stem| stem.to_str()) {
        Some("reserved_module_name") => vec![("reserved_module_name".to_owned(), LintLevel::Warn)],
        // --deny event_value_not_kept --allow event_value_not_solved
        Some("event_value_cli") => vec![
            ("event_value_not_kept".to_owned(), LintLevel::Deny),
            ("event_value_not_solved".to_owned(), LintLevel::Allow),
        ],
        _ => Vec::new(),
    }
}

fn ui_test(file: &Path) -> Result {
    let db = CompilationDB::new_fs(
        AbsPathBuf::assert(file.canonicalize().unwrap()),
        &[],
        &[],
        &cli_lints(file),
    )
    .unwrap();
    let actual = db.compilation_unit().test_diagnostics(&db);
    expect_file![file.with_extension("log")].assert_eq(&actual);
    Ok(())
}

/// A UI test whose source says what is wrong: a line that ends in the comment
/// `// error: <message>` gets exactly one error with that message, and no other line
/// gets one.
fn annotated_test(file: &Path) -> Result {
    let db = CompilationDB::new_fs(
        AbsPathBuf::assert(file.canonicalize().unwrap()),
        &[],
        &[],
        &cli_lints(file),
    )
    .unwrap();
    let actual = db.compilation_unit().test_diagnostics(&db);
    let src = std::fs::read_to_string(file).unwrap();
    let mut expected: Vec<(usize, String)> = src
        .lines()
        .enumerate()
        .filter_map(|(i, line)| Some((i + 1, line.split_once(ANNOTATION)?.1.trim().to_owned())))
        .collect();

    // error: <message>
    //   --> /<file>:<line>:<column>
    let place = format!("--> /{}:", file.file_name().unwrap().to_str().unwrap());
    let mut found = Vec::new();
    let mut lines = actual.lines();
    while let Some(line) = lines.next() {
        // a lint that is denied has its code: error[L021]: <message>
        let lint = || line.strip_prefix("error[")?.split_once("]: ").map(|(_, message)| message);
        let Some(message) = line.strip_prefix("error: ").or_else(lint) else { continue };
        let line = lines
            .next()
            .and_then(|line| line.split_once(&place))
            .and_then(|(_, pos)| pos.split(':').next()?.parse().ok())
            .unwrap_or_else(|| panic!("the error '{message}' is in {}", file.display()));
        found.push((line, message.to_owned()));
    }
    expected.sort();
    found.sort();
    assert_eq!(found, expected, "(line, error) of {}", file.display());
    Ok(())
}

const ANNOTATION: &str = "// error: ";

fn is_annotated(file: &Path) -> bool {
    is_va_file(file) && std::fs::read_to_string(file).map_or(false, |src| src.contains(ANNOTATION))
}

/// A UI test of the lints about a value from an event statement (`event_value_*.va`). The
/// source says where they are raised: a line that ends in the comment
/// `// warns: <lint> [compact] [full]` gets exactly one warning of that lint, and one that
/// ends in `// denied: <lint> [compact] [full]` exactly one error of it, in the modes that are
/// named (in both if none is), and no other line gets a diagnostic of these lints. A line
/// with two diagnostics has two such comments.
///
/// The file is compiled as a compact model, which is what [`ui_test`] records in
/// `<name>.log`, and with full Verilog-A semantics (`-s`), which is recorded here in
/// `<name>.full.log`.
fn event_value_test(file: &Path) -> Result {
    lint_lines_test(file, &["event_value_not_kept", "event_value_not_solved"], true)
}

/// A UI test of the lint `contribution_discarded` (`contribution_discarded*.va`), with the
/// comments of [`event_value_test`]. The lint is the same with `-s` and without, and both
/// are compiled.
fn contribution_discarded_test(file: &Path) -> Result {
    lint_lines_test(file, &["contribution_discarded"], false)
}

/// A UI test of the lints about flow probes (`flow_probe*.va`), with the comments of
/// [`event_value_test`]: `trivial_probe`, a flow probe that is a short across a branch with
/// a contribution, and `probe_potential_and_flow`, the potential and the flow of a probe
/// branch. The lints are the same with `-s` and without, and both are compiled.
fn flow_probe_test(file: &Path) -> Result {
    lint_lines_test(file, &["trivial_probe", "probe_potential_and_flow"], false)
}

/// The lines of `file` with a `// warns: <lint>` or `// denied: <lint>` comment, and no other
/// line, get a diagnostic of one of `lints`, compiled as a compact model and with full
/// Verilog-A semantics (see [`event_value_test`]). `full_log` records the diagnostics of
/// the latter in `<name>.full.log`.
fn lint_lines_test(file: &Path, lints: &[&str], full_log: bool) -> Result {
    let src = std::fs::read_to_string(file).unwrap();
    let code = |lint: &str| {
        let data = basedb::lints::builtin::ALL
            .iter()
            .find(|data| data.name == lint)
            .unwrap_or_else(|| panic!("the lint '{lint}' is not registered"));
        format!("L{:03}", data.documentation_id)
    };
    for (mode, full) in [("compact", false), ("full", true)] {
        let mut expected: Vec<(usize, String, String)> = Vec::new();
        for (i, line) in src.lines().enumerate() {
            // one comment for each diagnostic of the line
            for comment in line.split("// ").skip(1) {
                let mut words = comment.split_whitespace();
                let severity = match words.next() {
                    Some("warns:") => "warning",
                    Some("denied:") => "error",
                    _ => continue,
                };
                let lint = words.next().unwrap();
                let modes: Vec<&str> = words.collect();
                if modes.is_empty() || modes.contains(&mode) {
                    expected.push((i + 1, severity.to_owned(), code(lint)));
                }
            }
        }

        let mut db = CompilationDB::new_fs(
            AbsPathBuf::assert(file.canonicalize().unwrap()),
            &[],
            &[],
            &cli_lints(file),
        )
        .unwrap();
        db.set_full_semantics_flag(full).unwrap();
        let actual = db.compilation_unit().test_diagnostics(&db);

        // warning[L019]: <message>
        //   --> /<file>:<line>:<column>
        let codes: Vec<String> = lints.iter().map(|lint| code(lint)).collect();
        let place = format!("--> /{}:", file.file_name().unwrap().to_str().unwrap());
        let mut found = Vec::new();
        let mut lines = actual.lines();
        while let Some(line) = lines.next() {
            let Some((severity, rest)) = line.split_once('[') else { continue };
            let Some((code, _)) = rest.split_once("]: ") else { continue };
            if !matches!(severity, "warning" | "error") || !codes.iter().any(|it| it == code) {
                continue;
            }
            let line = lines
                .next()
                .and_then(|line| line.split_once(&place))
                .and_then(|(_, pos)| pos.split(':').next()?.parse().ok())
                .unwrap_or_else(|| panic!("the place of '{line}' is in {}", file.display()));
            found.push((line, severity.to_owned(), code.to_owned()));
        }
        expected.sort();
        found.sort();
        assert_eq!(
            found,
            expected,
            "(line, severity, lint) of {} compiled {}",
            file.display(),
            if full { "with full semantics (-s)" } else { "as a compact model" }
        );
        if full && full_log {
            expect_file![file.with_extension("full.log")].assert_eq(&actual);
        }
    }
    Ok(())
}

/// The lints about a value from an event statement walk each statement of the analog block
/// once, the statement of a loop like that of an `if`: their time does not grow with the
/// depth of the loops. (Walking the statement of a loop twice doubled it with every level:
/// 22 loops around one read took 27 seconds, 24 take minutes.)
fn event_value_nested_loops() -> Result {
    const DEPTH: usize = 24;
    let mut src = String::from(
        "`include \"disciplines.vams\"\nmodule m(in, out);\n    inout in, out;\n    electrical in, out;\n    real x, acc;\n",
    );
    let counters: Vec<String> = (0..DEPTH).map(|k| format!("i{k}")).collect();
    src += &format!("    integer {};\n    analog begin\n        acc = 0;\n", counters.join(", "));
    src += "        @(cross(V(in) - 0.5, +1)) x = V(in);\n";
    for i in &counters {
        src += &format!("        for ({i} = 0; {i} < 1; {i} = {i} + 1) begin\n");
    }
    src += "        acc = acc + x;\n";
    src += &"        end\n".repeat(DEPTH);
    src += "        V(out) <+ x + 0*acc;\n    end\nendmodule\n";

    let start = std::time::Instant::now();
    let db = CompilationDB::new_virtual(&src).unwrap();
    let actual = db.compilation_unit().test_diagnostics(&db);
    let elapsed = start.elapsed();
    // the sample and hold is found under the loops
    assert_eq!(actual.matches("warning[L019]").count(), 1, "{actual}");
    assert_eq!(actual.matches("warning[").count() + actual.matches("error").count(), 1, "{actual}");
    assert!(elapsed.as_secs() < 30, "{DEPTH} nested loops took {elapsed:?}");
    Ok(())
}

/// The lint `contribution_discarded` walks the statement of a loop once, and looks through
/// it once more for what the pass before has contributed: its time grows with the depth of
/// the loops times the size of the block, not by a factor with every level.
fn contribution_discarded_nested_loops() -> Result {
    const DEPTH: usize = 24;
    let mut src = String::from(
        "`include \"disciplines.vams\"\nmodule m(a, b);\n    inout a, b;\n    electrical a, b;\n",
    );
    let counters: Vec<String> = (0..DEPTH).map(|k| format!("i{k}")).collect();
    src += &format!("    integer {};\n    analog begin\n", counters.join(", "));
    for i in &counters {
        src += &format!("        for ({i} = 0; {i} < 1; {i} = {i} + 1) begin\n");
    }
    src += "        I(a, b) <+ V(a, b) * 1m;\n        V(a, b) <+ 1.0;\n";
    src += &"        end\n".repeat(DEPTH);
    src += "    end\nendmodule\n";

    let start = std::time::Instant::now();
    let db = CompilationDB::new_virtual(&src).unwrap();
    let actual = db.compilation_unit().test_diagnostics(&db);
    let elapsed = start.elapsed();
    // the potential discards the flow of its pass, and the flow the potential of the pass
    // before
    assert_eq!(actual.matches("warning[L023]").count(), 2, "{actual}");
    assert_eq!(actual.matches("warning[").count() + actual.matches("error").count(), 2, "{actual}");
    assert!(elapsed.as_secs() < 30, "{DEPTH} nested loops took {elapsed:?}");
    Ok(())
}

/// The forms of a vector branch that are not supported (Verilog-AMS 2023, 3.12), each
/// declared in a module that does not use it: a range on the name of the branch, a part of
/// a bus as a terminal (`a[1:2]`, `a[0+:2]`, `a[3-:2]`), a bit of a bus that a constant
/// expression selects, the branch of a bus port, and a bus of an instance as a terminal.
/// Each is refused with the errors that are listed here, in this order, and with no other
/// diagnostic. A message is listed by how it starts: the parser lists every token that it
/// expects. These are the messages that the forms had before a branch could have a bus as
/// a terminal; `openvaf/tests/vector_branch` has that none of them compiles where an
/// element is used.
fn vector_branch_not_supported() -> Result {
    const NOT_CONSTANT: &str = "bit-select index is not a constant expression";
    const NOT_FOUND: &str = "'w' was not found in 'x1'";
    let cases: [(&str, &[&str]); 10] = [
        ("branch (a, b) br[0:3];", &["unexpected token '['; expected ',' or ';'"]),
        ("branch (a[1:2], b[1:2]) br;", &["unexpected token ':'; expected ']'"]),
        ("branch (a[0+:2], b[0+:2]) br;", &["unexpected token ':'; expected '('", NOT_CONSTANT]),
        ("branch (a[3-:2], b[3-:2]) br;", &["unexpected token ':'; expected '('", NOT_CONSTANT]),
        ("branch (a[2-1], b[0]) s;", &[NOT_CONSTANT]),
        ("branch (a[2-1], b) br;", &[NOT_CONSTANT]),
        (
            "branch (<a>) pa;",
            &["a branch of the bus port 'a' is a vector branch, which is not supported"],
        ),
        ("vb_leaf x1(a[0], b[0]);\n    branch (x1.w, b) br;", &[NOT_FOUND]),
        ("vb_leaf x1(a[0], b[0]);\n    branch (a, x1.w) br;", &[NOT_FOUND]),
        // a net of an instance alone is no terminal of a branch, a bus or not
        (
            "vb_leaf x1(a[0], b[0]);\n    branch (x1.w) br;",
            &["illegal expr was used to declare a branch node!", NOT_FOUND],
        ),
    ];
    for (items, expected) in cases {
        let src = format!(
            r#"`include "disciplines.vams"
module vb_leaf(p, q);
    inout p, q;
    electrical p, q;
    electrical [0:1] w;
    analog begin
        I(p, w[0]) <+ 1m*V(p, w[0]);
        I(w[0], w[1]) <+ 1m*V(w[0], w[1]);
        I(w[1], q) <+ 1m*V(w[1], q);
    end
endmodule

module vb_top(a, b);
    inout [0:3] a, b;
    electrical [0:3] a, b;
    {items}
    analog I(a[0], b[0]) <+ 1m*V(a[0], b[0]);
endmodule
"#
        );
        let db = CompilationDB::new_virtual(&src).unwrap();
        let actual = db.compilation_unit().test_diagnostics(&db);
        let found: Vec<&str> =
            actual.lines().filter_map(|line| line.strip_prefix("error: ")).collect();
        assert_eq!(found.len(), expected.len(), "{items}: {actual}");
        for (found, expected) in found.iter().zip(expected) {
            assert!(found.starts_with(expected), "{items}: '{found}' is not '{expected}'");
        }
        assert_eq!(actual.matches("warning").count(), 0, "{items}: {actual}");
    }
    Ok(())
}

fn is_event_value_test(file: &Path) -> bool {
    is_va_file(file)
        && file
            .file_stem()
            .and_then(|stem| stem.to_str())
            .map_or(false, |stem| stem.starts_with("event_value"))
}

fn is_contribution_discarded_test(file: &Path) -> bool {
    is_va_file(file)
        && file
            .file_stem()
            .and_then(|stem| stem.to_str())
            .map_or(false, |stem| stem.starts_with("contribution_discarded"))
}

fn is_flow_probe_test(file: &Path) -> bool {
    is_va_file(file)
        && file
            .file_stem()
            .and_then(|stem| stem.to_str())
            .map_or(false, |stem| stem.starts_with("flow_probe"))
}

harness! {
    Test::from_dir_filtered("integration", &integration_test, &Path::is_dir, &ignore_dev_tests, &project_root().join("integration_tests")),
    Test::from_dir_filtered("ui", &ui_test, &is_va_file, &ignore_never, &openvaf_test_data("ui")),
    Test::from_dir_filtered("annotated", &annotated_test, &is_annotated, &ignore_never, &openvaf_test_data("ui")),
    Test::from_dir_filtered("event_value", &event_value_test, &is_event_value_test, &ignore_never, &openvaf_test_data("ui")),
    Test::from_dir_filtered("contribution_discarded", &contribution_discarded_test, &is_contribution_discarded_test, &ignore_never, &openvaf_test_data("ui")),
    Test::from_dir_filtered("flow_probe", &flow_probe_test, &is_flow_probe_test, &ignore_never, &openvaf_test_data("ui")),
    Test::new("event_value_nested_loops", &event_value_nested_loops),
    Test::new("contribution_discarded_nested_loops", &contribution_discarded_nested_loops),
    Test::new("vector_branch_not_supported", &vector_branch_not_supported)
}
