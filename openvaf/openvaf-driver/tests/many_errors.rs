//! A source with thousands of errors is refused in a time and with an output that grow
//! with the number of its errors: the first 100 errors are printed in full, a line says
//! that the further diagnostics are printed in their short form, and each of those is a
//! line. A diagnostic that marks a place for each repetition marks the first 10 and says
//! how many more there are. A source with 100 errors or fewer prints what it printed.
//!
//! The compiler is run, and its messages go to a file that is read line by line. Every
//! error printed each line of the source that it marks, a character at a time: 3,000 stray
//! names on one line were 19 megabytes and 12 seconds, 3,000 ports without direction 181
//! megabytes and 83 seconds.

use std::fs::File;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use stdx::openvaf_test_data;

/// The line that says that the diagnostics behind it are short
const SHORT_FROM_HERE: &str =
    "note: after 100 errors the further diagnostics are printed in their short form";

fn dir() -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("many_errors");
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// Runs the compiler on `text` as the file `<name>.va`. Its messages, without colours,
/// are in the file that is returned, which the caller removes; no library is left.
fn compile(name: &str, text: &str) -> (PathBuf, Option<i32>) {
    let dir = dir();
    let source = dir.join(format!("{name}.va"));
    std::fs::write(&source, text).unwrap();
    let lib = dir.join(format!("{name}.osdi"));
    let messages = dir.join(format!("{name}.stderr"));
    let status = Command::new(env!("CARGO_BIN_EXE_openvaf-r"))
        .args(["-O", "0", "-o"])
        .arg(&lib)
        .arg(&source)
        .env("NO_COLOR", "1")
        .stdout(Stdio::null())
        .stderr(File::create(&messages).unwrap())
        .status()
        .unwrap();
    let written = lib.exists();
    let _ = std::fs::remove_file(&lib);
    let _ = std::fs::remove_file(&source);
    assert!(!written, "{name}: a library was written");
    (messages, status.code())
}

/// The lines of the messages, without the folder of the source in front of its name
fn lines(messages: &Path) -> impl Iterator<Item = String> {
    let folder = format!("{}/", dir().display());
    BufReader::new(File::open(messages).unwrap())
        .lines()
        .map(move |line| line.unwrap().replace(&folder, ""))
}

/// What the messages of a source with more than 100 errors are made of
#[derive(Debug, Default, PartialEq, Eq)]
struct Messages {
    /// The diagnostics that show their place in the source: those in full
    full: usize,
    /// The lines that say that the diagnostics behind them are short
    notes: usize,
    /// The diagnostics in the short form
    short: usize,
    /// The lines behind the first short one that are none, but for the last line
    other: usize,
    /// The last line that is not empty
    last: String,
    bytes: u64,
}

/// Reads the messages of `<name>.va` and removes them
fn read(name: &str, messages: &Path) -> Messages {
    let mut res = Messages { bytes: messages.metadata().unwrap().len(), ..Messages::default() };
    let short = format!("{name}.va:");
    let mut lines = lines(messages).filter(|line| !line.is_empty()).peekable();
    while let Some(line) = lines.next() {
        assert!(!line.contains("panicked"), "{name}: {line}");
        if lines.peek().is_none() {
            res.last = line;
        } else if line == SHORT_FROM_HERE {
            assert_eq!((res.short, res.other), (0, 0), "{name}: the line stands in front");
            res.notes += 1;
        } else if line.starts_with(&short) && line.contains(": error") {
            assert_eq!(res.notes, 1, "{name}: a short diagnostic in front of the line: {line}");
            res.short += 1;
        } else if res.notes != 0 {
            res.other += 1;
        } else if line.trim_start().starts_with("--> ") {
            res.full += 1;
        }
    }
    std::fs::remove_file(messages).unwrap();
    res
}

/// `text` has `errors` errors, of which those behind the first 100 are `short` lines,
/// and its messages have fewer than `bound` bytes
fn check(name: &str, text: &str, errors: usize, short: usize, bound: u64) {
    let (messages, code) = compile(name, text);
    let found = read(name, &messages);
    assert_eq!(code, Some(65), "{name}");
    let last = format!("error: could not compile `{name}.va` due to {errors} previous errors");
    let expected = Messages { full: 100, notes: 1, short, other: 0, last, bytes: found.bytes };
    assert_eq!(found, expected, "{name}");
    assert!(found.bytes < bound, "{name}: {} bytes of messages", found.bytes);
}

