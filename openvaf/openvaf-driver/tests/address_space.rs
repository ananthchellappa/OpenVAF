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
//! Under a limit mimalloc, the allocator of the code of the compiler itself, reserves no
//! address space ahead. Where the limit had room for the gibibyte that it reserves
//! otherwise (or for the 128 MiB that it takes when the gibibyte does not fit), too little
//! was left for the rest, and a model that compiled under a smaller limit got no library
//! under a larger one. The compiler switches the reserve off before mimalloc starts
//! (`no_reserve_under_a_limit` in `src/main.rs`), unless the user has set
//! `MIMALLOC_ARENA_RESERVE`. The limits of the tests "in the bands" are ones of the
//! compiler of these tests (a debug build, LLVM as a shared library) on the machine of the
//! measurements. With another build the bands lie elsewhere, and a test that names a
//! limit of a band can be green there without the switch. The other tests of the switch
//! name no band: `more_address_space_never_loses_the_library` looks for the least limit
//! itself, and the tests that read the lines of mimalloc or the environment of the linker
//! run under a limit that has room for the gibibyte.
//!
//! The compiler is run as a process of its own, under the limit of a shell. It writes no
//! core file. No variable of mimalloc (`MIMALLOC_...`) of the environment of the tests
//! reaches it. Where the tests themselves run under a hard limit of the address space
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
    /// The limit is the soft one alone (`ulimit -S -v`): the hard one stays as the tests
    /// have it
    soft: bool,
    /// `MALLOC_ARENA_MAX` of the compiler's environment. `None`: it has none. It never
    /// has a `GLIBC_TUNABLES`. What the environment of the tests has of the two decides
    /// nothing.
    arena_max: Option<&'static str>,
    /// A variable of mimalloc of the compiler's environment, as `NAME=value`. `None`: it
    /// has none.
    mimalloc: Option<&'static str>,
    /// mimalloc writes what it does among the messages (`MIMALLOC_VERBOSE=1`)
    verbose: bool,
    /// The environment of the linker that the compiler starts is looked at
    linker: bool,
}

/// Twenty workers and no limit
const TWENTY: Run = Run {
    workers: 20,
    address_space: None,
    soft: false,
    arena_max: None,
    mimalloc: None,
    verbose: false,
    linker: false,
};

/// Two workers and no limit
const TWO: Run = Run { workers: 2, ..TWENTY };

/// The limit of the address space of a run, in kilobytes, by mebibytes
const fn mib(mib: u64) -> Option<u64> {
    Some(mib * 1024)
}

/// The line with which mimalloc says that it has reserved a gibibyte
const RESERVED_GIB: &str = "mimalloc: reserved 1048576 KiB memory";

/// What the shell of a run does where the environment of the linker is looked at: it puts
/// an `ld` in front of the linker (`$FRONT/ld`), which writes its environment into the
/// file `$SEEN` and runs the linker. The shell writes that file, not this process: a
/// file that a thread of the tests has open for writing while another starts a process
/// can be "busy" when it is run.
const FRONT_OF_THE_LINKER: &str = r#"set -e
mkdir -p "$FRONT"
printf '%s\n' '#!/bin/sh' 'env > "$SEEN"' 'PATH="$BEHIND"' 'exec ld "$@"' > "$FRONT/ld"
chmod +x "$FRONT/ld"
export BEHIND="$PATH" PATH="$FRONT:$PATH"
set +e
"#;

/// Twenty workers under 700 MiB, where the compiler lets the C library make one arena.
/// A small model and one of 10,000 statements compiled there in 16 of 16 runs, and also
/// under 500 MiB. That was measured when mimalloc still reserved address space under a
/// limit.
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
    /// The lines of mimalloc among the messages (`Run::verbose`)
    mimalloc: Vec<String>,
    /// What the linker found of `MIMALLOC_ARENA_RESERVE` in its environment, under any
    /// spelling of that name, as `NAME=value` (`Run::linker`). `None`: no linker was
    /// started.
    linker: Option<Vec<String>>,
}

impl Outcome {
    /// The lines with which mimalloc says that it has reserved address space
    fn reserved(&self) -> Vec<&str> {
        let reserved = |line: &&str| line.starts_with("mimalloc: reserved ");
        self.mimalloc.iter().map(String::as_str).filter(reserved).collect()
    }

