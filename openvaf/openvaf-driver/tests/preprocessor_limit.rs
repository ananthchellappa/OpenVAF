//! Conditionals, calls of macros and the parentheses and signs of the time of a
//! `` `default_transition `` that stand in one another up to 10,000 levels deep are read,
//! and a source that nests them deeper is refused with one error. The limit is that of
//! the compiler, as the limit of the nesting of expressions and statements is
//! (`nesting_limit.rs`).
//!
//! A level is a conditional of a text that is read (`` `ifdef `` or `` `ifndef `` up to
//! its `` `endif ``), the call of a macro that is being read or expanded (a call among
//! its arguments or in the text of the macro is the next level), and a parenthesis or a
//! sign of the time of a `` `default_transition ``. They count together along the text:
//! 5,000 calls in one another inside of 5,000 conditionals are 10,000 levels. The
//! conditionals of a part that is skipped are no levels: they are read for their
//! `` `endif `` one after the other, however deep they stand in one another.
//!
//! The preprocessor reads each of them by functions that call themselves once for each
//! level. Without a limit 130,000 `` `ifndef `` in one another, 130,000 calls of a macro
//! in the argument of the call before, a million pairs of parentheses or three million
//! signs of a `` `default_transition `` filled the stack, and the compiler was stopped by
//! the system (debug build). So did 700,000 `` `elsif `` of one conditional, which are no
//! nesting: they are read one after the other now, however many there are.
//!
//! The compiler is run as a process of its own: where the system stops it, that is a
//! status here and not the end of the tests. It writes no core file. Its messages go to a
//! file that is read in pieces: a line of the source that an error marks can be as long
//! as the text.
//!
//! The deep conditionals and calls here need an address space of 4 GiB, or no limit of it
//! (`ulimit -v`): under a smaller limit the compiler does not take its large stack, and
//! some thousand of them overflow the stack that it has. A test that runs the compiler
//! under such a limit sets the limit of that stack as well (`ulimit -s`): it does not rely
//! on the one that the tests are run under.

use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Instant;

/// The levels that may be open at one place
const LIMIT: usize = 10_000;

const CONDITIONALS: &str = "conditionals";
const MACRO_CALLS: &str = "macro calls";
const PARENTHESES: &str = "the parentheses of `default_transition";
const SIGNS: &str = "the signs of `default_transition";
const PARENTHESES_AND_SIGNS: &str = "the parentheses and signs of `default_transition";

/// The error of a source that nests `what` too deep
fn too_deep(what: &[&str]) -> String {
    format!("error: {} are nested more than 10000 levels deep", what.join(" and "))
}

/// The last line of the messages of a source with `errors` errors
fn not_compiled(errors: usize) -> String {
    format!("error: could not compile `x.va` due to {errors} previous errors")
}

fn dir() -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("preprocessor_limit");
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// How the compiler is run
#[derive(Clone, Copy)]
struct Run {
    args: &'static [&'static str],
    /// The number of threads that generate code (`RAYON_NUM_THREADS`)
    workers: u32,
    /// The limit of the address space in kilobytes (`ulimit -v`); on Unix only
    address_space: Option<u64>,
    /// The limit of the stack of the first thread of the compiler in kilobytes
    /// (`ulimit -s`); on Unix only. `None`: the limit that the tests are run under.
    stack: Option<u64>,
}

const DEFAULT: Run = Run { args: &[], workers: 2, address_space: None, stack: None };
const HIDDEN_STATE: Run = Run { args: &["-s"], ..DEFAULT };
const NOT_OPTIMISED: Run = Run { args: &["-O", "0"], ..DEFAULT };
const DRY_RUN: Run = Run { args: &["--dry-run"], ..DEFAULT };
const EXPANSION: Run = Run { args: &["--print-expansion"], ..DEFAULT };

/// Under this limit of the address space the compile has no thread with a large stack:
/// it runs on the first thread of the compiler, whose stack is that of the caller. Here
/// that stack is 8 megabytes, the default of a shell on Linux, whatever the limit is that
/// the tests are run under.
#[cfg(unix)]
const BELOW_4_GIB: Run = Run { address_space: Some(3_500_000), stack: Some(8192), ..DEFAULT };

/// The command of the compiler under the limits of `run`. No core file is written where
/// the system stops the compiler. A limit of the stack that cannot be set (it is above
/// the hard limit) ends the command with the status 96 and the message of the shell.
#[cfg(unix)]
fn compiler(run: Run) -> Command {
    let stack = run.stack.map_or(String::new(), |kb| format!("ulimit -s {kb} || exit 96; "));
    let address_space = run.address_space.map_or(String::new(), |kb| format!("ulimit -v {kb}; "));
    let mut compiler = Command::new("sh");
    compiler.arg("-c").arg(format!("ulimit -c 0; {stack}{address_space}exec \"$@\"")).arg("sh");
    compiler.arg(env!("CARGO_BIN_EXE_openvaf-r"));
    compiler
}

#[cfg(not(unix))]
fn compiler(run: Run) -> Command {
    assert!(run.address_space.is_none(), "the address space is limited on Unix only");
    assert!(run.stack.is_none(), "the stack is limited on Unix only");
    Command::new(env!("CARGO_BIN_EXE_openvaf-r"))
}

/// What the compiler did with a source
struct Outcome {
    /// `None`: the system stopped the compiler
    code: Option<i32>,
    /// How it ended, in words
    status: String,
    /// The library, where one was written
    library: Option<Vec<u8>>,
    /// The first 160 characters of each line of the messages that begins with `error` or
    /// `warning`, without colours
    messages: Vec<String>,
    /// The first 2,000 bytes of the messages
    head: String,
}

/// The lines of the messages in `file` that begin with `error` or `warning`, cut to 160
/// characters, and the first 2,000 bytes of the file. It is read in pieces of 64
/// kilobytes.
fn messages(file: &Path) -> (Vec<String>, String) {
    let mut file = File::open(file).unwrap();
    let mut messages = Vec::new();
    let mut head = Vec::new();
    let mut piece = vec![0; 1 << 16];
    // the beginning of the line that is read, and whether more of it is kept
    let (mut line, mut keep): (Vec<u8>, bool) = (Vec::new(), true);
    loop {
        let len = file.read(&mut piece).unwrap();
        if len == 0 {
            break;
        }
        if head.len() < 2000 {
            head.extend_from_slice(&piece[..len.min(2000 - head.len())]);
        }
        for &byte in &piece[..len] {
            if byte == b'\n' {
                if line.starts_with(b"error") || line.starts_with(b"warning") {
                    messages.push(String::from_utf8_lossy(&line).into_owned());
                }
                line.clear();
                keep = true;
            } else if keep {
                line.push(byte);
                keep = line.len() < 160;
            }
        }
    }
    (messages, String::from_utf8_lossy(&head).into_owned())
}

