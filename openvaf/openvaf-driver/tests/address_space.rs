//! Under a limit of the address space (`ulimit -v`) that leaves room for the compile,
//! twenty worker threads get the library that two get.
//!
//! The allocator of glibc gives a thread that allocates an arena of its own, and an
//! arena reserves 64 megabytes of address space at a time. LLVM allocates there. With
//! twenty workers the arenas asked for more than a limit of 700 MiB left, also for a
//! small model, and the compile ended at random: the workers could not be started (a
//! panic), or the system stopped the compiler after "Allocation failed" or a C++
//! exception, and now and then there was a library. With two workers the same compile
//! under the same limit gave its library in each of 48 runs. Under a limit the compiler
//! now keeps the arenas few (`arena_max` in `openvaf/openvaf/src/lib.rs`), unless the
//! user has set their number as a plain number above zero (`MALLOC_ARENA_MAX`, or
//! `glibc.malloc.arena_max` in `GLIBC_TUNABLES`): such a number stands.
//!
//! Not every limit leaves room, and that is not cured here. Near the least limit that a
//! compile needs, its end still differs from run to run, and the number of workers still
//! decides: in some cells of the measurements two workers got the library in every run
//! and 32 workers in none. The limits of these tests are ones under which their compiles
//! gave the library in every run of the measurements.
//!
//! The compiler is run as a process of its own, under the limit of a shell. It writes no
//! core file. Where the tests themselves run under a hard limit of the address space
//! that is smaller than a limit of a test, the shell cannot set that one: the test fails
//! and says so. The tests are for Linux with glibc: elsewhere this file has none.
#![cfg(all(target_os = "linux", target_env = "gnu"))]

use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

fn dir() -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("address_space");
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// How the compiler is run
#[derive(Clone, Copy)]
struct Run {
    /// The number of worker threads (`RAYON_NUM_THREADS`). Every run names it: the
    /// number of processors of the machine of the tests decides nothing.
    workers: u32,
    /// The limit of the address space in kilobytes (`ulimit -v`)
    address_space: Option<u64>,
    /// `MALLOC_ARENA_MAX` of the compiler's environment. `None`: it has none. It never
    /// has a `GLIBC_TUNABLES`. What the environment of the tests has of the two decides
    /// nothing.
    arena_max: Option<&'static str>,
}

/// Twenty workers and no limit
const TWENTY: Run = Run { workers: 20, address_space: None, arena_max: None };

/// Twenty workers under 700 MiB. A small model and one of 10,000 statements compiled
/// there in 16 of 16 runs with one arena, and also under 500 MiB.
const LIMITED: Run = Run { address_space: Some(700 * 1024), ..TWENTY };

/// The status with which the shell of a run ends where it cannot set the limit of the
/// run. The compiler has no such status.
const LIMIT_NOT_SET: i32 = 125;

/// What the compiler did with a source
struct Outcome {
    /// `None`: the system stopped the compiler
    code: Option<i32>,
    /// How it ended, in words, with the last line of its messages
    end: String,
    /// The library, where one was written
    library: Option<Vec<u8>>,
}

/// Runs the compiler on `source`. The library is `<name>.osdi` in the folder of this
/// file's tests; it is removed, and so are the object files that a compiler leaves
/// behind when it is stopped.
fn compile(name: &str, source: &Path, run: Run) -> Outcome {
    let dir = dir();
    let lib = dir.join(format!("{name}.osdi"));
    let stderr = dir.join(format!("{name}.stderr"));
    let _ = std::fs::remove_file(&lib);

    // `|| exit`: a limit above a hard limit that the tests themselves run under cannot
    // be set, and the compile would run under that other limit without a word
    let limit = run
        .address_space
        .map_or(String::new(), |kb| format!("ulimit -v {kb} || exit {LIMIT_NOT_SET}; "));
    let mut compiler = Command::new("sh");
    compiler.arg("-c").arg(format!("ulimit -c 0; {limit}exec \"$@\"")).arg("sh");
    compiler.arg(env!("CARGO_BIN_EXE_openvaf-r")).arg("-o").arg(&lib).arg(source);
    compiler.env("NO_COLOR", "1").env("RAYON_NUM_THREADS", run.workers.to_string());
    compiler.env_remove("GLIBC_TUNABLES");
    match run.arena_max {
        Some(arenas) => compiler.env("MALLOC_ARENA_MAX", arenas),
        None => compiler.env_remove("MALLOC_ARENA_MAX"),
    };
    let status =
        compiler.stdout(Stdio::null()).stderr(File::create(&stderr).unwrap()).status().unwrap();

    let library = std::fs::read(&lib).ok();
    let mut messages = Vec::new();
    File::open(&stderr).unwrap().take(100_000).read_to_end(&mut messages).unwrap();
    let messages = String::from_utf8_lossy(&messages);
    let last = messages.lines().rev().find(|line| !line.trim().is_empty()).unwrap_or("");
    let end = format!("{status}: {}", last.trim());
    let _ = std::fs::remove_file(&stderr);
    for entry in std::fs::read_dir(&dir).unwrap() {
        let entry = entry.unwrap();
        // the library and the object files `<name>.o…`
        if entry.file_name().to_string_lossy().starts_with(&format!("{name}.o")) {
            let _ = std::fs::remove_file(entry.path());
        }
    }
    if status.code() == Some(LIMIT_NOT_SET) {
        let kb = run.address_space.unwrap();
        panic!(
            "{name}: the limit of the address space of this run, {kb} kB, cannot be set: the \
             tests run under a smaller hard limit (`ulimit -H -v`): {end}"
        );
    }
    Outcome { code: status.code(), end, library }
}

