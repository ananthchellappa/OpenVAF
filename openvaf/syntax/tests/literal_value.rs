//! The value of a literal that is not whole: a real number whose exponent has no digit,
//! and a string that the file ends in. Reading the value does not panic, and the number
//! is an error of the syntax.
//!
//! The texts are constants because the point of the strings is their last byte: nothing
//! stands behind it, and an editor adds a line end to a file.

mod sources;

use sources::Sources;
use syntax::ast::{self, AstToken};
use syntax::{preprocess, Parse, SourceFile};

fn parse(text: &str) -> Parse<SourceFile> {
    let (sources, file) = Sources::with_file("/literal_value.va", text);
    let preprocess = preprocess(&sources, file);
    SourceFile::parse(&sources, file, &preprocess)
}

/// The tokens of the kind `T` in the syntax tree, in the order of the text
fn tokens<T: AstToken>(parse: &Parse<SourceFile>) -> Vec<T> {
    parse
        .syntax_node()
        .descendants_with_tokens()
        .filter_map(|it| it.into_token().and_then(T::cast))
        .collect()
}

fn errors(parse: &Parse<SourceFile>) -> Vec<String> {
    parse.errors().iter().map(|err| err.to_string()).collect()
}

fn assignment(value: &str) -> String {
    format!("module m;\nreal x;\nanalog x = {value};\nendmodule\n")
}

/// Digits and an `e` without a digit behind it, with a sign and without: "unsigned_number
/// [ . unsigned_number ] exp [ sign ] unsigned_number" (Verilog-AMS 2023, Syntax 2-2) has
/// one. The lexer makes one token of such a text. It is one error, and the token has a
/// value that can be read.
#[test]
fn real_exponent_without_digits() {
    for number in ["1e", "1e-", "1.5e+", "1E", "1e_", "1E+_"] {
        let parse = parse(&assignment(number));
        let numbers: Vec<ast::StdRealNumber> = tokens(&parse);
        assert_eq!(numbers.len(), 1, "{number}");
        assert_eq!(numbers[0].syntax().text(), number);
        let _ = numbers[0].value();
        assert_eq!(errors(&parse), ["the exponent of a real number has no digits"], "{number}");
    }
}

/// A number whose exponent has a digit and a number with a scale factor keep their values
#[test]
fn real_numbers_keep_their_values() {
    for (number, value) in [("1e3", 1e3), ("1E-3", 1e-3), ("1.5e+3", 1.5e3)] {
        let parse = parse(&assignment(number));
        let numbers: Vec<ast::StdRealNumber> = tokens(&parse);
        assert_eq!(numbers.iter().map(|it| it.value()).collect::<Vec<_>>(), [value], "{number}");
        assert_eq!(errors(&parse), [""; 0], "{number}");
    }
    let parse = parse(&assignment("2.5k"));
    let numbers: Vec<ast::SiRealNumber> = tokens(&parse);
    assert_eq!(numbers.iter().map(|it| it.value()).collect::<Vec<_>>(), [2.5e3]);
    assert_eq!(errors(&parse), [""; 0]);
}

/// Where a string value stands: the first value of a parameter, an argument of `$strobe`
/// and the value of an attribute. The string follows, and the text ends with it.
const STRING_PLACES: [&str; 3] =
    ["module m;\nparameter string s = ", "module m;\nanalog $strobe(", "module m;\n(* desc = "];

/// The value and the unescaped value of each string of `text`
fn string_values(text: &str) -> Vec<(String, String)> {
    let parse = parse(text);
    let strings: Vec<ast::StrLit> = tokens(&parse);
    strings.iter().map(|it| (it.value().to_owned(), it.unescaped_value())).collect()
}

/// A `"` that is the last byte of the file is a string without a character
#[test]
fn string_lone_quote() {
    for place in STRING_PLACES {
        let values = string_values(&format!("{place}\""));
        assert_eq!(values, [(String::new(), String::new())], "{place}");
    }
}

/// A string that the file ends in has no closing quote: its value is all that follows the
/// opening one
#[test]
fn string_not_ended() {
    for place in STRING_PLACES {
        for (string, value, unescaped) in [
            ("\"abc", "abc", "abc"),
            // a backslash is the last byte
            ("\"abc\\", "abc\\", "abc\\"),
            // a backslash and a quote are the last bytes: the quote is escaped, it closes
            // nothing
            ("\"abc\\\"", "abc\\\"", "abc\""),
        ] {
            let values = string_values(&format!("{place}{string}"));
            assert_eq!(values, [(value.to_owned(), unescaped.to_owned())], "{place}{string}");
        }
    }
}

/// The value of a string that has both quotes is what stands between them
#[test]
fn whole_strings_keep_their_values() {
    for (string, value, unescaped) in [
        ("\"\"", "", ""),
        ("\"a\"", "a", "a"),
        ("\"a\\\"b\"", "a\\\"b", "a\"b"),
        ("\"a\\\\\"", "a\\\\", "a\\"),
    ] {
        let text = format!("module m;\nparameter string s = {string};\nendmodule\n");
        let parse = parse(&text);
        let strings: Vec<ast::StrLit> = tokens(&parse);
        let values: Vec<_> = strings.iter().map(|it| (it.value(), it.unescaped_value())).collect();
        assert_eq!(values, [(value, unescaped.to_owned())], "{string}");
        assert_eq!(errors(&parse), [""; 0], "{string}");
    }
}