/// Runs the compiler on the first of `files`, each a name and a text, in a folder of
/// their own, which is removed. The library is `m.osdi` there: the bytes of a library
/// have the name of its file, and not that of its folder.
fn compile_files(name: &str, files: &[(&str, &str)], run: Run) -> Outcome {
    let (outcome, messages) = compile_to_file(name, files, run);
    let _ = std::fs::remove_dir_all(messages.parent().unwrap());
    outcome
}

/// As [`compile_files`]; the folder stays, and the file of the messages in it is returned
fn compile_to_file(name: &str, files: &[(&str, &str)], run: Run) -> (Outcome, PathBuf) {
    let dir = dir().join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    for (file, text) in files {
        std::fs::write(dir.join(file), text).unwrap();
    }
    let lib = dir.join("m.osdi");
    let stderr = dir.join("stderr");

    let mut compiler = compiler(run);
    compiler.args(run.args).arg("-o").arg(&lib).arg(dir.join(files[0].0));
    compiler.env("NO_COLOR", "1").env("RAYON_NUM_THREADS", run.workers.to_string());
    let start = Instant::now();
    let status =
        compiler.stdout(Stdio::null()).stderr(File::create(&stderr).unwrap()).status().unwrap();
    eprintln!("{name}: {status} after {:.1} s", start.elapsed().as_secs_f64());

    let library = std::fs::read(&lib).ok();
    let (messages, head) = messages(&stderr);
    let outcome =
        Outcome { code: status.code(), status: status.to_string(), library, messages, head };
    (outcome, stderr)
}

/// Runs the compiler on `text`
fn compile(name: &str, text: &str, run: Run) -> Outcome {
    compile_files(name, &[("x.va", text)], run)
}

/// The compiler ended with status 0 and without an error or a warning, and has written
/// the library, which is returned
fn compiled(name: &str, found: Outcome) -> Vec<u8> {
    assert_eq!(found.code, Some(0), "{name}: {}: {}", found.status, found.head);
    assert_eq!(found.messages, [""; 0], "{name}");
    found.library.unwrap_or_else(|| panic!("{name}: no library: {}", found.head))
}

/// `text` compiles to the library `expected`
fn compiles_to(name: &str, text: &str, run: Run, expected: &[u8]) {
    let library = compiled(name, compile(name, text, run));
    assert!(library == expected, "{name}: another library than that of the text without nesting");
}

/// The compiler ended with status 65, has written no library, and its errors and
/// warnings are `expected`, of which each is the beginning of a line, and the line that
/// counts the errors
fn refused(name: &str, found: &Outcome, expected: &[String]) {
    assert_eq!(found.code, Some(65), "{name}: {}: {}", found.status, found.head);
    assert!(found.library.is_none(), "{name}: a library was written");
    let errors = expected.iter().filter(|message| message.starts_with("error")).count();
    let last = not_compiled(errors);
    let expected: Vec<&str> = expected.iter().map(String::as_str).chain([last.as_str()]).collect();
    assert_eq!(found.messages.len(), expected.len(), "{name}: {:?}", found.messages);
    for (found, expected) in found.messages.iter().zip(expected) {
        assert!(found.starts_with(expected), "{name}: {found}");
    }
}

/// `text` is refused with the one error of `what` that is nested too deep
fn is_too_deep(name: &str, text: &str, run: Run, what: &[&str]) {
    refused(name, &compile(name, text, run), &[too_deep(what)]);
}

const HEAD: &str = "`include \"disciplines.vams\"\n";
const STATEMENT: &str = "x = V(a, b);\n";
const DEFINED: &str = "`define DEFINED_A\n";
const ID: &str = "`define ID(x) x\n";

/// The module `m(a, b)` whose analog block is `body`, with `front` in front of the file
fn source(front: &str, body: &str) -> String {
    format!(
        "{front}{HEAD}module m(a, b);\ninout a, b;\nelectrical a, b;\nparameter real p = 1.0;\n\
         real x;\nanalog begin\n{body}I(a, b) <+ x;\nend\nendmodule\n"
    )
}

/// The source that every text here stands for: nothing is nested in it
fn flat() -> String {
    source("", STATEMENT)
}

/// The library of [`flat`]
fn flat_library(name: &str, run: Run) -> Vec<u8> {
    compiled(name, compile(name, &flat(), run))
}

/// How a conditional begins whose text is read
#[derive(Clone, Copy, Debug)]
enum Conditional {
    /// `` `ifndef `` of a macro that is not defined
    Ifndef,
    /// `` `ifdef `` of a macro that is defined
    Ifdef,
    /// `` `ifdef `` of a macro that is not defined, and its `` `else ``
    Else,
    /// `` `ifdef `` of a macro that is not defined, and an `` `elsif `` of one that is
    Elsif,
}

use Conditional::*;

impl Conditional {
    fn open(self) -> &'static str {
        match self {
            Ifndef => "`ifndef NOT_DEFINED_A\n",
            Ifdef => "`ifdef DEFINED_A\n",
            Else => "`ifdef NOT_DEFINED_A\n`else\n",
            Elsif => "`ifdef NOT_DEFINED_A\n`elsif DEFINED_A\n",
        }
    }
}

/// `count` conditionals in one another around `text`, each begun with `open`
fn conditionals(open: &str, count: usize, text: &str) -> String {
    format!("{}{text}{}", open.repeat(count), "`endif\n".repeat(count))
}

/// `count` conditionals in one another in a part that is skipped; the statement follows
/// them
fn skipped(count: usize) -> String {
    format!("{}{STATEMENT}", conditionals("`ifdef NOT_DEFINED_A\n", count, "x = 2.0;\n"))
}

