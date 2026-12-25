//! A source whose expressions and statements are nested up to 10,000 levels deep compiles,
//! and one that is nested deeper is refused with one error. The standard has no limit of
//! the nesting; this one is that of the compiler.
//!
//! A level is a node of the syntax tree in another one: a pair of parentheses, an
//! operator with its operands, a call and the list of its arguments, a block. The numbers
//! of repetitions here are those at which the tree of each text is 10,000 nodes deep
//! (`openvaf/syntax/tests/nesting_limit.rs` measures the trees).
//!
//! The compiler is run, and its messages go to a file that is read in pieces: a line of
//! the source that an error marks is as long as the text. The lowering and the type
//! checking call themselves once for each level, on a stack of 8 megabytes: a sum of
//! 1,000 terms, 781 calls in one another and 3,000 pairs of parentheses were too deep for
//! it, and the compiler was stopped by the system.
//!
//! The deep texts here need an address space of 4 GiB, or no limit of it (`ulimit -v`):
//! under a smaller limit the compiler does not take its large stack, and a text that is
//! nested some thousand levels deep overflows the stack that it has.

use std::fs::File;
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Instant;

/// The error of a source that is nested too deep
const TOO_DEEP: &str = "error: the source is nested more than 10000 levels deep";

fn dir() -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("nesting_limit");
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// What the compiler did with a source
#[derive(Debug, PartialEq, Eq)]
struct Outcome {
    /// `None`: the system stopped the compiler
    code: Option<i32>,
    written: bool,
    /// The first 100 characters of each line of the messages that begins with `error`
    errors: Vec<String>,
}

/// The lines that begin with `error`, cut to 100 characters, of the messages in `file`,
/// which are read in pieces of 64 kilobytes
fn errors(file: &Path) -> Vec<String> {
    let mut file = File::open(file).unwrap();
    let mut errors = Vec::new();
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
                if line.starts_with(b"error") {
                    errors.push(String::from_utf8_lossy(&line).into_owned());
                }
                line.clear();
                keep = true;
            } else if keep {
                line.push(byte);
                keep = line.len() < 100;
            }
        }
    }
    errors
}

/// Runs the compiler with `args` on `<name>.va`, which is in the folder of the test. Its
/// exit code, whether it wrote a library, and the file of its messages, without colours.
fn run_to_file(name: &str, args: &[&str]) -> (Option<i32>, bool, PathBuf) {
    let dir = dir();
    let lib = dir.join(format!("{name}.osdi"));
    let messages = dir.join(format!("{name}.stderr"));
    let _ = std::fs::remove_file(&lib);
    let status = Command::new(env!("CARGO_BIN_EXE_openvaf-r"))
        .args(args)
        .arg("-o")
        .arg(&lib)
        .arg(dir.join(format!("{name}.va")))
        .env("NO_COLOR", "1")
        .stdout(Stdio::null())
        .stderr(File::create(&messages).unwrap())
        .status()
        .unwrap();
    let written = lib.exists();
    let _ = std::fs::remove_file(&lib);
    (status.code(), written, messages)
}

/// Runs the compiler with `args` on `<name>.va`, which is in the folder of the test
fn run(name: &str, args: &[&str]) -> Outcome {
    let (code, written, messages) = run_to_file(name, args);
    let errors = errors(&messages);
    std::fs::remove_file(&messages).unwrap();
    Outcome { code, written, errors }
}

/// Runs the compiler on `text`
fn compile(name: &str, text: &str) -> Outcome {
    let source = dir().join(format!("{name}.va"));
    std::fs::write(&source, text).unwrap();
    let outcome = run(name, &["-O", "0"]);
    std::fs::remove_file(&source).unwrap();
    outcome
}

/// `text` compiles to a library without an error
fn compiles(name: &str, text: &str) {
    let expected = Outcome { code: Some(0), written: true, errors: Vec::new() };
    assert_eq!(compile(name, text), expected, "{name}");
}

