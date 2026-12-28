//! A diagnostic does not print a line of the source of more than 4,096 bytes, and the
//! messages have the escape codes of their colours on a terminal only.
//!
//! A machine-made source can have a line of megabytes. The full form of a diagnostic
//! shows the lines that it marks: one error on a line of a megabyte was a megabyte of
//! messages. A diagnostic whose full form would show a line of more than 4,096 bytes,
//! counted without the end of the line, is printed without the lines of the source: its
//! message, its place as `file:line:column` behind `-->`, its notes, and a note that
//! names the line and its length. Every other diagnostic is printed as it was, also one
//! that marks a short line beside a long one, or that reaches over a long line that its
//! full form leaves out.
//!
//! Wherever `TERM` was set and `NO_COLOR` was not, the messages and the lists of the
//! lints and of the targets had the escape codes of their colours, in a file and in a
//! pipe too. A file or a pipe gets them only where they are asked for: `CLICOLOR_FORCE`,
//! set to anything but the empty text or `0`, unless `NO_COLOR` is set and not empty.
//!
//! The compiler is run as a process of its own, with its messages in a file whose size is
//! looked at before it is read.

use std::fs::File;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// The longest line that a diagnostic shows, in bytes without the end of the line
const LIMIT: usize = 4096;

/// The first five lines of every source
const HEAD: &str =
    "`include \"disciplines.vams\"\nmodule m(a, b);\ninout a, b;\nelectrical a, b;\nreal x;\n";

/// The message of the error of `x = y;`
const NOT_FOUND: &str = "'y' was not found in the current scope";

/// The message of the error of a net that is declared twice
const TWICE: &str = "multiple discipline declarations for net 'c'";

/// The message of the error of a contribution in an event control, and its note
const IN_EVENT: &str = "branch contributions are not allowed in events";
const IN_EVENT_HELP: &str =
    " = help: branch contributions are only allowed in module-level analog blocks\n";

/// The line that says that the diagnostics behind it are short, and the empty line
/// behind it
const SHORT_FROM_HERE: &str =
    "note: after 100 errors the further diagnostics are printed in their short form\n\n";

/// The byte that starts an escape code
const ESCAPE: char = '\u{1b}';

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
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("long_line").join(test);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    Dir(dir)
}

/// What the environment of the compiler says about colours
#[derive(Clone, Copy)]
enum Colour {
    /// `NO_COLOR` is set, as the other tests of the compiler set it
    Off,
    /// `TERM` names a terminal that has colours, and `NO_COLOR` is not set
    Terminal,
    /// `TERM` names a terminal that has colours, and `NO_COLOR` is set
    TerminalOff,
}

impl Colour {
    /// `CLICOLOR_FORCE` is not set, whatever the environment of the tests has
    fn set(self, compiler: &mut Command) {
        compiler.env_remove("CLICOLOR_FORCE");
        match self {
            Colour::Off => compiler.env("NO_COLOR", "1"),
            Colour::Terminal => compiler.env("TERM", "xterm-256color").env_remove("NO_COLOR"),
            Colour::TerminalOff => compiler.env("TERM", "xterm-256color").env("NO_COLOR", "1"),
        };
    }
}

/// What a run of the compiler has left
struct Run {
    status: Option<i32>,
    /// The file of its messages
    messages: PathBuf,
    /// Whether it has written the library
    library: bool,
}

/// The compiler for `<name>.va` in `dir`, with `text` as that source
fn compiler(dir: &Path, name: &str, text: &str, colour: Colour) -> Command {
    let source = dir.join(format!("{name}.va"));
    std::fs::write(&source, text).unwrap();
    let mut compiler = Command::new(env!("CARGO_BIN_EXE_openvaf-r"));
    compiler.args(["-O", "0", "-o"]).arg(dir.join(format!("{name}.osdi"))).arg(&source);
    colour.set(&mut compiler);
    compiler.stdout(Stdio::null());
    compiler
}

/// Runs the compiler on `text` as the file `<name>.va` in `dir`, with its messages in a
/// file
fn compile(dir: &Path, name: &str, text: &str, colour: Colour) -> Run {
    let messages = dir.join(format!("{name}.stderr"));
    let status = compiler(dir, name, text, colour)
        .stderr(File::create(&messages).unwrap())
        .status()
        .unwrap();
    Run { status: status.code(), messages, library: dir.join(format!("{name}.osdi")).exists() }
}

/// The messages of `run`, which are fewer than `bound` bytes, without the folder of the
/// source in front of the name of a file
fn messages(dir: &Path, run: &Run, bound: u64) -> String {
    let bytes = run.messages.metadata().unwrap().len();
    let name = run.messages.file_name().unwrap().to_string_lossy();
    assert!(bytes < bound, "{name}: {bytes} bytes of messages, {bound} and more");
    std::fs::read_to_string(&run.messages).unwrap().replace(&format!("{}/", dir.display()), "")
}

/// `found` is `expected`. Of the first line that differs the first 200 characters are
/// shown: a line of the messages may be a line of the source.
fn assert_same(found: &str, expected: &str, what: &str) {
    let cut = |line: &str| line.chars().take(200).collect::<String>();
    let (mut found, mut expected) = (found.split('\n'), expected.split('\n'));
    for number in 1.. {
        match (found.next(), expected.next()) {
            (None, None) => break,
            (found, expected) if found == expected => (),
            (found, expected) => panic!(
                "{what}: line {number} of the messages is {:?}, expected {:?}",
                found.map(cut),
                expected.map(cut)
            ),
        }
    }
}

/// A comment of `bytes` bytes
fn fill(bytes: usize) -> String {
    format!("/*{}*/", "c".repeat(bytes - 4))
}

/// The module with `lines` as the lines of its analog block from line 7 on
fn module(lines: &str) -> String {
    format!("{HEAD}analog begin\n{lines}\nI(a, b) <+ x;\nend\nendmodule\n")
}

