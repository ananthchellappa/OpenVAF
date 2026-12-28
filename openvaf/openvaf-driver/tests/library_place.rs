//! The name of the library has a library, or what it had before the compile.
//!
//! The compiler writes the code of a library into object files beside it (`m.o1` to
//! `m.o4` and `m.o` for the one module of `m.osdi`, four more for each further module,
//! counted in base 36), has the linker of the system make the library of them, and
//! removes them. Five things went wrong there:
//!
//! - The linker wrote to the name of the library. Where the system stopped it (under
//!   a limit of the size of a file, for one), what it had written stayed: a file that
//!   is no library under the name of the library, in the place of the library of an
//!   earlier compile. A compiler that is built for release hands out a file of its
//!   cache (`--batch`) without a compile: that file, from then on. Now the linker of an
//!   ELF library on Unix writes under another name in the folder of the library, and
//!   the file gets the name of the library when the link is made. After a link that
//!   failed that file is removed, and what had the name of the library before the
//!   compile still has it, unchanged; a file that got the name after the compiler had
//!   read the source, or was changed then, is removed. A name that cannot be given (a
//!   folder has it) is one error.
//! - An output with the name of an object file (`-o m.o`, `-o m.o1`) had the compiler
//!   write its object file over what was there and the linker refuse to write the file
//!   that it reads. Now that is one error, before a file is written.
//! - A linker that ends with status 0 and has made no library (`--version` among the
//!   words of `OPENVAF_LDFLAGS`, a program of the user in its place) was a library
//!   made: status 0 and no library. Now it is an error where the linker writes under
//!   the other name: what lies there is removed before the linker starts, so a file
//!   under that name afterwards is one that the linker has made.
//! - Every linker that could not be started was "not found", also one that was found.
//!   Now those words are for a linker that was not found, where the linker writes
//!   under the other name.
//! - An output that is the source file (`-o m.va`) put the library in the place of the
//!   source. Now that is one error, before a file is written.
//!
//! Where the linker is told the name of the library itself (WebAssembly here; macOS,
//! Windows) the link is as it was before all this, with the first, the third and the
//! fourth of these left as they were: the compiler changes nothing under the name of
//! the library and removes nothing there, before the linker and after it, and does not
//! ask what the linker has left. What a linker that failed or was stopped has written
//! stays under the name of the library; a linker that ends with status 0 has linked,
//! whatever has the name; and every linker that cannot be started is "not found". The
//! tests of that say what the compiler did before, and guard that it does nothing else.
//!
//! The compiler is run as a process of its own, each run in a folder of its own, which
//! is removed when the test ends: what is in it after the run beside the source is what
//! the run left.
//!
//! The tests of an output that is refused, of a dry run and of the folder of a run are
//! for every system. All others are for Linux. There the library is an ELF library, the
//! linker is `ld` in a folder of `PATH`, so that a script of that name in a folder of
//! the test stands in its place, and the shell limits the size of a file. The linker of
//! WebAssembly is the program that `OPENVAF_WASM_LD` names: a script here, and no
//! WebAssembly linker is run. Nothing of this was run elsewhere. For the libraries of
//! macOS, of Windows and of WebAssembly the linker writes to the name of the library:
//! by their manuals, the linker of macOS takes the path of its output for the name that
//! the library has of itself, and that of Windows names further files after its
//! output.

use std::path::{Path, PathBuf};
use std::process::Command;

/// The text of a file that has a name before the compile: no linker has made it
const EARLIER: &str = "the library of an earlier compile";

/// The last message of a compile that failed
const FAILED: &str = "error: failed to compile m.va\n";

/// A source with the `count` modules `r0`, `r1`, …
fn modules(count: usize) -> String {
    let modules: String = (0..count)
        .map(|k| {
            format!(
                "module r{k}(a, b);\ninout a, b;\nelectrical a, b;\nparameter real g = {k}.5;\n\
                 analog I(a, b) <+ g * V(a, b);\nendmodule\n"
            )
        })
        .collect();
    format!("`include \"disciplines.vams\"\n{modules}")
}

/// The folder of a run. It is the only folder in a folder of the name of the run, where
/// a test puts what is not of the run. That folder is removed with all that is in it
/// when the test ends, also when the test fails.
struct Folder(PathBuf);

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(self.0.parent().unwrap());
    }
}

impl std::ops::Deref for Folder {
    type Target = Path;

    fn deref(&self) -> &Path {
        &self.0
    }
}

/// The new folder of the run `name`, with the source of `count` modules as `m.va`
fn folder(name: &str, count: usize) -> Folder {
    let outer = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("library_place").join(name);
    let _ = std::fs::remove_dir_all(&outer);
    let dir = outer.join("run");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("m.va"), modules(count)).unwrap();
    Folder(dir)
}

/// What a run of the compiler gave
struct Outcome {
    /// `None`: the system stopped the compiler
    code: Option<i32>,
    /// Its messages, without colours
    messages: String,
    /// What it wrote to the standard output
    output: String,
}

/// Gives `command`, which starts the compiler, the folder `dir`, the options `args` and
/// the source, two worker threads and no colours
fn prepare(mut command: Command, dir: &Path, args: &[&str]) -> Command {
    command.current_dir(dir).args(args).arg("m.va");
    command.env("NO_COLOR", "1").env("RAYON_NUM_THREADS", "2");
    command
}

/// The command of the compiler for the source in `dir` with the options `args`
fn compiler(dir: &Path, args: &[&str]) -> Command {
    prepare(Command::new(env!("CARGO_BIN_EXE_openvaf-r")), dir, args)
}

fn run(mut compiler: Command) -> Outcome {
    let output = compiler.output().unwrap();
    Outcome {
        code: output.status.code(),
        messages: String::from_utf8_lossy(&output.stderr).into_owned(),
        output: String::from_utf8_lossy(&output.stdout).into_owned(),
    }
}

/// The names of what is in `dir` beside the source, in their order
fn left(dir: &Path) -> Vec<String> {
    let mut left: Vec<String> = std::fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|file| file != "m.va")
        .collect();
    left.sort();
    left
}

/// Runs `run` with each of `cases`, also with those behind one that fails, and fails
/// with all that failed: no case is hidden behind the first one that fails
fn each_case<T: Copy + std::fmt::Debug>(cases: &[T], run: impl Fn(T)) {
    use std::panic::{catch_unwind, AssertUnwindSafe};
    let fails = |case: T| catch_unwind(AssertUnwindSafe(|| run(case))).is_err();
    let failed: Vec<T> = cases.iter().copied().filter(|&case| fails(case)).collect();
    assert!(failed.is_empty(), "{} of {} cases failed: {failed:?}", failed.len(), cases.len());
}

/// An output with the name of an object file of the compile is one error, and no file
/// is written: not the object files, and not over a file that has the name. One module
/// has the object files `m.o` and `m.o1` to `m.o4`, three modules have `m.o` and `m.o1`
/// to `m.oc`. The compiler wrote its object file to the name, and the linker ended
/// with "input file 'm.o' is the same as output file".
#[test]
fn output_named_like_an_object_file() {
    let outputs = [("m.o", 1), ("m.o1", 1), ("m.o4", 1), ("./m.o2", 1), ("m.o", 3), ("m.oc", 3)];
    for (case, (output, count)) in outputs.into_iter().enumerate() {
        for earlier in [false, true] {
            let name = format!("object_{case}_{earlier}");
            let dir = folder(&name, count);
            if earlier {
                std::fs::write(dir.join(output), EARLIER).unwrap();
            }
            let found = run(compiler(&dir, &["-o", output]));
            assert_eq!(found.code, Some(1), "{name}: {}", found.messages);
            let refused = format!(
                "error: the library cannot be named {output}: the compiler writes an object \
                 file of that name beside it\n{FAILED}"
            );
            assert_eq!(found.messages, refused, "{name}");
            assert_eq!(found.output, "", "{name}");
            if earlier {
                let file = Path::new(output).file_name().unwrap().to_str().unwrap();
                assert_eq!(left(&dir), [file], "{name}");
                assert_eq!(std::fs::read_to_string(dir.join(output)).unwrap(), EARLIER, "{name}");
            } else {
                assert_eq!(left(&dir), [""; 0], "{name}");
            }
        }
    }
}

