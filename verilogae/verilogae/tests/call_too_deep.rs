//! A call of an analog function that is nested more than 10,000 levels deep, counted
//! through the functions that call it, in a model that VerilogAE compiles: the compile
//! ends with the error of the compiler, which names the place of the call, and no library
//! is loaded. That holds wherever VerilogAE lowers a call: in the analog block, in the
//! first value of a variable and in the value of a parameter. A call at level 10,000 is
//! compiled.
//!
//! VerilogAE compiles on the thread of its caller. Here that is a thread with a stack of
//! 256 megabytes in a process of its own, which is this test program started again for
//! the one test `compile_in_a_process_of_its_own`: a text this deep needs more stack than
//! a test has, and where the system stops the compile, that is a status here and not the
//! end of the tests. It writes no core file.
#![cfg(unix)]

use std::ffi::{c_char, c_void};
use std::fs::File;
use std::io::{BufRead, BufReader};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::ptr;

use camino::Utf8PathBuf;
use verilogae::api::{FatPtr, Meta, Opts, Slice};

/// A call at this level is compiled, a deeper one is refused
const LIMIT: usize = 10_000;

/// The variable of the environment that names the source of
/// `compile_in_a_process_of_its_own`
const SOURCE: &str = "OPENVAF_VAE_CALL_TOO_DEEP";

/// What `compile_in_a_process_of_its_own` prints in front of what it found
const FOUND: &str = "found: ";

/// A function of a variable (see `gen_func_obj` in `src/back.rs`)
type VarFun = extern "C" fn(
    usize,
    *mut FatPtr<f64>,
    *mut FatPtr<f64>,
    *mut FatPtr<f64>,
    *mut FatPtr<i32>,
    *mut *const c_char,
    *mut FatPtr<f64>,
    *mut FatPtr<i32>,
    *mut FatPtr<f64>,
    *mut c_void,
);

fn dir() -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("vae_call_too_deep");
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// Compiles the model that the variable `SOURCE` names and prints what it found: `loaded`
/// and the value of the first `(* retrieve *)` variable of the model, or `error` and the
/// error of the compile. Without the variable, which is how the tests are run, it does
/// nothing.
#[test]
fn compile_in_a_process_of_its_own() {
    let Ok(source) = std::env::var(SOURCE) else { return };
    let compile = move || {
        let file = Utf8PathBuf::from(source);
        let cache = file.with_extension("cache");
        // A list without elements that is not null: the lists of `Opts::default()` are
        // null, which a debug build does not read (`slice::from_raw_parts` in
        // `Slice::read`).
        let none = || Slice::<Slice<u8>>::from(&[][..]);
        let opts = Opts {
            cache_dir: Slice::from_raw_parts(cache.as_str().as_ptr(), cache.as_str().len()),
            include_dirs: none(),
            macro_flags: none(),
            allow_lints: none(),
            warn_lints: none(),
            deny_lints: none(),
            cg_flags: none(),
            ..Opts::default()
        };
        match verilogae::load(&file, true, &opts) {
            Ok(lib) => {
                let fun = unsafe { *lib.get::<VarFun>(b"fun.0\0").unwrap() };
                let mut temperature = FatPtr { ptr: ptr::null_mut(), meta: Meta { scalar: 300.0 } };
                let mut value = f64::NAN;
                fun(
                    0,
                    ptr::null_mut(),
                    ptr::null_mut(),
                    ptr::null_mut(),
                    ptr::null_mut(),
                    ptr::null_mut(),
                    ptr::null_mut(),
                    ptr::null_mut(),
                    &mut temperature,
                    &mut value as *mut f64 as *mut c_void,
                );
                println!("\n{FOUND}loaded {value}");
            }
            Err(err) => println!("\n{FOUND}error {err}"),
        }
        // the library is unloaded by now and removed with its folder
        let _ = std::fs::remove_dir_all(&cache);
    };
    let thread = std::thread::Builder::new().stack_size(256 << 20).spawn(compile).unwrap();
    thread.join().unwrap();
}

