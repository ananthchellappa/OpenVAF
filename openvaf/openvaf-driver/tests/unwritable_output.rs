//! A dump or a list that cannot be written does not end the compile.
//!
//! The dumps (`--dump-mir`, `--dump-unopt-mir`, `--dump-ir`, `--dump-unopt-ir`,
//! `--dump-hs`), the expanded source (`--print-expansion`), the lists (`--lints`,
//! `--supported-targets`) and the name of a library in the cache go to the standard
//! output. A reader that leaves early (`| head -1`) has read what it wanted: the
//! compiler writes no more there, goes on, and ends with status 0 and the library. Any
//! other failure, a device that is full, is said in one line on stderr when the compile
//! has ended, with status 1; the library is written all the same. The write that failed
//! was a panic: status 101, no library, and the object files of the IR dumps were left.
//!
//! The pipes are made and closed here, not by a shell, and the compiler is run as a
//! process of its own. Messages that cannot be written are in `unwritable_messages.rs`.

use std::fs::File;
use std::io::{PipeReader, PipeWriter, Read};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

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

/// The folder of the test `test`, empty
fn dir(test: &str) -> Dir {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("unwritable_output").join(test);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    Dir(dir)
}

/// Where a stream of the compiler goes
#[derive(Clone, Copy, PartialEq, Debug)]
enum To {
    /// Into a file, as in a normal run
    File,
    /// Into a pipe whose reader is closed before the compiler starts
    Closed,
    /// Into a pipe whose reader reads this many bytes and then closes it
    Reader(usize),
    /// To a device that is full: every write fails
    #[cfg(target_os = "linux")]
    Full,
    /// The messages only: where the standard output goes (`2>&1`), which is a pipe
    Stdout,
}

/// Whether the stream goes to a device that is full
fn is_full(to: To) -> bool {
    #[cfg(target_os = "linux")]
    return to == To::Full;
    #[cfg(not(target_os = "linux"))]
    return false;
}

/// The end of a stream that the compiler gets
enum End {
    File(File),
    Pipe(PipeWriter),
}

impl From<End> for Stdio {
    fn from(end: End) -> Stdio {
        match end {
            End::File(file) => file.into(),
            End::Pipe(pipe) => pipe.into(),
        }
    }
}

/// The end of a stream that goes `to`, with `file` as its file. The reader of a pipe that
/// is read, with the number of its bytes, is put into `reader`: one stream of a run has one.
fn end(to: To, file: &Path, reader: &mut Option<(PipeReader, usize)>) -> End {
    match to {
        To::File => End::File(File::create(file).unwrap()),
        // the reader is dropped here
        To::Closed => End::Pipe(std::io::pipe().unwrap().1),
        To::Reader(bytes) => {
            let (pipe, end) = std::io::pipe().unwrap();
            assert!(reader.replace((pipe, bytes)).is_none(), "two readers");
            End::Pipe(end)
        }
        #[cfg(target_os = "linux")]
        To::Full => End::File(File::options().write(true).open("/dev/full").unwrap()),
        To::Stdout => unreachable!("only the messages go where the standard output goes"),
    }
}

/// What the compiler did
struct Outcome {
    /// `None`: the system stopped the compiler
    code: Option<i32>,
    /// How it ended, in words
    status: String,
    /// What arrived of the standard output: the file, or what the reader read
    output: Vec<u8>,
    /// The messages, where they went to a file
    messages: Vec<u8>,
    /// The library `m.osdi`, where one was written
    library: Option<Vec<u8>>,
    /// The files and folders that the run has left in the folder, without the library
    left: Vec<String>,
}

/// The names of the files and folders in `dir`
fn names(dir: &Path) -> Vec<String> {
    let names = std::fs::read_dir(dir).unwrap();
    let mut names: Vec<_> =
        names.map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned()).collect();
    names.sort();
    names
}

