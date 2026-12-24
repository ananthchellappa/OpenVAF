//! A source that ends too early: an error that the parser finds at the end of the text has
//! a place in the file.
//!
//! The texts are constants because their point is their last byte: no line end stands
//! behind the last token, and an editor adds one to a file.

mod sources;

use sources::Sources;
use syntax::sourcemap::FileSpan;
use syntax::{preprocess, SourceFile, SyntaxError, TextRange, TextSize};

/// The errors of the parser for `text`: the message of each and where it is marked in the
/// file
fn errors(text: &str) -> Vec<(String, TextRange)> {
    let (sources, file) = Sources::with_file("/syntax_eof.va", text);
    let preprocess = preprocess(&sources, file);
    let parse = SourceFile::parse(&sources, file, &preprocess);
    parse
        .errors()
        .iter()
        .map(|err| {
            let SyntaxError::UnexpectedToken { span, expected_at, .. } = err else {
                panic!("{err:?} is no error of the parser")
            };
            // where the missing token is expected is a place in the file too
            if let Some(expected_at) = expected_at {
                let FileSpan { range, .. } = parse.to_file_span(*expected_at, &preprocess.sm);
                assert!(range.is_empty());
            }
            let FileSpan { range, file: marked } = parse.to_file_span(*span, &preprocess.sm);
            assert_eq!(marked, file);
            (err.to_string(), range)
        })
        .collect()
}

fn check(text: &str, mark: TextRange, messages: &[&str]) {
    let expected: Vec<_> = messages.iter().map(|message| ((*message).to_owned(), mark)).collect();
    assert_eq!(errors(text), expected);
}

const PORT_LIST: &str = "module m(a, b";
const PORT_LIST_ERRORS: [&str; 4] = [
    "unexpected token EOF; expected ',' or ')'",
    "unexpected token EOF; expected ')'",
    "unexpected token EOF; expected ';'",
    "unexpected token EOF; expected 'endmodule'",
];

const MODULE: &str = "module";
const MODULE_ERRORS: [&str; 3] = [
    "unexpected token EOF; expected identifier",
    "unexpected token EOF; expected ';'",
    "unexpected token EOF; expected 'endmodule'",
];

/// `module m(a, b` and nothing more: the errors are marked at the end of the text
#[test]
fn port_list_without_line_end() {
    check(PORT_LIST, TextRange::empty(TextSize::of(PORT_LIST)), &PORT_LIST_ERRORS);
}

/// The smallest such text
#[test]
fn module_without_line_end() {
    check(MODULE, TextRange::empty(TextSize::of(MODULE)), &MODULE_ERRORS);
}

/// With a line end behind the last token the same errors are marked at the line end
#[test]
fn port_list_with_line_end() {
    let line_end = TextRange::at(TextSize::of(PORT_LIST), 1.into());
    check(&format!("{PORT_LIST}\n"), line_end, &PORT_LIST_ERRORS);
}

#[test]
fn module_with_line_end() {
    let line_end = TextRange::at(TextSize::of(MODULE), 1.into());
    check(&format!("{MODULE}\n"), line_end, &MODULE_ERRORS);
}

/// Blanks and a comment behind the last token: the mark is where it was, behind the token
#[test]
fn port_list_with_comment() {
    let behind = TextRange::at(TextSize::of(PORT_LIST), 1.into());
    check(&format!("{PORT_LIST}  // ports\n"), behind, &PORT_LIST_ERRORS);
}
