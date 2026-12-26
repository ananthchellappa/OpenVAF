use std::borrow::Cow;
use std::ops::Deref;

use basedb::diagnostics::{
    to_unified_span_list, to_unified_spans, Diagnostic, Label, LabelStyle, Report,
};
use basedb::lints::builtin::non_standard_code;
use basedb::lints::{Lint, LintSrc};
use basedb::{BaseDB, FileId};
use hir_def::body::BodySourceMap;
use hir_def::item_tree::MAX_ARRAY_INDEX_LEN;
use hir_def::{ExprId, FunctionId, Lookup, Type};
use stdx::iter::zip;
use stdx::pretty::List;
use stdx::{impl_display, pretty};
use syntax::ast::{self, AssignOp};
use syntax::sourcemap::{FileSpan, SourceMap};
use syntax::{Parse, SourceFile, TextSize};
use typed_index_collections::TiSlice;

use crate::db::HirTyDB;
use crate::inference::{
    ArrayArgError, ArrayAssignError, InferenceDiagnostic, PatternShapeError, ScanFormatError,
    MAX_FMT_FIELD, MAX_SCAN_WIDTH,
};
use crate::table_model::{NoiseTableError, TableControlError, TableModelError};
use crate::types::{Signature, SignatureData, Ty, TyRequirement};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TypeMismatch {
    pub expected: Cow<'static, [TyRequirement]>,
    pub found_ty: Ty,
    pub expr: ExprId,
}