/// Runs the compiler in `dir` with `args`, `workers` threads that generate code and no
/// colours. The library `m.osdi` is removed.
fn run(dir: &Path, args: &[&str], workers: u32, stdout: To, stderr: To) -> Outcome {
    let before = names(dir);
    let (output, messages) = (dir.join("stdout"), dir.join("stderr"));
    let mut reader = None;
    let out = end(stdout, &output, &mut reader);
    let err = match (stderr, &out) {
        (To::Stdout, End::Pipe(pipe)) => End::Pipe(pipe.try_clone().unwrap()),
        _ => end(stderr, &messages, &mut reader),
    };
    let mut compiler = Command::new(env!("CARGO_BIN_EXE_openvaf-r"));
    compiler.args(args).current_dir(dir).env("NO_COLOR", "1");
    compiler.env("RAYON_NUM_THREADS", workers.to_string());
    let mut child = compiler.stdin(Stdio::null()).stdout(out).stderr(err).spawn().unwrap();
    // its ends of the pipes are closed: the reader does not wait for them
    drop(compiler);
    let mut read = Vec::new();
    if let Some((pipe, bytes)) = reader {
        // the pipe is closed when the bytes are read, or when the compiler has ended
        pipe.take(bytes as u64).read_to_end(&mut read).unwrap();
    }
    let status = child.wait().unwrap();

    let arrived = |to: To, file: &Path| match to {
        To::File => std::fs::read(file).unwrap(),
        To::Reader(_) => read.clone(),
        _ => Vec::new(),
    };
    let lib = dir.join("m.osdi");
    let library = std::fs::read(&lib).ok();
    let _ = std::fs::remove_file(lib);
    let mut left = names(dir);
    left.retain(|name| !before.contains(name) && name != "stdout" && name != "stderr");
    Outcome {
        code: status.code(),
        status: status.to_string(),
        output: arrived(stdout, &output),
        messages: arrived(stderr, &messages),
        library,
        left,
    }
}

/// The lines of `messages`, the line `Finished building m.va in 0.10s` without its time
fn without_time(messages: &[u8]) -> Vec<String> {
    let line = |line: &str| match line.rfind(" in ") {
        Some(time) if line.starts_with("Finished ") => line[..time].to_owned(),
        _ => line.to_owned(),
    };
    String::from_utf8_lossy(messages).lines().map(line).collect()
}

/// Whether `read` is the start of `whole`. An IR dump has a section for each function,
/// which starts with a line `LLVM IR for …` or `Optimized LLVM IR for …`. The sections
/// stand in one order in every run (the tests of `dump_order.rs` ask for it); this check
/// does not: the sections of `whole` may be in another order in `read`.
fn is_start(whole: &[u8], mut read: &[u8]) -> bool {
    let header = |at: usize| {
        (at == 0 || whole[at - 1] == b'\n')
            && (whole[at..].starts_with(b"LLVM IR for ")
                || whole[at..].starts_with(b"Optimized LLVM IR for "))
    };
    let mut sections = Vec::new();
    let mut start = 0;
    for at in (1..whole.len()).filter(|&at| header(at)) {
        sections.push(&whole[start..at]);
        start = at;
    }
    sections.push(&whole[start..]);
    while !read.is_empty() {
        let found = sections.iter().position(|section| {
            let both = section.len().min(read.len());
            both != 0 && section[..both] == read[..both]
        });
        let Some(found) = found else { return false };
        read = &read[sections.remove(found).len().min(read.len())..];
    }
    true
}

/// What the compiler says when the standard output is a device that is full, with the
/// words of Linux for it
const NOT_WRITTEN: &str =
    "error: cannot write to the standard output: No space left on device (os error 28)";

/// A way to lose the standard output: its name, where the standard output goes and where
/// the messages go
type Way = (&'static str, To, To);

const CLOSED: Way = ("stdout closed", To::Closed, To::File);
/// `2>&1 | true`
const BOTH_CLOSED: Way = ("both streams closed", To::Closed, To::Stdout);
#[cfg(target_os = "linux")]
const FULL: Way = ("stdout full", To::Full, To::File);
#[cfg(target_os = "linux")]
const BOTH_FULL: Way = ("both streams full", To::Full, To::Full);

/// The reader of the standard output leaves after `bytes` bytes
fn reader(bytes: usize) -> Way {
    ("the reader leaves", To::Reader(bytes), To::File)
}

/// `2>&1 | head -c <bytes>`
fn head(bytes: usize) -> Way {
    ("both streams into a reader that leaves", To::Reader(bytes), To::Stdout)
}

/// `ways` and, on Linux, the device that is full, without and with stderr
fn and_full(ways: &[Way]) -> Vec<Way> {
    let mut ways = ways.to_vec();
    #[cfg(target_os = "linux")]
    ways.extend([FULL, BOTH_FULL]);
    ways
}

/// A run of the compiler and how it ends
#[derive(Clone, Copy)]
struct Case<'a> {
    /// The name of the test and of its folder
    test: &'a str,
    /// The text of `m.va`
    source: &'a str,
    args: &'a [&'a str],
    /// The number of threads that generate code
    workers: u32,
    /// The status of the compiler where it can write
    code: i32,
    /// Whether the library is written
    library: bool,
}