/// `count` names behind one another: a declaration of nets whose discipline is the first
/// name. One error of the syntax, one for each further name (the discipline is not
/// found), and one that marks each repetition of the net: a line, as each of the others.
fn stray_names(separator: &str, count: usize) -> String {
    format!("module m;{separator}{}\nendmodule\n", format!("x{separator}").repeat(count))
}

#[test]
fn stray_names_on_one_line_3000() {
    check("names_one_line_3000", &stray_names(" ", 3000), 3001, 2900 + 1, 4_000_000);
}

#[test]
fn stray_names_on_one_line_6000() {
    check("names_one_line_6000", &stray_names(" ", 6000), 6001, 5900 + 1, 8_000_000);
}

/// One net declaration of 3,000 names, a line each
#[test]
fn stray_names_on_their_lines_3000() {
    check("names_lines_3000", &stray_names("\n", 3000), 3001, 2900 + 1, 2_000_000);
}

/// Two errors a port: no direction, no discipline
#[test]
fn ports_without_direction_3000() {
    let ports: Vec<String> = (0..3000).map(|i| format!("p{i}")).collect();
    let text = format!("module m({});\nendmodule\n", ports.join(", "));
    check("ports_3000", &text, 6000, 5900, 10_000_000);
}

/// A module that assigns `count` variables that are not declared: an error each
fn undeclared(count: usize) -> String {
    let stmts: String = (0..count).map(|i| format!("u{i} = 1;\n")).collect();
    format!("module m;\nanalog begin\n{stmts}end\nendmodule\n")
}

/// The messages of `text` are those of `openvaf/test_data/many_errors/<name>.log`, which
/// the compiler printed before any of its diagnostics was short, up to the error number
/// `errors` + 1 (`None`: all of them)
fn as_before(name: &str, text: &str, errors: Option<usize>) {
    let (messages, code) = compile(name, text);
    assert_eq!(code, Some(65), "{name}");
    let expected = openvaf_test_data("many_errors").join(format!("{name}.log"));
    let mut expected = BufReader::new(File::open(expected).unwrap()).lines();
    let mut found = lines(&messages);
    let mut seen = 0;
    let mut line_number = 0;
    loop {
        line_number += 1;
        let expected = expected.next().map(|line| line.unwrap());
        if let Some(expected) = &expected {
            seen += usize::from(expected.starts_with("error"));
            if errors.is_some_and(|errors| seen > errors) {
                break;
            }
        }
        let found = found.next();
        assert_eq!(found, expected, "{name}: line {line_number}");
        if found.is_none() {
            break;
        }
    }
    std::fs::remove_file(&messages).unwrap();
}

/// 100 errors: all in full, and no line about a short form
#[test]
fn errors_100_as_before() {
    as_before("errors_100", &undeclared(100), None);
}

/// 40 errors with 50 warnings in front of them and 100 behind them
#[test]
fn errors_40_warnings_150_as_before() {
    let macros: String = (0..50).map(|i| format!("`define W {}\n", i + 1)).collect();
    let errors: String = (0..40).map(|i| format!("u{i} = 1;\n")).collect();
    let text = format!(
        "`define W 0\n{macros}`include \"disciplines.vams\"\nmodule m(a, b);\ninout a, b;\n\
         electrical a, b;\nreal x;\nanalog begin\n{errors}{}end\nendmodule\n",
        "x = V(a, a);\n".repeat(100)
    );
    as_before("errors_40_warnings_150", &text, None);
}

/// 101 errors: the first 100 as they were
#[test]
fn errors_101_first_100_as_before() {
    as_before("errors_101", &undeclared(101), Some(100));
}

/// 101 errors: the last one is a line, behind the line that says so
#[test]
fn errors_101_last_one_short() {
    let (messages, code) = compile("errors_101_short", &undeclared(101));
    let found = read("errors_101_short", &messages);
    assert_eq!(code, Some(65));
    let last = "error: could not compile `errors_101_short.va` due to 101 previous errors";
    let expected = Messages {
        full: 100,
        notes: 1,
        short: 1,
        other: 0,
        last: last.to_owned(),
        bytes: found.bytes,
    };
    assert_eq!(found, expected);
}

