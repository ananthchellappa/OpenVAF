//! A call of an analog function that stands more than 10,000 levels deep, counted through
//! the functions that call it, is refused with one error that names the function and the
//! module. The limit is that of the compiler.
//!
//! The compiler puts the statements of an analog function where the function is called.
//! So the lowering, which calls itself once for each statement in a statement and for
//! each operand of an expression, goes as deep as all the functions on the way to a call
//! together. Each function of a chain can be within the limit of the nesting of a source
//! and the chain far beyond it: 30 functions that each call the next one as the first of
//! 9,900 terms of a sum were 297,000 levels, and the compiler was stopped by the system
//! on its stack of 256 megabytes (debug build), as it was by 30 functions of 4,900 calls
//! of `exp` in one another.
//!
//! A level is a statement or an expression that the lowering is in. Of
//! `analog begin x = f(V(a, b)); end` the block is level 1, the assignment level 2 and
//! the call level 3; in a function that is called at level L its statement is level
//! L + 1. Parentheses are no level and a call is one level (the limit of the nesting
//! counts the nodes of the syntax tree, which has two for a call). The value of a
//! parameter and the first value of a variable are level 1.
//!
//! The error names the first call that is too deep where it is written: the file, the
//! line and the column, with the line of the source. The lowering ends there: a text in
//! which thousands of paths lead to such a call is refused as soon as one with one path.
//!
//! The deep texts here need an address space of 4 GiB, or no limit of it (`ulimit -v`):
//! under a smaller limit the compiler does not take its large stack, the whole compile is
//! on its first thread, and a chain overflows the stack of that thread (8 megabytes) long
//! before level 10,000. There the compiler is stopped by the system, as it was before
//! there was this limit of the calls.
//!
//! The compiler is run as a process of its own: where the system stops it, that is a
//! status here and not the end of the tests. It writes no core file.

use std::fs::File;
use std::io::{BufRead, BufReader};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::Duration;

/// A call at this level is compiled, a deeper one is refused
const LIMIT: usize = 10_000;

/// The note below the error
const NOTE: &str = "the compiler puts the statements of an analog function where it is called";

fn dir() -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("function_chain_limit");
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// How the compiler is run
#[derive(Clone, Copy)]
struct Run {
    args: &'static [&'static str],
    /// The number of threads that generate code (`RAYON_NUM_THREADS`)
    workers: u32,
    /// The limit of the address space in kilobytes (`ulimit -v`), with a stack of 8
    /// megabytes for the first thread of the compiler (`ulimit -s`); on Unix only. From
    /// 4 GiB on (4,194,304) the compiler takes its large stack, and a call at level
    /// 10,000 compiles. Under a smaller limit the compile has those 8 megabytes: a sum of
    /// 1,000 terms fills them by itself, and a chain of functions of two terms at about
    /// 3,500 levels (debug build).
    address_space: Option<u64>,
}

const DEFAULT: Run = Run { args: &[], workers: 2, address_space: None };
const HIDDEN_STATE: Run = Run { args: &["-s"], ..DEFAULT };
const NOT_OPTIMISED: Run = Run { args: &["-O", "0"], ..DEFAULT };
const RUNS: [(Run, &str); 3] = [(DEFAULT, "d"), (HIDDEN_STATE, "s"), (NOT_OPTIMISED, "o0")];

/// The command of the compiler under the limits of `run`. No core file is written where
/// the system stops the compiler.
#[cfg(unix)]
fn compiler(run: Run) -> Command {
    let limits =
        run.address_space.map_or(String::new(), |kb| format!("ulimit -s 8192; ulimit -v {kb}; "));
    let mut compiler = Command::new("sh");
    compiler.arg("-c").arg(format!("ulimit -c 0; {limits}exec \"$@\"")).arg("sh");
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
    /// The library, where one was written
    library: Option<Vec<u8>>,
    /// The lines of its messages that begin with `error`, without colours
    errors: Vec<String>,
    /// The first 40 lines of its messages
    messages: String,
    /// The place that its first message names, behind `-->`, without the folder of the
    /// source
    place: Option<String>,
    /// The files `<name>.o…` that are left, without the library
    left: Vec<String>,
}

/// What a run of the compiler took: the time of the processor in ticks of the clock of
/// the system, and the most address space that it had, in kilobytes. Read from `/proc`
/// while the compiler runs (Linux only; nothing is read elsewhere).
#[derive(Clone, Copy, Debug, Default)]
struct Cost {
    ticks: u64,
    peak_kb: u64,
}

