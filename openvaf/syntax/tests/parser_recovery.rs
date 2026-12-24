//! A list that the parser reads in a loop ends where nothing is left that the loop
//! consumes: the values of a case item at the end of a statement or of a block, the
//! arguments of `initial_step(` and `final_step(` at the end of the file.
//!
//! A regression fails no assertion here: under a limit of the memory of 3 GB
//! (`ulimit -v 3000000`) it ends by an allocation that fails. Without a limit it was not
//! measured whether the memory or the parser's own limit of looks ends it first.

mod sources;

use sources::Sources;
use syntax::{preprocess, SourceFile};

/// The errors of the parser for `text`
fn errors(text: &str) -> Vec<String> {
    let (sources, file) = Sources::with_file("/parser_recovery.va", text);
    let preprocess = preprocess(&sources, file);
    let parse = SourceFile::parse(&sources, file, &preprocess);
    parse.errors().iter().map(|err| err.to_string()).collect()
}

/// A text of these tests is refused with a few errors
fn check(text: &str) {
    let errors = errors(text);
    assert!((1..=6).contains(&errors.len()), "{text:?}: {errors:?}");
}

/// The tokens that end a statement or a block: an expression that is missing in front of
/// one of them is reported, and the token stays where it is
const STOPS: [&str; 5] = [";", "end", "endfunction", "endnature", "enddiscipline"];

/// Such a token where a value of a case item is read: as the first one, behind a comma,
/// behind a value and behind a token that is no value
#[test]
fn case_values_end_at_the_end_of_a_statement() {
    for stop in STOPS {
        for values in ["", "1, ", "1 ", "1, 2, ", ") "] {
            check(&format!("module m;\nanalog case (1)\n {values}{stop}\nendmodule\n"));
        }
    }
}

/// The file ends in the list of analyses of a global event, with a line end and without
#[test]
fn event_arguments_end_at_the_end_of_the_file() {
    for event in [
        "initial_step(",
        "final_step(\"ac\",",
        "initial_step(\"ac\"",
        "final_step(\"ac\", \"dc\"",
        "initial_step(1",
    ] {
        for line_end in ["", "\n"] {
            check(&format!("module m;\nanalog @({event}{line_end}"));
        }
    }
}
