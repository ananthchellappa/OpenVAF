//! Conditionals, calls of macros and the parentheses and signs of the time of a
//! `` `default_transition `` are read up to 10,000 levels deep, all of them counted
//! together along the text. A text that nests them deeper has one error: nothing else of
//! it is read, no token leaves the preprocessor, and no diagnostic follows the error.
//! The limit is that of the compiler. The conditionals of a part that is skipped are no
//! levels: they are read for their `` `endif `` one after the other, however deep they
//! stand in one another.
//!
//! The preprocessor calls itself once for each level. The texts here are read on a
//! thread with the stack of the compiler, 256 megabytes: the thread of a test has 2 by
//! default, and 10,000 conditionals in one another need 24 (debug build).

use std::cell::RefCell;
use std::sync::Arc;

use preprocessor::{preprocess, SourceProvider};
use vfs::{FileId, FileReadError, Vfs, VfsPath};

/// The levels that may be open at one place
const LIMIT: usize = 10_000;

const CONDITIONALS: &str = "conditionals";
const MACRO_CALLS: &str = "macro calls";
const PARENTHESES: &str = "the parentheses of `default_transition";
const SIGNS: &str = "the signs of `default_transition";
const PARENTHESES_AND_SIGNS: &str = "the parentheses and signs of `default_transition";
const CONDITIONALS_AND_CALLS: &str = "conditionals and macro calls";
const CONDITIONALS_AND_PARENTHESES: &str =
    "conditionals and the parentheses of `default_transition";
const CONDITIONALS_AND_SIGNS: &str = "conditionals and the signs of `default_transition";

/// The message of a text that nests `what` too deep
fn too_deep(what: &str) -> String {
    format!("{what} are nested more than 10000 levels deep")
}

/// The files of a test
struct Files(RefCell<Vfs>);

impl SourceProvider for Files {
    fn include_dirs(&self, _root_file: FileId) -> Arc<[VfsPath]> {
        Arc::new([])
    }

    fn macro_flags(&self, _file_root: FileId) -> Arc<[Arc<str>]> {
        Arc::new([])
    }

    fn file_text(&self, file: FileId) -> Result<Arc<str>, FileReadError> {
        self.0.borrow().file_contents(file).map(Arc::from)
    }

    fn file_path(&self, file: FileId) -> VfsPath {
        self.0.borrow().file_path(file)
    }

    fn file_id(&self, path: VfsPath) -> FileId {
        self.0.borrow_mut().ensure_file_id(path)
    }
}

/// What the preprocessor made of a text
#[derive(Debug, PartialEq)]
struct Read {
    /// The messages of its diagnostics
    messages: Vec<String>,
    /// The text that leaves it, without blanks and line ends
    text: String,
    /// The transition time at the end of the text
    time: Option<f64>,
}

/// Reads `text` as the file `/nesting.va`, beside the file `/inc.va` with the text
/// `included`, on a thread with a stack of 256 megabytes
fn read_with(text: &str, included: &str) -> Read {
    let (text, included) = (text.to_owned(), included.to_owned());
    let job = move || {
        let mut vfs = Vfs::default();
        vfs.add_virt_file("/inc.va", included.into());
        let file = vfs.add_virt_file("/nesting.va", text.into());
        let files = Files(RefCell::new(vfs));
        let res = preprocess(&files, file);
        let vfs = files.0.borrow();
        let tokens: String = res
            .ts
            .iter()
            .map(|token| match res.sm.made_text(token.span.ctx) {
                Some(made) => made[token.span.range].to_owned(),
                None => {
                    let span = token.span.to_file_span(&res.sm);
                    vfs.file_contents(span.file).unwrap()[span.range].to_owned()
                }
            })
            .collect();
        Read {
            messages: res.diagnostics.iter().map(|diagnostic| diagnostic.to_string()).collect(),
            text: tokens.split_whitespace().collect(),
            time: res.default_transition(u32::MAX.into()),
        }
    };
    let thread = std::thread::Builder::new().stack_size(256 << 20).spawn(job).unwrap();
    thread.join().unwrap_or_else(|panic| std::panic::resume_unwind(panic))
}

fn read(text: &str) -> Read {
    read_with(text, "")
}

/// `text` has no diagnostic and becomes `expected`
#[track_caller]
fn reads(text: &str, expected: &str) {
    let found = read(text);
    assert_eq!(found.messages, [""; 0]);
    assert_eq!(found.text, expected);
}