impl Cost {
    /// Reads what the process has taken so far. What cannot be read stays as it is: a
    /// process that has ended has no address space any more, and its time is complete.
    fn read(&mut self, process: u32) {
        if !cfg!(target_os = "linux") {
            return;
        }
        // behind the name of the program, which is in parentheses: the state and ten
        // numbers, then the time as a user and the time in the system
        let stat = std::fs::read_to_string(format!("/proc/{process}/stat")).unwrap_or_default();
        let fields = stat.rsplit_once(')').map_or("", |(_, fields)| fields);
        let times: Vec<u64> =
            fields.split_whitespace().skip(11).take(2).filter_map(|it| it.parse().ok()).collect();
        if let [user, system] = times[..] {
            self.ticks = user + system;
        }
        let status = std::fs::read_to_string(format!("/proc/{process}/status")).unwrap_or_default();
        let peak = status.lines().find_map(|line| line.strip_prefix("VmPeak:"));
        let peak = peak.map(|peak| peak.trim().trim_end_matches("kB").trim().parse::<u64>());
        if let Some(Ok(peak)) = peak {
            self.peak_kb = peak;
        }
    }

    fn is_more_than(self, most: Cost) -> bool {
        self.ticks > most.ticks || self.peak_kb > most.peak_kb
    }
}

/// Runs the compiler on `text` as `<name>.va`. The library is `<name>.osdi`; it and the
/// source are removed, and so are the object files that a compiler leaves behind when it
/// is stopped.
fn compile(name: &str, text: &str, run: Run) -> Outcome {
    compile_watched(name, text, run, None).0
}

/// [`compile`], with what the run took where `most` is given: the compiler is then looked
/// at while it runs, and stopped as soon as it has taken more than `most`.
fn compile_watched(name: &str, text: &str, run: Run, most: Option<Cost>) -> (Outcome, Cost) {
    let dir = dir();
    let source = dir.join(format!("{name}.va"));
    let lib = dir.join(format!("{name}.osdi"));
    let stderr = dir.join(format!("{name}.stderr"));
    std::fs::write(&source, text).unwrap();
    let _ = std::fs::remove_file(&lib);

    let mut compiler = compiler(run);
    compiler.args(run.args).arg("-o").arg(&lib).arg(&source).env("NO_COLOR", "1");
    compiler.env("RAYON_NUM_THREADS", run.workers.to_string());
    let mut compiler =
        compiler.stdout(Stdio::null()).stderr(File::create(&stderr).unwrap()).spawn().unwrap();
    let mut cost = Cost::default();
    let status = match most {
        None => compiler.wait().unwrap(),
        Some(most) => loop {
            cost.read(compiler.id());
            if let Some(status) = compiler.try_wait().unwrap() {
                break status;
            }
            if cost.is_more_than(most) {
                let _ = compiler.kill();
                break compiler.wait().unwrap();
            }
            std::thread::sleep(Duration::from_millis(5));
        },
    };

    let library = std::fs::read(&lib).ok();
    let folder = format!("{}/", dir.canonicalize().unwrap().display());
    let (mut errors, mut messages, mut place) = (Vec::new(), String::new(), None);
    for (number, line) in BufReader::new(File::open(&stderr).unwrap()).lines().enumerate() {
        let line = line.unwrap().replace(&folder, "");
        if number < 40 {
            messages.push_str(&line);
            messages.push('\n');
        }
        if place.is_none() {
            place = line.trim_start().strip_prefix("--> ").map(str::to_owned);
        }
        if line.starts_with("error") {
            errors.push(line);
        }
    }
    for file in [&source, &lib, &stderr] {
        let _ = std::fs::remove_file(file);
    }
    let mut left = Vec::new();
    for entry in std::fs::read_dir(&dir).unwrap() {
        let entry = entry.unwrap();
        let file = entry.file_name().to_string_lossy().into_owned();
        if file.starts_with(&format!("{name}.o")) {
            let _ = std::fs::remove_file(entry.path());
            left.push(file);
        }
    }
    left.sort();
    let (code, status) = (status.code(), status.to_string());
    (Outcome { code, status, library, errors, messages, place, left }, cost)
}

