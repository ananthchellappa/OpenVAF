use std::env;
use std::path::PathBuf;

use mini_harness::{harness, Result};
use stdx::{ignore_never, project_root};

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

harness! {
    Test::new("cli::link_diode", &link_diode),
    Test::new("cli::exit_status", &exit_status),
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