/// A line of `bytes` bytes that ends with the use of a name that is not declared, at
/// the column `bytes` - 1
fn error_at_the_end(bytes: usize) -> String {
    format!("{} x = y;", fill(bytes - 7))
}

/// The full form of the error of `x = y;` on line `number` of `file`, a line below 10,
/// whose text is `line`, with the name at `column`; and the empty line behind it
fn full(file: &str, number: usize, line: &str, column: usize) -> String {
    [
        format!("error: {NOT_FOUND}"),
        format!("  --> {file}:{number}:{column}"),
        "  |".to_owned(),
        format!("{number} | {line}"),
        format!("  | {}^ not found", " ".repeat(column - 1)),
        "\n".to_owned(),
    ]
    .join("\n")
}

/// The note of a diagnostic that would show line `line` of `file`, which has `bytes`
/// bytes; and the empty line behind the diagnostic
fn not_shown(file: &str, line: usize, bytes: usize) -> String {
    format!(" = the source is not shown: line {line} of {file} has {bytes} bytes\n\n")
}

/// The first two lines of an error with `message` at `place` that is printed without
/// the lines of the source
fn head(place: &str, message: &str) -> String {
    format!("error: {message}\n --> {place}\n")
}

/// The line that closes the messages of `<name>.va` with `errors` errors
fn closing(name: &str, errors: usize) -> String {
    format!("error: could not compile `{name}.va` due to {errors} previous errors\n\n")
}

/// `run` has ended as a compile of a source with an error does: status 65, no library
fn refused(run: &Run, what: &str) {
    assert_eq!((run.status, run.library), (Some(65), false), "{what}: status, library");
}

/// One error on a line of `bytes` bytes is printed without the line, with the note, in
/// fewer than 2,000 bytes: at the end of the line behind 1,000 characters of two bytes
/// each (a column is a character), and at its front
fn error_on_a_line_of(test: &str, bytes: usize) {
    let dir = dir(test);
    let wide = 1000;
    let line = format!("/*{}{}*/ x = y;", "\u{e9}".repeat(wide), "c".repeat(bytes - 11 - 2 * wide));
    assert_eq!(line.len(), bytes);
    let run = compile(&dir, "end", &module(&line), Colour::Off);
    let expected = [
        head(&format!("end.va:7:{}", bytes - wide - 1), NOT_FOUND),
        not_shown("end.va", 7, bytes),
        closing("end", 1),
    ];
    assert_same(&messages(&dir, &run, 2000), &expected.concat(), "at the end");
    refused(&run, "at the end");

    let line = format!("x = y; {}", fill(bytes - 7));
    let run = compile(&dir, "front", &module(&line), Colour::Off);
    let expected =
        [head("front.va:7:5", NOT_FOUND), not_shown("front.va", 7, bytes), closing("front", 1)];
    assert_same(&messages(&dir, &run, 2000), &expected.concat(), "at the front");
    refused(&run, "at the front");
}

#[test]
fn error_on_a_long_line() {
    error_on_a_line_of("error_100_000", 100_000);
}

#[test]
fn error_on_a_line_of_a_megabyte() {
    error_on_a_line_of("error_1_000_000", 1_000_000);
}

#[test]
fn error_on_a_line_of_ten_megabytes() {
    if stdx::skip_slow_tests() {
        return;
    }
    error_on_a_line_of("error_10_000_000", 10_000_000);
}

/// A line of 4,096 bytes is shown, as it was: with a line feed at its end, with a
/// carriage return and a line feed, and as the last line of an included file, which has
/// no end
#[test]
fn at_the_limit() {
    let dir = dir("at_the_limit");
    let line = error_at_the_end(LIMIT);
    let expected =
        |name: &str| [full(&format!("{name}.va"), 7, &line, LIMIT - 1), closing(name, 1)];

    let run = compile(&dir, "lf", &module(&line), Colour::Off);
    assert_same(&messages(&dir, &run, 20_000), &expected("lf").concat(), "line feed");
    refused(&run, "line feed");

    let run = compile(&dir, "crlf", &module(&line).replace('\n', "\r\n"), Colour::Off);
    assert_same(&messages(&dir, &run, 20_000), &expected("crlf").concat(), "CR and LF");
    refused(&run, "CR and LF");

    std::fs::write(dir.join("last.inc"), &line).unwrap();
    let run = compile(&dir, "last", &module("`include \"last.inc\""), Colour::Off);
    let expected = [full("last.inc", 1, &line, LIMIT - 1), closing("last", 1)];
    assert_same(&messages(&dir, &run, 20_000), &expected.concat(), "no end");
    refused(&run, "no end");
}

/// A line of 4,097 bytes is not shown. The end of the line is not counted.
#[test]
fn one_byte_over_the_limit() {
    let dir = dir("one_byte_over_the_limit");
    let line = error_at_the_end(LIMIT + 1);
    let expected = |name: &str| {
        [
            head(&format!("{name}.va:7:{LIMIT}"), NOT_FOUND),
            not_shown(&format!("{name}.va"), 7, LIMIT + 1),
            closing(name, 1),
        ]
    };

    let run = compile(&dir, "lf", &module(&line), Colour::Off);
    assert_same(&messages(&dir, &run, 2000), &expected("lf").concat(), "line feed");
    refused(&run, "line feed");

    let run = compile(&dir, "crlf", &module(&line).replace('\n', "\r\n"), Colour::Off);
    assert_same(&messages(&dir, &run, 2000), &expected("crlf").concat(), "CR and LF");
    refused(&run, "CR and LF");

    std::fs::write(dir.join("last.inc"), &line).unwrap();
    let run = compile(&dir, "last", &module("`include \"last.inc\""), Colour::Off);
    let expected = [
        head(&format!("last.inc:1:{LIMIT}"), NOT_FOUND),
        not_shown("last.inc", 1, LIMIT + 1),
        closing("last", 1),
    ];
    assert_same(&messages(&dir, &run, 2000), &expected.concat(), "no end");
    refused(&run, "no end");
}