/// The object files are counted in base 36: the last two of nine modules, the 35th and
/// the 36th, are `m.oz` and `m.o10`
#[test]
fn output_named_like_an_object_file_of_the_ninth_module() {
    for output in ["m.oz", "m.o10"] {
        let dir = folder(&format!("ninth_{output}"), 9);
        let found = run(compiler(&dir, &["-o", output]));
        assert_eq!(found.code, Some(1), "{output}: {}", found.messages);
        let refused = format!(
            "error: the library cannot be named {output}: the compiler writes an object file \
             of that name beside it\n{FAILED}"
        );
        assert_eq!(found.messages, refused, "{output}");
        assert_eq!(left(&dir), [""; 0], "{output}");
    }
}

/// The guard: a compile that writes no file (`--dry-run`) writes no object file whose
/// name the output could have, and ends as it did
#[test]
fn output_named_like_an_object_file_in_a_dry_run() {
    let dir = folder("dry_run", 1);
    let found = run(compiler(&dir, &["--dry-run", "-o", "m.o"]));
    assert_eq!(found.code, Some(0), "{}", found.messages);
    assert!(!found.messages.contains("error"), "{}", found.messages);
    assert_eq!(left(&dir), [""; 0]);
}

/// An output that is the source file is one error, and no file is written: the source
/// has its text. The output is the name of the source, or another spelling of it. The
/// library was written in the place of the source.
#[test]
fn output_that_is_the_source_file_is_refused() {
    let outputs = [(0, "m.va"), (1, "./m.va"), (2, "../run/m.va"), (3, "")];
    each_case(&outputs, |(case, output)| {
        let name = format!("source_{case}");
        let dir = folder(&name, 1);
        // the last one: the whole path of the source
        let whole = dir.join("m.va");
        let output = if output.is_empty() { whole.to_str().unwrap() } else { output };
        let found = run(compiler(&dir, &["-o", output]));
        assert_eq!(found.code, Some(1), "{name}: {}", found.messages);
        let refused = format!("error: the output {output} is the source file\n{FAILED}");
        assert_eq!(found.messages, refused, "{name}");
        assert_eq!(found.output, "", "{name}");
        assert_eq!(left(&dir), [""; 0], "{name}");
        assert_eq!(std::fs::read_to_string(dir.join("m.va")).unwrap(), modules(1), "{name}");
    });
}

/// The folder of a run is removed when its test ends, with what the test has put beside
/// it. The folders of the tests stayed: more than a hundred megabytes after one run of
/// them all.
#[test]
fn folder_of_a_run_is_removed_when_the_test_ends() {
    let outer = {
        let dir = folder("removed", 1);
        let outer = dir.parent().unwrap().to_path_buf();
        // as a stand-in linker and an earlier library are
        std::fs::create_dir(outer.join("bin")).unwrap();
        std::fs::write(outer.join("bin").join("ld"), "").unwrap();
        std::fs::write(dir.join("m.osdi"), EARLIER).unwrap();
        assert!(outer.join("run").join("m.va").exists());
        outer
    };
    assert!(!outer.exists(), "{outer:?} is still there");
}

#[cfg(target_os = "linux")]
mod linux {
    use std::os::unix::fs::PermissionsExt;
    use std::path::Path;
    use std::process::Command;
    use std::time::{Duration, SystemTime};

    use super::{
        compiler, each_case, folder, left, modules, prepare, run, Outcome, EARLIER, FAILED,
    };

    /// The message of the compiler behind the words of a linker that ended with an
    /// error or was stopped
    const LINK_FAILED: &str = "error: linking failed (see linker output for details)\n";

    /// The message of the compiler for a linker that ended with status 0 and made no
    /// library
    const NO_LIBRARY: &str = "error: the linker ended without an error and made no library\n";

    /// The status with which the shell of a run ends where it cannot set the limit of
    /// the run. The compiler has no such status.
    const LIMIT_NOT_SET: i32 = 125;

    const DEFAULT: &[&str] = &[];
    /// With the variables that are kept from one evaluation to the next
    const HIDDEN_STATE: &[&str] = &["-s"];
    const NOT_OPTIMISED: &[&str] = &["-O", "0"];
    /// A library of WebAssembly: its linker is told the name of the library
    const WEBASSEMBLY: &[&str] = &["--target", "wasm32-unknown-emscripten"];

    /// A linker that says that it has started, in a file beside itself, and ends with
    /// status 0 without a library
    const SAYS_STARTED: &str = "echo started > \"$0.started\"; exit 0";

    /// The first words of a linker that looks for the file behind `-o`: `$out`
    const FINDS_OUTPUT: &str = "while [ $# -gt 0 ]; do [ \"$1\" = -o ] && out=$2; shift; done";

    /// A time of last change long before the tests, as `touch -t` takes it: in
    /// September of 2001
    const LONG_AGO: &str = "200109090146.40";

    /// One hour after [`LONG_AGO`]
    const LATER: &str = "200109090246.40";

    /// One second after the start of 1970. A time like any other: nothing in the
    /// compiler knows it.
    const FIRST_SECOND: &str = "197001010000.01";

    /// The time of the last change of `file`
    fn changed(file: &Path) -> SystemTime {
        std::fs::metadata(file).unwrap().modified().unwrap()
    }

    /// Sets the time of the last change of `file` to `time`, which is counted as in
    /// Greenwich
    fn set_changed(file: &Path, time: &str) {
        let touch = Command::new("touch").env("TZ", "UTC").arg("-t").arg(time).arg(file).status();
        assert!(touch.unwrap().success(), "touch -t {time} {file:?}");
    }

    /// Puts the library of an earlier compile into `dir`, last changed at `time`.
    /// Returns that time as the file system gives it back.
    fn earlier_library(dir: &Path, time: &str) -> SystemTime {
        std::fs::write(dir.join("m.osdi"), EARLIER).unwrap();
        set_changed(&dir.join("m.osdi"), time);
        changed(&dir.join("m.osdi"))
    }

    /// The library of an earlier compile is all that the run `name` has left in `dir`,
    /// with its bytes and with `changed` as the time of its last change
    fn assert_as_it_was(dir: &Path, changed: SystemTime, name: &str, messages: &str) {
        assert_eq!(left(dir), ["m.osdi"], "{name}: {messages}");
        let text = std::fs::read_to_string(dir.join("m.osdi")).unwrap();
        assert_eq!(text, EARLIER, "{name}: the bytes of the earlier library");
        let now = self::changed(&dir.join("m.osdi"));
        assert_eq!(now, changed, "{name}: the time of the last change of the earlier library");
    }

    /// How the library of a run gets its name
    #[derive(Clone, Copy, Debug, PartialEq)]
    enum Place {
        /// `-o m.osdi`
        Named,
        /// The library goes to a cache, which is the folder of the run, under a name
        /// that the compiler makes and writes to the standard output
        Cache,
    }