/// `text` is refused with the errors `expected`, of which each is the beginning of a line.
/// The time that it took is printed, not checked.
fn refused(name: &str, text: &str, expected: &[&str]) {
    let last =
        format!("error: could not compile `{name}.va` due to {} previous errors", expected.len());
    let start = Instant::now();
    let found = compile(name, text);
    eprintln!("{name}: refused after {:.1} s", start.elapsed().as_secs_f64());
    assert_eq!((found.code, found.written), (Some(65), false), "{name}: {:?}", found.errors);
    let expected = expected.iter().copied().chain([last.as_str()]);
    assert_eq!(found.errors.len(), expected.clone().count(), "{name}: {:?}", found.errors);
    for (found, expected) in found.errors.iter().zip(expected) {
        assert!(found.starts_with(expected), "{name}: {found}");
    }
}

/// `text` is refused with the one error of a source that is nested too deep
fn too_deep(name: &str, text: &str) {
    refused(name, text, &[TOO_DEEP]);
}

/// The module `m(a, b)` with the parameter `p`, the variable `x` and the statement
fn module(stmt: &str) -> String {
    format!(
        "`include \"disciplines.vams\"\nmodule m(a, b);\ninout a, b;\nelectrical a, b;\n\
         parameter real p = 1.0;\nreal x;\nanalog begin\nx = 0.0;\n{stmt}\nI(a, b) <+ x;\nend\n\
         endmodule\n"
    )
}

/// What stands at the bottom of a nested construct
#[derive(Clone, Copy, PartialEq, Eq)]
enum Leaf {
    /// `1.0`, and `x > 0.0` as a condition, where `x` is 0: the compiler can know the value
    Constant,
    /// `V(a, b)`, and `V(a, b) > 0.0`
    Potential,
    /// `p`, and `p > 0.0`
    Parameter,
}

use Leaf::*;

impl Leaf {
    fn name(self) -> &'static str {
        match self {
            Constant => "constant",
            Potential => "potential",
            Parameter => "parameter",
        }
    }

    fn value(self) -> &'static str {
        match self {
            Constant => "1.0",
            Potential => "V(a, b)",
            Parameter => "p",
        }
    }

    fn condition(self) -> &'static str {
        match self {
            Constant => "x > 0.0",
            Potential => "V(a, b) > 0.0",
            Parameter => "p > 0.0",
        }
    }

    /// The nodes of the syntax tree of the value, one in another
    fn depth(self) -> usize {
        match self {
            // LITERAL
            Constant => 1,
            // CALL, ARG_LIST, PATH_EXPR, PATH
            Potential => 4,
            // PATH_EXPR, PATH
            Parameter => 2,
        }
    }

    /// The nodes of the syntax tree of the condition: a BIN_EXPR on top of the value, or
    /// of the PATH_EXPR and the PATH of `x`
    fn condition_depth(self) -> usize {
        1 + self.depth().max(2)
    }
}

/// The eight constructs that were too deep for the stack
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Form {
    /// `l + l + l`: `count` terms
    Sum,
    /// `(((l)))`
    Parentheses,
    /// `- - - l`
    Unary,
    /// `c ? 1.0 : c ? 1.0 : 0.0`
    Conditional,
    /// `exp(exp(exp(l)))`
    Calls,
    /// `{{{l}}}`, which is no value of a real variable
    Braces,
    /// `begin begin begin x = l; end end end`
    Blocks,
    /// `if (c) if (c) if (c) x = l;`
    Ifs,
}

use Form::*;

const FORMS: [Form; 8] = [Sum, Parentheses, Unary, Conditional, Calls, Braces, Blocks, Ifs];

impl Form {
    fn stmt(self, count: usize, leaf: Leaf) -> String {
        let (l, c) = (leaf.value(), leaf.condition());
        match self {
            Sum => format!("x = {l}{};", format!(" + {l}").repeat(count - 1)),
            Parentheses => format!("x = {}{l}{};", "(".repeat(count), ")".repeat(count)),
            Unary => format!("x = {}{l};", "- ".repeat(count)),
            Conditional => format!("x = {}0.0;", format!("{c} ? 1.0 : ").repeat(count)),
            Calls => format!("x = {}{l}{};", "exp(".repeat(count), ")".repeat(count)),
            Braces => format!("x = {}{l}{};", "{".repeat(count), "}".repeat(count)),
            Blocks => format!("{}x = {l};{}", "begin ".repeat(count), " end".repeat(count)),
            Ifs => format!("{}x = {l};", format!("if ({c}) ").repeat(count)),
        }
    }

