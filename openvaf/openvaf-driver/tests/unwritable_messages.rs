//! A message that cannot be written does not end the compile.
//!
//! The reader of a pipe may leave before the compiler has written all its messages:
//! `openvaf-r model.va 2>&1 | head -1` reads one line and closes the pipe. A device may
//! be full. The compiler drops the message, writes no more messages, goes on and ends
//! with the status that the source has earned: 0 with the library, 65 for an error of
//! the source, 1 for a library that cannot be written. The write that failed was a
//! panic: status 101 whatever the source was, and a valid source with warnings whose
//! reader left got no library.
//!
//! The pipes are made and closed here, not by a shell, and the compiler is run as a
//! process of its own. The standard output goes to a file in these tests, or into the
//! pipe of the messages: what becomes of a dump that cannot be written is in
//! `unwritable_output.rs`.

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
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("unwritable_messages").join(test);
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
    /// What arrived of the messages, in the same way; nothing where they went into the
    /// pipe of the standard output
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

/// `messages` without the time of the line `Finished building m.va in 0.10s`
fn without_time(messages: &[u8]) -> String {
    let messages = String::from_utf8_lossy(messages);
    match messages.rfind("Finished ") {
        Some(line) => match messages[line..].find(" in ") {
            Some(time) => messages[..line + time].to_owned(),
            None => messages.into_owned(),
        },
        None => messages.into_owned(),
    }
}

