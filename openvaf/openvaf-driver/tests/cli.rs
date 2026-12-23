use std::env;
use std::path::PathBuf;

use mini_harness::{harness, Result};
use stdx::{ignore_never, openvaf_test_data, project_root};

// Adapted from
// https://github.com/rust-lang/cargo/blob/485670b3983b52289a2f353d589c57fae2f60f82/tests/testsuite/support/mod.rs#L507
pub fn target_dir() -> PathBuf {
    env::current_exe()
        .ok()
        .map(|mut path| {
            path.pop();
            if path.ends_with("deps") {
                path.pop();
            }
            path
        })
        .unwrap()
}

/// Returns the path of a binary build by cargo
pub fn cargo_bin(name: &str) -> PathBuf {
    let env_var = format!("CARGO_BIN_EXE_{}", name);
    std::env::var_os(env_var)
        .map(|p| p.into())
        .unwrap_or_else(|| target_dir().join(format!("{}{}", name, env::consts::EXE_SUFFIX)))
}

fn smoke_test(args: &str) -> Result {
    let args = args.split(' ');
    let sh = xshell::Shell::new().unwrap();
    sh.change_dir(project_root());
    let openvaf = cargo_bin("openvaf-r");
    xshell::cmd!(sh, "{openvaf} --dry-run {args...} integration_tests/DIODE/diode.va").run()?;
    Ok(())
}

fn link_diode() -> Result {
    let sh = xshell::Shell::new().unwrap();
    sh.change_dir(project_root());
    let openvaf = cargo_bin("openvaf-r");
    xshell::cmd!(sh, "{openvaf} -O 0 integration_tests/DIODE/diode.va").run()?;
    sh.remove_path("integration_tests/DIODE/diode.osdi").unwrap();
    Ok(())
}

/// The exit status says whether a library was written: 0 only if it was. An error of the
/// source is 65 (EX_DATAERR), whether it is reported with the diagnostics of the source or
/// while the instances are flattened. Any other error has another status that is not 0: a
/// file that is not there, for example.
fn exit_status() -> Result {
    const OK: &str = r#"`include "disciplines.vams"
module res(a, b);
    inout a, b;
    electrical a, b;
    analog I(a, b) <+ V(a, b);
endmodule
"#;
    // reported with the other diagnostics
    const TYPE_ERROR: &str = r#"`include "disciplines.vams"
module res(a, b);
    inout a, b;
    electrical a, b;
    real x;
    analog begin
        x = "one";
        I(a, b) <+ x * V(a, b);
    end
endmodule
"#;
    // reported while the instance is flattened: a bus of two bits on a port of three
    const WIDTH_MISMATCH: &str = r#"`include "disciplines.vams"
module child(p);
    inout [0:2] p;
    electrical [0:2] p;
    analog I(p[0], p[1]) <+ V(p[0], p[1]);
endmodule
module top(a);
    inout [0:1] a;
    electrical [0:1] a;
    child x1(a);
endmodule
"#;
    // reported while the instance is flattened: a port on a parameter. A name that is not
    // declared in the body of a module is reported with the diagnostics.
    const NOT_A_NET: &str = r#"`include "disciplines.vams"
module child(p, n);
    inout p, n;
    electrical p, n;
    analog I(p, n) <+ V(p, n);
endmodule
module top(a, b);
    inout a, b;
    electrical a, b;
    parameter real K = 1;
    child x1(a, K);
endmodule
"#;
    const NOT_DECLARED_IN_THE_BODY: &str = r#"`include "disciplines.vams"
module top(a, b);
    inout a, b;
    electrical a, b;
    analog I(a, K) <+ V(a, b);
endmodule
"#;
    let openvaf = cargo_bin("openvaf-r");
    let dir = target_dir().join("cli_exit_status");
    std::fs::create_dir_all(&dir)?;
    for (name, src, status, written) in [
        ("ok", OK, 0, true),
        ("type_error", TYPE_ERROR, 65, false),
        ("width_mismatch", WIDTH_MISMATCH, 65, false),
        ("not_a_net", NOT_A_NET, 65, false),
        ("not_declared_in_the_body", NOT_DECLARED_IN_THE_BODY, 65, false),
    ] {
        let source = dir.join(format!("{name}.va"));
        let lib = dir.join(format!("{name}.osdi"));
        std::fs::write(&source, src)?;
        let _ = std::fs::remove_file(&lib);
        let out = std::process::Command::new(&openvaf)
            .args(["-O", "0", "-o"])
            .arg(&lib)
            .arg(&source)
            .output()?;
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert_eq!(out.status.code(), Some(status), "{name}: {stderr}");
        assert_eq!(lib.exists(), written, "{name}: {stderr}");
        if status != 0 {
            assert!(stderr.contains("error"), "{name}: {stderr}");
        }
    }
    // no source to find an error in
    let lib = dir.join("not_there.osdi");
    let out = std::process::Command::new(&openvaf)
        .args(["-O", "0", "-o"])
        .arg(&lib)
        .arg(dir.join("not_there.va"))
        .output()?;
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(!matches!(out.status.code(), Some(0 | 65)), "not_there: {stderr}");
    assert!(!lib.exists() && stderr.contains("error"), "not_there: {stderr}");
    std::fs::remove_dir_all(&dir)?;
    Ok(())
}

