//! The dumps of the LLVM IR have one order.
//!
//! `--dump-unopt-ir` and `--dump-ir` print a section for each function of each module,
//! which starts with a line `LLVM IR for <function> in <module>` or `Optimized LLVM IR for
//! <function> in <module>`. The sections stand module by module, in the order of the
//! modules in the source, and of each module `access`, `setup_model`, `setup_instance`
//! and `eval`. A dump has the same bytes in every run and with every number of worker
//! threads, so that two dumps can be compared.
//!
//! The functions are generated side by side, and the sections were printed in the order
//! of a hash table that the worker threads filled: one order with one worker, another one
//! with two, and with twenty a different one from run to run.
//!
//! The compiler is run as a process of its own, and a dump goes to a file that is read
//! line by line.

use std::fs::File;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// What `--dump-unopt-ir` prints in front of the name of a function
const UNOPTIMISED: &str = "LLVM IR for ";
/// What `--dump-ir` prints in front of the name of a function
const OPTIMISED: &str = "Optimized LLVM IR for ";

/// The functions of a module, in the order of a dump
const FUNCTIONS: [&str; 4] = ["access", "setup_model", "setup_instance", "eval"];

/// The numbers of worker threads of the runs
const WORKERS: [u32; 3] = [1, 2, 20];

/// Three modules whose names are neither in the order of the alphabet nor in its reverse
const THREE_MODULES: &str = r#"`include "disciplines.vams"

module mid(a, b);
    inout a, b;
    electrical a, b;
    parameter real r = 1.0 from (0:inf);
    analog I(a, b) <+ V(a, b) / r;
endmodule

module zed(a, b);
    inout a, b;
    electrical a, b;
    parameter real c = 1.0e-12 from [0:inf);
    analog I(a, b) <+ ddt(c * V(a, b));
endmodule

module abe(a, b);
    inout a, b;
    electrical a, b;
    parameter real is = 1.0e-14 from (0:inf);
    parameter real n = 1.0 from (0:inf);
    analog I(a, b) <+ is * (limexp(V(a, b) / (n * $vt)) - 1.0);
endmodule
"#;

/// The modules of [`THREE_MODULES`] in the order of the source
const THREE: [&str; 3] = ["mid", "zed", "abe"];

/// One module
const ONE_MODULE: &str = r#"`include "disciplines.vams"
module r1(a, b);
inout a, b;
electrical a, b;
parameter real r = 1.0;
analog I(a, b) <+ V(a, b) / r;
endmodule
"#;

/// The dumps that a run asks for: the options, and what stands in front of the names of
/// the functions, in the order of the output
type Dumps = (&'static [&'static str], &'static [&'static str]);

const IR: Dumps = (&["--dump-ir"], &[OPTIMISED]);
const UNOPT_IR: Dumps = (&["--dump-unopt-ir"], &[UNOPTIMISED]);
/// Both dumps: the unoptimised IR of every function stands in front of the optimised IR
const BOTH: Dumps = (&["--dump-ir", "--dump-unopt-ir"], &[UNOPTIMISED, OPTIMISED]);

/// The folder of a test. It is removed with all that is in it when the test ends, also
/// when the test fails.
struct Dir(PathBuf);

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

impl std::ops::Deref for Dir {
    type Target = Path;

    fn deref(&self) -> &Path {
        &self.0
    }
}

/// The folder of the test `test`, with `text` as the source `m.va`
fn dir(test: &str, text: &str) -> Dir {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("dump_order").join(test);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("m.va"), text).unwrap();
    Dir(dir)
}

/// Runs the compiler in `dir` on `m.va` with `args`, `workers` threads that generate code
/// and no colours. The standard output is the file `output` of `dir`. Returns the library
/// `m.osdi`, which is removed.
fn compile(dir: &Path, args: &[&str], workers: u32, output: &str) -> Vec<u8> {
    let messages = dir.join("stderr");
    let status = Command::new(env!("CARGO_BIN_EXE_openvaf-r"))
        .args(args)
        .args(["-o", "m.osdi", "m.va"])
        .current_dir(dir)
        .env("NO_COLOR", "1")
        .env("RAYON_NUM_THREADS", workers.to_string())
        .stdin(Stdio::null())
        .stdout(File::create(dir.join(output)).unwrap())
        .stderr(File::create(&messages).unwrap())
        .status()
        .unwrap();
    let messages = std::fs::read_to_string(&messages).unwrap();
    assert_eq!(status.code(), Some(0), "{args:?} with {workers} workers: {messages}");
    let lib = dir.join("m.osdi");
    let library = std::fs::read(&lib).unwrap();
    std::fs::remove_file(lib).unwrap();
    library
}

