//! What the tests of the forms that are refused share: the compiler is run on a text, and
//! what it wrote is compared. A test file has its own folder for the files that it
//! compiles, its function `dir`, and uses what it needs of this module.
#![allow(dead_code)]

use std::path::Path;
use std::process::Command;

use super::dir;

/// The modes in which each text is compiled
pub const MODES: [&[&str]; 3] = [&[], &["-s"], &["-O", "0"]];

/// A second, whole module behind the text that is tested
pub const SECOND: &str = "module second;\n    real y;\n    analog y = 1.0;\nendmodule\n";

/// Compiles `text` as the file `<name>.va` with the options `args`, beside the files
/// `included`: what the compiler writes to stderr, without the colours, its exit code and
/// whether it wrote a library
pub fn compile(
    name: &str,
    text: &str,
    included: &[(&str, &str)],
    args: &[&str],
) -> (String, Option<i32>, bool) {
    let source = dir().join(format!("{name}.va"));
    let lib = dir().join(format!("{name}.osdi"));
    std::fs::write(&source, text).unwrap();
    for (file, text) in included {
        std::fs::write(dir().join(file), text).unwrap();
    }
    let _ = std::fs::remove_file(&lib);
    let out = Command::new(env!("CARGO_BIN_EXE_openvaf-r"))
        .args(args)
        .arg("-o")
        .arg(&lib)
        .arg(&source)
        .output()
        .unwrap();
    let written = lib.exists();
    let _ = std::fs::remove_file(&lib);
    let _ = std::fs::remove_file(&source);
    for (file, _) in included {
        let _ = std::fs::remove_file(dir().join(file));
    }
    let mut stderr = String::new();
    let mut colour = false;
    for c in String::from_utf8_lossy(&out.stderr).chars() {
        match c {
            '\u{1b}' => colour = true,
            'm' if colour => colour = false,
            _ if !colour => stderr.push(c),
            _ => (),
        }
    }
    (stderr, out.status.code(), written)
}

/// `text` with LF or with CRLF line ends
pub fn line_ends(text: &str, crlf: bool) -> String {
    if crlf {
        text.replace('\n', "\r\n")
    } else {
        text.to_owned()
    }
}

/// `text` is refused in every mode and with both line ends: no library, and the errors
/// `errors`, of which the first one is at `at` (a file, a line and a column) if that is
/// given
pub fn refused_with(
    name: &str,
    text: &str,
    included: &[(&str, &str)],
    errors: &[&str],
    at: Option<(&str, usize, usize)>,
) {
    let expected: Vec<String> = errors.iter().map(|error| format!("error: {error}")).collect();
    for crlf in [false, true] {
        let text = line_ends(text, crlf);
        let included: Vec<(&str, String)> =
            included.iter().map(|(file, text)| (*file, line_ends(text, crlf))).collect();
        let included: Vec<(&str, &str)> =
            included.iter().map(|(file, text)| (*file, text.as_str())).collect();
        for mode in MODES {
            let (stderr, code, written) = compile(name, &text, &included, mode);
            let what = format!("{name}, CRLF {crlf}, {mode:?}: {stderr}");
            assert!(!stderr.contains("panicked"), "{what}");
            assert_eq!(code, Some(65), "{what}");
            let lines: Vec<&str> =
                stderr.lines().filter(|line| line.starts_with("error")).collect();
            let (last, lines) = lines.split_last().unwrap_or_else(|| panic!("{what}"));
            assert_eq!(lines, expected, "{what}");
            assert!(last.ends_with(&format!("due to {} previous errors", errors.len())), "{what}");
            if let Some((file, line, column)) = at {
                assert!(stderr.contains(&format!("{file}:{line}:{column}\n")), "{what}");
            }
            assert!(!written, "{what}: a library was written");
        }
    }
}

/// [`refused_with`] for a text of one file, whose first error is at `line` and `column`;
/// and the same with a second module behind the text
pub fn refused(name: &str, text: &str, errors: &[&str], line: usize, column: usize) {
    let file = format!("{name}.va");
    refused_with(name, text, &[], errors, Some((&file, line, column)));
    let text = format!("{text}{SECOND}");
    refused_with(name, &text, &[], errors, Some((&file, line, column)));
}

/// `text` compiles in every mode and with both line ends, without a diagnostic
pub fn compiles(name: &str, text: &str, included: &[(&str, &str)]) {
    for crlf in [false, true] {
        let text = line_ends(text, crlf);
        for mode in MODES {
            let (stderr, code, written) = compile(name, &text, included, mode);
            let what = format!("{name}, CRLF {crlf}, {mode:?}: {stderr}");
            assert_eq!(code, Some(0), "{what}");
            assert!(!stderr.contains("error") && !stderr.contains("warning"), "{what}");
            assert!(written, "{what}: no library was written");
        }
    }
}

/// `text` is refused, with LF and with CRLF line ends, and its first error is `error`,
/// marked at `line` and `column` of the file `<name>.va`: the line behind the message is
/// ` --> <path of the file>:<line>:<column>`
pub fn marked_at(name: &str, text: &str, error: &str, line: usize, column: usize) {
    let place = format!("{name}.va:{line}:{column}");
    for crlf in [false, true] {
        let (stderr, code, _) = compile(name, &line_ends(text, crlf), &[], &[]);
        let what = format!("{name}, CRLF {crlf}: {stderr}");
        assert_eq!(code, Some(65), "{what}");
        let mut lines = stderr.lines().skip_while(|line| !line.starts_with("error"));
        assert_eq!(lines.next(), Some(format!("error: {error}").as_str()), "{what}");
        let marked = lines.next().and_then(|line| line.trim_start().strip_prefix("--> "));
        let marked = marked.and_then(|path| Path::new(path).file_name()?.to_str());
        assert_eq!(marked, Some(place.as_str()), "{what}");
    }
}
