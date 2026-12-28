//! The function that sets a model up is optimised with the passes of the first level
//! (`-O 1`) where the level of the compile is higher. Its code is generated at the level
//! of the compile, and every other function is optimised at that level, as before: the
//! unit test `levels_of_every_kind_at_every_level` of the crate `osdi` holds the level of
//! the passes and of the code generator for every function. The tests here look at what
//! the compiler prints.
//!
//! The set-up of a model tests for every parameter whether it was given, one test after
//! the other at the start of the function. From the second level on LLVM joined these
//! tests into one vector: sixteen parameters gave sixteen lines `extractelement <16 x
//! i1>`. With ten thousand parameters the compiler was ended by the system under a limit
//! of 2,000,000 kilobytes of address space (SIGABRT after "Rust cannot catch foreign
//! exceptions"; a debug build with LLVM 21). The first level has no pass that makes such
//! vectors.
//!
//! `--dump-ir` prints the optimised code of each function of a module as a section with
//! the header `Optimized LLVM IR for <function>_<symbol> in <module>`; the order of the
//! sections is not fixed. The compiler is run as a process of its own, and writes no core
//! file where the system stops it.

use std::fs::File;
use std::io::Read;
use std::path::PathBuf;
use std::process::Command;

fn dir() -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("setup_model_passes");
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// The command of the compiler, under a limit of the address space of `address_space`
/// kilobytes (`ulimit -v`; on Unix only). No core file is written where the system stops
/// the compiler.
#[cfg(unix)]
fn compiler(address_space: Option<u64>) -> Command {
    let limit = address_space.map_or(String::new(), |kb| format!("ulimit -v {kb}; "));
    let mut compiler = Command::new("sh");
    compiler.arg("-c").arg(format!("ulimit -c 0; {limit}exec \"$@\"")).arg("sh");
    compiler.arg(env!("CARGO_BIN_EXE_openvaf-r"));
    compiler
}

#[cfg(not(unix))]
fn compiler(address_space: Option<u64>) -> Command {
    assert!(address_space.is_none(), "the address space is limited on Unix only");
    Command::new(env!("CARGO_BIN_EXE_openvaf-r"))
}

/// What the compiler did with a source
struct Outcome {
    /// `None`: the system stopped the compiler
    code: Option<i32>,
    /// How it ended, in words
    status: String,
    /// The length of the library in bytes, where one was written
    library: Option<u64>,
    /// What it printed: the dump, where one was asked for
    printed: String,
    /// The first 2,000 bytes of its messages, without colours
    messages: String,
}

/// Runs the compiler with `args` and `workers` worker threads on `text` as `<name>.va`.
/// The library is `<name>.osdi`; it and the source are removed, and so are the object
/// files that a compiler leaves behind when it is stopped.
fn compile(
    name: &str,
    text: &str,
    args: &[&str],
    workers: u32,
    address_space: Option<u64>,
) -> Outcome {
    let dir = dir();
    let source = dir.join(format!("{name}.va"));
    let lib = dir.join(format!("{name}.osdi"));
    let stdout = dir.join(format!("{name}.stdout"));
    let stderr = dir.join(format!("{name}.stderr"));
    std::fs::write(&source, text).unwrap();
    let _ = std::fs::remove_file(&lib);

    let mut compiler = compiler(address_space);
    compiler.args(args).arg("-o").arg(&lib).arg(&source).env("NO_COLOR", "1");
    compiler.env("RAYON_NUM_THREADS", workers.to_string());
    let status = compiler
        .stdout(File::create(&stdout).unwrap())
        .stderr(File::create(&stderr).unwrap())
        .status()
        .unwrap();

    let library = std::fs::metadata(&lib).ok().map(|lib| lib.len());
    let printed = String::from_utf8_lossy(&std::fs::read(&stdout).unwrap()).into_owned();
    let mut messages = vec![0; 2000];
    let len = File::open(&stderr).unwrap().read(&mut messages).unwrap();
    messages.truncate(len);
    for file in [&source, &lib, &stdout, &stderr] {
        let _ = std::fs::remove_file(file);
    }
    for entry in std::fs::read_dir(&dir).unwrap() {
        let entry = entry.unwrap();
        if entry.file_name().to_string_lossy().starts_with(&format!("{name}.o")) {
            let _ = std::fs::remove_file(entry.path());
        }
    }
    Outcome {
        code: status.code(),
        status: status.to_string(),
        library,
        printed,
        messages: String::from_utf8_lossy(&messages).into_owned(),
    }
}