/// A warning on a line of 100,000 bytes: its message, its place, the notes of the
/// warning and the note of the line, and the library
#[test]
fn warning_on_a_long_line() {
    let dir = dir("warning");
    let bytes = 100_000;
    let line = format!("{} x = V(a, a);", fill(bytes - 13));
    assert_eq!(line.len(), bytes);
    let run = compile(&dir, "warn", &module(&line), Colour::Off);
    let found = messages(&dir, &run, 2000);
    let lines: Vec<&str> = found.lines().collect();
    let first = lines[0];
    let message = "]: an access function with the same net twice";
    assert!(first.starts_with("warning[") && first.ends_with(message), "{first}");
    assert_eq!(lines[1], format!(" --> warn.va:7:{}", bytes - 7));
    let note = not_shown("warn.va", 7, bytes);
    let noted = lines.iter().position(|line| *line == note.trim_end()).expect("the note");
    assert!(lines[2..noted].iter().all(|line| line.starts_with(" = ")), "{found}");
    let rest = ["", "warning: `warn.va` generated 1 warning", ""];
    assert_eq!(lines[noted + 1..lines.len() - 1], rest, "{found}");
    assert!(lines[lines.len() - 1].starts_with("Finished building warn.va in "), "{found}");
    assert_eq!((run.status, run.library), (Some(0), true));
}

/// The source of a net that is declared on line 6 and again on the line that follows
/// `between`, lines that each end with a line feed
fn twice(first: &str, between: &str, second: &str) -> String {
    format!("{HEAD}{first}\n{between}{second}\nanalog I(a, b) <+ 0.0;\nendmodule\n")
}

/// An error with two labels, of which the one that is not the primary one is on a long
/// line; and the same with the primary one on the long line
#[test]
fn second_label_on_a_long_line() {
    let dir = dir("second_label");
    let bytes = 100_000;
    let long = format!("electrical c; {}", fill(bytes - 14));

    let run = compile(&dir, "first", &twice(&long, "", "electrical c;"), Colour::Off);
    let expected =
        [head("first.va:7:1", TWICE), not_shown("first.va", 6, bytes), closing("first", 1)];
    assert_same(&messages(&dir, &run, 2000), &expected.concat(), "the first one long");
    refused(&run, "the first one long");

    let run = compile(&dir, "second", &twice("electrical c;", "", &long), Colour::Off);
    let expected =
        [head("second.va:7:1", TWICE), not_shown("second.va", 7, bytes), closing("second", 1)];
    assert_same(&messages(&dir, &run, 2000), &expected.concat(), "the second one long");
    refused(&run, "the second one long");
}

/// The full form shows a single line between two lines that it marks: where that line
/// is long, the diagnostic is printed without the lines of the source
#[test]
fn long_line_between_two_labels() {
    let dir = dir("between_two_labels");
    let bytes = 100_000;
    let text = twice("electrical c;", &format!("{}\n", fill(bytes)), "electrical c;");
    let run = compile(&dir, "one", &text, Colour::Off);
    let expected = [head("one.va:8:1", TWICE), not_shown("one.va", 7, bytes), closing("one", 1)];
    assert_same(&messages(&dir, &run, 2000), &expected.concat(), "one line between");
    refused(&run, "one line between");
}

/// The full form leaves out two lines between two lines that it marks: the diagnostic is
/// printed as it was, whatever the length of those lines
#[test]
fn two_long_lines_between_two_labels() {
    let dir = dir("two_between_two_labels");
    let between = format!("{}\n", fill(100_000)).repeat(2);
    let run = compile(&dir, "two", &twice("electrical c;", &between, "electrical c;"), Colour::Off);
    let expected = [
        format!("error: {TWICE}"),
        "  --> two.va:9:1".to_owned(),
        "  |".to_owned(),
        "6 | electrical c;".to_owned(),
        "  | ------------- first declared here".to_owned(),
        "  .".to_owned(),
        "9 | electrical c;".to_owned(),
        "  | ^^^^^^^^^^^^^ redeclared here".to_owned(),
        format!("\n{}", closing("two", 1)),
    ];
    assert_same(&messages(&dir, &run, 2000), &expected.join("\n"), "two lines between");
    refused(&run, "two lines between");
}

/// A contribution in an event control, which is an error that marks the statement. The
/// statement stands on `lines` lines from line 8 on, and its line `long`, counted from 0,
/// has `bytes` bytes.
fn statement(lines: usize, long: usize, bytes: usize) -> String {
    let mut parts: Vec<String> = (0..lines)
        .map(|i| match i {
            0 => "I(a, b)",
            1 => "<+",
            _ if i % 2 == 0 => "1.0",
            _ => "+",
        })
        .map(str::to_owned)
        .collect();
    parts[lines - 1].push_str(if lines % 2 == 0 { " 1.0;" } else { ";" });
    let rest = bytes - parts[long].len() - 1;
    parts[long] = format!("{} {}", parts[long], fill(rest));
    assert_eq!(parts[long].len(), bytes);
    module(&format!("@(initial_step)\n{}", parts.join("\n")))
}

/// The messages of the statement on `lines` lines whose line `long` has `bytes` bytes
fn statement_messages(dir: &Path, name: &str, lines: usize, long: usize, bytes: usize) -> String {
    let run = compile(dir, name, &statement(lines, long, bytes), Colour::Off);
    refused(&run, name);
    messages(dir, &run, 2000).replace(&format!("{name}.va"), "statement.va")
}

/// A label that reaches over several lines. Its full form shows its first four lines and
/// its last two, and a single line between them. Where one of those is long, the
/// diagnostic is printed without the lines of the source, with its own note in front of
/// the note of the line.
#[test]
fn label_over_several_lines_one_long() {
    let dir = dir("several_lines");
    let bytes = 100_000;
    // (the lines of the statement, its long line): the first one, one of the three
    // behind it, the last but one, the last one, and the single line that the first
    // four and the last two of seven leave between them
    let shown = [(5, 0), (5, 1), (12, 3), (12, 10), (12, 11), (7, 4), (3, 1), (4, 2)];
    for (lines, long) in shown {
        let name = format!("shown_{lines}_{long}");
        let found = statement_messages(&dir, &name, lines, long, bytes);
        let expected = [
            head("statement.va:8:1", IN_EVENT),
            IN_EVENT_HELP.to_owned(),
            not_shown("statement.va", 8 + long, bytes),
            closing("statement", 1),
        ];
        assert_same(&found, &expected.concat(), &name);
    }
}