/// Compiles `text` as `<case>.va` in a process of its own. Returns what
/// `compile_in_a_process_of_its_own` found, how the process ended, and the lines of the
/// messages of the compile without the folder of the source.
fn compile(case: &str, text: &str) -> (Option<String>, String, Vec<String>) {
    let dir = dir();
    let source = dir.join(format!("{case}.va"));
    let stdout = dir.join(format!("{case}.stdout"));
    let stderr = dir.join(format!("{case}.stderr"));
    std::fs::write(&source, text).unwrap();

    let mut process = Command::new("sh");
    process.arg("-c").arg("ulimit -c 0; exec \"$@\"").arg("sh");
    process.arg(std::env::current_exe().unwrap());
    process.args(["--exact", "compile_in_a_process_of_its_own", "--nocapture"]);
    process.env(SOURCE, &source).env("NO_COLOR", "1").env("RAYON_NUM_THREADS", "2");
    process.stdout(File::create(&stdout).unwrap()).stderr(File::create(&stderr).unwrap());
    let status = process.stdin(Stdio::null()).status().unwrap();

    let lines = |file: &PathBuf| -> Vec<String> {
        BufReader::new(File::open(file).unwrap()).lines().take(60).map(Result::unwrap).collect()
    };
    let found = lines(&stdout).iter().find_map(|line| line.strip_prefix(FOUND).map(str::to_owned));
    let folders =
        [dir.clone(), dir.canonicalize().unwrap()].map(|dir| format!("{}/", dir.display()));
    let without_folder = |line: String| line.replace(&folders[0], "").replace(&folders[1], "");
    let messages: Vec<String> = lines(&stderr).into_iter().map(without_folder).collect();
    for file in [&source, &stdout, &stderr] {
        let _ = std::fs::remove_file(file);
    }
    (found, status.to_string(), messages)
}

/// Where the model calls the function at the top of its chain
#[derive(Clone, Copy)]
enum Top {
    /// `analog begin x = f3(1.0); end`: the block is level 1, the assignment level 2 and
    /// the call level 3
    Block,
    /// `real q = f3(1.0);`: the first value of a variable is level 1
    Variable,
    /// `parameter real q = f3(1.0);`: the value of a parameter is level 1
    Parameter,
}

/// The module `vae_deep` whose `(* retrieve *)` variable `x` is `f3(1.0)`, called at
/// `top`. Each of `f3`, `f2` and `f1` calls the next one as the first term of a sum whose
/// other terms are `1.0`, each on a line of its own, and `f0` is `v + 1.0`: with the
/// assignment, a sum for each term but one and the call, a function of `n` terms puts
/// what it calls `n + 1` levels deeper. The terms are as many as put the call of `f0` at
/// `level`.
fn model(level: usize, top: Top) -> String {
    let function = |name: &str, value: &str| {
        format!("analog function real {name};\ninput v;\nreal v;\n{name} = {value};\nendfunction\n")
    };
    let (first, declaration, statement) = match top {
        Top::Block => (3, "", "x = f3(1.0);"),
        Top::Variable => (1, "real q = f3(1.0);\n", "x = q;"),
        Top::Parameter => (1, "parameter real q = f3(1.0);\n", "x = q;"),
    };
    let terms = level - first - 3;
    let mut text = String::from("module vae_deep;\n");
    text.push_str(&function("f0", "v\n+ 1.0"));
    for k in 1..=3 {
        let count = terms / 3 + usize::from(k <= terms % 3);
        let value = format!("f{}(v){}", k - 1, "\n+ 1.0".repeat(count - 1));
        text.push_str(&function(&format!("f{k}"), &value));
    }
    text.push_str(declaration);
    text.push_str(&format!("(* retrieve *) real x;\nanalog begin\n{statement}\nend\nendmodule\n"));
    text
}

/// The call of `f0` at level 10,000 is compiled: the value of `x` is 2 for `f0` and one
/// for each further term of the three functions above it
#[test]
fn call_at_the_limit_is_compiled() {
    let (found, status, messages) = compile("at_the_limit", &model(LIMIT, Top::Block));
    assert_eq!(found.as_deref(), Some("loaded 9993"), "{status}: {messages:?}");
}

/// The call of `f0` at level 10,001 is the error of the compiler, with the place of the
/// call, and nothing is loaded: in the analog block, in the first value of a variable and
/// in the value of a parameter, which are the three places where VerilogAE lowers a call
#[test]
fn call_that_is_too_deep_is_the_error_of_the_compiler() {
    let expected = [
        "error: the call of analog function 'f0' in module 'vae_deep' is nested more than 10000 \
         levels deep",
        "   --> NAME.va:11:6",
        "   |",
        "11 | f1 = f0(v)",
        "   |      ^^^^^ this call is at level 10001",
        "   |",
        "   = the compiler puts the statements of an analog function where it is called: the \
         levels are the statements and expressions around the call, and around the call of each \
         function on the way to it",
        "",
        "error: could not compile `NAME.va` due to 1 previous errors",
        "",
    ];
    let tops = [(Top::Block, "block"), (Top::Variable, "variable"), (Top::Parameter, "parameter")];
    for (top, label) in tops {
        let name = format!("too_deep_in_{label}");
        let (found, status, messages) = compile(&name, &model(LIMIT + 1, top));
        assert_eq!(found.as_deref(), Some("error compilation failed"), "{name}: {status}");
        let expected: Vec<String> = expected.iter().map(|it| it.replace("NAME", &name)).collect();
        assert_eq!(messages, expected, "{name}");
    }
}