/// The first lines of the sections of the dumps in the file `output`, in its order,
/// without the symbol of the module: `LLVM IR for setup_model in zed`. The IR of a
/// section is that of the function that its first line names.
fn sections(output: &Path) -> Vec<String> {
    let mut lines = BufReader::new(File::open(output).unwrap()).lines().map(Result::unwrap);
    let mut sections = Vec::new();
    while let Some(line) = lines.next() {
        let Some(dump) = [UNOPTIMISED, OPTIMISED].into_iter().find(|dump| line.starts_with(dump))
        else {
            continue;
        };
        // LLVM IR for setup_model_1 in zed
        let (name, module) = line[dump.len()..].split_once(" in ").expect(&line);
        let (function, _symbol) = name.rsplit_once('_').expect(&line);
        assert_eq!(lines.next(), Some(format!("; ModuleID = '{name}'")), "behind '{line}'");
        sections.push(format!("{dump}{function} in {module}"));
    }
    sections
}

/// What [`sections`] gives for the dumps `dumps` of a source with `modules`, in the
/// order of the source: dump by dump, module by module, the four functions of each
fn expected(dumps: &[&str], modules: &[&str]) -> Vec<String> {
    let mut expected = Vec::new();
    for dump in dumps {
        for module in modules {
            expected.extend(FUNCTIONS.map(|function| format!("{dump}{function} in {module}")));
        }
    }
    expected
}

/// The sections of each of `dumps` of the source `text` with `modules` are in order,
/// with each number of `workers`
fn in_order(test: &str, text: &str, modules: &[&str], dumps: &[Dumps], workers: &[u32]) {
    let dir = dir(test, text);
    let mut wrong = Vec::new();
    for (args, starts) in dumps {
        let expected = expected(starts, modules);
        for &workers in workers {
            compile(&dir, args, workers, "stdout");
            let found = sections(&dir.join("stdout"));
            if found != expected {
                wrong.push(format!("{args:?} with {workers} workers:\n  {}", found.join("\n  ")));
            }
        }
    }
    assert!(wrong.is_empty(), "{} runs are not in order:\n{}", wrong.len(), wrong.join("\n"));
}

/// `count` modules, a resistor each, and their names in the order of the source, which
/// is not that of the alphabet or of their numbers: `m3`, `m10`, `m17`, …
fn resistors(count: usize) -> (String, Vec<String>) {
    let names: Vec<String> = (0..count).map(|i| format!("m{}", (7 * i + 3) % count)).collect();
    let mut text = "`include \"disciplines.vams\"\n".to_owned();
    for (i, name) in names.iter().enumerate() {
        text += &format!(
            "module {name}(a, b);\ninout a, b;\nelectrical a, b;\nparameter real r = {}.0;\n\
             analog I(a, b) <+ V(a, b) / r;\nendmodule\n",
            i + 1
        );
    }
    (text, names)
}

/// The optimised IR of three modules, also without optimisation by LLVM (the dump is
/// then that of the IR as it is generated) and with hidden state
#[test]
fn dump_ir_headers_in_order() {
    let dumps: [Dumps; 3] =
        [IR, (&["-O", "0", "--dump-ir"], &[OPTIMISED]), (&["-s", "--dump-ir"], &[OPTIMISED])];
    in_order("ir_headers", THREE_MODULES, &THREE, &dumps, &WORKERS);
}

#[test]
fn dump_unopt_ir_headers_in_order() {
    let dumps: [Dumps; 3] = [
        UNOPT_IR,
        (&["-O", "0", "--dump-unopt-ir"], &[UNOPTIMISED]),
        (&["-s", "--dump-unopt-ir"], &[UNOPTIMISED]),
    ];
    in_order("unopt_ir_headers", THREE_MODULES, &THREE, &dumps, &WORKERS);
}

/// Both dumps in one run, the options in either order: the unoptimised IR of the twelve
/// functions, then their optimised IR
#[test]
fn both_dumps_headers_in_order() {
    let dumps: [Dumps; 2] = [BOTH, (&["--dump-unopt-ir", "--dump-ir"], &[UNOPTIMISED, OPTIMISED])];
    in_order("both_headers", THREE_MODULES, &THREE, &dumps, &WORKERS);
}

#[test]
fn one_module_in_order() {
    in_order("one_module", ONE_MODULE, &["r1"], &[IR, UNOPT_IR, BOTH], &WORKERS);
}

/// 160 functions. The symbols of the modules are numbers in the base 36: from the 37th
/// module on (the symbol `10`) their order as texts is not the order of the modules, and
/// from the eleventh on that of their numbers as decimal texts is not.
#[test]
fn forty_modules_in_order() {
    let (text, names) = resistors(40);
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    in_order("forty_modules", &text, &names, &[IR], &WORKERS);
}

/// 1,600 functions
#[test]
fn four_hundred_modules_in_order() {
    if stdx::skip_slow_tests() {
        return;
    }
    let (text, names) = resistors(400);
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    in_order("four_hundred_modules", &text, &names, &[IR], &[2, 20]);
}