/// `text` has the one error of `what` that is nested too deep, and nothing leaves the
/// preprocessor
#[track_caller]
fn refused(text: &str, what: &str) {
    let expected = Read { messages: vec![too_deep(what)], text: String::new(), time: None };
    assert_eq!(read(text), expected);
}

/// `count` conditionals in one another around `text`, each begun with `open`
fn conditionals(open: &str, count: usize, text: &str) -> String {
    format!("{}{text}{}", open.repeat(count), "`endif\n".repeat(count))
}

/// `count` calls of the macro `ID` in one another around `value`
fn calls(count: usize, value: &str) -> String {
    format!("{}{value}{}", "`ID(".repeat(count), ")".repeat(count))
}

/// The macros `M1` to `M<count>`: the text of `M1` is `text`, that of each other one is
/// the call of the one before
fn chain(count: usize, text: &str) -> String {
    let mut macros = format!("`define M1 {text}\n");
    for k in 2..=count {
        macros.push_str(&format!("`define M{k} `M{}\n", k - 1));
    }
    macros
}

/// `count` pairs of parentheses around `value`
fn parentheses(count: usize, value: &str) -> String {
    format!("{}{value}{}", "(".repeat(count), ")".repeat(count))
}

const ID: &str = "`define ID(x) x\n";
const IFNDEF: &str = "`ifndef A\n";
const IFDEF: &str = "`ifdef A\n";

#[test]
fn conditionals_to_the_limit() {
    // whose text is read: `ifndef, `ifdef, the `else part, an `elsif part
    let forms = [
        ("", IFNDEF),
        ("`define B\n", "`ifdef B\n"),
        ("", "`ifdef A\n`else\n"),
        ("`define B\n", "`ifdef A\n`elsif B\n"),
    ];
    for (front, open) in forms {
        let text = |count| format!("{front}first\n{}last\n", conditionals(open, count, "inner\n"));
        reads(&text(LIMIT), "firstinnerlast");
        refused(&text(LIMIT + 1), CONDITIONALS);
    }
}

/// The conditionals of a part that is skipped are no levels: 100,000 of them in one
/// another are read as they were before there was a limit, with the errors that they had
#[test]
fn conditionals_of_a_skipped_part_are_no_levels() {
    const FAR: usize = 100_000;
    // in the first part of a conditional
    let text = |count| format!("first\n{}last\n", conditionals(IFDEF, count, "inner\n"));
    reads(&text(LIMIT), "firstlast");
    reads(&text(LIMIT + 1), "firstlast");
    reads(&text(FAR), "firstlast");
    // in the `else part, behind the part that was read: of a macro that is not defined
    let deep = conditionals(IFNDEF, FAR, "no\n");
    reads(&format!("first\n`ifndef A\ninner\n`else\n{deep}`endif\nlast\n"), "firstinnerlast");
    // in front of the `elsif part that is read, behind it, and in the `else part, each
    // with an `elsif and an `else of its own
    let with_else = conditionals("`ifdef B\nno\n`elsif B\nno\n`else\n", FAR, "no\n");
    let text = format!(
        "`define B\nfirst\n`ifdef A\n{with_else}`elsif B\ninner\n`elsif B\n{deep}`else\n\
         {with_else}`endif\nlast\n"
    );
    reads(&text, "firstinnerlast");

    // In the innermost of as many conditionals as there may be: the conditional whose
    // first part is skipped is level 10,000, and those in that part are none. One more
    // conditional around them, and it is level 10,001.
    let text = |read| {
        let inner = format!("inner\n{}", conditionals(IFDEF, FAR, "no\n"));
        format!("first\n{}last\n", conditionals(IFNDEF, read, &inner))
    };
    reads(&text(LIMIT - 1), "firstinnerlast");
    refused(&text(LIMIT), CONDITIONALS);

    // Parts that are read and parts that are skipped in turn: each of 9,999 conditionals
    // in one another has a first part that is skipped, with 20 conditionals in one
    // another, and the next one is in its `else part
    let part = conditionals(IFNDEF, 20, "no\n");
    let open = format!("`ifdef A\n{part}`else\n");
    reads(&format!("first\n{}last\n", conditionals(&open, LIMIT - 1, "inner\n")), "firstinnerlast");
    // the same with the part that is skipped behind the one that is read
    let close = format!("`else\n{part}`endif\n");
    let text =
        format!("first\n{}inner\n{}last\n", IFNDEF.repeat(LIMIT - 1), close.repeat(LIMIT - 1));
    reads(&text, "firstinnerlast");

    // they are not closed: the one error of the conditional that is skipped
    let found = read(&format!("first\n{}", IFDEF.repeat(FAR)));
    assert_eq!(found.messages, ["unexpected EOF, expected `endif"]);
    assert_eq!(found.text, "first");
    // a second `else and an `elsif behind the `else of the innermost of 20,000
    let text = format!(
        "first\n{}`else\n`else\n`elsif B\n{}last\n",
        IFDEF.repeat(20_000),
        "`endif\n".repeat(20_000)
    );
    let found = read(&text);
    let messages =
        ["`else after `else in the same conditional", "`elsif after `else in the same conditional"];
    assert_eq!(found.messages, messages);
    assert_eq!(found.text, "firstlast");
}