/// `text` compiles: the compiler ends with status 0 and without an error, has written the
/// library, which is returned, and has left no other file
fn compiles(name: &str, text: &str, run: Run) -> Vec<u8> {
    let found = compile(name, text, run);
    assert_eq!(found.code, Some(0), "{name}: {}: {}", found.status, found.messages);
    assert_eq!(found.errors, [""; 0], "{name}");
    assert_eq!(found.left, [""; 0], "{name}: {}", found.messages);
    found.library.unwrap_or_else(|| panic!("{name}: no library: {}", found.messages))
}

/// Where a function of `module` calls `callee` in `text`: the line and the column, both
/// counted from 1. The functions of a chain call the next one with `v`.
fn place_of_call(text: &str, callee: &str, module: &str) -> (usize, usize) {
    let module = text.find(&format!("module {module}(")).expect("the text has the module");
    let call = text[module..].find(&format!("{callee}(v)")).expect("the module has the call");
    let before = &text[..module + call];
    (before.matches('\n').count() + 1, before.len() - before.rfind('\n').map_or(0, |at| at + 1) + 1)
}

/// `text` is refused with the one error of a call of `function` in `module` that is too
/// deep, which names the place of the call: status 65, no library, no other file, and no
/// other error
fn refused(name: &str, text: &str, run: Run, function: &str, module: &str) -> Outcome {
    let found = compile(name, text, run);
    is_refused(name, text, &found, function, module);
    found
}

/// What [`refused`] asks of the compile of `text` that ended as `found`
fn is_refused(name: &str, text: &str, found: &Outcome, function: &str, module: &str) {
    let error = format!(
        "error: the call of analog function '{function}' in module '{module}' is nested more \
         than 10000 levels deep"
    );
    let last = format!("error: could not compile `{name}.va` due to 1 previous errors");
    assert_eq!(found.code, Some(65), "{name}: {}: {}", found.status, found.messages);
    assert_eq!(found.errors.len(), 2, "{name}: {:?}", found.errors);
    assert_eq!(found.errors[0], error, "{name}");
    assert!(found.errors[1].starts_with(&last), "{name}: {}", found.errors[1]);
    assert!(found.messages.contains(NOTE), "{name}: {}", found.messages);
    assert!(!found.messages.contains("panicked"), "{name}: {}", found.messages);
    assert!(found.library.is_none(), "{name}: a library was written");
    assert_eq!(found.left, [""; 0], "{name}");
    let (line, column) = place_of_call(text, function, module);
    assert_eq!(found.place, Some(format!("{name}.va:{line}:{column}")), "{name}");
}

/// Where a function calls the next one of a chain
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Form {
    /// `f = g(v) + 1.0 + 1.0`: the first of `count` terms, the left operand of each sum
    Left,
    /// `f = 1.0 + (1.0 + (g(v)))`: the last of `count` terms, the right operand of each
    Right,
    /// `f = exp(exp(g(v)))`: the argument of `count` calls of a function of the standard
    Exp,
    /// `f = - - g(v)`
    Neg,
    /// `f = id(id(g(v)))`: the argument of `count` calls of an analog function
    Arg,
    /// `begin f = 0.0; if (1.0 > 0.0) if (g(v) > 0.0) f = 1.0; end`: the condition of the
    /// innermost of `count` statements `if`
    Cond,
    /// `begin f = 0.0; if (1.0 > 0.0) if (1.0 > 0.0) f = g(v); end`: in `count` of them
    Ifs,
    /// `begin begin f = g(v); end end`
    Blocks,
    /// `f = pick(y[pick(y[g(v)], 0)], 0)`: the index of an element of an array that is an
    /// output argument of `count` calls of an analog function. The functions of such a
    /// chain are integers.
    Index,
    /// `f = g(v) + g(0.5 * v)`: twice, whatever `count` is. Each such function doubles the
    /// number of the paths that lead to what is called below it.
    Twice,
}

use Form::*;

const FORMS: [Form; 9] = [Left, Right, Exp, Neg, Arg, Cond, Ifs, Blocks, Index];

