//! A long chain of parameters without a declared type is checked like a short one: 20,000
//! parameters of which each has the value of the one before it are a valid source, and
//! 20,000 of which each has the value of the one behind it have an error each. A model
//! that a program writes can have that many.
//!
//! The type of a parameter without a declared one is that of its value, and the value
//! reads other parameters. The compiler asked for these types one inside the other: the
//! analog block is checked before the declarations, and where it read the last parameter
//! of a chain, the types of all of them were asked for from the last one down to the
//! first. A chain of 20,000 filled the stack of 256 megabytes on which the compiler
//! checks a source, and the system stopped it (debug build). A chain whose parameters
//! read the ones behind them did so in whichever order it was asked. So did a chain of a
//! module that is read by a module in front of it, which has an instance of it.
//!
//! A parameter without a declared type that reads one without a declared type that is
//! declared at or behind it has no type: it has the error of its declaration, and no
//! message names a type for it, where it is declared or where it is used. A message that
//! does not depend on it is said all the same: an element of an array that it selects
//! has the type of the array. The tests of the messages compare all of what the compiler
//! says of a small source.
//!
//! The compiler is run as a process of its own: where the system stops it, that is a
//! status here and not the end of the tests. It writes no core file. Its messages go to
//! a file that is read in pieces.

use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

fn dir() -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("parameter_chain");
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
}

/// The source is checked and no code is generated: no library
const CHECK: Run = Run { args: &["--dry-run"], workers: 2, address_space: None };
const COMPILE: Run = Run { args: &[], ..CHECK };
const HIDDEN_STATE: Run = Run { args: &["-s"], ..CHECK };
const NOT_OPTIMISED: Run = Run { args: &["-O", "0"], ..CHECK };

/// Under this limit of the address space the compiler has no thread with a large stack:
/// it checks the source on its first thread, whose stack is that of the caller (8
/// megabytes by default)
#[cfg(unix)]
const BELOW_4_GIB: u64 = 3_500_000;

/// The command of the compiler under the limits of `run`. No core file is written where
/// the system stops the compiler.
#[cfg(unix)]
fn compiler(run: Run) -> Command {
    let address_space = run.address_space.map_or(String::new(), |kb| format!("ulimit -v {kb}; "));
    let mut compiler = Command::new("sh");
    compiler.arg("-c").arg(format!("ulimit -c 0; {address_space}exec \"$@\"")).arg("sh");
    compiler.arg(env!("CARGO_BIN_EXE_openvaf-r"));
    compiler
}

#[cfg(not(unix))]
fn compiler(run: Run) -> Command {
    assert!(run.address_space.is_none(), "the address space is limited on Unix only");
    Command::new(env!("CARGO_BIN_EXE_openvaf-r"))
}

/// What the compiler did with a source
struct Outcome {
    /// `None`: the system stopped the compiler
    code: Option<i32>,
    /// How it ended, in words
    status: String,
    /// Whether it wrote a library
    written: bool,
    /// The lines of its messages that begin with `error`, the first 200 bytes of each. Of
    /// more than 100 errors these are the first 100 and the last line: the further ones
    /// are printed in a short form, which begins with the place.
    errors: Vec<String>,
    /// The first 200 bytes of the last line of its messages
    last: String,
    /// The first 64 kilobytes of its messages, without the folder of the source
    text: String,
}

/// The first 64 kilobytes of the messages in `file`. The places of the messages name the
/// source without its folder.
fn head(file: &Path) -> String {
    let mut text = Vec::new();
    File::open(file).unwrap().take(1 << 16).read_to_end(&mut text).unwrap();
    let folder = format!("{}{}", dir().display(), std::path::MAIN_SEPARATOR);
    String::from_utf8_lossy(&text).replace(&folder, "")
}

/// The lines of the messages in `file`, which are read in pieces of 64 kilobytes: those
/// that begin with `error` and the last one, the first 200 bytes of each
fn errors(file: &Path) -> (Vec<String>, String) {
    let mut file = File::open(file).unwrap();
    let (mut errors, mut last) = (Vec::new(), String::new());
    let mut piece = vec![0; 1 << 16];
    // the beginning of the line that is read, and whether more of it is kept
    let (mut line, mut keep): (Vec<u8>, bool) = (Vec::new(), true);
    loop {
        let len = file.read(&mut piece).unwrap();
        if len == 0 {
            break;
        }
        for &byte in &piece[..len] {
            if byte == b'\n' {
                if !line.is_empty() {
                    last = String::from_utf8_lossy(&line).into_owned();
                }
                if line.starts_with(b"error") {
                    errors.push(last.clone());
                }
                line.clear();
                keep = true;
            } else if keep {
                line.push(byte);
                keep = line.len() < 200;
            }
        }
    }
    (errors, last)
}

/// Runs the compiler on `text` as `<name>.va`. The library would be `<name>.osdi`; it,
/// the source and the messages are removed.
fn compile(name: &str, text: &str, run: Run) -> Outcome {
    let dir = dir();
    let source = dir.join(format!("{name}.va"));
    let lib = dir.join(format!("{name}.osdi"));
    let messages = dir.join(format!("{name}.stderr"));
    std::fs::write(&source, text).unwrap();
    let _ = std::fs::remove_file(&lib);

    let mut compiler = compiler(run);
    compiler.args(run.args).arg("-o").arg(&lib).arg(&source);
    compiler.env("NO_COLOR", "1").env("RAYON_NUM_THREADS", run.workers.to_string());
    let status =
        compiler.stdout(Stdio::null()).stderr(File::create(&messages).unwrap()).status().unwrap();

    let written = lib.exists();
    let (errors, last) = errors(&messages);
    let text = head(&messages);
    for file in [&source, &lib, &messages] {
        let _ = std::fs::remove_file(file);
    }
    Outcome { code: status.code(), status: status.to_string(), written, errors, last, text }
}

/// `text` is a valid source: the compiler ends with status 0 and without an error, and
/// has written the library unless it only checks the source
fn valid(name: &str, text: &str, run: Run) {
    let found = compile(name, text, run);
    let what = format!("{name}: {}: {:?} ... {}", found.status, found.errors.first(), found.last);
    assert_eq!(found.code, Some(0), "{what}");
    assert_eq!(found.errors, [""; 0], "{what}");
    assert_eq!(found.written, !run.args.contains(&"--dry-run"), "{what}");
}

/// `text` is refused with the errors `expected`, in the order of the source: status 65,
/// no library, and the last line says how many errors there are. Of more than 100 errors
/// the first 100 are compared.
fn refused(name: &str, text: &str, run: Run, expected: &[String]) {
    let found = compile(name, text, run);
    let what = format!("{name}: {}: {:?} ... {}", found.status, found.errors.first(), found.last);
    assert_eq!((found.code, found.written), (Some(65), false), "{what}");
    let count = expected.len();
    let summary = format!("error: could not compile `{name}.va` due to {count} previous errors");
    assert_eq!(found.last, summary, "{what}");
    let (last, errors) = found.errors.split_last().unwrap();
    assert_eq!(*last, summary, "{what}");
    assert_eq!(errors, &expected[..count.min(100)], "{what}");
}

const HEAD: &str = "`include \"disciplines.vams\"\n";

/// The beginning of the module `name(a, b)`: its ports, the parameter `p` and the
/// variable `x`
fn ports(name: &str) -> String {
    format!(
        "module {name}(a, b);\ninout a, b;\nelectrical a, b;\nparameter real p = 1.0;\nreal x;\n"
    )
}

/// The end of a module: the statements of its analog block, which reads `read`
fn reads(read: &str) -> String {
    format!("x = V(a, b) * {read};\nI(a, b) <+ x;\nend\nendmodule\n")
}

/// The module `m(a, b)` with the declarations `decl` and an analog block that reads `read`
fn module(decl: &str, read: &str) -> String {
    format!("{HEAD}{}{decl}analog begin\n{}", ports("m"), reads(read))
}

fn afterwards(def: usize, param: usize) -> String {
    format!("error: definition of 'q{def}' references parameter 'q{param}' defined afterwards")
}

