//! A string that the file ends in, where a string value stands: the whole front end
//! answers with diagnostics. A `"` alone gives those that `"x` gives.
//!
//! The texts are constants because their point is their last byte: nothing stands behind
//! the string, and an editor adds a line end to a file.

use hir::CompilationDB;

/// The errors of `text`: the first line of each
fn errors(text: &str) -> Vec<String> {
    let db = CompilationDB::new_virtual(text).unwrap();
    let diagnostics = db.compilation_unit().test_diagnostics(&db);
    diagnostics.lines().filter(|line| line.starts_with("error")).map(str::to_owned).collect()
}

/// `place` is the text in front of the string
fn check(place: &str) {
    let with_a_character = errors(&format!("{place}\"x"));
    assert_eq!(with_a_character[0], "error: unexpected EOF, expected \"", "{place}");
    // the quote alone, three characters, a backslash at the end, a backslash and a quote
    // at the end (the quote is escaped, it closes nothing)
    for string in ["\"", "\"abc", "\"abc\\", "\"abc\\\""] {
        assert_eq!(errors(&format!("{place}{string}")), with_a_character, "{place}{string}");
    }
}

/// The first value of a parameter
#[test]
fn parameter_value() {
    check("module m;\nparameter string s = ");
}

/// An argument of `$strobe`
#[test]
fn strobe_argument() {
    check("module m;\nanalog $strobe(");
}

/// The value of an attribute
#[test]
fn attribute_value() {
    check("module m;\n(* desc = ");
}