    fn text(self, count: usize, leaf: Leaf) -> String {
        module(&self.stmt(count, leaf))
    }

    /// How deep the syntax tree of the module is with `count` repetitions. The statement
    /// is node 5 (in SOURCE_FILE, MODULE_DECL, ANALOG_BEHAVIOUR, BLOCK_STMT), the value
    /// of an assignment is node 7 (in ASSIGN_STMT, ASSIGN), its variable is the nodes 7
    /// and 8 (PATH_EXPR, PATH).
    fn depth(self, count: usize, leaf: Leaf) -> usize {
        match self {
            // `count` - 1 BIN_EXPR; the first term is in the last of them
            Sum => 5 + count + leaf.depth(),
            Parentheses | Unary | Braces => 6 + count + leaf.depth(),
            // a SELECT_EXPR each; the condition of the last one is the deepest
            Conditional => 6 + count + leaf.condition_depth(),
            // a CALL and an ARG_LIST each
            Calls => 6 + 2 * count + leaf.depth(),
            // a BLOCK_STMT each, then the assignment
            Blocks => 4 + count + (2 + leaf.depth()).max(4),
            // an IF_STMT each, with its condition; the assignment is in the last one
            Ifs => 4 + count + (2 + leaf.depth()).max(4).max(leaf.condition_depth()),
        }
    }

    /// The most repetitions with which the tree is not deeper than 10,000 nodes
    fn limit(self, leaf: Leaf) -> usize {
        let count = match self {
            Calls => (10_000 - self.depth(0, leaf)) / 2,
            _ => 10_000 - self.depth(0, leaf),
        };
        assert!(self.depth(count, leaf) <= 10_000 && self.depth(count + 1, leaf) > 10_000);
        count
    }

    /// About twice the repetitions at which the stack was full
    fn twice(self) -> usize {
        match self {
            Sum => 2000,
            Parentheses => 6000,
            Unary => 3500,
            Conditional => 2100,
            Calls => 1600,
            Braces => 3200,
            Blocks | Ifs => 8300,
        }
    }

    /// `count` repetitions compile; braces are refused as they are with one pair
    fn compiles(self, count: usize, leaf: Leaf) {
        let name = format!("{self:?}_{count}_{}", leaf.name()).to_lowercase();
        if self == Braces {
            let mismatch = "error: type mismatch: expected real value but found real[0:0][0:0]";
            refused(&name, &self.text(count, leaf), &[mismatch]);
        } else {
            compiles(&name, &self.text(count, leaf));
        }
    }
}

/// The numbers of repetitions at the limit, as they are counted by hand
#[test]
fn repetitions_at_the_limit() {
    let limits: Vec<[usize; 3]> = FORMS
        .iter()
        .map(|form| [form.limit(Constant), form.limit(Potential), form.limit(Parameter)])
        .collect();
    let expected = [
        [9994, 9991, 9993],
        [9993, 9990, 9992],
        [9993, 9990, 9992],
        [9991, 9989, 9991],
        [4996, 4995, 4996],
        [9993, 9990, 9992],
        [9992, 9990, 9992],
        [9992, 9990, 9992],
    ];
    assert_eq!(limits, expected);
}

/// What compiled before compiles: 500 repetitions of each
#[test]
fn depth_500() {
    for form in FORMS {
        form.compiles(500, Potential);
    }
}

/// Twice the depth at which the stack was full, with a value that the compiler cannot
/// know. Nested `if` statements whose conditions it cannot know take seconds and more
/// than a gigabyte from 4,000 of them on, which is not a matter of the stack: see
/// `ifs_4200`.
#[test]
fn twice_the_depth_sum() {
    Sum.compiles(Sum.twice(), Potential);
}

#[test]
fn twice_the_depth_parentheses() {
    Parentheses.compiles(Parentheses.twice(), Potential);
}

#[test]
fn twice_the_depth_unary() {
    Unary.compiles(Unary.twice(), Potential);
}