/// A chain of the parameters `q0`, `q1`, ... of a module, and who reads it
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Form {
    /// Each has the value of the one before it; the analog block reads the last one
    Chain,
    /// The same, and the analog block reads none of them
    Unused,
    /// The same with `localparam`
    Local,
    /// Each reads the one before it in its range: `from [p - 1.0:q0]` and
    /// `exclude q1 + 1.0` in turn
    Bounds,
    /// Each has the value of the alias of the one before it
    Alias,
    /// Each has the value of the one before it, and every second one has a declared type
    Typed,
    /// A function that is declared in front of the chain reads its last parameter
    Function,
    /// The chain is declared in the named block that reads its last parameter
    Block,
    /// The chain is that of the module `leaf`. The module `top` stands in front of it, has
    /// an instance of it and reads the last parameter of the instance in its analog block.
    Instance,
    /// The same, and the initial value of a variable of `top` reads it
    InstanceVariable,
    /// Three modules, each in front of the one that it has an instance of: `top` reads the
    /// last parameter of the instance of its instance, `mid` that of its instance
    ThreeLevels,
    /// Each has the value of the one behind it; the analog block reads the first one
    Later,
    /// The same with `localparam`
    LaterLocal,
    /// Each reads the one behind it in its range
    LaterBounds,
    /// Each has the value of the alias of the one behind it
    LaterAlias,
    /// Each has the value of the one behind it, and every second one has a declared type
    LaterTyped,
    /// Each has the value of the one behind it, and the last one that of the first
    Ring,
    /// Each has its own value
    Itself,
    /// `q0` has the value of the last one, which has that of `q1`, which has that of the
    /// last but one, and so on to the one in the middle: every second read is of a
    /// parameter that is declared behind
    Zigzag,
}

use Form::*;

const VALID: [Form; 11] = [
    Chain,
    Unused,
    Local,
    Bounds,
    Alias,
    Typed,
    Function,
    Block,
    Instance,
    InstanceVariable,
    ThreeLevels,
];
const REFUSED: [Form; 8] =
    [Later, LaterLocal, LaterBounds, LaterAlias, LaterTyped, Ring, Itself, Zigzag];

impl Form {
    fn name(self) -> String {
        format!("{self:?}").to_lowercase()
    }

    /// The declaration of `q<this>` in a chain, whose value or range reads `q<read>`
    /// (`None`: the number 1.0)
    fn declaration(self, this: usize, read: Option<usize>) -> String {
        let Some(read) = read else {
            let alias = match self {
                Alias | LaterAlias => format!("aliasparam a{this} = q{this};\n"),
                _ => String::new(),
            };
            let kind = if matches!(self, Local | LaterLocal) { "localparam" } else { "parameter" };
            return format!("{kind} q{this} = 1.0;\n{alias}");
        };
        match self {
            Local | LaterLocal => format!("localparam q{this} = q{read};\n"),
            Bounds | LaterBounds if this % 2 == 1 => {
                format!("parameter q{this} = 1.0 from [p - 1.0:q{read}];\n")
            }
            Bounds | LaterBounds => format!("parameter q{this} = 1.0 exclude q{read} + 1.0;\n"),
            Alias | LaterAlias => {
                format!("parameter q{this} = a{read};\naliasparam a{this} = q{this};\n")
            }
            Typed | LaterTyped if this % 2 == 1 => format!("parameter real q{this} = q{read};\n"),
            _ => format!("parameter q{this} = q{read};\n"),
        }
    }

    /// The source of a module with a chain of `count` parameters
    fn text(self, count: usize) -> String {
        let last = count - 1;
        let decl: String = match self {
            Chain | Unused | Local | Bounds | Alias | Typed | Function | Block | Instance
            | InstanceVariable | ThreeLevels => {
                (0..count).map(|this| self.declaration(this, this.checked_sub(1))).collect()
            }
            Later | LaterLocal | LaterBounds | LaterAlias | LaterTyped => (0..count)
                .map(|this| self.declaration(this, Some(this + 1).filter(|_| this != last)))
                .collect(),
            Ring => {
                (0..count).map(|this| self.declaration(this, Some((this + 1) % count))).collect()
            }
            Itself => (0..count).map(|this| self.declaration(this, Some(this))).collect(),
            Zigzag => {
                let half = count / 2;
                let read = |this: usize| match this {
                    _ if this < half => Some(last - this),
                    _ if this == half => None,
                    _ => Some(count - this),
                };
                (0..count).map(|this| self.declaration(this, read(this))).collect()
            }
        };
        let last = format!("q{last}");
        match self {
            Block => format!("{HEAD}{}analog begin : blk\n{decl}{}", ports("m"), reads(&last)),
            Function => {
                let function = format!(
                    "analog function real f;\ninput v;\nreal v;\nf = v * {last};\nendfunction\n"
                );
                module(&format!("{function}{decl}"), "f(p)")
            }
            Instance | InstanceVariable | ThreeLevels => {
                // the module with the chain, which stands last
                let leaf = format!("{}{decl}analog begin\n{}", ports("leaf"), reads("q0"));
                // a module in front of it: its instance and what reads `read`
                let front = |name: &str, instance: &str, read: &str| {
                    let variable = match self {
                        InstanceVariable => format!("real v = {read};\n"),
                        _ => String::new(),
                    };
                    let read = if self == InstanceVariable { "v" } else { read };
                    format!("{}{instance}\n{variable}analog begin\n{}", ports(name), reads(read))
                };
                if self == ThreeLevels {
                    let top = front("top", "mid x1(a, b);", &format!("x1.y.{last}"));
                    let mid = front("mid", "leaf y(a, b);", &format!("y.{last}"));
                    format!("{HEAD}{top}{mid}{leaf}")
                } else {
                    let top = front("top", "leaf x1(a, b);", &format!("x1.{last}"));
                    format!("{HEAD}{top}{leaf}")
                }
            }
            Unused => module(&decl, "p"),
            Chain | Local | Bounds | Alias | Typed => module(&decl, &last),
            _ => module(&decl, "q0"),
        }
    }

    /// The errors of [`Form::text`], in the order of the source
    fn errors(self, count: usize) -> Vec<String> {
        match self {
            Chain | Unused | Local | Bounds | Alias | Typed | Function | Block | Instance
            | InstanceVariable | ThreeLevels => Vec::new(),
            Later | LaterLocal | LaterBounds | LaterAlias | LaterTyped | Ring => {
                (0..count - 1).map(|this| afterwards(this, this + 1)).collect()
            }
            Itself => (0..count)
                .map(|this| format!("error: definition of 'q{this}' references 'q{this}' itself"))
                .collect(),
            Zigzag => (0..count / 2).map(|this| afterwards(this, count - 1 - this)).collect(),
        }
    }

    /// The source with `count` parameters is valid, or is refused with its errors. Its
    /// files have the name of the form, `count` and `tag`: the tests run side by side,
    /// and no two of them have the same three.
    fn check(self, count: usize, run: Run, tag: &str) {
        let name = format!("{}_{count}{tag}", self.name());
        let (text, errors) = (self.text(count), self.errors(count));
        if errors.is_empty() {
            valid(&name, &text, run)
        } else {
            refused(&name, &text, run, &errors)
        }
    }
}

/// 20,000 parameters without a type, each with the value of the one before it, and an
/// analog block that reads the last one
#[test]
fn chain_of_twenty_thousand_parameters_is_checked() {
    Chain.check(20_000, CHECK, "");
}

/// On the stack of the caller, which 1,000 parameters filled: a chain of 2,000, each
/// with the value of the one before it, of the one behind it, and the two in turn
#[cfg(unix)]
#[test]
fn chains_on_the_stack_of_the_caller_are_checked_or_refused() {
    for form in [Chain, Later, Zigzag] {
        form.check(2000, Run { address_space: Some(BELOW_4_GIB), ..CHECK }, "_caller");
    }
}