/// A net with a discipline that is declared `count` times more
fn redeclared(count: usize) -> String {
    format!(
        "`include \"disciplines.vams\"\nmodule m(a);\ninout a;\nelectrical a;\n{}endmodule\n",
        "electrical a;\n".repeat(count)
    )
}

/// 10 repetitions: each is marked, as before
#[test]
fn labels_10_as_before() {
    as_before("labels_10", &redeclared(10), None);
}

/// The one error of a net that is declared `count` times more marks 10 of them and says
/// how many more there are
fn labels(name: &str, count: usize) {
    let (messages, code) = compile(name, &redeclared(count));
    assert_eq!(code, Some(65), "{name}");
    let bytes = messages.metadata().unwrap().len();
    let (mut errors, mut first, mut marks, mut more) = (Vec::new(), 0, 0, Vec::new());
    for line in lines(&messages) {
        if line.starts_with("error") {
            errors.push(line);
        } else if line.ends_with(" first declared here") {
            first += 1;
        } else if line.ends_with(" redeclared here") {
            marks += 1;
        } else if line.contains("more not shown") {
            more.push(line.trim_start().to_owned());
        }
    }
    std::fs::remove_file(&messages).unwrap();
    let expected = [
        "error: multiple discipline declarations for net 'a'".to_owned(),
        format!("error: could not compile `{name}.va` due to 1 previous errors"),
    ];
    assert_eq!(errors, expected, "{name}");
    assert_eq!((first, marks), (1, 10), "{name}");
    assert_eq!(more, [format!("= 'redeclared here': {} more not shown", count - 10)], "{name}");
    assert!(bytes < 2000, "{name}: {bytes} bytes of messages");
}

#[test]
fn labels_11() {
    labels("labels_11", 11);
}

#[test]
fn labels_3000() {
    labels("labels_3000", 3000);
}

/// The messages of `text`, from the line that says that the diagnostics behind it are
/// short to their end, are those of `openvaf/test_data/many_errors/<name>.log`: a line
/// for each diagnostic, with its place, and an empty line in front of the closing one
fn short_part(name: &str, text: &str) {
    let (messages, code) = compile(name, text);
    assert_eq!(code, Some(65), "{name}");
    let expected = openvaf_test_data("many_errors").join(format!("{name}.log"));
    let mut expected = BufReader::new(File::open(expected).unwrap()).lines();
    let mut line_number = 0;
    for found in lines(&messages).skip_while(|line| line != SHORT_FROM_HERE) {
        line_number += 1;
        let expected = expected.next().map(|line| line.unwrap());
        assert_eq!(Some(found), expected, "{name}: line {line_number} behind the full errors");
    }
    assert!(expected.next().is_none(), "{name}: {line_number} lines behind the full errors");
    std::fs::remove_file(&messages).unwrap();
}

/// 150 contributions in an event control. The error marks the statement with a label
/// that is not its primary one: the short form has its place all the same.
#[test]
fn short_form_without_primary_label() {
    let text = format!(
        "`include \"disciplines.vams\"\nmodule m(a, b);\ninout a, b;\nelectrical a, b;\n\
         analog begin\n{}end\nendmodule\n",
        "@(initial_step) I(a, b) <+ 1.0;\n".repeat(150)
    );
    short_part("short_no_primary_label", &text);
}

/// 120 nets that are declared twice, and one that is declared three times more: the
/// error of each marks the first declaration and each further one, and is one line in
/// the short form, at the first of the further ones
#[test]
fn short_form_several_labels() {
    let twice: String = (0..120).map(|i| format!("electrical n{i};\nelectrical n{i};\n")).collect();
    let text = format!(
        "`include \"disciplines.vams\"\nmodule m(a, b);\ninout a, b;\nelectrical a, b;\n{twice}\
         electrical z;\n{}analog I(a, b) <+ 0.0;\nendmodule\n",
        "electrical z;\n".repeat(3)
    );
    short_part("short_several_labels", &text);
}

