//! A source that ends inside a directive or that leaves a part of one out: the
//! preprocessor answers with its diagnostics.
//!
//! The texts are constants because the point of some is their last byte: no line end
//! stands behind it, and an editor adds one to a file.

mod sources;

use preprocessor::diagnostics::PreprocessorDiagnostic::{
    self, FileNotFound, MacroNotFound, MissingOrUnexpectedToken, UnexpectedEof,
};
use preprocessor::preprocess;
use preprocessor::sourcemap::{CtxSpan, SourceContext};
use sources::Sources;
use text_size::TextRange;

fn diagnostics(text: &str) -> Vec<PreprocessorDiagnostic> {
    let (sources, file) = Sources::with_file("/preprocessor_eof.va", text);
    preprocess(&sources, file).diagnostics.to_vec()
}

/// The bytes `start..end` of the text
fn span(start: u32, end: u32) -> CtxSpan {
    CtxSpan { range: TextRange::new(start.into(), end.into()), ctx: SourceContext::ROOT }
}

fn name_expected(expected_at: CtxSpan, span: CtxSpan) -> PreprocessorDiagnostic {
    MissingOrUnexpectedToken { expected: "an identifier", expected_at, span }
}

/// A `"` as the last byte of the file is a string that does not end: it names no file
#[test]
fn include_lone_quote() {
    assert_eq!(diagnostics("`include \""), [UnexpectedEof { expected: "\"", span: span(9, 10) }]);
}

/// The file ends in the name: no file is looked for (it was `ab`)
#[test]
fn include_string_not_ended() {
    assert_eq!(
        diagnostics("`include \"abc"),
        [UnexpectedEof { expected: "\"", span: span(9, 13) }]
    );
    // the line end is a part of such a string
    assert_eq!(
        diagnostics("`include \"abc\n"),
        [UnexpectedEof { expected: "\"", span: span(9, 14) }]
    );
}

/// A string that ends is the name of a file
#[test]
fn include_string_ended() {
    let diagnostics = diagnostics("`include \"abc\"");
    let [FileNotFound { file, span: at, .. }] = diagnostics.as_slice() else {
        panic!("{diagnostics:?}")
    };
    assert_eq!((file.as_str(), *at), ("abc", Some(span(0, 14))));
}

/// `` `define `` as the last token of the file: the name is missing
#[test]
fn define_at_end() {
    assert_eq!(diagnostics("`define"), [name_expected(span(0, 7), span(7, 7))]);
    assert_eq!(diagnostics("`define\n"), [name_expected(span(0, 7), span(8, 8))]);
    let module = "module m;\nendmodule\n`define\n";
    assert_eq!(diagnostics(module), [name_expected(span(20, 27), span(28, 28))]);
}

/// The file ends in the arguments of a macro call, behind a line end
#[test]
fn macro_call_open() {
    assert_eq!(
        diagnostics("`A(\n"),
        [
            UnexpectedEof { expected: ")", span: span(4, 4) },
            MacroNotFound { name: "A".to_owned(), span: span(0, 3) }
        ]
    );
}

/// The text of a macro ends in the arguments of a macro call: a line continuation that
/// was forgotten
#[test]
fn define_macro_call_open() {
    assert_eq!(
        diagnostics("`define B `A(1,\nmodule m;\nendmodule\n"),
        [UnexpectedEof { expected: ")", span: span(16, 22) }]
    );
}

/// A parameter of a macro that is no name is reported once
#[test]
fn define_parameter_no_name() {
    assert_eq!(diagnostics("`define A(1)\n"), [name_expected(span(9, 10), span(10, 11))]);
}

/// Each token that is no name is reported and passed over
#[test]
fn define_parameters_no_names() {
    assert_eq!(
        diagnostics("`define A(1 2) x\n"),
        [
            name_expected(span(9, 10), span(10, 11)),
            MissingOrUnexpectedToken {
                expected: ")",
                expected_at: span(10, 11),
                span: span(12, 13)
            },
            name_expected(span(10, 11), span(12, 13)),
        ]
    );
}

/// A list of parameters without a name, or with a comma in front of the first one, is
/// reported once, as it was
#[test]
fn define_parameter_missing() {
    assert_eq!(diagnostics("`define A() x\n"), [name_expected(span(9, 10), span(10, 11))]);
    assert_eq!(diagnostics("`define A(,x) x\n"), [name_expected(span(9, 10), span(10, 11))]);
}