/// Every form with seven and with eight parameters: the valid ones compile to a library,
/// the others have the errors that they had
#[test]
fn short_chains_compile_or_are_refused() {
    for form in VALID.into_iter().chain(REFUSED) {
        for count in [7, 8] {
            form.check(count, NOT_OPTIMISED, "");
        }
    }
}

/// A chain that the compiler made a library of before: 500 parameters
#[test]
fn chain_of_five_hundred_parameters_compiles() {
    Chain.check(500, COMPILE, "");
}

/// Every valid form with 20,000 parameters
#[test]
fn valid_chains_of_twenty_thousand_parameters_are_checked() {
    if stdx::skip_slow_tests() {
        return;
    }
    for form in VALID {
        form.check(20_000, CHECK, "_valid");
    }
}

/// Every form with an error for each parameter, or for every second one, with 20,000
/// parameters: the first 100 errors and their number
#[test]
fn chains_of_twenty_thousand_later_parameters_are_refused() {
    if stdx::skip_slow_tests() {
        return;
    }
    for form in REFUSED {
        form.check(20_000, CHECK, "");
    }
}

/// 20,000 parameters on the stack of the caller
#[cfg(unix)]
#[test]
fn chains_of_twenty_thousand_parameters_on_the_stack_of_the_caller() {
    if stdx::skip_slow_tests() {
        return;
    }
    for form in [Chain, Later, Zigzag] {
        form.check(20_000, Run { address_space: Some(BELOW_4_GIB), ..CHECK }, "_caller");
    }
}

/// 50,000 parameters, more than twice as many as filled the stack
#[test]
fn chains_of_fifty_thousand_parameters_are_checked_or_refused() {
    if stdx::skip_slow_tests() {
        return;
    }
    for form in [Chain, Zigzag] {
        form.check(50_000, CHECK, "");
    }
}

/// A library of 2,000 parameters in a chain: with `-s`, without it and without
/// optimisation, and with one and with twenty threads that generate code
#[test]
fn chain_of_two_thousand_parameters_compiles() {
    if stdx::skip_slow_tests() {
        return;
    }
    for (run, options) in [(COMPILE, "d"), (HIDDEN_STATE, "s"), (NOT_OPTIMISED, "o0")] {
        Chain.check(2000, run, &format!("_{options}"));
    }
    for workers in [1, 20] {
        Chain.check(2000, Run { workers, ..COMPILE }, &format!("_w{workers}"));
    }
}

/// The same library where the compiler has the stack of the caller for all of it
#[cfg(unix)]
#[test]
fn chain_of_two_thousand_parameters_on_the_stack_of_the_caller_compiles() {
    if stdx::skip_slow_tests() {
        return;
    }
    Chain.check(2000, Run { address_space: Some(BELOW_4_GIB), ..COMPILE }, "_caller_lib");
}

/// A module that stands in front of the module it has an instance of reads the last of
/// 2,000 parameters of the instance: in its analog block, in the initial value of a
/// variable, and through the instance of an instance. On the stack of the caller, which
/// 1,000 such parameters filled.
#[cfg(unix)]
#[test]
fn chains_of_an_instance_on_the_stack_of_the_caller_are_checked() {
    for form in [Instance, InstanceVariable, ThreeLevels] {
        form.check(2000, Run { address_space: Some(BELOW_4_GIB), ..CHECK }, "_caller");
    }
}

/// The same with 20,000 parameters on the stack of the caller
#[cfg(unix)]
#[test]
fn chains_of_twenty_thousand_parameters_of_an_instance_on_the_stack_of_the_caller() {
    if stdx::skip_slow_tests() {
        return;
    }
    for form in [Instance, InstanceVariable, ThreeLevels] {
        form.check(20_000, Run { address_space: Some(BELOW_4_GIB), ..CHECK }, "_caller");
    }
}