#[test]
fn twice_the_depth_conditional() {
    Conditional.compiles(Conditional.twice(), Potential);
}

#[test]
fn twice_the_depth_calls() {
    Calls.compiles(Calls.twice(), Potential);
}

#[test]
fn twice_the_depth_braces() {
    Braces.compiles(Braces.twice(), Potential);
}

#[test]
fn twice_the_depth_blocks() {
    Blocks.compiles(Blocks.twice(), Potential);
}

#[test]
fn twice_the_depth_ifs() {
    Ifs.compiles(Ifs.twice(), Constant);
}

/// The same with a constant and with a parameter
#[test]
fn twice_the_depth_other_leaves() {
    if stdx::skip_slow_tests() {
        return;
    }
    for form in FORMS {
        if form != Ifs {
            form.compiles(form.twice(), Constant);
            form.compiles(form.twice(), Parameter);
        }
    }
}

/// 4,200 `if` statements in one another, where 4,125 filled the stack, with conditions
/// that the compiler cannot know
#[test]
fn ifs_4200() {
    if stdx::skip_slow_tests() {
        return;
    }
    Ifs.compiles(4200, Potential);
    Ifs.compiles(4200, Parameter);
}

/// 5,000 nodes deep
#[test]
fn depth_5000() {
    if stdx::skip_slow_tests() {
        return;
    }
    for form in FORMS {
        form.compiles(if form == Calls { 2500 } else { 5000 }, Constant);
    }
}

/// Each construct as deep as the limit allows. The two with conditions are compiled with
/// a condition that the compiler can know: with another one they take a minute and
/// gigabytes at this depth, which is not a matter of the stack.
#[test]
fn at_the_limit() {
    if stdx::skip_slow_tests() {
        return;
    }
    for form in FORMS {
        form.compiles(form.limit(Constant), Constant);
        if !matches!(form, Braces | Conditional | Ifs) {
            form.compiles(form.limit(Potential), Potential);
            form.compiles(form.limit(Parameter), Parameter);
        }
    }
}

/// One level more than the limit allows
#[test]
fn one_level_over_the_limit() {
    for form in FORMS {
        for leaf in [Constant, Potential] {
            let count = form.limit(leaf) + 1;
            let name = format!("{form:?}_{count}_{}", leaf.name()).to_lowercase();
            too_deep(&name, &form.text(count, leaf));
        }
    }
}

#[test]
fn levels_100_000() {
    for form in FORMS {
        too_deep(&format!("{form:?}_100000").to_lowercase(), &form.text(100_000, Constant));
    }
}

/// The largest of these texts has 16 megabytes
#[test]
fn levels_1_000_000() {
    if stdx::skip_slow_tests() {
        return;
    }
    for form in FORMS {
        too_deep(&format!("{form:?}_1000000").to_lowercase(), &form.text(1_000_000, Constant));
    }
}

/// A product that is the first operand of a sum that is the first operand of a
/// comparison, `count` operators each: 3 `count` - 1 BIN_EXPR, and `p` in the last one
fn chains(count: usize) -> String {
    let product = format!("p{}", " * p".repeat(count - 1));
    module(&format!("x = {product}{}{};", " + p".repeat(count), " < p".repeat(count)))
}

/// `(exp(... + 1.0 + 1.0 + 1.0 + 1.0 + 1.0 + 1.0 + 1.0))` in one another, where the dots
/// are the next one: ten nodes each (PAREN_EXPR, CALL, ARG_LIST, seven BIN_EXPR)
fn wrapped(count: usize) -> String {
    let close = format!("{}))", " + 1.0".repeat(7));
    module(&format!("x = {}1.0{};", "(exp(".repeat(count), close.repeat(count)))
}

/// `blocks` blocks in one another, with a value in `parentheses` pairs of parentheses
fn blocks_and_parentheses(blocks: usize, parentheses: usize) -> String {
    module(&format!(
        "{}x = {}1.0{};{}",
        "begin ".repeat(blocks),
        "(".repeat(parentheses),
        ")".repeat(parentheses),
        " end".repeat(blocks)
    ))
}