/// A label that reaches over a long line that its full form leaves out: the diagnostic
/// is printed as it was, which is as the same statement with a short line in that place
#[test]
fn label_over_a_long_line_that_is_not_shown() {
    let dir = dir("several_lines_not_shown");
    // the two lines that the first four and the last two of eight leave out, and each
    // line that those of twelve leave out
    let left_out = [(8, 4), (8, 5), (12, 4), (12, 5), (12, 6), (12, 7), (12, 8), (12, 9)];
    for (lines, long) in left_out {
        let name = format!("left_out_{lines}_{long}");
        let found = statement_messages(&dir, &name, lines, long, 100_000);
        let expected = statement_messages(&dir, &format!("{name}_short"), lines, long, 100);
        assert_same(&found, &expected, &name);
        let mut found = found.lines();
        assert_eq!(found.next(), Some(format!("error: {IN_EVENT}").as_str()), "{name}");
        assert_eq!(found.next(), Some("   --> statement.va:8:1"), "{name}");
    }
}

/// An error on a short line between two long lines is printed as it was
#[test]
fn long_line_without_a_label() {
    let dir = dir("without_a_label");
    let long = fill(100_000);
    let run = compile(&dir, "beside", &module(&format!("{long}\nx = y;\n{long}")), Colour::Off);
    let expected = [full("beside.va", 8, "x = y;", 5), closing("beside", 1)];
    assert_same(&messages(&dir, &run, 2000), &expected.concat(), "beside");
    refused(&run, "beside");
}

/// An error on the long line of an included file: the note names that file
#[test]
fn long_line_in_an_included_file() {
    let dir = dir("included");
    let bytes = 100_000;
    std::fs::write(dir.join("long.inc"), format!("{}\n", error_at_the_end(bytes))).unwrap();
    let run = compile(&dir, "includes", &module("`include \"long.inc\""), Colour::Off);
    let expected = [
        head(&format!("long.inc:1:{}", bytes - 1), NOT_FOUND),
        not_shown("long.inc", 1, bytes),
        closing("includes", 1),
    ];
    assert_same(&messages(&dir, &run, 2000), &expected.concat(), "included");
    refused(&run, "included");
}

/// 101 errors on one long line: each of the first 100 is its message, its place and the
/// note of the line, and the last one is a line, the short form, behind the line that
/// says that the further diagnostics are short
#[test]
fn errors_101_on_a_long_line() {
    let dir = dir("errors_101");
    let names: String = (0..101).map(|i| format!("u{i} = 1; ")).collect();
    let line = format!("{names}{}", fill(100_000 - names.len()));
    let run = compile(&dir, "many", &module(&line), Colour::Off);
    let found = messages(&dir, &run, 30_000);
    let mut expected = String::new();
    let mut column = 1;
    for i in 0..101 {
        let message = format!("'u{i}' was not found in the current scope");
        if i < 100 {
            expected.push_str(&head(&format!("many.va:7:{column}"), &message));
            expected.push_str(&not_shown("many.va", 7, 100_000));
        } else {
            expected.push_str(SHORT_FROM_HERE);
            expected.push_str(&format!("many.va:7:{column}: error: {message}\n"));
        }
        column += format!("u{i} = 1; ").len();
    }
    expected.push('\n');
    expected.push_str(&closing("many", 101));
    assert_same(&found, &expected, "101 errors");
    refused(&run, "101 errors");
}

/// With `TERM` set and `NO_COLOR` not, the messages in a file have no escape code: an
/// error with the line that closes it; a warning with the line that closes it and the
/// line "Finished building". They are the bytes that `NO_COLOR` gives.
#[test]
fn no_colour_in_a_file() {
    let dir = dir("colour_file");
    let run = compile(&dir, "error", &module("x = y;"), Colour::Terminal);
    let found = messages(&dir, &run, 2000);
    let expected = [full("error.va", 7, "x = y;", 5), closing("error", 1)];
    assert_same(&found.replace(ESCAPE, "<escape>"), &expected.concat(), "an error");
    refused(&run, "an error");

    let run = compile(&dir, "warning", &module("x = V(a, a);"), Colour::Terminal);
    let found = messages(&dir, &run, 2000);
    assert!(!found.contains(ESCAPE), "a warning: {}", found.replace(ESCAPE, "<escape>"));
    let heads = ["warning[", "warning: `warning.va` generated 1 warning", "Finished building"];
    for head in heads {
        assert!(found.lines().any(|line| line.starts_with(head)), "no line '{head}': {found}");
    }
    assert_eq!((run.status, run.library), (Some(0), true));
}

/// The same with the messages in a pipe
#[test]
fn no_colour_in_a_pipe() {
    let dir = dir("colour_pipe");
    let mut compiler = compiler(&dir, "error", &module("x = y;"), Colour::Terminal);
    let output = compiler.stderr(Stdio::piped()).output().unwrap();
    let found =
        String::from_utf8(output.stderr).unwrap().replace(&format!("{}/", dir.display()), "");
    let expected = [full("error.va", 7, "x = y;", 5), closing("error", 1)];
    assert_same(&found.replace(ESCAPE, "<escape>"), &expected.concat(), "an error");
    assert_eq!(output.status.code(), Some(65));

    let mut compiler = compiler_of_warning(&dir);
    let output = compiler.stderr(Stdio::piped()).output().unwrap();
    let found = String::from_utf8(output.stderr).unwrap();
    assert!(!found.contains(ESCAPE), "a warning: {}", found.replace(ESCAPE, "<escape>"));
    assert!(found.lines().any(|line| line.starts_with("Finished building")), "{found}");
    assert_eq!(output.status.code(), Some(0));
}