/// Small sources with a parameter without a declared type that reads one that is declared
/// at or behind it, and all that the compiler says of each: (name, source, messages).
///
/// The reader has no type: not that of the later one, which it had before, and not one
/// from the rest of its value. So no message names a type for it. What is lost with that
/// is a type mismatch that would be found once the order is right; the error of the order
/// stays, and for an array without a type that is given whole to a function it is said
/// where it was not said before.
const MESSAGES: &[(&str, &str, &str)] = &[
    // a: a ring of two: both have the error type, as the recovery of the cycle gave it
    (
        "class_a_ring",
        r#"`include "disciplines.vams"
module m(a, b);
    inout a, b;
    electrical a, b;
    parameter p = q > 0 ? 1.0 : 2.0;
    parameter q = p + 1.0;
    string s;
    analog begin
        s = q;
        I(a, b) <+ p * V(a, b);
    end
endmodule
"#,
        r#"error: definition of 'p' references parameter 'q' defined afterwards
  --> class_a_ring.va:5:19
  |
5 |     parameter p = q > 0 ? 1.0 : 2.0;
  |               ----^----------------
  |               |   |
  |               |   illegal reference
  |               help: 'p' is defined here
6 |     parameter q = p + 1.0;
  |               ----------- .. to parameter 'q' defined here
  |
  = help: parameters may only refer to parameters (textually) defined before them

error: could not compile `class_a_ring.va` due to 1 previous errors
"#,
    ),
    // a: a parameter that reads itself has the error type, not that of the rest of its value
    (
        "class_a_itself",
        r#"`include "disciplines.vams"
module m(a, b);
    inout a, b;
    electrical a, b;
    parameter p = p + 1;
    string s;
    analog begin
        s = p;
        I(a, b) <+ V(a, b);
    end
endmodule
"#,
        r#"error: definition of 'p' references 'p' itself
  --> class_a_itself.va:5:19
  |
5 |     parameter p = p + 1;
  |               ----^----
  |               |   |
  |               |   illegal reference
  |               help: 'p' is defined here
  |
  = help: parameters may only refer to parameters (textually) defined before them

error: could not compile `class_a_itself.va` due to 1 previous errors
"#,
    ),
    // b: abs() of a later real: no type from the rest of the value, so none is named where it is used
    (
        "class_b_type_of_the_rest",
        r#"`include "disciplines.vams"
module m(a, b);
    inout a, b;
    electrical a, b;
    parameter p = abs(q);
    parameter q = 1.5;
    string s;
    analog begin
        s = p;
        I(a, b) <+ V(a, b);
    end
endmodule
"#,
        r#"error: definition of 'p' references parameter 'q' defined afterwards
  --> class_b_type_of_the_rest.va:5:23
  |
5 |     parameter p = abs(q);
  |               --------^-
  |               |       |
  |               |       illegal reference
  |               help: 'p' is defined here
6 |     parameter q = 1.5;
  |               ------- .. to parameter 'q' defined here
  |
  = help: parameters may only refer to parameters (textually) defined before them

error: could not compile `class_b_type_of_the_rest.va` due to 1 previous errors
"#,
    ),
    // b: the reader as an index
    (
        "class_b_index",
        r#"`include "disciplines.vams"
module m(a, b);
    inout a, b;
    electrical a, b;
    parameter real arr[0:3] = '{1.0, 2.0, 3.0, 4.0};
    parameter p = q * 1;
    parameter q = 1.5;
    analog begin
        I(a, b) <+ arr[p] * V(a, b);
    end
endmodule
"#,
        r#"error: definition of 'p' references parameter 'q' defined afterwards
  --> class_b_index.va:6:19
  |
6 |     parameter p = q * 1;
  |               ----^----
  |               |   |
  |               |   illegal reference
  |               help: 'p' is defined here
7 |     parameter q = 1.5;
  |               ------- .. to parameter 'q' defined here
  |
  = help: parameters may only refer to parameters (textually) defined before them

error: could not compile `class_b_index.va` due to 1 previous errors
"#,
    ),
    // b: a later string plus an integer, used with %s
    (
        "class_b_strobe",
        r#"`include "disciplines.vams"
module m(a, b);
    inout a, b;
    electrical a, b;
    parameter p = q + 1;
    parameter q = "abc";
    analog begin
        $strobe("%s", p);
        I(a, b) <+ V(a, b);
    end
endmodule
"#,
        r#"error: definition of 'p' references parameter 'q' defined afterwards
  --> class_b_strobe.va:5:19
  |
5 |     parameter p = q + 1;
  |               ----^----
  |               |   |
  |               |   illegal reference
  |               help: 'p' is defined here
6 |     parameter q = "abc";
  |               --------- .. to parameter 'q' defined here
  |
  = help: parameters may only refer to parameters (textually) defined before them

error: could not compile `class_b_strobe.va` due to 1 previous errors
"#,
    ),
    // c: the later one is the first value of a list
    (
        "class_c_list_first",
        r#"`include "disciplines.vams"
module m(a, b);
    inout a, b;
    electrical a, b;
    parameter p = {q, "x"};
    parameter q = "y";
    analog begin
        $strobe("%s", p);
        I(a, b) <+ V(a, b);
    end
endmodule
"#,
        r#"error: an assignment pattern is the default of a parameter that is no array
  --> class_c_list_first.va:5:15
  |
5 |     parameter p = {q, "x"};
  |               ^^^^^^^^^^^^ this parameter has no range
  |
  = help: an array parameter is declared with its type and its range: `parameter real c[0:1] = '{1.0, 2.0};`

error: definition of 'p' references parameter 'q' defined afterwards
  --> class_c_list_first.va:5:20
  |
5 |     parameter p = {q, "x"};
  |               -----^------
  |               |    |
  |               |    illegal reference
  |               help: 'p' is defined here
6 |     parameter q = "y";
  |               ------- .. to parameter 'q' defined here
  |
  = help: parameters may only refer to parameters (textually) defined before them

error: could not compile `class_c_list_first.va` due to 2 previous errors
"#,
    ),
    // c: the later one is the second value of a list of strings
    (
        "class_c_list_second",
        r#"`include "disciplines.vams"
module m(a, b);
    inout a, b;
    electrical a, b;
    parameter p = {"x", q};
    parameter q = 1.0;
    analog begin
        $strobe("%s", p);
        I(a, b) <+ V(a, b);
    end
endmodule
"#,
        r#"error: an assignment pattern is the default of a parameter that is no array
  --> class_c_list_second.va:5:15
  |
5 |     parameter p = {"x", q};
  |               ^^^^^^^^^^^^ this parameter has no range
  |
  = help: an array parameter is declared with its type and its range: `parameter real c[0:1] = '{1.0, 2.0};`

error: definition of 'p' references parameter 'q' defined afterwards
  --> class_c_list_second.va:5:25
  |
5 |     parameter p = {"x", q};
  |               ----------^-
  |               |         |
  |               |         illegal reference
  |               help: 'p' is defined here
6 |     parameter q = 1.0;
  |               ------- .. to parameter 'q' defined here
  |
  = help: parameters may only refer to parameters (textually) defined before them

error: could not compile `class_c_list_second.va` due to 2 previous errors
"#,
    ),
    // d: an array without a type that is declared behind, given whole to a function
    (
        "class_d_array",
        r#"`include "disciplines.vams"
module m(a, b);
    inout a, b;
    electrical a, b;
    analog function real fsum;
        input x;
        real x[0:1];
        begin
            fsum = x[0] + x[1];
        end
    endfunction
    parameter p = fsum(arr);
    parameter arr[0:1] = '{"a", "b"};
    analog begin
        I(a, b) <+ p * V(a, b);
    end
endmodule
"#,
        r#"error: an array parameter is declared without a type
   --> class_d_array.va:13:15
   |
13 |     parameter arr[0:1] = '{"a", "b"};
   |               ^^^^^^^^^^^^^^^^^^^^^^ expected `real`, `integer` or `string` in front of the name
   |
   = help: "A type of a parameter array shall be given in the declaration." (Verilog-AMS 2023, 3.4.4): `parameter real c[0:1] = '{1.0, 2.0};`

error: definition of 'p' references parameter 'arr' defined afterwards
   --> class_d_array.va:12:24
   |
12 |     parameter p = fsum(arr);
   |               ---------^^^-
   |               |        |
   |               |        illegal reference
   |               help: 'p' is defined here
13 |     parameter arr[0:1] = '{"a", "b"};
   |               ---------------------- .. to parameter 'arr' defined here
   |
   = help: parameters may only refer to parameters (textually) defined before them

error: could not compile `class_d_array.va` due to 2 previous errors
"#,
    ),
    // e: a later string, used as a number
    (
        "class_e_use",
        r#"`include "disciplines.vams"
module m(a, b);
    inout a, b;
    electrical a, b;
    parameter p = q;
    parameter q = "abc";
    analog begin
        I(a, b) <+ p * V(a, b);
    end
endmodule
"#,
        r#"error: definition of 'p' references parameter 'q' defined afterwards
  --> class_e_use.va:5:19
  |
5 |     parameter p = q;
  |               ----^
  |               |   |
  |               |   illegal reference
  |               help: 'p' is defined here
6 |     parameter q = "abc";
  |               --------- .. to parameter 'q' defined here
  |
  = help: parameters may only refer to parameters (textually) defined before them

error: could not compile `class_e_use.va` due to 1 previous errors
"#,
    ),
    // b: a parameter that reads the reader has no type from it
    (
        "reader_of_the_reader",
        r#"`include "disciplines.vams"
module m(a, b);
    inout a, b;
    electrical a, b;
    parameter p = abs(q);
    parameter q = 1.5;
    parameter r = p + 1;
    string s;
    analog begin
        s = r;
        I(a, b) <+ V(a, b);
    end
endmodule
"#,
        r#"error: definition of 'p' references parameter 'q' defined afterwards
  --> reader_of_the_reader.va:5:23
  |
5 |     parameter p = abs(q);
  |               --------^-
  |               |       |
  |               |       illegal reference
  |               help: 'p' is defined here
6 |     parameter q = 1.5;
  |               ------- .. to parameter 'q' defined here
  |
  = help: parameters may only refer to parameters (textually) defined before them

error: could not compile `reader_of_the_reader.va` due to 1 previous errors
"#,
    ),
    // b: an expression with the reader has no type
    (
        "expression_with_it",
        r#"`include "disciplines.vams"
module m(a, b);
    inout a, b;
    electrical a, b;
    parameter p = q;
    parameter q = 1.5;
    string s;
    analog begin
        s = p + 1;
        I(a, b) <+ V(a, b);
    end
endmodule
"#,
        r#"error: definition of 'p' references parameter 'q' defined afterwards
  --> expression_with_it.va:5:19
  |
5 |     parameter p = q;
  |               ----^
  |               |   |
  |               |   illegal reference
  |               help: 'p' is defined here
6 |     parameter q = 1.5;
  |               ------- .. to parameter 'q' defined here
  |
  = help: parameters may only refer to parameters (textually) defined before them

error: could not compile `expression_with_it.va` due to 1 previous errors
"#,
    ),
    // a: a ring through a range
    (
        "ring_through_a_range",
        r#"`include "disciplines.vams"
module m(a, b);
    inout a, b;
    electrical a, b;
    parameter p = 1.0 from [0:q];
    parameter q = p;
    string s;
    analog begin
        s = q;
        I(a, b) <+ V(a, b);
    end
endmodule
"#,
        r#"error: definition of 'p' references parameter 'q' defined afterwards
  --> ring_through_a_range.va:5:31
  |
5 |     parameter p = 1.0 from [0:q];
  |               ----------------^-
  |               |               |
  |               |               illegal reference
  |               help: 'p' is defined here
6 |     parameter q = p;
  |               ----- .. to parameter 'q' defined here
  |
  = help: parameters may only refer to parameters (textually) defined before them

error: could not compile `ring_through_a_range.va` due to 1 previous errors
"#,
    ),
    // c: a call with the reader as an argument: nothing is said of its arguments
    (
        "call_with_it",
        r#"`include "disciplines.vams"
module m(a, b);
    inout a, b;
    electrical a, b;
    analog function real h;
        input u, v, w;
        real u, v, w;
        begin
            h = u + v + w;
        end
    endfunction
    parameter p = q;
    parameter q = 1.5;
    real x;
    analog begin
        x = h(p, "a", "b");
        I(a, b) <+ x * V(a, b);
    end
endmodule
"#,
        r#"error: definition of 'p' references parameter 'q' defined afterwards
   --> call_with_it.va:12:19
   |
12 |     parameter p = q;
   |               ----^
   |               |   |
   |               |   illegal reference
   |               help: 'p' is defined here
13 |     parameter q = 1.5;
   |               ------- .. to parameter 'q' defined here
   |
   = help: parameters may only refer to parameters (textually) defined before them

error: could not compile `call_with_it.va` due to 1 previous errors
"#,
    ),
    // a (added after the first build of the change): a ring of three whose last one reads
    // the first one beside two strings: it has the error type as the others, not string
    (
        "ring_of_three",
        r#"`include "disciplines.vams"
module m(a, b);
    inout a, b;
    electrical a, b;
    parameter real arr[0:3] = '{1.0, 2.0, 3.0, 4.0};
    parameter p = q;
    parameter q = r;
    parameter r = p > 0 ? "a" : "b";
    string s;
    real x;
    analog begin
        s = r;
        $strobe("%s", r);
        x = arr[r];
        I(a, b) <+ r * V(a, b);
    end
endmodule
"#,
        r#"error: definition of 'p' references parameter 'q' defined afterwards
  --> ring_of_three.va:6:19
  |
6 |     parameter p = q;
  |               ----^
  |               |   |
  |               |   illegal reference
  |               help: 'p' is defined here
7 |     parameter q = r;
  |               ----- .. to parameter 'q' defined here
  |
  = help: parameters may only refer to parameters (textually) defined before them

error: definition of 'q' references parameter 'r' defined afterwards
  --> ring_of_three.va:7:19
  |
7 |     parameter q = r;
  |               ----^
  |               |   |
  |               |   illegal reference
  |               help: 'q' is defined here
8 |     parameter r = p > 0 ? "a" : "b";
  |               --------------------- .. to parameter 'r' defined here
  |
  = help: parameters may only refer to parameters (textually) defined before them

error: could not compile `ring_of_three.va` due to 2 previous errors
"#,
    ),
    // -: the later one has a declared type: the reader has that type, as before
    (
        "later_typed",
        r#"`include "disciplines.vams"
module m(a, b);
    inout a, b;
    electrical a, b;
    parameter p = abs(q);
    parameter real q = 1.5;
    string s;
    analog begin
        s = p;
        I(a, b) <+ V(a, b);
    end
endmodule
"#,
        r#"error: type mismatch: expected string value but found real parameter ref
  --> later_typed.va:9:13
  |
9 |         s = p;
  |             ^ expected string value

error: definition of 'p' references parameter 'q' defined afterwards
  --> later_typed.va:5:23
  |
5 |     parameter p = abs(q);
  |               --------^-
  |               |       |
  |               |       illegal reference
  |               help: 'p' is defined here
6 |     parameter real q = 1.5;
  |                    ------- .. to parameter 'q' defined here
  |
  = help: parameters may only refer to parameters (textually) defined before them

error: could not compile `later_typed.va` due to 2 previous errors
"#,
    ),
];