/// A hierarchical name of `count` names, which nothing declares
fn path(count: usize) -> String {
    let names: Vec<String> = (0..count).map(|i| format!("b{i}")).collect();
    module(&format!("x = {};", names.join(".")))
}

/// `count` calls of an analog function in one another
fn function_calls(count: usize) -> String {
    let function = "analog function real f;\ninput v;\nreal v;\nf = v + 1.0;\nendfunction\n";
    let stmt = format!("x = {}V(a, b){};", "f(".repeat(count), ")".repeat(count));
    module(&stmt).replace("analog begin\n", &format!("{function}analog begin\n"))
}

/// A conditional expression with `count` more in one another as its second operand, and
/// as many as its third one
fn conditional_on_both_sides(count: usize) -> String {
    let c = "x > 0.0";
    let second = format!("{}1.0{}", format!("{c} ? ").repeat(count), " : 0.0".repeat(count));
    let third = format!("{}0.0", format!("{c} ? 1.0 : ").repeat(count));
    module(&format!("x = {c} ? {second} : {third};"))
}

/// `open` and `close` in one another around `1.0`
fn patterns(open: &str, close: &str, count: usize) -> String {
    module(&format!("x = {}1.0{};", open.repeat(count), close.repeat(count)))
}

/// Constructs of several kinds that are together as deep as the limit allows, and none
/// of them alone
#[test]
fn mixed_at_the_limit() {
    if stdx::skip_slow_tests() {
        return;
    }
    // 7 + 3 * 3331 = 10,000
    compiles("chains_3331", &chains(3331));
    // 7 + 10 * 999 = 9,997
    compiles("wrapped_999", &wrapped(999));
    // 6 + 4996 + 4997 + 1 = 10,000
    compiles("blocks_4996_parentheses_4997", &blocks_and_parentheses(4996, 4997));
    // 6 + 2 * 4995 + 4 = 10,000
    compiles("function_calls_4995", &function_calls(4995));
    // 10 + 9990 = 10,000
    compiles("conditional_both_9990", &conditional_on_both_sides(9990));
}

/// The same, a step deeper
#[test]
fn mixed_over_the_limit() {
    too_deep("chains_3332", &chains(3332));
    too_deep("wrapped_1000", &wrapped(1000));
    too_deep("blocks_4996_parentheses_4998", &blocks_and_parentheses(4996, 4998));
    too_deep("blocks_4997_parentheses_4997", &blocks_and_parentheses(4997, 4997));
    too_deep("function_calls_4996", &function_calls(4996));
    too_deep("conditional_both_9991", &conditional_on_both_sides(9991));
}

/// A name of 9,993 names is as deep as the limit allows (7 + 9993), and is not found
#[test]
fn hierarchical_name() {
    let not_found = "error: 'b0' was not found in the current scope";
    refused("path_3", &path(3), &[not_found]);
    refused("path_9993", &path(9993), &[not_found]);
    too_deep("path_9994", &path(9994));
}

/// Concatenations and assignment patterns in one another are no value of a real
/// variable, at any depth
#[test]
fn concatenations_and_patterns() {
    let mismatch = "error: type mismatch: expected real value but found real[0:";
    for (name, open, close) in [
        ("pattern", "'{", "}"),
        ("pattern_concatenation", "'{{", "}}"),
        ("replication", "'{2{", "}}"),
    ] {
        refused(&format!("{name}_3"), &patterns(open, close, 3), &[mismatch]);
        refused(&format!("{name}_1500"), &patterns(open, close, 1500), &[mismatch]);
        too_deep(&format!("{name}_10000"), &patterns(open, close, 10_000));
    }
}

/// A text that is nested too deep in other places: with CRLF line ends, in front of a
/// second module, in a file that is included and in the text of a macro
#[test]
fn too_deep_in_other_places() {
    let text = Parentheses.text(10_100, Constant);
    too_deep("crlf", &text.replace('\n', "\r\n"));
    let second = "module n(a, b);\ninout a, b;\nelectrical a, b;\nanalog I(a, b) <+ V(a, b);\n\
                  endmodule\n";
    too_deep("second_module", &format!("{text}{second}"));
    too_deep("second_module_first", &format!("{second}{text}"));

    let stmt = Parentheses.stmt(10_100, Constant);
    let included = dir().join("too_deep_included.inc");
    std::fs::write(&included, &stmt).unwrap();
    too_deep("include", &module("`include \"too_deep_included.inc\""));
    std::fs::remove_file(&included).unwrap();
    too_deep("macro", &format!("`define DEEP {stmt}\n{}", module("`DEEP")));
}

