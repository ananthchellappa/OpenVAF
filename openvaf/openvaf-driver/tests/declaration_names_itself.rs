//! A declaration that names itself is refused with its errors, and the compiler ends as
//! it does for any source that it refuses: an alias whose chain of aliases comes back to
//! it, a parameter whose value or range reads the parameter, a discipline whose binding
//! names a slot of a discipline.
//!
//! The compiler is run: each of these sources ends with its errors and the exit code of a
//! source that is refused, and no library is written.

use std::path::Path;
use std::process::Command;

use stdx::openvaf_test_data;

/// What the compiler writes to stderr for `source`, without the colours, its exit code
/// and whether it wrote a library
fn compile(source: &Path, name: &str) -> (String, Option<i32>, bool) {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("declaration_names_itself");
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

/// `openvaf/test_data/ui/<name>.va` is refused with the errors `expected`, in the order
/// of the source
fn refused(name: &str, expected: &[String]) {
    let source = openvaf_test_data("ui").join(format!("{name}.va"));
    let (stderr, code, written) = compile(&source, name);
    assert!(!stderr.contains("panicked"), "{name}: {stderr}");
    assert_eq!(code, Some(65), "{name}: {stderr}");
    let errors: Vec<&str> = stderr.lines().filter(|line| line.starts_with("error")).collect();
    let (last, errors) = errors.split_last().unwrap_or_else(|| panic!("{name}: {stderr}"));
    assert_eq!(errors, expected, "{name}: {stderr}");
    assert!(
        last.ends_with(&format!("due to {} previous errors", expected.len())),
        "{name}: {stderr}"
    );
    assert!(!written, "{name}: a library was written");
}

/// A module with the declarations `items` compiles without a diagnostic
fn compiles(name: &str, items: &str) {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("declaration_names_itself");
    std::fs::create_dir_all(&dir).unwrap();
    let source = dir.join(format!("{name}.va"));
    std::fs::write(&source, format!("module m;\n{items}\nendmodule\n")).unwrap();
    let (stderr, code, written) = compile(&source, name);
    let _ = std::fs::remove_file(&source);
    assert_eq!(code, Some(0), "{name}: {stderr}");
    assert!(!stderr.contains("error") && !stderr.contains("warning"), "{name}: {stderr}");
    assert!(written, "{name}: no library was written");
}

fn itself(name: &str) -> String {
    format!("error: definition of '{name}' references '{name}' itself")
}

fn own_alias(name: &str, alias: &str) -> String {
    format!("error: definition of '{name}' references its own alias '{alias}'")
}

fn afterwards(def: &str, param: &str) -> String {
    format!("error: definition of '{def}' references parameter '{param}' defined afterwards")
}

/// A ring of one, of two and of three aliases, and an alias that leads into a ring
#[test]
fn aliases_in_a_ring() {
    let aliases = ["one", "a2", "b2", "a3", "b3", "c3", "into"];
    let expected: Vec<String> = aliases
        .iter()
        .map(|alias| format!("error: alias chain of '{alias}' forms a cycle"))
        .collect();
    refused("alias_cycle", &expected);
}

/// With a declared type and without, in the value and in the range
#[test]
fn parameter_reads_itself() {
    let expected: Vec<String> =
        ["u", "lu", "ur", "r", "i", "lr", "rr", "g"].iter().map(|name| itself(name)).collect();
    refused("param_itself", &expected);
}

/// Parameters without a declared type in a ring of two and of three, and one whose value
/// is its own alias
#[test]
fn parameters_without_a_type_in_a_ring() {
    let expected = [
        afterwards("p2", "q2"),
        afterwards("p3", "q3"),
        afterwards("q3", "r3"),
        own_alias("pa", "a"),
    ];
    refused("param_untyped_cycle", &expected);
}

/// By a path that leads to the parameter, in the value, in the range, with `$param_given`
/// and as the argument of a function; and an element of an array parameter in its own
/// value and in the range of the array
#[test]
fn parameter_reads_itself_by_a_path() {
    let expected: Vec<String> = ["hq", "hr", "hg", "hf", "e0[0]", "e1[1]", "er[0]"]
        .iter()
        .map(|name| itself(name))
        .collect();
    refused("param_itself_path", &expected);
}

/// The potential that is the potential of the discipline, and a potential and a flow that
/// are each other
#[test]
fn discipline_binding_names_a_slot() {
    let expected = vec!["error: illegal nature identifier".to_owned(); 3];
    refused("discipline_slot_itself", &expected);
}

/// A parameter whose value or range reads its own alias, with a declared type and (the
/// last one) without
#[test]
fn parameter_reads_its_own_alias() {
    let expected: Vec<String> =
        (1..=11).map(|k| own_alias(&format!("p{k}"), &format!("a{k}"))).collect();
    refused("param_own_alias", &expected);
}

/// What compiled before: an alias of an alias that ends at a parameter, a parameter with
/// a declared type whose value is the alias of another parameter, a value that calls a
/// function which reads the parameter, and a parameter that is declared before
#[test]
fn declarations_that_stay() {
    compiles("alias_of_alias", "parameter real p = 1.0;\naliasparam a = b;\naliasparam b = p;");
    compiles(
        "value_is_other_alias",
        "parameter real q = 1.0;\naliasparam a = q;\nparameter real p = a;",
    );
    let function = "analog function real f; input a; real a; f = a * p; endfunction";
    compiles("function_reads", &format!("{function}\nparameter real p = f(1.0);"));
    compiles("function_reads_untyped", &format!("{function}\nparameter p = f(1.0);"));
    compiles("earlier", "parameter p = 2.0;\nparameter q = p from [0:p];");
}

/// What compiles: a parameter that is declared before by its path, an element that reads
/// the element before it, the elements of another array, and a parameter with a declared
/// type that reads the alias of another parameter by the path of the alias
#[test]
fn declarations_by_a_path_that_stay() {
    compiles("earlier_by_a_path", "parameter real p = 1.0;\nparameter real q = m.p;");
    compiles("earlier_element", "parameter real arr[0:1] = {1.0, arr[0]};");
    compiles(
        "other_array",
        "parameter real brr[0:1] = {1.0, 2.0};\nparameter real arr[0:1] = {brr[0], m.brr[1]};",
    );
    compiles(
        "other_alias_by_a_path",
        "parameter real q = 1.0;\naliasparam al = q;\nparameter real p = m.al;",
    );
}
