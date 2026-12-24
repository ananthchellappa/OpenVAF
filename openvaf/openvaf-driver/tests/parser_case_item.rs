//! A case item without a value (`: statement`) is an error of the source:
//! "analog_expression { , analog_expression } : analog_statement_or_null" (Verilog-AMS
//! 2023, Syntax 5-9) has one in front of the colon.
//!
//! The compiler is run. Without the error such an item reached the MIR builder: behind
//! `case (p + 1)` a check of the builder failed, and behind `case (1)` and `case (p)` a
//! library was written.

use std::path::Path;
use std::process::Command;

/// Compiles a module whose case statement has `selector` and one item, without a value
fn check(name: &str, selector: &str) {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("parser_case_item");
    std::fs::create_dir_all(&dir).unwrap();
    let source = dir.join(format!("{name}.va"));
    let lib = dir.join(format!("{name}.osdi"));
    let text = format!(
        "module m;\nparameter integer p = 0;\nreal x;\n\
         analog case ({selector})\n : x = 1.0;\nendcase\nendmodule\n"
    );
    std::fs::write(&source, text).unwrap();
    let _ = std::fs::remove_file(&lib);
    let out = Command::new(env!("CARGO_BIN_EXE_openvaf-r"))
        .args(["-O", "0", "-o"])
        .arg(&lib)
        .arg(&source)
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&out.stderr);
    let written = lib.exists();
    let _ = std::fs::remove_file(&lib);
    let _ = std::fs::remove_file(&source);
    assert!(!stderr.contains("panicked"), "{name}: {stderr}");
    assert_eq!(out.status.code(), Some(65), "{name}: {stderr}");
    assert!(stderr.contains("unexpected token ':'; expected 'default', "), "{name}: {stderr}");
    assert!(!written, "{name}: a library was written");
}

#[test]
fn behind_a_number() {
    check("number", "1");
}

#[test]
fn behind_a_parameter() {
    check("parameter", "p");
}

#[test]
fn behind_an_expression() {
    check("expression", "p + 1");
}
