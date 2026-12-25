use basedb::diagnostics::{Diagnostic, Label, LabelStyle, Report};
use basedb::lints::builtin::{
    const_simparam, contribution_discarded, event_value_not_kept, event_value_not_solved,
    infinite_loop, probe_potential_and_flow, trivial_probe, variant_const_simparam,
};
use basedb::lints::{self, Lint, LintSrc};
use basedb::{AstIdMap, BaseDB, FileId};
pub use body::BodyValidationDiagnostic;
use hir_def::body::BodySourceMap;
use hir_def::db::HirDefDB;
use hir_def::expr::GlobalEvent;
use hir_def::nameres::ScopeDefItem;
use hir_def::{
    DisciplineAttr, ExprId, FunctionId, ItemLoc, ItemTree, ItemTreeNode, Lookup, NatureAttr,
    NodeId, NodeTypeDecl, StmtId,
};
use syntax::name::Name;
use syntax::sourcemap::{FileSpan, SourceMap};
use syntax::{ast, Parse, SourceFile, TextRange};
pub use types::TypeValidationDiagnostic;

use crate::db::HirTyDB;
use crate::inference::BranchWrite;
pub(crate) use crate::validation::body::BuiltinWrite;
pub use crate::validation::body::RandomForm;
use crate::validation::body::{BodyCtx, IllegalCtxAccess, IllegalCtxAccessKind, IllegalRandomKind};
pub use crate::validation::event_value::NotKeptCause;
use crate::validation::types::{DuplicateItem, NatureDisciplineError};

mod body;
mod contribution_discarded;
mod event_value;
mod types;

/// A branch in a message: `branch 'br'`, `the unnamed branch between 'a' and 'b'`, or
/// `the unnamed branch from 'a' to the reference node`
fn branch_description(db: &dyn HirDefDB, branch: BranchWrite) -> String {
    match branch {
        BranchWrite::Named(branch) => format!("branch '{}'", branch.lookup(db).name(db)),
        // the nets in the order of their declarations (the key has the later one first)
        BranchWrite::Unnamed { hi, lo: Some(lo) } => format!(
            "the unnamed branch between '{}' and '{}'",
            db.node_data(lo).name,
            db.node_data(hi).name
        ),
        BranchWrite::Unnamed { hi, lo: None } => {
            format!("the unnamed branch from '{}' to the reference node", db.node_data(hi).name)
        }
    }
}

#[derive(PartialEq, Eq, Clone, Debug)]
struct IncompatibleBranchDiagnostic {
    branch_span: FileSpan,
    branch_name: String,
    node1: NodeId,
    node2: NodeId,
    /// The terminals of a vector branch that are buses, by the names of the buses: the
    /// declaration names the bus where the element has a bit of it (`branch (a, t) bt;`).
    buses: [Option<Name>; 2],
}

impl IncompatibleBranchDiagnostic {
    fn into_report(
        self,
        db: &dyn HirTyDB,
        parse: &Parse<SourceFile>,
        map: &AstIdMap,
        sm: &SourceMap,
    ) -> Report {
        let Self { branch_span, branch_name, node1, node2, buses: [bus1, bus2] } = self;

        let node1_ = node1.lookup(db.upcast());
        let node1_range = map.get_syntax(node1_.discipline_ast_id(db.upcast()).unwrap()).range();
        let node1_span = parse.to_file_span(node1_range, sm);
        let node1 = db.node_data(node1);
        let node1_name = bus1.unwrap_or_else(|| node1.name.clone());

        let node2_ = node2.lookup(db.upcast());
        let node2_range = map.get_syntax(node2_.discipline_ast_id(db.upcast()).unwrap()).range();
        let node2_span = parse.to_file_span(node2_range, sm);
        let node2 = db.node_data(node2);
        let node2_name = bus2.unwrap_or_else(|| node2.name.clone());

        let msg = format!(
            "nodes '{}' and '{}' of branch '{}' have incompatible disciplines!",
            node1_name, node2_name, branch_name
        );

        Report::error()
                    .with_labels(vec![Label {
                        style: LabelStyle::Primary,
                        file_id: branch_span.file,
                        range: branch_span.range.into(),
                        message: format!("'{}' has mismatched disciplines", branch_name),
                    }])
                    .with_labels(vec![Label {
                        style: LabelStyle::Secondary,
                        file_id: node1_span.file,
                        range: node1_span.range.into(),
                        message: format!("help: '{}' declared with discipline '{}'", node1_name, node1.discipline.as_ref().unwrap()),
                    }])
                    .with_labels(vec![Label {
                        style: LabelStyle::Secondary,
                        file_id: node2_span.file,
                        range: node2_span.range.into(),
                        message: format!("help: '{}' declared with discipline '{}'", node2_name, node2.discipline.as_ref().unwrap()),
                    }])
                    .with_message(msg)
                    .with_notes(vec![
                        format!("help: disciplines are compatible if they have the same domain and their potential and flow natures have the same 'units' attribute"),
                    ])
    }
}

pub struct BodyValidationDiagnosticWrapped<'a> {
    pub body_sm: &'a BodySourceMap,
    pub diag: &'a BodyValidationDiagnostic,
    pub parse: &'a Parse<SourceFile>,
    pub db: &'a dyn HirTyDB,
    pub sm: &'a SourceMap,
    pub map: &'a AstIdMap,
}

