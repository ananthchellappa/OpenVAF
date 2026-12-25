//! A conditional (`` `ifdef `` or `` `ifndef `` up to its `` `endif ``) has one `` `else ``,
//! and no `` `elsif `` behind it. A second `` `else `` and an `` `elsif `` behind the
//! `` `else `` are errors, whichever part of the conditional is taken and also in a part
//! that is skipped, where an `` `ifdef `` without its `` `endif `` is an error too. The
//! text behind such a directive is skipped, as it was: before, without a word.
//!
//! A `` `else ``, `` `elsif `` or `` `endif `` where no conditional is open is named as that.

mod sources;

use preprocessor::preprocess;
use sources::Sources;

const ELSE_AFTER_ELSE: &str = "`else after `else in the same conditional";
const ELSIF_AFTER_ELSE: &str = "`elsif after `else in the same conditional";

/// The text that leaves the preprocessor, without its blanks and line ends, and the
/// messages of its diagnostics. The macros `defined` are defined in front of `text`.
fn run(defined: &[&str], text: &str) -> (String, Vec<String>) {
    let defines: String = defined.iter().map(|name| format!("`define {name}\n")).collect();
    let text = format!("{defines}{text}");
    let (sources, file) = Sources::with_file("/preprocessor_conditional.va", &text);
    let preprocess = preprocess(&sources, file);
    let tokens =
        preprocess.ts.iter().map(|token| &text[token.span.to_file_span(&preprocess.sm).range]);
    let expansion = tokens.collect::<String>().split_whitespace().collect();
    (expansion, preprocess.diagnostics.iter().map(|diagnostic| diagnostic.to_string()).collect())
}

/// With the macros `defined`, `text` becomes `expansion` and has the diagnostics `messages`
fn check(defined: &[&str], text: &str, expansion: &str, messages: &[&str]) {
    let (actual, diagnostics) = run(defined, text);
    assert_eq!(diagnostics, messages, "{defined:?}: {text}");
    assert_eq!(actual, expansion, "{defined:?}: {text}");
}

#[test]
fn else_twice() {
    let text = "`ifdef A\none\n`else\ntwo\n`else\nthree\n`endif\nend\n";
    check(&[], text, "twoend", &[ELSE_AFTER_ELSE]);
    check(&["A"], text, "oneend", &[ELSE_AFTER_ELSE]);
    let text = "`ifndef A\none\n`else\ntwo\n`else\nthree\n`endif\nend\n";
    check(&[], text, "oneend", &[ELSE_AFTER_ELSE]);
    check(&["A"], text, "twoend", &[ELSE_AFTER_ELSE]);
}

/// Each `` `else `` behind the first one is an error
#[test]
fn else_three_times() {
    let text = "`ifdef A\none\n`else\ntwo\n`else\nthree\n`else\nfour\n`endif\nend\n";
    check(&[], text, "twoend", &[ELSE_AFTER_ELSE, ELSE_AFTER_ELSE]);
    check(&["A"], text, "oneend", &[ELSE_AFTER_ELSE, ELSE_AFTER_ELSE]);
}

#[test]
fn else_twice_on_one_line() {
    let text = "`ifdef A\none\n`else `else\ntwo\n`endif\nend\n";
    check(&[], text, "end", &[ELSE_AFTER_ELSE]);
    check(&["A"], text, "oneend", &[ELSE_AFTER_ELSE]);
}

#[test]
fn elsif_behind_else() {
    let text = "`ifdef A\none\n`else\ntwo\n`elsif B\nthree\n`endif\nend\n";
    check(&[], text, "twoend", &[ELSIF_AFTER_ELSE]);
    check(&["A"], text, "oneend", &[ELSIF_AFTER_ELSE]);
    check(&["B"], text, "twoend", &[ELSIF_AFTER_ELSE]);
    check(&["A", "B"], text, "oneend", &[ELSIF_AFTER_ELSE]);
}

#[test]
fn elsif_and_else_behind_else() {
    let text = "`ifdef A\none\n`else\ntwo\n`elsif B\nthree\n`else\nfour\n`endif\nend\n";
    let messages = [ELSIF_AFTER_ELSE, ELSE_AFTER_ELSE];
    check(&[], text, "twoend", &messages);
    check(&["A"], text, "oneend", &messages);
    check(&["B"], text, "twoend", &messages);
    check(&["A", "B"], text, "oneend", &messages);
}

/// The second `` `else `` behind a part of an `` `elsif ``
#[test]
fn else_twice_behind_elsif() {
    let text = "`ifdef A\none\n`elsif B\ntwo\n`else\nthree\n`else\nfour\n`endif\nend\n";
    check(&[], text, "threeend", &[ELSE_AFTER_ELSE]);
    check(&["A"], text, "oneend", &[ELSE_AFTER_ELSE]);
    check(&["B"], text, "twoend", &[ELSE_AFTER_ELSE]);
    check(&["A", "B"], text, "oneend", &[ELSE_AFTER_ELSE]);
}