/// `count` calls of the macro `ID` in one another around `value`, each the argument of
/// the one before
fn calls(count: usize, value: &str) -> String {
    format!("{}{value}{}", "`ID(".repeat(count), ")".repeat(count))
}

/// The macros `M1` to `M<count>`: the text of `M1` is `text`, that of each other one is
/// the call of the one before. The call of `M<count>` is `count` calls in one another.
fn chain(count: usize, text: &str) -> String {
    let mut macros = format!("`define M1 {text}\n");
    for k in 2..=count {
        macros.push_str(&format!("`define M{k} `M{}\n", k - 1));
    }
    macros
}

/// The same with an argument that each macro passes on
fn chain_with_argument(count: usize) -> String {
    let mut macros = "`define M1(v) v\n".to_owned();
    for k in 2..=count {
        macros.push_str(&format!("`define M{k}(v) `M{}(v)\n", k - 1));
    }
    macros
}

/// A `` `default_transition `` with the time `time`, in front of the file
fn default_transition(time: &str) -> String {
    format!("`default_transition {time}\n")
}

/// `count` pairs of parentheses around `1`
fn parentheses(count: usize) -> String {
    format!("{}1{}", "(".repeat(count), ")".repeat(count))
}

/// `count` levels around `1`: a sign and a parenthesis in turn
fn signs_and_parentheses(count: usize) -> String {
    format!("{}{}1{}", "+(".repeat(count / 2), "+".repeat(count % 2), ")".repeat(count / 2))
}

/// One conditional with `count` `` `elsif `` of macros that are not defined, and its
/// `` `else ``, which is read
fn elsif_chain(count: usize) -> String {
    let mut text = "`ifdef NOT_DEFINED_A\nx = 0.0;\n".to_owned();
    for k in 0..count {
        text.push_str(&format!("`elsif NOT_DEFINED_B{k}\nx = {k}.0;\n"));
    }
    text.push_str("`else\n");
    text.push_str(STATEMENT);
    text.push_str("`endif\n");
    text
}

/// The same without an `` `else ``: the last `` `elsif `` is that of a macro that is
/// defined
fn elsif_chain_to_the_last(count: usize) -> String {
    let mut text = "`ifdef NOT_DEFINED_A\nx = 0.0;\n".to_owned();
    for k in 1..count {
        text.push_str(&format!("`elsif NOT_DEFINED_B{k}\nx = {k}.0;\n"));
    }
    text.push_str("`elsif DEFINED_A\n");
    text.push_str(STATEMENT);
    text.push_str("`endif\n");
    text
}

#[test]
fn conditionals_nested_to_the_limit() {
    let flat = flat_library("conditionals_flat", DEFAULT);
    for form in [Ifndef, Ifdef, Else, Elsif] {
        let text = |count| source(DEFINED, &conditionals(form.open(), count, STATEMENT));
        let name = format!("conditionals_{form:?}");
        compiles_to(&format!("{name}_at"), &text(LIMIT), DEFAULT, &flat);
        is_too_deep(&format!("{name}_over"), &text(LIMIT + 1), DEFAULT, &[CONDITIONALS]);
    }
}

/// The conditionals of a part that is skipped are no levels. They are read for their
/// `` `endif `` one after the other and took none of the stack before there was a limit:
/// 100,000 of them in one another compile, as they did, to the library of the text
/// without them.
#[test]
fn conditionals_of_a_skipped_part_are_no_levels() {
    const FAR: usize = 100_000;
    let flat = flat_library("skipped_flat", DEFAULT);
    // conditionals in one another whose text is not read: of a macro that is not defined,
    // of one that is, and each with an `elsif and an `else of its own
    let not_defined = conditionals("`ifdef NOT_DEFINED_A\n", FAR, "x = 2.0;\n");
    let defined = conditionals("`ifdef DEFINED_A\n", FAR, "x = 2.0;\n");
    let open = "`ifdef DEFINED_A\nx = 3.0;\n`elsif DEFINED_A\nx = 4.0;\n`else\n";
    let with_else = conditionals(open, FAR, "x = 2.0;\n");

    // in the first part of a conditional
    compiles_to("skipped_at", &source("", &skipped(LIMIT)), DEFAULT, &flat);
    compiles_to("skipped_over", &source("", &skipped(LIMIT + 1)), DEFAULT, &flat);
    compiles_to("skipped_far", &source("", &skipped(FAR)), DEFAULT, &flat);
    // in the `else part, behind the part that was read
    let text = format!("`ifndef NOT_DEFINED_A\n{STATEMENT}`else\n{defined}`endif\n");
    compiles_to("skipped_else", &source(DEFINED, &text), DEFAULT, &flat);
    // in front of the `elsif part that is read, behind it, and in the `else part
    let text = format!(
        "`ifdef NOT_DEFINED_A\n{not_defined}`elsif DEFINED_A\n{STATEMENT}`elsif DEFINED_A\n\
         {defined}`else\n{with_else}`endif\n"
    );
    compiles_to("skipped_elsif", &source(DEFINED, &text), DEFAULT, &flat);

    // In the innermost of as many conditionals as there may be: the conditional whose
    // first part is skipped is level 10,000, and those in that part are none. One more
    // conditional around them, and it is level 10,001.
    let text = |read: usize| source("", &conditionals(Ifndef.open(), read, &skipped(FAR)));
    compiles_to("skipped_in_9999", &text(LIMIT - 1), DEFAULT, &flat);
    is_too_deep("skipped_in_10000", &text(LIMIT), DEFAULT, &[CONDITIONALS]);

    // Parts that are read and parts that are skipped in turn. Each of 9,999 conditionals
    // in one another has a first part that is skipped, with 20 conditionals in one
    // another, and the next one is in its `else part.
    let part = conditionals("`ifdef DEFINED_A\n", 20, "x = 2.0;\n");
    let open = format!("`ifdef NOT_DEFINED_A\n{part}`else\n");
    let text = source(DEFINED, &conditionals(&open, LIMIT - 1, STATEMENT));
    compiles_to("skipped_in_turn_first", &text, DEFAULT, &flat);
    // the same with the part that is skipped behind the one that is read
    let close = format!("`else\n{part}`endif\n");
    let body = format!("{}{STATEMENT}{}", Ifndef.open().repeat(LIMIT - 1), close.repeat(LIMIT - 1));
    compiles_to("skipped_in_turn_else", &source(DEFINED, &body), DEFAULT, &flat);
}