/// 102 assignments without a value, of a variable that is not declared: an error of the
/// syntax each, whose message has a line break in the full form and none in the short
/// one, and then an error for the name each
#[test]
fn short_form_message_with_line_break() {
    let text = format!("module m;\nanalog begin\n{}end\nendmodule\n", "x = ;\n".repeat(102));
    short_part("short_line_break", &text);
}

/// The place of a diagnostic in a line of the messages: `file:line:column`, which
/// stands behind `-->` in a full diagnostic and in front of a short one
fn place(line: &str) -> Option<&str> {
    if let Some(place) = line.trim_start().strip_prefix("--> ") {
        return Some(place);
    }
    let end = [": error: ", ": warning: "].iter().find_map(|severity| line.find(severity))?;
    Some(&line[..end])
}

/// The places of the diagnostics of `text`, in the order of the messages, are those of
/// `openvaf/test_data/many_errors/<name>.places`: what the compiler printed while it
/// counted the column of each diagnostic from the start of its line. `UPDATE_EXPECT`
/// writes the file.
fn places_as_before(name: &str, text: &str) {
    let (messages, code) = compile(name, text);
    assert_eq!(code, Some(65), "{name}");
    let found: Vec<String> =
        lines(&messages).filter_map(|line| place(&line).map(str::to_owned)).collect();
    std::fs::remove_file(&messages).unwrap();
    let expected = openvaf_test_data("many_errors").join(format!("{name}.places"));
    if std::env::var_os("UPDATE_EXPECT").is_some() {
        std::fs::write(&expected, format!("{}\n", found.join("\n"))).unwrap();
    }
    let mut expected = BufReader::new(File::open(expected).unwrap()).lines();
    for (i, found) in found.iter().enumerate() {
        let expected = expected.next().map(|line| line.unwrap());
        assert_eq!(Some(found), expected.as_ref(), "{name}: diagnostic {}", i + 1);
    }
    assert!(expected.next().is_none(), "{name}: {} diagnostics", found.len());
}

/// 120 assignments to names that are not declared, on one line, with what `between`
/// gives behind each
fn undeclared_on_one_line(between: impl Fn(usize) -> &'static str) -> String {
    (0..120).map(|i| format!("u{i} = 1;{}", between(i))).collect()
}

/// A comment with a character of two, of three and of four bytes in turn
fn wide(i: usize) -> &'static str {
    [" /* \u{e9} */ ", " /* \u{20ac} */ ", " /* \u{1f600} */ "][i % 3]
}

/// The module with `line` as the one line of its analog block
fn one_line_module(line: &str) -> String {
    format!("module m;\nanalog begin\n{line}\nend\nendmodule\n")
}

/// The columns of 120 errors on one line of ASCII characters
#[test]
fn columns_on_one_line() {
    places_as_before("columns_ascii", &one_line_module(&undeclared_on_one_line(|_| " ")));
}

/// The same with characters of several bytes in front of the places and between them,
/// in a string and in comments: a column is a character
#[test]
fn columns_behind_wide_characters() {
    let line = format!("$strobe(\"\u{e9}\u{20ac}\u{1f600}\"); {}", undeclared_on_one_line(wide));
    places_as_before("columns_wide", &one_line_module(&line));
}

/// The same with tabs: a tab is one column
#[test]
fn columns_behind_tabs() {
    let line = format!("\t{}", undeclared_on_one_line(|i| ["\t", "\t\t"][i % 2]));
    places_as_before("columns_tabs", &one_line_module(&line));
}

/// 240 errors whose places are on two lines in turn: the name in the text of a macro,
/// behind characters of several bytes, and the name behind each call of the macro
#[test]
fn columns_on_two_lines_in_turn() {
    let line: String = (0..120).map(|i| format!("`E u{i} = 1; ")).collect();
    let text =
        format!("`define E /* \u{e9}\u{20ac}\u{1f600} */ wrong = 1;\n{}", one_line_module(&line));
    places_as_before("columns_two_lines", &text);
}

/// The line of 120 errors stands in a file that is included
#[test]
fn columns_in_an_included_file() {
    let included = dir().join("columns_included.inc");
    std::fs::write(&included, format!("  {}\n", undeclared_on_one_line(wide))).unwrap();
    places_as_before("columns_include", &one_line_module("`include \"columns_included.inc\""));
    std::fs::remove_file(&included).unwrap();
}
