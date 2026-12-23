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
        // --allow file_task_in_event
        Some("file_task_in_event_allowed") => {
            vec![("file_task_in_event".to_owned(), LintLevel::Allow)]
        }
        // --deny file_task_in_event
        Some("file_task_in_event_denied") => {
            vec![("file_task_in_event".to_owned(), LintLevel::Deny)]
        }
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

/// A UI test of what the value of a parameter may read (`param_const*.va`), compiled with
/// full Verilog-A semantics (`-s`): the diagnostics are those of the compact model, which
/// [`ui_test`] records in `<name>.log`.
fn param_const_test(file: &Path) -> Result {
    let mut db = CompilationDB::new_fs(
        AbsPathBuf::assert(file.canonicalize().unwrap()),
        &[],
        &[],
        &cli_lints(file),
    )
    .unwrap();
    db.set_full_semantics_flag(true).unwrap();
    let actual = db.compilation_unit().test_diagnostics(&db);
    expect_file![file.with_extension("log")].assert_eq(&actual);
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

/// A UI test of the lint `access_same_net` (`access_same_net*.va`), an access function with
/// the same net twice, with the comments of [`event_value_test`]. The lint is the same with
/// `-s` and without, and both are compiled.
fn access_same_net_test(file: &Path) -> Result {
    lint_lines_test(file, &["access_same_net"], false)
}

/// A UI test of the lint `file_task_in_event` (`file_task_in_event*.va`), a file task in the
/// statement of a global event, with the comments of [`event_value_test`]. The lint is
/// raised without `-s` only; both modes are compiled.
fn file_task_in_event_test(file: &Path) -> Result {
    lint_lines_test(file, &["file_task_in_event"], false)
}

/// A UI test of the lint `variant_const_simparam` in an analog initial block
/// (`simparam_initial*.va`), with the comments of [`event_value_test`]. The lint is raised
/// there with `-s` only, where the set-up of the instance runs the block; both modes are
/// compiled, and the diagnostics with `-s` are recorded in `<name>.full.log`.
fn simparam_initial_test(file: &Path) -> Result {
    lint_lines_test(file, &["variant_const_simparam"], true)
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

/// A module with the bus ports `a` and `b` of four nets that declares `items` and does not
/// use them, behind a module `vb_leaf` with the bus `w` that `items` can have an instance of
fn vector_branch_source(items: &str) -> String {
    format!(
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
    )
}

/// The errors of [`vector_branch_source`] with `items` are those of `expected`, in this
/// order, and there is no other diagnostic. A message is listed by how it starts: the
/// parser lists every token that it expects.
fn vector_branch_errors(items: &str, expected: &[&str]) {
    let db = CompilationDB::new_virtual(&vector_branch_source(items)).unwrap();
    let actual = db.compilation_unit().test_diagnostics(&db);
    let found: Vec<&str> = actual.lines().filter_map(|line| line.strip_prefix("error: ")).collect();
    assert_eq!(found.len(), expected.len(), "{items}: {actual}");
    for (found, expected) in found.iter().zip(expected) {
        assert!(found.starts_with(expected), "{items}: '{found}' is not '{expected}'");
    }
    assert_eq!(actual.matches("warning").count(), 0, "{items}: {actual}");
}

/// The forms of a vector branch that are not supported (Verilog-AMS 2023, 3.12), each
/// declared in a module that does not use it: a bus of an instance as a terminal. Each is
/// refused with the errors that are listed here, in this order, and with no other
/// diagnostic. These are the messages that the forms had before a branch could have a bus
/// as a terminal; `openvaf/tests/vector_branch` has that none of them compiles where an
/// element is used.
///
/// This is what the compiler did before the rest of the declaration (a part of a bus, a
/// constant expression as the index of a bit, a range on the name: [`vector_branch_forms`])
/// and before the branch of a bus port ([`port_branch_of_a_bus_port`]), and what it does
/// with them: the test passes before and after.
fn vector_branch_not_supported() -> Result {
    const NOT_FOUND: &str = "'w' was not found in 'x1'";
    let cases: [(&str, &[&str]); 3] = [
        ("vb_leaf x1(a[0], b[0]);\n    branch (x1.w, b) br;", &[NOT_FOUND]),
        ("vb_leaf x1(a[0], b[0]);\n    branch (a, x1.w) br;", &[NOT_FOUND]),
        // a net of an instance alone is no terminal of a branch, a bus or not
        (
            "vb_leaf x1(a[0], b[0]);\n    branch (x1.w) br;",
            &["illegal expr was used to declare a branch node!", NOT_FOUND],
        ),
    ];
    for (items, expected) in cases {
        vector_branch_errors(items, expected);
    }
    Ok(())
}

/// The rest of the declaration of a vector branch (Verilog-AMS 2023, Syntax 3-9), each form
/// declared in a module that does not use it: a part of a bus as a terminal
/// ("net_identifier [ constant_range_expression ]"), a bit of a bus that a constant
/// expression selects ("net_identifier [ constant_expression ]") and a range on the name of
/// the branch ("branch_identifier [ range ]") are declared without a diagnostic.
///
/// An indexed part (`a[0+:2]`, `a[3-:2]`) is not supported. It is one error for the
/// declaration, however many terminals have one: what the parser says of it at the port
/// of an instance (`bus2 x1(a[0+:2], b);`), [`INDEXED`].
fn vector_branch_forms() -> Result {
    for items in [
        "branch (a, b) br[0:3];",
        "branch (a, b) br[3:0];",
        "branch (a, b) p[1:4], q[4:1];",
        "branch (a[1:2], b[1:2]) br;",
        "branch (a[2:1], b[0:1]) br;",
        "branch (a[1:2], b[0]) br;",
        "branch (a[1:2]) br;",
        "branch (a[1:2], b[3:2]) br[7:6];",
        "branch (a[2-1], b[0]) s;",
        "branch (a[2-1], b) br;",
        "branch (a[1+1]) s;",
    ] {
        vector_branch_errors(items, &[]);
    }
    for items in [
        "branch (a[0+:2], b[0+:2]) br;",
        "branch (a[3-:2], b[3-:2]) br;",
        "branch (a[0+:2], b[0]) br;",
        "branch (b[0], a[3-:2]) br;",
        "branch (a[0+:2]) br;",
    ] {
        vector_branch_errors(items, &[INDEXED]);
    }
    Ok(())
}

/// The branch of a bus port (Verilog-AMS 2023, 3.12.1: "A port branch is a vector branch if
/// the port identifier is a vector port."), declared in a module that does not use it: no
/// diagnostic, with a range on its name as well.
fn port_branch_of_a_bus_port() -> Result {
    for items in [
        "branch (<a>) pa;",
        "branch (<a>) pa, pb;",
        "branch (<a>) pa[0:3];",
        "branch (<b>) pb[4:1], pc;",
    ] {
        vector_branch_errors(items, &[]);
    }
    Ok(())
}

/// A module with the bus ports `a` and `b` of four nets, the scalar ports `c` and `d`, the
/// bus `e` of three nets and the bus `w` of two nets that are no ports, the scalar net `n`
/// that is no port, the parameter `k` and the variable `x`. It declares `items` and has
/// `body` in its analog block. In front of it there is a module `vb_bus2` whose first port is
/// a bus of two nets, which `items` can have an instance of.
fn vector_branch_use_source(items: &str, body: &str) -> String {
    format!(
        r#"`include "disciplines.vams"
module vb_bus2(p, q);
    inout [0:1] p;
    inout q;
    electrical [0:1] p;
    electrical q;
    analog begin
        I(p[0], q) <+ 1m*V(p[0], q);
        I(p[1], q) <+ 1m*V(p[1], q);
    end
endmodule

module vb_use(a, b, c, d);
    inout [0:3] a, b;
    inout c, d;
    electrical [0:3] a, b;
    electrical c, d;
    electrical [0:2] e;
    electrical [0:1] w;
    electrical n;
    parameter integer k = 1;
    real x;
    {items}
    analog begin
        {body}
        I(a[0], b[0]) <+ 1m*V(a[0], b[0]);
        I(e[0], e[1]) <+ 1m*V(e[0], e[1]);
        I(w[0], w[1]) <+ 1m*V(w[0], w[1]);
        I(n, c) <+ 1m*V(n, c);
    end
endmodule
"#
    )
}

/// What is wrong with the diagnostics of [`vector_branch_use_source`], if anything: the
/// errors are those of `expected`, in this order, and there is no warning. A message is
/// the whole first line of an error, or how it starts where `expected` has it with `...`
/// at its end (the parser lists every token that it expects).
fn vector_branch_use_errors(items: &str, body: &str, expected: &[&str]) -> Option<String> {
    let db = CompilationDB::new_virtual(&vector_branch_use_source(items, body)).unwrap();
    let actual = db.compilation_unit().test_diagnostics(&db);
    let found: Vec<&str> = actual.lines().filter_map(|line| line.strip_prefix("error: ")).collect();
    let is = |(found, expected): (&&str, &&str)| match expected.strip_suffix("...") {
        Some(start) => found.starts_with(start),
        None => found == expected,
    };
    let same = found.len() == expected.len() && found.iter().zip(expected).all(is);
    let warnings = actual.matches("warning").count();
    (!same || warnings != 0).then(|| {
        format!("`{items}` with `{body}`: expected {expected:#?}, found {found:#?}\n{actual}")
    })
}

/// Every case of `cases` (the items, the body and the errors of
/// [`vector_branch_use_errors`]) is as it is expected: all that are not are listed.
fn vector_branch_use_cases(cases: &[(&str, &str, &[&str])]) {
    let wrong: Vec<String> = cases
        .iter()
        .filter_map(|(items, body, expected)| vector_branch_use_errors(items, body, expected))
        .collect();
    assert!(wrong.is_empty(), "{} of {} cases:\n{}", wrong.len(), cases.len(), wrong.join("\n"));
}

/// What is said of an indexed part select (`a[0+:2]`, `a[3-:2]`: "constant_base_expression
/// +: width_constant_expression", Verilog-AMS 2023, A.8.4 `constant_range_expression`),
/// which is not supported: one error that names the form and says how it is written
/// instead.
const INDEXED: &str = "an indexed part select (`+:`, `-:`) is not supported here; write both \
                       bounds, `[left:right]`";

/// A declaration of a branch with a malformed terminal is that one error of the parser,
/// whatever the other terminal is: a scalar net behind (or in front of) the malformed
/// terminal is a terminal, and no name of a branch. The names of the declaration are
/// declared, and a use of one in the analog block is no error of its own.
fn vector_branch_malformed_terminal() -> Result {
    const USE: &str = "I(a[0], c) <+ 1m*V(a[0], c);
        I(br[0]) <+ 1m*V(br[0]);
        x = V(br[1]) + V(c);";
    const PART_OF_PART: &str = "unexpected token '['; expected ','";
    const BIT_THEN_PART: &str = "unexpected token ':'; expected ']'";
    const NO_COMMA: &str = "unexpected token identifier; expected ','";
    vector_branch_use_cases(&[
        // the module as it is, and with a declaration that has nothing wrong
        ("", "", &[]),
        ("branch (a[0:1], c) br;", USE, &[]),
        ("branch (a[0+:2], c) br;", "", &[INDEXED]),
        ("branch (a[0+:2], c) br;", USE, &[INDEXED]),
        ("branch (a[3-:2], c) br;", USE, &[INDEXED]),
        ("branch (c, a[0+:2]) br;", USE, &[INDEXED]),
        ("branch (c, a[3-:2]) br;", USE, &[INDEXED]),
        ("branch (a[0+:2], c) br;", "x = V(br) + V(c);", &[INDEXED]),
        ("branch (a[0+:2], c) br, bq;", "x = V(br[0]) + V(bq[1]) + V(c);", &[INDEXED]),
        ("branch (a[0:3][1:2], c) br;", "", &[PART_OF_PART]),
        ("branch (a[0:3][1:2], c) br;", USE, &[PART_OF_PART]),
        ("branch (c, a[0:3][1:2]) br;", USE, &[PART_OF_PART]),
        ("branch (a[0][1:2], c) br;", USE, &[BIT_THEN_PART]),
        ("branch (a[0:1] c) br;", USE, &[NO_COMMA]),
    ]);
    Ok(())
}

/// An indexed part select is one error with the same words wherever a part or a range is
/// written with it: as a terminal of a branch, as the range on the name of a branch, and
/// at the port of an instance. A declaration with two of them is one error.
fn indexed_part_select() -> Result {
    vector_branch_use_cases(&[
        ("branch (a[0+:2]) br;", "", &[INDEXED]),
        ("branch (a[3-:2], b[3-:2]) br;", "", &[INDEXED]),
        ("branch (a[0 +: 2], b[1:0]) br;", "", &[INDEXED]),
        ("branch (a, b) br[0+:4];", "", &[INDEXED]),
        ("branch (a, b) br[3-:4];", "", &[INDEXED]),
        ("branch (a, b) p[0:3], q[0+:4];", "", &[INDEXED]),
        ("branch (a[0+:2], b[0:1]) br[0+:2];", "", &[INDEXED]),
        ("branch (a, b) br[0+:4];", "x = V(br[0]) + V(br[3]);", &[INDEXED]),
        ("vb_bus2 x1(a[0+:2], c);", "", &[INDEXED]),
        ("vb_bus2 x1(a[1-:2], c);", "", &[INDEXED]),
        // a part with both bounds is what is supported in these places
        ("branch (a[0:1], b[1:0]) br[1:2];\n    vb_bus2 x1(a[0:1], c);", "", &[]),
    ]);
    Ok(())
}

/// A port branch of a part of a port (`branch (<a[0:1]>) px;`) is the one error of the
/// parser: a port branch is declared for a port.
fn port_branch_of_a_part() -> Result {
    const PART: &str = "unexpected token ':'; expected ']'";
    vector_branch_use_cases(&[
        ("branch (<a[0:1]>) px;", "", &[PART]),
        ("branch (<a[0:1]>) px;", "x = I(px) + I(<a[0]>);", &[PART]),
    ]);
    Ok(())
}

/// Every mistake of a declaration of a branch is reported once, and no error follows from
/// another one. Which errors there are does not depend on the order of the terminals: two
/// terminals that are both wrong are both reported, in the order that they are written.
fn vector_branch_mistakes_once() -> Result {
    const BIT_A7: &str = "bit-select index 7 is out of range for bus 'a[0:3]'";
    const BIT_B7: &str = "bit-select index 7 is out of range for bus 'b[0:3]'";
    const BIT_B9: &str = "bit-select index 9 is out of range for bus 'b[0:3]'";
    const PART_A: &str = "bus slice 'a[3:4]' is outside the declared range of 'a'";
    const PART_B: &str = "bus slice 'b[5:6]' is outside the declared range of 'b'";
    const BOUNDS: &str = "bus slice 'a[0:k]' requires constant integer bounds";
    const NO_BUS: &str = "bus slice 'c[0:1]' does not name a bus";
    const INDEX: &str = "bit-select index is not a constant expression";
    const NOT_FOUND: &str = "'nosuch' was not found in the current scope";
    const NO_PORT: &str = "expected a port reference but no direction was declared for net 'w'";
    vector_branch_use_cases(&[
        ("branch (a[7], b[5:6]) x1;", "", &[BIT_A7, PART_B]),
        ("branch (b[5:6], a[7]) x1;", "", &[PART_B, BIT_A7]),
        ("branch (a[3:4], b[5:6]) x1;", "", &[PART_A, PART_B]),
        ("branch (b[5:6], a[3:4]) x1;", "", &[PART_B, PART_A]),
        ("branch (c[0:1], a[7]) x1;", "", &[NO_BUS, BIT_A7]),
        ("branch (a[7], c[0:1]) x1;", "", &[BIT_A7, NO_BUS]),
        ("branch (a[0:k], b[7]) x1;", "", &[BOUNDS, BIT_B7]),
        ("branch (b[7], a[0:k]) x1;", "", &[BIT_B7, BOUNDS]),
        ("branch (a[k], b[5:6]) x1;", "", &[INDEX, PART_B]),
        ("branch (b[5:6], a[k]) x1;", "", &[PART_B, INDEX]),
        ("branch (b[5:6], a[k]) x1, x2;", "", &[PART_B, INDEX]),
        ("branch (a[0:k], b[k]) x1;", "", &[BOUNDS, INDEX]),
        // a bit that is outside its bus is that one error, for a declaration with two names
        // as well (the first batch had "'a[7]' was not found" behind it)
        ("branch (a[7], b[9]) x1;", "", &[BIT_A7, BIT_B9]),
        ("branch (a[7], c) x1;", "", &[BIT_A7]),
        ("branch (a[7], c) x1, x2;", "", &[BIT_A7]),
        // a range on the name is not held against terminals that are not there
        ("branch (nosuch, c) x1[0:3];", "", &[NOT_FOUND]),
        ("branch (c, nosuch) x1[0:3];", "", &[NOT_FOUND]),
        ("branch (<w>) pw[0:5];", "", &[NO_PORT]),
        ("branch (<w>) pw[0:5];", "x = I(pw[5]);", &[NO_PORT]),
        ("branch (<w>) pw[0:1];", "", &[NO_PORT]),
        // two names with a range of the wrong size are two mistakes
        (
            "branch (a, b) x1[0:2], x2[0:4];",
            "",
            &[
                "the range [0:2] of the vector branch 'x1' has 3 indices for 4 elements",
                "the range [0:4] of the vector branch 'x2' has 5 indices for 4 elements",
            ],
        ),
    ]);
    Ok(())
}

/// A use of a branch whose declaration was refused is no error of its own: the declaration
/// is the one error, where the branch is read and where it is the destination of a
/// contribution. A part of a bus that is none (outside its bus, of no bus, with a bound
/// that is no constant), a range on the name of the wrong size or with a bound that is no
/// constant, a range on a scalar branch, a bit that is outside its bus. Another mistake
/// of the statement is reported as it is.
fn vector_branch_refused_uses() -> Result {
    const OUTSIDE: &str = "bus slice 'a[3:4]' is outside the declared range of 'a'";
    const NO_BUS: &str = "bus slice 'c[0:1]' does not name a bus";
    const BOUNDS: &str = "bus slice 'a[0:k]' requires constant integer bounds";
    const SIZE: &str = "the range [0:4] of the vector branch 'br' has 5 indices for 4 elements";
    const RANGE: &str = "the range of a vector branch is not a constant expression";
    const SCALAR: &str = "the branch 'br' has the range [0:1] and no vector terminal";
    const BIT: &str = "bit-select index 7 is out of range for bus 'a[0:3]'";
    const READ: &str = "x = V(br[0]);";
    const CONTRIBUTION: &str = "I(br[0]) <+ 1m*V(br[0]);";
    vector_branch_use_cases(&[
        ("branch (a[3:4], c) br;", READ, &[OUTSIDE]),
        ("branch (a[3:4], c) br;", CONTRIBUTION, &[OUTSIDE]),
        ("branch (c[0:1], d) br;", READ, &[NO_BUS]),
        ("branch (c[0:1], d) br;", CONTRIBUTION, &[NO_BUS]),
        ("branch (a[0:k], c) br;", READ, &[BOUNDS]),
        ("branch (a[0:k], c) br;", CONTRIBUTION, &[BOUNDS]),
        ("branch (a, b) br[0:4];", "x = V(br[4]) + V(br[0]);", &[SIZE]),
        ("branch (a, b) br[0:4];", "I(br[4]) <+ 1m*V(br[4]);", &[SIZE]),
        ("branch (a, b) br[5:k];", "x = V(br[5]) + V(br[0]);", &[RANGE]),
        ("branch (a, b) br[5:k];", "I(br[5]) <+ 1m*V(br[5]);", &[RANGE]),
        ("branch (c, d) br[0:1];", READ, &[SCALAR]),
        ("branch (c, d) br[0:1];", CONTRIBUTION, &[SCALAR]),
        ("branch (a[7], c) br;", "x = V(br);", &[BIT]),
        ("branch (a[7], c) br;", "I(br) <+ 1m*V(br);", &[BIT]),
        // by a path as well
        ("branch (a[3:4], c) br;", "x = V(vb_use.br[0]);", &[OUTSIDE]),
        // the name beside it in the declaration is a vector branch as it is declared
        ("branch (a, b) good[0:3], br[0:4];", "x = V(good[3]) + V(br[4]);", &[SIZE]),
        (
            "branch (a, b) good[0:3], br[0:4];",
            "x = V(good[4]) + V(br[4]);",
            &[SIZE, "vector branch index out of range"],
        ),
        // what else is wrong with the statement is reported
        (
            "branch (a[3:4], c) br;",
            "x = V(br[0]) + V(nosuch);",
            &[OUTSIDE, "'nosuch' was not found in the current scope"],
        ),
    ]);
    Ok(())
}

/// The whole text of the diagnostics of [`vector_branch_use_source`]
fn vector_branch_use_diagnostics(items: &str, body: &str) -> String {
    let db = CompilationDB::new_virtual(&vector_branch_use_source(items, body)).unwrap();
    db.compilation_unit().test_diagnostics(&db)
}

/// The index of a bit of a bus as a terminal of a branch is a constant expression
/// ("net_identifier [ constant_expression ]", Verilog-AMS 2023, Syntax 3-9), and the error
/// for one that is none says so: `a[1+1]` is a bit, `a[k+1]` with a parameter is none.
fn branch_bit_index_help() -> Result {
    assert_eq!(vector_branch_use_diagnostics("branch (a[1+1], c) br;", ""), "");
    let actual = vector_branch_use_diagnostics("branch (a[k+1], c) br;", "");
    assert_eq!(actual.matches("error").count(), 1, "{actual}");
    for line in [
        "error: bit-select index is not a constant expression\n",
        "^ expected a constant integer expression\n",
        "= help: the index is an integer expression that is known when the module is compiled: \
         a parameter, a variable and a genvar have no value in a declaration\n",
    ] {
        assert!(actual.contains(line), "'{line}' is not in:\n{actual}");
    }
    assert!(!actual.contains("literal"), "{actual}");
    Ok(())
}

/// A port branch of a net that is no port: the message names the net between two quotes,
/// a scalar net as a bus.
fn port_branch_of_a_net() -> Result {
    vector_branch_use_cases(&[
        (
            "branch (<n>) pn;",
            "",
            &["expected a port reference but no direction was declared for net 'n'"],
        ),
        (
            "branch (<w>) pw;",
            "",
            &["expected a port reference but no direction was declared for net 'w'"],
        ),
    ]);
    Ok(())
}

/// An index outside the range on the name of a vector branch names that range where the
/// element is written with a path as well (`vb_use.br[0]`), as it does without the path.
/// Without a range on the name, the path to an element that is not there is what the path
/// to a bit of a bus that is not there is (ui/vector_branch_path_errors.va).
fn vector_branch_index_by_path() -> Result {
    vector_branch_use_cases(&[
        ("branch (a, b) br[1:4];", "x = V(vb_use.br[1]) + V(vb_use.br[4]);", &[]),
        ("branch (a, b) br;", "x = V(vb_use.br[0]) + V(vb_use.br[3]);", &[]),
        ("branch (a, b) br;", "x = V(vb_use.br[7]);", &["'br[7]' was not found in 'vb_use'"]),
    ]);
    const ERROR: &str = "error: vector branch index out of range\n";
    for (items, element, index, help) in [
        ("branch (a, b) br[1:4];", "br[0]", 0, "this vector branch has the range [1:4]\n"),
        ("branch (a, b) br[1:4];", "vb_use.br[0]", 0, "this vector branch has the range [1:4]\n"),
        ("branch (a, b) br[4:1];", "vb_use.br[5]", 5, "this vector branch has the range [4:1]\n"),
    ] {
        let actual = vector_branch_use_diagnostics(items, &format!("x = V({element});"));
        assert_eq!(actual.matches("error").count(), 1, "{element}: {actual}");
        for line in [ERROR, &format!("^ index {index} out of range\n"), &format!("= help: {help}")]
        {
            assert!(actual.contains(line), "{element}: '{line}' is not in:\n{actual}");
        }
    }
    Ok(())
}

/// A part of one net (`a[2:2]`) is a vector of one element: the branch is a vector branch
/// with the element `br[0]`, and its name without an index is no branch. (A module that is
/// written for a part of N nets does not change its meaning at N = 1.)
fn vector_branch_part_of_one_net() -> Result {
    vector_branch_use_cases(&[
        ("branch (a[2:2], c) br;", "I(br[0]) <+ 1m*V(br[0]);", &[]),
        ("branch (a[2:2], c) br;", "x = V(br);", &["'br' requires a bit-select [i]"]),
        ("branch (a[2:2], c) br;", "x = V(br[1]);", &["vector branch index out of range"]),
    ]);
    Ok(())
}

/// The first line of each error of [`vector_branch_use_source`]: of its diagnostics, or of
/// what refuses a port connection of one of its instances (a file with such a connection
/// is not read as modules, `CompilationDB::new_virtual` fails with what is wrong).
fn vector_branch_use_first_lines(items: &str, body: &str) -> Vec<String> {
    first_lines(&vector_branch_use_source(items, body))
}

/// The first line of each error of the file `source`: of its diagnostics, or of what
/// refuses a port connection of one of its instances.
fn first_lines(source: &str) -> Vec<String> {
    let said = match CompilationDB::new_virtual(source) {
        Ok(db) => db.compilation_unit().test_diagnostics(&db),
        // the first message of a refusal has no "error: " in front of it: who prints it
        // writes that
        Err(refused) => format!("error: {refused}"),
    };
    said.lines().filter_map(|line| line.strip_prefix("error: ")).map(str::to_owned).collect()
}

/// A bound of a part of a bus is a constant integer expression, with the operators that the
/// index of a bit and the range on the name of a branch have: a shift, a comparison, `?:`
/// and the logic and bit operators beside `+ - * / %`. That is so where the part is a
/// terminal of a branch and where it is at the port of an instance, alone and in a
/// concatenation. Each bound here is 1: the part has two nets, which the range on the name
/// of the branch and the two bits of the port hold it against.
///
/// What has no value when the module is compiled is no bound, in both places and in the
/// same words: a parameter, a variable, a real, a string, `**`, a division by zero, a shift
/// by 32 bits, a sum that does not fit in 32 bits, also below one of the operators.
fn bus_part_bounds_by_operators() -> Result {
    const USE: &str = "I(br[5]) <+ 1m*V(br[5]);\n        I(br[6]) <+ 2m*V(br[6]);";
    let mut wrong = Vec::new();
    for bound in [
        "1<<0",
        "2>>1",
        "1>0",
        "0<1",
        "(2<=2)",
        "3>=3",
        "2==2",
        "0!=1",
        "(1>0)?1:0",
        "(1==0)?7:1",
        "1&&1",
        "0||1",
        "3&1",
        "1|0",
        "1^0",
        "(-2)~^0",
    ] {
        for (items, body) in [
            (format!("branch (a[0:{bound}], c) br[5:6];"), USE),
            (format!("branch (c, a[{bound}:0]) br[5:6];"), USE),
            (format!("vb_bus2 x1(a[0:{bound}], c);"), ""),
            (format!("vb_bus2 x1(a[{bound}:0], c);"), ""),
            (format!("vb_bus2 x1({{a[0:{bound}]}}, c);"), ""),
        ] {
            let said = vector_branch_use_first_lines(&items, body);
            if !said.is_empty() {
                wrong.push(format!("`{items}`: {said:?}"));
            }
        }
    }
    assert!(wrong.is_empty(), "{} parts are refused:\n{}", wrong.len(), wrong.join("\n"));

    for bound in [
        "k",
        "x",
        "1.5",
        "\"1\"",
        "1**1",
        "1/0",
        "1<<32",
        "2147483647+1",
        "k<<1",
        "(k>0)?1:0",
        "(1>0)?1.0:0",
        "nosuch",
    ] {
        let message = format!("bus slice 'a[0:{bound}]' requires constant integer bounds");
        for items in [
            format!("branch (a[0:{bound}], c) br;"),
            format!("vb_bus2 x1(a[0:{bound}], c);"),
            format!("vb_bus2 x1({{a[0:{bound}]}}, c);"),
        ] {
            assert_eq!(vector_branch_use_first_lines(&items, ""), [message.clone()], "`{items}`");
        }
    }
    Ok(())
}

/// What is wrong with a part of a bus is said in the same words where the part is a
/// terminal of a branch and where it is at the port of an instance: it is one error, and
/// its first line is the same text in both places. A part outside the range of its bus, in
/// either direction; a bound that is no constant integer; a base that is no bus of the
/// module. A bound that is no constant is what is said of a part that has no bus either.
fn bus_part_refusals_in_both_places() -> Result {
    for (part, message) in [
        ("a[3:4]", "bus slice 'a[3:4]' is outside the declared range of 'a'"),
        ("a[4:3]", "bus slice 'a[4:3]' is outside the declared range of 'a'"),
        ("a[-1:0]", "bus slice 'a[-1:0]' is outside the declared range of 'a'"),
        ("a[7:9]", "bus slice 'a[7:9]' is outside the declared range of 'a'"),
        ("a[3:2+2]", "bus slice 'a[3:2+2]' is outside the declared range of 'a'"),
        ("a[0:k]", "bus slice 'a[0:k]' requires constant integer bounds"),
        ("a[k:1]", "bus slice 'a[k:1]' requires constant integer bounds"),
        ("a[0:1.5]", "bus slice 'a[0:1.5]' requires constant integer bounds"),
        ("a[0:1/0]", "bus slice 'a[0:1/0]' requires constant integer bounds"),
        ("c[0:1]", "bus slice 'c[0:1]' does not name a bus"),
        ("nosuch[0:1]", "bus slice 'nosuch[0:1]' does not name a bus"),
        ("n[0:0]", "bus slice 'n[0:0]' does not name a bus"),
        ("k[0:1]", "bus slice 'k[0:1]' does not name a bus"),
        ("vb_use.a[0:1]", "bus slice 'vb_use.a[0:1]' does not name a bus"),
        ("c[0:k]", "bus slice 'c[0:k]' requires constant integer bounds"),
        ("nosuch[k:1]", "bus slice 'nosuch[k:1]' requires constant integer bounds"),
    ] {
        let terminal = vector_branch_use_first_lines(&format!("branch ({part}, c) br;"), "");
        let port = vector_branch_use_first_lines(&format!("vb_bus2 x1({part}, c);"), "");
        assert_eq!(terminal, [message], "`{part}` as a terminal of a branch");
        assert_eq!(port, terminal, "`{part}` at the port of an instance");
    }
    Ok(())
}

/// A name with two indices (`a[0][1]`) is no net: a bit of a bus has one index. As a
/// terminal of a branch it is one error at the declaration, whatever the other terminal is,
/// in the words that it has at the port of an instance, and a use of the branch is no error
/// of its own. Another mistake of the declaration is reported beside it, in the order that
/// the terminals are written.
fn vector_branch_bit_of_a_bit() -> Result {
    const TWO: &str = "'a[0][1]' is not a net: a bit of a bus has one index";
    const BIT_B7: &str = "bit-select index 7 is out of range for bus 'b[0:3]'";
    const PART_B: &str = "bus slice 'b[5:6]' is outside the declared range of 'b'";
    const INDEX: &str = "bit-select index is not a constant expression";
    const CONTRIBUTION: &str = "I(br) <+ 1m*V(br);";
    const ELEMENT: &str = "I(br[0]) <+ 1m*V(br[0]);";
    vector_branch_use_cases(&[
        ("branch (a[0][1], c) br;", "", &[TWO]),
        ("branch (a[0][1], c) br;", CONTRIBUTION, &[TWO]),
        ("branch (a[0][1], c) br;", "x = V(br);", &[TWO]),
        ("branch (a[0][1], c) br;", "x = V(br) + I(br);", &[TWO]),
        ("branch (c, a[0][1]) br;", CONTRIBUTION, &[TWO]),
        ("branch (c, a[0][1]) br;", "x = V(br);", &[TWO]),
        // the other terminal is a bit, a bus, a part of a bus, the ground
        ("branch (a[0][1], b[2]) br;", CONTRIBUTION, &[TWO]),
        ("branch (a[0][1], b) br;", ELEMENT, &[TWO]),
        ("branch (b, a[0][1]) br;", "x = V(br[3]);", &[TWO]),
        ("branch (a[0][1], b[1:2]) br;", ELEMENT, &[TWO]),
        ("branch (a[0][1]) br;", CONTRIBUTION, &[TWO]),
        ("branch (a[0][1]) br;", "x = V(br);", &[TWO]),
        // once for two names, and a range on a name is not held against it
        ("branch (a[0][1], c) br, bq;", "x = V(br) + V(bq);", &[TWO]),
        ("branch (a[0][1], b) br[0:3];", "x = V(br[3]);", &[TWO]),
        // three indices, a scalar net, both terminals
        (
            "branch (a[0][1][2], c) br;",
            CONTRIBUTION,
            &["'a[0][1][2]' is not a net: a bit of a bus has one index"],
        ),
        (
            "branch (c[0][1], d) br;",
            CONTRIBUTION,
            &["'c[0][1]' is not a net: a bit of a bus has one index"],
        ),
        (
            "branch (a[0][1], b[1][0]) br;",
            CONTRIBUTION,
            &[TWO, "'b[1][0]' is not a net: a bit of a bus has one index"],
        ),
        // another mistake of the declaration, in the order that the terminals are written
        ("branch (a[0][1], b[7]) br;", CONTRIBUTION, &[TWO, BIT_B7]),
        ("branch (b[7], a[0][1]) br;", CONTRIBUTION, &[BIT_B7, TWO]),
        ("branch (a[0][1], b[5:6]) br;", ELEMENT, &[TWO, PART_B]),
        ("branch (b[5:6], a[0][1]) br;", ELEMENT, &[PART_B, TWO]),
        ("branch (a[0][1], b[k]) br;", CONTRIBUTION, &[TWO, INDEX]),
        ("branch (b[k], a[0][1]) br;", CONTRIBUTION, &[INDEX, TWO]),
        // what else is wrong with the statement is reported
        (
            "branch (a[0][1], c) br;",
            "x = V(br) + V(nosuch);",
            &[TWO, "'nosuch' was not found in the current scope"],
        ),
    ]);
    // the words of the port of an instance
    for items in ["vb_bus2 x1(a[0][1], c);", "vb_bus2 x1({a[0][1], a[0]}, c);"] {
        assert_eq!(vector_branch_use_first_lines(items, ""), [TWO], "`{items}`");
    }
    assert_eq!(vector_branch_use_first_lines("branch (a[0][1], c) br;", ""), [TWO]);
    Ok(())
}

/// A module `pc_top` with the bus port `a` of four nets and the scalar port `c`, the
/// parameter `k`, the local parameter `lp`, the genvar `g`, the integer `v` and the real
/// `x`, which has `items`. In front of it there are the modules that `items` can have an
/// instance of: `pc_one` with the scalar ports `p` and `q`; `pc_bus2`, whose port `p` is a
/// bus of two nets; `pc_loop`, which is `pc_bus2` with the bits of `p` selected by the
/// genvar of a loop; `pc_in2` and `pc_in4`, whose port `d` is an input bus of two and of
/// four nets.
fn port_constant_source(items: &str) -> String {
    format!(
        r#"`include "disciplines.vams"
module pc_one(p, q);
    inout p, q;
    electrical p, q;
    analog I(p, q) <+ 3m*V(p, q);
endmodule

module pc_bus2(p, q);
    inout [0:1] p;
    inout q;
    electrical [0:1] p;
    electrical q;
    analog begin
        I(p[0], q) <+ 1m*V(p[0], q);
        I(p[1], q) <+ 2m*V(p[1], q);
    end
endmodule

module pc_loop(p, q);
    inout [0:1] p;
    inout q;
    electrical [0:1] p;
    electrical q;
    genvar i;
    analog begin
        for (i = 0; i < 2; i = i + 1)
            I(p[i], q) <+ (i + 1)*1m*V(p[i], q);
    end
endmodule

module pc_in2(d, q);
    input [0:1] d;
    inout q;
    electrical [0:1] d;
    electrical q;
    analog begin
        I(d[0], q) <+ 1m*V(d[0], q);
        I(d[1], q) <+ 2m*V(d[1], q);
    end
endmodule

module pc_in4(d, q);
    input [0:3] d;
    inout q;
    electrical [0:3] d;
    electrical q;
    analog begin
        I(d[0], q) <+ 1m*V(d[0], q);
        I(d[1], q) <+ 2m*V(d[1], q);
        I(d[2], q) <+ 3m*V(d[2], q);
        I(d[3], q) <+ 4m*V(d[3], q);
    end
endmodule

module pc_top(a, c);
    inout [0:3] a;
    inout c;
    electrical [0:3] a;
    electrical c;
    parameter integer k = 1;
    localparam integer lp = 1;
    genvar g;
    integer v;
    real x;
    {items}
    analog I(a[3], c) <+ 1m*V(a[3], c);
endmodule
"#
    )
}

/// The first line of each error of [`port_constant_source`]
fn port_constant_first_lines(items: &str) -> Vec<String> {
    first_lines(&port_constant_source(items))
}

/// The index of a bit at the port of an instance is a constant integer expression with the
/// operators that a bound of a part of a bus has there ([`bus_part_bounds_by_operators`]): a
/// shift, a comparison, `?:` and the logic and bit operators beside `+ - * / %`. Each index
/// here is 1. The net of the port is known where the instance is read: also where the
/// module of the instance selects the bits of its port by the genvar of a loop, which it
/// can where the port is connected to the bits of one bus in their order or against it.
///
/// A bit outside of its bus is one error at the port, whatever the operators of its index.
fn port_bit_index_by_operators() -> Result {
    let mut wrong = Vec::new();
    for index in [
        "1<<0",
        "2>>1",
        "1>0",
        "0<1",
        "(2<=2)",
        "3>=3",
        "2==2",
        "0!=1",
        "(1>0)?1:0",
        "(1==0)?7:1",
        "1&&1",
        "0||1",
        "3&1",
        "1|0",
        "1^0",
        "(-2)~^0",
    ] {
        for items in [
            format!("pc_one x1(a[{index}], c);"),
            format!("pc_one x1(.q(c), .p(a[{index}]));"),
            format!("pc_bus2 x1({{a[{index}], a[0]}}, c);"),
            format!("pc_loop x1({{a[{index}], a[0]}}, c);"),
            format!("pc_loop x1({{a[2], a[{index}]}}, c);"),
        ] {
            let said = port_constant_first_lines(&items);
            if !said.is_empty() {
                wrong.push(format!("`{items}`: {said:?}"));
            }
        }
    }
    for index in ["7", "3+4", "-1", "0-1", "1<<5", "(1>0)?7:0", "(1<0)-1", "4|1", "!0<<2"] {
        let message = format!("'a[{index}]' is outside the declared range of 'a'");
        for items in
            [format!("pc_one x1(a[{index}], c);"), format!("pc_bus2 x1({{a[{index}], a[0]}}, c);")]
        {
            let said = port_constant_first_lines(&items);
            if said != [message.clone()] {
                wrong.push(format!("`{items}`: {said:?}"));
            }
        }
    }
    assert!(wrong.is_empty(), "{} cases:\n{}", wrong.len(), wrong.join("\n"));
    Ok(())
}

/// The replication constant of a concatenation at the port of an instance is a constant
/// integer expression with the same operators. Each constant here is 2: two copies of one
/// net at an input port of two bits, of a part of two nets at one of four bits, and of one
/// net between two others.
///
/// A constant that such an operator makes is held against the port as its value is: no
/// copy, alone (the concatenation has no net) and beside two nets (it "is ignored",
/// Verilog-AMS 2023, 4.2.13); three copies at a port of two bits; more copies than any port
/// has bits; and a replication at an inout port.
fn replication_constant_by_operators() -> Result {
    let mut wrong = Vec::new();
    for count in [
        "1<<1",
        "4>>1",
        "(1>0)+(2>1)",
        "(2<=2)+(0<1)",
        "(2==2)+(0!=1)",
        "(1>0)?2:0",
        "(1==0)?7:2",
        "(1&&1)+(0||1)",
        "3&2",
        "2|0",
        "3^1",
        "(-3)~^0",
    ] {
        for items in [
            format!("pc_in2 x1({{{count}{{a[1]}}}}, c);"),
            format!("pc_in4 x1({{{count}{{a[1:2]}}}}, c);"),
            format!("pc_in4 x1({{a[0], {{{count}{{a[1]}}}}, a[2]}}, c);"),
        ] {
            let said = port_constant_first_lines(&items);
            if !said.is_empty() {
                wrong.push(format!("`{items}`: {said:?}"));
            }
        }
    }
    let cases: [(&str, &[&str]); 7] = [
        (
            "pc_in2 x1({1>2{a[1]}}, c);",
            &["the concatenation '{1>2{a[1]}}' has no net to connect to port 'd'"],
        ),
        (
            "pc_in2 x1({(1>2)?2:0{a[1]}}, c);",
            &["the concatenation '{(1>2)?2:0{a[1]}}' has no net to connect to port 'd'"],
        ),
        ("pc_in2 x1({a[0], {1>2{a[2]}}, a[1]}, c);", &[]),
        ("pc_in2 x1({a[0], {(1>2)?2:0{a[2]}}, a[1]}, c);", &[]),
        (
            "pc_in2 x1({(1<<1)+1{a[1]}}, c);",
            &["width mismatch connecting '{(1<<1)+1{a[1]}}' (3 nets) to bus port 'd' (2 bits)"],
        ),
        ("pc_in2 x1({1<<17{a[1]}}, c);", &["'{1<<17{a[1]}}' has more than 65536 nets"]),
        (
            "pc_bus2 x1({1<<1{a[1]}}, c);",
            &["'{1<<1{a[1]}}' has a replication and cannot be connected to the inout port 'p': \
               a replication is connected to an input port only"],
        ),
    ];
    for (items, expected) in cases {
        let said = port_constant_first_lines(items);
        if said != expected {
            wrong.push(format!("`{items}`: {said:?}"));
        }
    }
    assert!(wrong.is_empty(), "{} cases:\n{}", wrong.len(), wrong.join("\n"));
    Ok(())
}

/// What is no constant integer where the module is compiled is no index of a bit and no
/// replication constant at the port of an instance, with those operators as without them.
///
/// - A name is refused at the port, as one error: a parameter, a local parameter, a genvar,
///   a variable, also below an operator, and a call of a function.
/// - A bit outside of the bus, a replication constant below zero, a concatenation with no
///   net, with more nets than the port has bits or than any port has: one error each.
/// - A real, a string, `**`, a system function, an integer of more than 32 bits, a division
///   by zero, a shift by 32 bits and a sum that does not fit in 32 bits are no replication
///   constant, as one error. As the index of a bit they are refused where the body of the
///   module is read, in the words of that place: the first error is held here (others
///   follow it, which are its consequences).
fn port_constant_refusals() -> Result {
    const INDEX: &str = "is not made of integer literals and integer operators: the bit that a \
                         port is connected to is known when the module is compiled";
    const COUNT: &str = "is not made of integer literals and integer operators: the nets that a \
                         port is connected to are known when the module is compiled";
    const NO_CONSTANT: &str = "bus bit-select index must be a constant";
    const OVERFLOW: &str =
        "integer overflow in a constant expression: 2147483647 + 1 does not fit in 32 bits";
    let places = |index: &str| {
        [format!("pc_one x1(a[{index}], c);"), format!("pc_bus2 x1({{a[{index}], a[0]}}, c);")]
    };

    for index in ["k", "lp", "g", "v", "k<<0", "(k>0)?1:0", "abs(1)", "nosuch"] {
        for items in places(index) {
            let message = format!("the index of 'a[{index}]' {INDEX}");
            assert_eq!(port_constant_first_lines(&items), [message], "`{items}`");
        }
    }
    for index in ["7", "3+4", "-1", "0-1", "2*2"] {
        for items in places(index) {
            let message = format!("'a[{index}]' is outside the declared range of 'a'");
            assert_eq!(port_constant_first_lines(&items), [message], "`{items}`");
        }
    }
    for (index, first) in [
        ("1.0", NO_CONSTANT),
        ("\"1\"", NO_CONSTANT),
        ("1**1", NO_CONSTANT),
        ("$clog2(2)", NO_CONSTANT),
        ("4294967297", NO_CONSTANT),
        ("1/0", "division by zero in a constant expression: 1 / 0"),
        ("1<<32", "shift by 32 in a constant expression: a shift moves by 0 to 31 bits"),
        ("2147483647+1-2147483647", OVERFLOW),
    ] {
        for items in places(index) {
            let said = port_constant_first_lines(&items);
            assert_eq!(said.first().map(String::as_str), Some(first), "`{items}`: {said:?}");
        }
    }

    for count in ["k", "k+1", "lp", "g", "v", "k<<1", "(k>0)?2:0", "abs(2)", "nosuch"] {
        let items = format!("pc_in2 x1({{{count}{{a[1]}}}}, c);");
        let message = format!("the replication constant of '{{{count}{{a[1]}}}}' {COUNT}");
        assert_eq!(port_constant_first_lines(&items), [message], "`{items}`");
    }
    for count in [
        "2.0",
        "\"2\"",
        "2**1",
        "$clog2(4)",
        "4294967298",
        "2/0",
        "1<<32",
        "2147483647+1-2147483645",
        "-2",
        "0-2",
        "(1<0)-2",
        "(1>0)?-2:2",
    ] {
        let items = format!("pc_in2 x1({{{count}{{a[1]}}}}, c);");
        let message = format!(
            "the replication constant of '{{{count}{{a[1]}}}}' is not a constant integer of zero \
             or more"
        );
        assert_eq!(port_constant_first_lines(&items), [message], "`{items}`");
    }
    for (items, message) in [
        (
            "pc_in2 x1({0{a[1]}}, c);",
            "the concatenation '{0{a[1]}}' has no net to connect to port 'd'",
        ),
        (
            "pc_in2 x1({1-1{a[1]}}, c);",
            "the concatenation '{1-1{a[1]}}' has no net to connect to port 'd'",
        ),
        (
            "pc_in2 x1({3{a[1]}}, c);",
            "width mismatch connecting '{3{a[1]}}' (3 nets) to bus port 'd' (2 bits)",
        ),
        ("pc_in2 x1({70000{a[1]}}, c);", "'{70000{a[1]}}' has more than 65536 nets"),
        (
            "pc_bus2 x1({2{a[1]}}, c);",
            "'{2{a[1]}}' has a replication and cannot be connected to the inout port 'p': a \
             replication is connected to an input port only",
        ),
    ] {
        assert_eq!(port_constant_first_lines(items), [message], "`{items}`");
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

fn is_access_same_net_test(file: &Path) -> bool {
    is_va_file(file)
        && file
            .file_stem()
            .and_then(|stem| stem.to_str())
            .map_or(false, |stem| stem.starts_with("access_same_net"))
}

fn is_file_task_in_event_test(file: &Path) -> bool {
    is_va_file(file)
        && file
            .file_stem()
            .and_then(|stem| stem.to_str())
            .map_or(false, |stem| stem.starts_with("file_task_in_event"))
}

fn is_simparam_initial_test(file: &Path) -> bool {
    is_va_file(file)
        && file
            .file_stem()
            .and_then(|stem| stem.to_str())
            .map_or(false, |stem| stem.starts_with("simparam_initial"))
}

fn is_param_const_test(file: &Path) -> bool {
    is_va_file(file)
        && file
            .file_stem()
            .and_then(|stem| stem.to_str())
            .map_or(false, |stem| stem.starts_with("param_const"))
}

harness! {
    Test::from_dir_filtered("integration", &integration_test, &Path::is_dir, &ignore_dev_tests, &project_root().join("integration_tests")),
    Test::from_dir_filtered("ui", &ui_test, &is_va_file, &ignore_never, &openvaf_test_data("ui")),
    Test::from_dir_filtered("annotated", &annotated_test, &is_annotated, &ignore_never, &openvaf_test_data("ui")),
    Test::from_dir_filtered("event_value", &event_value_test, &is_event_value_test, &ignore_never, &openvaf_test_data("ui")),
    Test::from_dir_filtered("contribution_discarded", &contribution_discarded_test, &is_contribution_discarded_test, &ignore_never, &openvaf_test_data("ui")),
    Test::from_dir_filtered("flow_probe", &flow_probe_test, &is_flow_probe_test, &ignore_never, &openvaf_test_data("ui")),
    Test::from_dir_filtered("access_same_net", &access_same_net_test, &is_access_same_net_test, &ignore_never, &openvaf_test_data("ui")),
    Test::from_dir_filtered("file_task_in_event", &file_task_in_event_test, &is_file_task_in_event_test, &ignore_never, &openvaf_test_data("ui")),
    Test::from_dir_filtered("param_const", &param_const_test, &is_param_const_test, &ignore_never, &openvaf_test_data("ui")),
    Test::from_dir_filtered("simparam_initial", &simparam_initial_test, &is_simparam_initial_test, &ignore_never, &openvaf_test_data("ui")),
    Test::new("event_value_nested_loops", &event_value_nested_loops),
    Test::new("contribution_discarded_nested_loops", &contribution_discarded_nested_loops),
    Test::new("vector_branch_not_supported", &vector_branch_not_supported),
    Test::new("vector_branch_forms", &vector_branch_forms),
    Test::new("port_branch_of_a_bus_port", &port_branch_of_a_bus_port),
    Test::new("vector_branch_malformed_terminal", &vector_branch_malformed_terminal),
    Test::new("indexed_part_select", &indexed_part_select),
    Test::new("port_branch_of_a_part", &port_branch_of_a_part),
    Test::new("vector_branch_mistakes_once", &vector_branch_mistakes_once),
    Test::new("vector_branch_refused_uses", &vector_branch_refused_uses),
    Test::new("branch_bit_index_help", &branch_bit_index_help),
    Test::new("port_branch_of_a_net", &port_branch_of_a_net),
    Test::new("vector_branch_index_by_path", &vector_branch_index_by_path),
    Test::new("vector_branch_part_of_one_net", &vector_branch_part_of_one_net),
    Test::new("bus_part_bounds_by_operators", &bus_part_bounds_by_operators),
    Test::new("bus_part_refusals_in_both_places", &bus_part_refusals_in_both_places),
    Test::new("vector_branch_bit_of_a_bit", &vector_branch_bit_of_a_bit),
    Test::new("port_bit_index_by_operators", &port_bit_index_by_operators),
    Test::new("replication_constant_by_operators", &replication_constant_by_operators),
    Test::new("port_constant_refusals", &port_constant_refusals)
}