/// A million conditionals in one another in a part that is skipped
#[test]
fn a_million_conditionals_of_a_skipped_part() {
    if stdx::skip_slow_tests() {
        return;
    }
    let flat = flat_library("skipped_million_flat", DEFAULT);
    compiles_to("skipped_million", &source("", &skipped(1_000_000)), DEFAULT, &flat);
    let inner = conditionals("`ifdef DEFINED_A\n", 1_000_000, "x = 2.0;\n");
    let text = format!("`ifndef NOT_DEFINED_A\n{STATEMENT}`else\n{inner}`endif\n");
    compiles_to("skipped_million_else", &source(DEFINED, &text), DEFAULT, &flat);
    // inside of as many conditionals as may be read
    let text = source("", &conditionals(Ifndef.open(), LIMIT - 1, &skipped(1_000_000)));
    compiles_to("skipped_million_in_9999", &text, DEFAULT, &flat);
}

#[test]
fn macro_calls_nested_to_the_limit() {
    let flat = flat_library("calls_flat", DEFAULT);
    // a call in the argument of a call
    let text = |count| source(ID, &format!("x = {};\n", calls(count, "V(a, b)")));
    compiles_to("calls_at", &text(LIMIT), DEFAULT, &flat);
    is_too_deep("calls_over", &text(LIMIT + 1), DEFAULT, &[MACRO_CALLS]);
    // a call in the text of a macro
    let text = |count| source(&chain(count, "V(a, b)"), &format!("x = `M{count};\n"));
    compiles_to("chain_at", &text(LIMIT), DEFAULT, &flat);
    is_too_deep("chain_over", &text(LIMIT + 1), DEFAULT, &[MACRO_CALLS]);
    // the same with an argument
    let text = |count| source(&chain_with_argument(count), &format!("x = `M{count}(V(a, b));\n"));
    compiles_to("chain_argument_at", &text(LIMIT), DEFAULT, &flat);
    is_too_deep("chain_argument_over", &text(LIMIT + 1), DEFAULT, &[MACRO_CALLS]);
}

/// The text of one macro with calls in one another. Where the macro is called, its call
/// is a level around them. Where it is not, its text is read all the same.
#[test]
fn macro_calls_nested_to_the_limit_in_the_text_of_a_macro() {
    let flat = flat_library("define_flat", DEFAULT);
    let deep = |count| format!("{ID}`define DEEP {}\n", calls(count, "V(a, b)"));
    let called = |count| source(&deep(count), "x = `DEEP;\n");
    compiles_to("define_called_at", &called(LIMIT - 1), DEFAULT, &flat);
    is_too_deep("define_called_over", &called(LIMIT), DEFAULT, &[MACRO_CALLS]);
    let not_called = |count| source(&deep(count), STATEMENT);
    compiles_to("define_at", &not_called(LIMIT), DEFAULT, &flat);
    is_too_deep("define_over", &not_called(LIMIT + 1), DEFAULT, &[MACRO_CALLS]);
}

#[test]
fn default_transition_nested_to_the_limit() {
    let flat = flat_library("transition_flat", DEFAULT);
    let text = |time: &str| source(&default_transition(time), STATEMENT);
    let forms: [(&str, fn(usize) -> String, &str); 4] = [
        ("parentheses", parentheses, PARENTHESES),
        ("plus", |count| format!("{}1", "+ ".repeat(count)), SIGNS),
        // an even number of them: a time is not negative
        ("minus", |count| format!("{}1", "- ".repeat(2 * (count / 2))), SIGNS),
        ("both", signs_and_parentheses, PARENTHESES_AND_SIGNS),
    ];
    for (name, time, what) in forms {
        compiles_to(&format!("transition_{name}_at"), &text(&time(LIMIT)), DEFAULT, &flat);
        let over = text(&time(LIMIT + 2));
        is_too_deep(&format!("transition_{name}_over"), &over, DEFAULT, &[what]);
    }
    let over = text(&parentheses(LIMIT + 1));
    is_too_deep("transition_parentheses_one_over", &over, DEFAULT, &[PARENTHESES]);
    let over = text(&format!("{}1", "+ ".repeat(LIMIT + 1)));
    is_too_deep("transition_plus_one_over", &over, DEFAULT, &[SIGNS]);
    is_too_deep(
        "transition_both_one_over",
        &text(&signs_and_parentheses(LIMIT + 1)),
        DEFAULT,
        &[PARENTHESES_AND_SIGNS],
    );
}

/// The error names what is open where the limit is passed, and nothing else: signs alone
/// are signs, parentheses alone are parentheses
#[test]
fn the_error_names_what_is_nested() {
    let text = |time: &str| source(&default_transition(time), STATEMENT);
    let signs = |sign: &str, count: usize| format!("{}1", sign.repeat(count));
    is_too_deep("names_plus", &text(&signs("+ ", LIMIT + 1)), DEFAULT, &[SIGNS]);
    is_too_deep("names_minus", &text(&signs("-", LIMIT + 1)), DEFAULT, &[SIGNS]);
    is_too_deep("names_plus_minus", &text(&signs("+-", LIMIT / 2 + 1)), DEFAULT, &[SIGNS]);
    is_too_deep("names_parentheses", &text(&parentheses(LIMIT + 1)), DEFAULT, &[PARENTHESES]);
    // a parenthesis behind 10,000 signs, a sign behind 10,000 parentheses, the two in turn
    let time = format!("{}(1)", "+ ".repeat(LIMIT));
    is_too_deep("names_signs_parenthesis", &text(&time), DEFAULT, &[PARENTHESES_AND_SIGNS]);
    let time = format!("{}-1{}", "(".repeat(LIMIT), ")".repeat(LIMIT));
    is_too_deep("names_parentheses_sign", &text(&time), DEFAULT, &[PARENTHESES_AND_SIGNS]);
    let time = signs_and_parentheses(LIMIT + 1);
    is_too_deep("names_in_turn", &text(&time), DEFAULT, &[PARENTHESES_AND_SIGNS]);
    // the signs of an operand that is closed are not open: 10,001 parentheses behind them
    let time = format!("{} + {}", signs("+ ", LIMIT), parentheses(LIMIT + 1));
    is_too_deep("names_parentheses_behind_signs", &text(&time), DEFAULT, &[PARENTHESES]);

    // inside of conditionals
    let text = |time: &str| {
        let directive = conditionals(Ifndef.open(), 5000, &default_transition(time));
        source(&directive, STATEMENT)
    };
    is_too_deep("names_in_plus", &text(&signs("+ ", 5001)), DEFAULT, &[CONDITIONALS, SIGNS]);
    let time = parentheses(5001);
    is_too_deep("names_in_parentheses", &text(&time), DEFAULT, &[CONDITIONALS, PARENTHESES]);
    let time = signs_and_parentheses(5001);
    is_too_deep("names_in_turn_in", &text(&time), DEFAULT, &[CONDITIONALS, PARENTHESES_AND_SIGNS]);

    // the whole line of the message
    let lines = message("names_line", &source(&default_transition(&signs("+", LIMIT + 1)), ""));
    assert_eq!(
        lines[0],
        "error: the signs of `default_transition are nested more than 10000 levels deep"
    );
    let lines = message(
        "names_line_parentheses",
        &source(&default_transition(&parentheses(LIMIT + 1)), ""),
    );
    assert_eq!(
        lines[0],
        "error: the parentheses of `default_transition are nested more than 10000 levels deep"
    );
}