#[test]
fn macro_calls_to_the_limit() {
    // a call in the argument of a call
    let text = |count| format!("{ID}first {} last\n", calls(count, "inner"));
    reads(&text(LIMIT), "firstinnerlast");
    refused(&text(LIMIT + 1), MACRO_CALLS);
    // a call in the text of a macro
    let text = |count| format!("{}first `M{count} last\n", chain(count, "inner"));
    reads(&text(LIMIT), "firstinnerlast");
    refused(&text(LIMIT + 1), MACRO_CALLS);
    // the same with an argument that each macro passes on
    let text = |count: usize| {
        let mut macros = "`define M1(v) v\n".to_owned();
        for k in 2..=count {
            macros.push_str(&format!("`define M{k}(v) `M{}(v)\n", k - 1));
        }
        format!("{macros}first `M{count}(inner) last\n")
    };
    reads(&text(LIMIT), "firstinnerlast");
    refused(&text(LIMIT + 1), MACRO_CALLS);
    // calls in one another in the text of one macro: where the macro is called, its
    // call is a level around them; where it is not, its text is read all the same
    let text = |count: usize, call: &str| {
        format!("{ID}`define DEEP {}\nfirst {call} last\n", calls(count, "inner"))
    };
    reads(&text(LIMIT - 1, "`DEEP"), "firstinnerlast");
    refused(&text(LIMIT, "`DEEP"), MACRO_CALLS);
    reads(&text(LIMIT, ""), "firstlast");
    refused(&text(LIMIT + 1, ""), MACRO_CALLS);
}

#[test]
fn default_transition_to_the_limit() {
    let read_time = |time: &str| read(&format!("`default_transition {time}\nlast\n"));
    let time = |value: f64| Read { messages: vec![], text: "last".to_owned(), time: Some(value) };
    let refused = |time: &str, what| refused(&format!("`default_transition {time}\nlast\n"), what);

    assert_eq!(read_time(&parentheses(LIMIT, "2n")), time(2.0 * 1e-9));
    refused(&parentheses(LIMIT + 1, "2n"), PARENTHESES);
    assert_eq!(read_time(&format!("{}3n", "+ ".repeat(LIMIT))), time(3.0 * 1e-9));
    refused(&format!("{}3n", "+ ".repeat(LIMIT + 1)), SIGNS);
    assert_eq!(read_time(&format!("{}3n", "- ".repeat(LIMIT))), time(3.0 * 1e-9));
    // the limit is passed before the time is known to be negative
    refused(&format!("{}3n", "- ".repeat(LIMIT + 1)), SIGNS);
    // a sign and a parenthesis in turn
    let both = |count: usize| format!("{}4n{}", "-(".repeat(count / 2), ")".repeat(count / 2));
    assert_eq!(read_time(&both(LIMIT)), time(4.0 * 1e-9));
    refused(&format!("+{}", both(LIMIT)), PARENTHESES_AND_SIGNS);
    // the levels of an operand are closed behind it
    let sum = format!("{} + {} * 2", parentheses(LIMIT, "1n"), parentheses(LIMIT, "3n"));
    assert_eq!(read_time(&sum), time(1e-9 + 3.0 * 1e-9 * 2.0));
    let sum = format!("{} + {}", parentheses(LIMIT, "1n"), parentheses(LIMIT + 1, "3n"));
    refused(&sum, PARENTHESES);

    // what is no time, at the limit: the error that it had
    let invalid = "invalid arguments of `default_transition: expected a transition time that is not negative, as in `default_transition 1n";
    for time in [parentheses(LIMIT, "tr"), format!("{}1n", "(".repeat(LIMIT)), "- ".repeat(LIMIT)] {
        let expected =
            Read { messages: vec![invalid.to_owned()], text: "last".to_owned(), time: None };
        assert_eq!(read_time(&time), expected);
    }
}

