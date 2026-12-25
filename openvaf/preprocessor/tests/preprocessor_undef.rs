//! `` `undef `` is followed by the name of a macro. A token that is no name (a number, a
//! string, the call of a macro, a sign, a directive, the end of the file) is an error and
//! stays text of the source. Before, the directive took any token for the name: it warned
//! that no such macro is defined, and the token was gone from the text.
//!
//! As it was: the name may stand on the next line (as that of `` `ifdef `` and of
//! `` `define `` may), and a name that is not defined is a warning.

mod sources;

use preprocessor::preprocess;
use sources::Sources;

const NAME_EXPECTED: &str = "unexpected token, expected 'an identifier'";

/// The text that leaves the preprocessor, without its blanks and line ends, and the
/// messages of its diagnostics
fn run(text: &str) -> (String, Vec<String>) {
    let (sources, file) = Sources::with_file("/preprocessor_undef.va", text);
    let preprocess = preprocess(&sources, file);
    let tokens =
        preprocess.ts.iter().map(|token| &text[token.span.to_file_span(&preprocess.sm).range]);
    let expansion = tokens.collect::<String>().split_whitespace().collect();
    (expansion, preprocess.diagnostics.iter().map(|diagnostic| diagnostic.to_string()).collect())
}

/// `text` becomes `expansion` and has the diagnostics `messages`
fn check(text: &str, expansion: &str, messages: &[&str]) {
    let (actual, diagnostics) = run(text);
    assert_eq!(diagnostics, messages, "{text}");
    assert_eq!(actual, expansion, "{text}");
}

#[test]
fn at_the_end_of_the_file() {
    check("`undef", "", &[NAME_EXPECTED]);
    check("`undef\n", "", &[NAME_EXPECTED]);
    check("module m;\nendmodule\n`undef\n", "modulem;endmodule", &[NAME_EXPECTED]);
}

#[test]
fn number_and_string() {
    check("`undef 5\nend\n", "5end", &[NAME_EXPECTED]);
    check("`undef 2.5\nend\n", "2.5end", &[NAME_EXPECTED]);
    check("`undef \"X\"\nend\n", "\"X\"end", &[NAME_EXPECTED]);
}

#[test]
fn sign() {
    check("one\n`undef + two\n", "one+two", &[NAME_EXPECTED]);
    check("one\n`undef\n;\n", "one;", &[NAME_EXPECTED]);
    check("`undef (X)\n", "(X)", &[NAME_EXPECTED]);
}

/// The call of a macro is no name: the macro stays defined, and the call is one
#[test]
fn macro_call() {
    check("`define X 1\n`undef `X\n`X\n", "11", &[NAME_EXPECTED]);
}

/// A directive behind it is read as the directive
#[test]
fn directive() {
    check("`undef `define X 1\n`ifdef X\nyes\n`endif\n", "yes", &[NAME_EXPECTED]);
    check("`undef `ifdef X\nyes\n`endif\nend\n", "end", &[NAME_EXPECTED]);
    check("`define X\n`undef `undef X\n`ifdef X\nyes\n`endif\nend\n", "end", &[NAME_EXPECTED]);
}

#[test]
fn name() {
    check("`define X 1\n`undef X\n`ifdef X\nyes\n`else\nno\n`endif\n", "no", &[]);
    // on the next line
    check("`define X 1\n`undef\nX\n`ifdef X\nyes\n`else\nno\n`endif\n", "no", &[]);
    // what follows the name is text
    check("`define X 1\n`undef X Y\n`ifdef X\nyes\n`endif\n", "Y", &[]);
    // a reserved word is a name here
    check("`undef module\nend\n", "end", &["cannot undefine macro '`module'"]);
}

/// A name that is not defined is a warning, as it was
#[test]
fn name_that_is_not_defined() {
    check("`undef NEVER\nend\n", "end", &["cannot undefine macro '`NEVER'"]);
    check("`define X 1\n`undef X\n`undef X\nend\n", "end", &["cannot undefine macro '`X'"]);
    // a predefined macro of Verilog-AMS (Verilog-AMS 2023, 10.4): left alone, no message
    check("`undef __VAMS_ENABLE__\nend\n", "end", &[]);
}