/// The levels count together along the text: conditionals, in them calls in one
/// another, in the text of the innermost macro calls again; conditionals around a
/// `` `default_transition ``; a file that is included inside of conditionals
#[test]
fn levels_of_different_kinds_count_together() {
    let flat = flat_library("mixed_flat", DEFAULT);
    let both = [CONDITIONALS, MACRO_CALLS];

    // conditionals, in them calls in the arguments of calls
    let text = |open: &str, conditions, count| {
        let body = format!("x = {};\n", calls(count, "V(a, b)"));
        source(&format!("{DEFINED}{ID}"), &conditionals(open, conditions, &body))
    };
    for (conditions, count) in [(5000, 5000), (9999, 1), (1, 9999)] {
        let name = format!("mixed_calls_{conditions}_{count}");
        compiles_to(&format!("{name}_at"), &text(Ifndef.open(), conditions, count), DEFAULT, &flat);
        let over = text(Ifndef.open(), conditions, count + 1);
        is_too_deep(&format!("{name}_over"), &over, DEFAULT, &both);
    }
    // one call inside of as many conditionals as there may be
    is_too_deep("mixed_calls_10000_1", &text(Ifndef.open(), LIMIT, 1), DEFAULT, &both);
    for form in [Else, Elsif] {
        let name = format!("mixed_calls_{form:?}");
        compiles_to(&format!("{name}_at"), &text(form.open(), 5000, 5000), DEFAULT, &flat);
        is_too_deep(&format!("{name}_over"), &text(form.open(), 5000, 5001), DEFAULT, &both);
    }

    // conditionals, in them a chain of macros, in the text of the last calls in arguments
    let text = |conditions, macros, count| {
        let front = format!("{ID}{}", chain(macros, &calls(count, "V(a, b)")));
        source(&front, &conditionals(Ifndef.open(), conditions, &format!("x = `M{macros};\n")))
    };
    compiles_to("mixed_chain_at", &text(3000, 3000, 4000), DEFAULT, &flat);
    is_too_deep("mixed_chain_over", &text(3000, 3000, 4001), DEFAULT, &both);
    is_too_deep("mixed_chain_over_macros", &text(3000, 3001, 4000), DEFAULT, &both);
    is_too_deep("mixed_chain_over_conditions", &text(3001, 3000, 4000), DEFAULT, &both);

    // conditionals around a `default_transition: its parentheses, and calls in its time
    let text = |conditions, time: &str| {
        let directive = conditionals(Ifndef.open(), conditions, &default_transition(time));
        source(&format!("{ID}{directive}"), STATEMENT)
    };
    compiles_to("mixed_transition_at", &text(5000, &parentheses(5000)), DEFAULT, &flat);
    let over = text(5000, &parentheses(5001));
    is_too_deep("mixed_transition_over", &over, DEFAULT, &[CONDITIONALS, PARENTHESES]);
    compiles_to("mixed_transition_calls_at", &text(5000, &calls(5000, "1")), DEFAULT, &flat);
    is_too_deep("mixed_transition_calls_over", &text(5000, &calls(5001, "1")), DEFAULT, &both);
    // the calls are closed where the time is worked out: its parentheses count from the
    // conditionals on
    let time = format!("{} + {}", calls(5000, "1"), parentheses(5000));
    compiles_to("mixed_transition_calls_then_parentheses", &text(5000, &time), DEFAULT, &flat);

    // conditionals, in them a file with conditionals and calls
    let included = |conditions, count| {
        let body = format!("x = {};\n", calls(count, "V(a, b)"));
        conditionals(Ifndef.open(), conditions, &body)
    };
    let text = source(ID, &conditionals(Ifndef.open(), 3000, "`include \"inc.va\"\n"));
    let (at, over) = (included(3000, 4000), included(3000, 4001));
    let files = [("x.va", text.as_str()), ("inc.va", at.as_str())];
    let library = compiled("mixed_include_at", compile_files("mixed_include_at", &files, DEFAULT));
    assert!(library == flat, "mixed_include_at");
    let files = [("x.va", text.as_str()), ("inc.va", over.as_str())];
    let found = compile_files("mixed_include_over", &files, DEFAULT);
    refused("mixed_include_over", &found, &[too_deep(&both)]);
}