/// Small sources for what the reader changes in the messages beside its own error, and
/// all that the compiler says of each: (name, source, messages).
///
/// a: A message that does not depend on the reader is said. The reader `r` as the index
/// of an array has no type; the element has its own, and where the element does not fit,
/// that is said with the words and at the place of the twin of the source ([`twin`]), in
/// which `r` has a declared type and a value that are valid for an index. Before, `r` had
/// the type of the later parameter, the index was the error, and nothing was said of the
/// element.
///
/// b: What is not said, because it names or follows from a type that the reader does not
/// have. (i) A read of the later parameter in the range counts as one in the value.
/// (ii) A parameter without a declared type that reads the reader has no type either,
/// whatever the rest of its value is, and so on to any depth. (iii) A parameter whose
/// value has an error of its own has no type: a use of it is no type mismatch. A
/// parameter that reads it has no type where its value depends on it (a sum with it) and
/// keeps a type that does not (a comparison). (iv) An error that is no type mismatch by
/// its name and follows from the type that the reader had.
const RULE: &[(&str, &str, &str)] = &[
    // a: an element of an array of real parameters is no string, whatever its index is
    (
        "element_of_a_parameter_array",
        r#"`include "disciplines.vams"
module m(a, b);
    inout a, b;
    electrical a, b;
    parameter real arr[0:1] = '{1.0, 2.0};
    parameter r = q;
    parameter q = 2.0;
    string sv;
    analog begin
        sv = arr[r];
        I(a, b) <+ V(a, b);
    end
endmodule
"#,
        r#"error: type mismatch: expected string value but found real value
   --> element_of_a_parameter_array.va:10:14
   |
10 |         sv = arr[r];
   |              ^^^^^^ expected string value

error: definition of 'r' references parameter 'q' defined afterwards
  --> element_of_a_parameter_array.va:6:19
  |
6 |     parameter r = q;
  |               ----^
  |               |   |
  |               |   illegal reference
  |               help: 'r' is defined here
7 |     parameter q = 2.0;
  |               ------- .. to parameter 'q' defined here
  |
  = help: parameters may only refer to parameters (textually) defined before them

error: could not compile `element_of_a_parameter_array.va` due to 2 previous errors
"#,
    ),
    // a: an element of an array of real variables is no string either
    (
        "element_of_a_variable_array",
        r#"`include "disciplines.vams"
module m(a, b);
    inout a, b;
    electrical a, b;
    parameter r = q;
    parameter q = 2.0;
    real va[0:1];
    string sv;
    analog begin
        sv = va[r];
        I(a, b) <+ V(a, b);
    end
endmodule
"#,
        r#"error: type mismatch: expected string value but found real variable reference
   --> element_of_a_variable_array.va:10:14
   |
10 |         sv = va[r];
   |              ^^^^^ expected string value

error: definition of 'r' references parameter 'q' defined afterwards
  --> element_of_a_variable_array.va:5:19
  |
5 |     parameter r = q;
  |               ----^
  |               |   |
  |               |   illegal reference
  |               help: 'r' is defined here
6 |     parameter q = 2.0;
  |               ------- .. to parameter 'q' defined here
  |
  = help: parameters may only refer to parameters (textually) defined before them

error: could not compile `element_of_a_variable_array.va` due to 2 previous errors
"#,
    ),
    // a: an element of an array of real parameters is no index
    (
        "element_as_an_index",
        r#"`include "disciplines.vams"
module m(a, b);
    inout a, b;
    electrical a, b;
    parameter real arr[0:1] = '{1.0, 2.0};
    parameter r = q;
    parameter q = 2.0;
    string sv;
    analog begin
        sv = arr[arr[r]];
        I(a, b) <+ V(a, b);
    end
endmodule
"#,
        r#"error: type mismatch: expected integer value but found real value
   --> element_as_an_index.va:10:18
   |
10 |         sv = arr[arr[r]];
   |                  ^^^^^^ expected integer value

error: definition of 'r' references parameter 'q' defined afterwards
  --> element_as_an_index.va:6:19
  |
6 |     parameter r = q;
  |               ----^
  |               |   |
  |               |   illegal reference
  |               help: 'r' is defined here
7 |     parameter q = 2.0;
  |               ------- .. to parameter 'q' defined here
  |
  = help: parameters may only refer to parameters (textually) defined before them

error: could not compile `element_as_an_index.va` due to 2 previous errors
"#,
    ),
    // a: an element of an array of real parameters and a string have no sum. The message
    // names the type of the element; while the index was the error, it named both types
    // that a number can have.
    (
        "element_in_a_value",
        r#"`include "disciplines.vams"
module m(a, b);
    inout a, b;
    electrical a, b;
    parameter real arr[0:1] = '{1.0, 2.0};
    parameter r = q;
    parameter q = 2.0;
    parameter t17 = arr[r] + "a";
    analog begin
        I(a, b) <+ V(a, b);
    end
endmodule
"#,
        r#"error: definition of 'r' references parameter 'q' defined afterwards
  --> element_in_a_value.va:6:19
  |
6 |     parameter r = q;
  |               ----^
  |               |   |
  |               |   illegal reference
  |               help: 'r' is defined here
7 |     parameter q = 2.0;
  |               ------- .. to parameter 'q' defined here
  |
  = help: parameters may only refer to parameters (textually) defined before them

error: type mismatch: expected real value but found string literal
  --> element_in_a_value.va:8:30
  |
8 |     parameter t17 = arr[r] + "a";
  |                              ^^^ expected real value

error: type mismatch: expected real value but found string literal
  --> element_in_a_value.va:8:30
  |
8 |     parameter t17 = arr[r] + "a";
  |                              ^^^ expected real value

error: could not compile `element_in_a_value.va` due to 3 previous errors
"#,
    ),
    // b (i): the range alone reads the later one: no type, and none for the one that reads it
    (
        "range_reads_the_later_one",
        r#"`include "disciplines.vams"
module m(a, b);
    inout a, b;
    electrical a, b;
    parameter r = 1.0 from [0:q];
    parameter q = 2.0;
    parameter u2 = r + 1;
    string sv;
    analog begin
        sv = r;
        sv = u2;
        I(a, b) <+ V(a, b);
    end
endmodule
"#,
        r#"error: definition of 'r' references parameter 'q' defined afterwards
  --> range_reads_the_later_one.va:5:31
  |
5 |     parameter r = 1.0 from [0:q];
  |               ----------------^-
  |               |               |
  |               |               illegal reference
  |               help: 'r' is defined here
6 |     parameter q = 2.0;
  |               ------- .. to parameter 'q' defined here
  |
  = help: parameters may only refer to parameters (textually) defined before them

error: could not compile `range_reads_the_later_one.va` due to 1 previous errors
"#,
    ),
    // b (ii): three parameters, each reads the one before it and the first one the reader
    (
        "reader_three_deep",
        r#"`include "disciplines.vams"
module m(a, b);
    inout a, b;
    electrical a, b;
    parameter p = q;
    parameter q = 1.5;
    parameter u2 = p + 1;
    parameter u3 = u2 * 2;
    parameter u4 = abs(u3);
    string s;
    analog begin
        s = u4;
        I(a, b) <+ V(a, b);
    end
endmodule
"#,
        r#"error: definition of 'p' references parameter 'q' defined afterwards
  --> reader_three_deep.va:5:19
  |
5 |     parameter p = q;
  |               ----^
  |               |   |
  |               |   illegal reference
  |               help: 'p' is defined here
6 |     parameter q = 1.5;
  |               ------- .. to parameter 'q' defined here
  |
  = help: parameters may only refer to parameters (textually) defined before them

error: could not compile `reader_three_deep.va` due to 1 previous errors
"#,
    ),
    // b (ii): the same with values whose type does not depend on the one that they read (a
    // comparison is an integer, a choice of two strings is a string): no type all the same
    (
        "reader_three_deep_of_any_value",
        r#"`include "disciplines.vams"
module m(a, b);
    inout a, b;
    electrical a, b;
    parameter p = q;
    parameter q = 1.5;
    parameter u2 = p > 0;
    parameter u3 = u2 ? "a" : "b";
    parameter u4 = u3;
    string s;
    real x;
    analog begin
        s = u2;
        x = u3;
        x = u4;
        I(a, b) <+ V(a, b);
    end
endmodule
"#,
        r#"error: definition of 'p' references parameter 'q' defined afterwards
  --> reader_three_deep_of_any_value.va:5:19
  |
5 |     parameter p = q;
  |               ----^
  |               |   |
  |               |   illegal reference
  |               help: 'p' is defined here
6 |     parameter q = 1.5;
  |               ------- .. to parameter 'q' defined here
  |
  = help: parameters may only refer to parameters (textually) defined before them

error: could not compile `reader_three_deep_of_any_value.va` due to 1 previous errors
"#,
    ),
    // b (iii): the value has an error of its own: no type, and none for a sum with it
    (
        "error_of_its_own",
        r#"`include "disciplines.vams"
module m(a, b);
    inout a, b;
    electrical a, b;
    parameter nv = nosuch;
    parameter t3 = nv + 1;
    string sv;
    analog begin
        sv = nv;
        sv = t3;
        I(a, b) <+ V(a, b);
    end
endmodule
"#,
        r#"error: 'nosuch' was not found in the current scope
  --> error_of_its_own.va:5:20
  |
5 |     parameter nv = nosuch;
  |                    ^^^^^^ not found

error: 'nosuch' was not found in the current scope
  --> error_of_its_own.va:5:20
  |
5 |     parameter nv = nosuch;
  |                    ^^^^^^ not found

error: could not compile `error_of_its_own.va` due to 2 previous errors
"#,
    ),
    // where b (iii) ends: a parameter that reads one with an error of its own keeps a type
    // that does not depend on it (a comparison is an integer), as before
    (
        "error_of_its_own_beside_a_comparison",
        r#"`include "disciplines.vams"
module m(a, b);
    inout a, b;
    electrical a, b;
    parameter nv = nosuch;
    parameter t4 = nv > 0;
    string sv;
    analog begin
        sv = t4;
        I(a, b) <+ V(a, b);
    end
endmodule
"#,
        r#"error: type mismatch: expected string value but found integer parameter ref
  --> error_of_its_own_beside_a_comparison.va:9:14
  |
9 |         sv = t4;
  |              ^^ expected string value

error: 'nosuch' was not found in the current scope
  --> error_of_its_own_beside_a_comparison.va:5:20
  |
5 |     parameter nv = nosuch;
  |                    ^^^^^^ not found

error: 'nosuch' was not found in the current scope
  --> error_of_its_own_beside_a_comparison.va:5:20
  |
5 |     parameter nv = nosuch;
  |                    ^^^^^^ not found

error: could not compile `error_of_its_own_beside_a_comparison.va` due to 3 previous errors
"#,
    ),
    // b (iv): a later string with bounds: that a string has no bounds is not said of it
    (
        "lost_range_bounds",
        r#"`include "disciplines.vams"
module m(a, b);
    inout a, b;
    electrical a, b;
    parameter r = q from [-100:100];
    parameter q = "x";
    analog begin
        I(a, b) <+ V(a, b);
    end
endmodule
"#,
        r#"error: definition of 'r' references parameter 'q' defined afterwards
  --> lost_range_bounds.va:5:19
  |
5 |     parameter r = q from [-100:100];
  |               ----^----------------
  |               |   |
  |               |   illegal reference
  |               help: 'r' is defined here
6 |     parameter q = "x";
  |               ------- .. to parameter 'q' defined here
  |
  = help: parameters may only refer to parameters (textually) defined before them

error: could not compile `lost_range_bounds.va` due to 1 previous errors
"#,
    ),
    // b (iv): a later string as the first argument of $table_model: it may be an input
    (
        "lost_table_input",
        r#"`include "disciplines.vams"
module m(a, b);
    inout a, b;
    electrical a, b;
    parameter r = q;
    parameter q = "x";
    real v;
    analog begin
        v = $table_model(r, "f.tbl");
        I(a, b) <+ V(a, b);
    end
endmodule
"#,
        r#"error: definition of 'r' references parameter 'q' defined afterwards
  --> lost_table_input.va:5:19
  |
5 |     parameter r = q;
  |               ----^
  |               |   |
  |               |   illegal reference
  |               help: 'r' is defined here
6 |     parameter q = "x";
  |               ------- .. to parameter 'q' defined here
  |
  = help: parameters may only refer to parameters (textually) defined before them

error: could not compile `lost_table_input.va` due to 1 previous errors
"#,
    ),
    // b (iv): a later real as the argument of noise_table: it may be the name of a file
    (
        "lost_noise_table",
        r#"`include "disciplines.vams"
module m(a, b);
    inout a, b;
    electrical a, b;
    parameter r = q;
    parameter q = 2.0;
    real v;
    analog begin
        v = noise_table(r);
        I(a, b) <+ V(a, b);
    end
endmodule
"#,
        r#"error: definition of 'r' references parameter 'q' defined afterwards
  --> lost_noise_table.va:5:19
  |
5 |     parameter r = q;
  |               ----^
  |               |   |
  |               |   illegal reference
  |               help: 'r' is defined here
6 |     parameter q = 2.0;
  |               ------- .. to parameter 'q' defined here
  |
  = help: parameters may only refer to parameters (textually) defined before them

error: could not compile `lost_noise_table.va` due to 1 previous errors
"#,
    ),
    // b (iv): a later real as the first argument of $limit: that it is no branch probe is
    // not said
    (
        "lost_limit_probe",
        r#"`include "disciplines.vams"
module m(a, b);
    inout a, b;
    electrical a, b;
    parameter r = q;
    parameter q = 2.0;
    real v;
    analog begin
        v = $limit(r, "pnjlim", 1.0, 1.0);
        I(a, b) <+ V(a, b);
    end
endmodule
"#,
        r#"error: definition of 'r' references parameter 'q' defined afterwards
  --> lost_limit_probe.va:5:19
  |
5 |     parameter r = q;
  |               ----^
  |               |   |
  |               |   illegal reference
  |               help: 'r' is defined here
6 |     parameter q = 2.0;
  |               ------- .. to parameter 'q' defined here
  |
  = help: parameters may only refer to parameters (textually) defined before them

error: could not compile `lost_limit_probe.va` due to 1 previous errors
"#,
    ),
    // b (iv): a later real as the last argument of $table_model: it may be the name of the
    // file
    (
        "lost_table_source",
        r#"`include "disciplines.vams"
module m(a, b);
    inout a, b;
    electrical a, b;
    parameter r = q;
    parameter q = 2.0;
    real v;
    analog begin
        v = $table_model(1.0, r);
        I(a, b) <+ V(a, b);
    end
endmodule
"#,
        r#"error: definition of 'r' references parameter 'q' defined afterwards
  --> lost_table_source.va:5:19
  |
5 |     parameter r = q;
  |               ----^
  |               |   |
  |               |   illegal reference
  |               help: 'r' is defined here
6 |     parameter q = 2.0;
  |               ------- .. to parameter 'q' defined here
  |
  = help: parameters may only refer to parameters (textually) defined before them

error: could not compile `lost_table_source.va` due to 1 previous errors
"#,
    ),
];