impl Form {
    /// The statement of the function `name` that calls `callee` under `count` repetitions
    fn stmt(self, count: usize, name: &str, callee: &str) -> String {
        let call = format!("{callee}(v)");
        match self {
            Left => format!("{name} = {call}{};", " + 1.0".repeat(count - 1)),
            Right => {
                format!("{name} = {}{call}{};", "1.0 + (".repeat(count - 1), ")".repeat(count - 1))
            }
            Exp => format!("{name} = {}{call}{};", "exp(".repeat(count), ")".repeat(count)),
            Neg => format!("{name} = {}{call};", "- ".repeat(count)),
            Arg => format!("{name} = {}{call}{};", "id(".repeat(count), ")".repeat(count)),
            Cond => format!(
                "begin {name} = 0.0; {}if ({call} > 0.0) {name} = 1.0; end",
                "if (1.0 > 0.0) ".repeat(count - 1)
            ),
            Ifs => {
                format!(
                    "begin {name} = 0.0; {}{name} = {call}; end",
                    "if (1.0 > 0.0) ".repeat(count)
                )
            }
            Blocks => format!("{}{name} = {call};{}", "begin ".repeat(count), " end".repeat(count)),
            Index => {
                format!("{name} = {}{call}{};", "pick(y[".repeat(count), "], 0)".repeat(count))
            }
            Twice => format!("{name} = {call} + {callee}(0.5 * v);"),
        }
    }

    /// How many levels the call of `callee` is deeper than the call of the function that
    /// it stands in
    fn levels(self, count: usize) -> usize {
        match self {
            // the assignment, a sum for each term but one, the call
            Left | Right => count + 1,
            // the assignment, the calls or signs, the call
            Exp | Neg | Arg | Index => count + 2,
            // the blocks, the assignment, the call
            Blocks => count + 2,
            // the block, the statements `if`, the comparison, the call
            Cond => count + 3,
            // the block, the statements `if`, the assignment, the call
            Ifs => count + 3,
            // the assignment, the sum, the call
            Twice => 3,
        }
    }

    /// The repetitions of `hops` functions with which `f0` is called at `level`, when the
    /// first of them is called at level 3
    fn counts(self, level: usize, hops: usize) -> Vec<(Form, usize)> {
        let all = level - 3 - hops * self.levels(0);
        (0..hops).map(|hop| (self, all / hops + usize::from(hop < all % hops))).collect()
    }
}

/// The analog functions of a chain and the levels of their calls
struct Chain {
    /// The functions, each declared in front of the one that calls it
    functions: String,
    /// The function at the top, which the module calls
    top: String,
    /// What the module calls it with
    argument: &'static str,
    /// The function that each of them calls with its level, from the top down, when the
    /// function at the top is called at the level `first`
    calls: Vec<(String, usize)>,
}

/// The analog function `name` of the type `ty` with the argument `v`
fn function(ty: &str, name: &str, decl: &str, stmt: &str) -> String {
    format!("analog function {ty} {name};\ninput v;\n{ty} v;\n{decl}{stmt}\nendfunction\n")
}

/// Gives its second argument back and writes its first one
const PICK: &str = "analog function integer pick;\noutput o;\ninput k;\nreal o;\ninteger k;\n\
                    begin o = 0.0; pick = k; end\nendfunction\n";

/// `f0`, whose value is `leaf`, and a function for each of `hops`, from the top down: the
/// first one is `f<hops.len()>`, and each calls the function with the next smaller number
fn chain(hops: &[(Form, usize)], leaf: &str, first: usize) -> Chain {
    let integer = hops.iter().any(|&(form, _)| form == Index);
    let ty = if integer { "integer" } else { "real" };
    let mut functions = vec![function(ty, "f0", "", &format!("f0 = {leaf};"))];
    if hops.iter().any(|&(form, _)| form == Arg) {
        functions.push(function(ty, "id", "", "id = v;"));
    }
    if integer {
        functions.push(PICK.to_owned());
    }
    let (mut callers, mut calls, mut level) = (Vec::new(), Vec::new(), first);
    for (k, &(form, count)) in hops.iter().enumerate() {
        let (name, callee) = (format!("f{}", hops.len() - k), format!("f{}", hops.len() - k - 1));
        let decl = if form == Index { "real y[0:1];\n" } else { "" };
        callers.push(function(ty, &name, decl, &form.stmt(count, &name, &callee)));
        level += form.levels(count);
        calls.push((callee, level));
    }
    functions.extend(callers.into_iter().rev());
    let argument = if integer { "1" } else { "V(a, b)" };
    Chain { functions: functions.concat(), top: format!("f{}", hops.len()), argument, calls }
}

/// `count` functions that each call the next one as the first of `terms` terms of a sum
fn sums(count: usize, terms: usize) -> Chain {
    chain(&vec![(Left, terms); count], "v + 1.0", 3)
}

const HEAD: &str = "`include \"disciplines.vams\"\n";

