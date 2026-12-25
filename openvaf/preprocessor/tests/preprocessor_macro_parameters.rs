//! A macro has as many parameters as its definition names: Syntax 10-3 of Verilog-AMS
//! 2023 has no limit of the list of formal arguments. Each name in the text of the macro
//! stands for the argument of its own parameter.
//!
//! The number of a parameter is kept in 32 bits. The tests read the value of each argument
//! around the 256th, where a number of eight bits ends and starts again at 0, so that an
//! argument in the place of another is seen too.

mod sources;

use preprocessor::{preprocess, Preprocess};
use sources::Sources;

fn run(text: &str) -> Preprocess {
    let (sources, file) = Sources::with_file("/preprocessor_macro_parameters.va", text);
    preprocess(&sources, file)
}

/// The text that leaves the preprocessor, without its blanks and line ends
fn expansion(text: &str) -> String {
    let preprocess = run(text);
    assert!(preprocess.diagnostics.is_empty(), "{:?}", preprocess.diagnostics);
    let tokens =
        preprocess.ts.iter().map(|token| &text[token.span.to_file_span(&preprocess.sm).range]);
    tokens.collect::<String>().split_whitespace().collect()
}

/// `` `define M(p0,p1,...) <text> `` with `count` parameters
fn define(count: usize, text: &str) -> String {
    let params: Vec<String> = (0..count).map(|k| format!("p{k}")).collect();
    format!("`define M({}) {text}\n", params.join(","))
}

/// What `x` is set to by a call of the macro with `count` parameters and the text `text`:
/// the argument of the parameter `p<k>` is the number 1000 + k
fn value(count: usize, text: &str) -> String {
    let args: Vec<String> = (0..count).map(|k| (1000 + k).to_string()).collect();
    let module = format!("module m;\nreal x;\nanalog x = `M({});\nendmodule\n", args.join(","));
    let expansion = expansion(&format!("{}{module}", define(count, text)));
    let value = expansion
        .strip_prefix("modulem;realx;analogx=")
        .and_then(|rest| rest.strip_suffix(";endmodule"));
    value.unwrap_or_else(|| panic!("{expansion}")).to_owned()
}

/// The last of 256 parameters
#[test]
fn parameter_256() {
    assert_eq!(value(256, "p255"), "1255");
    assert_eq!(value(256, "p255 + p0 + p255"), "1255+1000+1255");
}

/// The 256th and the 257th of 257 parameters, beside the first: the number of the 257th
/// is 256, which is 0 in eight bits
#[test]
fn parameters_256_and_257() {
    assert_eq!(value(257, "p255"), "1255");
    assert_eq!(value(257, "p256"), "1256");
    assert_eq!(value(257, "p256 + p255 + p0 + p1"), "1256+1255+1000+1001");
}

/// 1000 parameters: the last, and those whose numbers are 0 and 255 in eight bits
#[test]
fn parameters_1000() {
    assert_eq!(value(1000, "p999"), "1999");
    assert_eq!(
        value(1000, "p999 + p256 + p511 + p512 + p767 + p0"),
        "1999+1256+1511+1512+1767+1000"
    );
}

/// A macro that is defined and not called: its text is read where it is defined
#[test]
fn macro_not_called() {
    for (count, text) in [(256, "p255"), (257, "p255"), (257, "p256"), (1000, "p999")] {
        let source = format!("{}module m;\nendmodule\n", define(count, text));
        assert_eq!(expansion(&source), "modulem;endmodule", "{count} parameters, {text}");
    }
}

/// What was read before: a parameter below 255, of a macro with 255, 256 and 300
/// parameters, and a text that names none
#[test]
fn parameters_below_255() {
    assert_eq!(value(255, "p254"), "1254");
    assert_eq!(value(256, "p254"), "1254");
    assert_eq!(value(256, "7"), "7");
    assert_eq!(value(300, "p0 + p254"), "1000+1254");
}