/// The compiler for a source with a warning, with `TERM` set and `NO_COLOR` not
fn compiler_of_warning(dir: &Path) -> Command {
    compiler(dir, "warning", &module("x = V(a, a);"), Colour::Terminal)
}

/// The list that the option `option` prints, with the standard output in a file or in a
/// pipe, with `TERM` set and `NO_COLOR` not
fn list(dir: &Path, option: &str, pipe: bool) -> String {
    let mut compiler = Command::new(env!("CARGO_BIN_EXE_openvaf-r"));
    compiler.arg(option).stderr(Stdio::null());
    Colour::Terminal.set(&mut compiler);
    if pipe {
        let output = compiler.stdout(Stdio::piped()).output().unwrap();
        assert_eq!(output.status.code(), Some(0), "{option}");
        return String::from_utf8(output.stdout).unwrap();
    }
    let file = dir.join(format!("{}.stdout", option.trim_start_matches('-')));
    let status = compiler.stdout(File::create(&file).unwrap()).status().unwrap();
    assert_eq!(status.code(), Some(0), "{option}");
    std::fs::read_to_string(file).unwrap()
}

/// The lists of the lints and of the targets, in a file and in a pipe, have no escape
/// code
#[test]
fn no_colour_in_the_lists() {
    let dir = dir("colour_lists");
    for (option, heads) in [
        ("--lints", &["ERRORS:", "WARNINGS:", "ALLOWED:"][..]),
        ("--supported-targets", &["TARGETS:"][..]),
    ] {
        for pipe in [false, true] {
            let found = list(&dir, option, pipe);
            let shown = found.replace(ESCAPE, "<escape>");
            assert!(!found.contains(ESCAPE), "{option}, pipe {pipe}: {shown}");
            for head in heads {
                assert!(found.lines().any(|line| line == *head), "{option}: no line {head}");
            }
            assert!(found.lines().count() > heads.len(), "{option}: {shown}");
        }
    }
}

/// With `NO_COLOR` set the messages are what they were, whether `TERM` is set or not
#[test]
fn with_no_color_as_before() {
    let dir = dir("no_color");
    for (name, colour) in [("off", Colour::Off), ("terminal_off", Colour::TerminalOff)] {
        let run = compile(&dir, name, &module("x = y;"), colour);
        let expected = [full(&format!("{name}.va"), 7, "x = y;", 5), closing(name, 1)];
        assert_same(&messages(&dir, &run, 2000), &expected.concat(), name);
        refused(&run, name);
    }
}

/// What `command` writes under the pseudo-terminal of `script` (util-linux), with what
/// `colour` says in its environment; `None` where `script` cannot be run
#[cfg(target_os = "linux")]
fn on_a_terminal(command: &str, colour: Colour) -> Option<String> {
    let mut script = Command::new("script");
    script.args(["-qec", command, "/dev/null"]).stdin(Stdio::null()).stderr(Stdio::null());
    colour.set(&mut script);
    let output = script.stdout(Stdio::piped()).output().ok()?;
    Some(String::from_utf8_lossy(&output.stdout).into_owned())
}

/// On a terminal the messages and the lists have their colours, as they had, where
/// `TERM` is set and `NO_COLOR` is not, and none where `NO_COLOR` is set. The terminal is
/// the pseudo-terminal of `script`; where that program is not at hand, the test says so
/// and checks nothing.
#[cfg(target_os = "linux")]
#[test]
fn colour_on_a_terminal() {
    let dir = dir("colour_terminal");
    let terminal = on_a_terminal("echo terminal", Colour::Off);
    if !terminal.is_some_and(|found| found.contains("terminal")) {
        eprintln!("colour_on_a_terminal: no pseudo-terminal of `script` here, nothing is checked");
        return;
    }
    std::fs::write(dir.join("error.va"), module("x = y;")).unwrap();
    let compiler = env!("CARGO_BIN_EXE_openvaf-r");
    let commands = [
        (format!("'{compiler}' -O 0 -o '{0}/error.osdi' '{0}/error.va'", dir.display()), NOT_FOUND),
        (format!("'{compiler}' --lints"), "ERRORS:"),
        (format!("'{compiler}' --supported-targets"), "TARGETS:"),
    ];
    for (command, text) in commands {
        for (colour, escapes) in [(Colour::Terminal, true), (Colour::TerminalOff, false)] {
            let found = on_a_terminal(&command, colour).unwrap();
            let shown = found.replace(ESCAPE, "<escape>");
            assert!(found.contains(text), "{command}: {shown}");
            assert_eq!(found.contains(ESCAPE), escapes, "{command}: {shown}");
        }
    }
}

/// Each stream decides for itself. Under the pseudo-terminal of `script`, with `TERM`
/// set and `NO_COLOR` not: the messages have their colours on the terminal while the
/// standard output goes to a file, and a list has them while the messages go to a file;
/// the messages in a file have no escape code while the standard output is the
/// terminal, and a list in a file has none while the messages go to the terminal.
#[cfg(target_os = "linux")]
#[test]
fn each_stream_decides_for_itself() {
    let dir = dir("colour_streams");
    let terminal = on_a_terminal("echo terminal", Colour::Off);
    if !terminal.is_some_and(|found| found.contains("terminal")) {
        eprintln!("each_stream_decides_for_itself: no pseudo-terminal of `script` here");
        return;
    }
    std::fs::write(dir.join("error.va"), module("x = y;")).unwrap();
    let compiler = env!("CARGO_BIN_EXE_openvaf-r");
    let compile = format!("'{compiler}' -O 0 -o '{0}/error.osdi' '{0}/error.va'", dir.display());
    let list = format!("'{compiler}' --lints");
    let file = dir.join("file");

    let on_the_terminal = [
        (format!("{compile} > '{}'", file.display()), NOT_FOUND),
        (format!("{list} 2> '{}'", file.display()), "ERRORS:"),
    ];
    for (command, text) in on_the_terminal {
        let found = on_a_terminal(&command, Colour::Terminal).unwrap();
        let shown = found.replace(ESCAPE, "<escape>");
        assert!(found.contains(text) && found.contains(ESCAPE), "{command}: {shown}");
    }

    let in_the_file = [
        (format!("{compile} 2> '{}'", file.display()), NOT_FOUND),
        (format!("{list} > '{}'", file.display()), "ERRORS:"),
    ];
    for (command, text) in in_the_file {
        on_a_terminal(&command, Colour::Terminal).unwrap();
        let found = std::fs::read_to_string(&file).unwrap();
        let shown = found.replace(ESCAPE, "<escape>");
        assert!(found.contains(text) && !found.contains(ESCAPE), "{command}: {shown}");
    }
}