/// A level that is closed does not count: twice 6,000 levels one after the other, and
/// 20,000 conditionals and calls in a row. These compiled before the limit as well.
#[test]
fn levels_that_are_closed_do_not_count() {
    // the library of a text without nesting that has as many statements
    let statements = |name: &str, count: usize| {
        compiled(name, compile(name, &source("", &STATEMENT.repeat(count)), DEFAULT))
    };
    let deep = conditionals(Ifndef.open(), 6000, STATEMENT);
    let in_calls = format!("x = {};\n", calls(6000, "V(a, b)"));
    let skipped = conditionals("`ifdef NOT_DEFINED_A\n", 6000, "x = 2.0;\n");
    let front = format!("{ID}{}", chain(6000, "V(a, b)"));
    let body =
        format!("{deep}{deep}{in_calls}{in_calls}{skipped}{skipped}x = `M6000;\nx = `M6000;\n");
    let expected = statements("closed_twice_flat", 6);
    compiles_to("closed_twice", &source(&front, &body), DEFAULT, &expected);

    let row = format!(
        "{}{}{STATEMENT}",
        "`ifndef NOT_DEFINED_A\n`endif\n".repeat(20_000),
        "x = `ID(V(a, b));\n".repeat(2000)
    );
    let expected = statements("closed_row_flat", 2001);
    compiles_to("closed_row", &source(ID, &row), DEFAULT, &expected);

    let time = format!("{} + {}", parentheses(6000), parentheses(6000));
    let text = source(&default_transition(&time), STATEMENT);
    compiles_to("closed_parentheses", &text, DEFAULT, &statements("closed_parentheses_flat", 1));
}

/// A conditional that an included file leaves open ends with the file, and so does its
/// level: 12,000 files that each leave two open are 12,000 errors, and no nesting. The
/// errors behind the first hundred are printed in their short form, which does not begin
/// a line with `error`.
#[test]
fn conditionals_that_a_file_leaves_open_are_closed_with_it() {
    let text = source("", &format!("{}{STATEMENT}", "`include \"open.va\"\n".repeat(12_000)));
    let open = "`ifdef NOT_DEFINED_A\n`ifdef NOT_DEFINED_A\n";
    let found = compile_files("left_open", &[("x.va", text.as_str()), ("open.va", open)], DEFAULT);
    assert_eq!(found.code, Some(65), "{}: {}", found.status, found.head);
    assert!(found.library.is_none());
    assert_eq!(found.messages.len(), 101, "{}", found.head);
    let expected = "error: unexpected EOF, expected `endif";
    assert!(found.messages[..100].iter().all(|message| message == expected), "{}", found.head);
    assert_eq!(found.messages[100], not_compiled(12_000));
}

/// One conditional with 20,000 `` `elsif `` is no nesting. It compiled before as well:
/// it took 700,000 of them to fill the stack of 256 megabytes (debug build).
#[test]
fn elsif_chain_is_no_nesting() {
    let flat = flat_library("elsif_flat", DEFAULT);
    compiles_to("elsif_20000", &source("", &elsif_chain(20_000)), DEFAULT, &flat);
    let text = source(DEFINED, &elsif_chain_to_the_last(20_000));
    compiles_to("elsif_last_20000", &text, DEFAULT, &flat);
    // in the innermost of as many conditionals as there may be
    let text = source("", &conditionals(Ifndef.open(), LIMIT - 1, &elsif_chain(20_000)));
    compiles_to("elsif_20000_in_9999", &text, DEFAULT, &flat);
}

/// 60,000 `` `elsif `` of one conditional filled the stack of the caller, 8 megabytes
#[cfg(unix)]
#[test]
fn elsif_chain_under_a_limit_of_the_address_space() {
    let flat = flat_library("elsif_limit_flat", BELOW_4_GIB);
    compiles_to("elsif_limit_60000", &source("", &elsif_chain(60_000)), BELOW_4_GIB, &flat);
}

/// 700,000 `` `elsif `` of one conditional filled the stack of 256 megabytes
#[test]
fn elsif_chain_of_700_000() {
    if stdx::skip_slow_tests() {
        return;
    }
    let flat = flat_library("elsif_700000_flat", DEFAULT);
    compiles_to("elsif_700000", &source("", &elsif_chain(700_000)), DEFAULT, &flat);
    let text = source(DEFINED, &elsif_chain_to_the_last(700_000));
    compiles_to("elsif_last_700000", &text, DEFAULT, &flat);
}

/// The sizes at which the compiler was stopped by the system: one error
#[test]
fn far_over_the_limit_is_one_error() {
    if stdx::skip_slow_tests() {
        return;
    }
    for form in [Ifndef, Ifdef, Else, Elsif] {
        let text = source(DEFINED, &conditionals(form.open(), 130_000, STATEMENT));
        is_too_deep(&format!("far_{form:?}"), &text, DEFAULT, &[CONDITIONALS]);
    }
    let text = source(ID, &format!("x = {};\n", calls(130_000, "V(a, b)")));
    is_too_deep("far_calls", &text, DEFAULT, &[MACRO_CALLS]);
    let text = format!("{ID}`define DEEP {}\n", calls(130_000, "V(a, b)"));
    is_too_deep("far_define", &source(&text, "x = `DEEP;\n"), DEFAULT, &[MACRO_CALLS]);
    let text = source(&chain(20_000, "V(a, b)"), "x = `M20000;\n");
    is_too_deep("far_chain", &text, DEFAULT, &[MACRO_CALLS]);
    let text = source(&default_transition(&parentheses(1_000_000)), STATEMENT);
    is_too_deep("far_parentheses", &text, DEFAULT, &[PARENTHESES]);
    let time = format!("{}1", "+ ".repeat(3_000_000));
    is_too_deep("far_signs", &source(&default_transition(&time), STATEMENT), DEFAULT, &[SIGNS]);
    let text = source(&default_transition(&signs_and_parentheses(2_000_000)), STATEMENT);
    is_too_deep("far_both", &text, DEFAULT, &[PARENTHESES_AND_SIGNS]);
    // 70,000 conditionals, in them 70,000 calls in one another
    let body = format!("x = {};\n", calls(70_000, "V(a, b)"));
    let text = source(ID, &conditionals(Ifndef.open(), 70_000, &body));
    is_too_deep("far_mixed", &text, DEFAULT, &[CONDITIONALS]);
    let text = source(ID, &conditionals(Ifndef.open(), 7000, &body));
    is_too_deep("far_mixed_calls", &text, DEFAULT, &[CONDITIONALS, MACRO_CALLS]);
}