impl_display! {
    match TypeMismatch{
        TypeMismatch{expected, ..} => "expected {}" , pretty::List::new(expected.deref());
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArrayTypeMismatch {
    pub expected: Type,
    pub found_ty: Type,
    pub found_expr: ExprId,
    pub expected_expr: ExprId,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SignatureMismatch {
    pub type_mismatches: Box<[TypeMismatch]>,
    pub signatures: Cow<'static, TiSlice<Signature, SignatureData>>,
    pub src: Option<FunctionId>,
    pub found: Box<[Ty]>,
}

pub struct InferenceDiagnosticWrapped<'a> {
    pub body_sm: &'a BodySourceMap,
    pub diag: &'a InferenceDiagnostic,
    pub parse: &'a Parse<SourceFile>,
    pub db: &'a dyn HirTyDB,
    pub sm: &'a SourceMap,
}

impl Diagnostic for InferenceDiagnosticWrapped<'_> {
    fn build_report(&self, _root_file: FileId, _db: &dyn BaseDB) -> Report {
        match *self.diag {
            InferenceDiagnostic::InvalidAssignDst {
                e,
                maybe_different_operand,
                assignment_kind,
            } => {
                let src = self
                    .parse
                    .to_file_span(self.body_sm.expr_map_back[e].as_ref().unwrap().range(), self.sm);

                let res = Report::error().with_labels(vec![Label {
                    style: LabelStyle::Primary,
                    file_id: src.file,
                    range: src.range.into(),
                    message: "invalid destination".to_owned(),
                }]);

                let res = match assignment_kind {
                    AssignOp::Contribute => res
                        .with_message("invalid destination for branch contribution")
                        .with_notes(vec![
                            "help: expected nature access such as V(foo) or I(foo)".to_owned()
                        ]),
                    AssignOp::Assign => res
                        .with_message("invalid destination for assignment")
                        .with_notes(vec!["help: expected a variable".to_owned()]),
                    AssignOp::IndirectBranch => res
                        .with_message("invalid destination for indirect branch assignment")
                        .with_notes(vec![
                            "help: expected nature access such as V(foo) or I(foo)".to_owned()
                        ]),
                };

                match maybe_different_operand {
                    Some(ast::AssignOp::Contribute) => res.with_notes(vec![
                        "help: found a branch access\nperhaps you mean to contribute (<+)"
                            .to_owned(),
                    ]),
                    Some(ast::AssignOp::Assign) => res.with_notes(vec![
                        "help: found a variable\nperhaps you meant to assign (=) a value"
                            .to_owned(),
                    ]),
                    Some(ast::AssignOp::IndirectBranch) => res.with_notes(vec![
                        "help: found a branch access\nperhaps you meant an indirect branch assignment (:)"
                            .to_owned(),
                    ]),
                    None => res,
                }
            }
            InferenceDiagnostic::PortFlowDst { e, assignment_kind } => {
                let src = self
                    .parse
                    .to_file_span(self.body_sm.expr_map_back[e].as_ref().unwrap().range(), self.sm);
                let statement = match assignment_kind {
                    AssignOp::IndirectBranch => "an indirect branch assignment",
                    _ => "a contribution",
                };

                Report::error()
                    .with_message(format!("the flow into a port is the destination of {statement}"))
                    .with_labels(vec![Label {
                        style: LabelStyle::Primary,
                        file_id: src.file,
                        range: src.range.into(),
                        message: "the flow into a port".to_owned(),
                    }])
                    .with_notes(vec![
                        "help: the flow into a port is read (I(<a>)); contribute to a branch \
                         of the port: I(a, b) or I(a)"
                            .to_owned(),
                    ])
            }
            InferenceDiagnostic::PathResolveError { ref err, expr } => {
                let src = self.parse.to_file_span(
                    self.body_sm.expr_map_back[expr].as_ref().unwrap().range(),
                    self.sm,
                );

                Report::error()
                    .with_labels(vec![Label {
                        style: LabelStyle::Primary,
                        file_id: src.file,
                        range: src.range.into(),
                        message: err.message(),
                    }])
                    .with_message(err.to_string())
            }
            InferenceDiagnostic::ArgCntMismatch { expected, found, expr, exact } => {
                let src = self.parse.to_file_span(
                    self.body_sm.expr_map_back[expr].as_ref().unwrap().range(),
                    self.sm,
                );

                let message = match (expected < found, exact) {
                    (_, true) => format!("expected {} arguments", expected),
                    (true, false) => format!("expected at most {} arguments", expected),
                    (false, false) => format!("expected at least {} arguments", expected),
                };

                Report::error()
                    .with_message(format!(
                        "invalid argument count: {} but found {}",
                        &message, found
                    ))
                    .with_labels(vec![Label {
                        style: LabelStyle::Primary,
                        file_id: src.file,
                        range: src.range.into(),
                        message,
                    }])
            }
            InferenceDiagnostic::TypeMismatch(ref err) => {
                let src = self.parse.to_file_span(
                    self.body_sm.expr_map_back[err.expr].as_ref().unwrap().range(),
                    self.sm,
                );

                Report::error()
                    .with_labels(vec![Label {
                        style: LabelStyle::Primary,
                        file_id: src.file,
                        range: src.range.into(),
                        message: err.to_string(),
                    }])
                    .with_message(format!("type mismatch: {} but found {}", &err, err.found_ty))
            }
            InferenceDiagnostic::SignatureMismatch(ref err) => {
                let mut res = if let [ref ty_err] = *err.type_mismatches {
                    let FileSpan { file, range } = self.parse.to_file_span(
                        self.body_sm.expr_map_back[ty_err.expr].as_ref().unwrap().range(),
                        self.sm,
                    );

                    Report::error()
                        .with_labels(vec![])
                        .with_message(format!(
                            "type mismatch: {} but found {}",
                            &ty_err, ty_err.found_ty
                        ))
                        .with_labels(vec![Label {
                            style: LabelStyle::Primary,
                            file_id: file,
                            range: range.into(),
                            message: ty_err.to_string(),
                        }])
                } else {
                    let mut spans: Vec<_> = err
                        .type_mismatches
                        .iter()
                        .map(|it| {
                            self.parse.to_ctx_span(
                                self.body_sm.expr_map_back[it.expr].as_ref().unwrap().range(),
                                self.sm,
                            )
                        })
                        .collect();

                    // No argument has a type that is wrong where the arguments fit only
                    // signatures of another length: there is none to mark
                    let labels = if spans.is_empty() {
                        Vec::new()
                    } else {
                        let (file, ranges) = to_unified_span_list(self.sm, &mut spans);
                        zip(ranges, &*err.type_mismatches)
                            .map(|(range, ty_err)| Label {
                                style: LabelStyle::Primary,
                                file_id: file,
                                range: range.into(),
                                message: ty_err.to_string(),
                            })
                            .collect()
                    };

                    let mut notes = vec![format!(
                        "help: found ({})",
                        pretty::List::new(&*err.found).with_final_separator(", ")
                    )];

                    notes.extend(err.signatures.iter().map(|sig| format!("expected {}", sig)));

                    Report::error()
                        .with_message("typed mismatch invalid function arguments".to_owned())
                        .with_labels(labels)
                        .with_notes(notes)
                };

                if let Some(src) = err.src {
                    let fun = src.lookup(self.db.upcast());
                    let name = fun.item_tree(self.db.upcast())[fun.id].name.clone();
                    let range = fun.ast_ptr(self.db.upcast()).range();
                    let span = self.parse.to_file_span(range, self.sm);
                    res.labels.push(Label {
                        style: LabelStyle::Secondary,
                        file_id: span.file,
                        range: span.range.into(),
                        message: format!("info: '{}' was declared here", name),
                    })
                }

                res
            }
            InferenceDiagnostic::ArrayTypeMismatch(ArrayTypeMismatch {
                ref expected,
                ref found_ty,
                found_expr,
                expected_expr,
            }) => {
                let found_range = self.body_sm.expr_map_back[found_expr].as_ref().unwrap().range();
                let expected_range =
                    self.body_sm.expr_map_back[expected_expr].as_ref().unwrap().range();

                let expected_span = self.parse.to_ctx_span(expected_range, self.sm);
                let found_span = self.parse.to_ctx_span(found_range, self.sm);

                let (file, [found_range, expected_range]) =
                    to_unified_spans(self.sm, [found_span, expected_span]);

                Report::error()
                    .with_labels(vec![
                        Label {
                            style: LabelStyle::Primary,
                            file_id: file,
                            range: found_range.into(),
                            message: format!("expected {}", expected),
                        },
                        Label {
                            style: LabelStyle::Secondary,
                            file_id: file,
                            range: expected_range.into(),
                            message: format!("expected because this is {}", expected),
                        },
                    ])
                    .with_message(format!(
                        "type mismatch: expected {} but found {}",
                        expected, found_ty
                    ))
                    .with_notes(vec!["help: all array elements must have the same type".to_owned()])
            }
            InferenceDiagnostic::InvalidUnknown { e } => {
                let src = self
                    .parse
                    .to_file_span(self.body_sm.expr_map_back[e].as_ref().unwrap().range(), self.sm);

                Report::error()
                    .with_labels(vec![Label {
                        style: LabelStyle::Primary,
                        file_id: src.file,
                        range: src.range.into(),
                        message: "invalid ddx unknown".to_owned(),
                    }])
                    .with_message("invalid unknown was supplied to the ddx operator")
                    .with_notes(vec![
                        "help: expected one of the following\nbranch current access: I(branch), I(a,b)\nnode voltage: V(x)\nexplicit voltage: V(x,y)\ntemperature: $temperature".to_owned(),
                    ])
            }
            InferenceDiagnostic::NonStandardUnknown { e, .. } => {
                let src = self
                    .parse
                    .to_file_span(self.body_sm.expr_map_back[e].as_ref().unwrap().range(), self.sm);

                Report::warning()
                    .with_labels(vec![Label {
                        style: LabelStyle::Primary,
                        file_id: src.file,
                        range: src.range.into(),
                        message: "unknown is not standard compliant".to_owned(),
                    }])
                    .with_message("unknown supplied to the ddx operator is not standard compliant")
                    .with_notes(vec![
                        "note: this functionality is fully supported by openvaf\nbut other Verilog-A compilers might not support it".to_owned(),
                        "help: expected one of the following\nbranch current access: I(branch), I(a,b)\nnode voltage: V(x)".to_owned(),
                    ])
            }
            InferenceDiagnostic::ExpectedProbe { e } => {
                let src = self
                    .parse
                    .to_file_span(self.body_sm.expr_map_back[e].as_ref().unwrap().range(), self.sm);

                Report::error()
                    .with_labels(vec![Label {
                        style: LabelStyle::Primary,
                        file_id: src.file,
                        range: src.range.into(),
                        message: "expected a branch probe".to_owned(),
                    }])
                    .with_message("'$limit' expected a branch probe as the first argument")
                    .with_notes(vec![
                        "help: expected nature access such as V(foo) or I(foo)".to_owned()
                    ])
            }
            InferenceDiagnostic::UnsupportedEvent { expr } => {
                let src = self.parse.to_file_span(
                    self.body_sm.expr_map_back[expr].as_ref().unwrap().range(),
                    self.sm,
                );

                Report::error()
                    .with_labels(vec![Label {
                        style: LabelStyle::Primary,
                        file_id: src.file,
                        range: src.range.into(),
                        message: "not an event".to_owned(),
                    }])
                    .with_message("unsupported event expression")
                    .with_notes(vec![
                        "help: supported events are initial_step, final_step, cross(), above(), timer(), absdelta() and named events".to_owned()
                    ])
            }
            InferenceDiagnostic::IndirectAssignRequiresEquality { e } => {
                let src = self
                    .parse
                    .to_file_span(self.body_sm.expr_map_back[e].as_ref().unwrap().range(), self.sm);

                Report::error()
                    .with_labels(vec![Label {
                        style: LabelStyle::Primary,
                        file_id: src.file,
                        range: src.range.into(),
                        message: "expected an equality constraint".to_owned(),
                    }])
                    .with_message("invalid indirect branch assignment")
                    .with_notes(vec![
                        "help: indirect branch assignment requires a constraint of the form `<access> == <expr>`".to_owned()
                    ])
            }
            InferenceDiagnostic::InvalidBusReference { expr } => {
                let src = self.parse.to_file_span(
                    self.body_sm.expr_map_back[expr].as_ref().unwrap().range(),
                    self.sm,
                );

                Report::error()
                    .with_labels(vec![Label {
                        style: LabelStyle::Primary,
                        file_id: src.file,
                        range: src.range.into(),
                        message: "invalid bus reference".to_owned(),
                    }])
                    .with_message("invalid bus bit-select")
                    .with_notes(vec![
                        "help: a bit-select base must be a simple bus name, e.g. `bus[2]`"
                            .to_owned(),
                    ])
            }
            InferenceDiagnostic::NonConstantBitSelectIndex { expr } => {
                let src = self.parse.to_file_span(
                    self.body_sm.expr_map_back[expr].as_ref().unwrap().range(),
                    self.sm,
                );

                Report::error()
                    .with_labels(vec![Label {
                        style: LabelStyle::Primary,
                        file_id: src.file,
                        range: src.range.into(),
                        message: "non-constant bit-select index".to_owned(),
                    }])
                    .with_message("bus bit-select index must be a constant")
                    .with_notes(vec![
                        "help: the index is made of integer literals, integer operators and genvars: it is known when the module is compiled"
                            .to_owned(),
                    ])
            }
            InferenceDiagnostic::BitSelectOutOfRange { expr, index, msb, lsb, array } => {
                let src = self.parse.to_file_span(
                    self.body_sm.expr_map_back[expr].as_ref().unwrap().range(),
                    self.sm,
                );

                let (message, help) = if array {
                    (
                        "array index out of range",
                        format!("help: this array was declared with the range [{msb}:{lsb}]"),
                    )
                } else {
                    (
                        "bus bit-select index out of range",
                        format!("help: this bus was declared with width [{msb}:{lsb}]"),
                    )
                };
                Report::error()
                    .with_labels(vec![Label {
                        style: LabelStyle::Primary,
                        file_id: src.file,
                        range: src.range.into(),
                        message: format!("index {index} out of range"),
                    }])
                    .with_message(message)
                    .with_notes(vec![help])
            }
            InferenceDiagnostic::BareBusReference { expr, ref name, ranges } => {
                let src = self.parse.to_file_span(
                    self.body_sm.expr_map_back[expr].as_ref().unwrap().range(),
                    self.sm,
                );
                let (message, label, help) = if ranges > 1 {
                    let indices = index_names(ranges);
                    (
                        format!("'{name}' requires an index for each of its {ranges} ranges"),
                        "array referenced without an index".to_owned(),
                        format!("help: use `{name}{indices}` to select a single element"),
                    )
                } else {
                    (
                        format!("'{name}' requires a bit-select [i]"),
                        "bus/array referenced without a bit-select".to_owned(),
                        format!("help: use `{name}[i]` to select a single element"),
                    )
                };

                Report::error()
                    .with_labels(vec![Label {
                        style: LabelStyle::Primary,
                        file_id: src.file,
                        range: src.range.into(),
                        message: label,
                    }])
                    .with_message(message)
                    .with_notes(vec![help])
            }
            InferenceDiagnostic::BareVectorBranchReference { expr, ref name } => {
                let src = self.parse.to_file_span(
                    self.body_sm.expr_map_back[expr].as_ref().unwrap().range(),
                    self.sm,
                );

                Report::error()
                    .with_labels(vec![Label {
                        style: LabelStyle::Primary,
                        file_id: src.file,
                        range: src.range.into(),
                        message: "vector branch referenced without a bit-select".to_owned(),
                    }])
                    .with_message(format!("'{name}' requires a bit-select [i]"))
                    .with_notes(vec![format!("help: use `{name}[i]` to select a single element")])
            }
            InferenceDiagnostic::NonConstantVectorBranchIndex { expr } => {
                let src = self.parse.to_file_span(
                    self.body_sm.expr_map_back[expr].as_ref().unwrap().range(),
                    self.sm,
                );

                Report::error()
                    .with_labels(vec![Label {
                        style: LabelStyle::Primary,
                        file_id: src.file,
                        range: src.range.into(),
                        message: "non-constant index".to_owned(),
                    }])
                    .with_message("vector branch index must be a constant")
                    .with_notes(vec![
                        "help: the index is made of integer literals, integer operators and genvars: it is known when the module is compiled"
                            .to_owned(),
                    ])
            }
            InferenceDiagnostic::VectorBranchIndexOutOfRange { expr, index, msb, lsb, ranged } => {
                let src = self.parse.to_file_span(
                    self.body_sm.expr_map_back[expr].as_ref().unwrap().range(),
                    self.sm,
                );

                Report::error()
                    .with_labels(vec![Label {
                        style: LabelStyle::Primary,
                        file_id: src.file,
                        range: src.range.into(),
                        message: format!("index {index} out of range"),
                    }])
                    .with_message("vector branch index out of range")
                    .with_notes(vec![if ranged {
                        format!("help: this vector branch has the range [{msb}:{lsb}]")
                    } else {
                        format!(
                            "help: this vector branch has the range [{msb}:{lsb}]: a branch \
                             that is declared without a range is indexed from 0"
                        )
                    }])
            }
            InferenceDiagnostic::ArrayIndexCount { expr, ref name, ranges, indices, whole } => {
                let expr = self.parse.to_file_span(
                    self.body_sm.expr_map_back[expr].as_ref().unwrap().range(),
                    self.sm,
                );
                let plural = |n: usize, what: &str| {
                    if n == 1 {
                        format!("{n} {what}")
                    } else if what == "index" {
                        format!("{n} indices")
                    } else {
                        format!("{n} {what}s")
                    }
                };
                let (message, label, help) = match whole {
                    Some(expected) => (
                        format!(
                            "the array '{name}' has {} where an array with {} is expected",
                            plural(ranges, "range"),
                            plural(expected, "range")
                        ),
                        format!("an array with {}", plural(ranges, "range")),
                        "help: the coefficients of a filter are a list of values: an array with \
                         one range or an assignment pattern '{...}"
                            .to_owned(),
                    ),
                    None => (
                        format!(
                            "'{name}' has {} and is used with {}",
                            plural(ranges, "range"),
                            plural(indices, "index")
                        ),
                        format!("expected {}", plural(ranges, "index")),
                        if ranges > 1 {
                            format!(
                                "help: an element of an array has one index for each of its \
                                 ranges: `{name}{}`; a part of an array with more than one \
                                 range (a row) is not supported",
                                index_names(ranges)
                            )
                        } else {
                            format!("help: use `{name}[i]` to select a single element")
                        },
                    ),
                };
                Report::error()
                    .with_labels(vec![Label {
                        style: LabelStyle::Primary,
                        file_id: expr.file,
                        range: expr.range.into(),
                        message: label,
                    }])
                    .with_message(message)
                    .with_notes(vec![help])
            }
            InferenceDiagnostic::ArrayIndexTooLong { expr, len, of } => {
                let expr = self.parse.to_file_span(
                    self.body_sm.expr_map_back[expr].as_ref().unwrap().range(),
                    self.sm,
                );
                let (message, label) = if len == of {
                    (
                        format!(
                            "an array with {len} elements is used with an index that is not a \
                             constant: the limit is {MAX_ARRAY_INDEX_LEN}"
                        ),
                        format!("an element of an array of {len} elements"),
                    )
                } else {
                    (
                        format!(
                            "indices that are not constants select among {len} elements of \
                             an array: the limit is {MAX_ARRAY_INDEX_LEN}"
                        ),
                        format!("one of {len} of the {of} elements of the array"),
                    )
                };
                Report::error()
                    .with_labels(vec![Label {
                        style: LabelStyle::Primary,
                        file_id: expr.file,
                        range: expr.range.into(),
                        message: label,
                    }])
                    .with_message(message)
                    .with_notes(vec![
                        "help: every element of an array is a variable of its own in the \
                         compiled module and an index that is not a constant selects among \
                         all of them: the time and the memory to compile that grow with the \
                         square of the number of elements"
                            .to_owned(),
                        "help: a constant index, a genvar as the index and the array as a \
                         whole have no such limit"
                            .to_owned(),
                    ])
            }
            InferenceDiagnostic::ArrayAssignMismatch { dst, val, ref err } => {
                let dst = self.parse.to_file_span(
                    self.body_sm.expr_map_back[dst].as_ref().unwrap().range(),
                    self.sm,
                );
                let src = self.parse.to_file_span(
                    self.body_sm.expr_map_back[val].as_ref().unwrap().range(),
                    self.sm,
                );
                let (message, found, expected, note) = match err {
                    ArrayAssignError::Values { expected, found } => (
                        format!("an array of {expected} elements is assigned {found} values"),
                        format!("{found} values"),
                        format!("an array of {expected} elements"),
                        "help: an assignment pattern has one value for each element of the array, \
                         from its left bound to its right one"
                            .to_owned(),
                    ),
                    ArrayAssignError::Pattern { err, rank } => {
                        let (message, found, expected) = pattern_shape_error(*err, *rank);
                        (
                            message,
                            found,
                            expected,
                            "help: an array with more than one range is assigned a pattern of \
                             patterns, one for each element of its first range: `x = '{'{1.0, \
                             2.0, 3.0}, '{4.0, 5.0, 6.0}};` for `real x[0:1][0:2];`"
                                .to_owned(),
                        )
                    }
                    ArrayAssignError::Shape { expected, found } => (
                        format!(
                            "an array with the range{} {expected} is assigned an array with \
                             the range{} {found}",
                            if expected.matches('[').count() > 1 { "s" } else { "" },
                            if found.matches('[').count() > 1 { "s" } else { "" },
                        ),
                        format!("an array {found}"),
                        format!("an array {expected}"),
                        "\"Every dimension of the source array shall have the same number of \
                         elements as the target array.\" (Verilog-AMS 2023, 5.7)"
                            .to_owned(),
                    ),
                    ArrayAssignError::Len { expected, found } => (
                        format!(
                            "an array of {expected} elements is assigned an array of {found} elements"
                        ),
                        format!("an array of {found} elements"),
                        format!("an array of {expected} elements"),
                        "\"Every dimension of the source array shall have the same number of \
                         elements as the target array.\" (Verilog-AMS 2023, 5.7)"
                            .to_owned(),
                    ),
                    ArrayAssignError::ElemTy { expected, found } => (
                        format!(
                            "an array of {expected} elements is assigned an array of {found} elements"
                        ),
                        format!("an array of {found} elements"),
                        format!("an array of {expected} elements"),
                        "\"The element types of source and target shall be equivalent.\" \
                         (Verilog-AMS 2023, 5.7); a value of an assignment pattern '{...} is \
                         converted"
                            .to_owned(),
                    ),
                    ArrayAssignError::NoArray { name } => (
                        format!("the array '{name}' is assigned a value that is no array"),
                        "no array".to_owned(),
                        "an array".to_owned(),
                        format!(
                            "help: assign an assignment pattern '{{...}} or an array of the same \
                             size, or an element: {name}[i] = ..."
                        ),
                    ),
                };

                Report::error()
                    .with_labels(vec![
                        Label {
                            style: LabelStyle::Primary,
                            file_id: src.file,
                            range: src.range.into(),
                            message: found,
                        },
                        Label {
                            style: LabelStyle::Secondary,
                            file_id: dst.file,
                            range: dst.range.into(),
                            message: expected,
                        },
                    ])
                    .with_message(message)
                    .with_notes(vec![note])
            }
            InferenceDiagnostic::ArrayArgMismatch { val, func, arg, ref err } => {
                let src = self.parse.to_file_span(
                    self.body_sm.expr_map_back[val].as_ref().unwrap().range(),
                    self.sm,
                );
                let fun_info = self.db.function_data(func);
                let (fun, name) = (&fun_info.name, &fun_info.args[arg].name);
                let direction = match (fun_info.args[arg].is_input, fun_info.args[arg].is_output) {
                    (true, true) => "inout",
                    (false, true) => "output",
                    _ => "input",
                };
                let (message, found, note) = match err {
                    ArrayArgError::Values { expected, found } => (
                        format!(
                            "the argument '{name}' of '{fun}' is an array of {expected} elements and is given {found} values"
                        ),
                        format!("{found} values"),
                        "help: an assignment pattern has one value for each element of the array, \
                         from its left bound to its right one"
                            .to_owned(),
                    ),
                    ArrayArgError::Pattern { err, rank } => {
                        let (message, found, _) = pattern_shape_error(*err, *rank);
                        (
                            format!("the argument '{name}' of '{fun}': {message}"),
                            found,
                            "help: an argument that is an array with more than one range is \
                             given a pattern of patterns, one for each element of its first \
                             range: '{'{a, b, c}, '{d, e, f}} for `real x[0:1][0:2];`"
                                .to_owned(),
                        )
                    }
                    ArrayArgError::Shape { expected, found } => (
                        format!(
                            "the argument '{name}' of '{fun}' is an array with the range{} {expected} and is given an array with the range{} {found}",
                            if expected.matches('[').count() > 1 { "s" } else { "" },
                            if found.matches('[').count() > 1 { "s" } else { "" },
                        ),
                        format!("an array {found}"),
                        "help: an argument that is an array takes an array with as many \
                         elements in each of its ranges: \"an analog variable or an array \
                         assignment pattern of analog variables of equivalent size\" \
                         (Verilog-AMS 2023, 4.7.2.3)"
                            .to_owned(),
                    ),
                    ArrayArgError::Len { expected, found } => (
                        format!(
                            "the argument '{name}' of '{fun}' is an array of {expected} elements and is given an array of {found} elements"
                        ),
                        format!("an array of {found} elements"),
                        "help: an argument that is an array takes an array of its size: \"an \
                         analog variable or an array assignment pattern of analog variables of \
                         equivalent size\" (Verilog-AMS 2023, 4.7.2.3)"
                            .to_owned(),
                    ),
                    ArrayArgError::ElemTy { expected, found } => (
                        format!(
                            "the argument '{name}' of '{fun}' is an array of {expected} elements and is given an array of {found} elements"
                        ),
                        format!("an array of {found} elements"),
                        "help: an array is given to an argument with elements of its type; a \
                         value of an assignment pattern '{...} is converted"
                            .to_owned(),
                    ),
                    ArrayArgError::NoArray => (
                        format!(
                            "the argument '{name}' of '{fun}' is an array and is given a value that is no array"
                        ),
                        "no array".to_owned(),
                        "help: give it the name of an array of the same size or an assignment \
                         pattern '{...} with one value for each element"
                            .to_owned(),
                    ),
                    ArrayArgError::RepeatedOutput => (
                        format!(
                            "the {direction} argument '{name}' of '{fun}' is given an assignment pattern with a replication"
                        ),
                        "the same variables several times".to_owned(),
                        "help: the function writes every element of the argument to the \
                         variable at its place in the pattern: name each variable once"
                            .to_owned(),
                    ),
                    ArrayArgError::ParamOutput => (
                        format!(
                            "the {direction} argument '{name}' of '{fun}' is given an array of parameters"
                        ),
                        "an array of parameters".to_owned(),
                        "help: the function writes the elements of the argument back: give it \
                         an array of variables or an assignment pattern of variables"
                            .to_owned(),
                    ),
                };

                Report::error()
                    .with_labels(vec![Label {
                        style: LabelStyle::Primary,
                        file_id: src.file,
                        range: src.range.into(),
                        message: found,
                    }])
                    .with_message(message)
                    .with_notes(vec![note])
            }
            InferenceDiagnostic::TableModel { expr, arg, ref err } => {
                let src = self.parse.to_file_span(
                    self.body_sm.expr_map_back[arg.unwrap_or(expr)].as_ref().unwrap().range(),
                    self.sm,
                );
                let call = "help: the call is $table_model(inputs, arrays, control string): an \
                            array for each input, from the outermost one, and one for the values";
                let of_file = "help: the call is $table_model(inputs, name of the file, control \
                               string)";
                let subs = "help: a sub-string is one of I, D, 1, 2 and 3 or none of them, and \
                            then up to two of C, L and E";
                let s = |n: usize| if n == 1 { "" } else { "s" };
                let (message, label, note) = match *err {
                    TableModelError::NoInput => (
                        "$table_model has no input".to_owned(),
                        "this is the data source".to_owned(),
                        call.to_owned(),
                    ),
                    TableModelError::NoSource => (
                        "$table_model has no data source".to_owned(),
                        "the arrays of the samples are missing".to_owned(),
                        call.to_owned(),
                    ),
                    TableModelError::FileName => (
                        "the name of the file of $table_model is neither a string literal nor \
                         a string parameter"
                            .to_owned(),
                        "expected a string literal or the name of a string parameter".to_owned(),
                        "help: a string variable or an expression can change while the module \
                         runs; the file is read once"
                            .to_owned(),
                    ),
                    TableModelError::AfterFile { args } => (
                        format!("$table_model has {args} arguments after the name of the file"),
                        "expected nothing after the control string".to_owned(),
                        of_file.to_owned(),
                    ),
                    TableModelError::FileInputs { inputs, subs: found } => (
                        format!(
                            "the control string of $table_model has {found} sub-strings of \
                             inputs for {inputs} input{}",
                            s(inputs)
                        ),
                        "too many sub-strings".to_owned(),
                        "help: a sub-string stands for a column of the file; one with I is no \
                         input"
                            .to_owned(),
                    ),
                    TableModelError::ControlNotLiteral => (
                        "the control string of $table_model is no string literal".to_owned(),
                        "expected a string literal".to_owned(),
                        "help: how each input is looked up is fixed when the module is compiled"
                            .to_owned(),
                    ),
                    TableModelError::Control(TableControlError::Char { sub, ch }) => (
                        format!(
                            "invalid control string of $table_model: '{ch}' in the sub-string \
                             {sub}"
                        ),
                        "invalid control string".to_owned(),
                        subs.to_owned(),
                    ),
                    TableModelError::Control(TableControlError::Ends { sub }) => (
                        format!(
                            "invalid control string of $table_model: the sub-string {sub} has \
                             more than two characters for the ends"
                        ),
                        "invalid control string".to_owned(),
                        subs.to_owned(),
                    ),
                    TableModelError::Control(TableControlError::Selector) => (
                        "invalid control string of $table_model: the number of the dependent \
                         variable is expected after ';'"
                            .to_owned(),
                        "invalid control string".to_owned(),
                        "help: the dependent variables are numbered from 1".to_owned(),
                    ),
                    TableModelError::ElemTy { ref found } => (
                        format!("an array of $table_model has elements of the type {found}"),
                        "expected an array of numbers".to_owned(),
                        "help: the samples are real or integer numbers".to_owned(),
                    ),
                    TableModelError::Arrays => (
                        "$table_model has a single array".to_owned(),
                        "an array of the samples of an input, or of the values".to_owned(),
                        call.to_owned(),
                    ),
                    TableModelError::Columns { subs: found, arrays } => (
                        format!(
                            "the control string of $table_model has {found} sub-strings for \
                             {arrays} array{} of inputs",
                            s(arrays)
                        ),
                        "too many sub-strings".to_owned(),
                        "help: the last array has the values and no sub-string".to_owned(),
                    ),
                    TableModelError::Inputs { inputs, arrays } => (
                        format!(
                            "$table_model has {inputs} input{} and {arrays} array{} of inputs",
                            s(inputs),
                            s(arrays)
                        ),
                        "the inputs and the arrays do not match".to_owned(),
                        format!(
                            "{call}; an array with the sub-string I in the control string is \
                             left out"
                        ),
                    ),
                    TableModelError::Dependent { selector } => (
                        format!(
                            "the control string of $table_model selects the dependent variable \
                             {selector}, and arrays have one"
                        ),
                        "invalid selector".to_owned(),
                        "help: the last array has the values".to_owned(),
                    ),
                    TableModelError::Len { expected, found } => (
                        format!(
                            "an array of $table_model has {found} element{} and the first one \
                             has {expected}",
                            s(found as usize)
                        ),
                        format!("expected {expected} elements"),
                        "help: each sample has a value of every array".to_owned(),
                    ),
                    TableModelError::Points { points, inputs } => (
                        format!(
                            "$table_model has {points} sample{} for {inputs} input{}",
                            s(points as usize),
                            s(inputs)
                        ),
                        "too few samples".to_owned(),
                        format!(
                            "help: two samples along each input are the least: {} for {inputs} \
                             input{}",
                            1u64 << inputs,
                            s(inputs)
                        ),
                    ),
                    TableModelError::TooLarge => (
                        "$table_model is beyond the limits of the compiler".to_owned(),
                        "too large".to_owned(),
                        "help: the limits are 16 inputs, 4096 coefficients of a look-up (the \
                         product of 1 for D, 2 for 1 and 4 for 3 over the inputs), and 2^27 \
                         numbers that an instance keeps for the call"
                            .to_owned(),
                    ),
                };
                Report::error()
                    .with_labels(vec![Label {
                        style: LabelStyle::Primary,
                        file_id: src.file,
                        range: src.range.into(),
                        message: label,
                    }])
                    .with_message(message)
                    .with_notes(vec![note])
            }
            InferenceDiagnostic::NoiseTable { expr: _, arg, log, ref err } => {
                let src = self.parse.to_file_span(
                    self.body_sm.expr_map_back[arg].as_ref().unwrap().range(),
                    self.sm,
                );
                let fun = if log { "noise_table_log" } else { "noise_table" };
                let call = format!(
                    "help: the call is {fun}(vector or name of a file, name of the noise \
                     source); the vector has pairs: a frequency in Hertz, then the power"
                );
                let (message, label, note) = match *err {
                    NoiseTableError::Pairs { len: 0 } => (
                        format!("the vector of {fun} has no values"),
                        "expected pairs of a frequency and a power".to_owned(),
                        call,
                    ),
                    NoiseTableError::Pairs { len } => (
                        format!("the vector of {fun} has an odd number of values: {len}"),
                        "expected pairs of a frequency and a power".to_owned(),
                        call,
                    ),
                    NoiseTableError::Variable => (
                        format!("the vector of {fun} is an array variable"),
                        "expected an array parameter or an assignment pattern of constants"
                            .to_owned(),
                        "help: the pairs are those of the set-up of an instance: a variable can \
                         change while the module runs"
                            .to_owned(),
                    ),
                    NoiseTableError::Input => (
                        format!("the first argument of {fun} is neither a vector nor a string"),
                        "expected an array parameter, an assignment pattern or the name of a \
                         file"
                            .to_owned(),
                        call,
                    ),
                    NoiseTableError::FileName => (
                        format!(
                            "the name of the file of {fun} is neither a string literal nor a \
                             string parameter"
                        ),
                        "expected a string literal or the name of a string parameter".to_owned(),
                        "help: a string variable or an expression can change while the module \
                         runs; the file is read at the set-up of an instance"
                            .to_owned(),
                    ),
                    NoiseTableError::Name => (
                        format!("the name of the noise source of {fun} is no string literal"),
                        "expected a string literal".to_owned(),
                        call,
                    ),
                };
                Report::error()
                    .with_labels(vec![Label {
                        style: LabelStyle::Primary,
                        file_id: src.file,
                        range: src.range.into(),
                        message: label,
                    }])
                    .with_message(message)
                    .with_notes(vec![note])
            }
            InferenceDiagnostic::LimitFunctionArrayArg { expr, func } => {
                let src = self.parse.to_file_span(
                    self.body_sm.expr_map_back[expr].as_ref().unwrap().range(),
                    self.sm,
                );
                let name = &self.db.function_data(func).name;
                Report::error()
                    .with_labels(vec![Label {
                        style: LabelStyle::Primary,
                        file_id: src.file,
                        range: src.range.into(),
                        message: format!("'{name}' is used in $limit here"),
                    }])
                    .with_message(format!(
                        "the function '{name}' of $limit has an argument that is an array"
                    ))
                    .with_notes(vec![
                        "help: the arguments of a function that $limit calls are single values"
                            .to_owned(),
                    ])
            }
            InferenceDiagnostic::InvalidLimitFunction {
                expr,
                func,
                invalid_arg0,
                invalid_arg1,
                invalid_ret,
                ref output_args,
            } => {
                let src = self.parse.to_file_span(
                    self.body_sm.expr_map_back[expr].as_ref().unwrap().range(),
                    self.sm,
                );

                let func = func.lookup(self.db.upcast());
                let name = func.name(self.db.upcast());
                let tree = func.item_tree(self.db.upcast());
                let mut labels = Vec::new();
                let id_map = self.db.ast_id_map(func.scope.root_file);

                let decl = tree[func.id].ast_id;
                let decl = id_map.get_syntax(decl.into()).range();
                let decl = self.parse.to_file_span(decl, self.sm);
                labels.push(Label {
                    style: LabelStyle::Primary,
                    file_id: decl.file,
                    range: decl.range.into(),
                    message: "invalid $limit function".to_owned(),
                });

                labels.push(Label {
                    style: LabelStyle::Secondary,
                    file_id: src.file,
                    range: src.range.into(),
                    message: format!("info: {name} is used in $limit here"),
                });

                if invalid_arg0 {
                    let decl = tree[tree[func.id].args.raw[0].declarations[0]].ast_id;
                    let decl = id_map.get_syntax(decl.into()).range();
                    let decl = self.parse.to_file_span(decl, self.sm);
                    labels.push(Label {
                        style: LabelStyle::Secondary,
                        file_id: decl.file,
                        range: decl.range.into(),
                        message: "help: first argument must have 'real' type".to_owned(),
                    })
                }

                if invalid_arg1 {
                    let decl = tree[tree[func.id].args.raw[1].declarations[0]].ast_id;
                    let decl = id_map.get_syntax(decl.into()).range();
                    let decl = self.parse.to_file_span(decl, self.sm);
                    labels.push(Label {
                        style: LabelStyle::Secondary,
                        file_id: decl.file,
                        range: decl.range.into(),
                        message: "help: second argument must have 'real' type".to_owned(),
                    })
                }

                for arg in output_args {
                    let decl = tree[func.id].args[*arg].ast_ids[0];
                    let decl = id_map.get_syntax(decl.into()).range();
                    let decl = self.parse.to_file_span(decl, self.sm);
                    labels.push(Label {
                        style: LabelStyle::Secondary,
                        file_id: decl.file,
                        range: decl.range.into(),
                        message: "help: argument must have direction 'input'".to_owned(),
                    })
                }

                let mut notes = Vec::new();

                if invalid_ret {
                    notes.push("help: return type must be real".to_owned());
                }

                Report::error()
                    .with_labels(labels)
                    .with_message(format!("{name} is not a valid function for use with $limit"))
                    .with_notes(notes)
            }
            InferenceDiagnostic::DisplayTypeMismatch { ref err, fmt_lit, lit_range, .. } => {
                let fmt_lit = self.body_sm.expr_map_back[fmt_lit].as_ref().unwrap().range();
                let lit_src = self
                    .parse
                    .to_file_span(lit_range + fmt_lit.start() + TextSize::from(1u32), self.sm);

                let val_src = self.parse.to_file_span(
                    self.body_sm.expr_map_back[err.expr].as_ref().unwrap().range(),
                    self.sm,
                );

                Report::error()
                    .with_labels(vec![
                        Label {
                            style: LabelStyle::Primary,
                            file_id: val_src.file,
                            range: val_src.range.into(),
                            message: err.to_string(),
                        },
                        Label {
                            style: LabelStyle::Secondary,
                            file_id: lit_src.file,
                            range: lit_src.range.into(),
                            message: "help: expected because of this fmt specifier".to_owned(),
                        },
                    ])
                    .with_message(format!("type mismatch: {} but found {}", &err, err.found_ty))
            }
            InferenceDiagnostic::MissingFmtArg { task, fmt_lit, lit_range } => {
                let fmt_lit = self.body_sm.expr_map_back[fmt_lit].as_ref().unwrap().range();
                let lit_src = self
                    .parse
                    .to_file_span(lit_range + fmt_lit.start() + TextSize::from(1u32), self.sm);

                Report::error()
                    .with_labels(vec![Label {
                        style: LabelStyle::Primary,
                        file_id: lit_src.file,
                        range: lit_src.range.into(),
                        message: "value for this fmt specifier is missing".to_owned(),
                    }])
                    .with_message(format!("${task:?} system task is missing an argument"))
            }
            InferenceDiagnostic::InvalidFmtSpecifierChar {
                fmt_lit,
                lit_range,
                err_char,
                ref candidates,
            } => {
                let fmt_lit = self.body_sm.expr_map_back[fmt_lit].as_ref().unwrap().range();
                let lit_src = self
                    .parse
                    .to_file_span(lit_range + fmt_lit.start() + TextSize::from(1u32), self.sm);

                Report::error()
                    .with_labels(vec![Label {
                        style: LabelStyle::Primary,
                        file_id: lit_src.file,
                        range: lit_src.range.into(),
                        message: "unexpected character in fmt specifier".to_owned(),
                    }])
                    .with_message(format!(
                        "failed to parse format specifier; unexpected character {err_char}",
                    ))
                    .with_notes(vec![format!(
                        "help: expected {}",
                        List::new(&candidates[..])
                            .surround("'")
                            .with_first_break_after(15)
                            .with_break_after(18)
                    )])
            }
            InferenceDiagnostic::InvalidFmtSpecifierEnd { fmt_lit, lit_range } => {
                let fmt_lit = self.body_sm.expr_map_back[fmt_lit].as_ref().unwrap().range();
                let lit_src = self
                    .parse
                    .to_file_span(lit_range + fmt_lit.start() + TextSize::from(1u32), self.sm);

                Report::error()
                    .with_labels(vec![Label {
                        style: LabelStyle::Primary,
                        file_id: lit_src.file,
                        range: lit_src.range.into(),
                        message: "unexpected end of fmt specifier".to_owned(),
                    }])
                    .with_message(
                        "failed to parse format specifier; unexpected end of literal".to_owned(),
                    )
            }
            InferenceDiagnostic::FmtSpecifierFieldTooLarge {
                fmt_lit,
                lit_range,
                val,
                precision,
            } => {
                let fmt_lit = self.body_sm.expr_map_back[fmt_lit].as_ref().unwrap().range();
                let lit_src = self
                    .parse
                    .to_file_span(lit_range + fmt_lit.start() + TextSize::from(1u32), self.sm);
                let what = if precision { "precision" } else { "field width" };

                Report::error()
                    .with_labels(vec![Label {
                        style: LabelStyle::Primary,
                        file_id: lit_src.file,
                        range: lit_src.range.into(),
                        message: format!("at most {MAX_FMT_FIELD}"),
                    }])
                    .with_message(format!(
                        "the {what} {val} of a format specifier is larger than {MAX_FMT_FIELD}",
                    ))
            }
            InferenceDiagnostic::DisplayPatternArg { expr } => {
                let FileSpan { range, file } = self.parse.to_file_span(
                    self.body_sm.expr_map_back[expr].as_ref().unwrap().range(),
                    self.sm,
                );

                Report::error()
                    .with_labels(vec![Label {
                        style: LabelStyle::Primary,
                        file_id: file,
                        range: range.into(),
                        message: "assignment pattern".to_owned(),
                    }])
                    .with_message(
                        "an assignment pattern cannot be an argument of a system task".to_owned(),
                    )
                    .with_notes(vec![
                        "help: give the values one by one, each as an argument".to_owned()
                    ])
            }
            InferenceDiagnostic::SformatFormat { expr } => {
                let FileSpan { range, file } = self.parse.to_file_span(
                    self.body_sm.expr_map_back[expr].as_ref().unwrap().range(),
                    self.sm,
                );

                Report::error()
                    .with_labels(vec![Label {
                        style: LabelStyle::Primary,
                        file_id: file,
                        range: range.into(),
                        message: "no string literal".to_owned(),
                    }])
                    .with_message(
                        "the format of '$sformat' is read when the module runs, which is not \
                         supported; write it as a string literal"
                            .to_owned(),
                    )
                    .with_notes(vec!["help: '$swrite' takes such a string as a value: its \
                                      text is printed, and its conversions are not read"
                        .to_owned()])
            }
            InferenceDiagnostic::SformatSurplusArg { expr } => {
                let FileSpan { range, file } = self.parse.to_file_span(
                    self.body_sm.expr_map_back[expr].as_ref().unwrap().range(),
                    self.sm,
                );

                Report::error()
                    .with_labels(vec![Label {
                        style: LabelStyle::Primary,
                        file_id: file,
                        range: range.into(),
                        message: "the format has no conversion for this value".to_owned(),
                    }])
                    .with_message("too many values for the format of '$sformat'".to_owned())
                    .with_notes(vec!["help: '$sformat' reads the conversions of its second \
                                      argument alone; '$swrite' takes a string literal among \
                                      its values as a format"
                        .to_owned()])
            }
            InferenceDiagnostic::ScanFormat { expr } => {
                let FileSpan { range, file } = self.parse.to_file_span(
                    self.body_sm.expr_map_back[expr].as_ref().unwrap().range(),
                    self.sm,
                );

                Report::error()
                    .with_labels(vec![Label {
                        style: LabelStyle::Primary,
                        file_id: file,
                        range: range.into(),
                        message: "no string literal".to_owned(),
                    }])
                    .with_message(
                        "the format of '$sscanf' is read when the module runs, which is not \
                         supported; write it as a string literal"
                            .to_owned(),
                    )
            }
            InferenceDiagnostic::ScanConversion { fmt_lit, lit_range, err } => {
                let fmt_lit = self.body_sm.expr_map_back[fmt_lit].as_ref().unwrap().range();
                let lit_src = self
                    .parse
                    .to_file_span(lit_range + fmt_lit.start() + TextSize::from(1u32), self.sm);

                let (message, label, note) = match err {
                    ScanFormatError::End => (
                        "failed to parse format specifier; unexpected end of literal".to_owned(),
                        "unexpected end of fmt specifier",
                        None,
                    ),
                    ScanFormatError::Unsupported(code) => (
                        format!("conversion '%{code}' is not supported in the format of '$sscanf'"),
                        "unsupported conversion",
                        Some("help: '$sscanf' reads %d, %f, %e, %g, %r, %s, %m and %%"),
                    ),
                    ScanFormatError::ZeroWidth => (
                        "the maximum field width of a conversion must be at least 1".to_owned(),
                        "a field width of 0",
                        None,
                    ),
                    ScanFormatError::WidthTooLarge => (
                        format!(
                            "the maximum field width of a conversion must be at most \
                             {MAX_SCAN_WIDTH}"
                        ),
                        "too large",
                        None,
                    ),
                    ScanFormatError::Percent => {
                        ("'%%' takes neither '*' nor a field width".to_owned(), "write '%%'", None)
                    }
                    ScanFormatError::PathWidth { suppressed } => (
                        "'%m' takes no field width".to_owned(),
                        if suppressed { "write '%*m'" } else { "write '%m'" },
                        None,
                    ),
                };

                Report::error()
                    .with_labels(vec![Label {
                        style: LabelStyle::Primary,
                        file_id: lit_src.file,
                        range: lit_src.range.into(),
                        message: label.to_owned(),
                    }])
                    .with_message(message)
                    .with_notes(note.into_iter().map(str::to_owned).collect())
            }
            InferenceDiagnostic::ScanMissingDst { fmt_lit, lit_range } => {
                let fmt_lit = self.body_sm.expr_map_back[fmt_lit].as_ref().unwrap().range();
                let lit_src = self
                    .parse
                    .to_file_span(lit_range + fmt_lit.start() + TextSize::from(1u32), self.sm);

                Report::error()
                    .with_labels(vec![Label {
                        style: LabelStyle::Primary,
                        file_id: lit_src.file,
                        range: lit_src.range.into(),
                        message: "this conversion has no destination".to_owned(),
                    }])
                    .with_message("too few destinations for the format of '$sscanf'".to_owned())
            }
        }
    }

    fn lint(&self, _root_file: FileId, _db: &dyn BaseDB) -> Option<(Lint, LintSrc)> {
        if let InferenceDiagnostic::NonStandardUnknown { stmt, .. } = *self.diag {
            Some((non_standard_code, self.body_sm.lint_src(stmt, non_standard_code)))
        } else {
            None
        }
    }
}

/// What is wrong with an assignment pattern for an array with `rank` ranges, more than
/// one: the message, what was found and what is expected.
fn pattern_shape_error(err: PatternShapeError, rank: usize) -> (String, String, String) {
    let nth = |range: usize| match range {
        0 => "first".to_owned(),
        1 => "second".to_owned(),
        2 => "third".to_owned(),
        3 => "fourth".to_owned(),
        n => format!("{}th", n + 1),
    };
    match err {
        PatternShapeError::Values { range, expected, found } => {
            let values = if found == 1 { "value" } else { "values" };
            let elements = if expected == 1 { "element" } else { "elements" };
            (
                format!(
                    "a pattern for the {} range of an array with {rank} ranges has {found} \
                     {values} for {expected} {elements}",
                    nth(range)
                ),
                format!("{found} {values} for the {} range", nth(range)),
                format!("{expected} {elements} in the {} range", nth(range)),
            )
        }
        PatternShapeError::NoPattern { range, expected } => (
            format!(
                "a value for an element of the {} range of an array with {rank} ranges is \
                 not an assignment pattern",
                nth(range - 1)
            ),
            format!("expected '{{...}} with {expected} values for the {} range", nth(range)),
            format!("an array with {rank} ranges"),
        ),
        PatternShapeError::Reported => unreachable!("reported with the pattern"),
    }
}

/// `[i][j][k]`: an index for each of `ranges` ranges, as the help of a message writes it.
fn index_names(ranges: usize) -> String {
    (0..ranges).map(|at| format!("[{}]", (b'i' + (at % 6) as u8) as char)).collect()
}