/// The module `name(a, b)` with the variable `x`, which is the current from `a` to `b`,
/// the declarations `decl` and the statements `body` of its analog block
fn module(name: &str, decl: &str, body: &str) -> String {
    format!(
        "module {name}(a, b);\ninout a, b;\nelectrical a, b;\nreal x;\n{decl}analog begin\n\
         {body}I(a, b) <+ x;\nend\nendmodule\n"
    )
}

/// The module `name` that calls the function at the top of `chain`, with the potential
/// where it is real: that call is level 3
fn calls_chain(name: &str, chain: &Chain) -> String {
    module(name, &chain.functions, &format!("x = {}({});\n", chain.top, chain.argument))
}

/// The first call of `chain` that is deeper than the limit
fn first_too_deep(chain: &Chain) -> &str {
    &chain.calls.iter().find(|(_, level)| *level > LIMIT).expect("a call is too deep").0
}

/// The levels as this file counts them, for the texts of the tests below
#[test]
fn levels_of_the_calls() {
    let levels = |chain: &Chain| chain.calls.iter().map(|call| call.1).collect::<Vec<_>>();
    assert_eq!(levels(&sums(3, 5000)), [5004, 10_005, 15_006]);
    assert_eq!(first_too_deep(&sums(3, 5000)), "f1");
    assert_eq!(levels(&sums(2, 4000)), [4004, 8005]);
    assert_eq!(levels(&sums(30, 9900))[..2], [9904, 19_805]);
    assert_eq!(first_too_deep(&sums(30, 9900)), "f28");
    for form in FORMS {
        for level in [LIMIT, LIMIT + 1] {
            for hops in [3, 100] {
                let chain = chain(&form.counts(level, hops), "v + 1.0", 3);
                assert_eq!(chain.calls.last().unwrap().1, level, "{form:?}");
            }
        }
    }
    assert_eq!(Left.counts(LIMIT, 3), [(Left, 3332), (Left, 3331), (Left, 3331)]);
    for form in [Exp, Arg] {
        assert_eq!(levels(&chain(&heaviest_hops(form, LIMIT), "v", 3)), [5000, 9997, 10_000]);
    }
}

/// Three functions of 5,000 terms: the third call is at level 10,005
#[test]
fn three_functions_of_5000_terms_are_refused() {
    let source = format!("{HEAD}{}", calls_chain("m", &sums(3, 5000)));
    for (run, options) in RUNS {
        refused(&format!("sums_3_5000_{options}"), &source, run, "f1", "m");
    }
}

/// This filled the stack of the compile: 297,000 levels
#[test]
fn thirty_functions_of_9900_terms_are_refused() {
    let source = format!("{HEAD}{}", calls_chain("m", &sums(30, 9900)));
    refused("sums_30_9900", &source, DEFAULT, "f28", "m");
}

/// Two functions of 4,000 terms are 8,005 levels: the same library with one, two and
/// twenty threads that generate code
#[test]
fn two_functions_of_4000_terms_compile() {
    let source = format!("{HEAD}{}", calls_chain("m", &sums(2, 4000)));
    for (run, options) in RUNS {
        compiles(&format!("sums_2_4000_{options}"), &source, run);
    }
    let libraries =
        [1, 2, 20].map(|workers| compiles("sums_2_4000", &source, Run { workers, ..DEFAULT }));
    assert!(libraries[0] == libraries[1] && libraries[1] == libraries[2]);
}

/// The call of `f0` at level 10,000 compiles, and at level 10,001 it is refused, with the
/// call at the bottom of `form` in each of three functions (of a hundred for `Index`,
/// which is too many nodes of the syntax tree for a third of the levels in one function)
fn at_the_limit(form: Form) {
    let label = format!("{form:?}").to_lowercase();
    let hops = if form == Index { 100 } else { 3 };
    let chain_at = chain(&form.counts(LIMIT, hops), "v + 1.0", 3);
    let source = format!("{HEAD}{}", calls_chain("m", &chain_at));
    compiles(&format!("{label}_at"), &source, NOT_OPTIMISED);
    let chain_over = chain(&form.counts(LIMIT + 1, hops), "v + 1.0", 3);
    let source = format!("{HEAD}{}", calls_chain("m", &chain_over));
    refused(&format!("{label}_over"), &source, NOT_OPTIMISED, "f0", "m");
}

#[test]
fn call_in_the_left_operand_at_the_limit() {
    at_the_limit(Left);
}

#[test]
fn call_in_the_right_operand_at_the_limit() {
    at_the_limit(Right);
}

#[test]
fn call_in_the_argument_of_exp_at_the_limit() {
    at_the_limit(Exp);
}