impl BodyValidationDiagnosticWrapped<'_> {
    fn expr_src(&self, expr: ExprId) -> FileSpan {
        self.parse.to_file_span(self.body_sm.expr_map_back[expr].as_ref().unwrap().range(), self.sm)
    }

    fn lookup<I, T>(&self, id: I) -> (Name, FileSpan)
    where
        I: Lookup<Data = ItemLoc<T>>,
        T: ItemTreeNode,
    {
        let loc = id.lookup(self.db.upcast());
        let src = loc.ast_ptr(self.db.upcast()).range();
        (loc.name(self.db.upcast()), self.parse.to_file_span(src, self.sm))
    }

    /// The note of an error at a call of an analog function that reads what the place of
    /// the call does not have, `name`: the functions `via`, each called by the one before
    /// it, of which the last makes the read. "note: 'f' calls 'g', which reads
    /// '$temperature'"
    fn reads_note(&self, via: &[FunctionId], name: &dyn std::fmt::Display) -> String {
        self.chain_note(via, name, "reads")
    }

    /// The note of a function that reaches `name` through the functions `via`; `verb` is
    /// what the last of them does with it
    fn chain_note(&self, via: &[FunctionId], name: &dyn std::fmt::Display, verb: &str) -> String {
        let name_of = |fun| format!("'{}'", self.db.function_data(fun).name);
        let mut chain = name_of(via[0]);
        for (i, &fun) in via[1..].iter().enumerate() {
            chain.push_str(if i == 0 { " calls " } else { ", which calls " });
            chain.push_str(&name_of(fun));
        }
        chain.push_str(if via.len() == 1 { " " } else { ", which " });
        format!("note: {chain}{verb} '{name}'")
    }

    /// The place of `expr` in the source. `None` for an expression that the compiler made
    /// (it has no source).
    fn expr_span(&self, expr: ExprId) -> Option<FileSpan> {
        let ptr = self.body_sm.expr_map_back[expr].as_ref()?;
        Some(self.parse.to_file_span(ptr.range(), self.sm))
    }

    /// A label at `expr`, if it has a place in the source
    fn expr_label(&self, expr: ExprId, style: LabelStyle, message: String) -> Option<Label> {
        let FileSpan { range, file } = self.expr_span(expr)?;
        Some(Label { style, file_id: file, range: range.into(), message })
    }

    /// A label at the statement `stmt`, if it has a place in the source
    fn stmt_label(&self, stmt: StmtId, style: LabelStyle, message: String) -> Option<Label> {
        let ptr = self.body_sm.stmt_map_back[stmt].as_ref()?;
        let FileSpan { range, file } = self.parse.to_file_span(ptr.range(), self.sm);
        Some(Label { style, file_id: file, range: range.into(), message })
    }

    /// Where the level of a lint about the assignment of the statement `stmt` in the
    /// statement of the event control `event` is set: an attribute of the assignment, else
    /// one of a block of the statement of the event that the assignment stands in, else one
    /// of the event control statement (and then of what is around all of them).
    fn event_value_lint_src(
        &self,
        stmt: StmtId,
        event: StmtId,
        lint: Lint,
        root_file: FileId,
    ) -> LintSrc {
        let src = self.body_sm.lint_src(stmt, lint);
        if src.overwrite.is_some() {
            return src;
        }
        let event_src = self.body_sm.lint_src(event, lint);
        // the blocks of the statement of the event that the assignment stands in, from the
        // innermost one outwards
        if let (Some(inner), Some(outer)) = (src.ast, event_src.ast) {
            let lvl =
                self.db.lint_attr_tree(root_file).lint_lvl_within(self.map, inner, outer, lint);
            if lvl.is_some() {
                return LintSrc { overwrite: lvl, ast: Some(inner) };
            }
        }
        event_src
    }

    /// The label that shows the repeat statement in which something is not allowed: its
    /// head `repeat (count)`. `None` if `ctx` is not a repeat statement.
    fn repeat_label(&self, ctx: BodyCtx) -> Option<Label> {
        let BodyCtx::Repeat(stmt) = ctx else { return None };
        let ptr = self.body_sm.stmt_map_back[stmt].as_ref()?;
        let mut range = ptr.range();
        if let ast::Stmt::RepeatStmt(stmt) = ptr.to_node(&self.parse.syntax_node()) {
            if let (Some(start), Some(end)) = (stmt.repeat_token(), stmt.r_paren_token()) {
                range = TextRange::new(start.text_range().start(), end.text_range().end());
            }
        }
        let FileSpan { range, file } = self.parse.to_file_span(range, self.sm);
        Some(Label {
            style: LabelStyle::Secondary,
            file_id: file,
            range: range.into(),
            message: "in this repeat statement".to_owned(),
        })
    }

    /// The labels of the statement `stmt` that `ctx` does not allow: the statement and, if
    /// `ctx` is a repeat statement, that statement. Next to the label of the repeat
    /// statement the one of `stmt` is the primary one: the error is reported at its place.
    fn refused_stmt_labels(&self, stmt: StmtId, ctx: BodyCtx) -> Vec<Label> {
        let FileSpan { range, file } = self
            .parse
            .to_file_span(self.body_sm.stmt_map_back[stmt].as_ref().unwrap().range(), self.sm);
        let repeat = self.repeat_label(ctx);
        let style = if repeat.is_some() { LabelStyle::Primary } else { LabelStyle::Secondary };
        let mut labels = vec![Label {
            style,
            file_id: file,
            range: range.into(),
            message: "not allowed here".to_owned(),
        }];
        labels.extend(repeat);
        labels
    }
}

