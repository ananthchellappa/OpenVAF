//! The call of a macro in the text of a `` `define `` ends with that text, and a
//! `` `define `` without a name has no list of parameters: the preprocessor answers with
//! its diagnostics. Calls and definitions that are whole stay what they are.

mod sources;

use preprocessor::diagnostics::PreprocessorDiagnostic::{
    self, MacroArgumentCountMismatch, MissingOrUnexpectedToken, UnexpectedEof,
};
use preprocessor::sourcemap::{CtxSpan, SourceContext};
use preprocessor::{preprocess, Preprocess};
use sources::Sources;
use text_size::TextRange;

fn run(text: &str) -> Preprocess {
    let (sources, file) = Sources::with_file("/preprocessor_macro_call.va", text);
    preprocess(&sources, file)
}

fn diagnostics(text: &str) -> Vec<PreprocessorDiagnostic> {
    run(text).diagnostics.to_vec()
}

/// The text that leaves the preprocessor, without its blanks and line ends
fn expansion(text: &str) -> String {
    let preprocess = run(text);
    assert!(preprocess.diagnostics.is_empty(), "{:?}", preprocess.diagnostics);
    let tokens =
        preprocess.ts.iter().map(|token| &text[token.span.to_file_span(&preprocess.sm).range]);
    tokens.collect::<String>().split_whitespace().collect()
}

/// The bytes `start..end` of the text
fn span(start: u32, end: u32) -> CtxSpan {
    CtxSpan { range: TextRange::new(start.into(), end.into()), ctx: SourceContext::ROOT }
}

fn call_open(start: u32, end: u32) -> PreprocessorDiagnostic {
    UnexpectedEof { expected: ")", span: span(start, end) }
}

fn name_expected(expected_at: CtxSpan, span: CtxSpan) -> PreprocessorDiagnostic {
    MissingOrUnexpectedToken { expected: "an identifier", expected_at, span }
}

/// The text of a macro ends in the arguments of a macro call (a line continuation that
/// was forgotten), and the next line begins with a parenthesis: the call ends with the
/// text of the macro, and the parenthesis is no part of it
#[test]
fn define_macro_call_open_at_parenthesis() {
    let module = "module m;\nendmodule\n";
    assert_eq!(diagnostics(&format!("`define B `A(1,\n(\n{module}")), [call_open(16, 17)]);
    // a parenthesis of the argument is open, and the next line closes it
    assert_eq!(diagnostics(&format!("`define B(z) `A(z, (1\n)\n{module}")), [call_open(22, 23)]);
    // a comma
    assert_eq!(diagnostics(&format!("`define B `A(1,\n,(\n{module}")), [call_open(16, 17)]);
}

/// The macro whose text ends in the arguments of a macro call is used, and the next line
/// begins with the parenthesis or the comma that the call lacks: they are no part of the
/// call, which ends with the text of the macro
#[test]
fn define_macro_call_open_used() {
    let module = "module m;\nreal v;\nanalog v = `B;\nendmodule\n";
    let a = "`define A(x,y) x\n";
    assert_eq!(diagnostics(&format!("{a}`define B `A(1,\n)\n{module}")), [call_open(33, 34)]);
    // the call has no argument
    assert_eq!(
        diagnostics(&format!("`define A(x) x\n`define B `A(\n)\n{module}")),
        [call_open(29, 30)]
    );
    // a comma
    assert_eq!(diagnostics(&format!("{a}`define B `A(1,\n,2)\n{module}")), [call_open(33, 34)]);
}

/// A macro call ends with the file, which has no line end: its last token is a part of
/// the call
#[test]
fn macro_call_at_the_end_of_the_file() {
    assert_eq!(expansion("`define E(a) a\nmodule m;\n`E(endmodule)"), "modulem;endmodule");
    assert_eq!(expansion("`define E(a) a\nmodule m;\n`E((endmodule))"), "modulem;(endmodule)");
    // the call is open: the last token is 35 bytes behind the start of the text
    let text = "`define E(a) a\nmodule m;\nendmodule\n";
    assert_eq!(diagnostics(&format!("{text}`E((1")), [call_open(39, 40)]);
    let two_arguments = MacroArgumentCountMismatch { expected: 1, found: 2, span: span(35, 40) };
    assert_eq!(diagnostics(&format!("{text}`E(1,")), [call_open(40, 40), two_arguments]);
    // a parenthesis of the argument is the last token
    assert_eq!(diagnostics(&format!("{text}`E((1)")), [call_open(41, 41)]);
    assert_eq!(diagnostics(&format!("{text}`E(1(")), [call_open(40, 40)]);
}

/// What stands behind `` `define `` is no name, and a list follows it: the name is
/// reported, once
#[test]
fn define_no_name_with_list() {
    let module = "module m;\nendmodule\n";
    assert_eq!(
        diagnostics(&format!("`define 1(a) x\n{module}")),
        [name_expected(span(0, 7), span(8, 9))]
    );
    // the call of a macro
    assert_eq!(
        diagnostics(&format!("`define `X(a) a\n{module}")),
        [name_expected(span(0, 7), span(8, 10))]
    );
}

/// The arguments of a macro call in the text of a macro go over two lines with a line
/// continuation
#[test]
fn define_macro_call_over_two_lines() {
    let text = "`define A(x,y) x+y\n`define B `A(1, \\\n2)\nmodule m;\nreal v;\nanalog v = `B;\nendmodule\n";
    assert_eq!(expansion(text), "modulem;realv;analogv=1+2;endmodule");
}

/// The arguments of a macro call outside a `` `define `` go over two and over three
/// lines, without a line continuation: the call ends at its parenthesis
#[test]
fn macro_call_over_lines() {
    let head = "`define A(x,y) x+y\nmodule m;\nreal v;\n";
    let expanded = "modulem;realv;analogv=1+2;endmodule";
    assert_eq!(expansion(&format!("{head}analog v = `A(1,\n2);\nendmodule\n")), expanded);
    // the parenthesis that closes begins a line
    assert_eq!(expansion(&format!("{head}analog v = `A(1, 2\n);\nendmodule\n")), expanded);
    // three lines
    assert_eq!(expansion(&format!("{head}analog v = `A(1,\n2\n);\nendmodule\n")), expanded);
    assert_eq!(expansion(&format!("{head}analog v = `A(\n1\n, 2);\nendmodule\n")), expanded);
    // a parenthesis of an argument is open at the line ends
    assert_eq!(
        expansion(&format!("{head}analog v = `A((1 -\n3\n), 2);\nendmodule\n")),
        "modulem;realv;analogv=(1-3)+2;endmodule"
    );
}

/// A macro with a parameter is called
#[test]
fn define_with_parameter() {
    let text = "`define A(a) a\nmodule m;\nreal v;\nanalog v = `A(1.5);\nendmodule\n";
    assert_eq!(expansion(text), "modulem;realv;analogv=1.5;endmodule");
}