/// The message of the error of a variable that is declared twice. Its report names the
/// second declaration first.
const DECLARED: &str = "error: 'c' was already declared in this scope";

/// A single long line between two lines that a diagnostic marks, whose report names the
/// later line first: the diagnostic is printed without the lines of the source
#[test]
fn long_line_between_two_labels_in_the_other_order() {
    let dir = dir("between_two_labels_other_order");
    let bytes = 100_000;
    let text = format!("module m;\nreal c;\n{}\nreal c;\nendmodule\n", fill(bytes));
    let run = compile(&dir, "other", &text, Colour::Off);
    let found = messages(&dir, &run, 2000);
    let lines: Vec<&str> = found.lines().collect();
    assert_eq!(lines[0], DECLARED, "{found}");
    assert!(lines[1].starts_with(" --> other.va:4:"), "{found}");
    let note = not_shown("other.va", 3, bytes);
    assert!(lines.contains(&note.trim_end()), "{found}");
    refused(&run, "other");
}

/// The messages of a variable that is declared in a file and again in a file that it
/// includes, or the other way round, two lines further down, with a line of `bytes`
/// bytes behind the first of the two declarations
fn two_files(test: &str, bytes: usize) -> [String; 2] {
    let dir = dir(test);
    let long = fill(bytes);
    std::fs::write(dir.join("below.inc"), "\n\nreal c;\n").unwrap();
    let text = format!("module m; real c;\n{long}\n`include \"below.inc\"\nendmodule\n");
    let below = compile(&dir, "below", &text, Colour::Off);
    refused(&below, "the second declaration is included");
    std::fs::write(dir.join("above.inc"), format!("real c;\n{long}\n")).unwrap();
    let text = "module m;\n`include \"above.inc\"\nreal c;\nendmodule\n";
    let above = compile(&dir, "above", text, Colour::Off);
    refused(&above, "the first declaration is included");
    [messages(&dir, &below, 2000), messages(&dir, &above, 2000)]
}

/// A line between two lines that a diagnostic marks is not shown where the two are lines
/// of different files: the diagnostic is printed as it was, which is as with a short
/// line in that place
#[test]
fn labels_in_two_files_beside_a_long_line() {
    let found = two_files("two_files_long", 100_000);
    let expected = two_files("two_files_short", 100);
    for (found, expected) in found.iter().zip(&expected) {
        assert_same(found, expected, "two files");
        assert_eq!(found.lines().next(), Some(DECLARED), "{found}");
        assert_eq!(found.matches("--> ").count(), 2, "{found}");
    }
}

/// The limit counts bytes, not characters: a line of 2,000 characters of three bytes
/// each, which has fewer characters than the limit and more bytes, is not shown, and the
/// note names its bytes
#[test]
fn the_limit_counts_bytes() {
    let dir = dir("bytes_not_characters");
    let wide = 2000;
    let line = format!("/*{}*/ x = y;", "\u{20ac}".repeat(wide));
    let bytes = line.len();
    assert_eq!(bytes, 3 * wide + 11);
    assert!(line.chars().count() < LIMIT && bytes >= 6000);
    let run = compile(&dir, "wide", &module(&line), Colour::Off);
    let expected = [
        head(&format!("wide.va:7:{}", wide + 10), NOT_FOUND),
        not_shown("wide.va", 7, bytes),
        closing("wide", 1),
    ];
    assert_same(&messages(&dir, &run, 2000), &expected.concat(), "three bytes each");
    refused(&run, "three bytes each");
}

/// A variable of the environment and its text, or `None` for a variable that is not set
type Variable = (&'static str, Option<&'static str>);

/// The environment of `compiler`: `TERM` names a terminal that has colours and neither
/// `NO_COLOR` nor `CLICOLOR_FORCE` is set, but for what `variables` say
fn set(compiler: &mut Command, variables: &[Variable]) {
    Colour::Terminal.set(compiler);
    for (name, text) in variables {
        match text {
            Some(text) => compiler.env(name, text),
            None => compiler.env_remove(name),
        };
    }
}

/// The messages of the error of `x = y;` in `error.va`, written into a pipe or into a
/// file, without the folder of the source, in the environment of [`set`]
fn error_with(dir: &Path, variables: &[Variable], pipe: bool) -> String {
    let mut compiler = compiler(dir, "error", &module("x = y;"), Colour::Terminal);
    set(&mut compiler, variables);
    let found = if pipe {
        let output = compiler.stderr(Stdio::piped()).output().unwrap();
        assert_eq!(output.status.code(), Some(65), "{variables:?}");
        String::from_utf8(output.stderr).unwrap()
    } else {
        let file = dir.join("error.stderr");
        let status = compiler.stderr(File::create(&file).unwrap()).status().unwrap();
        assert_eq!(status.code(), Some(65), "{variables:?}");
        std::fs::read_to_string(file).unwrap()
    };
    found.replace(&format!("{}/", dir.display()), "")
}

/// The messages of the error of `x = y;` in `error.va` without colours
fn plain_error() -> String {
    [full("error.va", 7, "x = y;", 5), closing("error", 1)].concat()
}

/// The command line of a shell that compiles `error.va` in `dir`, as [`error_with`] does
fn error_command(dir: &Path) -> String {
    let compiler = env!("CARGO_BIN_EXE_openvaf-r");
    format!("'{compiler}' -O 0 -o '{0}/error.osdi' '{0}/error.va'", dir.display())
}