impl Diagnostic for BodyValidationDiagnosticWrapped<'_> {
    fn lint(&self, root_file: FileId, db: &dyn BaseDB) -> Option<(Lint, LintSrc)> {
        match *self.diag {
            BodyValidationDiagnostic::ConstSimparam { known: false, stmt, .. } => {
                let src1 = self.body_sm.lint_src(stmt, const_simparam);
                let (lvl1, _) = src1.lvl(const_simparam, root_file, db);
                let src2 = self.body_sm.lint_src(stmt, variant_const_simparam);
                let (lvl2, _) = src2.lvl(variant_const_simparam, root_file, db);

                let res = if lvl2 > lvl1 {
                    (variant_const_simparam, src2)
                } else {
                    (const_simparam, src1)
                };
                Some(res)
            }

            BodyValidationDiagnostic::ConstSimparam { known: true, stmt, .. } => {
                let src = self.body_sm.lint_src(stmt, const_simparam);
                Some((const_simparam, src))
            }
            BodyValidationDiagnostic::TrivialBranchAccess { stmt, .. } => {
                let src = self.body_sm.lint_src(stmt, trivial_probe);
                Some((trivial_probe, src))
            }
            BodyValidationDiagnostic::ProbePotentialAndFlow { stmt, .. } => {
                let src = self.body_sm.lint_src(stmt, probe_potential_and_flow);
                Some((probe_potential_and_flow, src))
            }
            BodyValidationDiagnostic::EventValueNotKept { stmt, event, .. } => {
                let src = self.event_value_lint_src(stmt, event, event_value_not_kept, root_file);
                Some((event_value_not_kept, src))
            }
            BodyValidationDiagnostic::EventValueNotSolved { stmt, event, .. } => {
                let src = self.event_value_lint_src(stmt, event, event_value_not_solved, root_file);
                Some((event_value_not_solved, src))
            }
            BodyValidationDiagnostic::InfiniteLoop { stmt, .. } => {
                let src = self.body_sm.lint_src(stmt, infinite_loop);
                Some((infinite_loop, src))
            }
            BodyValidationDiagnostic::ContributionDiscarded { stmt, .. } => {
                let src = self.body_sm.lint_src(stmt, contribution_discarded);
                Some((contribution_discarded, src))
            }
            BodyValidationDiagnostic::SameNetTwice(_, stmt) => {
                let src = self.body_sm.lint_src(stmt, lints::builtin::access_same_net);
                Some((lints::builtin::access_same_net, src))
            }
            // as for a value from an event statement: an attribute on the statement of the
            // call, on a block around it or on the event control statement
            BodyValidationDiagnostic::FileTaskInEvent { stmt, event_stmt, .. } => {
                let lint = lints::builtin::file_task_in_event;
                let src = self.event_value_lint_src(stmt, event_stmt, lint, root_file);
                Some((lint, src))
            }
            _ => None,
        }
    }

    fn build_report(&self, _root_file: basedb::FileId, _db: &dyn basedb::BaseDB) -> Report {
        match *self.diag {
            BodyValidationDiagnostic::ExpectedPort { expr, node } => {
                let FileSpan { range, file } = self.expr_src(expr);
                let node = node.lookup(self.db.upcast());
                let module = node.module.lookup(self.db.upcast());
                let tree = module.item_tree(self.db.upcast());
                let node = &tree[module.id].nodes[node.id];
                let name = &node.name;

                let mut labels = vec![Label {
                    style: LabelStyle::Primary,
                    file_id: file,
                    range: range.into(),
                    message: "expected port".to_owned(),
                }];

                labels.extend(node.decls.iter().map(|decl| {
                    let net = match decl {
                        NodeTypeDecl::Net(net) => *net,
                        NodeTypeDecl::Port(_) => unreachable!(),
                    };

                    let range = self.map.get(tree[net].ast_id).range();
                    let FileSpan { range, file } = self.parse.to_file_span(range, self.sm);
                    Label {
                        style: LabelStyle::Secondary,
                        file_id: file,
                        range: range.into(),
                        message: format!("info: '{}' was declared here", name),
                    }
                }));

                Report::error()
                    .with_message(format!(
                        "expected a port reference but no direction was declared for net '{}'",
                        name
                    ))
                    .with_labels(labels)
                    .with_notes(vec![
                        "help: prefix one of the declarations with inout, input or output"
                            .to_owned(),
                    ])
            }
            BodyValidationDiagnostic::PotentialOfPortFlow { expr, branch } => {
                let FileSpan { range, file } = self.expr_src(expr);

                let mut labels = vec![Label {
                    style: LabelStyle::Primary,
                    file_id: file,
                    range: range.into(),
                    message: "invalid potential access".to_owned(),
                }];

                if let Some(branch) = branch {
                    let (name, FileSpan { range, file }) = self.lookup(branch);

                    labels.push(Label {
                        style: LabelStyle::Secondary,
                        file_id: file,
                        range: range.into(),
                        message: format!("info: '{}' was declared here", name),
                    });
                }

                Report::error()
                    .with_message("access of port-branch potential")
                    .with_labels(labels)
                    .with_notes(vec![
                        "help: only the flow of port branches like <foo> can be accessed"
                            .to_owned(),
                    ])
            }
            BodyValidationDiagnostic::IllegalContribute { stmt, ctx } => {
                let notes = if matches!(ctx, BodyCtx::Repeat(_)) {
                    vec![
                        "help: contribution statements are not allowed in a repeat statement (Verilog-AMS 2023, 5.9)".to_owned(),
                        "help: add up in a variable in the loop and contribute it behind the loop, or use a for loop on a genvar (5.9.3)".to_owned(),
                    ]
                } else {
                    vec![
                        "help: branch contributions are only allowed in module-level analog blocks"
                            .to_owned(),
                    ]
                };

                Report::error()
                    .with_message(format!("branch contributions are not allowed in {}", ctx))
                    .with_labels(self.refused_stmt_labels(stmt, ctx))
                    .with_notes(notes)
            }
            BodyValidationDiagnostic::IllegalEventControl { stmt, ctx } => {
                let notes = if matches!(ctx, BodyCtx::Repeat(_)) {
                    vec![
                        "help: event control statements are not allowed in a repeat statement (Verilog-AMS 2023, 5.9)".to_owned(),
                        "help: the repeat statement may stand in the statement of the event control: @(...) repeat (...) ...".to_owned(),
                    ]
                } else {
                    vec![
                        "help: event control statements are only allowed in module-level analog blocks"
                            .to_owned(),
                    ]
                };

                Report::error()
                    .with_message(format!("event control is not allowed in {}", ctx))
                    .with_labels(self.refused_stmt_labels(stmt, ctx))
                    .with_notes(notes)
            }
            BodyValidationDiagnostic::ContributionDiscarded { stmt, ref discarded, potential } => {
                let (this, other) =
                    if potential { ("potential", "flow") } else { ("flow", "potential") };
                let mut labels = Vec::new();
                labels.extend(self.stmt_label(
                    stmt,
                    LabelStyle::Primary,
                    format!("this {this} makes the branch a source of {this}"),
                ));
                // the first of them: a model can have one for each choice of a parameter
                const SHOWN: usize = 3;
                for &discarded in discarded.iter().take(SHOWN) {
                    labels.extend(self.stmt_label(
                        discarded,
                        LabelStyle::Secondary,
                        format!("the {other} that is contributed here is discarded"),
                    ));
                }
                let (rule, help) = if potential {
                    (
                        "\"contributing a potential to a branch which already has a value retained for the flow results in the flow being discarded and the branch being converted into a potential source\" (Verilog-AMS 2023, 5.6.1.3)",
                        "help: contribute both as flows or both as potentials: the noise of a resistance that is a flow is a flow as well, I(a, b) <+ white_noise(4 * `P_K * $temperature / r);",
                    )
                } else {
                    (
                        "\"contributing a flow to a branch which already has a value retained for the potential results in the potential being discarded and the branch being converted to a flow source\" (Verilog-AMS 2023, 5.6.1.3)",
                        "help: contribute both as flows or both as potentials: the noise of a resistance that is a potential is a potential as well, V(a, b) <+ white_noise(4 * `P_K * $temperature * r);",
                    )
                };
                Report::warning()
                    .with_message(format!(
                        "a {this} is contributed to a branch that a {other} was contributed to: the {other} is discarded"
                    ))
                    .with_labels(labels)
                    .with_notes(if discarded.len() > SHOWN {
                        let more = discarded.len() - SHOWN;
                        let them = if more == 1 { "contribution" } else { "contributions" };
                        vec![
                            format!("{more} more {them} of a {other} to the branch can be discarded here"),
                            rule.to_owned(),
                            help.to_owned(),
                        ]
                    } else {
                        vec![rule.to_owned(), help.to_owned()]
                    })
            }
            BodyValidationDiagnostic::NonNumericRange { param, bound } => {
                let label = "illegal range bounds".to_owned();
                Report::error()
                    .with_message(format!(
                        "non-numeric parameter '{}' has range bounds",
                        self.lookup(param).0
                    ))
                    .with_labels(Vec::from_iter(self.expr_label(bound, LabelStyle::Primary, label)))
            }
            BodyValidationDiagnostic::InfiniteLoop { cond, .. } => {
                let FileSpan { range, file } = self.expr_src(cond);
                Report::error()
                    .with_message("the loop is never left".to_owned())
                    .with_labels(vec![Label {
                        style: LabelStyle::Primary,
                        file_id: file,
                        range: range.into(),
                        message: "the condition is always true".to_owned(),
                    }])
                    .with_notes(vec![
                        "help: such a loop is left by a break statement, or by a return statement in an analog function: while (1) begin ... if (done) break; ... end"
                            .to_owned(),
                    ])
            }
            BodyValidationDiagnostic::IllegalEventTrigger { stmt } => {
                let FileSpan { range, file } = self.parse.to_file_span(
                    self.body_sm.stmt_map_back[stmt].as_ref().unwrap().range(),
                    self.sm,
                );

                Report::error()
                    .with_message(
                        "a named event is triggered outside of the statement of an event control",
                    )
                    .with_labels(vec![Label {
                        style: LabelStyle::Primary,
                        file_id: file,
                        range: range.into(),
                        message: "not allowed here".to_owned(),
                    }])
                    .with_notes(vec![
                        "help: a named event is triggered by the statement of an event control, for example @(cross(V(in))) -> name;"
                            .to_owned(),
                    ])
            }
            BodyValidationDiagnostic::NestedNamedEvent { name, event } => {
                let FileSpan { range, file } = self.expr_src(name);
                let event = event.lookup(self.db.upcast()).name(self.db.upcast());

                Report::error()
                    .with_message(format!(
                        "named event '{}' is waited for in the statement of another event control",
                        event
                    ))
                    .with_labels(vec![Label {
                        style: LabelStyle::Primary,
                        file_id: file,
                        range: range.into(),
                        message: "nested event control".to_owned(),
                    }])
                    .with_notes(vec![
                        "help: nested event control statements are not allowed (Verilog-AMS 2023, 5.10)"
                            .to_owned(),
                    ])
            }
            BodyValidationDiagnostic::ConditionalNamedEvent {
                name,
                event,
                ref non_const_dominator,
            } => {
                let FileSpan { range, file } = self.expr_src(name);
                let event = event.lookup(self.db.upcast()).name(self.db.upcast());
                let mut labels = vec![Label {
                    style: LabelStyle::Primary,
                    file_id: file,
                    range: range.into(),
                    message: "conditional event control".to_owned(),
                }];
                labels.extend(non_const_dominator.iter().map(|expr| {
                    let FileSpan { range, file } = self.expr_src(*expr);
                    Label {
                        style: LabelStyle::Secondary,
                        file_id: file,
                        range: range.into(),
                        message: "help: this condition is not a constant".to_owned(),
                    }
                }));

                Report::error()
                    .with_message(format!(
                        "named event '{}' is waited for under a condition that is not constant",
                        event
                    ))
                    .with_labels(labels)
                    .with_notes(vec![
                        "help: event control statements are not allowed in conditional statements unless the condition is a constant expression, nor in loops (Verilog-AMS 2023, 5.8.4 and 5.9)"
                            .to_owned(),
                    ])
            }
            BodyValidationDiagnostic::EventUsedBeforeDeclaration { name, event } => {
                let FileSpan { range, file } = self.expr_src(name);
                let db = self.db.upcast();
                let mut labels = vec![Label {
                    style: LabelStyle::Primary,
                    file_id: file,
                    range: range.into(),
                    message: "used before its declaration".to_owned(),
                }];
                if let Some(declared) =
                    ScopeDefItem::from(event).text_range(db, self.map, self.parse)
                {
                    let FileSpan { range, file } = self.parse.to_file_span(declared, self.sm);
                    labels.push(Label {
                        style: LabelStyle::Secondary,
                        file_id: file,
                        range: range.into(),
                        message: "declared here".to_owned(),
                    });
                }

                Report::error()
                    .with_message(format!(
                        "named event '{}' is used before it is declared",
                        event.lookup(db).name(db)
                    ))
                    .with_labels(labels)
                    .with_notes(vec![
                        "help: an event name shall be declared before it is used (Verilog-AMS 2023, 5.10.4)"
                            .to_owned(),
                    ])
            }
            BodyValidationDiagnostic::WriteToInputArg { expr, arg } => {
                let FileSpan { range, file } = self.expr_src(expr);
                let arg_name = arg.name(self.db.upcast());
                let arg_src = arg.ast_ptr(self.db.upcast()).range();
                let arg_src = self.parse.to_file_span(arg_src, self.sm);

                Report::error()
                    .with_message(format!("write to input function argument '{}'", arg_name))
                    .with_labels(vec![Label {
                        style: LabelStyle::Secondary,
                        file_id: arg_src.file,
                        range: arg_src.range.into(),
                        message: format!("help: '{}' is defined here", arg_name),
                    }])
                    .with_labels(vec![Label {
                        style: LabelStyle::Primary,
                        file_id: file,
                        range: range.into(),
                        message: "write to input argument".to_owned(),
                    }])
                    .with_notes(vec![format!("help: change direction of '{}' to inout", arg_name)])
            }
            BodyValidationDiagnostic::IllegalParamAccess {
                def,
                expr,
                param,
                whole,
                alias,
                ref via,
            } => {
                let FileSpan { range, file } = self.expr_src(expr);
                let (def_name, def_src) = self.lookup(def);
                let (mut ref_name, ref_src) = self.lookup(param);
                // an array that is read as a whole is named by its name
                if whole {
                    ref_name = self.db.param_data(param).declared_name().clone();
                }
                // the functions through which the call at `expr` reads the parameter
                let mut notes = Vec::new();
                if !via.is_empty() {
                    notes.push(self.reads_note(via, &ref_name));
                }
                notes.push(
                    "help: parameters may only refer to parameters (textually) defined before them"
                        .to_owned(),
                );

                let report = Report::error()
                    .with_labels(vec![Label {
                        style: LabelStyle::Secondary,
                        file_id: def_src.file,
                        range: def_src.range.into(),
                        message: format!("help: '{}' is defined here", def_name),
                    }])
                    .with_labels(vec![Label {
                        style: LabelStyle::Primary,
                        file_id: file,
                        range: range.into(),
                        message: "illegal reference".to_owned(),
                    }]);
                // the parameter itself: it is not defined before its own declaration. By an
                // alias of it the mark is on the name of the alias, which the message says.
                if param == def {
                    let message = match alias {
                        Some(alias) => format!(
                            "definition of '{def_name}' references its own alias '{}'",
                            self.db.alias_data(alias).name
                        ),
                        None => {
                            format!("definition of '{def_name}' references '{def_name}' itself")
                        }
                    };
                    return report.with_message(message).with_notes(notes);
                }
                report
                    .with_message(format!(
                        "definition of '{}' references parameter '{}' defined afterwards",
                        def_name, ref_name
                    ))
                    .with_labels(vec![Label {
                        style: LabelStyle::Secondary,
                        file_id: ref_src.file,
                        range: ref_src.range.into(),
                        message: format!(".. to parameter '{}' defined here", ref_name),
                    }])
                    .with_notes(notes)
            }
            BodyValidationDiagnostic::IllegalCtxAccess(IllegalCtxAccess {
                ref kind,
                ctx,
                expr,
            }) => {
                let FileSpan { range, file } = self.expr_src(expr);

                let mut res = Report::error().with_labels(vec![Label {
                    style: LabelStyle::Primary,
                    file_id: file,
                    range: range.into(),
                    message: "not allowed here".to_owned(),
                }]);
                res.labels.extend(self.repeat_label(ctx));

                match kind {
                    IllegalCtxAccessKind::NatureAccess => res
                        .with_message(format!("nature access is not allowed in {}", ctx))
                        .with_notes(vec![
                            "help: nature access is only allowed in module-level analog blocks"
                                .to_owned(),
                        ]),
                    IllegalCtxAccessKind::AnalogOperator {
                        name,
                        is_standard: _, // TODO add a note?
                        non_const_dominator,
                    } => {
                        let notes = if ctx == BodyCtx::Conditional {
                            vec![
                                "help: analog operators are only allowed in non-conditional behaviour".to_owned(),
                                "help: only constant and analysis functions are allowed in conditions".to_owned()
                            ]
                        } else if matches!(ctx, BodyCtx::Repeat(_)) {
                            vec![
                                "help: analog operators are not allowed in a repeat statement (Verilog-AMS 2023, 4.5.15 and 5.9)".to_owned(),
                                "help: use the operator in front of the loop or behind it, or use a for loop on a genvar: its statement may hold analog operators (5.9.3)".to_owned(),
                            ]
                        } else {
                            vec!["help: analog operators are only allowed in the main-analog block"
                                .to_owned()]
                        };

                        res.labels.extend(non_const_dominator.iter().map(|expr| {
                            let FileSpan { range, file } = self.expr_src(*expr);
                            Label {
                                style: LabelStyle::Secondary,
                                file_id: file,
                                range: range.into(),
                                message: "help: this condition is not a constant".to_owned(),
                            }
                        }));

                        res.with_message(format!(
                            "analog operator '{}' is not allowed in {}",
                            name, ctx
                        ))
                        .with_notes(notes)
                    }
                    IllegalCtxAccessKind::EventFunction { name, non_const_dominator } => {
                        let notes = if ctx == BodyCtx::Conditional {
                            vec![
                                "help: the simulator monitors an event function at every time point"
                                    .to_owned(),
                                "help: event functions are only allowed in non-conditional behaviour"
                                    .to_owned(),
                            ]
                        } else {
                            vec!["help: event functions are only allowed in the main-analog block"
                                .to_owned()]
                        };

                        res.labels.extend(non_const_dominator.iter().map(|expr| {
                            let FileSpan { range, file } = self.expr_src(*expr);
                            Label {
                                style: LabelStyle::Secondary,
                                file_id: file,
                                range: range.into(),
                                message: "help: this condition is not a constant".to_owned(),
                            }
                        }));

                        res.with_message(format!(
                            "event function '{}' is not allowed in {}",
                            name, ctx
                        ))
                        .with_notes(notes)
                    }
                    IllegalCtxAccessKind::AnalysisFun { name } => res.with_message(format!(
                        "analysis function '{}' is not allowed in constants",
                        name
                    )),
                    IllegalCtxAccessKind::Builtin { name } => {
                        res.with_message(format!("'{}' is not allowed in {}", name, ctx))
                    }
                    IllegalCtxAccessKind::BuiltinInFunction { name, via } => res
                        .with_message(format!("'{}' is not allowed in {}", name, ctx))
                        .with_notes(vec![self.reads_note(via, name)]),
                    IllegalCtxAccessKind::AnalysisFunInFunction { name, via } => res
                        .with_message(format!(
                            "analysis function '{}' is not allowed in constants",
                            name
                        ))
                        .with_notes(vec![self.reads_note(via, name)]),
                    IllegalCtxAccessKind::Var(var) | IllegalCtxAccessKind::VarArray(var) => {
                        // an array that is read as a whole has the name of its declaration
                        let name = match kind {
                            IllegalCtxAccessKind::VarArray(_) => {
                                self.db.var_data(*var).declared_name().clone()
                            }
                            _ => var.lookup(self.db.upcast()).name(self.db.upcast()),
                        };
                        let def = var.lookup(self.db.upcast()).ast_ptr(self.db.upcast()).range();
                        let FileSpan { range, file } = self.parse.to_file_span(def, self.sm);
                        res.labels.push(Label {
                            style: LabelStyle::Secondary,
                            file_id: file,
                            range: range.into(),
                            message: format!("help: '{}' was declared here", name),
                        });
                        res.with_message(
                            "constant expressions must not contain variable references".to_owned(),
                        )
                    }
                    IllegalCtxAccessKind::FunctionVar => res.with_message(
                        "constant expressions must not contain variable references".to_owned(),
                    ),
                }
            }
            BodyValidationDiagnostic::ConstSimparam { known, initial, expr, .. } => {
                let FileSpan { range, file } = self.expr_src(expr);
                let (message, label, help) = if initial {
                    (
                        "call to $simparam in an analog initial block is evaluated when the instance is set up",
                        "call to $simparam in an analog initial block",
                        "help: the value is what the simulator gives the set-up of the instance; assign it under @(initial_step) for the value of the analysis",
                    )
                } else {
                    (
                        "call to $simparam in a constant is evaluated before the simulation",
                        "call to $simparam in a constant",
                        "help: the value of paramaeters like \"gmin\' or \"sourceScaleFactor\" may vary between iterations",
                    )
                };

                let mut res =
                    Report::warning().with_message(message.to_owned()).with_labels(vec![Label {
                        style: LabelStyle::Primary,
                        file_id: file,
                        range: range.into(),
                        message: label.to_owned(),
                    }]);

                if !known {
                    res = res.with_notes(vec![help.to_owned()])
                }

                res
            }
            BodyValidationDiagnostic::LaplaceOddRoots { expr, func, len } => {
                let FileSpan { range, file } = self.expr_src(expr);
                let elements = if len == 1 { "element" } else { "elements" };
                Report::error()
                    .with_message(format!(
                        "the roots of '{func:?}' are pairs of a real and an imaginary part, but this vector has {len} {elements}"
                    ))
                    .with_labels(vec![Label {
                        style: LabelStyle::Primary,
                        file_id: file,
                        range: range.into(),
                        message: "odd number of elements".to_owned(),
                    }])
                    .with_notes(vec![
                        "help: write a real root r as r, 0.0 (Verilog-AMS 2023, 4.5.11.1)"
                            .to_owned(),
                    ])
            }
            BodyValidationDiagnostic::LaplaceZeroDenominator { expr, func } => {
                let FileSpan { range, file } = self.expr_src(expr);
                Report::error()
                    .with_message(format!("the denominator of '{func:?}' is zero"))
                    .with_labels(vec![Label {
                        style: LabelStyle::Primary,
                        file_id: file,
                        range: range.into(),
                        message: "no coefficient other than zero".to_owned(),
                    }])
            }
            BodyValidationDiagnostic::UnsupportedFunction { expr, func } => {
                let FileSpan { range, file } = self.expr_src(expr);

                let mut res = Report::error()
                    .with_message(format!(
                        "function '{func:?}' is currently not supported by OpenVAF"
                    ))
                    .with_labels(vec![Label {
                        style: LabelStyle::Primary,
                        file_id: file,
                        range: range.into(),
                        message: "unsupported function".to_owned(),
                    }]);

                res = res.with_notes(vec![
                        "This function is part of the Verilog-A standard but currently not implemented by OpenVAF\nIf this function is important to your application, create an issue:\nhttps://github.com/pascalkuthe/openvaf/issues/new".to_owned(),
                    ]);

                res
            }
            BodyValidationDiagnostic::IncompatibleNatureAccess {
                ref candidates,
                access_nature,
                access_expr,
                ref branch,
            } => {
                let FileSpan { range, file } = self.expr_src(access_expr);
                let access_nature = access_nature.map(|nature| self.db.nature_data(nature));

                let message = if let Some(access_nature) = access_nature {
                    format!("'{}' is not a valid nature for this branch", access_nature.name)
                } else {
                    "illegal access".to_owned()
                };

                let labels = vec![Label {
                    style: LabelStyle::Primary,
                    file_id: file,
                    range: range.into(),
                    message,
                }];

                let help_msg = match candidates {
                    [None, None] => {
                        "help: this branch has a natureless discipline and can't be accessed"
                            .to_owned()
                    }
                    [None, Some((flow, flow_access))] => {
                        format!("help: use '{}' to access '{}' (flow)", flow_access, flow)
                    }
                    [Some((pot, pot_access)), None] => {
                        format!("help: use '{}' to access '{}' (potential)", pot_access, pot)
                    }
                    [Some((pot, pot_access)), Some((flow, flow_access))] => {
                        format!(
                            "help: use '{}' or '{}' to access '{}' (potential) or '{}' (flow)",
                            pot_access, flow_access, pot, flow
                        )
                    }
                };

                let msg = format!("illegal access of branch '{branch}'");

                Report::error().with_labels(labels).with_message(msg).with_notes(vec![help_msg])
            }
            BodyValidationDiagnostic::IllegalNatureAccess { is_pot, access_expr } => {
                let name = if is_pot { "potential" } else { "flow" };
                let src = self.expr_src(access_expr);
                Report::error()
                    .with_labels(vec![Label {
                        style: LabelStyle::Primary,
                        file_id: src.file,
                        range: src.range.into(),
                        message: format!("access of branch without {name}"),
                    }])
                    .with_message(format!("'{name}' access of branch without {name}"))
                    .with_notes(vec![format!("help: this branches nodes have a discipline without the '{name}' attribute")])
            }
            BodyValidationDiagnostic::RecursiveFunction { expr, fun, ref via } => {
                let FileSpan { range, file } = self.expr_src(expr);
                let name = self.db.function_data(fun).name.clone();
                let names: Vec<_> =
                    via.iter().map(|&fun| self.db.function_data(fun).name.clone()).collect();
                // "f calls g, which calls h, which calls f"
                let mut chain = format!("'{name}' calls '{}'", names[0]);
                for called in names[1..].iter().chain([&name]) {
                    chain.push_str(&format!(", which calls '{called}'"));
                }
                Report::error()
                    .with_message(format!("the analog function '{name}' calls itself"))
                    .with_labels(vec![Label {
                        style: LabelStyle::Primary,
                        file_id: file,
                        range: range.into(),
                        message: format!("this call leads back to '{name}'"),
                    }])
                    .with_notes(vec![
                        format!("note: {chain}"),
                        "help: an analog function shall not call itself directly or indirectly (Verilog-AMS 2023, 4.7.3); the compiler puts the statements of a function in the place of every call of it".to_owned(),
                    ])
            }
            BodyValidationDiagnostic::InitReadsFunction { expr, var, fun, ref arg } => {
                let FileSpan { range, file } = self.expr_src(expr);
                let var = self.db.var_data(var);
                let fun = self.db.function_data(fun).name.clone();
                let reads = match arg {
                    Some(arg) => format!("the argument '{arg}'"),
                    None => "the value".to_owned(),
                };
                Report::error()
                    .with_message(format!(
                        "the initial value of variable '{}' reads {reads} of the analog function '{fun}'",
                        var.declared_name()
                    ))
                    .with_labels(vec![Label {
                        style: LabelStyle::Primary,
                        file_id: file,
                        range: range.into(),
                        message: "not a constant".to_owned(),
                    }])
                    .with_notes(vec![
                        "help: the initial value of a variable is a constant expression (Verilog-AMS 2023, Syntax 3-1); assign the variable in the statements of the function".to_owned(),
                    ])
            }
            BodyValidationDiagnostic::IllegalRandom { expr, kind, fun } => {
                let FileSpan { range, file } = self.expr_src(expr);
                let (message, note) = match kind {
                    IllegalRandomKind::RequiresFullSemantics => (
                        "untyped random number generation requires full Verilog-A semantics",
                        "help: compile with -s or use $arandom(seed, \"global\"|\"instance\")",
                    ),
                    IllegalRandomKind::AnalogInitial => (
                        "untyped random number generation is not allowed in the analog initial block",
                        "help: use $arandom(seed, \"global\"|\"instance\")",
                    ),
                    IllegalRandomKind::ParamInit => (
                        "only $arandom and $rdist_* with a constant seed are allowed in parameter initializers",
                        "help: use $arandom(constant) or $arandom(seed, \"global\"|\"instance\")",
                    ),
                    IllegalRandomKind::VarInit => (
                        "only $arandom and $rdist_* with a constant seed are allowed in variable initializers",
                        "help: use $arandom(constant) or $arandom(seed, \"global\"|\"instance\")",
                    ),
                    IllegalRandomKind::NonConstSeed => (
                        "the seed must be an integer variable or a constant expression",
                        "help: constant expressions contain only literals, parameters and operators",
                    ),
                    IllegalRandomKind::InvalidType => (
                        "the type of $arandom must be \"global\" or \"instance\"",
                        "help: use $arandom(seed, \"global\") or $arandom(seed, \"instance\")",
                    ),
                };
                let mut notes = vec![note.to_owned()];
                if let Some(fun) = fun {
                    let name = &self.db.function_data(fun).name;
                    notes.insert(
                        0,
                        format!("note: called function '{name}' generates random numbers"),
                    );
                }
                Report::error()
                    .with_message(message.to_owned())
                    .with_labels(vec![Label {
                        style: LabelStyle::Primary,
                        file_id: file,
                        range: range.into(),
                        message: "not allowed here".to_owned(),
                    }])
                    .with_notes(notes)
            }
            BodyValidationDiagnostic::IncompatibleImplicitBranch { access, node1, node2 } => {
                let node1_ = self.db.node_data(node1);
                let node2_ = self.db.node_data(node2);
                IncompatibleBranchDiagnostic {
                    branch_span: self.expr_src(access),
                    branch_name: format!("({},{})", node1_.name, node2_.name),
                    node1,
                    node2,
                    buses: [None, None],
                }
                .into_report(self.db, self.parse, self.map, self.sm)
            }
            BodyValidationDiagnostic::SameNetTwice(expr, _) => {
                let label = "no branch between two nets".to_owned();
                Report::error()
                    .with_message("an access function with the same net twice".to_owned())
                    .with_labels(Vec::from_iter(self.expr_label(expr, LabelStyle::Primary, label)))
                    .with_notes(vec!["info: \"The operands of an expression shall be unique to define a valid branch.\" (Verilog-AMS 2023, 4.4)".to_owned()])
            }
            BodyValidationDiagnostic::FileTaskInEvent {
                expr, ref task, event, ref via, ..
            } => {
                let event = match event {
                    GlobalEvent::InitialStep => "initial_step",
                    GlobalEvent::FinalStep => "final_step",
                };
                // what is true of every such call: whether an evaluation reaches the call
                // (a condition, an event statement around it) is not looked at
                let mut notes = Vec::new();
                if !via.is_empty() {
                    notes.push(self.chain_note(via, task, "runs"));
                }
                notes.push(
                    "without -s the statement of a global event (initial_step, final_step) \
                     runs in every evaluation that reaches it"
                        .to_owned(),
                );
                notes.push(
                    "help: compile with -s (--hidden-state): the statement then runs only at \
                     its event"
                        .to_owned(),
                );
                let label = if via.is_empty() {
                    "a file task: it calls the simulator in every evaluation that reaches it"
                } else {
                    "this call runs a file task in every evaluation that reaches it"
                };
                let label = label.to_owned();
                Report::warning()
                    .with_message(format!(
                        "without -s '{task}' in the statement of '{event}' is not limited to \
                         that event"
                    ))
                    .with_labels(Vec::from_iter(self.expr_label(expr, LabelStyle::Primary, label)))
                    .with_notes(notes)
            }
            BodyValidationDiagnostic::TrivialBranchAccess { branch, expr, across, .. } => {
                let FileSpan { range, file } = self.expr_src(expr);
                let db = self.db.upcast();
                let mut notes = vec![format!(
                    "help: {} is between the same two nets and has a contribution",
                    branch_description(db, across)
                )];
                if let BranchWrite::Named(across) = across {
                    let name = across.lookup(db).name(db);
                    notes.push(format!("help: the flow of that branch is I({name})"));
                }
                notes.push(
                    "info: \"The branch potential of a flow probe is zero (0).\" (Verilog-AMS \
                     2023, 5.4.2.1)"
                        .to_owned(),
                );
                Report::error()
                    .with_message(
                        "a flow probe is a short across a branch with a contribution".to_owned(),
                    )
                    .with_labels(vec![Label {
                        style: LabelStyle::Primary,
                        file_id: file,
                        range: range.into(),
                        message: format!(
                            "nothing is contributed to {}: it is a flow probe, with a \
                             potential of zero",
                            branch_description(db, branch)
                        ),
                    }])
                    .with_notes(notes)
            }
            BodyValidationDiagnostic::ProbePotentialAndFlow { branch, expr, flow, .. } => {
                let FileSpan { range, file } = self.expr_src(expr);
                let flow = self.expr_src(flow);
                let db = self.db.upcast();
                Report::error()
                    .with_message(
                        "both the potential and the flow of a probe branch are used".to_owned(),
                    )
                    .with_labels(vec![
                        Label {
                            style: LabelStyle::Primary,
                            file_id: file,
                            range: range.into(),
                            message: format!(
                                "the potential of {}, which nothing is contributed to",
                                branch_description(db, branch)
                            ),
                        },
                        Label {
                            style: LabelStyle::Secondary,
                            file_id: flow.file,
                            range: flow.range.into(),
                            message: "its flow is read here: the branch is a flow probe, with \
                                      a potential of zero"
                                .to_owned(),
                        },
                    ])
                    .with_notes(vec![
                        "info: \"Using both the potential and the flow of a probe branch is \
                         illegal.\" (Verilog-AMS 2023, 5.4.2.1)"
                            .to_owned(),
                        "help: a branch with a contribution is a source, and both its potential \
                         and its flow can be used"
                            .to_owned(),
                    ])
            }
            BodyValidationDiagnostic::EventValueNotKept {
                var,
                assign,
                read,
                cause,
                through,
                set_back,
                ..
            } => {
                // an array is named, not its element: the lint is raised once for an array
                let assigned = self.db.var_data(var).declared_name().clone();
                // the variable that does not keep the value: the one that the event
                // assigns, or the one that takes the value over from it
                let name = match through {
                    Some((other, _)) => self.db.var_data(other).declared_name().clone(),
                    None => assigned.clone(),
                };
                let mut labels = Vec::new();
                labels.extend(self.expr_label(
                    assign,
                    LabelStyle::Primary,
                    "assigned here, in the statement of an event".to_owned(),
                ));
                if let Some((_, taken_over)) = through {
                    labels.extend(self.expr_label(
                        taken_over,
                        LabelStyle::Secondary,
                        format!("'{name}' takes the value over here"),
                    ));
                }
                if let Some(set_back) = set_back {
                    labels.extend(self.expr_label(
                        set_back,
                        LabelStyle::Secondary,
                        format!("the statement of another event sets '{name}' back here: it is written for a value that is kept until then"),
                    ));
                }
                let notes = match cause {
                    NotKeptCause::Compact => {
                        labels.extend(self.expr_label(
                            read,
                            LabelStyle::Secondary,
                            format!("read here: without an assignment in front of it in the same evaluation, '{name}' has its initial value"),
                        ));
                        vec![
                            "without -s nothing is kept from one evaluation to the next: the value exists only in the evaluation that runs the statement of the event".to_owned(),
                            format!("help: compile with -s (--hidden-state): '{name}' then keeps its value from one evaluation to the next"),
                        ]
                    }
                    NotKeptCause::CompactGlobal { reset } => {
                        labels.extend(self.expr_label(
                            reset,
                            LabelStyle::Secondary,
                            format!("without -s the statement of a global event runs in every evaluation: '{name}' is assigned again here"),
                        ));
                        labels.extend(self.expr_label(
                            read,
                            LabelStyle::Secondary,
                            format!("read here: '{name}' has the value of that assignment, and nothing that an event assigned in an earlier evaluation"),
                        ));
                        vec![
                            "without -s nothing is kept from one evaluation to the next, and the statement of a global event (initial_step, final_step) runs in every evaluation".to_owned(),
                            format!("help: compile with -s (--hidden-state): the statement of a global event then runs only at its event, and '{name}' keeps its value from one evaluation to the next"),
                        ]
                    }
                };

                let message = if through.is_some() {
                    format!("'{name}' does not keep the value that the statement of an event assigns to '{assigned}'")
                } else {
                    format!("'{name}' does not keep the value that the statement of an event assigns to it")
                };
                Report::warning().with_message(message).with_labels(labels).with_notes(notes)
            }
            BodyValidationDiagnostic::EventValueNotSolved {
                var,
                assign,
                read,
                reset,
                through_operator,
                ..
            } => {
                let name = self.db.var_data(var).declared_name().clone();
                let mut labels = Vec::new();
                labels.extend(self.expr_label(
                    assign,
                    LabelStyle::Primary,
                    "assigned here, in the statement of an event".to_owned(),
                ));
                labels.extend(self.expr_label(
                    reset,
                    LabelStyle::Secondary,
                    format!(
                        "in every evaluation '{name}' is assigned before it is read, as it is here"
                    ),
                ));
                let through = if through_operator {
                    " (without -s transition() and slew() are compiled as their first argument)"
                } else {
                    ""
                };
                labels.extend(self.expr_label(
                    read,
                    LabelStyle::Secondary,
                    format!("this contribution reads the value of the event only in the evaluation that runs the statement{through}"),
                ));

                Report::warning()
                    .with_message(format!(
                        "the value that the statement of an event assigns to '{name}' exists only in the evaluation that runs the statement"
                    ))
                    .with_labels(labels)
                    .with_notes(vec![
                        "a simulator may run the statement of an event in an evaluation of its own, after it has solved the time point (ngspice does): the value then is in no solution; otherwise it is in the solution of that one time point".to_owned(),
                        if self.db.full_semantics() {
                            format!("help: to keep the value, do not assign '{name}' outside of the statements of events; for a pulse, contribute transition() of it")
                        } else {
                            format!("help: to keep the value, do not assign '{name}' outside of the statements of events and compile with -s (--hidden-state); for a pulse, contribute transition() of it and compile with -s")
                        },
                    ])
            }
        }
    }

    fn to_report(&self, root_file: FileId, db: &dyn BaseDB) -> Option<Report> {
        if let Some((lint, lint_src)) = self.lint(root_file, db) {
            let (lvl, is_default) = match lint_src.overwrite {
                Some(lvl) => (lvl, false),
                None => db.lint_lvl(lint, root_file, lint_src.ast),
            };
            let basedb::lints::LintData { name, documentation_id, .. } = db.lint_data(lint);

            let seververity = match lvl {
                basedb::lints::LintLevel::Deny => basedb::diagnostics::Severity::Error,
                basedb::lints::LintLevel::Warn => basedb::diagnostics::Severity::Warning,
                basedb::lints::LintLevel::Allow => return None,
            };

            let mut report = self.build_report(root_file, db);

            if is_default {
                let hint = format!("{} is set to {} by default", name, lvl);
                report.notes.push(hint)
            }

            report.severity = seververity;
            Some(report.with_code(format!("L{:03}", documentation_id)))
        } else {
            Some(self.build_report(root_file, db))
        }
    }
}