/// With `--dry-run` and with `--print-expansion`: the same error and the same status
#[test]
fn the_same_error_with_other_options() {
    let texts = [
        (
            "conditionals",
            source("", &conditionals(Ifndef.open(), LIMIT + 1, STATEMENT)),
            CONDITIONALS,
        ),
        ("calls", source(ID, &format!("x = {};\n", calls(LIMIT + 1, "V(a, b)"))), MACRO_CALLS),
        ("chain", source(&chain(LIMIT + 1, "V(a, b)"), "x = `M10001;\n"), MACRO_CALLS),
        (
            "transition",
            source(&default_transition(&parentheses(LIMIT + 1)), STATEMENT),
            PARENTHESES,
        ),
    ];
    for (name, text, what) in &texts {
        for (run, option) in [(DRY_RUN, "dry"), (EXPANSION, "expansion"), (HIDDEN_STATE, "s")] {
            is_too_deep(&format!("options_{name}_{option}"), text, run, &[*what]);
        }
    }
    // at the limit neither has an error
    let texts = [
        ("conditionals", source("", &conditionals(Ifndef.open(), LIMIT, STATEMENT))),
        ("calls", source(ID, &format!("x = {};\n", calls(LIMIT, "V(a, b)")))),
        ("transition", source(&default_transition(&parentheses(LIMIT)), STATEMENT)),
    ];
    for (name, text) in &texts {
        for (run, option) in [(DRY_RUN, "dry"), (EXPANSION, "expansion")] {
            let name = format!("options_{name}_{option}_at");
            let found = compile(&name, text, run);
            assert_eq!(found.code, Some(0), "{name}: {}: {}", found.status, found.head);
            assert_eq!(found.messages, [""; 0], "{name}");
        }
    }
}

/// With `-s`, without optimisation, and with one, two and twenty threads that generate
/// code: the library of the text without nesting under the same options
#[test]
fn at_the_limit_with_other_options_and_workers() {
    if stdx::skip_slow_tests() {
        return;
    }
    let texts = [
        ("conditionals", source("", &conditionals(Ifndef.open(), LIMIT, STATEMENT))),
        ("calls", source(ID, &format!("x = {};\n", calls(LIMIT, "V(a, b)")))),
        ("chain", source(&chain(LIMIT, "V(a, b)"), "x = `M10000;\n")),
        ("transition", source(&default_transition(&parentheses(LIMIT)), STATEMENT)),
        ("elsif", source("", &elsif_chain(LIMIT))),
    ];
    let runs = [
        ("s", HIDDEN_STATE),
        ("o0", NOT_OPTIMISED),
        ("w1", Run { workers: 1, ..DEFAULT }),
        ("w20", Run { workers: 20, ..DEFAULT }),
    ];
    for (option, run) in runs {
        let flat = flat_library(&format!("at_{option}_flat"), run);
        for (name, text) in &texts {
            compiles_to(&format!("at_{option}_{name}"), text, run, &flat);
        }
    }
}

/// The signs of the time of a `` `default_transition `` take little stack. Under a limit
/// of the address space, where the compile runs on the stack of the caller, they are read
/// to the limit, and more of them are the one error. 300,000 of them filled a stack of 8
/// megabytes. The stack is the 8 megabytes that the test sets ([`BELOW_4_GIB`]): 10,000
/// signs need most of one megabyte of it (debug build).
#[cfg(unix)]
#[test]
fn signs_of_a_default_transition_under_a_limit_of_the_address_space() {
    let flat = flat_library("transition_limit_flat", BELOW_4_GIB);
    let text =
        |count: usize| source(&default_transition(&format!("{}1", "+ ".repeat(count))), STATEMENT);
    compiles_to("transition_limit_at", &text(LIMIT), BELOW_4_GIB, &flat);
    is_too_deep("transition_limit_over", &text(LIMIT + 1), BELOW_4_GIB, &[SIGNS]);
    is_too_deep("transition_limit_far", &text(300_000), BELOW_4_GIB, &[SIGNS]);
}

/// The count of the levels takes nothing of the stack. Under a limit of the address
/// space below 4 GiB the compile runs on the stack of the caller, and as many levels fit
/// in it as did before there was a limit of the nesting. On 8 megabytes those were 3,700
/// conditionals in one another whose first part is read, 3,200 through their `` `else ``
/// parts, 3,100 through an `` `elsif `` part and 3,700 calls in the argument of a call;
/// 10,000 parentheses of a `` `default_transition `` fitted in 3,072 kilobytes and 10,000
/// signs in 1,152 (debug build, in steps of 100 levels and of 128 kilobytes). Those sizes
/// are of a debug build for x86-64, and the test runs only there. Its sizes are a quarter
/// below them: it guards against a level that takes much more of the stack, and does not
/// fail with another version of the tools that build the compiler.
#[cfg(all(unix, debug_assertions, target_arch = "x86_64"))]
#[test]
fn levels_on_the_stack_of_the_caller() {
    let flat = flat_library("caller_flat", BELOW_4_GIB);
    for (form, levels) in [(Ifndef, 2775), (Ifdef, 2775), (Else, 2400), (Elsif, 2325)] {
        let text = source(DEFINED, &conditionals(form.open(), levels, STATEMENT));
        compiles_to(&format!("caller_{form:?}"), &text, BELOW_4_GIB, &flat);
    }
    let text = source(ID, &format!("x = {};\n", calls(2775, "V(a, b)")));
    compiles_to("caller_calls", &text, BELOW_4_GIB, &flat);

    let run = Run { stack: Some(3072), ..BELOW_4_GIB };
    let text = source(&default_transition(&parentheses(7500)), STATEMENT);
    compiles_to("caller_parentheses", &text, run, &flat);
    let run = Run { stack: Some(1152), ..BELOW_4_GIB };
    let text = source(&default_transition(&format!("{}1", "+ ".repeat(7500))), STATEMENT);
    compiles_to("caller_signs", &text, run, &flat);
}

