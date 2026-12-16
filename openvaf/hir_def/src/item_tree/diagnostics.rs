use basedb::diagnostics::{Diagnostic, Label, LabelStyle, Report};
use basedb::{AstIdMap, BaseDB, FileId};
use syntax::sourcemap::SourceMap;
use syntax::{Parse, SourceFile};

use super::{ItemTreeDiagnostic, RangeOwner};
use crate::pattern::{REPLICATION_COUNT, REPLICATION_COUNT_HELP};

pub struct ItemTreeDiagnosticWrapped<'a> {
    pub diag: &'a ItemTreeDiagnostic,
    pub parse: &'a Parse<SourceFile>,
    pub sm: &'a SourceMap,
    pub ast_id_map: &'a AstIdMap,
}

impl Diagnostic for ItemTreeDiagnosticWrapped<'_> {
    fn build_report(&self, _root_file: FileId, _db: &dyn BaseDB) -> Report {
        match self.diag {
            ItemTreeDiagnostic::NonConstantBusWidth { ast_id, owner } => {
                let range = self.ast_id_map.get_syntax(*ast_id).range();
                let span = self.parse.to_file_span(range, self.sm);
                let help = match owner {
                    RangeOwner::Bus => {
                        "help: the range of a bus is made of integer literals and integer \
                         operators and fits in 32 bits: the nodes of a module are fixed when it \
                         is compiled. A macro can set the range (`define, or -D on the command \
                         line), a parameter cannot; the declaration was treated as a single \
                         scalar net/port"
                    }
                    RangeOwner::ArrayVar => {
                        "help: the range of an array variable is made of integer literals and \
                         integer operators and fits in 32 bits: the variables of a module are \
                         fixed when it is compiled. A macro can set the range (`define, or -D on \
                         the command line), a parameter cannot; the declaration was treated as \
                         a single variable"
                    }
                    RangeOwner::ArrayParam => {
                        "help: the range of an array parameter is made of integer literals and \
                         integer operators and fits in 32 bits: the parameters of a module and \
                         the number of their values are fixed when it is compiled. A macro can \
                         set the range (`define, or -D on the command line), another parameter \
                         cannot"
                    }
                };
                let message = match owner {
                    RangeOwner::Bus => "bus width `[msb:lsb]` is not a constant expression",
                    RangeOwner::ArrayVar => {
                        "the range of an array variable is not a constant expression"
                    }
                    RangeOwner::ArrayParam => {
                        "the range of an array parameter is not a constant expression"
                    }
                };
                Report::error()
                    .with_message(message)
                    .with_labels(vec![Label {
                        style: LabelStyle::Primary,
                        file_id: span.file,
                        range: span.range.into(),
                        message: "expected a constant integer expression on both sides of ':'"
                            .to_owned(),
                    }])
                    .with_notes(vec![help.to_owned()])
            }
            ItemTreeDiagnostic::VectorBranchSizes { ast_id, hi, lo } => {
                let range = self.ast_id_map.get_syntax(*ast_id).range();
                let span = self.parse.to_file_span(range, self.sm);
                let size = |msb: i32, lsb: i32| u64::from(msb.abs_diff(lsb)) + 1;
                let (hi_name, hi_msb, hi_lsb) = hi;
                let (lo_name, lo_msb, lo_lsb) = lo;
                let (hi_size, lo_size) = (size(*hi_msb, *hi_lsb), size(*lo_msb, *lo_lsb));
                let nets = if hi_size == 1 { "net" } else { "nets" };
                Report::error()
                    .with_message(format!(
                        "the terminals '{hi_name}' and '{lo_name}' of a branch are vectors of \
                         different sizes: {hi_size} and {lo_size}"
                    ))
                    .with_labels(vec![Label {
                        style: LabelStyle::Primary,
                        file_id: span.file,
                        range: span.range.into(),
                        message: format!(
                            "'{hi_name}[{hi_msb}:{hi_lsb}]' has {hi_size} {nets} and \
                             '{lo_name}[{lo_msb}:{lo_lsb}]' has {lo_size}"
                        ),
                    }])
                    .with_notes(vec![
                        "help: a vector terminal goes with a scalar net or with a vector net of \
                         the same size (Verilog-AMS 2023, 3.12)"
                            .to_owned(),
                    ])
            }
            ItemTreeDiagnostic::BusRanges { ast_id, name, range, first, first_range } => {
                let span = |ast_id| {
                    let range = self.ast_id_map.get_syntax(ast_id).range();
                    self.parse.to_file_span(range, self.sm)
                };
                let (span, first_span) = (span(*ast_id), span(*first));
                let ((msb, lsb), (first_msb, first_lsb)) = (range, first_range);
                Report::error()
                    .with_message(format!(
                        "the declarations of '{name}' have different ranges: \
                         [{first_msb}:{first_lsb}] and [{msb}:{lsb}]"
                    ))
                    .with_labels(vec![
                        Label {
                            style: LabelStyle::Primary,
                            file_id: span.file,
                            range: span.range.into(),
                            message: format!("'{name}' is declared with the range [{msb}:{lsb}]"),
                        },
                        Label {
                            style: LabelStyle::Secondary,
                            file_id: first_span.file,
                            range: first_span.range.into(),
                            message: format!(
                                "help: '{name}' was first declared with the range \
                                 [{first_msb}:{first_lsb}]"
                            ),
                        },
                    ])
                    .with_notes(vec![
                        "help: a bus has the same range in all of its declarations: a port in \
                         its port direction declaration and in its port type declaration \
                         (Verilog-AMS 2023, 6.5.2)"
                            .to_owned(),
                    ])
            }
            ItemTreeDiagnostic::PortBranchOfBus { ast_id, bus_name } => {
                let range = self.ast_id_map.get_syntax(*ast_id).range();
                let span = self.parse.to_file_span(range, self.sm);
                Report::error()
                    .with_message(format!(
                        "a branch of the bus port '{bus_name}' is a vector branch, which is not \
                         supported"
                    ))
                    .with_labels(vec![Label {
                        style: LabelStyle::Primary,
                        file_id: span.file,
                        range: span.range.into(),
                        message: format!(
                            "'{bus_name}' is a bus: the branch has one flow for each bit"
                        ),
                    }])
                    .with_notes(vec![format!(
                        "help: the flow into a bit of the port is read without a branch: \
                         I(<{bus_name}[i]>), with the access function of the flow of its discipline"
                    )])
            }
            ItemTreeDiagnostic::PortBranchOfBit { ast_id, bit } => {
                let range = self.ast_id_map.get_syntax(*ast_id).range();
                let span = self.parse.to_file_span(range, self.sm);
                Report::error()
                    .with_message(format!(
                        "a port branch is declared for a port, and '{bit}' is a bit of one"
                    ))
                    .with_labels(vec![Label {
                        style: LabelStyle::Primary,
                        file_id: span.file,
                        range: span.range.into(),
                        message: "a branch of a bit of a port".to_owned(),
                    }])
                    .with_notes(vec![format!(
                        "help: the flow into the bit is read without a branch: I(<{bit}>), with \
                         the access function of the flow of its discipline"
                    )])
            }
            ItemTreeDiagnostic::NonConstantBranchBitSelect { ast_id } => {
                let range = self.ast_id_map.get_syntax(*ast_id).range();
                let span = self.parse.to_file_span(range, self.sm);
                Report::error()
                    .with_message("bit-select index is not a constant expression")
                    .with_labels(vec![Label {
                        style: LabelStyle::Primary,
                        file_id: span.file,
                        range: span.range.into(),
                        message: "expected a constant integer literal index".to_owned(),
                    }])
                    .with_notes(vec![
                        "help: only integer literals (optionally unary-negated) are supported \
                         as bit-select indices"
                            .to_owned(),
                    ])
            }
            ItemTreeDiagnostic::BranchBitSelectOutOfRange { ast_id, bus_name, index, msb, lsb } => {
                let range = self.ast_id_map.get_syntax(*ast_id).range();
                let span = self.parse.to_file_span(range, self.sm);
                Report::error()
                    .with_message(format!(
                        "bit-select index {index} is out of range for bus '{bus_name}[{msb}:{lsb}]'"
                    ))
                    .with_labels(vec![Label {
                        style: LabelStyle::Primary,
                        file_id: span.file,
                        range: span.range.into(),
                        message: format!("'{bus_name}' was declared with range [{msb}:{lsb}]"),
                    }])
                    .with_notes(vec![format!(
                        "help: valid bit-select indices for '{bus_name}' are between {} and {}",
                        msb.min(lsb),
                        msb.max(lsb)
                    )])
            }
            ItemTreeDiagnostic::NonConstantInstanceArrayWidth { ast_id } => {
                let range = self.ast_id_map.get_syntax(*ast_id).range();
                let span = self.parse.to_file_span(range, self.sm);
                Report::error()
                    .with_message("instance-array range `[msb:lsb]` is not a constant expression")
                    .with_labels(vec![Label {
                        style: LabelStyle::Primary,
                        file_id: span.file,
                        range: span.range.into(),
                        message: "expected a constant integer expression on both sides of ':'"
                            .to_owned(),
                    }])
                    .with_notes(vec![
                        "help: only integer literals (optionally unary-negated) are supported \
                         here; the instantiation was treated as a single (non-arrayed) instance"
                            .to_owned(),
                    ])
            }
            ItemTreeDiagnostic::ArrayDimensions { ast_id, param } => {
                let range = self.ast_id_map.get_syntax(*ast_id).range();
                let span = self.parse.to_file_span(range, self.sm);
                let kind = if *param { "parameter" } else { "variable" };
                Report::error()
                    .with_message(format!(
                        "an array {kind} with a range in front of the names and a range \
                         behind a name is not supported"
                    ))
                    .with_labels(vec![Label {
                        style: LabelStyle::Primary,
                        file_id: span.file,
                        range: span.range.into(),
                        message: "this array has a range behind its name as well".to_owned(),
                    }])
                    .with_notes(vec![
                        "help: the ranges of an array stand behind its name: `real x[0:1][0:2];`; \
                         the range in front of the names was used"
                            .to_owned(),
                    ])
            }
            ItemTreeDiagnostic::ArrayTooLong { ast_id, len, param } => {
                let range = self.ast_id_map.get_syntax(*ast_id).range();
                let span = self.parse.to_file_span(range, self.sm);
                let (kind, limit, help) = if *param {
                    (
                        "parameter",
                        super::MAX_ARRAY_PARAM_LEN,
                        "help: every element of an array is a parameter of its own in the \
                         compiled module, and the time to compile a module grows with the \
                         square of the number of its parameters",
                    )
                } else {
                    (
                        "variable",
                        super::MAX_ARRAY_LEN,
                        "help: every element of an array is a variable of its own in the \
                         compiled module; the declaration was treated as a single variable",
                    )
                };
                Report::error()
                    .with_message(format!(
                        "an array {kind} with {len} elements is not supported: the limit is \
                         {limit}"
                    ))
                    .with_labels(vec![Label {
                        style: LabelStyle::Primary,
                        file_id: span.file,
                        range: span.range.into(),
                        message: "this array is too long".to_owned(),
                    }])
                    .with_notes(vec![help.to_owned()])
            }
            ItemTreeDiagnostic::ReplicationCount { ast_id } => {
                let range = self.ast_id_map.get_syntax(*ast_id).range();
                let span = self.parse.to_file_span(range, self.sm);
                Report::error()
                    .with_message(REPLICATION_COUNT.to_owned())
                    .with_labels(vec![Label {
                        style: LabelStyle::Primary,
                        file_id: span.file,
                        range: span.range.into(),
                        message: "'{count{...}} with such a count".to_owned(),
                    }])
                    .with_notes(vec![REPLICATION_COUNT_HELP.to_owned()])
            }
            ItemTreeDiagnostic::ArrayInit { ast_id, expected, found, param, range, rank }
                if *rank > 1 =>
            {
                let src_range = self.ast_id_map.get_syntax(*ast_id).range();
                let span = self.parse.to_file_span(src_range, self.sm);
                let nth = ordinal(*range);
                let (message, label) = match found {
                    Some(found) => {
                        let values = if *found == 1 { "value" } else { "values" };
                        let elements = if *expected == 1 { "element" } else { "elements" };
                        (
                            format!(
                                "a pattern for the {nth} range of an array with {rank} ranges \
                                 has {found} {values} for {expected} {elements}"
                            ),
                            format!(
                                "expected {expected} {values_expected} for the {nth} range",
                                values_expected = if *expected == 1 { "value" } else { "values" }
                            ),
                        )
                    }
                    None if *range == 0 => (
                        if *param {
                            "the default of an array parameter is not an assignment pattern"
                                .to_owned()
                        } else {
                            "the initial value of an array is not an assignment pattern".to_owned()
                        },
                        format!("expected '{{...}} with {expected} patterns"),
                    ),
                    None => (
                        format!(
                            "a value for an element of the {} range of an array with {rank} \
                             ranges is not an assignment pattern",
                            ordinal(*range - 1)
                        ),
                        format!("expected '{{...}} with {expected} values for the {nth} range"),
                    ),
                };
                let help = if *param {
                    "help: an array parameter with more than one range has a pattern of \
                     patterns, one for each element of its first range: `parameter real \
                     c[0:1][0:2] = '{'{1.0, 2.0, 3.0}, '{4.0, 5.0, 6.0}};`"
                } else {
                    "help: an array with more than one range is initialized with a pattern of \
                     patterns, one for each element of its first range: `real x[0:1][0:2] = \
                     '{'{1.0, 2.0, 3.0}, '{4.0, 5.0, 6.0}};`"
                };
                Report::error()
                    .with_message(message)
                    .with_labels(vec![Label {
                        style: LabelStyle::Primary,
                        file_id: span.file,
                        range: span.range.into(),
                        message: label,
                    }])
                    .with_notes(vec![help.to_owned()])
            }
            ItemTreeDiagnostic::ArrayInit { ast_id, expected, found, param, .. } => {
                let range = self.ast_id_map.get_syntax(*ast_id).range();
                let span = self.parse.to_file_span(range, self.sm);
                let (message, label) = match found {
                    Some(found) => (
                        format!(
                            "an array of {expected} elements is initialized with {found} values"
                        ),
                        format!("expected {expected} values"),
                    ),
                    None => (
                        if *param {
                            "the default of an array parameter is not an assignment pattern"
                                .to_owned()
                        } else {
                            "the initial value of an array is not an assignment pattern".to_owned()
                        },
                        format!("expected '{{...}} with {expected} values"),
                    ),
                };
                let help = if *param {
                    "help: an array parameter has one value per element, in the order of its \
                     range from left to right: `parameter real c[0:2] = '{1.0, 2.0, 3.0};`"
                } else {
                    "help: an array is initialized with one value per element, in the order \
                     of its range from left to right: `real x[0:2] = '{1.0, 2.0, 3.0};`"
                };
                Report::error()
                    .with_message(message)
                    .with_labels(vec![Label {
                        style: LabelStyle::Primary,
                        file_id: span.file,
                        range: span.range.into(),
                        message: label,
                    }])
                    .with_notes(vec![help.to_owned()])
            }
            ItemTreeDiagnostic::ArrayParamNoType { ast_id } => {
                let range = self.ast_id_map.get_syntax(*ast_id).range();
                let span = self.parse.to_file_span(range, self.sm);
                Report::error()
                    .with_message("an array parameter is declared without a type")
                    .with_labels(vec![Label {
                        style: LabelStyle::Primary,
                        file_id: span.file,
                        range: span.range.into(),
                        message: "expected `real`, `integer` or `string` in front of the name"
                            .to_owned(),
                    }])
                    .with_notes(vec![
                        "help: \"A type of a parameter array shall be given in the declaration.\" \
                         (Verilog-AMS 2023, 3.4.4): `parameter real c[0:1] = '{1.0, 2.0};`"
                            .to_owned(),
                    ])
            }
            ItemTreeDiagnostic::FunctionArgRange { ast_id, name, range, declared } => {
                let src_range = self.ast_id_map.get_syntax(*ast_id).range();
                let span = self.parse.to_file_span(src_range, self.sm);
                let (left, right) = *range;
                let (message, label) = match declared {
                    Some(declared) => (
                        format!(
                            "the argument '{name}' has the range [{left}:{right}] and is declared as an array with the range{} {}",
                            if declared.rank() > 1 { "s" } else { "" },
                            declared.display()
                        ),
                        format!("'{name}' is declared with {}", declared.display()),
                    ),
                    None => (
                        format!(
                            "the argument '{name}' has the range [{left}:{right}] and is not declared as an array"
                        ),
                        format!("no array '{name}[{left}:{right}]' is declared in the function"),
                    ),
                };
                Report::error()
                    .with_message(message)
                    .with_labels(vec![Label {
                        style: LabelStyle::Primary,
                        file_id: span.file,
                        range: span.range.into(),
                        message: label,
                    }])
                    .with_notes(vec![match declared {
                        Some(declared) if declared.rank() > 1 => format!(
                            "help: an argument that is an array with more than one range has no \
                             range behind its direction: `input {name}; real {name}{};`",
                            declared.display()
                        ),
                        _ => format!(
                            "help: an argument that is an array is declared as one with its \
                             type: `input [{left}:{right}] {name}; real \
                             {name}[{left}:{right}];` (Verilog-AMS 2023, 4.7.1). The range \
                             behind the direction can be left out: `input {name}; real \
                             {name}[{left}:{right}];`"
                        ),
                    }])
            }
            ItemTreeDiagnostic::ParamPatternNoRange { ast_id } => {
                let range = self.ast_id_map.get_syntax(*ast_id).range();
                let span = self.parse.to_file_span(range, self.sm);
                Report::error()
                    .with_message(
                        "an assignment pattern is the default of a parameter that is no array",
                    )
                    .with_labels(vec![Label {
                        style: LabelStyle::Primary,
                        file_id: span.file,
                        range: span.range.into(),
                        message: "this parameter has no range".to_owned(),
                    }])
                    .with_notes(vec![
                        "help: an array parameter is declared with its type and its range: \
                         `parameter real c[0:1] = '{1.0, 2.0};`"
                            .to_owned(),
                    ])
            }
        }
    }
}

/// "first", "second", ... for the range `range` of an array (0 is the first).
fn ordinal(range: usize) -> String {
    match range {
        0 => "first".to_owned(),
        1 => "second".to_owned(),
        2 => "third".to_owned(),
        3 => "fourth".to_owned(),
        n => format!("{}th", n + 1),
    }
}