/// The options that print a list, each with the first line of its list
const LISTS: [(&str, &str); 2] = [("--lints", "ERRORS:"), ("--supported-targets", "TARGETS:")];

/// The list that the option `option` prints into a pipe, in the environment of [`set`]
fn list_with(option: &str, variables: &[Variable]) -> String {
    let mut compiler = Command::new(env!("CARGO_BIN_EXE_openvaf-r"));
    compiler.arg(option).stderr(Stdio::null());
    set(&mut compiler, variables);
    let output = compiler.stdout(Stdio::piped()).output().unwrap();
    assert_eq!(output.status.code(), Some(0), "{option}, {variables:?}");
    String::from_utf8(output.stdout).unwrap()
}

/// `found` without its escape codes, each of which ends with its first `m`
fn without_escapes(found: &str) -> String {
    let mut text = String::new();
    let mut rest = found;
    while let Some(start) = rest.find(ESCAPE) {
        text.push_str(&rest[..start]);
        let code = &rest[start..];
        rest = &code[code.find('m').expect("the end of an escape code") + 1..];
    }
    text + rest
}

/// `found` with a text that can be read in the place of each byte that starts an escape
/// code
fn readable(found: &str) -> String {
    found.replace(ESCAPE, "<escape>")
}

/// What `command` writes on the pseudo-terminal of `script`, with `TERM` naming a
/// terminal that has colours and neither `NO_COLOR` nor `CLICOLOR_FORCE` set, but for
/// the variables that `command` sets in front of its program. The carriage return that
/// the terminal puts in front of each line feed is taken out. `None`, with a line that
/// says so, where there is no such terminal: another system, no `script`.
fn terminal_run(command: &str) -> Option<String> {
    #[cfg(target_os = "linux")]
    {
        let terminal = on_a_terminal("echo terminal", Colour::Off);
        if terminal.is_some_and(|found| found.contains("terminal")) {
            return Some(on_a_terminal(command, Colour::Terminal)?.replace("\r\n", "\n"));
        }
    }
    eprintln!("no pseudo-terminal of `script` here, not run on a terminal: {command}");
    None
}

/// `CLICOLOR_FORCE` asks for the colours where the stream is no terminal. Set to
/// anything but the empty text or `0`, it gives the messages in a pipe and in a file,
/// and the lists in a pipe, the escape codes that they have on a terminal, whatever
/// `TERM` says and also beside an empty `NO_COLOR`. Without their escape codes the
/// messages are the bytes that `NO_COLOR` gives.
#[test]
fn clicolor_force_gives_the_colours_of_a_terminal() {
    let dir = dir("colour_forced");
    let force = ("CLICOLOR_FORCE", Some("1"));

    let forced = error_with(&dir, &[force], true);
    assert!(forced.contains(ESCAPE), "a pipe has no escape code: {forced}");
    assert_same(&without_escapes(&forced), &plain_error(), "a pipe, without the escape codes");
    if let Some(terminal) = terminal_run(&error_command(&dir)) {
        let terminal = terminal.replace(&format!("{}/", dir.display()), "");
        assert_same(&readable(&forced), &readable(&terminal), "a pipe and the terminal");
    }
    let others: [(&str, &[Variable], bool); 5] = [
        ("a file", &[force], false),
        ("another text", &[("CLICOLOR_FORCE", Some("yes"))], true),
        ("TERM is dumb", &[force, ("TERM", Some("dumb"))], true),
        ("TERM is not set", &[force, ("TERM", None)], true),
        ("NO_COLOR is empty", &[force, ("NO_COLOR", Some(""))], true),
    ];
    for (what, variables, pipe) in others {
        assert_same(&readable(&error_with(&dir, variables, pipe)), &readable(&forced), what);
    }

    for (option, head) in LISTS {
        let forced = list_with(option, &[force]);
        assert!(forced.contains(ESCAPE), "{option} has no escape code: {forced}");
        assert!(without_escapes(&forced).lines().any(|line| line == head), "{option}: {forced}");
        let command = format!("'{}' {option}", env!("CARGO_BIN_EXE_openvaf-r"));
        if let Some(terminal) = terminal_run(&command) {
            assert_same(&readable(&forced), &readable(&terminal), option);
        }
    }
}

/// Of the messages `found` the lines that the compiler writes one by one: the line
/// "Finished building" without its time, and the lines `error:` of the driver for a link
/// that failed
fn single_lines(found: &str) -> Vec<String> {
    let mut lines = Vec::new();
    for line in found.lines() {
        let text = without_escapes(line);
        if text.starts_with("Finished building") {
            lines.push(line[..line.rfind(" in ").expect("the time")].to_owned());
        } else if text.starts_with("error: linking failed")
            || text.starts_with("error: failed to compile")
        {
            lines.push(line.to_owned());
        }
    }
    lines
}

/// The status of a compile of the source with a warning in `dir` and the
/// [`single_lines`] of its messages, which are written into a pipe or into a file, in
/// the environment of [`set`]
fn single_lines_with(dir: &Path, variables: &[Variable], pipe: bool) -> (Option<i32>, Vec<String>) {
    let mut compiler = compiler_of_warning(dir);
    set(&mut compiler, variables);
    let (status, found) = if pipe {
        let output = compiler.stderr(Stdio::piped()).output().unwrap();
        (output.status, String::from_utf8(output.stderr).unwrap())
    } else {
        let file = dir.join("warning.stderr");
        let status = compiler.stderr(File::create(&file).unwrap()).status().unwrap();
        (status, std::fs::read_to_string(file).unwrap())
    };
    (status.code(), single_lines(&found))
}