/// `source` compiles `times` times in a row under `run`: every compile ends with status
/// 0 and a library, and the libraries have the same bytes, which are returned
fn compiles_every_time(name: &str, source: &Path, run: Run, times: usize) -> Vec<u8> {
    let found: Vec<Outcome> = (0..times).map(|_| compile(name, source, run)).collect();
    let ends: Vec<&str> = found.iter().map(|found| found.end.as_str()).collect();
    assert!(
        found.iter().all(|found| found.code == Some(0) && found.library.is_some()),
        "{name}: not every compile of {times} gave a library: {ends:#?}"
    );
    let first = found[0].library.clone().unwrap();
    assert!(
        found.iter().all(|found| found.library.as_ref() == Some(&first)),
        "{name}: the libraries of {times} compiles differ"
    );
    first
}

/// The diode of the integration tests: one small module
fn diode() -> PathBuf {
    stdx::project_root().join("integration_tests/DIODE/diode.va")
}

/// A source file that a test has written. It is removed when the test ends, also when
/// the test fails.
struct Written(PathBuf);

impl Drop for Written {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// A module whose evaluation is a chain of 10,000 sums, as the file `<name>.va`. Its
/// code is generated on a thread of its own: one more thread that allocates.
fn statements_10000(name: &str) -> Written {
    let source = dir().join(format!("{name}.va"));
    let text = format!(
        "`include \"disciplines.vams\"\nmodule m(a, b);\ninout a, b;\nelectrical a, b;\n\
         parameter real p = 1.0;\nreal x;\nanalog begin\nx = V(a, b);\n{}I(a, b) <+ x;\nend\n\
         endmodule\n",
        "x = x + 1.0;\n".repeat(10_000)
    );
    std::fs::write(&source, text).unwrap();
    Written(source)
}

/// Eight compiles of a small model with twenty workers under the limit: eight libraries
/// with the same bytes. Before, such a compile gave a library in 5 of 36 runs.
#[test]
fn small_model_with_twenty_workers_under_a_limit_compiles_every_time() {
    compiles_every_time("small", &diode(), LIMITED, 8);
}

/// The same with a long function, whose thread is one more
#[test]
fn long_function_with_twenty_workers_under_a_limit_compiles_every_time() {
    if stdx::skip_slow_tests() {
        return;
    }
    let source = statements_10000("long_source");
    compiles_every_time("long", &source.0, LIMITED, 8);
}

/// The long function under 2,560,000 kB: a limit that has room for the arenas of some
/// of the twenty workers and not of all. There the thread of the long function cost
/// libraries that the compiler made before it had that thread.
#[test]
fn long_function_with_twenty_workers_under_2500_mib_compiles_every_time() {
    if stdx::skip_slow_tests() {
        return;
    }
    let source = statements_10000("long_source_2500");
    let run = Run { address_space: Some(2_560_000), ..TWENTY };
    compiles_every_time("long_2500", &source.0, run, 8);
}

/// A `MALLOC_ARENA_MAX` that is no number above zero does not keep the compiler from
/// setting its own: with an empty one, with `0` and with `abc` the small model compiles
/// under the limit as it does without the variable. Before, the variable counted as set
/// because it was there, and such compiles gave a library in 1 of 48 runs.
#[test]
fn arenas_that_are_no_number_do_not_count_as_set() {
    for (name, arena_max) in [("not_set_empty", ""), ("not_set_0", "0"), ("not_set_abc", "abc")] {
        compiles_every_time(name, &diode(), Run { arena_max: Some(arena_max), ..LIMITED }, 3);
    }
}

/// A limit changes no byte: the library of a compile without a limit of its own, under
/// 3 GiB (the compile runs on the first thread) and under 8 GiB (on its thread with a
/// large stack)
#[test]
fn limit_of_the_address_space_changes_no_byte() {
    let expected = compiles_every_time("bytes", &diode(), TWENTY, 1);
    for gib in [3, 8] {
        let run = Run { address_space: Some(gib << 20), ..TWENTY };
        let found = compiles_every_time("bytes", &diode(), run, 1);
        assert!(found == expected, "the library under {gib} GiB is not the one without a limit");
    }
}