/// The compiler refuses the source `name` of [`MESSAGES`] or of [`RULE`] and says exactly
/// what stands there
fn says(name: &str) {
    let &(_, text, expected) = MESSAGES.iter().chain(RULE).find(|case| case.0 == name).unwrap();
    let found = compile(name, text, COMPILE);
    assert_eq!((found.code, found.written), (Some(65), false), "{name}: {}", found.status);
    assert_eq!(found.text.trim_end(), expected.trim_end(), "{name}");
}

/// The parameters of a ring have no type, whatever stands beside the read in their values
#[test]
fn ring_has_no_type() {
    says("class_a_ring");
}

/// A parameter that reads itself has no type from the rest of its value
#[test]
fn read_of_itself_gives_no_type() {
    says("class_a_itself");
}

/// A ring through a range: the first one reads the second one in its range
#[test]
fn ring_through_a_range_has_no_type() {
    says("ring_through_a_range");
}

/// `abs()` of a later real parameter is no integer
#[test]
fn rest_of_the_value_gives_no_type() {
    says("class_b_type_of_the_rest");
}

/// The reader as the index of an array
#[test]
fn reader_as_an_index_has_the_order_error_alone() {
    says("class_b_index");
}

/// A later string plus an integer is no integer where `%s` takes it
#[test]
fn reader_in_a_display_task_has_the_order_error_alone() {
    says("class_b_strobe");
}