/// The error names what is open where the limit is passed, and nothing else: signs alone
/// are signs, parentheses alone are parentheses
#[test]
fn the_error_names_what_is_open() {
    let refused = |time: &str, what| refused(&format!("`default_transition {time}\nlast\n"), what);
    refused(&format!("{}1n", "+".repeat(LIMIT + 1)), SIGNS);
    refused(&format!("{}1n", "-".repeat(LIMIT + 1)), SIGNS);
    refused(&format!("{}1n", "+ -".repeat(LIMIT / 2 + 1)), SIGNS);
    refused(&parentheses(LIMIT + 1, "1n"), PARENTHESES);
    // a parenthesis behind 10,000 signs, a sign behind 10,000 parentheses
    refused(&format!("{}(1n)", "+".repeat(LIMIT)), PARENTHESES_AND_SIGNS);
    refused(&parentheses(LIMIT, "-1n"), PARENTHESES_AND_SIGNS);
    // the signs of an operand that is closed are not open, nor are its parentheses
    refused(&format!("{}1n * {}", "+".repeat(LIMIT), parentheses(LIMIT + 1, "1n")), PARENTHESES);
    refused(&format!("{} - {}1n", parentheses(LIMIT, "2n"), "+".repeat(LIMIT + 1)), SIGNS);

    // inside of conditionals: around the directive, and in the file that includes it
    let text = |time: &str| {
        let directive = format!("`default_transition {time}\n");
        format!("{}last\n", conditionals(IFNDEF, 5000, &directive))
    };
    self::refused(&text(&format!("{}1n", "+".repeat(5001))), CONDITIONALS_AND_SIGNS);
    self::refused(&text(&parentheses(5001, "1n")), CONDITIONALS_AND_PARENTHESES);
    let both = "conditionals and the parentheses and signs of `default_transition";
    self::refused(&text(&format!("{}-1n{}", "(".repeat(5000), ")".repeat(5000))), both);
    let text = format!("{}last\n", conditionals(IFNDEF, 5000, "`include \"inc.va\"\n"));
    let found = read_with(&text, &format!("`default_transition {}1n\n", "-".repeat(5001)));
    let expected =
        Read { messages: vec![too_deep(CONDITIONALS_AND_SIGNS)], text: String::new(), time: None };
    assert_eq!(found, expected);
}