/// What `--dump-ir` printed for `text` at the level `level` (`-O`), with the further
/// arguments `args`: the compile ends with status 0 and a library
fn dump(name: &str, text: &str, level: u32, args: &[&str]) -> String {
    let level = level.to_string();
    let args = [&["-O", level.as_str(), "--dump-ir"][..], args].concat();
    let found = compile(name, text, &args, 2, None);
    assert_eq!(found.code, Some(0), "{name}: {}: {}", found.status, found.messages);
    assert!(found.library.is_some(), "{name}: no library: {}", found.messages);
    found.printed
}

/// How the header of a section of `--dump-ir` starts
const HEADER: &str = "Optimized LLVM IR for ";

/// The section of `dump` for the function `function` (`setup_model`, `setup_instance`,
/// `eval`, `access`) of the one module of the source: the lines behind the header that
/// begins `Optimized LLVM IR for <function>_`, up to the next header
fn section<'a>(dump: &'a str, function: &str) -> &'a str {
    let wanted = format!("{HEADER}{function}_");
    // where each header starts and ends
    let mut headers = Vec::new();
    let mut at = 0;
    for line in dump.split_inclusive('\n') {
        if line.starts_with(HEADER) {
            headers.push((at, at + line.len(), line.starts_with(&wanted)));
        }
        at += line.len();
    }
    let of_function: Vec<usize> = (0..headers.len()).filter(|&header| headers[header].2).collect();
    assert_eq!(of_function.len(), 1, "the sections of {function} among {} sections", headers.len());
    let end = headers.get(of_function[0] + 1).map_or(dump.len(), |next| next.0);
    &dump[headers[of_function[0]].1..end]
}

/// The lines of the function `function` itself in its section, from its `define` to the
/// brace that closes it. The section also holds what the function calls.
fn body<'a>(section: &'a str, function: &str) -> Vec<&'a str> {
    let name = format!(" @{function}_");
    let body: Vec<&str> = section
        .lines()
        .skip_while(|line| !(line.starts_with("define ") && line.contains(&name)))
        .take_while(|line| *line != "}")
        .collect();
    assert!(!body.is_empty(), "the section of {function} has no such function");
    body
}

/// The lines of `lines` that hold `text`
fn with<'a>(lines: impl IntoIterator<Item = &'a str>, text: &str) -> Vec<&'a str> {
    lines.into_iter().filter(|line| line.contains(text)).collect()
}

/// A vector of truth values, as LLVM writes its type: `<16 x i1>`
const FLAG_VECTOR: &str = " x i1>";
/// A vector of reals: `<2 x double>`
#[cfg(all(target_arch = "x86_64", feature = "llvm21"))]
const REAL_VECTOR: &str = " x double>";

const HEAD: &str =
    "`include \"disciplines.vams\"\nmodule m(a, b);\ninout a, b;\nelectrical a, b;\n";

/// A module with `count` parameters and nothing else
fn parameters(count: usize) -> String {
    let parameters: String = (0..count).map(|k| format!("parameter real q{k} = 1.0;\n")).collect();
    format!("{HEAD}{parameters}analog I(a, b) <+ V(a, b);\nendmodule\n")
}

/// A module with `count` parameters `q<k>`, as many values `c<k>` that follow from the
/// parameters alone (the set-up of the instance stores them, one beside the other) and as
/// many output variables `y<k>` that read a potential (the evaluation stores them, one
/// beside the other)
#[cfg(all(target_arch = "x86_64", feature = "llvm21"))]
fn values(count: usize) -> String {
    let each = |line: &dyn Fn(usize) -> String| (0..count).map(line).collect::<String>();
    format!(
        "{HEAD}{}{}{}analog begin\n{}{}I(a, b) <+ V(a, b);\nend\nendmodule\n",
        each(&|k| format!("parameter real q{k} = 1.0;\n")),
        each(&|k| format!("(* desc = \"y{k}\" *) real y{k};\n")),
        each(&|k| format!("real c{k};\n")),
        each(&|k| format!("c{k} = q{k} * q{k} + 1.0;\n")),
        each(&|k| format!("y{k} = c{k} * V(a, b);\n")),
    )
}