/// A text of twice the depth that filled the stack in the same places
#[test]
fn deep_in_other_places() {
    let text = Parentheses.text(6000, Potential);
    compiles("deep_crlf", &text.replace('\n', "\r\n"));
    let second = "module n(a, b);\ninout a, b;\nelectrical a, b;\nanalog I(a, b) <+ V(a, b);\n\
                  endmodule\n";
    compiles("deep_second_module", &format!("{text}{second}"));

    let stmt = Parentheses.stmt(6000, Potential);
    let included = dir().join("deep_included.inc");
    std::fs::write(&included, &stmt).unwrap();
    compiles("deep_include", &module("`include \"deep_included.inc\""));
    std::fs::remove_file(&included).unwrap();
    compiles("deep_macro", &format!("`define DEEP {stmt}\n{}", module("`DEEP")));
}

/// A sum of as many terms as the limit allows, with the optimisation that is the default
#[test]
fn sum_at_the_limit_with_the_default_optimisation() {
    let name = "sum_at_the_limit_default";
    let source = dir().join(format!("{name}.va"));
    std::fs::write(&source, Sum.text(Sum.limit(Potential), Potential)).unwrap();
    let start = Instant::now();
    let found = run(name, &[]);
    eprintln!("{name}: compiled after {:.1} s", start.elapsed().as_secs_f64());
    std::fs::remove_file(&source).unwrap();
    assert_eq!(found, Outcome { code: Some(0), written: true, errors: Vec::new() });
}

/// The whole message of the error, for 10,000 blocks in one another, a line each: the
/// block number 9,997 is node 10,001 of the tree
#[test]
fn message_of_the_error() {
    let name = "message";
    let stmt = format!("{}x = 1.0;{}", "begin\n".repeat(10_000), "\nend".repeat(10_000));
    let source = dir().join(format!("{name}.va"));
    std::fs::write(&source, module(&stmt)).unwrap();
    let (code, written, messages) = run_to_file(name, &["-O", "0"]);
    std::fs::remove_file(&source).unwrap();
    let folder = format!("{}/", dir().display());
    let found: Vec<String> = BufReader::new(File::open(&messages).unwrap())
        .lines()
        .map(|line| line.unwrap().replace(&folder, ""))
        .collect();
    std::fs::remove_file(&messages).unwrap();
    let expected = [
        "error: the source is nested more than 10000 levels deep",
        "      --> message.va:10005:1",
        "      |",
        "10005 | begin",
        "      | ^^^^^ nested too deep",
        "      |",
        "      = nothing else of the file is checked",
        "      = each operator of a chain such as `a + b + c` and each `else if` is one level",
        "",
        "error: could not compile `message.va` due to 1 previous errors",
        "",
    ];
    assert_eq!(found, expected);
    assert_eq!((code, written), (Some(65), false));
}

/// With `-s`, and with the optimisation that is the default
#[test]
fn other_options() {
    let name = "options";
    let source = dir().join(format!("{name}.va"));
    std::fs::write(&source, Sum.text(2000, Potential)).unwrap();
    let compiled = Outcome { code: Some(0), written: true, errors: Vec::new() };
    assert_eq!(run(name, &[]), compiled);
    assert_eq!(run(name, &["-s"]), compiled);
    std::fs::write(&source, Sum.text(10_100, Potential)).unwrap();
    let errors = vec![
        TOO_DEEP.to_owned(),
        format!("error: could not compile `{name}.va` due to 1 previous errors"),
    ];
    let refused = Outcome { code: Some(65), written: false, errors };
    assert_eq!(run(name, &[]), refused);
    assert_eq!(run(name, &["-s"]), refused);
    assert_eq!(run(name, &["--dry-run"]), refused);
    std::fs::remove_file(&source).unwrap();
}