/// The levels count together along the text
#[test]
fn levels_of_different_kinds_count_together() {
    // conditionals, in them calls in the arguments of calls
    let text = |conditions, count| {
        let inner = format!("{}\n", calls(count, "inner"));
        format!("{ID}first\n{}last\n", conditionals(IFNDEF, conditions, &inner))
    };
    for (conditions, count) in [(5000, 5000), (9999, 1), (1, 9999)] {
        reads(&text(conditions, count), "firstinnerlast");
        refused(&text(conditions, count + 1), CONDITIONALS_AND_CALLS);
        refused(&text(conditions + 1, count), CONDITIONALS_AND_CALLS);
    }
    // one call inside of as many conditionals as there may be
    refused(&text(LIMIT, 1), CONDITIONALS_AND_CALLS);

    // conditionals, in them a chain of macros, in the text of the last calls in arguments
    let text = |conditions, macros, count| {
        let inner = format!("`M{macros}\n");
        format!(
            "{ID}{}first\n{}last\n",
            chain(macros, &calls(count, "inner")),
            conditionals(IFNDEF, conditions, &inner)
        )
    };
    reads(&text(3000, 3000, 4000), "firstinnerlast");
    refused(&text(3000, 3000, 4001), CONDITIONALS_AND_CALLS);
    refused(&text(3000, 3001, 4000), CONDITIONALS_AND_CALLS);
    refused(&text(3001, 3000, 4000), CONDITIONALS_AND_CALLS);

    // conditionals around a `default_transition: its parentheses, and calls in its time
    let text = |conditions, time: &str| {
        let directive = format!("`default_transition {time}\n");
        format!("{ID}{}last\n", conditionals(IFNDEF, conditions, &directive))
    };
    let time = |value: f64| Read { messages: vec![], text: "last".to_owned(), time: Some(value) };
    assert_eq!(read(&text(5000, &parentheses(5000, "2n"))), time(2.0 * 1e-9));
    refused(&text(5000, &parentheses(5001, "2n")), CONDITIONALS_AND_PARENTHESES);
    refused(&text(5001, &parentheses(5000, "2n")), CONDITIONALS_AND_PARENTHESES);
    assert_eq!(read(&text(5000, &calls(5000, "2n"))), time(2.0 * 1e-9));
    refused(&text(5000, &calls(5001, "2n")), CONDITIONALS_AND_CALLS);
    // the calls are closed where the time is worked out: its parentheses count from the
    // conditionals on
    let sum = format!("{} + {}", calls(5000, "1n"), parentheses(5000, "3n"));
    assert_eq!(read(&text(5000, &sum)), time(1e-9 + 3.0 * 1e-9));
    let sum = format!("{} + {}", calls(5000, "1n"), parentheses(5001, "3n"));
    refused(&text(5000, &sum), CONDITIONALS_AND_PARENTHESES);
    // parentheses that are the text of a macro
    let front = format!("`define TIME {}\n", parentheses(5000, "2n"));
    assert_eq!(read(&format!("{front}{}", text(5000, "`TIME"))), time(2.0 * 1e-9));
    refused(&format!("{front}{}", text(5001, "`TIME")), CONDITIONALS_AND_PARENTHESES);

    // conditionals, in them a file with conditionals and calls
    let text = format!("{ID}first\n{}last\n", conditionals(IFNDEF, 3000, "`include \"inc.va\"\n"));
    let included = |conditions, count| {
        let inner = format!("{}\n", calls(count, "inner"));
        conditionals(IFNDEF, conditions, &inner)
    };
    let found = read_with(&text, &included(3000, 4000));
    assert_eq!((found.messages, found.text.as_str()), (vec![], "firstinnerlast"));
    let refused =
        Read { messages: vec![too_deep(CONDITIONALS_AND_CALLS)], text: String::new(), time: None };
    assert_eq!(read_with(&text, &included(3000, 4001)), refused);
    assert_eq!(read_with(&text, &included(3001, 4000)), refused);
}

/// A level that is closed does not count, however it is closed: 12,000 of each form in a
/// row, with the errors that they have, and behind them as many levels as there may be
#[test]
fn levels_that_are_closed_do_not_count() {
    const ROWS: usize = 12_000;
    let deep = conditionals(IFNDEF, LIMIT, "inner\n");
    // each row, what leaves the preprocessor for it, and its message
    let rows = [
        ("`ifndef A\nx\n`endif\n", "x", None),
        ("`ifdef A\n`else\nx\n`endif\n", "x", None),
        ("`ifdef A\n`ifdef A\n`else\n`endif\n`elsif B\nx\n`endif\n", "x", None),
        ("`ifndef A\nx\n`else\n`ifdef A\n`endif\n`endif\n", "x", None),
        ("`ifdef 1\n`endif\n", "", Some("unexpected token, expected 'an identifier'")),
        ("`ifdef A\n`else\n`else\n`endif\n", "", Some("`else after `else in the same conditional")),
        ("`ID(`ID(x))\n", "x", None),
        ("`M3\n", "x", None),
        ("`NOT_DEFINED\n", "", Some("macro '`NOT_DEFINED' has not been declared")),
        ("`R\n", "", Some("macro '`R' was called recursively")),
        ("`ID(`ID(x), `ID(x))\n", "", Some("argument mismatch expected 1 but found 2!")),
        ("`ID(`NOT_DEFINED)\n", "", Some("macro '`NOT_DEFINED' has not been declared")),
        ("`__LINE__(`ID(x))\n", "", None),
        ("`define D `ID(`ID(x))\n`undef D\n", "", None),
        ("`default_transition -(-((1n)))\n", "", None),
        (
            "`default_transition ((1n\n",
            "",
            Some("invalid arguments of `default_transition: expected a transition time that is not negative, as in `default_transition 1n"),
        ),
        (
            "`default_transition -(-((tr)))\n",
            "",
            Some("invalid arguments of `default_transition: expected a transition time that is not negative, as in `default_transition 1n"),
        ),
    ];
    for (row, token, message) in rows {
        let front = format!("{ID}`define B\n`define R `R\n{}", chain(3, "x"));
        let found = read(&format!("{front}{}{deep}", row.repeat(ROWS)));
        let messages: Vec<&str> =
            message.into_iter().cycle().take(message.iter().len() * ROWS).collect();
        assert_eq!(found.messages, messages, "{row}");
        if row.starts_with("`__LINE__") {
            // the number of each line, and the list that follows the call
            assert!(found.text.ends_with("(x)inner"), "{row}");
        } else {
            assert_eq!(found.text, format!("{}inner", token.repeat(ROWS)), "{row}");
        }
    }

    // a conditional that an included file leaves open ends with the file: 12,000 files
    // that each leave two open
    let text = format!("{}{deep}", "`include \"inc.va\"\n".repeat(ROWS));
    let found = read_with(&text, "`ifdef A\n`ifdef A\n");
    assert_eq!(found.messages, vec!["unexpected EOF, expected `endif"; ROWS]);
    assert_eq!(found.text, "inner");
    let found = read_with(&text, "`ifndef A\nx\n`ifdef A\n`else\n");
    assert_eq!(found.messages, vec!["unexpected EOF, expected `endif"; 2 * ROWS]);
    assert_eq!(found.text, format!("{}inner", "x".repeat(ROWS)));
}