    /// The compiler ended with status 0 and wrote a library
    fn is_library(&self) -> bool {
        self.code == Some(0) && self.library.is_some()
    }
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
    let soft = if run.soft { "-S " } else { "" };
    let limit = run
        .address_space
        .map_or(String::new(), |kb| format!("ulimit {soft}-v {kb} || exit {LIMIT_NOT_SET}; "));
    let front = if run.linker { FRONT_OF_THE_LINKER } else { "" };
    let (front_dir, seen) = (dir.join(format!("{name}.front")), dir.join(format!("{name}.seen")));
    let _ = std::fs::remove_file(&seen);
    let mut compiler = Command::new("sh");
    compiler.arg("-c").arg(format!("ulimit -c 0\n{front}{limit}exec \"$@\"")).arg("sh");
    compiler.env("FRONT", &front_dir).env("SEEN", &seen);
    compiler.arg(env!("CARGO_BIN_EXE_openvaf-r")).arg("-o").arg(&lib).arg(source);
    compiler.env("NO_COLOR", "1").env("RAYON_NUM_THREADS", run.workers.to_string());
    compiler.env_remove("GLIBC_TUNABLES");
    match run.arena_max {
        Some(arenas) => compiler.env("MALLOC_ARENA_MAX", arenas),
        None => compiler.env_remove("MALLOC_ARENA_MAX"),
    };
    // mimalloc finds its variables in small letters too
    let of_mimalloc = |name: &str| name.to_ascii_uppercase().starts_with("MIMALLOC_");
    for (name, _) in std::env::vars_os() {
        if of_mimalloc(&name.to_string_lossy()) {
            compiler.env_remove(name);
        }
    }
    if let Some((name, value)) = run.mimalloc.and_then(|variable| variable.split_once('=')) {
        compiler.env(name, value);
    }
    if run.verbose {
        compiler.env("MIMALLOC_VERBOSE", "1");
    }
    let status =
        compiler.stdout(Stdio::null()).stderr(File::create(&stderr).unwrap()).status().unwrap();

