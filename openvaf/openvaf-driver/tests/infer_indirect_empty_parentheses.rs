//! An indirect branch assignment whose constraint is a pair of parentheses with nothing
//! between them (`V(a) : () ;`) is refused with the error of the parser for the
//! expression that is missing.
//!
//! The compiler is run. The type checking says nothing of a constraint that is missing,
//! because the parser has reported it: where the parser said nothing of `()`, no error
//! was left and the expression that is missing reached the lowering of the module.

use std::path::Path;
use std::process::Command;

use stdx::openvaf_test_data;

#[test]
fn constraint_in_empty_parentheses() {
    let name = "infer_indirect_empty_parentheses";
    let source = openvaf_test_data("ui").join(format!("{name}.va"));
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
    std::fs::create_dir_all(&dir).unwrap();
    let lib = dir.join(format!("{name}.osdi"));
    let _ = std::fs::remove_file(&lib);
    let out = Command::new(env!("CARGO_BIN_EXE_openvaf-r"))
        .args(["-O", "0", "-o"])
        .arg(&lib)
        .arg(&source)
        .output()
        .unwrap();
    let written = lib.exists();
    let _ = std::fs::remove_file(&lib);
    // without the colours
    let mut stderr = String::new();
    let mut colour = false;
    for c in String::from_utf8_lossy(&out.stderr).chars() {
        match c {
            '\u{1b}' => colour = true,
            'm' if colour => colour = false,
            _ if !colour => stderr.push(c),
            _ => (),
        }
    }
    assert!(!stderr.contains("panicked"), "{stderr}");
    assert_eq!(out.status.code(), Some(65), "{stderr}");
    let errors: Vec<&str> = stderr.lines().filter(|line| line.starts_with("error")).collect();
    assert_eq!(errors.len(), 2, "{stderr}");
    assert!(errors[0].starts_with("error: unexpected token ')'; expected '(', "), "{stderr}");
    assert!(errors[1].ends_with("due to 1 previous errors"), "{stderr}");
    // the parenthesis that closes
    assert!(stderr.contains(&format!("{name}.va:5:16\n")), "{stderr}");
    assert!(!written, "a library was written");
}
