//! Parentheses with nothing between them where an expression stands (`x = ();`) are an
//! error of the source: one error, that of an expression which is missing (`x = ;`),
//! marked at the parenthesis that closes.
//!
//! The compiler is run. Without the error the parser said nothing, and the expression
//! that is missing reached the lowering of the module, which stopped the compiler.

use std::path::Path;
use std::process::Command;

use stdx::openvaf_test_data;

/// What the compiler writes to stderr for `source`, without the colours, its exit code
/// and whether it wrote a library
fn compile(source: &Path, name: &str) -> (String, Option<i32>, bool) {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("parser_empty_parentheses");
    std::fs::create_dir_all(&dir).unwrap();
    let lib = dir.join(format!("{name}.osdi"));
    let _ = std::fs::remove_file(&lib);
    let out = Command::new(env!("CARGO_BIN_EXE_openvaf-r"))
        .args(["-O", "0", "-o"])
        .arg(&lib)
        .arg(source)
        .output()
        .unwrap();
    let written = lib.exists();
    let _ = std::fs::remove_file(&lib);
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
    (stderr, out.status.code(), written)
}

/// `openvaf/test_data/ui/parser_empty_parentheses_<name>.va` is refused with one error, at
/// the parenthesis in `line` and `column`
fn check(name: &str, line: u32, column: u32) {
    let name = format!("parser_empty_parentheses_{name}");
    let source = openvaf_test_data("ui").join(format!("{name}.va"));
    let (stderr, code, written) = compile(&source, &name);
    assert!(!stderr.contains("panicked"), "{name}: {stderr}");
    assert_eq!(code, Some(65), "{name}: {stderr}");
    let errors: Vec<&str> = stderr.lines().filter(|line| line.starts_with("error")).collect();
    assert_eq!(errors.len(), 2, "{name}: {stderr}");
    assert!(
        errors[0].starts_with("error: unexpected token ')'; expected '(', "),
        "{name}: {stderr}"
    );
    assert!(errors[1].ends_with("due to 1 previous errors"), "{name}: {stderr}");
    assert!(stderr.contains(&format!("{name}.va:{line}:{column}\n")), "{name}: {stderr}");
    assert!(!written, "{name}: a library was written");
}

/// A module whose analog block is `stmt` compiles without a diagnostic
fn compiles(name: &str, stmt: &str) {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("parser_empty_parentheses");
    std::fs::create_dir_all(&dir).unwrap();
    let source = dir.join(format!("{name}.va"));
    std::fs::write(&source, format!("module m;\nreal x;\nanalog {stmt}\nendmodule\n")).unwrap();
    let (stderr, code, written) = compile(&source, name);
    let _ = std::fs::remove_file(&source);
    assert_eq!(code, Some(0), "{name}: {stderr}");
    assert!(!stderr.contains("error") && !stderr.contains("warning"), "{name}: {stderr}");
    assert!(written, "{name}: no library was written");
}

#[test]
fn value_of_an_assignment() {
    check("assign", 3, 13);
}

#[test]
fn operand() {
    check("operand", 3, 15);
}

#[test]
fn argument_of_a_function() {
    check("function_argument", 7, 17);
}

#[test]
fn argument_of_strobe() {
    check("strobe_argument", 7, 17);
}

#[test]
fn head_of_a_for_loop() {
    check("for_head", 7, 14);
}

/// An expression in parentheses is that expression, as it was
#[test]
fn expression_in_parentheses() {
    compiles("paren", "x = (1);");
    compiles("paren_paren", "x = ((1));");
}

/// The parentheses of a call without arguments are no expression
#[test]
fn call_without_arguments() {
    compiles("call", "x = $abstime();");
}