    impl Place {
        fn args(self) -> &'static [&'static str] {
            match self {
                Place::Named => &["-o", "m.osdi"],
                Place::Cache => &["--batch", "--cache-dir", "."],
            }
        }
    }

    fn is_elf(file: &[u8]) -> bool {
        file.starts_with(b"\x7fELF")
    }

    /// The command of the compiler under a limit of the size of a file of `blocks`
    /// blocks of 512 bytes, the unit of `ulimit -f` of a shell that is run as `sh`. A
    /// process that writes beyond the limit is stopped by the system. No core file is
    /// written.
    fn limited(dir: &Path, args: &[&str], blocks: u64) -> Command {
        let mut shell = Command::new("sh");
        let limits =
            format!("ulimit -c 0; ulimit -f {blocks} || exit {LIMIT_NOT_SET}; exec \"$@\"");
        shell.arg("-c").arg(limits).arg("sh").arg(env!("CARGO_BIN_EXE_openvaf-r"));
        prepare(shell, dir, args)
    }

    /// Puts the shell script `script` in the place of the linker of `compiler`, whose
    /// run is in `dir`: as `ld` in a folder beside `dir` that is the first of `PATH`
    fn with_linker(compiler: &mut Command, dir: &Path, script: &str) {
        let bin = dir.parent().unwrap().join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        let linker = bin.join("ld");
        std::fs::write(&linker, format!("#!/bin/sh\n{script}\n")).unwrap();
        std::fs::set_permissions(&linker, std::fs::Permissions::from_mode(0o755)).unwrap();
        let mut folders = vec![bin];
        folders.extend(std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()));
        compiler.env("PATH", std::env::join_paths(folders).unwrap());
    }

    /// Puts the shell script `script` in the place of the linker of WebAssembly of
    /// `compiler`, whose run is in `dir`: as `wasm-ld` in a folder beside `dir`, which
    /// `OPENVAF_WASM_LD` names
    fn with_wasm_linker(compiler: &mut Command, dir: &Path, script: &str) {
        let bin = dir.parent().unwrap().join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        let linker = bin.join("wasm-ld");
        std::fs::write(&linker, format!("#!/bin/sh\n{script}\n")).unwrap();
        std::fs::set_permissions(&linker, std::fs::Permissions::from_mode(0o755)).unwrap();
        compiler.env("OPENVAF_WASM_LD", &linker);
    }

    /// Whether the linker [`SAYS_STARTED`] of the run in `dir` was started
    fn wasm_linker_started(dir: &Path) -> bool {
        dir.parent().unwrap().join("bin").join("wasm-ld.started").exists()
    }

    /// Adds `flags` to the words that the linker gets, behind those that the
    /// environment of the tests may have
    fn with_flags(compiler: &mut Command, flags: &str) {
        let before = std::env::var("OPENVAF_LDFLAGS").unwrap_or_default();
        compiler.env("OPENVAF_LDFLAGS", format!("{before} {flags}"));
    }

    /// Compiles the source in `dir` with `args` to `place` with `workers` worker
    /// threads: the link is made. Returns the name of the library in `dir` and the
    /// library, which is the only file that the run has left.
    fn made(dir: &Path, args: &[&str], place: Place, workers: u32) -> (String, Vec<u8>) {
        let mut compiler = compiler(dir, &[args, place.args()].concat());
        compiler.env("RAYON_NUM_THREADS", workers.to_string());
        let found = run(compiler);
        assert_eq!(found.code, Some(0), "{dir:?}: {}", found.messages);
        let name = match place {
            Place::Named => {
                assert_eq!(found.output, "", "{dir:?}");
                "m.osdi".to_owned()
            }
            Place::Cache => {
                let file = Path::new(found.output.trim_end()).file_name();
                file.unwrap_or_else(|| panic!("{dir:?}: {:?}", found.output))
                    .to_string_lossy()
                    .into_owned()
            }
        };
        assert_eq!(left(dir), [name.clone()], "{dir:?}: {}", found.messages);
        let library = std::fs::read(dir.join(&name)).unwrap();
        assert!(is_elf(&library), "{dir:?}: {name} is no ELF file");
        (name, library)
    }

    /// The link of `count` modules is stopped by the system, for the size of the file
    /// that the linker writes: the compiler ends with the status and the message of a
    /// link that failed, and nothing is left. With `earlier`, a file has the name of
    /// the library before the compile: it is there afterwards, unchanged. The next
    /// compile in that folder, without the limit, makes the library of a compile
    /// before the stopped one.
    ///
    /// The limit is the largest below the size of the library. The object files, each
    /// smaller than the library, are written under it, and a linker cannot write the
    /// library. Where the limit stops the compiler itself, it has no status.
    fn stopped(name: &str, count: usize, args: &[&str], place: Place, workers: u32, earlier: bool) {
        // a cache hands out a file that is there (a compiler that is built for release)
        assert!(!earlier || place == Place::Named);
        let dir = folder(name, count);
        let (file, library) = made(&dir, args, place, workers);
        std::fs::remove_file(dir.join(&file)).unwrap();
        if earlier {
            std::fs::write(dir.join(&file), EARLIER).unwrap();
        }

        let blocks = (library.len() as u64 - 1) / 512;
        let mut compiler = limited(&dir, &[args, place.args()].concat(), blocks);
        compiler.env("RAYON_NUM_THREADS", workers.to_string());
        let Outcome { code, messages, output } = run(compiler);
        assert_ne!(code, Some(LIMIT_NOT_SET), "{name}: no limit of {blocks} blocks");
        assert_eq!(code, Some(1), "{name}: under {blocks} blocks: {messages}");
        assert!(messages.ends_with(&format!("{LINK_FAILED}{FAILED}")), "{name}: {messages}");
        assert!(!messages.contains("panicked"), "{name}: {messages}");
        assert_eq!(output, "", "{name}");
        if earlier {
            assert_eq!(left(&dir), [file.clone()], "{name}: {messages}");
            let kept = std::fs::read(dir.join(&file)).unwrap() == EARLIER.as_bytes();
            assert!(kept, "{name}: the file that had the name of the library has other bytes");
        } else {
            assert_eq!(left(&dir), [""; 0], "{name}: {messages}");
        }

        let (again, next) = made(&dir, args, place, workers);
        assert_eq!(again, file, "{name}");
        assert!(next == library, "{name}: the library is not that of the first compile");
    }

    /// After a link of twenty modules that the system stopped, no file has the name of
    /// the library. What the linker had written stayed there: a file of the size of
    /// the limit, which is no library.
    #[test]
    fn stopped_link_leaves_no_file() {
        stopped("stopped", 20, DEFAULT, Place::Named, 2, false);
    }

    /// A library of an earlier compile is there after a link that the system stopped,
    /// with its bytes. The linker wrote over it.
    #[test]
    fn earlier_library_survives() {
        stopped("earlier", 20, DEFAULT, Place::Named, 2, true);
    }

    /// The same for a library of the cache: after the stopped link the cache has no
    /// file of the name of the library, so that the next compile, without the limit,
    /// makes the library. A compiler that is built for release hands out a file of
    /// that name without a compile.
    #[test]
    fn next_compile_makes_the_library() {
        stopped("next", 20, DEFAULT, Place::Cache, 2, false);
    }

    /// The compiler does not give the linker the name of the library, but another one
    /// in the folder of the library, which is not that of an object file and differs
    /// from one run of the compiler to the next: two compilers that make the same
    /// library at the same time each have a file of their own. The name is
    /// `<library>.tmp<process>-<number>-<call>`, and the number is one that the
    /// compiler draws when it runs, 16 digits in base 16: two compilers that share a
    /// folder and not the numbers of their processes (in two containers, on two
    /// machines) do not share the name either. The name had the numbers of the process
    /// and of the call only. The linker here prints its words and ends with an error.
    #[test]
    fn linker_writes_under_another_name_beside_the_library() {
        for (place, folder_of_library) in [(Place::Named, ""), (Place::Cache, ".")] {
            let name = format!("another_{place:?}");
            let dir = folder(&name, 1);
            let mut told = Vec::new();
            for _ in 0..2 {
                let mut compiler = compiler(&dir, place.args());
                with_linker(&mut compiler, &dir, "echo \"WORDS: $*\" >&2; exit 1");
                let Outcome { code, messages, .. } = run(compiler);
                assert_eq!(code, Some(1), "{name}: {messages}");
                assert_eq!(left(&dir), [""; 0], "{name}: {messages}");
                let words = messages.lines().find_map(|line| line.strip_prefix("WORDS: "));
                let words: Vec<&str> =
                    words.unwrap_or_else(|| panic!("{messages}")).split(' ').collect();
                let output = words.iter().position(|word| *word == "-o").unwrap();
                let (inputs, output) = (&words[..output], words[output + 1]);
                assert!(inputs.iter().any(|word| word.ends_with(".o")), "{name}: {messages}");
                assert!(!inputs.contains(&output), "{name}: {messages}");
                assert!(!output.ends_with(".osdi"), "{name}: {messages}");
                let parent = Path::new(output).parent();
                assert_eq!(parent, Some(Path::new(folder_of_library)), "{name}: {messages}");
                told.push(output.to_owned());
            }
            assert_ne!(told[0], told[1], "{name}");
            // the number that a run has drawn
            let drawn = |told: &str| -> String {
                let (library, numbers) =
                    told.rsplit_once(".tmp").unwrap_or_else(|| panic!("{name}: {told}"));
                assert!(library.ends_with(".osdi"), "{name}: {told}");
                let numbers: Vec<&str> = numbers.split('-').collect();
                assert_eq!(numbers.len(), 3, "{name}: {told}");
                let decimal = |number: &str| {
                    !number.is_empty() && number.bytes().all(|digit| digit.is_ascii_digit())
                };
                assert!(decimal(numbers[0]) && decimal(numbers[2]), "{name}: {told}");
                let drawn = numbers[1];
                assert_eq!(drawn.len(), 16, "{name}: {told}");
                assert!(drawn.bytes().all(|digit| digit.is_ascii_hexdigit()), "{name}: {told}");
                drawn.to_owned()
            };
            assert_ne!(drawn(&told[0]), drawn(&told[1]), "{name}");
        }
    }

    /// A linker that a signal ends after it has written to its output leaves no file,
    /// and a library of an earlier compile is there with its bytes. The linker here is
    /// a script that writes a line to the file behind `-o` and stops itself.
    #[test]
    fn linker_that_a_signal_ends_leaves_no_file() {
        let script = "while [ $# -gt 0 ]; do [ \"$1\" = -o ] && out=$2; shift; done; \
                      echo \"no library\" > \"$out\"; kill -9 $$";
        for (case, args) in [("d", DEFAULT), ("s", HIDDEN_STATE)] {
            for earlier in [false, true] {
                let name = format!("signal_{case}_{earlier}");
                let dir = folder(&name, 2);
                if earlier {
                    std::fs::write(dir.join("m.osdi"), EARLIER).unwrap();
                }
                let mut compiler = compiler(&dir, &[args, Place::Named.args()].concat());
                with_linker(&mut compiler, &dir, script);
                let Outcome { code, messages, .. } = run(compiler);
                assert_eq!(code, Some(1), "{name}: {messages}");
                assert!(
                    messages.ends_with(&format!("{LINK_FAILED}{FAILED}")),
                    "{name}: {messages}"
                );
                if earlier {
                    assert_eq!(left(&dir), ["m.osdi"], "{name}: {messages}");
                    assert_eq!(std::fs::read_to_string(dir.join("m.osdi")).unwrap(), EARLIER);
                } else {
                    assert_eq!(left(&dir), [""; 0], "{name}: {messages}");
                }
            }
        }
    }

    /// A linker that ends with an error leaves a library of an earlier compile as it
    /// is. The linker of GNU removes the file that it was told to write: that was the
    /// library.
    #[test]
    fn earlier_library_survives_a_linker_that_ends_with_an_error() {
        let dir = folder("earlier_error", 1);
        std::fs::write(dir.join("m.osdi"), EARLIER).unwrap();
        let mut compiler = compiler(&dir, Place::Named.args());
        with_flags(&mut compiler, "missing_object.o");
        let Outcome { code, messages, .. } = run(compiler);
        assert_eq!(code, Some(1), "{messages}");
        assert!(messages.ends_with(&format!("{LINK_FAILED}{FAILED}")), "{messages}");
        assert_eq!(left(&dir), ["m.osdi"], "{messages}");
        assert_eq!(std::fs::read_to_string(dir.join("m.osdi")).unwrap(), EARLIER);
    }

    /// Another compile of the same library has put its library there while this one
    /// ran, and the link of this one fails. Both wrote the same object files, so that
    /// library may be linked of a file that this compile had not written to its end:
    /// it is removed, with an earlier library that it replaced. The linker of GNU did
    /// that when it ended with an error, by removing the output that it was told to
    /// write. The linker here stands for the other compile: it puts a file under the
    /// name of the library and ends with an error.
    #[test]
    fn library_that_another_compile_made_meanwhile_is_removed_when_the_link_fails() {
        let script = "rm -f m.osdi; echo \"of another compile\" > m.osdi; exit 1";
        for earlier in [false, true] {
            let name = format!("meanwhile_{earlier}");
            let dir = folder(&name, 1);
            if earlier {
                std::fs::write(dir.join("m.osdi"), EARLIER).unwrap();
            }
            let mut compiler = compiler(&dir, Place::Named.args());
            with_linker(&mut compiler, &dir, script);
            let Outcome { code, messages, .. } = run(compiler);
            assert_eq!(code, Some(1), "{name}: {messages}");
            assert!(messages.ends_with(&format!("{LINK_FAILED}{FAILED}")), "{name}: {messages}");
            assert_eq!(left(&dir), [""; 0], "{name}: {messages}");
        }
    }

    /// The guard: the same where the other compile has put its library there before
    /// the link of this one began. What has the name of the library is looked at
    /// before the compile writes its first file, and not when its link begins: a
    /// library that got the name in between is one that the link, which fails, removes.
    ///
    /// The compiler writes two dumps to a pipe here, both before the link, megabytes
    /// where a pipe holds 64 kilobytes: it has begun to compile when their first byte
    /// is read, and it waits for the reader before it comes to the link. In between
    /// the test puts a file under the name of the library.
    #[test]
    fn library_that_another_compile_made_before_the_link_is_removed_when_the_link_fails() {
        use std::io::Read;
        use std::process::Stdio;
        for earlier in [false, true] {
            let name = format!("before_link_{earlier}");
            let dir = folder(&name, 2);
            if earlier {
                std::fs::write(dir.join("m.osdi"), EARLIER).unwrap();
            }
            let dumps: &[&str] = &["--dump-unopt-mir", "--dump-unopt-ir"];
            let mut compiler = compiler(&dir, &[dumps, Place::Named.args()].concat());
            with_flags(&mut compiler, "missing_object.o");
            let mut compiler =
                compiler.stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
            let mut dump = compiler.stdout.take().unwrap();
            let mut first = [0];
            dump.read_exact(&mut first).unwrap();
            // as another compile does: its library takes the place of an earlier one
            let _ = std::fs::remove_file(dir.join("m.osdi"));
            std::fs::write(dir.join("m.osdi"), "of another compile").unwrap();
            let mut rest = Vec::new();
            dump.read_to_end(&mut rest).unwrap();
            // the few lines of the link that fails
            let mut messages = String::new();
            compiler.stderr.take().unwrap().read_to_string(&mut messages).unwrap();
            let code = compiler.wait().unwrap().code();
            assert!(rest.len() > 2 << 20, "{name}: dumps of {} bytes only", rest.len());
            assert_eq!(code, Some(1), "{name}: {messages}");
            assert!(messages.ends_with(&format!("{LINK_FAILED}{FAILED}")), "{name}: {messages}");
            assert_eq!(left(&dir), [""; 0], "{name}: {messages}");
        }
    }

    /// The library of an earlier compile whose time of last change is another one
    /// when the link of this compile fails than it was when the compile began is a
    /// file that was changed meanwhile, whatever the two times are: it is removed.
    /// The linker here stands for what changes the library: it gives the earlier
    /// library the time of a file beside itself and ends with an error. For a while a
    /// time of one second after the start of 1970 marked a library, and a library
    /// whose time was changed to that or from that stayed.
    #[test]
    fn library_whose_time_is_changed_meanwhile_is_removed_when_the_link_fails() {
        // the time of the earlier library before the compile, and the time that the
        // linker gives it
        let times = [
            ("to_first_second", LONG_AGO, FIRST_SECOND),
            ("from_first_second", FIRST_SECOND, LONG_AGO),
            ("later", LONG_AGO, LATER),
        ];
        each_case(&times, |(case, before, during)| {
            let name = format!("time_meanwhile_{case}");
            let dir = folder(&name, 1);
            earlier_library(&dir, before);
            let mut compiler = compiler(&dir, Place::Named.args());
            with_linker(&mut compiler, &dir, "touch -r \"$0.time\" m.osdi; exit 1");
            let time = dir.parent().unwrap().join("bin").join("ld.time");
            std::fs::write(&time, "").unwrap();
            set_changed(&time, during);
            let Outcome { code, messages, .. } = run(compiler);
            assert_eq!(code, Some(1), "{name}: {messages}");
            assert!(messages.ends_with(&format!("{LINK_FAILED}{FAILED}")), "{name}: {messages}");
            assert_eq!(left(&dir), [""; 0], "{name}: {messages}");
        });
    }

    /// A folder has the name of the library, which goes beside the source (`-o`
    /// refuses a folder): the library cannot get its name. That is one error of the
    /// compiler, and nothing is left beside the folder. It was an error of the linker,
    /// which could not write there.
    #[test]
    fn rename_fails() {
        for (case, args) in [("d", DEFAULT), ("s", HIDDEN_STATE)] {
            let name = format!("rename_{case}");
            let dir = folder(&name, 2);
            std::fs::create_dir(dir.join("m.osdi")).unwrap();
            let Outcome { code, messages, .. } = run(compiler(&dir, args));
            assert_eq!(code, Some(1), "{name}: {messages}");
            let not_written = format!(
                "error: the library m.osdi cannot be written: Is a directory (os error 21)\n{FAILED}"
            );
            assert_eq!(messages, not_written, "{name}");
            assert_eq!(left(&dir), ["m.osdi"], "{name}");
            // still a folder, with nothing in it
            std::fs::remove_dir(dir.join("m.osdi")).unwrap();
        }
    }

    /// The linker ends with status 0 and has made no library: `--version` is among its
    /// words, so it prints its version and does nothing else. That is an error, the
    /// words of the linker are in front of it, nothing is left, and a library of an
    /// earlier compile is as it was. It was status 0 and "Finished building".
    #[test]
    fn linker_that_makes_no_library_is_an_error() {
        for (place, earlier) in [(Place::Named, false), (Place::Named, true), (Place::Cache, false)]
        {
            let name = format!("version_{place:?}_{earlier}");
            let dir = folder(&name, 1);
            if earlier {
                std::fs::write(dir.join("m.osdi"), EARLIER).unwrap();
            }
            let mut compiler = compiler(&dir, place.args());
            with_flags(&mut compiler, "--version");
            let Outcome { code, messages, output } = run(compiler);
            assert_eq!(code, Some(1), "{name}: {messages}");
            assert!(messages.ends_with(&format!("{NO_LIBRARY}{FAILED}")), "{name}: {messages}");
            let words = messages.strip_suffix(&format!("{NO_LIBRARY}{FAILED}")).unwrap();
            assert!(!words.trim().is_empty(), "{name}: {messages}");
            let errors = messages.lines().filter(|line| line.starts_with("error")).count();
            assert_eq!(errors, 2, "{name}: {messages}");
            assert_eq!(output, "", "{name}");
            if earlier {
                assert_eq!(left(&dir), ["m.osdi"], "{name}: {messages}");
                assert_eq!(std::fs::read_to_string(dir.join("m.osdi")).unwrap(), EARLIER);
            } else {
                assert_eq!(left(&dir), [""; 0], "{name}: {messages}");
            }
        }
    }

    /// The same with a program in the place of the linker that says a line and ends
    /// with status 0: the line, the error, and the last message
    #[test]
    fn program_in_the_place_of_the_linker_that_makes_no_library_is_an_error() {
        for (case, args) in [("d", DEFAULT), ("s", HIDDEN_STATE), ("o0", NOT_OPTIMISED)] {
            let name = format!("nothing_{case}");
            let dir = folder(&name, 2);
            let mut compiler = compiler(&dir, &[args, Place::Named.args()].concat());
            with_linker(&mut compiler, &dir, "echo \"nothing to do\"; exit 0");
            let Outcome { code, messages, .. } = run(compiler);
            assert_eq!(code, Some(1), "{name}: {messages}");
            assert_eq!(messages, format!("nothing to do\n\n{NO_LIBRARY}{FAILED}"), "{name}");
            assert_eq!(left(&dir), [""; 0], "{name}");
        }
    }

    /// A linker that is found and cannot be run (the only `ld` of `PATH` is a file
    /// that may not be executed) is not "not found": the message says that it cannot
    /// be started, and why
    #[test]
    fn linker_that_cannot_be_started_is_not_called_not_found() {
        let dir = folder("not_started", 1);
        let bin = dir.parent().unwrap().join("bin");
        std::fs::create_dir(&bin).unwrap();
        std::fs::write(bin.join("ld"), "no program").unwrap();
        std::fs::set_permissions(bin.join("ld"), std::fs::Permissions::from_mode(0o644)).unwrap();
        let mut compiler = compiler(&dir, Place::Named.args());
        compiler.env("PATH", &bin);
        let Outcome { code, messages, .. } = run(compiler);
        assert_eq!(code, Some(1), "{messages}");
        let not_started = format!(
            "error: the linker cannot be started: Permission denied (os error 13)\n{FAILED}"
        );
        assert_eq!(messages, not_started);
        assert_eq!(left(&dir), [""; 0]);
    }

    /// The guard: a linker that is in no folder of `PATH` is "not found"
    #[test]
    fn linker_that_is_not_found_is_called_not_found() {
        let dir = folder("not_found", 1);
        let empty = dir.parent().unwrap().join("empty");
        std::fs::create_dir(&empty).unwrap();
        let mut compiler = compiler(&dir, Place::Named.args());
        compiler.env("PATH", &empty);
        let Outcome { code, messages, .. } = run(compiler);
        assert_eq!(code, Some(1), "{messages}");
        let not_found =
            format!("error: linker not found: No such file or directory (os error 2)\n{FAILED}");
        assert_eq!(messages, not_found);
        assert_eq!(left(&dir), [""; 0]);
    }

    /// The guard: an output whose name is like that of an object file and is none
    /// compiles. One module has no `m.o0`, `m.o5` and `m.obj`, two have no `m.oc`,
    /// three have no `m.od`, and `m.o.osdi` has the object files `m.o.o1` and on.
    #[test]
    fn output_named_almost_like_an_object_file_compiles() {
        let outputs =
            [("m.o0", 1), ("m.o5", 1), ("m.obj", 1), ("m.o.osdi", 1), ("m.oc", 2), ("m.od", 3)];
        for (output, count) in outputs {
            let name = format!("almost_{output}_{count}");
            let dir = folder(&name, count);
            let found = run(compiler(&dir, &["-o", output]));
            assert_eq!(found.code, Some(0), "{name}: {}", found.messages);
            assert_eq!(left(&dir), [output], "{name}: {}", found.messages);
            assert!(is_elf(&std::fs::read(dir.join(output)).unwrap()), "{name}");
        }
    }

    /// The guard: eight modules have no 36th object file `m.o10`, and nine have no 37th
    /// `m.o11`
    #[test]
    fn output_named_almost_like_an_object_file_of_the_ninth_module_compiles() {
        for (output, count) in [("m.o10", 8), ("m.o11", 9)] {
            let name = format!("almost_{output}_{count}");
            let dir = folder(&name, count);
            let found = run(compiler(&dir, &["-o", output]));
            assert_eq!(found.code, Some(0), "{name}: {}", found.messages);
            assert_eq!(left(&dir), [output], "{name}: {}", found.messages);
            assert!(is_elf(&std::fs::read(dir.join(output)).unwrap()), "{name}");
        }
    }

    /// The guard: a library whose name has 255 bytes, the most that the name of a file
    /// may have, is linked: the other name is not longer. And an output that differs
    /// from an object file in the case of its letters is none, where the file system
    /// tells the two apart.
    #[test]
    fn library_with_the_longest_name_and_one_in_capitals_compile() {
        let longest = format!("{}.osdi", "m".repeat(250));
        for (case, output) in [("longest", longest.as_str()), ("capitals", "M.O")] {
            let dir = folder(&format!("guard_{case}"), 1);
            let found = run(compiler(&dir, &["-o", output]));
            assert_eq!(found.code, Some(0), "{case}: {}", found.messages);
            assert_eq!(left(&dir), [output], "{case}: {}", found.messages);
            assert!(is_elf(&std::fs::read(dir.join(output)).unwrap()), "{case}");
        }
    }

    /// The file that the linker writes is in the folder of the library also where that
    /// is not the folder of the run: after a linker that a signal ends, nothing is in
    /// either
    #[test]
    fn linker_that_a_signal_ends_leaves_no_file_in_the_folder_of_the_library() {
        let script = "while [ $# -gt 0 ]; do [ \"$1\" = -o ] && out=$2; shift; done; \
                      echo \"no library\" > \"$out\"; kill -9 $$";
        let dir = folder("signal_folder", 1);
        std::fs::create_dir(dir.join("lib")).unwrap();
        let mut compiler = compiler(&dir, &["-o", "lib/m.osdi"]);
        with_linker(&mut compiler, &dir, script);
        let Outcome { code, messages, .. } = run(compiler);
        assert_eq!(code, Some(1), "{messages}");
        assert!(messages.ends_with(&format!("{LINK_FAILED}{FAILED}")), "{messages}");
        assert_eq!(left(&dir), ["lib"], "{messages}");
        assert_eq!(left(&dir.join("lib")), [""; 0], "{messages}");
    }

    /// The guard: a link that is made puts the library in the place of a file that had
    /// its name, and leaves nothing else. The library is that of a compile in a folder
    /// without such a file.
    #[test]
    fn link_that_is_made_replaces_an_earlier_library() {
        for (case, args) in [("d", DEFAULT), ("s", HIDDEN_STATE), ("o0", NOT_OPTIMISED)] {
            let dir = folder(&format!("replaced_{case}"), 2);
            let (_, library) = made(&dir, args, Place::Named, 2);
            std::fs::write(dir.join("m.osdi"), EARLIER).unwrap();
            let (_, replaced) = made(&dir, args, Place::Named, 2);
            assert!(replaced == library, "{case}: the library is not that of the first compile");
        }
    }

    /// A linker that is told the name of the library itself (that of WebAssembly: a
    /// script in its place here) ends with status 0 and has made no library. As
    /// before, that is a library made for the compiler, which does not ask what has
    /// the name of the library: status 0, and what the linker has said is not shown.
    /// Where the library of an earlier compile had the name, it is there afterwards
    /// as it was, bytes and time, also one that was last changed in the first second
    /// of 1970. For a while this was an error, and the compiler set the time of the
    /// earlier library while the linker ran and put it back.
    #[test]
    fn linker_that_is_told_the_name_of_the_library_and_ends_without_an_error_has_linked() {
        let earlier =
            [("none", None), ("earlier", Some(LONG_AGO)), ("first_second", Some(FIRST_SECOND))];
        each_case(&earlier, |(case, earlier)| {
            let name = format!("wasm_nothing_{case}");
            let dir = folder(&name, 1);
            let changed = earlier.map(|time| earlier_library(&dir, time));
            let mut compiler = compiler(&dir, &[WEBASSEMBLY, Place::Named.args()].concat());
            with_wasm_linker(&mut compiler, &dir, "echo \"nothing to do\"; exit 0");
            let Outcome { code, messages, output } = run(compiler);
            assert_eq!(code, Some(0), "{name}: {messages}");
            assert!(messages.starts_with("Finished building m.va in "), "{name}: {messages}");
            assert_eq!(messages.lines().count(), 1, "{name}: {messages}");
            assert_eq!(output, "", "{name}");
            match changed {
                Some(changed) => assert_as_it_was(&dir, changed, &name, &messages),
                None => assert_eq!(left(&dir), [""; 0], "{name}"),
            }
        });
    }

    /// The same where the name of the library is a symbolic link to the library of an
    /// earlier compile: the link is as it was, and so is the file behind it, bytes and
    /// time
    #[test]
    fn linker_that_makes_no_library_leaves_a_link_to_an_earlier_library_as_it_was() {
        let dir = folder("wasm_nothing_link", 1);
        let changed = earlier_library(&dir, LONG_AGO);
        std::fs::rename(dir.join("m.osdi"), dir.join("real.osdi")).unwrap();
        std::os::unix::fs::symlink("real.osdi", dir.join("m.osdi")).unwrap();
        let mut compiler = compiler(&dir, &[WEBASSEMBLY, Place::Named.args()].concat());
        with_wasm_linker(&mut compiler, &dir, "echo \"nothing to do\"; exit 0");
        let Outcome { code, messages, .. } = run(compiler);
        assert_eq!(code, Some(0), "{messages}");
        assert!(messages.starts_with("Finished building m.va in "), "{messages}");
        assert_eq!(left(&dir), ["m.osdi", "real.osdi"], "{messages}");
        let link = std::fs::read_link(dir.join("m.osdi")).unwrap();
        assert_eq!(link, Path::new("real.osdi"));
        assert_eq!(std::fs::read_to_string(dir.join("real.osdi")).unwrap(), EARLIER);
        assert_eq!(self::changed(&dir.join("real.osdi")), changed);
    }

    /// A compiler that is itself stopped while its linker runs, where the linker is
    /// told the name of the library, leaves the library of an earlier compile as it
    /// was, bytes and time, beside its object files: it had done nothing to it. The
    /// linker here stops the compiler that started it. For a while the earlier
    /// library then had the first second of 1970 as the time of its last change.
    #[test]
    fn compiler_that_is_stopped_during_the_link_leaves_the_earlier_library_as_it_was() {
        let dir = folder("wasm_stopped_compiler", 1);
        let changed = earlier_library(&dir, LONG_AGO);
        let mut compiler = compiler(&dir, &[WEBASSEMBLY, Place::Named.args()].concat());
        with_wasm_linker(&mut compiler, &dir, "kill -9 $PPID; exit 0");
        let Outcome { code, messages, .. } = run(compiler);
        // the system stopped the compiler
        assert_eq!(code, None, "{messages}");
        assert_eq!(left(&dir), ["m.o", "m.o1", "m.o2", "m.o3", "m.o4", "m.osdi"], "{messages}");
        assert_eq!(std::fs::read_to_string(dir.join("m.osdi")).unwrap(), EARLIER);
        assert_eq!(self::changed(&dir.join("m.osdi")), changed);
    }

    /// Where the linker is told the name of the library and cannot be started (no
    /// file has its name; it is a file that may not be executed), the library of an
    /// earlier compile is as it was, bytes and time, and the error is "linker not
    /// found" in both, as before: the words of a linker that is found and cannot be
    /// started are for the link under the other name.
    #[test]
    fn earlier_library_is_as_it_was_where_the_linker_is_not_started() {
        each_case(&["not_found", "not_executable"], |case| {
            let dir = folder(&format!("wasm_{case}"), 1);
            let changed = earlier_library(&dir, LONG_AGO);
            let linker = dir.parent().unwrap().join("wasm-ld");
            let said = if case == "not_found" {
                "error: linker not found: No such file or directory (os error 2)\n"
            } else {
                std::fs::write(&linker, "no program").unwrap();
                std::fs::set_permissions(&linker, std::fs::Permissions::from_mode(0o644)).unwrap();
                "error: linker not found: Permission denied (os error 13)\n"
            };
            let mut compiler = compiler(&dir, &[WEBASSEMBLY, Place::Named.args()].concat());
            compiler.env("OPENVAF_WASM_LD", &linker);
            let Outcome { code, messages, .. } = run(compiler);
            assert_eq!(code, Some(1), "{case}: {messages}");
            assert_eq!(messages, format!("{said}{FAILED}"), "{case}");
            assert_as_it_was(&dir, changed, case, &messages);
        });
    }

    /// The guard: a linker that is told the name of the library and ends with an
    /// error, or is ended by a signal, and has written nothing: the library of an
    /// earlier compile is as it was, bytes and time, also one that was last changed
    /// in the first second of 1970
    #[test]
    fn failed_link_leaves_the_earlier_library_as_it_was_where_the_linker_is_told_its_name() {
        let fails = "echo \"cannot link\" >&2; exit 1";
        let linkers = [
            ("error", fails, LONG_AGO),
            ("signal", "kill -9 $$", LONG_AGO),
            ("error_first_second", fails, FIRST_SECOND),
        ];
        each_case(&linkers, |(case, script, earlier)| {
            let dir = folder(&format!("wasm_{case}"), 1);
            let changed = earlier_library(&dir, earlier);
            let mut compiler = compiler(&dir, &[WEBASSEMBLY, Place::Named.args()].concat());
            with_wasm_linker(&mut compiler, &dir, script);
            let Outcome { code, messages, .. } = run(compiler);
            assert_eq!(code, Some(1), "{case}: {messages}");
            assert!(messages.ends_with(&format!("{LINK_FAILED}{FAILED}")), "{case}: {messages}");
            assert_as_it_was(&dir, changed, case, &messages);
        });
    }

    /// A linker that is told the name of the library, gives the library of an earlier
    /// compile another time of last change and ends with an error: the library is
    /// there with its bytes and with the time that the linker gave it. Where nothing
    /// had the name, the file without bytes that the linker made is there. The
    /// compiler removes nothing under the name of the library, as before. For a while
    /// it removed a file there that a failed linker had changed, and so the library
    /// of an earlier compile whose time another compile had set.
    #[test]
    fn failed_linker_that_has_touched_the_earlier_library_leaves_it() {
        each_case(&[("earlier", true), ("none", false)], |(case, earlier)| {
            let dir = folder(&format!("wasm_touched_{case}"), 1);
            if earlier {
                earlier_library(&dir, LONG_AGO);
            }
            let touches = format!("{FINDS_OUTPUT}; touch -r \"$0.time\" \"$out\"; exit 1");
            let mut compiler = compiler(&dir, &[WEBASSEMBLY, Place::Named.args()].concat());
            with_wasm_linker(&mut compiler, &dir, &touches);
            let time = dir.parent().unwrap().join("bin").join("wasm-ld.time");
            std::fs::write(&time, "").unwrap();
            set_changed(&time, LATER);
            let Outcome { code, messages, .. } = run(compiler);
            assert_eq!(code, Some(1), "{case}: {messages}");
            assert!(messages.ends_with(&format!("{LINK_FAILED}{FAILED}")), "{case}: {messages}");
            assert_eq!(left(&dir), ["m.osdi"], "{case}: {messages}");
            let text = std::fs::read_to_string(dir.join("m.osdi")).unwrap();
            assert_eq!(text, if earlier { EARLIER } else { "" }, "{case}");
            assert_eq!(changed(&dir.join("m.osdi")), changed(&time), "{case}");
        });
    }

    /// A linker that is told the name of the library, writes a line under that name
    /// and then is ended by a signal or ends with an error: the line stays under the
    /// name of the library, as before, where nothing had the name, where the linker
    /// wrote into the library of an earlier compile, and where it put a new file in
    /// the place of one, also of one that may not be written. The compiler removes
    /// nothing under the name of the library. (Where the linker writes under the other
    /// name no such file stays: `linker_that_a_signal_ends_leaves_no_file`.) For a
    /// while the compiler removed what such a linker had written.
    #[test]
    fn stopped_linker_that_is_told_the_name_of_the_library_leaves_what_it_wrote() {
        let (ended, fails) = ("kill -9 $$", "exit 1");
        let linkers = [
            ("signal", "", ended, None),
            ("signal_earlier", "", ended, Some(0o644)),
            ("signal_new_file", "rm -f \"$out\";", ended, Some(0o644)),
            ("signal_new_file_444", "rm -f \"$out\";", ended, Some(0o444)),
            ("error", "", fails, None),
            ("error_earlier", "", fails, Some(0o644)),
            ("error_new_file", "rm -f \"$out\";", fails, Some(0o644)),
            ("error_new_file_444", "rm -f \"$out\";", fails, Some(0o444)),
        ];
        each_case(&linkers, |(case, removes, ends, earlier)| {
            let dir = folder(&format!("wasm_stopped_{case}"), 1);
            if let Some(mode) = earlier {
                earlier_library(&dir, LONG_AGO);
                let mode = std::fs::Permissions::from_mode(mode);
                std::fs::set_permissions(dir.join("m.osdi"), mode).unwrap();
            }
            let writes = format!("{removes} echo \"no library\" > \"$out\"; {ends}");
            let script = format!("{FINDS_OUTPUT}; {writes}");
            let mut compiler = compiler(&dir, &[WEBASSEMBLY, Place::Named.args()].concat());
            with_wasm_linker(&mut compiler, &dir, &script);
            let Outcome { code, messages, .. } = run(compiler);
            assert_eq!(code, Some(1), "{case}: {messages}");
            assert!(messages.ends_with(&format!("{LINK_FAILED}{FAILED}")), "{case}: {messages}");
            assert_eq!(left(&dir), ["m.osdi"], "{case}: {messages}");
            let text = std::fs::read_to_string(dir.join("m.osdi")).unwrap();
            assert_eq!(text, "no library\n", "{case}");
        });
    }

    /// The guard: a linker that is told the name of the library and makes it has
    /// linked. The library is what the linker wrote, and the time of its last change
    /// is a new one: where nothing had the name, where the linker wrote into the
    /// library of an earlier compile or put a new file in its place, and where the
    /// earlier library was last changed in the first second of 1970.
    #[test]
    fn link_that_is_made_where_the_linker_is_told_the_name_of_the_library() {
        let in_place = "echo \"a library\" > \"$out\"; exit 0";
        let new_file = "echo \"a library\" > \"$out.new\"; mv \"$out.new\" \"$out\"; exit 0";
        let linkers = [
            ("none", in_place, None),
            ("in_place", in_place, Some(LONG_AGO)),
            ("new_file", new_file, Some(LONG_AGO)),
            ("first_second", in_place, Some(FIRST_SECOND)),
            ("first_second_new_file", new_file, Some(FIRST_SECOND)),
        ];
        each_case(&linkers, |(case, script, earlier)| {
            let dir = folder(&format!("wasm_made_{case}"), 1);
            if let Some(earlier) = earlier {
                earlier_library(&dir, earlier);
            }
            let began = SystemTime::now();
            let mut compiler = compiler(&dir, &[WEBASSEMBLY, Place::Named.args()].concat());
            with_wasm_linker(&mut compiler, &dir, &format!("{FINDS_OUTPUT}; {script}"));
            let Outcome { code, messages, .. } = run(compiler);
            assert_eq!(code, Some(0), "{case}: {messages}");
            assert!(messages.contains("Finished building m.va"), "{case}: {messages}");
            assert_eq!(left(&dir), ["m.osdi"], "{case}: {messages}");
            let library = std::fs::read_to_string(dir.join("m.osdi")).unwrap();
            assert_eq!(library, "a library\n", "{case}");
            // the clock of a file system may be a little behind that of the system
            let new = changed(&dir.join("m.osdi"));
            assert!(new > began - Duration::from_secs(60), "{case}: last changed at {new:?}");
        });
    }

    /// The library of an earlier compile may not be written (mode 444), where the
    /// linker is told the name of the library: it is as it was, bytes, time and mode,
    /// after a linker that is not found, after one that ends with an error, and after
    /// one that ends without an error and makes nothing, which is a library made as
    /// before: status 0. For a while that last one was an error for a process that
    /// may write every file.
    #[test]
    fn earlier_library_that_may_not_be_written_is_as_it_was() {
        let linkers = [
            ("not_found", None),
            ("error", Some("echo \"cannot link\" >&2; exit 1")),
            ("nothing", Some("echo \"nothing to do\"; exit 0")),
        ];
        each_case(&linkers, |(case, script)| {
            let dir = folder(&format!("wasm_444_{case}"), 1);
            let changed = earlier_library(&dir, LONG_AGO);
            let library = dir.join("m.osdi");
            std::fs::set_permissions(&library, std::fs::Permissions::from_mode(0o444)).unwrap();
            let mut compiler = compiler(&dir, &[WEBASSEMBLY, Place::Named.args()].concat());
            match script {
                Some(script) => with_wasm_linker(&mut compiler, &dir, script),
                None => {
                    compiler.env("OPENVAF_WASM_LD", dir.parent().unwrap().join("wasm-ld"));
                }
            }
            let Outcome { code, messages, .. } = run(compiler);
            match case {
                "not_found" => {
                    assert_eq!(code, Some(1), "{case}: {messages}");
                    let not_found = messages.starts_with("error: linker not found: ");
                    assert!(not_found, "{case}: {messages}");
                }
                "error" => {
                    assert_eq!(code, Some(1), "{case}: {messages}");
                    let failed = format!("cannot link\n\n{LINK_FAILED}{FAILED}");
                    assert_eq!(messages, failed, "{case}");
                }
                _ => {
                    assert_eq!(code, Some(0), "{case}: {messages}");
                    let finished = messages.starts_with("Finished building m.va in ");
                    assert!(finished, "{case}: {messages}");
                }
            }
            assert_as_it_was(&dir, changed, case, &messages);
            let mode = std::fs::metadata(&library).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o444, "{case}");
        });
    }

    /// The guard: a folder has the name of the library where the linker is told that
    /// name (the library goes beside the source, since `-o` refuses a folder). The
    /// compiler does nothing there, as before: the linker is started. Where it cannot
    /// write its output and ends with an error, the link has failed; where it ends
    /// without an error, the link is made for the compiler, status 0. The folder is as
    /// it was in both.
    #[test]
    fn folder_under_the_name_of_the_library_is_left_to_the_linker() {
        let fails = "echo started > \"$0.started\"; echo \"cannot open m.osdi\" >&2; exit 1";
        let linkers = [("fails", fails), ("ends", SAYS_STARTED)];
        each_case(&linkers, |(case, script)| {
            let dir = folder(&format!("wasm_folder_{case}"), 1);
            std::fs::create_dir(dir.join("m.osdi")).unwrap();
            let mut compiler = compiler(&dir, WEBASSEMBLY);
            with_wasm_linker(&mut compiler, &dir, script);
            let Outcome { code, messages, .. } = run(compiler);
            if case == "fails" {
                assert_eq!(code, Some(1), "{case}: {messages}");
                let failed = format!("cannot open m.osdi\n\n{LINK_FAILED}{FAILED}");
                assert_eq!(messages, failed, "{case}");
            } else {
                assert_eq!(code, Some(0), "{case}: {messages}");
                let finished = messages.starts_with("Finished building m.va in ");
                assert!(finished, "{case}: {messages}");
            }
            assert!(wasm_linker_started(&dir), "{case}: the linker was not started");
            assert_eq!(left(&dir), ["m.osdi"], "{case}");
            // still a folder, with nothing in it
            std::fs::remove_dir(dir.join("m.osdi")).unwrap();
        });
    }

    /// The guard: a compile that ends before the link (an object file of the module
    /// cannot be written: a folder has its name) leaves the library of an earlier
    /// compile as it is, for an ELF library and where the linker is told the name of
    /// the library.
    #[test]
    fn earlier_library_survives_a_compile_that_ends_before_the_link() {
        for (case, target) in [("elf", DEFAULT), ("wasm", WEBASSEMBLY)] {
            let dir = folder(&format!("no_link_{case}"), 1);
            std::fs::write(dir.join("m.osdi"), EARLIER).unwrap();
            std::fs::create_dir(dir.join("m.o4")).unwrap();
            let mut compiler = compiler(&dir, &[target, Place::Named.args()].concat());
            with_wasm_linker(&mut compiler, &dir, SAYS_STARTED);
            let Outcome { code, messages, .. } = run(compiler);
            assert_eq!(code, Some(1), "{case}: {messages}");
            let not_written = "error: the object file m.o4 cannot be written";
            assert!(messages.contains(not_written), "{case}: {messages}");
            assert!(!wasm_linker_started(&dir), "{case}: the linker was started");
            assert_eq!(left(&dir), ["m.o4", "m.osdi"], "{case}: {messages}");
            assert_eq!(std::fs::read_to_string(dir.join("m.osdi")).unwrap(), EARLIER, "{case}");
            // still a folder, with nothing in it
            std::fs::remove_dir(dir.join("m.o4")).unwrap();
        }
    }

    /// An output that is the source file by a link, a symbolic one and a second name
    /// of the file, is refused as the name of the source is: one error, the link is
    /// as it was, and the source has its text. The library took the place of the link.
    #[test]
    fn output_that_is_a_link_to_the_source_file_is_refused() {
        each_case(&[("symbolic", true), ("second_name", false)], |(case, symbolic)| {
            let dir = folder(&format!("source_link_{case}"), 1);
            let link = dir.join("link.osdi");
            if symbolic {
                std::os::unix::fs::symlink("m.va", &link).unwrap();
            } else {
                std::fs::hard_link(dir.join("m.va"), &link).unwrap();
            }
            let found = run(compiler(&dir, &["-o", "link.osdi"]));
            assert_eq!(found.code, Some(1), "{case}: {}", found.messages);
            let refused = format!("error: the output link.osdi is the source file\n{FAILED}");
            assert_eq!(found.messages, refused, "{case}");
            assert_eq!(left(&dir), ["link.osdi"], "{case}");
            let is_symbolic = std::fs::symlink_metadata(&link).unwrap().file_type().is_symlink();
            assert_eq!(is_symbolic, symbolic, "{case}");
            for file in ["m.va", "link.osdi"] {
                let text = std::fs::read_to_string(dir.join(file)).unwrap();
                assert_eq!(text, modules(1), "{case}: {file}");
            }
        });
    }

    /// The guard: an output that is another file with the text of the source is not
    /// the source. The library takes its place, and the source has its text.
    #[test]
    fn output_that_is_a_copy_of_the_source_file_compiles() {
        let dir = folder("source_copy", 1);
        std::fs::copy(dir.join("m.va"), dir.join("copy.va")).unwrap();
        let found = run(compiler(&dir, &["-o", "copy.va"]));
        assert_eq!(found.code, Some(0), "{}", found.messages);
        assert_eq!(left(&dir), ["copy.va"], "{}", found.messages);
        assert!(is_elf(&std::fs::read(dir.join("copy.va")).unwrap()));
        assert_eq!(std::fs::read_to_string(dir.join("m.va")).unwrap(), modules(1));
    }

    /// One, two and twenty modules (5, 9 and 81 object files), with `-s`, without, and
    /// without optimisation, with one, two and twenty threads that write them, to a
    /// name and to the cache, with a library of an earlier compile and without
    #[test]
    fn stopped_links_of_one_two_and_twenty_modules_leave_no_file() {
        if stdx::skip_slow_tests() {
            return;
        }
        let options = [("d", DEFAULT), ("s", HIDDEN_STATE), ("o0", NOT_OPTIMISED)];
        for count in [1, 2, 20] {
            for (option, args) in options {
                for workers in [1, 2, 20] {
                    let name = format!("m{count}_{option}_w{workers}");
                    stopped(&name, count, args, Place::Named, workers, false);
                    stopped(&format!("{name}_earlier"), count, args, Place::Named, workers, true);
                    stopped(&format!("{name}_cache"), count, args, Place::Cache, workers, false);
                }
            }
        }
    }

    /// 801 object files
    #[test]
    fn stopped_link_of_two_hundred_modules_leaves_no_file() {
        if stdx::skip_slow_tests() {
            return;
        }
        stopped("m200", 200, DEFAULT, Place::Named, 2, false);
        stopped("m200_earlier", 200, DEFAULT, Place::Named, 2, true);
    }
}
