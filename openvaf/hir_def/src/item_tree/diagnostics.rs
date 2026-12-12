use basedb::diagnostics::{Diagnostic, Label, LabelStyle, Report};
use basedb::{AstIdMap, BaseDB, FileId};
use syntax::sourcemap::SourceMap;
use syntax::{Parse, SourceFile};

use super::ItemTreeDiagnostic;

pub struct ItemTreeDiagnosticWrapped<'a> {
    pub diag: &'a ItemTreeDiagnostic,
    pub parse: &'a Parse<SourceFile>,
    pub sm: &'a SourceMap,
    pub ast_id_map: &'a AstIdMap,
}

impl Diagnostic for ItemTreeDiagnosticWrapped<'_> {
    fn build_report(&self, _root_file: FileId, _db: &dyn BaseDB) -> Report {
        match self.diag {
            ItemTreeDiagnostic::NonConstantBusWidth { ast_id, bus } => {
                let range = self.ast_id_map.get_syntax(*ast_id).range();
                let span = self.parse.to_file_span(range, self.sm);
                let help = if *bus {
                    "help: the range of a bus is made of integer literals and integer operators \
                     and fits in 32 bits: the nodes of a module are fixed when it is compiled. \
                     A macro can set the range (`define, or -D on the command line), a \
                     parameter cannot; the declaration was treated as a single scalar net/port"
                } else {
                    "help: the range of an array variable is made of integer literals and \
                     integer operators and fits in 32 bits: the variables of a module are fixed \
                     when it is compiled. A macro can set the range (`define, or -D on the \
                     command line), a parameter cannot; the declaration was treated as a single \
                     variable"
                };
                let message = if *bus {
                    "bus width `[msb:lsb]` is not a constant expression"
                } else {
                    "the range of an array variable is not a constant expression"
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
            ItemTreeDiagnostic::BareBusReferenceInBranch { ast_id, bus_name } => {
                let range = self.ast_id_map.get_syntax(*ast_id).range();
                let span = self.parse.to_file_span(range, self.sm);
                Report::error()
                    .with_message(format!("bus '{bus_name}' requires a bit-select [i]"))
                    .with_labels(vec![Label {
                        style: LabelStyle::Primary,
                        file_id: span.file,
                        range: span.range.into(),
                        message: format!(
                            "'{bus_name}' is a vectored net; a single bit must be selected"
                        ),
                    }])
                    .with_notes(vec![format!(
                        "help: use '{bus_name}[i]' to select a single bit of the bus"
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
            ItemTreeDiagnostic::ArrayVarDimensions { ast_id } => {
                let range = self.ast_id_map.get_syntax(*ast_id).range();
                let span = self.parse.to_file_span(range, self.sm);
                Report::error()
                    .with_message("an array variable with more than one range is not supported")
                    .with_labels(vec![Label {
                        style: LabelStyle::Primary,
                        file_id: span.file,
                        range: span.range.into(),
                        message: "this array has more than one dimension".to_owned(),
                    }])
                    .with_notes(vec![
                        "help: declare one array with one range, `real x[0:5];`, and compute \
                         the index; the first range was used"
                            .to_owned(),
                    ])
            }
            ItemTreeDiagnostic::ArrayVarTooLong { ast_id, len } => {
                let range = self.ast_id_map.get_syntax(*ast_id).range();
                let span = self.parse.to_file_span(range, self.sm);
                Report::error()
                    .with_message(format!(
                        "an array variable with {len} elements is not supported: the limit is {}",
                        super::MAX_ARRAY_LEN
                    ))
                    .with_labels(vec![Label {
                        style: LabelStyle::Primary,
                        file_id: span.file,
                        range: span.range.into(),
                        message: "this array is too long".to_owned(),
                    }])
                    .with_notes(vec![
                        "help: every element of an array is a variable of its own in the \
                         compiled module; the declaration was treated as a single variable"
                            .to_owned(),
                    ])
            }
            ItemTreeDiagnostic::ArrayVarInit { ast_id, expected, found } => {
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
                        "the initial value of an array is not an assignment pattern".to_owned(),
                        format!("expected '{{...}} with {expected} values"),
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
                    .with_notes(vec![
                        "help: an array is initialized with one value per element, in the order \
                         of its range from left to right: `real x[0:2] = '{1.0, 2.0, 3.0};`"
                            .to_owned(),
                    ])
            }
        }
    }
}