#[test]
fn call_behind_signs_at_the_limit() {
    at_the_limit(Neg);
}

#[test]
fn call_in_the_argument_of_an_analog_function_at_the_limit() {
    at_the_limit(Arg);
}

#[test]
fn call_in_the_index_of_an_output_argument_at_the_limit() {
    at_the_limit(Index);
}

#[test]
fn call_in_a_condition_at_the_limit() {
    at_the_limit(Cond);
}

#[test]
fn call_in_nested_ifs_at_the_limit() {
    at_the_limit(Ifs);
}

#[test]
fn call_in_nested_blocks_at_the_limit() {
    at_the_limit(Blocks);
}

/// `f1` is called by the module, at level 3, and by `f2` at level 10,005: one error
#[test]
fn function_that_is_called_from_two_places_is_refused_once() {
    let chain = sums(3, 5000);
    let body = "x = f1(V(a, b));\nx = x + f3(V(a, b));\n";
    let source = format!("{HEAD}{}", module("m", &chain.functions, body));
    refused("two_places", &source, DEFAULT, "f1", "m");
}

/// The chain is called twice, and its third call is too deep each time: one error
#[test]
fn two_calls_that_are_too_deep_are_one_error() {
    let chain = sums(3, 5000);
    let body = "x = f3(V(a, b));\nx = x + f3(V(a, b));\n";
    let source = format!("{HEAD}{}", module("m", &chain.functions, body));
    refused("two_calls", &source, DEFAULT, "f1", "m");
}

/// Two modules with functions of the same names, of which `deep` has the chain that is
/// too deep: the error names it, whichever comes first, nothing names the other one, and
/// there is no library
#[test]
fn module_that_is_too_deep_is_named() {
    let shallow = calls_chain("shallow", &sums(2, 4000));
    let deep = calls_chain("deep", &sums(3, 5000));
    for (name, modules) in [("deep_first", [&deep, &shallow]), ("deep_last", [&shallow, &deep])] {
        let source = format!("{HEAD}{}{}", modules[0], modules[1]);
        let found = refused(name, &source, DEFAULT, "f1", "deep");
        assert!(!found.messages.contains("shallow"), "{name}: {}", found.messages);
    }
}

/// The call in the value of a parameter, in the bound of its range and in the first value
/// of a variable is level 1: the third call of the chain is at level 10,003
#[test]
fn chain_in_a_value_of_a_declaration_is_refused() {
    let chain = sums(3, 5000);
    let declarations = [
        ("parameter", "parameter real q = f3(1.0);\n"),
        ("localparam", "localparam real q = f3(1.0);\n"),
        ("range", "parameter real q = 1.0 from [f3(-1.0e30):inf);\n"),
        ("variable", "real q = f3(1.0);\n"),
    ];
    for (name, declaration) in declarations {
        let decl = format!("{}{declaration}", chain.functions);
        let source = format!("{HEAD}{}", module("m", &decl, "x = q * V(a, b);\n"));
        for (run, options) in [(DEFAULT, "d"), (HIDDEN_STATE, "s")] {
            refused(&format!("{name}_{options}"), &source, run, "f1", "m");
        }
    }
}

/// The call of `f0` in the value of a parameter and in the first value of a variable at
/// level 10,000 compiles, and at level 10,001 it is refused
#[test]
fn chain_in_a_value_of_a_declaration_at_the_limit() {
    for (name, declaration) in [("parameter", "parameter real q"), ("variable", "real q")] {
        for (label, level) in [("at", LIMIT), ("over", LIMIT + 1)] {
            // the function at the top is called at level 1, not 3
            let chain = chain(&Left.counts(level + 2, 3), "v + 1.0", 1);
            assert_eq!(chain.calls.last().unwrap().1, level);
            let decl = format!("{}{declaration} = f3(1.0);\n", chain.functions);
            let source = format!("{HEAD}{}", module("m", &decl, "x = q * V(a, b);\n"));
            for (run, options) in [(DEFAULT, "d"), (HIDDEN_STATE, "s")] {
                let name = format!("{name}_{label}_{options}");
                if level > LIMIT {
                    refused(&name, &source, run, "f0", "m");
                } else {
                    compiles(&name, &source, run);
                }
            }
        }
    }
}

/// A chain that is too deep and that nothing calls is no error: `f1` is called at level 3
#[test]
fn chain_that_is_not_called_compiles() {
    let chain = sums(3, 5000);
    let source = format!("{HEAD}{}", module("m", &chain.functions, "x = f1(V(a, b));\n"));
    compiles("not_called", &source, DEFAULT);
}