/// The run with `args` on `source` that ends with `code`, with two threads
fn case<'a>(
    test: &'a str,
    source: &'a str,
    args: &'a [&'a str],
    code: i32,
    library: bool,
) -> Case<'a> {
    Case { test, source, args, workers: 2, code, library }
}

impl Case<'_> {
    /// Runs the compiler in the folder of the test, first with both streams in files
    /// and then in each of `ways`. Each run leaves no file but the library, which is
    /// written if the case says so and has the bytes of the first run. What a reader
    /// has read of the standard output is its start, of the length that it asked for
    /// if there is so much. A run ends with the status of the case, and its messages
    /// are those of the first run; but where the standard output is a device that is
    /// full and something is written to it, the status is 1 in place of 0, and the
    /// messages end with one more line, which says so. Returns the first run.
    fn ends_as_usual(self, ways: &[Way]) -> Outcome {
        let Case { test, args, workers, code, .. } = self;
        let dir = dir(test);
        std::fs::write(dir.join("m.va"), self.source).unwrap();
        let usual = run(&dir, args, workers, To::File, To::File);
        let messages = String::from_utf8_lossy(&usual.messages).into_owned();
        assert_eq!(usual.code, Some(code), "{test}: {}: {messages}", usual.status);
        assert_eq!(usual.library.is_some(), self.library, "{test}: {messages}");
        assert_eq!(usual.left, [""; 0], "{test}: {messages}");

        for &(way, stdout, stderr) in ways {
            let what = format!("{test}, {way} ({stdout:?}, {stderr:?})");
            let found = run(&dir, args, workers, stdout, stderr);
            let not_written = is_full(stdout) && !usual.output.is_empty();
            let expected = if not_written && code == 0 { 1 } else { code };
            let messages = String::from_utf8_lossy(&found.messages).into_owned();
            assert_eq!(found.code, Some(expected), "{what}: {}: {messages}", found.status);
            assert!(found.library == usual.library, "{what}: another library, or none");
            assert_eq!(found.left, [""; 0], "{what}");
            // one pipe for both streams holds the messages too
            if let (To::Reader(bytes), To::File) = (stdout, stderr) {
                assert!(is_start(&usual.output, &found.output), "{what}: not the start");
                assert_eq!(found.output.len(), bytes.min(usual.output.len()), "{what}");
            }
            if stderr == To::File {
                let mut found = without_time(&found.messages);
                if not_written {
                    assert_eq!(found.pop().as_deref(), Some(NOT_WRITTEN), "{what}");
                }
                assert_eq!(found, without_time(&usual.messages), "{what}");
            }
        }
        usual
    }
}

const HEAD: &str = "`include \"disciplines.vams\"\n";

/// The module `name` with `body` in its analog block
fn module(name: &str, body: &str) -> String {
    format!(
        "module {name}(a, b);\n    inout a, b;\n    electrical a, b;\n    real x;\n    analog \
         begin\n        x = V(a, b);\n{body}        I(a, b) <+ x;\n    end\nendmodule\n"
    )
}

/// A module with `count` statements `if` in a row: its dumps are long
fn ifs(count: usize) -> String {
    let body: String =
        (0..count).map(|k| format!("        if (V(a, b) > {k}.0) x = x + 1.0;\n")).collect();
    format!("{HEAD}{}", module("m", &body))
}

/// A valid source with `count` warnings: a macro that is defined again `count` times
fn with_warnings(count: usize) -> String {
    let defines: String = (0..=count).map(|value| format!("`define W {value}\n")).collect();
    format!("{HEAD}{defines}{}", module("m", "        x = x + `W;\n"))
}

const DUMPS: [&str; 5] =
    ["--dump-mir", "--dump-unopt-mir", "--dump-ir", "--dump-unopt-ir", "--dump-hs"];

/// The arguments that compile `m.va` with `options`
fn compile<'a>(options: &[&'a str]) -> Vec<&'a str> {
    [options, &["-o", "m.osdi", "m.va"][..]].concat()
}

/// The name of the folder for the option `dump`
fn folder(prefix: &str, dump: &str) -> String {
    format!("{prefix}{}", dump.trim_start_matches('-'))
}

/// Each dump into a pipe that nobody reads, into a reader that leaves after one byte
/// and into `2>&1 | true`: status 0, the library, and no object file left
#[test]
fn dumps_into_a_closed_pipe_are_no_error() {
    let source = ifs(300);
    let ways = [CLOSED, reader(1), BOTH_CLOSED, head(1)];
    for dump in DUMPS {
        let test = folder("closed_", dump);
        let usual = case(&test, &source, &compile(&[dump]), 0, true).ends_as_usual(&ways);
        assert!(!usual.output.is_empty(), "{dump}");
    }
    // two dumps at once
    let args = compile(&["--dump-mir", "--dump-ir"]);
    case("two_dumps", &source, &args, 0, true).ends_as_usual(&[CLOSED, reader(4096)]);
}