/// `$fatal` that always runs in an analog function that a bound of a range, a value that
/// is excluded or the value of a local parameter calls: no value of the parameter could
/// pass. It is an error of the compiler that names the parameter and `$fatal`, with the
/// status of an error of the source, with `-s` and without, and no file is written. In a
/// default value it compiles, itself, through three functions, for a parameter of the
/// instance and for an element of an array: the parameter has to be given. The error
/// names the parameter with the bound where one with such a default value stands in front
/// of it. `$fatal` under a condition that a parameter decides compiles. A loop that is
/// never left where `$fatal` stood is an error with words of its own, in a default value
/// and in a bound.
///
/// A value that is never stored is sorted by what it comes to: a loop without a way out
/// that can be reached is "never ends", also behind a `$fatal` that a parameter decides
/// (`wf`), in a default value, for a parameter of the instance, in a bound, in a local
/// parameter and through three functions; where every way ends at a `$fatal` (`gf`) a
/// default value compiles and a bound "always runs $fatal".
///
/// Where the value of a parameter begins is where its own set-up asks whether it is given:
/// `$param_given` of it that another value asks is none of that (the `given_` cases, with
/// the functions of `ASKS`). A default value that always runs `$fatal` compiles where a
/// function of an earlier parameter asks whether the parameter is given, in `?:` (`ga`)
/// and in `if` (`gi`), in a default value, in a bound, in a local parameter and in a
/// parameter of a named block that stands in front, twice, and where it is asked in front
/// and behind; so it does for a parameter of the instance. A bound, an excluded value and
/// a local parameter that always run `$fatal` are named themselves where an earlier
/// function asks `$param_given` of a parameter behind them (`gl`), and a loop that is
/// never left stays "never ends" with its own name.
///
/// A loop that a parameter decides, or that only a `$fatal` under the condition of a
/// parameter leaves, is the source's own (`decided_`): it compiles in a default value
/// (`wi`: the `$fatal` inside the loop; `ws`: the loop under the condition), and a bound
/// whose every way out is a `$fatal` "always runs $fatal". No set-up is run here.
fn fatal_in_param() -> Result {
    const FUNCTIONS: &str = r#"`include "disciplines.vams"
module res(a, b);
    inout a, b;
    electrical a, b;
    parameter real q = 3.0;
    analog function real g;
        input x;
        real x;
        begin
            $fatal(0, "no");
            g = x;
        end
    endfunction
    analog function real h;
        input x;
        real x;
        h = g(x) + 1.0;
    endfunction
    analog function real k;
        input x;
        real x;
        k = 2.0 * h(x);
    endfunction
    analog function real c;
        input x;
        real x;
        begin
            if (q > 5.0)
                $fatal(0, "no");
            c = x;
        end
    endfunction
    analog function real w;
        input x;
        real x;
        begin
            w = 0.0;
            while (x > 0.0)
                w = w + 1.0;
        end
    endfunction
    analog function real wf;
        input x;
        real x;
        begin
            wf = 0.0;
            if (q > 5.0)
                $fatal(0, "no");
            while (x > 0.0)
                wf = wf + 1.0;
        end
    endfunction
    analog function real wh;
        input x;
        real x;
        wh = wf(x) + 1.0;
    endfunction
    analog function real wk;
        input x;
        real x;
        wk = 2.0 * wh(x);
    endfunction
    analog function real gf;
        input x;
        real x;
        begin
            if (q > 5.0)
                $fatal(0, "first");
            $fatal(0, "no");
            gf = x;
        end
    endfunction
"#;
    // `ga` and `gi` ask whether `pp` is given, `gl` whether `p3` is; `wi` and `ws` have a
    // loop that the second argument decides
    const ASKS: &str = r#"analog function real ga;
        input x;
        real x;
        ga = $param_given(pp) ? x : 2.0 * x;
    endfunction
    analog function real gi;
        input x;
        real x;
        begin
            if ($param_given(pp))
                gi = x;
            else
                gi = 2.0 * x;
        end
    endfunction
    "#;
    const ASKS_LATER: &str = r#"analog function real gl;
        input x;
        real x;
        gl = $param_given(p3) ? x : 2.0 * x;
    endfunction
    "#;
    const DECIDED: &str = r#"analog function real wi;
        input x, c;
        real x, c;
        real t;
        begin
            t = 0.0;
            while (x > 0.5) begin
                t = t + 1.0;
                if (c > 5.0)
                    $fatal(0, "inside %g", c);
            end
            wi = t;
        end
    endfunction
    analog function real ws;
        input x, c;
        real x, c;
        real t;
        begin
            t = 0.0;
            if (c > 5.0) begin
                while (x > 0.5)
                    t = t + 1.0;
            end
            ws = t + c;
        end
    endfunction
    "#;
    const NOTE: &str = "an analog function that it calls runs $fatal whatever the parameters are: the set-up of the model would end there";
    const LOOP_NOTE: &str = "a loop of an analog function that it calls is never left whatever the parameters are: the set-up of the model would not end";
    // the name of the case, the declarations, and the parameter that the error names
    let cases: [(&str, &str, Option<&str>); 26] = [
        ("default", "parameter real pp = g(1.0);", None),
        ("three", "parameter real pp = k(1.0);", None),
        ("bound", "parameter real lim = 1.0 from [g(0.25):inf);", Some("lim")),
        ("bound_three", "parameter real lim = 1.0 from [k(0.25):inf);", Some("lim")),
        ("exclude", "parameter real ex = 1.0 exclude g(3.0);", Some("ex")),
        ("local", "localparam real lp = g(1.0);", Some("lp")),
        ("instance", "(* type = \"instance\" *) parameter real pi = g(1.0);", None),
        (
            "instance_bound",
            "(* type = \"instance\" *) parameter real pi = 1.0 from [g(0.25):inf);",
            Some("pi"),
        ),
        ("array", "parameter real arr[0:1] = '{1.0, g(1.0)};", None),
        (
            "second",
            "parameter real p1 = 2.0;\n    parameter real p2 = g(1.0);\n    parameter real p3 = k(2.0);",
            None,
        ),
        // behind a default value that always runs $fatal
        (
            "bound_after",
            "parameter real p1 = g(1.0);\n    parameter real lim = 1.0 from [g(0.25):inf);\n    parameter real p3 = 2.0;",
            Some("lim"),
        ),
        ("condition", "parameter real pp = c(1.0);", None),
        ("loop", "parameter real pp = w(1.0);", Some("pp")),
        // beside a `$fatal` that a parameter decides, in front of it and behind it
        (
            "loop_after",
            "parameter real p1 = c(1.0);\n    parameter real p2 = w(1.0);\n    parameter real p3 = c(2.0);",
            Some("p2"),
        ),
        ("loop_bound", "parameter real lim = 1.0 from [w(1.0):inf);", Some("lim")),
        ("loop_not_run", "parameter real pp = w(-1.0);", None),
        // in a default value whose bound has a `$fatal` that a parameter decides
        ("loop_bound_fatal", "parameter real pp = w(1.0) from [c(0.25):inf);", Some("pp")),
        // behind a `$fatal` that a parameter decides, in the same function
        ("loop_fatal", "parameter real pp = wf(1.0);", Some("pp")),
        ("loop_fatal_three", "parameter real pp = wk(1.0);", Some("pp")),
        ("loop_fatal_instance", "(* type = \"instance\" *) parameter real pi = wf(1.0);", Some("pi")),
        ("loop_fatal_bound", "parameter real lim = 1.0 from [wf(1.0):inf);", Some("lim")),
        ("loop_fatal_local", "localparam real lp = wf(1.0);", Some("lp")),
        (
            "loop_fatal_after",
            "parameter real p1 = g(1.0);\n    parameter real p2 = wf(1.0);\n    parameter real p3 = 2.0;",
            Some("p2"),
        ),
        ("loop_fatal_not_run", "parameter real pp = wf(-1.0);", None),
        // every way ends at a `$fatal`, one of them under a condition
        ("fatal_twice", "parameter real pp = gf(1.0);", None),
        ("fatal_twice_bound", "parameter real lim = 1.0 from [gf(0.25):inf);", Some("lim")),
    ];
    // the name of the case, its functions, the declarations, and the parameter that the
    // error names
    let asked: [(&str, &str, &str, Option<&str>); 24] = [
        // a default value that always runs $fatal, asked about in front of it
        ("given_before", ASKS, "parameter real p1 = ga(3.0);\n    parameter real pp = g(1.0);", None),
        ("given_before_if", ASKS, "parameter real p1 = gi(3.0);\n    parameter real pp = g(1.0);", None),
        (
            "given_before_instance",
            ASKS,
            "parameter real p1 = ga(3.0);\n    (* type = \"instance\" *) parameter real pp = g(1.0);",
            None,
        ),
        (
            "given_before_bound",
            ASKS,
            "parameter real p1 = 1.0 from [ga(0.25):inf);\n    parameter real pp = g(1.0);",
            None,
        ),
        ("given_before_local", ASKS, "localparam real l1 = ga(3.0);\n    parameter real pp = g(1.0);", None),
        (
            "given_before_twice",
            ASKS,
            "parameter real p0 = ga(1.0);\n    parameter real p1 = gi(3.0) + ga(2.0);\n    parameter real pp = g(1.0);",
            None,
        ),
        (
            "given_before_block",
            ASKS,
            "real o1;\n    analog begin : blk\n        parameter real b1 = ga(3.0);\n        o1 = b1;\n    end\n    parameter real pp = g(1.0);",
            None,
        ),
        // behind it, and on both sides
        (
            "given_behind",
            "",
            "parameter real pp = g(1.0);\n    parameter real p3 = $param_given(pp) ? 1.0 : 2.0;",
            None,
        ),
        (
            "given_behind_block",
            "",
            "parameter real pp = g(1.0);\n    real o1;\n    analog begin : blk\n        parameter real b1 = $param_given(pp) ? 1.0 : 2.0;\n        o1 = b1;\n    end",
            None,
        ),
        (
            "given_both",
            ASKS,
            "parameter real p1 = ga(3.0);\n    parameter real pp = g(1.0);\n    parameter real p3 = $param_given(pp) ? 1.0 : gi(2.0);",
            None,
        ),
        // a `$fatal` that a parameter decides
        ("given_before_condition", ASKS, "parameter real p1 = ga(3.0);\n    parameter real pp = c(1.0);", None),
        // a bound that always runs $fatal: of the parameter that is asked about, and in
        // front of it
        (
            "given_own_bound",
            ASKS,
            "parameter real p1 = ga(3.0);\n    parameter real pp = 1.0 from [g(0.25):inf);",
            Some("pp"),
        ),
        (
            "given_later_bound",
            ASKS_LATER,
            "parameter real p1 = gl(3.0);\n    parameter real lim = 1.0 from [g(0.25):inf);\n    parameter real p3 = 2.0;",
            Some("lim"),
        ),
        (
            "given_later_exclude",
            ASKS_LATER,
            "parameter real p1 = gl(3.0);\n    parameter real ex = 1.0 exclude g(3.0);\n    parameter real p3 = 2.0;",
            Some("ex"),
        ),
        (
            "given_later_local",
            ASKS_LATER,
            "parameter real p1 = gl(3.0);\n    localparam real lp = g(1.0);\n    parameter real p3 = 2.0;",
            Some("lp"),
        ),
        (
            "given_later_bound_after",
            ASKS_LATER,
            "parameter real p1 = gl(3.0);\n    parameter real p2 = g(1.0);\n    parameter real lim = 1.0 from [g(0.25):inf);\n    parameter real p3 = 2.0;",
            Some("lim"),
        ),
        // a parameter of a named block cannot be given
        (
            "given_block_fatal",
            "",
            "real o1, o2;\n    analog begin : blk\n        parameter real b2 = g(1.0);\n        parameter real b3 = $param_given(b2) ? 1.0 : 2.0;\n        o1 = b2;\n        o2 = b3;\n    end",
            Some("b2"),
        ),
        // a loop that is never left
        ("loop_given_before", ASKS, "parameter real p1 = ga(3.0);\n    parameter real pp = w(1.0);", Some("pp")),
        ("loop_given_before_fatal", ASKS, "parameter real p1 = gi(3.0);\n    parameter real pp = wf(1.0);", Some("pp")),
        (
            "loop_given_later",
            ASKS_LATER,
            "parameter real p1 = gl(3.0);\n    parameter real pp = w(1.0);\n    parameter real p3 = 2.0;",
            Some("pp"),
        ),
        (
            "loop_given_later_bound",
            ASKS_LATER,
            "parameter real p1 = gl(3.0);\n    parameter real lim = 1.0 from [w(1.0):inf);\n    parameter real p3 = 2.0;",
            Some("lim"),
        ),
        // a loop that a parameter decides
        ("decided_inside", DECIDED, "parameter real pp = wi(1.0, q);", None),
        ("decided_stored", DECIDED, "parameter real pp = ws(1.0, q);", None),
        ("decided_inside_bound", DECIDED, "parameter real lim = 1.0 from [wi(1.0, q):inf);", Some("lim")),
    ];
    let cases: Vec<(&str, String, Option<&str>)> =
        cases
            .iter()
            .map(|&(name, decls, param)| (name, decls.to_owned(), param))
            .chain(asked.iter().map(|&(name, functions, decls, param)| {
                (name, format!("{functions}{decls}"), param)
            }))
            .collect();
    let openvaf = cargo_bin("openvaf-r");
    let dir = target_dir().join("cli_fatal_in_param");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir)?;
    let modes: [&[&str]; 2] = [&[], &["-s"]];
    let mut wrong = Vec::new();
    for flags in modes {
        for (name, decls, param) in &cases {
            let (name, param) = (*name, *param);
            let source = dir.join(format!("{name}.va"));
            let lib = dir.join(format!("{name}.osdi"));
            let src =
                format!("{FUNCTIONS}    {decls}\n    analog I(a, b) <+ q * V(a, b);\nendmodule\n");
            std::fs::write(&source, src)?;
            let _ = std::fs::remove_file(&lib);
            let out = std::process::Command::new(&openvaf)
                .args(["-O", "0"])
                .args(flags)
                .arg("-o")
                .arg(&lib)
                .arg(&source)
                .output()?;
            let stderr = String::from_utf8_lossy(&out.stderr);
            let status = out.status.code();
            let what = format!("{name} {flags:?}: status {status:?}: {}", stderr.trim());
            let Some(param) = param else {
                if status != Some(0) || !lib.exists() || stderr.contains("error") {
                    wrong.push(format!("not compiled: {what}"));
                }
                let _ = std::fs::remove_file(&lib);
                continue;
            };
            let (ends, note) = match name {
                name if name.starts_with("loop") => ("never ends", LOOP_NOTE),
                _ => ("always runs $fatal", NOTE),
            };
            let message =
                format!("the value or the range of parameter '{param}' of module 'res' {ends}");
            // nothing but the source is in the folder
            let left: Vec<_> = std::fs::read_dir(&dir)?
                .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
                .filter(|file| !file.ends_with(".va"))
                .collect();
            let refused = status == Some(65)
                && stderr.contains(&message)
                && stderr.contains(note)
                && stderr.matches("the value or the range of").count() == 1
                && !stderr.contains("panicked");
            if !refused || !left.is_empty() {
                wrong.push(format!("not \"{message}\" alone, or left {left:?}: {what}"));
                for file in left {
                    let _ = std::fs::remove_file(dir.join(file));
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{} cases are not as expected:\n{}", wrong.len(), wrong.join("\n"));
    std::fs::remove_dir_all(&dir)?;
    Ok(())
}

/// A library that cannot be written (its folder is read-only) is an error with a message
/// that names the file and says why, and not a panic of the compiler. The status is that of
/// an error that is not of the source, and no file is left in the folder.
#[cfg(unix)]
fn output_not_writable() -> Result {
    use std::fs::{set_permissions, Permissions};
    use std::os::unix::fs::PermissionsExt;

    const OK: &str = r#"`include "disciplines.vams"
module res(a, b);
    inout a, b;
    electrical a, b;
    analog I(a, b) <+ V(a, b);
endmodule
"#;
    let openvaf = cargo_bin("openvaf-r");
    let dir = target_dir().join("cli_output_not_writable");
    let folder = dir.join("read_only");
    let _ = set_permissions(&folder, Permissions::from_mode(0o755));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&folder)?;
    let source = dir.join("res.va");
    std::fs::write(&source, OK)?;
    set_permissions(&folder, Permissions::from_mode(0o555))?;
    // who may write anywhere (root) is not stopped by the mode of a folder
    if std::fs::write(folder.join("probe"), "").is_ok() {
        std::fs::remove_dir_all(&dir)?;
        return Ok(());
    }

    let lib = folder.join("res.osdi");
    let out = std::process::Command::new(&openvaf)
        .args(["-O", "0", "-o"])
        .arg(&lib)
        .arg(&source)
        .output()?;
    let stderr = String::from_utf8_lossy(&out.stderr);
    let left = std::fs::read_dir(&folder)?.count();
    set_permissions(&folder, Permissions::from_mode(0o755))?;
    assert_eq!(out.status.code(), Some(1), "{stderr}");
    assert!(stderr.contains("cannot be written"), "{stderr}");
    assert!(stderr.contains(&*folder.join("res.o").to_string_lossy()), "{stderr}");
    assert!(!stderr.contains("panicked"), "{stderr}");
    assert_eq!(left, 0, "files were left in the folder");
    std::fs::remove_dir_all(&dir)?;
    Ok(())
}

#[cfg(not(unix))]
fn output_not_writable() -> Result {
    Ok(())
}

/// A net that the port connections of a module use without a declaration is a net of the
/// module (Verilog-AMS 2023, 3.6.5), and the lint `undeclared_net` names it: a warning by
/// default, with the library; nothing where the lint is allowed, and the same library; an
/// error where it is denied (status 65, no library).
fn undeclared_net_lint() -> Result {
    const SOURCE: &str = r#"`include "disciplines.vams"
module leaf(p, n);
    inout p, n;
    electrical p, n;
    analog I(p, n) <+ V(p, n);
endmodule
module top(a, b);
    inout a, b;
    electrical a, b;
    leaf x1(a, mid), x2(mid, b);
endmodule
"#;
    let openvaf = cargo_bin("openvaf-r");
    let dir = target_dir().join("cli_undeclared_net");
    std::fs::create_dir_all(&dir)?;
    let source = dir.join("series.va");
    let lib = dir.join("series.osdi");
    std::fs::write(&source, SOURCE)?;
    // the library without -s, as it is with the first set of flags
    let mut first: Option<Vec<u8>> = None;
    let runs: [(&[&str], bool, bool); 6] = [
        (&[], true, false),
        (&["-s"], true, false),
        (&["--allow", "undeclared_net"], false, false),
        (&["--allow", "warnings"], false, false),
        (&["--deny", "undeclared_net"], false, true),
        (&["--deny", "warnings"], false, true),
    ];
    for (flags, warning, error) in runs {
        let _ = std::fs::remove_file(&lib);
        let out = std::process::Command::new(&openvaf)
            .args(["-O", "0"])
            .args(flags)
            .arg("-o")
            .arg(&lib)
            .arg(&source)
            .output()?;
        let stderr = String::from_utf8_lossy(&out.stderr);
        let stdout = String::from_utf8_lossy(&out.stdout);
        // without the escape sequences that colour the messages
        let mut text = String::new();
        let mut coloured = false;
        for c in format!("{stdout}{stderr}").chars() {
            match c {
                '\x1b' => coloured = true,
                'm' if coloured => coloured = false,
                _ if coloured => (),
                _ => text.push(c),
            }
        }
        let what = format!("{flags:?}: {text}");
        let said = "[L022]: net 'mid' is not declared in module 'top'";
        assert_eq!(text.contains(&format!("warning{said}")), warning, "{what}");
        assert_eq!(text.contains(&format!("error{said}")), error, "{what}");
        if warning || error {
            // once, at the first connection that names the net
            assert_eq!(text.matches(said).count(), 1, "{what}");
            assert!(text.contains("series.va:10:16"), "{what}");
        }
        if warning {
            assert!(text.contains("generated 1 warning"), "{what}");
        }
        assert_eq!(out.status.code(), Some(if error { 65 } else { 0 }), "{what}");
        assert_eq!(lib.exists(), !error, "{what}");
        if !error && !flags.contains(&"-s") {
            let bytes = std::fs::read(&lib)?;
            match &first {
                Some(first) => assert!(*first == bytes, "another library: {what}"),
                None => first = Some(bytes),
            }
        }
    }
    std::fs::remove_dir_all(&dir)?;
    Ok(())
}

/// The lints about a value from an event statement, through the command line: a warning by
/// default (counted, with a library), nothing where the lint is allowed (and the same
/// library), an error where it is denied (status 65, no library). `event_value_not_kept` is
/// raised without `-s` only, `event_value_not_solved` in both modes.
fn event_value_lints() -> Result {
    // a sample and hold: "held" is not kept without -s
    const NOT_KEPT: &str = r#"`include "disciplines.vams"
module sh(in, out);
    inout in, out;
    electrical in, out;
    real held;
    analog begin
        @(cross(V(in) - 0.5, +1)) held = V(in);
        V(out) <+ held;
    end
endmodule
"#;
    // "x" is assigned again in every evaluation before the contribution reads it
    const NOT_SOLVED: &str = r#"`include "disciplines.vams"
module pulse(in, out);
    inout in, out;
    electrical in, out;
    real x;
    analog begin
        x = 0;
        @(cross(V(in) - 0.5, +1)) x = 1;
        I(out) <+ V(out) - x;
    end
endmodule
"#;
    const KEPT: (&str, &str) = ("event_value_not_kept", "[L019]");
    const SOLVED: (&str, &str) = ("event_value_not_solved", "[L020]");
    let openvaf = cargo_bin("openvaf-r");
    let dir = target_dir().join("cli_event_value_lints");
    std::fs::create_dir_all(&dir)?;
    // (source, flags, the diagnostic: (lint, its code) and whether it is an error)
    let runs: [(&str, &str, &[&str], Option<((&str, &str), bool)>); 12] = [
        ("not_kept", NOT_KEPT, &[], Some((KEPT, false))),
        ("not_kept", NOT_KEPT, &["-s"], None),
        ("not_kept", NOT_KEPT, &["--allow", "event_value_not_kept"], None),
        ("not_kept", NOT_KEPT, &["--allow", "warnings"], None),
        ("not_kept", NOT_KEPT, &["--deny", "event_value_not_kept"], Some((KEPT, true))),
        ("not_kept", NOT_KEPT, &["--deny", "warnings"], Some((KEPT, true))),
        ("not_kept", NOT_KEPT, &["--deny", "event_value_not_solved"], Some((KEPT, false))),
        ("not_solved", NOT_SOLVED, &[], Some((SOLVED, false))),
        ("not_solved", NOT_SOLVED, &["-s"], Some((SOLVED, false))),
        ("not_solved", NOT_SOLVED, &["--allow", "event_value_not_solved"], None),
        ("not_solved", NOT_SOLVED, &["--deny", "event_value_not_solved"], Some((SOLVED, true))),
        (
            "not_solved",
            NOT_SOLVED,
            &["-s", "--deny", "event_value_not_solved"],
            Some((SOLVED, true)),
        ),
    ];
    // the library of a source in a mode, as it is without any lint flag
    let mut libs: Vec<((&str, bool), Vec<u8>)> = Vec::new();
    for (name, src, flags, diagnostic) in runs {
        let source = dir.join(format!("{name}.va"));
        let lib = dir.join(format!("{name}.osdi"));
        std::fs::write(&source, src)?;
        let _ = std::fs::remove_file(&lib);
        let out = std::process::Command::new(&openvaf)
            .args(["-O", "0"])
            .args(flags)
            .arg("-o")
            .arg(&lib)
            .arg(&source)
            .output()?;
        let stderr = String::from_utf8_lossy(&out.stderr);
        let stdout = String::from_utf8_lossy(&out.stdout);
        let text = format!("{stdout}{stderr}");
        let what = format!("{name} {flags:?}: {text}");
        let full = flags.contains(&"-s");
        match diagnostic {
            None => {
                assert_eq!(out.status.code(), Some(0), "{what}");
                assert!(!text.contains("warning") && !text.contains("error"), "{what}");
            }
            Some(((lint, code), false)) => {
                assert_eq!(out.status.code(), Some(0), "{what}");
                assert!(text.contains(&format!("warning{code}")), "{what}");
                assert!(text.contains("generated 1 warning"), "{what}");
                // the default level is named only where no flag sets the level of the lint
                let by_flag = flags.iter().any(|flag| *flag == lint || *flag == "warnings");
                assert_eq!(
                    text.contains(&format!("{lint} is set to warn by default")),
                    !by_flag,
                    "{what}"
                );
            }
            Some(((_, code), true)) => {
                assert_eq!(out.status.code(), Some(65), "{what}");
                assert!(text.contains(&format!("error{code}")), "{what}");
                assert!(!lib.exists(), "{what}");
                continue;
            }
        }
        // a lint changes nothing that is generated: the same library with every flag
        let bytes = std::fs::read(&lib)?;
        match libs.iter().find(|(key, _)| *key == (name, full)) {
            Some((_, first)) => assert!(*first == bytes, "another library: {what}"),
            None => libs.push(((name, full), bytes)),
        }
    }
    std::fs::remove_dir_all(&dir)?;
    Ok(())
}

/// Code from automatic differentiation carries the fast-math flags reassoc,
/// arcp and contract. It must not carry nnan.
fn fast_math_flags() -> Result {
    let sh = xshell::Shell::new().unwrap();
    sh.change_dir(project_root());
    let openvaf = cargo_bin("openvaf-r");
    let out = target_dir().join("diode_fast_math.osdi");
    let ir = xshell::cmd!(
        sh,
        "{openvaf} -O 0 --dump-unopt-ir integration_tests/DIODE/diode.va -o {out}"
    )
    .read()?;
    sh.remove_path(&out)?;
    assert!(ir.contains("fmul reassoc arcp contract double"), "no contractable fmul");
    assert!(!ir.contains("reassoc nnan arcp"), "nnan is set");
    Ok(())
}

/// Whether a WebAssembly linker can be found, the same way the linker crate
/// looks for one (OPENVAF_WASM_LD, $EMSDK/upstream/bin/wasm-ld, wasm-ld).
fn have_wasm_ld() -> bool {
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Some(path) = env::var_os("OPENVAF_WASM_LD") {
        candidates.push(path.into());
    }
    if let Some(emsdk) = env::var_os("EMSDK") {
        candidates.push(PathBuf::from(emsdk).join("upstream").join("bin").join("wasm-ld"));
    }
    candidates.push("wasm-ld".into());
    candidates.iter().any(|ld| {
        std::process::Command::new(ld)
            .arg("--version")
            .output()
            .map_or(false, |out| out.status.success())
    })
}

/// Links the diode as an Emscripten side module (Pyodide). Skipped when no
/// wasm-ld is installed, e.g. without the Emscripten SDK.
fn link_diode_wasm() -> Result {
    if !have_wasm_ld() {
        eprintln!("skipping cli::link_diode_wasm: wasm-ld not found");
        return Ok(());
    }
    let sh = xshell::Shell::new().unwrap();
    sh.change_dir(project_root());
    let openvaf = cargo_bin("openvaf-r");
    let out = target_dir().join("diode_wasm32.osdi");
    xshell::cmd!(
        sh,
        "{openvaf} -O 0 --target wasm32-unknown-emscripten integration_tests/DIODE/diode.va -o {out}"
    )
    .run()?;
    let module = sh.read_binary_file(&out)?;
    sh.remove_path(&out)?;
    // Wasm magic and version, then the dylink.0 custom section that makes it
    // loadable as a side module (it must come first).
    assert_eq!(&module[..8], b"\0asm\x01\0\0\0", "not a WebAssembly module");
    assert_eq!(module[8], 0, "first section is not a custom section");
    assert!(module[9..20].windows(8).any(|w| w == b"dylink.0"), "no dylink.0 section");
    // The library must not refer to its own symbols through the GOT: the
    // Emscripten dynamic linker resolves GOT entries globally by name, so they
    // would bind to the symbols of the first OSDI library that was loaded.
    for got in [&b"GOT.func"[..], &b"GOT.mem"[..]] {
        assert!(
            !module.windows(got.len()).any(|w| w == got),
            "imports from {}",
            String::from_utf8_lossy(got)
        );
    }
    Ok(())
}

/// `-D NAME=VALUE` defines the macro NAME with the text VALUE, `-D NAME` defines it without
/// a text. The expansion that `--print-expansion` prints is what the compiler goes on with.
fn define_macro() -> Result {
    const SRC: &str = r#"`ifndef G
`define G 1.0
`endif
module res(a, b);
    inout a, b;
    electrical a, b;
`ifdef FLAG
    analog I(a, b) <+ 2.0 * `G * V(a, b);
`else
    analog I(a, b) <+ `G * V(a, b);
`endif
endmodule
"#;
    let openvaf = cargo_bin("openvaf-r");
    let dir = target_dir().join("cli_define_macro");
    std::fs::create_dir_all(&dir)?;
    let source = dir.join("res.va");
    std::fs::write(&source, SRC)?;
    for (flags, contribution) in [
        (&[][..], "I(a,b)<+1.0*V(a,b);"),
        (&["-D", "FLAG"][..], "I(a,b)<+2.0*1.0*V(a,b);"),
        (&["-D", "G=3.0"][..], "I(a,b)<+3.0*V(a,b);"),
        (&["-D", "FLAG=1"][..], "I(a,b)<+2.0*1.0*V(a,b);"),
        (&["-D", "FLAG", "-D", "G=3.0"][..], "I(a,b)<+2.0*3.0*V(a,b);"),
        // the text of a macro is source text: it may hold an operator and a space
        (&["-D", "G=(1.5 + 1.5)"][..], "I(a,b)<+(1.5+1.5)*V(a,b);"),
    ] {
        let out = std::process::Command::new(&openvaf)
            .args(flags)
            .arg("--print-expansion")
            .arg(&source)
            .output()?;
        let expansion: String = String::from_utf8_lossy(&out.stdout).split_whitespace().collect();
        assert!(
            out.status.success() && expansion.contains(contribution),
            "{flags:?}: expected {contribution} in\n{expansion}\n{}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
    std::fs::remove_dir_all(&dir)?;
    Ok(())
}

/// A variable that is kept from one evaluation to the next (`-s`) and whose value after the
/// initialisation asks the simulator for a parameter: `$simparam` or `$simparam$str` in an
/// analog initial block, or in the first value of the variable. The set-up of the instance
/// reads it. The compiler writes the library with the status 0, with `-s` and without, says
/// nothing of a panic, and leaves no crash log in the folder of the temporary files.
fn simparam_at_setup() -> Result {
    let openvaf = cargo_bin("openvaf-r");
    let dir = target_dir().join("cli_simparam_at_setup");
    let _ = std::fs::remove_dir_all(&dir);
    // a crash log goes to the folder of the temporary files: one of this test
    let tmp = dir.join("tmp");
    std::fs::create_dir_all(&tmp)?;
    let sources = openvaf_test_data("siminit");
    for name in [
        "ai_simparam",
        "ai_simparam_opt",
        "ai_simparam_str",
        "aisw_simparam_opt",
        "sp_first_value",
        "r14a",
    ] {
        for flags in [&["-O", "0"][..], &["-s", "-O", "0"]] {
            let lib = dir.join(format!("{name}.osdi"));
            let _ = std::fs::remove_file(&lib);
            let out = std::process::Command::new(&openvaf)
                .env("TMPDIR", &tmp)
                .env("TMP", &tmp)
                .env("TEMP", &tmp)
                .args(flags)
                .arg("-o")
                .arg(&lib)
                .arg(sources.join(format!("{name}.va")))
                .output()?;
            let stderr = String::from_utf8_lossy(&out.stderr);
            assert_eq!(out.status.code(), Some(0), "{name} {flags:?}: {stderr}");
            assert!(lib.exists(), "{name} {flags:?}: no library: {stderr}");
            assert!(
                !stderr.contains("panicked") && !stderr.contains("crashed"),
                "{name} {flags:?}: {stderr}"
            );
        }
    }
    let left: Vec<_> = std::fs::read_dir(&tmp)?
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|file| file.starts_with("openvaf-crash"))
        .collect();
    assert!(left.is_empty(), "crash logs: {left:?}");
    std::fs::remove_dir_all(&dir)?;
    Ok(())
}

/// A variable that is kept from one evaluation to the next (`-s`) and whose initial value
/// the set-up of the instance cannot know: the time as its first value, `analysis()` or
/// `$abstime` in an analog function that the analog initial block calls, and `$abstime` in
/// one that the first value calls (the validation lets these pass; `analysis()` in a
/// function that a first value calls it refuses). With `-s` that is an error with the
/// status of an error of the source, which names the variable and the module once and says
/// what to write instead: no panic, no crash log in the folder of the temporary files, no
/// library. Without `-s` the library is written, as before.
fn no_initial_value() -> Result {
    const BY_ANALYSIS: &str =
        "    analog function real fa;\n        input v;\n        real v;\n        \
                               fa = analysis(\"dc\") ? v : 2.0 * v;\n    endfunction\n";
    const BY_TIME: &str =
        "    analog function real ft;\n        input v;\n        real v;\n        \
                           ft = v + $abstime;\n    endfunction\n";
    const MESSAGE: &str =
        "error: the initial value of 'x' of module 'm' is not known when the instance is set up";
    const NOTE: &str = "with -s a variable that keeps its value gets its initial value from the \
                        set-up of the instance; assign it under @(initial_step) instead";
    let cases = [
        ("time", "    real x = $abstime;\n".to_owned()),
        ("block_analysis", format!("{BY_ANALYSIS}    real x;\n    analog initial x = fa(1.0);\n")),
        ("block_time", format!("{BY_TIME}    real x;\n    analog initial x = ft(1.0);\n")),
        ("first_time", format!("{BY_TIME}    real x = ft(1.0);\n")),
    ];
    let openvaf = cargo_bin("openvaf-r");
    let dir = target_dir().join("cli_no_initial_value");
    let _ = std::fs::remove_dir_all(&dir);
    // a crash log goes to the folder of the temporary files: one of this test
    let tmp = dir.join("tmp");
    std::fs::create_dir_all(&tmp)?;
    let modes: [(&[&str], bool); 4] =
        [(&["-s"], false), (&["-s", "-O", "0"], false), (&[], true), (&["-O", "0"], true)];
    let mut wrong = Vec::new();
    for (name, items) in &cases {
        let source = dir.join(format!("{name}.va"));
        let lib = dir.join(format!("{name}.osdi"));
        let src = format!(
            "`include \"disciplines.vams\"\nmodule m(a, b);\n    inout a, b;\n    electrical a, \
             b;\n{items}    analog begin\n        @(cross(V(a) - 10.0, 0)) x = 5.0;\n        I(a, b) \
             <+ x * V(a, b);\n    end\nendmodule\n"
        );
        std::fs::write(&source, src)?;
        for (flags, compiled) in modes {
            let _ = std::fs::remove_file(&lib);
            let out = std::process::Command::new(&openvaf)
                .env("TMPDIR", &tmp)
                .env("TMP", &tmp)
                .env("TEMP", &tmp)
                .args(flags)
                .arg("-o")
                .arg(&lib)
                .arg(&source)
                .output()?;
            let stderr = String::from_utf8_lossy(&out.stderr);
            // the text without the colours of a terminal
            let plain: String = {
                let mut plain = String::new();
                let mut rest = &*stderr;
                while let Some(at) = rest.find("\u{1b}[") {
                    plain.push_str(&rest[..at]);
                    let end = rest[at..].find('m').map_or(rest.len(), |end| at + end + 1);
                    rest = &rest[end..];
                }
                plain + rest
            };
            let status = out.status.code();
            let what = format!("{name} {flags:?}: status {status:?}: {}", plain.trim());
            let quiet = !plain.contains("panicked") && !plain.contains("crashed");
            let as_expected = if compiled {
                status == Some(0) && lib.exists() && quiet && !plain.contains("error")
            } else {
                status == Some(65)
                    && !lib.exists()
                    && quiet
                    && plain.matches(MESSAGE).count() == 1
                    && plain.matches("the initial value of").count() == 1
                    && plain.contains(NOTE)
            };
            if !as_expected {
                wrong.push(what);
            }
        }
        let _ = std::fs::remove_file(&lib);
    }
    let left: Vec<_> = std::fs::read_dir(&tmp)?
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|file| file.starts_with("openvaf-crash"))
        .collect();
    assert!(left.is_empty(), "crash logs: {left:?}");
    // nothing but the sources is in the folder
    let left: Vec<_> = std::fs::read_dir(&dir)?
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|file| !file.ends_with(".va") && file != "tmp")
        .collect();
    assert!(left.is_empty(), "left beside the sources: {left:?}");
    assert!(wrong.is_empty(), "{} cases are not as expected:\n{}", wrong.len(), wrong.join("\n"));
    std::fs::remove_dir_all(&dir)?;
    Ok(())
}