/// A way to lose the messages: its name, where the standard output goes and where the
/// messages go
type Way = (&'static str, To, To);

const CLOSED: Way = ("stderr closed", To::File, To::Closed);
/// `2>&1 | true`
const BOTH_CLOSED: Way = ("both streams closed", To::Closed, To::Stdout);
#[cfg(target_os = "linux")]
const FULL: Way = ("stderr full", To::File, To::Full);

/// The reader of the messages leaves after `bytes` bytes
fn reader(bytes: usize) -> Way {
    ("the reader leaves", To::File, To::Reader(bytes))
}

/// `2>&1 | head -1`, where the first line has `bytes` bytes
fn head(bytes: usize) -> Way {
    ("both streams into a reader that leaves", To::Reader(bytes), To::Stdout)
}

/// `ways` and, on Linux, the device that is full
fn and_full(ways: &[Way]) -> Vec<Way> {
    let mut ways = ways.to_vec();
    #[cfg(target_os = "linux")]
    ways.push(FULL);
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
    /// The status of the compiler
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
    /// Runs the compiler in the folder of the test, which is empty but for the source,
    /// see [`Case::ends_as_usual_in`]
    fn ends_as_usual(self, ways: &[Way]) -> Outcome {
        self.ends_as_usual_in(&dir(self.test), ways)
    }

    /// Runs the compiler in `dir`, first with both streams in files and then in each of
    /// `ways`. Each run ends with the status of the case and leaves no file but the
    /// library, which is written if the case says so and has the bytes of the first
    /// run. A standard output that goes to a file is that of the first run; what a
    /// reader has read of the messages is their start, of the length that it asked
    /// for. Returns the first run.
    fn ends_as_usual_in(self, dir: &Path, ways: &[Way]) -> Outcome {
        let Case { test, args, workers, code, .. } = self;
        std::fs::write(dir.join("m.va"), self.source).unwrap();
        let usual = run(dir, args, workers, To::File, To::File);
        let messages = String::from_utf8_lossy(&usual.messages).into_owned();
        assert_eq!(usual.code, Some(code), "{test}: {}: {messages}", usual.status);
        assert_eq!(usual.library.is_some(), self.library, "{test}: {messages}");
        assert_eq!(usual.left, [""; 0], "{test}: {messages}");

        for &(way, stdout, stderr) in ways {
            let what = format!("{test}, {way} ({stdout:?}, {stderr:?})");
            let found = run(dir, args, workers, stdout, stderr);
            assert_eq!(found.code, Some(code), "{what}: {}", found.status);
            assert!(found.library == usual.library, "{what}: another library, or none");
            assert_eq!(found.left, [""; 0], "{what}");
            if stdout == To::File {
                assert!(found.output == usual.output, "{what}: another standard output");
            }
            let read = match (stdout, stderr) {
                (_, To::Reader(bytes)) => Some((bytes, &found.messages)),
                (To::Reader(bytes), To::Stdout) => {
                    // the pipe holds the messages only
                    assert!(usual.output.is_empty(), "{what}");
                    Some((bytes, &found.output))
                }
                _ => None,
            };
            if let Some((bytes, read)) = read {
                // the time is at the end of the messages: it is not compared
                let start = bytes.min(without_time(&usual.messages).len());
                let is_start = read.len() >= start && read[..start] == usual.messages[..start];
                assert!(is_start, "{what}: not their start");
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

/// A source without a diagnostic
fn clean() -> String {
    format!("{HEAD}{}", module("m", ""))
}

/// A valid source with `count` warnings: a macro that is defined again `count` times
fn with_warnings(count: usize) -> String {
    let defines: String = (0..=count).map(|value| format!("`define W {value}\n")).collect();
    format!("{HEAD}{defines}{}", module("m", "        x = x + `W;\n"))
}

/// A source with `count` errors: names that are not declared
fn with_errors(count: usize) -> String {
    let body: String = (0..count).map(|name| format!("        x = nope{name};\n")).collect();
    format!("{HEAD}{}", module("m", &body))
}

/// The length of the first line of `messages`, with its end
fn first_line(messages: &[u8]) -> usize {
    messages.iter().position(|&byte| byte == b'\n').unwrap() + 1
}

const COMPILE: &[&str] = &["-o", "m.osdi", "m.va"];

/// A valid source whose only message is the line `Finished building`: status 0 and the
/// library, with stderr closed, full, or both streams closed
#[test]
fn clean_source_compiles() {
    let ways = and_full(&[CLOSED, BOTH_CLOSED, reader(1)]);
    let usual = case("clean_source_compiles", &clean(), COMPILE, 0, true).ends_as_usual(&ways);
    assert_eq!(without_time(&usual.messages), "Finished building m.va");
}

/// A valid source with 3,000 warnings compiles into the same library whatever becomes
/// of its messages: `2>&1 | head -1`, a reader that leaves after 1, 4,096 and 65,536
/// bytes, a closed pipe, a full device
#[test]
fn three_thousand_warnings_compile() {
    let source = with_warnings(3000);
    let case = case("three_thousand_warnings_compile", &source, COMPILE, 0, true);
    let usual = case.ends_as_usual(&[]);
    let messages = String::from_utf8_lossy(&usual.messages).into_owned();
    assert_eq!(messages.matches("warning[L004]: macro '`W' was overwritten").count(), 3000);
    assert!(messages.contains("`m.va` generated 3000 warning"), "{}", &messages[..2000]);
    // more than a pipe holds behind the last reader: the compiler meets the closed pipe
    assert!(usual.messages.len() > 1_000_000);

    let line = first_line(&usual.messages);
    let ways = and_full(&[head(line), reader(1), reader(4096), reader(65_536), CLOSED]);
    case.ends_as_usual(&ways);
}

/// Errors of the source are status 65 and no library, whether the messages can be
/// written or not: three errors, and 3,000 of which a reader reads a part
#[test]
fn errors_are_status_65() {
    let ways = and_full(&[CLOSED, BOTH_CLOSED, reader(1)]);
    let usual = case("three_errors", &with_errors(3), COMPILE, 65, false).ends_as_usual(&ways);
    let messages = String::from_utf8_lossy(&usual.messages).into_owned();
    assert!(messages.contains("could not compile `m.va` due to 3 previous errors"), "{messages}");

    let source = with_errors(3000);
    let case = case("three_thousand_errors", &source, COMPILE, 65, false);
    let usual = case.ends_as_usual(&[]);
    assert!(usual.messages.len() > 200_000);
    let line = first_line(&usual.messages);
    let ways = and_full(&[head(line), reader(1), reader(4096), reader(65_536), CLOSED]);
    case.ends_as_usual(&ways);
}

/// `--dry-run` writes no library and has the status of the source
#[test]
fn dry_run_has_the_status_of_the_source() {
    let dry_run = &["--dry-run", "-o", "m.osdi", "m.va"];
    let ways = and_full(&[CLOSED, reader(1)]);
    case("dry_run_clean", &clean(), dry_run, 0, false).ends_as_usual(&ways);
    case("dry_run_warnings", &with_warnings(300), dry_run, 0, false).ends_as_usual(&ways);
    case("dry_run_errors", &with_errors(3), dry_run, 65, false).ends_as_usual(&ways);
}

/// Two modules, of which the first has a warning, are compiled into one library
#[test]
fn two_modules_compile() {
    let source = format!(
        "{HEAD}`define W 1\n`define W 2\n{}{}",
        module("m1", "        x = x + `W;\n"),
        module("m2", "        x = 2.0 * x;\n")
    );
    let ways = and_full(&[CLOSED, BOTH_CLOSED, reader(1)]);
    case("two_modules_compile", &source, COMPILE, 0, true).ends_as_usual(&ways);
}

/// An error that is found while the instances are flattened is written by the lines of
/// the compiler that start with `error:`, not as a diagnostic: status 65. The same lines
/// say that an object file cannot be written, here because a folder has its name:
/// status 1, and no object file is left.
#[test]
fn error_lines_of_the_compiler() {
    // a bus of two bits on a port of three
    let width_mismatch = format!(
        "{HEAD}module child(p);\n    inout [0:2] p;\n    electrical [0:2] p;\n    analog I(p[0], \
         p[1]) <+ V(p[0], p[1]);\nendmodule\nmodule top(a);\n    inout [0:1] a;\n    electrical \
         [0:1] a;\n    child x1(a);\nendmodule\n"
    );
    let ways = and_full(&[CLOSED, BOTH_CLOSED, reader(1)]);
    let usual = case("instantiation", &width_mismatch, COMPILE, 65, false).ends_as_usual(&ways);
    let messages = String::from_utf8_lossy(&usual.messages).into_owned();
    assert!(messages.ends_with("error: failed to compile m.va\n"), "{messages}");

    let dir = dir("object_file_not_written");
    std::fs::create_dir(dir.join("m.o")).unwrap();
    let source = clean();
    let case = case("object_file_not_written", &source, COMPILE, 1, false);
    let usual = case.ends_as_usual_in(&dir, &ways);
    let messages = String::from_utf8_lossy(&usual.messages).into_owned();
    assert!(messages.starts_with("error: the object file "), "{messages}");
    assert!(messages.ends_with("error: failed to compile m.va\n"), "{messages}");
}

/// An error that is seen in the compiled module only, an analog block that never ends,
/// is a diagnostic of a sink of its own: status 65. The lint that refuses the loop in
/// the source is allowed here.
#[test]
fn error_of_the_compiled_module() {
    let source = format!("{HEAD}{}", module("m", "        while (1) x = x + 1.0;\n"));
    let ways = and_full(&[CLOSED, BOTH_CLOSED, reader(1)]);
    let args = &["-A", "infinite_loop", "-o", "m.osdi", "m.va"];
    let usual = case("never_ends", &source, args, 65, false).ends_as_usual(&ways);
    let messages = String::from_utf8_lossy(&usual.messages).into_owned();
    assert!(messages.starts_with("error: the analog block of module 'm' never ends"), "{messages}");
}

/// `--print-expansion` writes the expanded source to the standard output and the line
/// `Finished preprocessing` to stderr: the same output and status 0 where that line
/// cannot be written, status 65 for a macro that is not defined
#[test]
fn expansion_has_the_status_of_the_source() {
    let expand = &["--print-expansion", "m.va"];
    let ways = and_full(&[CLOSED, reader(1)]);
    let usual = case("expansion", &with_warnings(3), expand, 0, false).ends_as_usual(&ways);
    assert!(String::from_utf8_lossy(&usual.output).contains("endmodule"));
    assert!(without_time(&usual.messages).ends_with("Finished preprocessing m.va"));

    let source = format!("{HEAD}{}", module("m", "        x = `NOT_DEFINED;\n"));
    case("expansion_error", &source, expand, 65, false).ends_as_usual(&ways);
}

/// What the library that reads the command line writes is not changed: the help and the
/// version are status 0 and the same text, an option that is not known is status 2,
/// with stderr closed or full
#[test]
fn messages_of_the_command_line_are_as_before() {
    let ways = and_full(&[CLOSED]);
    let usual = case("help", "", &["--help"], 0, false).ends_as_usual(&ways);
    assert!(usual.output.starts_with(b"Usage: openvaf-r"));
    let usual = case("version", "", &["--version"], 0, false).ends_as_usual(&ways);
    assert!(usual.output.starts_with(b"OpenVAF"));
    case("unknown_option", "", &["--no-such-option"], 2, false).ends_as_usual(&ways);
}

/// Ten times the warnings and the errors; 3,000 warnings with the hidden state and
/// without optimisation, each with one and with twenty threads that generate code
#[test]
fn more_messages_and_other_options() {
    if stdx::skip_slow_tests() {
        return;
    }
    let ways = and_full(&[reader(1), reader(65_536), reader(1_000_000), CLOSED]);
    let source = with_warnings(30_000);
    case("thirty_thousand_warnings", &source, COMPILE, 0, true).ends_as_usual(&ways);
    let source = with_errors(30_000);
    case("thirty_thousand_errors", &source, COMPILE, 65, false).ends_as_usual(&ways);

    let source = with_warnings(3000);
    let ways = and_full(&[reader(4096), CLOSED]);
    for (test, args) in [
        ("hidden_state", &["-s", "-o", "m.osdi", "m.va"][..]),
        ("not_optimised", &["-O", "0", "-o", "m.osdi", "m.va"][..]),
    ] {
        for workers in [1, 20] {
            Case { workers, ..case(test, &source, args, 0, true) }.ends_as_usual(&ways);
        }
    }
}