/// Each dump to a device that is full: status 1 and the line that says so behind the
/// messages; the library is written and no object file is left. With stderr full too
/// nothing can be said: status 1 and the library.
#[cfg(target_os = "linux")]
#[test]
fn dumps_to_a_full_device_are_status_1() {
    let source = ifs(300);
    let ways = [FULL, BOTH_FULL];
    for dump in DUMPS {
        let test = folder("full_", dump);
        let usual = case(&test, &source, &compile(&[dump]), 0, true).ends_as_usual(&ways);
        assert_eq!(without_time(&usual.messages), ["Finished building m.va"], "{dump}");
    }
    // nothing is written to the standard output: it is not missed
    case("full_no_dump", &source, &compile(&[]), 0, true).ends_as_usual(&[FULL, BOTH_FULL]);
}

/// The reader of a long dump leaves after 1, 4,096, 65,536 and 1,000,000 bytes: what
/// it has read is the start of the dump, and the library is that of a normal run. The
/// dumps are longer than what the last reader reads and a pipe holds.
#[test]
fn reader_of_a_long_dump_leaves() {
    let ways = [reader(1), reader(4096), reader(65_536), reader(1_000_000)];
    for (dump, count) in [("--dump-unopt-mir", 1000), ("--dump-unopt-ir", 300)] {
        let source = ifs(count);
        let test = folder("long_", dump);
        let usual = case(&test, &source, &compile(&[dump]), 0, true).ends_as_usual(&ways);
        assert!(usual.output.len() > 1_200_000, "{dump}: {}", usual.output.len());
    }
}

/// The expanded source and the lists into a closed pipe and into a reader that leaves:
/// status 0
#[test]
fn expansion_and_lists_into_a_closed_pipe_are_no_error() {
    let ways = [CLOSED, reader(1), reader(100), BOTH_CLOSED];
    let expand = &["--print-expansion", "m.va"];
    let usual = case("expansion", &ifs(3000), expand, 0, false).ends_as_usual(&ways);
    assert!(usual.output.len() > 150_000);
    assert_eq!(without_time(&usual.messages), ["Finished preprocessing m.va"]);
    let usual = case("lints", "", &["--lints"], 0, false).ends_as_usual(&ways);
    assert!(usual.output.starts_with(b"ERRORS:\n"));
    let usual = case("targets", "", &["--supported-targets"], 0, false).ends_as_usual(&ways);
    assert!(usual.output.starts_with(b"TARGETS:\n"));
}

/// The expanded source and the lists to a device that is full: status 1 and the line
/// that says so, which is all that the lists write to stderr
#[cfg(target_os = "linux")]
#[test]
fn expansion_and_lists_to_a_full_device_are_status_1() {
    let ways = [FULL, BOTH_FULL];
    let expand = &["--print-expansion", "m.va"];
    case("full_expansion", &ifs(300), expand, 0, false).ends_as_usual(&ways);
    let usual = case("full_lints", "", &["--lints"], 0, false).ends_as_usual(&ways);
    assert!(usual.messages.is_empty());
    let usual = case("full_targets", "", &["--supported-targets"], 0, false).ends_as_usual(&ways);
    assert!(usual.messages.is_empty());

    // a macro that is not defined: the status stays that of the source, with the line
    let source = format!("{HEAD}{}", module("m", "        x = `NOT_DEFINED;\n"));
    case("full_expansion_error", &source, expand, 65, false).ends_as_usual(&ways);
}

/// The dumps of two modules; a dump and 300 warnings into one pipe whose reader
/// leaves, as `2>&1 | head -1` does
#[test]
fn two_modules_and_warnings() {
    let two = format!(
        "{HEAD}{}{}",
        module("m1", "        if (V(a, b) > 1.0) x = x + 1.0;\n"),
        module("m2", "        if (V(a, b) > 2.0) x = 2.0 * x;\n")
    );
    let ways = and_full(&[CLOSED, reader(1), reader(4096), BOTH_CLOSED]);
    for dump in DUMPS {
        let test = folder("two_", dump);
        case(&test, &two, &compile(&[dump]), 0, true).ends_as_usual(&ways);
    }

    let source = with_warnings(300);
    let ways = and_full(&[CLOSED, head(1), head(100), head(65_536), BOTH_CLOSED]);
    let args = compile(&["--dump-mir"]);
    let usual = case("warnings_and_dump", &source, &args, 0, true).ends_as_usual(&ways);
    assert!(usual.messages.len() > 65_536);
}