/// A parameter that reads the reader has no type from it
#[test]
fn reader_of_the_reader_has_no_type() {
    says("reader_of_the_reader");
}

/// An expression with the reader has no type
#[test]
fn expression_with_the_reader_has_no_type() {
    says("expression_with_it");
}

/// A list whose first value is the later one: no type is expected of the others
#[test]
fn list_that_begins_with_a_later_parameter_names_no_type() {
    says("class_c_list_first");
}

/// A list of strings with the later one: no type is found for it
#[test]
fn list_with_a_later_parameter_names_no_type() {
    says("class_c_list_second");
}

/// A call with the reader among its arguments: nothing is said of the arguments
#[test]
fn call_with_the_reader_names_no_type() {
    says("call_with_it");
}

/// An array without a type that is declared behind and given whole to a function: the
/// error of the order, and none of the type of its elements
#[test]
fn later_array_without_a_type_has_the_order_error() {
    says("class_d_array");
}

/// A later string that is used as a number: the error of the order alone
#[test]
fn use_of_the_reader_has_no_error_of_its_own() {
    says("class_e_use");
}

/// A ring of three: the last one reads the first one, which is declared before it, in a
/// condition between two strings. It has no type either, as each one of a ring
#[test]
fn every_parameter_of_a_ring_has_no_type() {
    says("ring_of_three");
}

/// The later one has a declared type: the reader has that type, and a use of it that
/// does not fit is said
#[test]
fn later_parameter_with_a_declared_type_gives_its_type() {
    says("later_typed");
}

/// The twin of a source of [`RULE`] with the reader `r`: the reader has a declared type
/// and a value that are valid where it is used, as an index. Nothing else differs: the
/// later parameter stays where it is, and every line keeps its number.
fn twin(text: &str) -> String {
    let reader = "    parameter r = q;\n";
    assert_eq!(text.matches(reader).count(), 1);
    text.replace(reader, "    parameter integer r = 1;\n")
}

/// The type mismatches among the messages `stderr`: each with its place and the lines of
/// the source that are shown under it
fn mismatches(stderr: &str) -> Vec<&str> {
    stderr.split("\n\n").filter(|message| message.starts_with("error: type mismatch")).collect()
}

/// A type mismatch that does not depend on the reader is said: the reader is the index of
/// an array, and the element does not fit where it is used, whatever the index is. The
/// same message stands at the same place for the twin of the source, where it is the
/// only one.
#[test]
fn a_message_that_does_not_depend_on_the_reader_stays() {
    for name in [
        "element_of_a_parameter_array",
        "element_of_a_variable_array",
        "element_as_an_index",
        "element_in_a_value",
    ] {
        says(name);
        let &(_, text, expected) = RULE.iter().find(|case| case.0 == name).unwrap();
        let independent = mismatches(expected);
        assert!(!independent.is_empty(), "{name}");
        let count = independent.len();
        let summary =
            format!("error: could not compile `{name}.va` due to {count} previous errors");
        let found = compile(name, &twin(text), COMPILE);
        assert_eq!((found.code, found.written), (Some(65), false), "{name}: {}", found.status);
        assert_eq!(
            found.text.trim_end(),
            format!("{}\n\n{summary}", independent.join("\n\n")),
            "the twin of {name}"
        );
    }
}

/// A read of a later parameter in the range alone gives no type either, and none to a
/// parameter that reads the reader
#[test]
fn read_in_the_range_gives_no_type() {
    says("range_reads_the_later_one");
}

/// A parameter that reads a parameter that reads a parameter that reads the reader has no
/// type: the rule holds to any depth, also where the type of a value does not depend on
/// the parameter that it reads
#[test]
fn reader_of_a_reader_has_no_type_to_any_depth() {
    says("reader_three_deep");
    says("reader_three_deep_of_any_value");
}

/// A parameter whose value has an error of its own has no type: a use of it, and of a sum
/// with it, is no type mismatch
#[test]
fn parameter_with_an_error_of_its_own_causes_no_mismatch() {
    says("error_of_its_own");
}

/// A parameter that reads one whose value has an error of its own keeps a type that does
/// not depend on it, as before: a comparison is an integer, and a use of it that does not
/// fit is said. (A comparison with the reader gives no type: see the test above.)
#[test]
fn reader_of_an_error_of_its_own_keeps_the_type_of_a_comparison() {
    says("error_of_its_own_beside_a_comparison");
}