/// The number of the first line in which the two files differ
fn first_difference(first: &Path, second: &Path) -> Option<usize> {
    let mut first = BufReader::new(File::open(first).unwrap());
    let mut second = BufReader::new(File::open(second).unwrap());
    let (mut line, mut other) = (Vec::new(), Vec::new());
    let mut number = 0;
    loop {
        number += 1;
        line.clear();
        other.clear();
        let read = first.read_until(b'\n', &mut line).unwrap();
        second.read_until(b'\n', &mut other).unwrap();
        if line != other {
            return Some(number);
        }
        if read == 0 {
            return None;
        }
    }
}

/// Eight runs with 20 workers write the bytes that a run with one worker writes: each
/// dump by itself, and both together
#[test]
fn dump_is_the_same_every_run() {
    let dir = dir("every_run", THREE_MODULES);
    let mut wrong = Vec::new();
    for (args, _) in [IR, UNOPT_IR, BOTH] {
        compile(&dir, args, 1, "one_worker");
        assert_ne!(dir.join("one_worker").metadata().unwrap().len(), 0, "{args:?}: no dump");
        for run in 1..=8 {
            compile(&dir, args, 20, "stdout");
            if let Some(line) = first_difference(&dir.join("one_worker"), &dir.join("stdout")) {
                wrong.push(format!("{args:?}, run {run} with 20 workers: line {line}"));
            }
        }
    }
    assert!(
        wrong.is_empty(),
        "{} runs differ from the run with one worker:\n{}",
        wrong.len(),
        wrong.join("\n")
    );
}

/// The numbers of empty lines in front of each first line of a section but the first
/// one of the file `output`, and at the end of the file
fn empty_lines(output: &Path) -> (Vec<usize>, usize) {
    let (mut between, mut empty) = (Vec::new(), 0);
    let mut first = true;
    for line in BufReader::new(File::open(output).unwrap()).lines().map(Result::unwrap) {
        if line.is_empty() {
            empty += 1;
            continue;
        }
        if line.starts_with(UNOPTIMISED) || line.starts_with(OPTIMISED) {
            if !first {
                between.push(empty);
            }
            first = false;
        }
        empty = 0;
    }
    (between, empty)
}

/// An empty line follows each section. The IR of a section is printed as a line, and it
/// ends with the end of a line itself: two empty lines stand behind its last line.
#[test]
fn empty_line_behind_each_section() {
    let dir = dir("empty_line", THREE_MODULES);
    for ((args, starts), count) in [IR, UNOPT_IR, BOTH].into_iter().zip([12, 12, 24]) {
        compile(&dir, args, 1, "stdout");
        assert_eq!(sections(&dir.join("stdout")), expected(starts, &THREE), "{args:?}");
        let (between, last) = empty_lines(&dir.join("stdout"));
        assert_eq!(between, vec![2; count - 1], "{args:?}: empty lines between sections");
        assert_eq!(last, 2, "{args:?}: empty lines behind the last section");
    }
}

/// The dump of a run with both options is the unoptimised dump and behind it the
/// optimised one, byte for byte: each section has the text of its first line's dump
#[test]
fn both_dumps_are_the_two_dumps() {
    let dir = dir("two_dumps", THREE_MODULES);
    compile(&dir, UNOPT_IR.0, 1, "unoptimised");
    compile(&dir, IR.0, 1, "optimised");
    compile(&dir, BOTH.0, 1, "both");
    let sizes = ["unoptimised", "optimised"].map(|dump| dir.join(dump).metadata().unwrap().len());
    assert!(sizes[0] != 0 && sizes[1] != 0, "no dump: {sizes:?} bytes");
    assert_ne!(first_difference(&dir.join("unoptimised"), &dir.join("optimised")), None);
    let mut two = File::create(dir.join("two")).unwrap();
    for dump in ["unoptimised", "optimised"] {
        std::io::copy(&mut File::open(dir.join(dump)).unwrap(), &mut two).unwrap();
    }
    drop(two);
    let differs = first_difference(&dir.join("two"), &dir.join("both"));
    assert_eq!(differs, None, "the first line that differs");
}

/// The library is the same with and without the dumps, and with one worker and twenty
#[test]
fn library_is_the_same_with_the_dumps() {
    let dir = dir("library", THREE_MODULES);
    let library = compile(&dir, &[], 1, "stdout");
    assert_eq!(dir.join("stdout").metadata().unwrap().len(), 0, "no dump was asked for");
    for workers in [1, 20] {
        for args in [&[][..], IR.0, UNOPT_IR.0, BOTH.0] {
            let same = compile(&dir, args, workers, "stdout") == library;
            assert!(same, "{args:?} with {workers} workers: another library");
        }
    }
}