/// The rest of a text whose nesting passes the limit is not read: none of its errors is
/// reported, and what was reported in front of the limit stays
#[test]
fn nothing_of_the_rest_is_reported() {
    // the levels are not closed, and the module has no end
    let open = "`ifndef NOT_DEFINED_A\n".repeat(LIMIT + 1);
    let text =
        format!("{HEAD}module m(a, b);\ninout a, b;\nelectrical a, b;\nanalog begin\n{open}");
    is_too_deep("rest_conditionals_open", &text, DEFAULT, &[CONDITIONALS]);
    let open = "`ID(".repeat(LIMIT + 1);
    let text = format!("{ID}{HEAD}module m(a, b);\ninout a, b;\nanalog begin\nx = {open}");
    is_too_deep("rest_calls_open", &text, DEFAULT, &[MACRO_CALLS]);
    let text = format!("{}\nmodule m(a, b);\n", default_transition(&"(".repeat(LIMIT + 1)));
    is_too_deep("rest_parentheses_open", &text, DEFAULT, &[PARENTHESES]);

    // what follows the limit has errors of its own: a macro that is not defined, a
    // directive without its conditional, a file that is not there, a text that is no module
    let rest =
        "`NOT_A_MACRO\n`endif\n`include \"not_there.va\"\n`default_transition -1\nmodule (;\n";
    let body = format!("{}{STATEMENT}", "`ifndef NOT_DEFINED_A\n".repeat(LIMIT + 1));
    is_too_deep("rest_errors", &format!("{}{rest}", source("", &body)), DEFAULT, &[CONDITIONALS]);
    let body = format!("x = {};\n{rest}", calls(LIMIT + 1, "V(a, b)"));
    is_too_deep("rest_errors_calls", &source(ID, &body), DEFAULT, &[MACRO_CALLS]);
    // a call that passes the limit among the arguments of a call with too few of them
    let body = format!("x = `TWO({});\n", calls(LIMIT, "V(a, b)"));
    let text = source(&format!("{ID}`define TWO(x, y) x + y\n"), &body);
    is_too_deep("rest_arguments", &text, DEFAULT, &[MACRO_CALLS]);
    // the same where the limit is passed when the argument is expanded: `M10000 is
    // 10,000 calls in one another, in the argument of `TWO in the text of `A
    let front = format!("{}`define TWO(x, y) x + y\n`define A `TWO(`M10000)\n", chain(LIMIT, "1"));
    is_too_deep("rest_arguments_expanded", &source(&front, "x = `A;\n"), DEFAULT, &[MACRO_CALLS]);

    // an error and a warning in front of the limit
    let front = "`NOT_A_MACRO\n`undef NOT_DEFINED_A\n";
    let text = source(front, &conditionals(Ifndef.open(), LIMIT + 1, STATEMENT));
    let found = compile("rest_front", &text, DEFAULT);
    let expected = [
        "error: macro '`NOT_A_MACRO' has not been declared".to_owned(),
        "warning: cannot undefine macro '`NOT_DEFINED_A'".to_owned(),
        too_deep(&[CONDITIONALS]),
    ];
    assert_eq!(found.code, Some(65), "{}: {}", found.status, found.head);
    assert!(found.library.is_none());
    assert_eq!(found.messages.len(), 4, "{:?}", found.messages);
    for (found, expected) in found.messages.iter().zip(&expected) {
        assert!(found.starts_with(expected.as_str()), "{found}");
    }
    assert!(found.messages[3].starts_with(&not_compiled(2)), "{}", found.messages[3]);
}

/// The lines of the messages of `text`, without the folder of the source
fn message(name: &str, text: &str) -> Vec<String> {
    let (found, messages) = compile_to_file(name, &[("x.va", text)], DEFAULT);
    let folder = format!("{}/", messages.parent().unwrap().display());
    let lines: Vec<String> = std::fs::read_to_string(&messages)
        .unwrap()
        .lines()
        .map(|line| line.replace(&folder, ""))
        .collect();
    let _ = std::fs::remove_dir_all(messages.parent().unwrap());
    assert_eq!(found.code, Some(65), "{name}: {}: {}", found.status, found.head);
    assert!(found.library.is_none(), "{name}");
    lines
}

/// The whole message of the error, where each level is a line: the level that passes the
/// limit is marked
#[test]
fn message_of_the_error() {
    let notes = [
        "      = nothing else of the source is read",
        "      = each conditional, each macro call and each parenthesis or sign of `default_transition that is open here is one level",
        "",
        "error: could not compile `x.va` due to 1 previous errors",
        "",
    ];
    // the module begins on line 2, its analog block is line 7: the conditional number
    // 10,001 is on line 10,008
    let text = source("", &conditionals(Ifndef.open(), LIMIT + 1, STATEMENT));
    let expected = [
        "error: conditionals are nested more than 10000 levels deep",
        "      --> x.va:10008:1",
        "      |",
        "10008 | `ifndef NOT_DEFINED_A",
        "      | ^^^^^^^ nested too deep",
        "      |",
    ];
    let expected: Vec<&str> = expected.into_iter().chain(notes).collect();
    assert_eq!(message("message_conditionals", &text), expected);

    // a line for each call: the statement is line 9, the call number 10,001 is on line
    // 10,009
    let body = format!("x = {}V(a, b){};\n", "`ID(\n".repeat(LIMIT + 1), ")".repeat(LIMIT + 1));
    let expected = [
        "error: macro calls are nested more than 10000 levels deep",
        "      --> x.va:10009:1",
        "      |",
        "10009 | `ID(",
        "      | ^^^ nested too deep",
        "      |",
    ];
    let expected: Vec<&str> = expected.into_iter().chain(notes).collect();
    assert_eq!(message("message_calls", &source(ID, &body)), expected);
}

/// Where the level that passes the limit is marked in a text of one line: the call
/// number 10,001 of the calls in one another, the call in the text of the second macro
/// of a chain, the parenthesis number 10,001
#[test]
fn place_of_the_error() {
    let text = source(ID, &format!("x = {};\n", calls(LIMIT + 1, "V(a, b)")));
    let lines = message("place_calls", &text);
    // line 9 is `x = ` and the calls of four characters each
    assert_eq!(lines[1].trim_start(), format!("--> x.va:9:{}", 4 + 4 * LIMIT + 1));

    let text = source(&chain(LIMIT + 1, "V(a, b)"), "x = `M10001;\n");
    let lines = message("place_chain", &text);
    assert_eq!(lines[0], too_deep(&[MACRO_CALLS]));
    assert_eq!(lines[1].trim_start(), "--> x.va:2:12");
    assert_eq!(lines[3], "2 | `define M2 `M1");

    let text = source(&default_transition(&parentheses(LIMIT + 1)), STATEMENT);
    let lines = message("place_parentheses", &text);
    assert_eq!(lines[0], too_deep(&[PARENTHESES]));
    // the directive and a blank are 20 characters
    assert_eq!(lines[1].trim_start(), format!("--> x.va:1:{}", 20 + LIMIT + 1));
}