/// A conditional in a part of another one: in a part that is taken, and in one that is
/// skipped
#[test]
fn else_twice_in_inner_conditional() {
    let text = "`ifdef A\n`ifdef B\none\n`else\ntwo\n`else\nthree\n`endif\n`endif\nend\n";
    check(&["A"], text, "twoend", &[ELSE_AFTER_ELSE]);
    check(&["A", "B"], text, "oneend", &[ELSE_AFTER_ELSE]);
    check(&[], text, "end", &[ELSE_AFTER_ELSE]);
    check(&["B"], text, "end", &[ELSE_AFTER_ELSE]);
    // behind the part that was taken
    let text = "`ifdef A\nzero\n`else\n`ifdef B\none\n`else\ntwo\n`elsif C\n`endif\n`endif\nend\n";
    check(&["A"], text, "zeroend", &[ELSIF_AFTER_ELSE]);
    check(&[], text, "twoend", &[ELSIF_AFTER_ELSE]);
}

/// The `` `else `` of the outer conditional behind an inner one that has its own: each
/// conditional counts its own
#[test]
fn else_of_inner_and_of_outer_conditional() {
    let text = "`ifdef A\n`ifdef B\none\n`else\ntwo\n`endif\n`else\nthree\n`endif\nend\n";
    check(&[], text, "threeend", &[]);
    check(&["A"], text, "twoend", &[]);
    check(&["B"], text, "threeend", &[]);
    check(&["A", "B"], text, "oneend", &[]);
    // the inner one has two, the outer one has one
    let text = "`ifdef A\n`ifdef B\n`else\n`else\n`endif\n`else\nthree\n`endif\nend\n";
    check(&[], text, "threeend", &[ELSE_AFTER_ELSE]);
    check(&["A"], text, "end", &[ELSE_AFTER_ELSE]);
}

/// The conditional that follows one with two `` `else `` has none of them
#[test]
fn next_conditional_starts_anew() {
    let text = "`ifdef A\n`else\n`else\n`endif\n`ifdef A\none\n`else\ntwo\n`endif\nend\n";
    check(&[], text, "twoend", &[ELSE_AFTER_ELSE]);
    check(&["A"], text, "oneend", &[ELSE_AFTER_ELSE]);
}

/// Any number of `` `elsif `` stands in front of the `` `else ``: the first part that
/// holds is taken
#[test]
fn elsif_in_front_of_else() {
    let text = "`ifdef A\none\n`elsif B\ntwo\n`elsif C\nthree\n`else\nfour\n`endif\nend\n";
    check(&[], text, "fourend", &[]);
    check(&["A"], text, "oneend", &[]);
    check(&["B"], text, "twoend", &[]);
    check(&["C"], text, "threeend", &[]);
    check(&["B", "C"], text, "twoend", &[]);
    check(&["A", "B", "C"], text, "oneend", &[]);
    // the same name twice
    let text = "`ifdef A\none\n`elsif B\ntwo\n`elsif B\nthree\n`endif\nend\n";
    check(&[], text, "end", &[]);
    check(&["B"], text, "twoend", &[]);
}

/// A conditional without its `` `endif `` is an error in a part that is skipped as it is
/// in one that is taken: what is skipped is read for its conditionals
#[test]
fn ifdef_without_endif() {
    let eof = ["unexpected EOF, expected `endif"];
    check(&[], "`ifdef A\none\n", "", &eof);
    check(&["A"], "`ifdef A\none\n", "one", &eof);
    check(&[], "`ifdef A\n`ifdef B\none\n`endif\n", "", &eof);
    check(&["A"], "`ifdef A\n`ifdef B\none\n`endif\n", "", &eof);
}

/// No conditional is open: the directive is named. The name behind such an `` `elsif ``
/// stays text, as it did.
#[test]
fn without_ifdef() {
    check(&[], "one\n`else\ntwo\n", "onetwo", &["`else without `ifdef"]);
    check(&[], "one\n`elsif A\ntwo\n", "oneAtwo", &["`elsif without `ifdef"]);
    check(&[], "one\n`endif\ntwo\n", "onetwo", &["`endif without `ifdef"]);
    // behind a conditional that is closed
    check(&[], "`ifdef A\none\n`endif\n`endif\ntwo\n", "two", &["`endif without `ifdef"]);
    let text = "`ifdef A\none\n`else\n`endif\n`else\ntwo\n";
    check(&["A"], text, "onetwo", &["`else without `ifdef"]);
}