harness! {
    Test::new("cli::link_diode", &link_diode),
    Test::new("cli::simparam_at_setup", &simparam_at_setup),
    Test::new("cli::no_initial_value", &no_initial_value),
    Test::new("cli::exit_status", &exit_status),
    Test::new("cli::fatal_in_param", &fatal_in_param),
    Test::new("cli::event_value_lints", &event_value_lints),
    Test::new("cli::undeclared_net_lint", &undeclared_net_lint),
    Test::new("cli::output_not_writable", &output_not_writable),
    Test::new("cli::define_macro", &define_macro),
    Test::new("cli::link_diode_wasm", &link_diode_wasm),
    Test::new("cli::fast_math_flags", &fast_math_flags),
    Test::from_list(
        "cli::smoke_test",
         &smoke_test,
         &ignore_never,
         &[
            "--target_cpu generic",
            "--target_cpu skylake",
             // "--dump-json",
             "--supported-targets",
             "--batch",
             "--batch --cache-dir sourcegen",
             "-O 0",
             "-O 1",
             "-O 2",
             "-O 3",
             "-I sourcegen",
             "-D foo",
             "--print-expansion",
             "--supported-targets",
             "--lints",
             "-D all",
             "-D warnings",
             "-D macro_overwritten",
             "-W errors",
             "-W all",
             "-W macro_overwritten",
             "-A errors",
             "-A warnings",
             "-A all",
             "-A macro_overwritten",
        ]
    )
}