/// Sixteen parameters at the second and at the third level, with `-s` and without: the
/// section of the function that sets the model up has no vector of flags. It had sixteen
/// lines with one.
#[test]
fn no_flag_vector_in_setup_model() {
    let source = parameters(16);
    let runs: [(&str, u32, &[&str]); 4] = [
        ("flags_o3", 3, &[]),
        ("flags_o2", 2, &[]),
        ("flags_o3_s", 3, &["-s"]),
        ("flags_o2_s", 2, &["-s"]),
    ];
    let mut wrong = Vec::new();
    for (name, level, args) in runs {
        let printed = dump(name, &source, level, args);
        let section = section(&printed, "setup_model");
        // the function is there, and it is optimised
        let body = body(section, "setup_model");
        let not_optimised = with(body.iter().copied(), " = alloca ");
        let vectors = with(section.lines(), FLAG_VECTOR);
        if !vectors.is_empty() || !not_optimised.is_empty() {
            wrong.push(format!(
                "-O {level} {args:?}: {} lines with a vector of flags, {} with `alloca`; the \
                 first: {}",
                vectors.len(),
                not_optimised.len(),
                vectors.first().or(not_optimised.first()).unwrap().trim()
            ));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// Ten thousand parameters compile under a limit of 2,000,000 kilobytes of address space,
/// with four worker threads (each thread takes address space of its own)
#[cfg(unix)]
#[test]
fn ten_thousand_parameters() {
    if stdx::skip_slow_tests() {
        return;
    }
    let found = compile("parameters_10000", &parameters(10_000), &[], 4, Some(2_000_000));
    assert_eq!(found.code, Some(0), "{}: {}", found.status, found.messages);
    assert!(found.library.is_some(), "no library: {}", found.messages);
}

/// Below the second level nothing changes for the function that sets the model up: at
/// `-O 0` it is not optimised (it has its `alloca` and one test for each of the sixteen
/// parameters), at `-O 1` it is, and neither has a vector of flags. (At `-O 0` the section
/// holds every function of the compiler's library, some with such vectors of their own:
/// there the function alone is looked at.)
#[test]
fn setup_model_below_the_second_level() {
    let source = parameters(16);

    let printed_0 = dump("below_o0", &source, 0, &[]);
    let section_0 = section(&printed_0, "setup_model");
    let body_0 = body(section_0, "setup_model");
    assert!(!with(body_0.iter().copied(), " = alloca ").is_empty(), "-O 0: no `alloca`");
    let tests = with(body_0.iter().copied(), " = icmp ne i32 ").len();
    assert!(tests >= 16, "-O 0: {tests} tests of flags");
    assert_eq!(with(body_0.iter().copied(), FLAG_VECTOR), [""; 0], "-O 0");

    let printed_1 = dump("below_o1", &source, 1, &[]);
    let section_1 = section(&printed_1, "setup_model");
    let body_1 = body(section_1, "setup_model");
    assert_eq!(with(body_1.iter().copied(), " = alloca "), [""; 0], "-O 1");
    assert_eq!(with(section_1.lines(), FLAG_VECTOR), [""; 0], "-O 1");
}

/// The other functions keep the level of the compile. Sixteen values that the set-up of
/// the instance stores side by side and sixteen that the evaluation stores side by side:
/// from the second level on LLVM makes vectors of reals of them in both functions, below
/// it in neither.
///
/// Whether LLVM makes such a vector is its own decision, which was seen with LLVM 21 for
/// x86-64 only: the test runs there alone.
#[cfg(all(target_arch = "x86_64", feature = "llvm21"))]
#[test]
fn other_functions_keep_the_level() {
    let source = values(16);
    let mut wrong = Vec::new();
    for level in 0..=3 {
        let printed = dump(&format!("values_o{level}"), &source, level, &[]);
        for function in ["setup_instance", "eval"] {
            let section = section(&printed, function);
            let vectors = with(body(section, function), REAL_VECTOR).len();
            if (vectors > 0) != (level >= 2) {
                wrong.push(format!("-O {level}: {vectors} lines with a vector in {function}"));
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}