/// The whole message of the error, for a chain whose terms stand on lines of their own:
/// the call of `f0` in `f1` is the first one that is too deep, at level 10,001
#[test]
fn message_of_the_error() {
    let chain = chain(&Left.counts(LIMIT + 1, 3), "v + 1.0", 3);
    let functions = chain.functions.replace(" + 1.0", "\n+ 1.0");
    let body = format!("x = {}({});\n", chain.top, chain.argument);
    let source = format!("{HEAD}{}", module("m", &functions, &body));
    assert_eq!(place_of_call(&source, "f0", "m"), (15, 6));
    let expected = [
        "error: the call of analog function 'f0' in module 'm' is nested more than 10000 levels \
         deep",
        "   --> NAME.va:15:6",
        "   |",
        "15 | f1 = f0(v)",
        "   |      ^^^^^ this call is at level 10001",
        "   |",
        "   = the compiler puts the statements of an analog function where it is called: the \
         levels are the statements and expressions around the call, and around the call of each \
         function on the way to it",
        "",
        "error: could not compile `NAME.va` due to 1 previous errors",
        "",
    ];
    for (run, options) in RUNS {
        let name = format!("message_{options}");
        let found = compile(&name, &source, run);
        let found_lines: Vec<&str> = found.messages.lines().collect();
        let expected: Vec<String> = expected.iter().map(|it| it.replace("NAME", &name)).collect();
        assert_eq!(found_lines, expected, "{name}");
        assert_eq!(found.code, Some(65), "{name}: {}", found.status);
        assert!(found.library.is_none(), "{name}: a library was written");
        assert_eq!(found.left, [""; 0], "{name}");
    }
}

/// 4,096 paths lead to the call that is too deep: each of the twelve functions at the top
/// calls the next one twice. The lowering ends at the first such call, so the text is
/// refused in the time of the same text with one path (within three times its time of
/// the processor) and with its address space (less than 1 GiB more). Before, every path
/// was lowered to its end: about ten thousand levels each.
#[test]
fn many_paths_to_a_call_that_is_too_deep_cost_what_one_costs() {
    let text = |top: (Form, usize)| {
        let mut hops = vec![top; 12];
        // the first of the three functions below them is called at level 3 + 12 * 3
        hops.extend(Left.counts(LIMIT + 1 - 36, 3));
        let chain = chain(&hops, "v + 1.0", 3);
        assert_eq!(chain.calls.last().unwrap().1, LIMIT + 1);
        assert_eq!(first_too_deep(&chain), "f0");
        format!("{HEAD}{}", calls_chain("m", &chain))
    };
    let (one, many) = (text((Left, 2)), text((Twice, 1)));
    for (run, options) in [(DEFAULT, "d"), (HIDDEN_STATE, "s")] {
        let unlimited = Cost { ticks: u64::MAX, peak_kb: u64::MAX };
        let name_of_one = format!("paths_1_{options}");
        let (found_one, of_one) = compile_watched(&name_of_one, &one, run, Some(unlimited));
        // a tenth of a second at least, where the clock has a hundred ticks a second
        let most = Cost { ticks: 3 * of_one.ticks.max(10), peak_kb: of_one.peak_kb + (1 << 20) };
        let name_of_many = format!("paths_4096_{options}");
        let (found_many, of_many) = compile_watched(&name_of_many, &many, run, Some(most));
        eprintln!("paths_{options}: one path {of_one:?}, 4096 paths {of_many:?}");
        let stopped = of_many.is_more_than(most);
        assert!(!stopped, "{name_of_many}: stopped at {of_many:?}; one path took {of_one:?}");
        is_refused(&name_of_one, &one, &found_one, "f0", "m");
        is_refused(&name_of_many, &many, &found_many, "f0", "m");
    }
}