/// The rest of a text whose nesting passes the limit is not read: none of its errors is
/// reported, and nothing leaves the preprocessor. What was reported in front of the
/// limit stays.
#[test]
fn nothing_follows_the_error() {
    // the levels are not closed
    refused(&format!("first\n{}", IFNDEF.repeat(LIMIT + 1)), CONDITIONALS);
    refused(&format!("{ID}first {}", "`ID(".repeat(LIMIT + 1)), MACRO_CALLS);
    refused(&format!("{ID}`define DEEP {}", "`ID(".repeat(LIMIT + 1)), MACRO_CALLS);
    refused(&format!("`default_transition {}\nlast\n", "(".repeat(LIMIT + 1)), PARENTHESES);

    // what follows the limit has errors of its own
    let rest = "`NOT_A_MACRO\n`endif\n`else\n`include \"not_there.va\"\n`default_transition -1\n`define ID(x) x\n`undef NOT_DEFINED\n\"";
    refused(&format!("{}inner\n{rest}", IFNDEF.repeat(LIMIT + 1)), CONDITIONALS);
    refused(&format!("{ID}{}\n{rest}", calls(LIMIT + 1, "inner")), MACRO_CALLS);
    refused(&format!("`default_transition {}\n{rest}", parentheses(LIMIT + 1, "1n")), PARENTHESES);
    refused(&format!("{ID}`define DEEP {}\n`DEEP\n{rest}", calls(LIMIT + 1, "inner")), MACRO_CALLS);
    // the calls around the one that passes the limit: one with too few arguments, where
    // the call is read and where its argument is expanded
    refused(&format!("{ID}`define TWO(x, y) x y\n`TWO({})\n", calls(LIMIT, "inner")), MACRO_CALLS);
    let front =
        format!("{}`define TWO(x, y) x y\n`define A `TWO(`M10000)\n", chain(LIMIT, "inner"));
    refused(&format!("{front}`A\n{rest}"), MACRO_CALLS);
    // the file that includes the one in which the limit is passed
    let text = format!("first\n`include \"inc.va\"\n{rest}");
    let found = read_with(&text, &format!("{}inner\n{rest}", IFNDEF.repeat(LIMIT + 1)));
    assert_eq!(
        found,
        Read { messages: vec![too_deep(CONDITIONALS)], text: String::new(), time: None }
    );

    // an error, a warning and a `default_transition in front of the limit
    let front = "`NOT_A_MACRO\n`undef A\n`default_transition 1n\nfirst\n";
    let found = read(&format!("{front}{}", conditionals(IFNDEF, LIMIT + 1, "inner\n")));
    let messages = [
        "macro '`NOT_A_MACRO' has not been declared".to_owned(),
        "cannot undefine macro '`A'".to_owned(),
        too_deep(CONDITIONALS),
    ];
    assert_eq!(found, Read { messages: messages.to_vec(), text: String::new(), time: None });
}