/// `--dry-run` writes no dump: a standard output that cannot be written is not missed
#[test]
fn dry_run_writes_no_dump() {
    let args = compile(&["--dry-run", "--dump-mir", "--dump-unopt-mir", "--dump-hs"]);
    let ways = and_full(&[CLOSED]);
    let usual = case("dry_run", &ifs(3), &args, 0, false).ends_as_usual(&ways);
    assert!(usual.output.is_empty());
}

/// With `--cache-dir` the name of the library is written to the standard output: the
/// library is in the cache whether the name can be written or not
#[test]
fn name_of_the_library_in_the_cache() {
    let dir = dir("cache");
    let cache = dir.join("cache");
    std::fs::create_dir(&cache).unwrap();
    std::fs::write(dir.join("m.va"), ifs(3)).unwrap();
    let args = &["--batch", "--cache-dir", "cache", "m.va"];
    // the libraries in the cache, which is emptied
    let libraries = || {
        let names = names(&cache);
        let libraries: Vec<_> =
            names.iter().map(|name| std::fs::read(cache.join(name)).unwrap()).collect();
        for name in &names {
            std::fs::remove_file(cache.join(name)).unwrap();
        }
        (names, libraries)
    };

    let usual = run(&dir, args, 2, To::File, To::File);
    let messages = String::from_utf8_lossy(&usual.messages).into_owned();
    assert_eq!(usual.code, Some(0), "{}: {messages}", usual.status);
    let in_cache = libraries();
    assert_eq!(in_cache.0.len(), 1, "{:?}", in_cache.0);
    let name = String::from_utf8_lossy(&usual.output).into_owned();
    assert!(name.ends_with(&format!("{}\n", in_cache.0[0])), "{name}");

    for (way, stdout, stderr) in and_full(&[CLOSED, reader(1), BOTH_CLOSED]) {
        let found = run(&dir, args, 2, stdout, stderr);
        let expected = if is_full(stdout) { 1 } else { 0 };
        assert_eq!(found.code, Some(expected), "{way}: {}", found.status);
        assert!(libraries() == in_cache, "{way}");
        assert_eq!(found.left, [""; 0], "{way}");
        #[cfg(target_os = "linux")]
        if (stdout, stderr) == (To::Full, To::File) {
            let mut expected = without_time(&usual.messages);
            expected.push(NOT_WRITTEN.to_owned());
            assert_eq!(without_time(&found.messages), expected, "{way}");
        }
    }
}

/// What the library that reads the command line writes is not changed: the help and the
/// version are status 0 whatever becomes of them
#[test]
fn help_and_version_are_as_before() {
    for (test, option) in [("help", "--help"), ("version", "--version")] {
        let found = run(&dir(test), &[option], 2, To::Closed, To::File);
        assert_eq!(found.code, Some(0), "{option}: {}", found.status);
        assert!(found.messages.is_empty(), "{option}");
        #[cfg(target_os = "linux")]
        {
            let found = run(&dir(test), &[option], 2, To::Full, To::File);
            assert_eq!(found.code, Some(0), "{option}: {}", found.status);
            assert!(found.messages.is_empty(), "{option}");
        }
    }
}

/// The four long dumps of 3,000 statements `if`, each into readers that leave after 1
/// to 1,000,000 bytes, into a closed pipe and to a full device; a dump with the hidden
/// state and without optimisation, with one and with twenty threads that generate code
#[test]
fn longer_dumps_and_other_options() {
    if stdx::skip_slow_tests() {
        return;
    }
    let source = ifs(3000);
    let ways = and_full(&[reader(1), reader(4096), reader(65_536), reader(1_000_000), CLOSED]);
    for dump in DUMPS.into_iter().take(4) {
        let test = folder("longer_", dump);
        case(&test, &source, &compile(&[dump]), 0, true).ends_as_usual(&ways);
    }

    let source = ifs(300);
    let ways = and_full(&[reader(4096), CLOSED]);
    for (test, options) in [
        ("hidden_state", &["-s", "--dump-mir", "--dump-unopt-ir"][..]),
        ("not_optimised", &["-O", "0", "--dump-mir", "--dump-unopt-ir"][..]),
    ] {
        for workers in [1, 20] {
            let args = compile(options);
            Case { workers, ..case(test, &source, &args, 0, true) }.ends_as_usual(&ways);
        }
    }
}