/// Under a limit of the address space. From 4 GiB on the compiler takes its large stack:
/// the call at level 10,000 compiles to the library that it is without a limit. Below
/// 4 GiB the compile has the stack of the first thread, 8 megabytes: four functions of
/// 500 terms, 2,007 levels, compile to the library that they are without a limit.
#[cfg(unix)]
#[test]
fn chains_under_a_limit_of_the_address_space_compile() {
    let at_the_limit = chain(&Left.counts(LIMIT, 3), "v + 1.0", 3);
    let texts = [
        ("at", calls_chain("m", &at_the_limit), 4 << 20),
        ("sums_4_500", calls_chain("m", &sums(4, 500)), 3_500_000),
    ];
    for (label, text, kilobytes) in texts {
        // one name: the name of a library is among its bytes
        let (name, source) = (format!("limit_{label}"), format!("{HEAD}{text}"));
        let free = compiles(&name, &source, DEFAULT);
        let limited = Run { address_space: Some(kilobytes), ..DEFAULT };
        assert!(free == compiles(&name, &source, limited), "{name}: under {kilobytes} kB");
    }
}

/// The functions of the heaviest chains that are known, with `f0` called at `level`: the
/// call of an analog function in the index of an output argument of one (`Index`: 100
/// functions) or in an argument of one (`Arg`), and a call of `exp` in a call of `exp`
/// (`Exp`): two functions of 4,995 of them, which is the limit of the nesting of a
/// source, and one of one or two
fn heaviest_hops(form: Form, level: usize) -> Vec<(Form, usize)> {
    match form {
        Exp | Arg => vec![(form, 4995), (form, 4995), (form, level - 9999)],
        _ => form.counts(level, 100),
    }
}

/// Such a chain, and `f0` is 4,996 calls of `exp` in one another, which is the limit of
/// the nesting of a source: 14,998 levels in all with `f0` called at level 10,000
fn heaviest(form: Form, level: usize) -> String {
    let leaf = format!("{}v{}", "exp(".repeat(4996), ")".repeat(4996));
    format!("{HEAD}{}", calls_chain("m", &chain(&heaviest_hops(form, level), &leaf, 3)))
}

const HEAVIEST: [(Form, &str); 3] = [(Index, "index"), (Arg, "arg"), (Exp, "exp")];

#[test]
fn heaviest_chains_at_the_limit_compile() {
    if stdx::skip_slow_tests() {
        return;
    }
    for (form, label) in HEAVIEST {
        for (run, options) in RUNS {
            compiles(&format!("heaviest_{label}_at_{options}"), &heaviest(form, LIMIT), run);
        }
    }
}

#[test]
fn heaviest_chains_over_the_limit_are_refused() {
    if stdx::skip_slow_tests() {
        return;
    }
    for (form, label) in HEAVIEST {
        let name = format!("heaviest_{label}_over");
        refused(&name, &heaviest(form, LIMIT + 1), NOT_OPTIMISED, "f0", "m");
    }
}

/// A sum of 9,994 terms, which is the limit of the nesting of a source, in a function
/// that is called at level 10,000: 19,995 levels in all, the deepest that are lowered
#[test]
fn deepest_chain_at_the_limit_compiles() {
    if stdx::skip_slow_tests() {
        return;
    }
    let leaf = format!("v{}", " + 1.0".repeat(9993));
    let source = format!("{HEAD}{}", calls_chain("m", &chain(&Left.counts(LIMIT, 3), &leaf, 3)));
    for (run, options) in RUNS {
        compiles(&format!("deepest_at_{options}"), &source, run);
    }
}

/// What filled the stack, with `-s` and without optimisation, and with one and twenty
/// threads; 30 functions of 4,900 calls of `exp` in one another; 100 functions of 9,900
/// terms, which are 990,000 levels (a source of 300 such functions is 18 megabytes, and
/// the compiler has not the memory to read it under a limit of 4.5 gigabytes)
#[test]
fn chains_far_over_the_limit_are_refused() {
    if stdx::skip_slow_tests() {
        return;
    }
    let source = format!("{HEAD}{}", calls_chain("m", &sums(30, 9900)));
    for (run, options) in [(HIDDEN_STATE, "s"), (NOT_OPTIMISED, "o0")] {
        refused(&format!("sums_30_9900_{options}"), &source, run, "f28", "m");
    }
    for workers in [1, 20] {
        let name = format!("sums_30_9900_w{workers}");
        refused(&name, &source, Run { workers, ..DEFAULT }, "f28", "m");
    }
    let calls = chain(&[(Exp, 4900); 30], "v + 1.0", 3);
    assert_eq!(calls.calls[2], ("f27".to_owned(), 14_709));
    refused("exp_30_4900", &format!("{HEAD}{}", calls_chain("m", &calls)), DEFAULT, "f27", "m");
    let source = format!("{HEAD}{}", calls_chain("m", &sums(100, 9900)));
    refused("sums_100_9900", &source, DEFAULT, "f98", "m");
}