pub struct TypeValidationDiagnosticWrapped<'a> {
    pub diag: &'a TypeValidationDiagnostic,
    pub parse: &'a Parse<SourceFile>,
    pub db: &'a dyn HirTyDB,
    pub sm: &'a SourceMap,
    pub map: &'a AstIdMap,
    pub item_tree: &'a ItemTree,
}

impl TypeValidationDiagnosticWrapped<'_> {
    fn build_duplicate_item<Def, Item: Copy>(
        &self,
        info: &DuplicateItem<Item, Def>,
        mut to_loc: impl FnMut(Item) -> TextRange,
    ) -> Vec<Label> {
        let first = self.parse.to_file_span(to_loc(info.first), self.sm);

        let mut labels = vec![Label {
            style: LabelStyle::Secondary,
            file_id: first.file,
            range: first.range.into(),
            message: "first declared here".to_owned(),
        }];
        let subsequent = info.subsequent.iter().map(|item| {
            let loc = self.parse.to_file_span(to_loc(*item), self.sm);
            Label {
                style: LabelStyle::Primary,
                file_id: loc.file,
                range: loc.range.into(),
                message: "redeclared here".to_owned(),
            }
        });

        labels.extend(subsequent);

        labels
    }
}
impl Diagnostic for TypeValidationDiagnosticWrapped<'_> {
    fn build_report(&self, _root_file: basedb::FileId, _db: &dyn basedb::BaseDB) -> Report {
        match *self.diag {
            TypeValidationDiagnostic::PathError { ref err, src } => {
                let src = self.parse.to_file_span(src.range(), self.sm);

                Report::error()
                    .with_labels(vec![Label {
                        style: LabelStyle::Primary,
                        file_id: src.file,
                        range: src.range.into(),
                        message: err.message(),
                    }])
                    .with_message(err.to_string())
            }
            TypeValidationDiagnostic::DuplicateDisciplineAttr(ref info) => {
                let discipline = &self.item_tree[info.src.lookup(self.db.upcast()).id];
                let labels = self.build_duplicate_item(info, |attr| {
                    let id = u32::from(discipline.extra_attrs.start()) + u32::from(attr);
                    let id = DisciplineAttr::lookup(self.item_tree, id.into()).ast_id();
                    self.map.get(id).range()
                });

                let name = self.db.discipline_data(info.src).attrs[info.first].name.clone();

                Report::error().with_labels(labels).with_message(format!(
                    "discipline attribute '{}' was defined multiple times",
                    name
                ))
            }
            TypeValidationDiagnostic::DuplicateNatureAttr(ref info) => {
                let nature = &self.item_tree[info.src.lookup(self.db.upcast()).id];
                let labels = self.build_duplicate_item(info, |attr| {
                    let id = u32::from(nature.attrs.start()) + u32::from(attr);
                    let id = NatureAttr::lookup(self.item_tree, id.into()).ast_id();
                    self.map.get(id).range()
                });

                let name = self.db.nature_data(info.src).attrs[info.first].name.clone();

                Report::error()
                    .with_labels(labels)
                    .with_message(format!("nature attribute '{}' was defined multiple times", name))
            }
            TypeValidationDiagnostic::MultipleDirections(ref info) => {
                let labels = self.build_duplicate_item(info, |id| self.map.get(id).range());
                let name = self.db.node_data(info.src).name.clone();

                Report::error()
                    .with_labels(labels)
                    .with_message(format!("multiple direction declarations for port '{}'", name))
            }
            TypeValidationDiagnostic::MultipleDisciplines(ref info) => {
                let labels = self.build_duplicate_item(info, |id| self.map.get_syntax(id).range());
                let name = self.db.node_data(info.src).name.clone();

                Report::error()
                    .with_labels(labels)
                    .with_message(format!("multiple discipline declarations for net '{}'", name))
            }
            TypeValidationDiagnostic::MultipleGnds(ref info) => {
                let labels = self.build_duplicate_item(info, |id| self.map.get_syntax(id).range());
                let name = self.db.node_data(info.src).name.clone();

                Report::error()
                    .with_labels(labels)
                    .with_message(format!("multiple 'ground' declarations for net '{}'", name))
            }
            TypeValidationDiagnostic::PortWithoutDirection { decl, ref name } => {
                let src = self.parse.to_file_span(self.map.get_syntax(decl).range(), self.sm);

                Report::error()
                    .with_labels(vec![Label {
                        style: LabelStyle::Primary,
                        file_id: src.file,
                        range: src.range.into(),
                        message: format!("'{}' is declared here without direction", name),
                    }])
                    .with_message(format!("no direction declared for port '{}'", name))
                    .with_notes(vec![
                        "if port_without_direction is set to warn/allow the direciton will be set to 'inout'.".to_owned(), 
                        "note: port directions are always required by the language standard.".to_owned()])
            }
            TypeValidationDiagnostic::AliasOfLocalParam { decl, ref alias, ref param } => {
                let src = self.parse.to_file_span(self.map.get_syntax(decl).range(), self.sm);

                Report::error()
                    .with_labels(vec![Label {
                        style: LabelStyle::Primary,
                        file_id: src.file,
                        range: src.range.into(),
                        message: "an alias is a name to set a parameter by".to_owned(),
                    }])
                    .with_message(format!(
                        "'{param}' is a local parameter and cannot have the alias '{alias}'"
                    ))
            }
            TypeValidationDiagnostic::AliasCycle { decl, ref alias } => {
                let src = self.parse.to_file_span(self.map.get_syntax(decl).range(), self.sm);

                Report::error()
                    .with_labels(vec![Label {
                        style: LabelStyle::Primary,
                        file_id: src.file,
                        range: src.range.into(),
                        message: "cyclic alias chain".to_owned(),
                    }])
                    .with_message(format!("alias chain of '{alias}' forms a cycle"))
            }
            TypeValidationDiagnostic::ExpectedPort { node, src, ref bus } => {
                let src = self.parse.to_file_span(self.map.get_syntax(src).range(), self.sm);
                let decl = node.lookup(self.db.upcast()).ast_id(self.db.upcast());
                let decl = self.parse.to_file_span(self.map.get_syntax(decl).range(), self.sm);
                let node = self.db.node_data(node);
                // the branch of a bus (`branch (<w>) pw;`) names the bus
                let name = bus.as_ref().unwrap_or(&node.name);

                Report::error()
                    .with_labels(vec![
                        Label {
                            style: LabelStyle::Primary,
                            file_id: src.file,
                            range: src.range.into(),
                            message: format!("'{}' is not a port", name),
                        },
                        Label {
                            style: LabelStyle::Secondary,
                            file_id: decl.file,
                            range: decl.range.into(),
                            message: format!("info: '{}' was declared here", name),
                        },
                    ])
                    .with_notes(vec![
                        "help: prefix one of the declarations with inout, input or output"
                            .to_owned(),
                    ])
                    .with_message(format!(
                        "expected a port reference but no direction was declared for net '{name}'"
                    ))
            }
            TypeValidationDiagnostic::NodeWithoutDiscipline { decl, ref name } => {
                let src = self.parse.to_file_span(self.map.get_syntax(decl).range(), self.sm);

                Report::error()
                    .with_labels(vec![Label {
                        style: LabelStyle::Primary,
                        file_id: src.file,
                        range: src.range.into(),
                        message: format!("'{name}' is missing a discipline"),
                    }])
                    .with_message(format!("no discipline for net '{name}'"))
                    .with_notes(vec![
                        format!("info: disciplineless nets are digital and therefore not supported in Verilog-A"),
                        format!("help: add a discipline with 'electrical {name}'"),
                    ])
            }
            TypeValidationDiagnostic::IncompatibleBranch { branch, node1, node2 } => {
                // an element of a vector branch has the names of its declaration: that
                // of the vector branch, and those of the buses that are its terminals
                let data = self.db.branch_data(branch);
                let buses = data.elem.as_ref().map_or([None, None], |elem| elem.buses.clone());
                let branch = branch.lookup(self.db.upcast());
                let branch_range = branch.ast_ptr(self.db.upcast()).range();
                let branch_name = data.declared_name().to_string();
                IncompatibleBranchDiagnostic {
                    branch_span: self.parse.to_file_span(branch_range, self.sm),
                    branch_name,
                    node1,
                    node2,
                    buses,
                }
                .into_report(self.db, self.parse, self.map, self.sm)
            }
            TypeValidationDiagnostic::NatureDiscipline { ref kind, src } => {
                let src = self.parse.to_file_span(self.map.get_syntax(src).range(), self.sm);
                let (message, label, notes) = match kind {
                    NatureDisciplineError::Unresolved { err } => {
                        (err.to_string(), err.message(), vec![])
                    }
                    NatureDisciplineError::ParentDeclaredLater { nature, parent } => (
                        format!("parent '{parent}' of nature '{nature}' is declared after '{nature}'"),
                        "parent declared later".to_owned(),
                        vec!["help: a parent nature must be declared before the derived nature"
                            .to_owned()],
                    ),
                    NatureDisciplineError::ParentCycle { nature } => (
                        format!("parent chain of nature '{nature}' forms a cycle"),
                        "cyclic parent chain".to_owned(),
                        vec![],
                    ),
                    NatureDisciplineError::IllegalOverride { attr, owner } => (
                        format!("'{owner}' must not set '{attr}'"),
                        format!("'{attr}' is inherited and can't be overridden"),
                        vec![format!("info: only a base nature can set '{attr}'")],
                    ),
                    NatureDisciplineError::MissingAttr { nature, attr } => (
                        format!("base nature '{nature}' does not set '{attr}'"),
                        format!("missing '{attr}'"),
                        vec!["info: a nature without parent must set units, access and abstol"
                            .to_owned()],
                    ),
                    NatureDisciplineError::UnrelatedDtNature {
                        attr,
                        value,
                        parent,
                        parent_value,
                    } => (
                        format!(
                            "{attr} '{value}' is not related to '{parent_value}' ({attr} of '{parent}')"
                        ),
                        format!("'{value}' does not share a base nature with '{parent_value}'"),
                        vec![],
                    ),
                    NatureDisciplineError::SameAccess { discipline, access } => (
                        format!(
                            "potential and flow nature of discipline '{discipline}' have the same access function '{access}'"
                        ),
                        "same access function as potential".to_owned(),
                        vec![],
                    ),
                    NatureDisciplineError::DiscreteWithNatures { discipline } => (
                        format!("discrete discipline '{discipline}' binds natures"),
                        "discrete domain".to_owned(),
                        vec!["info: only continuous disciplines can bind potential/flow natures"
                            .to_owned()],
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
                    .with_notes(notes)
            }
        }
    }

    fn lint(&self, _root_file: FileId, _db: &dyn BaseDB) -> Option<(Lint, LintSrc)> {
        match *self.diag {
            TypeValidationDiagnostic::PortWithoutDirection { decl, .. } => {
                Some((lints::builtin::port_without_direction, LintSrc::item(decl)))
            }
            _ => None,
        }
    }
}