/// The lines that the compiler writes one by one have a stream of their own: the line
/// "Finished building", and the lines `error:` of a compile that makes no library (the
/// linker gets an input file that is not there, which `OPENVAF_LDFLAGS` names).
/// `CLICOLOR_FORCE` gives them, in a pipe and in a file, the escape codes that they have
/// on a terminal, also where `TERM` is `dumb` or is not set.
#[test]
fn clicolor_force_reaches_the_single_lines() {
    let dir = dir("colour_forced_lines");
    let force = ("CLICOLOR_FORCE", Some("1"));
    let missing = ("OPENVAF_LDFLAGS", Some("no_such_object_of_this_test.o"));
    let finished = ["Finished building warning.va".to_owned()];
    let failed = [
        "error: linking failed (see linker output for details)".to_owned(),
        format!("error: failed to compile {}/warning.va", dir.display()),
    ];
    let command = format!(
        "'{}' -O 0 -o '{1}/warning.osdi' '{1}/warning.va'",
        env!("CARGO_BIN_EXE_openvaf-r"),
        dir.display()
    );
    let cases: [(&str, &[Variable], i32, &[String], String); 2] = [
        ("a library", &[force], 0, &finished, command.clone()),
        (
            "a link that fails",
            &[force, missing],
            1,
            &failed,
            format!("{0}={1} {command}", missing.0, missing.1.unwrap()),
        ),
    ];
    let mut wrong = Vec::new();
    for (what, variables, status, expected, command) in cases {
        let (code, lines) = single_lines_with(&dir, variables, true);
        assert_eq!(code, Some(status), "{what}");
        let plain: Vec<String> = lines.iter().map(|line| without_escapes(line)).collect();
        assert_eq!(plain, expected, "{what}: the lines in a pipe, without the escape codes");
        if lines.iter().any(|line| !line.contains(ESCAPE)) {
            wrong.push(format!("{what}: a line in a pipe has no escape code: {lines:?}"));
        }
        if single_lines_with(&dir, variables, false) != (Some(status), lines.clone()) {
            wrong.push(format!("{what}: the lines in a file are not those in a pipe"));
        }
        if let Some(terminal) = terminal_run(&command).map(|found| single_lines(&found)) {
            if terminal != lines {
                wrong.push(format!("{what}: the terminal has {terminal:?}, a pipe {lines:?}"));
            }
        }
        for (term, text) in [("TERM is dumb", Some("dumb")), ("TERM is not set", None)] {
            let variables = [variables, &[("TERM", text)][..]].concat();
            let found = single_lines_with(&dir, &variables, true);
            if found != (Some(status), lines.clone()) {
                wrong.push(format!("{what}, {term}: a pipe has {found:?}"));
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// `NO_COLOR`, set and not empty, wins over `CLICOLOR_FORCE`: the messages in a pipe and
/// in a file are the bytes that `NO_COLOR` gives, and the lists in a pipe and the
/// messages on a terminal have no escape code
#[test]
fn no_color_wins_over_clicolor_force() {
    let dir = dir("colour_forced_off");
    let both = [("CLICOLOR_FORCE", Some("1")), ("NO_COLOR", Some("1"))];
    for (what, pipe) in [("a pipe", true), ("a file", false)] {
        assert_same(&readable(&error_with(&dir, &both, pipe)), &plain_error(), what);
    }
    for (option, head) in LISTS {
        let found = list_with(option, &both);
        assert!(!found.contains(ESCAPE), "{option}: {}", readable(&found));
        assert!(found.lines().any(|line| line == head), "{option}: {found}");
    }
    let command = format!("NO_COLOR=1 CLICOLOR_FORCE=1 {}", error_command(&dir));
    if let Some(found) = terminal_run(&command) {
        assert!(found.contains(NOT_FOUND), "a terminal: {found}");
        assert!(!found.contains(ESCAPE), "a terminal: {}", readable(&found));
    }
}

/// `CLICOLOR_FORCE` that is `0` or empty asks for nothing: the messages in a pipe and in
/// a file are the bytes that `NO_COLOR` gives and the lists in a pipe have no escape
/// code, and on a terminal the messages keep their colours
#[test]
fn clicolor_force_that_is_0_or_empty_asks_for_nothing() {
    let dir = dir("colour_not_forced");
    for text in ["0", ""] {
        let variables = [("CLICOLOR_FORCE", Some(text))];
        for (what, pipe) in [("a pipe", true), ("a file", false)] {
            let what = format!("CLICOLOR_FORCE is '{text}', {what}");
            assert_same(&readable(&error_with(&dir, &variables, pipe)), &plain_error(), &what);
        }
        for (option, head) in LISTS {
            let found = list_with(option, &variables);
            assert!(!found.contains(ESCAPE), "'{text}', {option}: {}", readable(&found));
            assert!(found.lines().any(|line| line == head), "'{text}', {option}: {found}");
        }
        let command = format!("CLICOLOR_FORCE={text} {}", error_command(&dir));
        if let Some(found) = terminal_run(&command) {
            assert!(found.contains(NOT_FOUND), "'{text}', a terminal: {found}");
            assert!(found.contains(ESCAPE), "'{text}', a terminal has no escape code: {found}");
        }
    }
}

/// The list of the targets asks its own stream, the standard output, as the list of the
/// lints does. Under the pseudo-terminal of `script`, with `TERM` set and `NO_COLOR`
/// not: it has its colours on the terminal while the messages go to a file, and in a
/// file it has no escape code while the messages go to the terminal.
#[test]
fn the_list_of_the_targets_asks_the_standard_output() {
    let dir = dir("colour_targets");
    let list = format!("'{}' --supported-targets", env!("CARGO_BIN_EXE_openvaf-r"));
    let file = dir.join("file");

    let Some(found) = terminal_run(&format!("{list} 2> '{}'", file.display())) else {
        return;
    };
    assert!(found.contains("TARGETS:"), "on the terminal: {found}");
    assert!(found.contains(ESCAPE), "on the terminal, no escape code: {found}");

    let Some(_) = terminal_run(&format!("{list} > '{}'", file.display())) else {
        return;
    };
    let found = std::fs::read_to_string(&file).unwrap();
    assert!(found.contains("TARGETS:"), "in the file: {found}");
    assert!(!found.contains(ESCAPE), "in the file: {}", readable(&found));
}