/// An error that is no type mismatch by its name and follows from the type that the
/// reader had (that of the later parameter) is not said: the bounds of a string, the
/// argument of `$table_model` that is taken as an input or as no file, the argument of
/// `noise_table` that is no file, the first argument of `$limit` that is no branch probe
#[test]
fn error_that_follows_from_the_type_of_the_reader_is_not_said() {
    for name in [
        "lost_range_bounds",
        "lost_table_input",
        "lost_noise_table",
        "lost_limit_probe",
        "lost_table_source",
    ] {
        says(name);
    }
}

const ARRAY: &str = "parameter real arr[0:3] = '{1.0, 2.0, 3.0, 4.0};";
const RING: [&str; 2] = ["parameter p = q;", "parameter q = p;"];
const LATER_REAL: [&str; 2] = ["parameter p = q;", "parameter q = 1.5;"];
const LATER_STRING: [&str; 2] = ["parameter p = q;", "parameter q = \"abc\";"];
const SUM: &str =
    "analog function real fsum;\ninput v;\nreal v[0:1];\nfsum = v[0] + v[1];\nendfunction";
const OUTPUT: &str =
    "analog function real g;\noutput y;\nreal y;\nbegin\ny = 1.0;\ng = 2.0;\nend\nendfunction";
const THREE: &str =
    "analog function real h;\ninput u, v, w;\nreal u, v, w;\nh = u + v + w;\nendfunction";
const CONTRIBUTION: &str = "I(a, b) <+ V(a, b);";

/// The four uses of the parameter `name`: assigned to a string, with `%s`, as an index
/// and in a contribution
fn uses(name: &str) -> Vec<String> {
    vec![
        format!("s = {name};"),
        format!("$strobe(\"%s\", {name});"),
        format!("x = arr[{name}];"),
        format!("I(a, b) <+ {name} * V(a, b);"),
    ]
}

/// Sources in which a message named a type that is not there, as `[missing]`: (name,
/// declarations, statements). Each has a parameter without a type that reads itself, one
/// of a ring or one behind it, and a place where the type of that parameter, of a list
/// with it or of an array of such parameters was said.
fn not_named() -> Vec<(&'static str, Vec<&'static str>, Vec<String>)> {
    let own = |stmts: &[&str]| stmts.iter().map(|stmt| stmt.to_string()).collect::<Vec<_>>();
    let with = |front: &[&'static str], reader: [&'static str; 2]| {
        let mut decl = front.to_vec();
        decl.extend(reader);
        decl.extend(["string s;", "real x;", "integer n, fd;"]);
        decl
    };
    vec![
        ("list_of_itself", with(&[ARRAY, "parameter p = {p, \"x\"};"], ["", ""]), uses("p")),
        (
            "ring_with_a_list",
            with(&[ARRAY], ["parameter p = {q, \"x\"};", "parameter q = p;"]),
            uses("q"),
        ),
        (
            "list_later_first",
            with(&[ARRAY], ["parameter p = {q, \"x\"};", "parameter q = \"abc\";"]),
            uses("p"),
        ),
        (
            "list_later_second",
            with(&[ARRAY], ["parameter p = {\"x\", q};", "parameter q = 1.5;"]),
            uses("p"),
        ),
        (
            "list_of_the_reader",
            with(
                &[ARRAY, "parameter p = q;", "parameter q = 1.5;"],
                ["parameter r = {p, \"x\"};", ""],
            ),
            uses("r"),
        ),
        ("net_ring", with(&[], RING), own(&["x = V(p);", CONTRIBUTION])),
        ("net_later", with(&[], LATER_REAL), own(&["x = V(p, a);", CONTRIBUTION])),
        ("variable_ring", with(&[], RING), own(&["n = $fgets(p, fd);", CONTRIBUTION])),
        ("output_later", with(&[OUTPUT], LATER_STRING), own(&["x = g(p);", CONTRIBUTION])),
        ("arguments_ring", with(&[THREE], RING), own(&["x = h(p, \"a\", \"b\");", CONTRIBUTION])),
        (
            "arguments_sum_later",
            with(&[THREE], LATER_STRING),
            own(&["x = h(p + 1, \"a\", \"b\");", CONTRIBUTION]),
        ),
        (
            "case_ring",
            with(&[], RING),
            own(&["case (p)", "a: x = 1.0;", "default: x = 2.0;", "endcase", CONTRIBUTION]),
        ),
        (
            "case_later",
            with(&[], LATER_REAL),
            own(&["case (p)", "a: x = 1.0;", "default: x = 2.0;", "endcase", CONTRIBUTION]),
        ),
        (
            "bound_ring",
            with(&[], ["parameter p = q from [0:a];", "parameter q = p;"]),
            own(&["I(a, b) <+ p * V(a, b);"]),
        ),
        (
            "bound_later",
            with(&[], ["parameter p = q from [0:a];", "parameter q = \"abc\";"]),
            own(&["I(a, b) <+ p * V(a, b);"]),
        ),
        (
            "arrays_ring",
            with(
                &[SUM, "real y[0:1];"],
                ["parameter ua[0:1] = '{ub[0], 1.0};", "parameter ub[0:1] = '{ua[0], 1.0};"],
            ),
            own(&["y = ua;", "x = fsum(ub);", "I(a, b) <+ x * V(a, b);"]),
        ),
        (
            "array_itself",
            with(&[SUM, "real y[0:1];"], ["parameter ua[0:1] = '{fsum(ua), 1.0};", ""]),
            own(&["y = ua;", "I(a, b) <+ ua[0] * V(a, b);"]),
        ),
        (
            "arrays_later",
            with(&[SUM, "real y[0:1];"], ["parameter ua[0:1] = '{q, 1.0};", "parameter q = 1.5;"]),
            own(&["y = ua;", "x = fsum(ua);", "I(a, b) <+ x * V(a, b);"]),
        ),
        ("event_later", with(&[], LATER_REAL), own(&["-> p;", CONTRIBUTION])),
        ("scan_ring", with(&[], RING), own(&["n = $sscanf(\"1\", \"%d\", p);", CONTRIBUTION])),
        (
            "filter_ring",
            with(&[], RING),
            own(&["I(a, b) <+ laplace_nd(V(a, b), {p, 1.0}, {1.0, 2.0});"]),
        ),
        (
            "list_in_strobe_later",
            with(&[], LATER_STRING),
            own(&["$strobe(\"%s\", {\"x\", p});", CONTRIBUTION]),
        ),
        ("list_to_string_later", with(&[], LATER_REAL), own(&["s = {p, \"x\"};", CONTRIBUTION])),
    ]
}

/// No message of the compiler names a type as `[missing]`: of the sources of
/// [`not_named`] and of [`MESSAGES`]. Each of them is refused with the error of the order.
#[test]
fn no_message_names_a_missing_type() {
    let mut texts: Vec<(String, String)> = Vec::new();
    for (name, decl, stmts) in not_named() {
        let text = format!(
            "{HEAD}module m(a, b);\ninout a, b;\nelectrical a, b;\n{}\nanalog begin\n{}\nend\nendmodule\n",
            decl.join("\n"),
            stmts.join("\n")
        );
        texts.push((format!("named_{name}"), text));
    }
    for (name, text, _) in MESSAGES {
        texts.push((format!("named_{name}"), text.to_string()));
    }
    let mut wrong = Vec::new();
    for (name, text) in texts {
        let found = compile(&name, &text, COMPILE);
        let order = found
            .errors
            .iter()
            .any(|error| error.contains("defined afterwards") || error.contains("itself"));
        let named = found.text.lines().find(|line| line.contains("[missing]"));
        if (found.code, found.written, order) != (Some(65), false, true) || named.is_some() {
            wrong.push(format!("{name}: {}, the order error: {order}, {named:?}", found.status));
        }
    }
    assert_eq!(wrong, [""; 0]);
}