    let library = std::fs::read(&lib).ok();
    let mut messages = Vec::new();
    File::open(&stderr).unwrap().take(100_000).read_to_end(&mut messages).unwrap();
    let messages = String::from_utf8_lossy(&messages);
    let last = messages.lines().rev().find(|line| !line.trim().is_empty()).unwrap_or("");
    let end = format!("{status}: {}", last.trim());
    let mimalloc = messages.lines().filter(|line| line.starts_with("mimalloc: "));
    let mimalloc = mimalloc.map(str::to_owned).collect();
    let reserve = |line: &&str| line.to_ascii_uppercase().starts_with("MIMALLOC_ARENA_RESERVE=");
    let linker = std::fs::read_to_string(&seen).ok();
    let linker = linker.map(|seen| seen.lines().filter(reserve).map(str::to_owned).collect());
    let _ = std::fs::remove_file(&stderr);
    let _ = std::fs::remove_file(&seen);
    let _ = std::fs::remove_dir_all(&front_dir);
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
    Outcome { code: status.code(), end, library, mimalloc, linker }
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

/// A model of the integration tests
fn model(file: &str) -> PathBuf {
    stdx::project_root().join("integration_tests").join(file)
}

/// The limit of the address space under which the tests themselves run, as the shell
/// prints it. `None`: they have none, so that a run without a limit of its own has none.
fn limit_of_the_tests() -> Option<String> {
    limit_of_the_shell("ulimit -v")
}

/// The hard limit of the address space under which the tests themselves run. `None`:
/// they have none, so that a soft limit of a run is a soft limit alone.
fn hard_limit_of_the_tests() -> Option<String> {
    limit_of_the_shell("ulimit -H -v")
}

fn limit_of_the_shell(ulimit: &str) -> Option<String> {
    let shell = Command::new("sh").arg("-c").arg(ulimit).output().unwrap();
    let limit = String::from_utf8_lossy(&shell.stdout).trim().to_owned();
    (limit != "unlimited").then_some(limit)
}

/// `source` compiles under each of the limits of `mib` mebibytes, `times` times in a
/// row, and the library has the bytes of the compile without a limit. Every compile
/// writes the library under the same name: the name of its file is among its bytes.
/// Every limit is run before the test fails, so that a failure names each limit that
/// lost a library.
fn compiles_under_each_limit(name: &str, source: &Path, run: Run, mib: &[u64], times: usize) {
    let expected = compiles_every_time(name, source, run, 1);
    let mut lost = Vec::new();
    for &limit in mib {
        let run = Run { address_space: self::mib(limit), ..run };
        for _ in 0..times {
            let found = compile(name, source, run);
            if !found.is_library() {
                lost.push(format!("{limit} MiB: {}", found.end));
            } else if found.library.as_ref() != Some(&expected) {
                lost.push(format!("{limit} MiB: a library with other bytes"));
            }
        }
    }
    assert!(
        lost.is_empty(),
        "{name}: not the library of the compile without a limit under {mib:?} MiB: {lost:#?}"
    );
}

/// The compiles under limits that do not give the library of the compile without a
/// limit: `run` is the run without a limit. The least limit under which `source`
/// compiles is looked for among `least`, in steps of 25 MiB; every limit above it, up to
/// `span` MiB above it in steps of 25 MiB, is run `times` times. Empty: every one gave
/// that library.
fn lost_above_the_least_limit(
    name: &str,
    source: &Path,
    run: Run,
    least: std::ops::RangeInclusive<u64>,
    (span, times): (u64, usize),
) -> Vec<String> {
    let expected = compiles_every_time(name, source, run, 1);
    let under = |limit: u64| compile(name, source, Run { address_space: mib(limit), ..run });
    let (from, to) = (*least.start(), *least.end());
    let Some(least) = least.step_by(25).find(|&limit| under(limit).is_library()) else {
        return vec![format!("{name}: a library under no limit from {from} to {to} MiB")];
    };
    let mut lost = Vec::new();
    for limit in (least + 25..=least + span).step_by(25) {
        for _ in 0..times {
            let found = under(limit);
            if !found.is_library() {
                let end = found.end;
                lost.push(format!(
                    "{name}: a library under {least} MiB, none under {limit} MiB: {end}"
                ));
            } else if found.library.as_ref() != Some(&expected) {
                lost.push(format!("{name}: a library with other bytes under {limit} MiB"));
            }
        }
    }
    lost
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

/// Under a limit mimalloc reserves no address space: with `MIMALLOC_VERBOSE` it writes
/// no line `mimalloc: reserved`. Before, it wrote that it reserved 1048576 KiB, the
/// gibibyte beside which the rest of the compile found no room under some limits.
///
/// This is the test that sees a compiler whose switch comes too late, after mimalloc
/// has read its options. Such a compiler has the variable in its environment, as the
/// linker finds it, and mimalloc reserves all the same. Do not relax this test, and keep
/// its limit one that has room for the gibibyte.
#[test]
fn mimalloc_reserves_nothing_under_a_limit() {
    let run = Run { address_space: Some(2_048_000), verbose: true, ..TWO };
    let found = compile("reserve_limit", &diode(), run);
    assert!(found.is_library(), "no library: {}", found.end);
    assert!(!found.mimalloc.is_empty(), "mimalloc wrote no line: this test sees nothing");
    let reserved = found.reserved();
    assert!(reserved.is_empty(), "under a limit mimalloc reserved address space: {reserved:#?}");
}

/// Without a limit nothing is switched off: mimalloc reserves its gibibyte, as before.
/// Where the tests themselves run under a limit there is no run without one: the test
/// says so and asserts nothing.
#[test]
fn mimalloc_reserves_a_gibibyte_without_a_limit() {
    if let Some(limit) = limit_of_the_tests() {
        eprintln!("the tests run under a limit of the address space ({limit} kB): not tested");
        return;
    }
    let found = compile("reserve_none", &diode(), Run { verbose: true, linker: true, ..TWO });
    assert!(found.is_library(), "no library: {}", found.end);
    assert_eq!(found.reserved(), [RESERVED_GIB]);
    // and the compiler has not said that the reserve is off
    assert_eq!(found.linker, Some(Vec::new()));
}

/// A reserve that the user has set stands under a limit: with
/// `MIMALLOC_ARENA_RESERVE=1GiB` mimalloc reserves the gibibyte
#[test]
fn reserve_of_the_user_stands_under_a_limit() {
    let mimalloc = Some("MIMALLOC_ARENA_RESERVE=1GiB");
    let run = Run { address_space: Some(2_048_000), mimalloc, verbose: true, ..TWO };
    let found = compile("reserve_user", &diode(), run);
    assert!(found.is_library(), "no library: {}", found.end);
    assert_eq!(found.reserved(), [RESERVED_GIB]);
}

/// Under a limit the compiler says in its own environment that the reserve is off, and
/// the linker that it starts inherits it: it finds `MIMALLOC_ARENA_RESERVE=0`
#[test]
fn compiler_says_under_a_limit_that_the_reserve_is_off() {
    let run = Run { address_space: Some(2_048_000), linker: true, ..TWO };
    let found = compile("says", &diode(), run);
    assert!(found.is_library(), "no library: {}", found.end);
    assert_eq!(found.linker, Some(vec!["MIMALLOC_ARENA_RESERVE=0".to_owned()]));
}

/// mimalloc finds its variables in small letters too. A reserve that the user has set
/// under such a name stands, and the compiler sets no variable of its own beside it:
/// the linker finds that of the user alone.
#[test]
fn reserve_of_the_user_in_small_letters_stands() {
    let mimalloc = Some("mimalloc_arena_reserve=1GiB");
    let run = Run { address_space: Some(2_048_000), mimalloc, verbose: true, linker: true, ..TWO };
    let found = compile("reserve_small", &diode(), run);
    assert!(found.is_library(), "no library: {}", found.end);
    assert_eq!(found.reserved(), [RESERVED_GIB]);
    assert_eq!(found.linker, Some(vec!["mimalloc_arena_reserve=1GiB".to_owned()]));
}

/// A soft limit alone is a limit too (`ulimit -S -v`, the hard one open): mimalloc
/// reserves nothing under it. A switch that asked for the hard limit would find none
/// and leave the gibibyte. Where the tests themselves run under a hard limit, the limit
/// of this test is not a soft one alone: the test says so, and sees only that nothing
/// is reserved under both.
#[test]
fn mimalloc_reserves_nothing_under_a_soft_limit_alone() {
    if let Some(limit) = hard_limit_of_the_tests() {
        eprintln!(
            "the tests run under a hard limit of the address space ({limit} kB): the soft \
             limit of this test is not alone"
        );
    }
    let run =
        Run { address_space: Some(2_048_000), soft: true, verbose: true, linker: true, ..TWO };
    let found = compile("reserve_soft", &diode(), run);
    assert!(found.is_library(), "no library: {}", found.end);
    assert!(!found.mimalloc.is_empty(), "mimalloc wrote no line: this test sees nothing");
    let reserved = found.reserved();
    assert!(
        reserved.is_empty(),
        "under a soft limit mimalloc reserved address space: {reserved:#?}"
    );
    assert_eq!(found.linker, Some(vec!["MIMALLOC_ARENA_RESERVE=0".to_owned()]));
}

/// A variable whose name only begins with `MIMALLOC_ARENA_RESERVE` is no reserve that
/// the user has set: beside `MIMALLOC_ARENA_RESERVE_X=1GiB` the compiler switches the
/// reserve off under a limit, as it does without that variable
#[test]
fn variable_with_a_longer_name_is_no_reserve_of_the_user() {
    let mimalloc = Some("MIMALLOC_ARENA_RESERVE_X=1GiB");
    let run = Run { address_space: Some(2_048_000), mimalloc, verbose: true, linker: true, ..TWO };
    let found = compile("reserve_longer", &diode(), run);
    assert!(found.is_library(), "no library: {}", found.end);
    assert!(!found.mimalloc.is_empty(), "mimalloc wrote no line: this test sees nothing");
    let reserved = found.reserved();
    assert!(
        reserved.is_empty(),
        "beside a variable with a longer name mimalloc reserved address space: {reserved:#?}"
    );
    assert_eq!(found.linker, Some(vec!["MIMALLOC_ARENA_RESERVE=0".to_owned()]));
}

/// A small model with two workers under 300 and 1,200 MiB: limits in the bands,
/// under which the compiler of these tests gave no library in any of eight runs before,
/// though it gave one under smaller limits. The library has the bytes of the compile
/// without a limit.
#[test]
fn small_model_with_two_workers_compiles_in_the_bands() {
    compiles_under_each_limit("band_small", &diode(), TWO, &[300, 1200], 3);
}

/// A model of some size (HICUM/L2) with one worker under 300 and 1,200 MiB:
/// before, no library in any of eight runs
#[test]
fn model_with_one_worker_compiles_in_the_bands() {
    let (run, source) = (Run { workers: 1, ..TWENTY }, model("HICUML2/hicuml2.va"));
    compiles_under_each_limit("band_hicum", &source, run, &[300, 1200], 1);
}

/// More address space never loses the library: above the least limit under which the
/// small model compiles with two workers, in steps of 25 MiB, every limit up to 1,100
/// MiB above it gives the library of the compile without a limit. Before, the limits
/// in the bands gave none. This test names no band: without the switch it is red also
/// for a compiler whose bands lie elsewhere.
///
/// The same for a large model (HiSIM_HV) with two workers, whose least limit is near
/// 500 MiB: every limit up to 100 MiB above it, twice. There a second arena of the C
/// library finds no room: a compiler that let the C library make two arenas from 500
/// MiB on lost the library of this model in some runs under 500, 525 and 550 MiB, where
/// one arena gave it in every run.
#[test]
fn more_address_space_never_loses_the_library() {
    if stdx::skip_slow_tests() {
        return;
    }
    let mut lost = lost_above_the_least_limit("more", &diode(), TWO, 150..=600, (1100, 1));
    let large = model("HiSIMHV/hisimhv.va");
    lost.extend(lost_above_the_least_limit("more_large", &large, TWO, 450..=700, (100, 2)));
    assert!(lost.is_empty(), "{lost:#?}");
}

/// A large model (PSP 103) with two workers under 475 and 1,250 MiB: before, no
/// library in any of eight runs
#[test]
fn large_model_with_two_workers_compiles_in_the_bands() {
    if stdx::skip_slow_tests() {
        return;
    }
    let source = model("PSP103/psp103.va");
    compiles_under_each_limit("band_psp", &source, TWO, &[475, 1250], 1);
}
