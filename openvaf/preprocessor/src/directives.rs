//! The compiler directives that are read and change nothing of an analog block.
//!
//! "The following compiler directives are supported" (Verilog-AMS 2023, 10.1) lists, beside
//! those of macros, conditions and files: `` `timescale ``, `` `celldefine `` and
//! `` `endcelldefine ``, `` `default_nettype ``, `` `unconnected_drive `` and
//! `` `nounconnected_drive ``, `` `pragma ``, `` `line ``, `` `resetall `` (all of IEEE Std
//! 1364), `` `default_discipline `` (10.2: "applied by discipline resolution ... to all
//! discrete signals without a discipline declaration"), `` `begin_keywords `` and
//! `` `end_keywords `` (10.6) and `` `default_transition `` (10.3). The time unit of
//! digital delays, cells, the type of implicit nets, the discipline of discrete signals and
//! the drive of unconnected ports have no meaning for a module that has an analog block
//! only. Their arguments are the rest of the line and are checked, so that a line that is
//! not such a directive is not dropped without a word.

use crate::parser::LineDirective;

const NET_TYPES: [&str; 11] =
    ["wire", "tri", "tri0", "tri1", "wand", "triand", "wor", "trior", "trireg", "uwire", "none"];

/// The qualifiers of `` `default_discipline `` (Verilog-AMS 2023, Syntax 10-1)
const QUALIFIERS: [&str; 15] = [
    "integer", "real", "reg", "wreal", "wire", "tri", "wand", "triand", "wor", "trior", "trireg",
    "tri0", "tri1", "supply0", "supply1",
];

/// The version specifiers of `` `begin_keywords `` that "must also be supported", and that
/// of the standard itself (Verilog-AMS 2023, 10.6)
pub(crate) const KEYWORD_VERSIONS: [&str; 5] =
    ["\"1364-1995\"", "\"1364-2001\"", "\"1364-2005\"", "\"VAMS-2.3\"", "\"VAMS-2023\""];

fn is_identifier(text: &str) -> bool {
    let mut chars = text.chars();
    match chars.next() {
        // an escaped identifier ends at the next blank
        Some('\\') => text.len() > 1,
        Some(first) if first.is_ascii_alphabetic() || first == '_' => {
            chars.all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '$')
        }
        _ => false,
    }
}

fn is_string(text: &str) -> bool {
    text.len() >= 2 && text.starts_with('"') && text.ends_with('"')
}

/// Strips a time of `` `timescale ``: 1, 10 or 100 and a unit
fn strip_time(text: &str) -> Option<&str> {
    let text = ["100", "10", "1"].iter().find_map(|number| text.strip_prefix(number))?;
    ["ms", "us", "ns", "ps", "fs", "s"].iter().find_map(|unit| text.strip_prefix(unit))
}

/// `args` are the texts of the tokens on the rest of the line of the directive. Returns
/// what was expected if they are not the arguments of the directive.
pub(crate) fn expected_arguments(directive: LineDirective, args: &[&str]) -> Option<&'static str> {
    let valid = match directive {
        LineDirective::Timescale => {
            // the tokens of the lexer cut "1ns" in other places than this syntax does
            let text: String = args.concat();
            strip_time(&text)
                .and_then(|rest| rest.strip_prefix('/'))
                .and_then(strip_time)
                .map_or(false, str::is_empty)
        }
        LineDirective::DefaultNettype => matches!(args, [ty] if NET_TYPES.contains(ty)),
        LineDirective::DefaultDiscipline => match args {
            [] => true,
            [discipline] => is_identifier(discipline),
            [discipline, qualifier] => is_identifier(discipline) && QUALIFIERS.contains(qualifier),
            _ => false,
        },
        LineDirective::UnconnectedDrive => matches!(args, ["pull0"] | ["pull1"]),
        LineDirective::Pragma => args.first().map_or(false, |name| is_identifier(name)),
        LineDirective::Line => match args {
            [line, file, level] => {
                !line.is_empty()
                    && line.bytes().all(|c| c.is_ascii_digit())
                    && is_string(file)
                    && matches!(*level, "0" | "1" | "2")
            }
            _ => false,
        },
        LineDirective::BeginKeywords => matches!(args, [version] if is_string(version)),
        LineDirective::DefaultTransition => !args.is_empty(),
    };
    if valid {
        return None;
    }
    Some(match directive {
        LineDirective::Timescale => "a time unit and a time precision, as in `timescale 1ns / 1ps",
        LineDirective::DefaultNettype => "a net type or none",
        LineDirective::DefaultDiscipline => {
            "nothing, a discipline, or a discipline and a qualifier"
        }
        LineDirective::UnconnectedDrive => "pull0 or pull1",
        LineDirective::Pragma => "the name of the pragma",
        LineDirective::Line => {
            "a line number, a file name and a level, as in `line 3 \"file.va\" 1"
        }
        LineDirective::BeginKeywords => "a version specifier, as in `begin_keywords \"VAMS-2023\"",
        LineDirective::DefaultTransition => "a transition time",
    })
}
