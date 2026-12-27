use std::borrow::Cow;
use std::cell::Cell;
use std::mem;
use std::sync::Arc;

use ahash::{AHashMap, AHashSet};
use arena::ArenaMap;
use hir_def::body::Body;
use hir_def::db::HirDefDB;
use hir_def::expr::{CaseCond, Event, Literal};
use hir_def::item_tree::{ModuleItem, MAX_ARRAY_INDEX_LEN};
use hir_def::nameres::diagnostics::PathResolveError;
use hir_def::nameres::{
    ArrayDecl, ArrayElemId, ArrayElems, NatureAccess, ResolvedPath, ScopeDefItem, ScopeDefItemKind,
};
use hir_def::{
    BranchId, BuiltIn, BusDecl, DefWithBodyId, Expr, ExprId, FunctionArgLoc, FunctionId,
    LocalFunctionArgId, Lookup, NatureId, NodeId, ParamId, ParamSysFun, Path, Stmt, StmtId, Type,
    VarId,
};
use stdx::impl_from;
use stdx::iter::zip;
use syntax::ast::{self, BinaryOp, UnaryOp};
use syntax::name::{AsIdent, Name};
use syntax::{TextRange, TextSize};
use typed_index_collections::{TiSlice, TiVec};

use crate::builtin::{
    DDX_FLOW, DDX_POT, DDX_POT_DIFF, DDX_TEMP, LAPALCE_TOL, LAPLACE_NATURE_TOL, LAPLACE_NO_TOL,
    LIMIT_BUILTIN_FUNCTION, LIMIT_USER_FUNCTION, NATURE_ACCESS_BRANCH, NATURE_ACCESS_NODES,
    NATURE_ACCESS_NODE_GND, NATURE_ACCESS_PORT_FLOW, NOISE_TABLE_FILE, NOISE_TABLE_FILE_NAME,
    NOISE_TABLE_INLINE, NOISE_TABLE_INLINE_NAME,
};
use crate::db::{Alias, HirTyDB};
use crate::diagnostics::{ArrayTypeMismatch, SignatureMismatch, TypeMismatch};
use crate::inference::fmt_parser::parse_fmt_spec;
pub use crate::inference::fmt_parser::{
    scan_conversions, ScanConversion, ScanFormatError, MAX_SCAN_WIDTH,
};
use crate::lower::{nets_access, BranchTy, DisciplineAccess, DisciplineTy};
use crate::table_model::{
    NoiseTableError, TableColumn, TableControl, TableDim, TableLayout, TableModel, TableModelError,
    TableSource,
};
use crate::types::{default_return_ty, BuiltinInfo, Signature, SignatureData, Ty, TyRequirement};
use crate::validation::BuiltinWrite;

mod fmt_parser;
pub use fmt_parser::MAX_FMT_FIELD;

/// The conversions of the format of the call `$sscanf(args)`, if the format is a string
/// literal that [`scan_conversions`] reads without an error
pub fn scan_format(body: &Body, args: &[ExprId]) -> Option<Vec<ScanConversion>> {
    let Expr::Literal(Literal::String(ref lit)) = body.exprs[*args.get(1)?] else {
        return None;
    };
    scan_conversions(lit).ok()
}

/// The destinations of the call `$sscanf(args)`: the arguments behind the format, one for
/// each conversion that assigns. The arguments behind them are values that the call
/// ignores. A call whose format is refused has none.
pub fn scan_dsts<'a>(body: &Body, args: &'a [ExprId]) -> &'a [ExprId] {
    let Some(conversions) = scan_format(body, args) else { return &[] };
    let cnt = conversions.iter().filter(|conversion| !conversion.suppressed).count();
    &args[2..(2 + cnt).min(args.len())]
}

#[derive(Debug, Clone, PartialEq, Eq, Copy)]
pub enum ResolvedFun {
    User { func: FunctionId, limit: bool },
    BuiltIn(BuiltIn),
    Param(ParamSysFun),
    InvalidNatureAccess(NatureId),
}

#[derive(Debug, Clone, PartialEq, Eq, Copy)]
pub enum AssignDst {
    Var(VarId),
    /// An element of an array variable whose index is not constant (`x[i] = ...`). The
    /// expression is the left-hand side; `InferenceResult::array_selects` has the array.
    ArrayElem(ExprId),
    FunVar {
        fun: FunctionId,
        arg: Option<LocalFunctionArgId>,
    },
    Flow(BranchWrite),
    Potential(BranchWrite),
}

#[derive(Debug, Clone, PartialEq, Eq, Copy, Hash)]
pub enum BranchWrite {
    Named(BranchId),
    Unnamed { hi: NodeId, lo: Option<NodeId> },
}

impl AssignDst {
    pub fn ty(&self, db: &dyn HirDefDB) -> Type {
        if let AssignDst::Var(var) = *self {
            let var = var.lookup(db);
            let tree = var.item_tree(db);
            tree[var.id].ty.clone()
        } else {
            Type::Real
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct InferenceResult {
    pub expr_types: ArenaMap<Expr, Ty>,
    pub resolved_calls: AHashMap<ExprId, ResolvedFun>,
    pub resolved_signatures: AHashMap<ExprId, Signature>,
    pub assignment_destination: AHashMap<StmtId, AssignDst>,
    /// For `Stmt::Assignment`s with `assignment_kind == AssignOp::IndirectBranch`, the
    /// decomposed `(lhs, rhs)` operands of the required `lhs == rhs` constraint expression.
    pub indirect_branch_constraints: AHashMap<StmtId, (ExprId, ExprId)>,
    pub casts: AHashMap<ExprId, Type>,
    /// For a `laplace_*` `num`/`den` (or `zero`/`pole`) argument that is the bare name of an
    /// array (`coeffs` for `real coeffs[0:n];` or `parameter real coeffs[0:n] = '{...};`)
    /// rather than an array literal: the elements of the array from its left bound to its
    /// right one. See `infere_laplace_array_arg`.
    pub array_refs: AHashMap<ExprId, ArrayElems>,
    /// The elements of arrays that an expression selects with an index that is not
    /// constant (`x[i]`, Verilog-AMS 2023, Syntax 5-7), read or, for an array variable,
    /// assigned. An element with a constant index is the variable or the parameter of
    /// that element like any other.
    pub array_selects: AHashMap<ExprId, ArraySelect>,
    /// The assignments of a whole array (`x = '{a, b, c};`, `x = y;`, Verilog-AMS 2023,
    /// 4.2.14 and 5.7). Such a statement has no entry in `assignment_destination`.
    pub array_assigns: AHashMap<StmtId, ArrayAssign>,
    /// The assignment patterns that a call gives an argument of an analog function that is
    /// an array (`f('{a, b})`, `f('{'{a, b}, '{c, d}})`): their values in the order of the
    /// elements.
    pub array_patterns: AHashMap<ExprId, PatternValues>,
    /// The calls of `$table_model` (Verilog-AMS 2023, 9.21): their inputs, the arrays of
    /// the samples and how each input is looked up.
    pub table_models: AHashMap<ExprId, TableModel>,
    pub diagnostics: Vec<InferenceDiagnostic>,
    /// The body is that of a parameter without a declared type, and its value or its range
    /// reads a parameter that gives it no type: one without a declared type that is
    /// declared at or behind it (the parameter itself, a later one), or one that has none
    /// for this reason. The parameter takes no type from the rest of its value, and
    /// `HirTyDB::param_ty` is the error type.
    pub param_without_type: bool,
}

/// The values of an assignment pattern that stands for a whole array, in the order of the
/// elements of the array. For an array with more than one range the pattern is a pattern
/// of patterns (`'{'{a, b, c}, '{d, e, f}}` for `real x[0:1][0:2];`), and a list can stand
/// several times in each of them (`'{2{'{3{0.0}}}}`).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PatternValues {
    /// The values as they are written, each once: an expression is evaluated once however
    /// often its value is used ("the operands shall be evaluated exactly once", 4.2.13).
    pub vals: Vec<ExprId>,
    /// For each element of the array the place of its value in `vals`.
    pub places: Vec<u32>,
}

impl PatternValues {
    /// Whether a value stands for more than one element: a list that stands several times.
    pub fn repeats(&self) -> bool {
        self.places.len() > self.vals.len()
    }
}

/// Why an assignment pattern is none for an array with a given number of elements in each
/// of its ranges.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PatternShapeError {
    /// The pattern for the range `range` (0 is the first) has `found` values for
    /// `expected` elements.
    Values { range: usize, expected: u32, found: u64 },
    /// A value for an element of the range before `range` is no pattern.
    NoPattern { range: usize, expected: u32 },
    /// A pattern without a value, which was reported.
    Reported,
}

/// `array = '{...};` or `array = other_array;`: every element of `dst` gets the value at
/// its place in the range, from the left bound to the right one, and every value is read
/// before an element changes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArrayAssign {
    /// The elements of the array that is assigned, from its left bound to its right one.
    pub dst: Vec<VarId>,
    pub src: ArrayAssignSrc,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ArrayAssignSrc {
    /// An assignment pattern, which has one value for each element. A value is evaluated
    /// once and converted like one that is assigned to the element
    /// (`InferenceResult::casts`).
    Pattern(PatternValues),
    /// Another array with as many elements of the same type, from its left bound to its
    /// right one. The expression that names it is in `InferenceResult::array_refs` too.
    Array(ArrayElems),
}

/// Why an array is not assigned what stands on the right-hand side (`ArrayAssignMismatch`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ArrayAssignError {
    /// An assignment pattern with another number of values.
    Values { expected: usize, found: u64 },
    /// An assignment pattern for an array with more than one range (`rank`) that is no
    /// pattern of patterns with the numbers of elements of the ranges.
    Pattern { err: PatternShapeError, rank: usize },
    /// An array with another number of elements.
    Len { expected: usize, found: usize },
    /// An array with other numbers of elements in its ranges (as declared: `[0:1][0:2]`),
    /// where one of the two has more than one range.
    Shape { expected: String, found: String },
    /// An array with elements of another type.
    ElemTy { expected: Type, found: Type },
    /// A value that is no array.
    NoArray { name: Name },
}

/// Why an argument of an analog function that is an array does not take what a call gives
/// it (`ArrayArgMismatch`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ArrayArgError {
    /// An assignment pattern with another number of values.
    Values { expected: usize, found: u64 },
    /// An assignment pattern for an array with more than one range (`rank`) that is no
    /// pattern of patterns with the numbers of elements of the ranges.
    Pattern { err: PatternShapeError, rank: usize },
    /// An array with another number of elements.
    Len { expected: usize, found: usize },
    /// An array with other numbers of elements in its ranges (as declared: `[0:1][0:2]`),
    /// where one of the two has more than one range.
    Shape { expected: String, found: String },
    /// An array with elements of another type.
    ElemTy { expected: Type, found: Type },
    /// A value that is no array.
    NoArray,
    /// An assignment pattern with a replication (`'{2{x}}`) for an `output` or `inout`
    /// argument: the function would write two of its elements to the one variable.
    RepeatedOutput,
    /// An array parameter for an `output` or `inout` argument.
    ParamOutput,
}

/// `array[index]` with an index that is only known when the module runs. An array with
/// more than one range has an index for each of them (`x[i][j]`), of which some can be
/// constants (`x[1][j]`): those leave a part of the array, and the others select in it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArraySelect {
    /// The ranges, as declared, of the indices that are known when the module runs.
    pub dims: Vec<(i32, i32)>,
    /// The elements that these indices select from, in the order of the elements of an
    /// array with the ranges `dims` (`hir_def::ArrayDims`): variables, or parameters,
    /// which are read only.
    pub elems: ArrayElems,
    /// The indices that are known when the module runs, one for each of `dims`.
    pub indices: Vec<ExprId>,
}

impl InferenceResult {
    /// The variables that the statement of an event assigns (`@(...) statement`) in `body`:
    /// by an assignment, or as an `output` or `inout` argument of an analog function that
    /// is called there. The statement of every event counts (a monitored event, a named
    /// event, `initial_step`, `final_step`), with all the statements it contains.
    ///
    /// The compiler keeps such a variable from one evaluation to the next with `-s` also
    /// if it is an output variable (`detect_hidden_state` in `sim_back`), and the lint
    /// `event_value_not_kept` follows that. Both ask here.
    pub fn event_assigned_vars(&self, db: &dyn HirDefDB, body: &Body) -> Vec<VarId> {
        fn add(vars: &mut Vec<VarId>, var: VarId) {
            if !vars.contains(&var) {
                vars.push(var);
            }
        }
        let mut vars = Vec::new();
        let assigned_one = |vars: &mut Vec<VarId>, expr: ExprId| {
            // an element that an index selects when the module runs: any element
            if let Some(select) = self.array_selects.get(&expr) {
                for &var in select.elems.vars() {
                    add(vars, var);
                }
            } else if let Some(elems) = self.array_refs.get(&expr) {
                // a whole array, as an output argument that is an array
                for &var in elems.vars() {
                    add(vars, var);
                }
            } else if let Ty::Var(_, var) = self.expr_types[expr] {
                add(vars, var);
            }
        };
        let assigned = |vars: &mut Vec<VarId>, expr: ExprId| match self.array_patterns.get(&expr) {
            // an assignment pattern of variables, as an output argument that is an array
            Some(pattern) => {
                for &val in &pattern.vals {
                    assigned_one(vars, val)
                }
            }
            None => assigned_one(vars, expr),
        };

        let mut stmts: Vec<StmtId> = body
            .stmts
            .iter()
            .filter_map(|stmt| match stmt {
                Stmt::EventControl { body, .. } => Some(*body),
                _ => None,
            })
            .collect();
        let mut exprs = Vec::new();
        while let Some(stmt) = stmts.pop() {
            // a whole array: all of its elements
            if let Some(assign) = self.array_assigns.get(&stmt) {
                for &var in &assign.dst {
                    add(&mut vars, var);
                }
            }
            let stmt = &body.stmts[stmt];
            if let Stmt::Assignment { dst, .. } = *stmt {
                assigned(&mut vars, dst);
            }
            stmt.walk_child_stmts(|child| stmts.push(child));
            stmt.walk_child_exprs(|expr| exprs.push(expr));
            while let Some(expr) = exprs.pop() {
                let call = self.resolved_calls.get(&expr);
                if let (Expr::Call { args, .. }, Some(&ResolvedFun::User { func, .. })) =
                    (&body.exprs[expr], call)
                {
                    let fun = db.function_data(func);
                    for (arg, &expr) in fun.args.iter().zip(args) {
                        if arg.is_output {
                            assigned(&mut vars, expr);
                        }
                    }
                }
                // `$swrite` and `$sformat` assign their first argument, `$sscanf` the
                // destinations of its conversions
                if let (Expr::Call { args, .. }, Some(&ResolvedFun::BuiltIn(builtin))) =
                    (&body.exprs[expr], call)
                {
                    let signature = self.resolved_signatures.get(&expr).copied();
                    match BuiltinWrite::new(builtin, signature) {
                        Some(BuiltinWrite::Text) => {
                            if let Some(&dst) = args.first() {
                                assigned(&mut vars, dst);
                            }
                        }
                        Some(BuiltinWrite::Scan) => {
                            for &dst in scan_dsts(body, args) {
                                assigned(&mut vars, dst);
                            }
                        }
                        Some(BuiltinWrite::Seed) | None => (),
                    }
                }
                body.exprs[expr].walk_child_exprs(|child| exprs.push(child));
            }
        }
        vars
    }

    pub fn infere_body_query(db: &dyn HirTyDB, id: DefWithBodyId) -> Arc<InferenceResult> {
        let body = db.body(id);
        let result = InferenceResult {
            expr_types: ArenaMap::from(vec![Ty::Val(Type::Err); body.exprs.len()]),
            ..Default::default()
        };

        let mut ctx = Ctx {
            result,
            body: &body,
            db,
            whole_array_params: AHashSet::new(),
            refused_uses: AHashSet::new(),
            expr_stmt_ty: None,
            unknown_param: false,
            owner: id,
        };
        ctx.expr_stmt_ty = match id {
            DefWithBodyId::ParamId(param) => match &db.param_data(param).ty {
                Some(ty) => Some(ty.clone()),
                // parameter type is inferred if omitted
                None => {
                    let ty = ctx.infere_expr(body.entry_stmts[0], db.param_exprs(param).default);
                    // a value that gives no type: the range is held against none
                    ctx.unknown_param =
                        ctx.result.param_without_type || ty.as_ref().is_some_and(Ty::is_unknown);
                    ty.filter(|_| !ctx.unknown_param).and_then(|ty| ty.to_value())
                }
            },
            DefWithBodyId::VarId(var) => Some(db.var_data(var).ty.clone()),
            _ => None,
        };

        for stmt in &*body.entry_stmts {
            ctx.infere_stmt(*stmt);
        }

        Arc::new(ctx.result)
    }
}

struct Ctx<'a> {
    result: InferenceResult,
    body: &'a Body,
    db: &'a dyn HirTyDB,
    /// The expressions where the name of an array parameter stands for the array as a
    /// whole: the argument of `$param_given`. Everywhere else the name of an array needs
    /// an index.
    whole_array_params: AHashSet<ExprId>,
    /// The expressions that name a branch whose declaration was refused
    /// ([`Ctx::refused_branch`]): they have no type and no error.
    refused_uses: AHashSet<ExprId>,
    /// A Body that only represent expressions have expr stmts as entry_stmts.
    /// These need to be type checked properly.
    /// For behavioural (anlog body and function) and untype (nature attr)
    /// bodys this is simply none
    expr_stmt_ty: Option<Type>,
    /// The body is that of a parameter without a declared type whose value gives it none
    /// (it reads a parameter that has none, [`Ty::is_unknown`]): nothing is expected of
    /// its value and of its range
    unknown_param: bool,
    owner: DefWithBodyId,
}

impl Ctx<'_> {
    /// Whether the parameter `param`, which the body reads, gives it no type: the body is
    /// that of a parameter without a declared type, and `param` has none either and is
    /// that parameter or one that is declared behind it.
    ///
    /// The value and the range of a parameter read parameters that are declared before it
    /// ("[...] constant numbers and previously defined parameters.", Verilog-AMS 2023,
    /// 3.4): such a read is an error of the declaration
    /// (`BodyValidationDiagnostic::IllegalParamAccess`). The type of `param` is that of
    /// its value, which may read this parameter or one behind itself in turn: asked for
    /// here, the types of a chain of such parameters were asked for one inside the other,
    /// in whichever order the chain was checked, and 20,000 of them filled the stack on
    /// which a source is checked. A ring of such parameters asked for the type of its
    /// first one inside the question for it.
    ///
    /// The parameter that has such a read has no type itself ([`Ctx::param_ty`]): the rest
    /// of its value says nothing of the type that it has once its declaration is right
    /// (`abs(q)` of a real `q` is no integer).
    fn gives_no_type(&self, param: ParamId) -> bool {
        let DefWithBodyId::ParamId(owner) = self.owner else { return false };
        let db = self.db;
        let untyped = |param: ParamId| db.param_data(param).ty.is_none();
        let (declared, read) = (owner.lookup(db.upcast()).id, param.lookup(db.upcast()).id);
        declared <= read && untyped(owner) && untyped(param)
    }

    /// The type of the parameter `param`, which the body reads: the error type where it
    /// gives none ([`Ctx::gives_no_type`]).
    ///
    /// A parameter without a declared type that reads such a parameter has no type itself
    /// ([`InferenceResult::param_without_type`]), and so has each one that reads a
    /// parameter that has none for this reason: whatever the rest of its value is
    /// (`p > 0 ? "a" : "b"`). So every parameter of a ring has the error type, as the
    /// recovery of the cycle gave it to them: one of them reads a later one, and the
    /// others read it through each other.
    fn param_ty(&mut self, param: ParamId) -> Type {
        if self.gives_no_type(param) {
            self.result.param_without_type = true;
            return Type::Err;
        }
        let ty = self.db.param_ty(param);
        if ty == Type::Err && !self.result.param_without_type {
            let db = self.db;
            let untyped = |param: ParamId| db.param_data(param).ty.is_none();
            if let DefWithBodyId::ParamId(owner) = self.owner {
                // the type of `param` was asked for: its body is checked
                if untyped(owner)
                    && untyped(param)
                    && db.inference_result(param.into()).param_without_type
                {
                    self.result.param_without_type = true;
                }
            }
        }
        ty
    }

    pub fn infere_stmt(&mut self, stmt: StmtId) {
        match self.body.stmts[stmt] {
            // the value and the bounds of a parameter that has no type: nothing is expected
            // of them
            Stmt::Expr(expr) if self.unknown_param => {
                self.infere_expr(stmt, expr);
            }
            Stmt::Expr(expr) => {
                // TODO lint for side effect free expressions
                self.infere_assignment(stmt, expr, self.expr_stmt_ty.clone());
            }
            Stmt::Assignment { dst, val, assignment_kind: ast::AssignOp::IndirectBranch } => {
                let dst_ty = self.infere_assignment_dst(stmt, dst, ast::AssignOp::IndirectBranch);
                self.infere_indirect_branch_constraint(stmt, val, dst_ty);
            }
            Stmt::Assignment { dst, val, assignment_kind } => {
                match self.assigned_array(stmt, dst, assignment_kind) {
                    Some(array) => self.infere_array_assignment(stmt, dst, val, array),
                    None => {
                        let dst_ty = self.infere_assignment_dst(stmt, dst, assignment_kind);
                        self.infere_assignment(stmt, val, dst_ty);
                    }
                }
            }
            Stmt::ForLoop { cond, .. } | Stmt::If { cond, .. } | Stmt::WhileLoop { cond, .. } => {
                self.infere_cond(stmt, cond)
            }
            // the count is an integer: a value of another type is converted as if it were
            // assigned to an integer variable (Verilog-AMS 2023, 4.2.1.1)
            Stmt::RepeatLoop { count, .. } => {
                self.infere_assignment(stmt, count, Some(Type::Integer))
            }

            Stmt::EventControl { ref events, .. } => {
                for event in events {
                    match *event {
                        // the call itself has no value: only its arguments do
                        Event::Monitored { kind, call, ref args } => {
                            let (required, all) = (kind.required_args(), kind.num_args());
                            if args.len() < required || args.len() > all {
                                let expected = if args.len() < required { required } else { all };
                                self.result.diagnostics.push(InferenceDiagnostic::ArgCntMismatch {
                                    expected,
                                    found: args.len(),
                                    expr: call,
                                    exact: false,
                                });
                            }
                            // a null argument has no expression
                            for &arg in args.iter().flatten() {
                                if let Some(ty) = self.infere_expr(stmt, arg) {
                                    let req = vec![TyRequirement::Val(Type::Real)];
                                    self.expect::<false>(arg, None, ty, Cow::Owned(req));
                                }
                            }
                        }
                        // a name in an event expression is that of a named event
                        Event::Named { name } => {
                            if let Some(ty) = self.infere_expr(stmt, name) {
                                if !matches!(ty, Ty::NamedEvent(_)) {
                                    self.result
                                        .diagnostics
                                        .push(InferenceDiagnostic::UnsupportedEvent { expr: name })
                                }
                            }
                        }
                        Event::Unsupported { expr } => self
                            .result
                            .diagnostics
                            .push(InferenceDiagnostic::UnsupportedEvent { expr }),
                        _ => (),
                    }
                }
            }

            Stmt::EventTrigger { event } => {
                if let Some(ty) = self.infere_expr(stmt, event) {
                    let req = Cow::Borrowed(&[TyRequirement::NamedEvent][..]);
                    self.expect::<false>(event, None, ty, req);
                }
            }

            Stmt::Case { discr, ref case_arms } => {
                if let Some(ty) = self.infere_expr(stmt, discr) {
                    // the discriminant is compared with the values of the arms: a name that
                    // is not a value (a named event, a net) can not stand here. Of one whose
                    // type is not known nothing is expected of the values of the arms.
                    let unknown = ty.is_unknown();
                    let req = match ty.to_value() {
                        Some(val) => TyRequirement::Val(val),
                        None => {
                            let req = Cow::Borrowed(&[TyRequirement::AnyVal][..]);
                            self.expect::<false>(discr, None, ty, req);
                            TyRequirement::AnyVal
                        }
                    };
                    for case in case_arms {
                        if let CaseCond::Vals(vals) = &case.cond {
                            for val in vals {
                                if let Some(val_ty) = self.infere_expr(stmt, *val) {
                                    if unknown {
                                        continue;
                                    }
                                    self.expect::<false>(
                                        *val,
                                        None,
                                        val_ty,
                                        Cow::Owned(vec![req.clone()]),
                                    );
                                }
                            }
                        }
                    }
                }
            }
            _ => (),
        };

        self.body.stmts[stmt].walk_child_stmts(|stmt| self.infere_stmt(stmt));
    }

    fn infere_assignment(&mut self, stmt: StmtId, val: ExprId, dst_ty: Option<Type>) {
        if let Some(val_ty) = self.infere_expr(stmt, val) {
            if let Some(value_ty) = val_ty.to_value() {
                if let Some(dst_ty) = dst_ty {
                    if dst_ty.is_assignable_to(&value_ty) {
                        if dst_ty != value_ty {
                            self.result.casts.insert(val, dst_ty);
                        }
                    } else {
                        self.result.diagnostics.push(
                            TypeMismatch {
                                expected: Cow::Owned(vec![TyRequirement::Val(dst_ty)]),
                                found_ty: val_ty,
                                expr: val,
                            }
                            .into(),
                        );
                    }
                }
            } else {
                let expected = dst_ty.map_or(TyRequirement::AnyVal, TyRequirement::Val);
                self.result.diagnostics.push(
                    TypeMismatch {
                        expected: Cow::Owned(vec![expected]),
                        found_ty: val_ty,
                        expr: val,
                    }
                    .into(),
                );
            }
        }
    }

    /// The array that the destination of an assignment names as a whole (`x = ...;` for
    /// `real x[0:2];`)
    fn assigned_array(
        &self,
        stmt: StmtId,
        dst: ExprId,
        assignment_kind: ast::AssignOp,
    ) -> Option<ArrayDecl> {
        if assignment_kind != ast::AssignOp::Assign {
            return None;
        }
        match self.body.exprs[dst] {
            Expr::Path { ref path, port: false } => self.find_array(stmt, &path.as_ident()?),
            _ => None,
        }
    }

    /// The values of the assignment pattern `pattern` for an array with `shape` (the
    /// number of elements of each of its ranges), in the order of the elements.
    fn pattern_values(
        &self,
        pattern: ExprId,
        shape: &[u32],
    ) -> Result<PatternValues, PatternShapeError> {
        let mut values = PatternValues::default();
        self.collect_pattern_values(pattern, shape, 0, &mut values)?;
        Ok(values)
    }

    fn collect_pattern_values(
        &self,
        pattern: ExprId,
        shape: &[u32],
        range: usize,
        dst: &mut PatternValues,
    ) -> Result<(), PatternShapeError> {
        let expected = shape[range];
        let (vals, repeat) = match self.body.exprs[pattern] {
            Expr::Array { ref vals, repeat } => (vals, repeat),
            Expr::Missing => return Err(PatternShapeError::Reported),
            _ => return Err(PatternShapeError::NoPattern { range, expected }),
        };
        let found = vals.len() as u64 * u64::from(repeat);
        if found != u64::from(expected) {
            return Err(PatternShapeError::Values { range, expected, found });
        }
        let start = dst.places.len();
        if range + 1 == shape.len() {
            let first = dst.vals.len() as u32;
            dst.vals.extend_from_slice(vals);
            dst.places.extend(first..first + vals.len() as u32);
        } else {
            for &val in vals {
                self.collect_pattern_values(val, shape, range + 1, dst)?;
            }
        }
        // a list that stands several times
        let once = dst.places[start..].to_vec();
        for _ in 1..repeat {
            dst.places.extend_from_slice(&once);
        }
        Ok(())
    }

    /// The values of the assignment pattern `pattern` for an array with `rank` ranges as
    /// they are written, each once: a pattern of patterns down to the last range, whose
    /// values these are.
    fn pattern_leaves(&self, pattern: ExprId, rank: usize) -> Vec<ExprId> {
        fn collect(body: &Body, expr: ExprId, depth: usize, dst: &mut Vec<ExprId>) {
            match body.exprs[expr] {
                Expr::Array { ref vals, .. } if depth > 0 => {
                    for &val in vals {
                        collect(body, val, depth - 1, dst)
                    }
                }
                _ if depth == 0 => dst.push(expr),
                // no pattern where one is expected: the pattern is refused as a whole
                _ => (),
            }
        }
        let mut leaves = Vec::new();
        collect(self.body, pattern, rank, &mut leaves);
        leaves
    }

    /// `array = '{a, b, c};` and `array = other_array;` (Verilog-AMS 2023, 4.2.14 and 5.7).
    /// "Array assignments shall only be done with arrays that are compatible.": "The element
    /// types of source and target shall be equivalent." and "Every dimension of the source
    /// array shall have the same number of elements as the target array." A value of an
    /// assignment pattern is converted like a value that is assigned to the element.
    fn infere_array_assignment(
        &mut self,
        stmt: StmtId,
        dst: ExprId,
        val: ExprId,
        array: ArrayDecl,
    ) {
        let db = self.db;
        // the elements of an array of parameters can have the error type: nothing is said
        // of the type of the elements then
        let mut unknown_elems = false;
        let (dst_elems, elem_ty) = match array.first {
            ArrayElemId::Var(first) => {
                (Some(array.elements(db.upcast())), db.var_data(first).ty.clone())
            }
            // an array parameter is not assigned
            ArrayElemId::Param(first) => {
                self.result.diagnostics.push(InferenceDiagnostic::InvalidAssignDst {
                    e: dst,
                    maybe_different_operand: None,
                    assignment_kind: ast::AssignOp::Assign,
                });
                let elem_ty = db.param_ty(first);
                unknown_elems |= elem_ty == Type::Err;
                (None, elem_ty)
            }
        };
        let len = array.len() as usize;
        let rank = array.dims.rank();
        let mismatch = |err| InferenceDiagnostic::ArrayAssignMismatch { dst, val, err };

        let src = match self.body.exprs[val] {
            Expr::Array { .. } => {
                let pattern = self.pattern_values(val, &array.dims.shape());
                // the values of the pattern, whatever is wrong with their number
                for val in self.pattern_leaves(val, rank) {
                    self.infere_assignment(stmt, val, Some(elem_ty.clone()));
                }
                match pattern {
                    Ok(pattern) => ArrayAssignSrc::Pattern(pattern),
                    Err(PatternShapeError::Reported) => return,
                    Err(PatternShapeError::Values { expected, found, .. }) if rank == 1 => {
                        let err = ArrayAssignError::Values { expected: expected as usize, found };
                        self.result.diagnostics.push(mismatch(err));
                        return;
                    }
                    Err(err) => {
                        let err = ArrayAssignError::Pattern { err, rank };
                        self.result.diagnostics.push(mismatch(err));
                        return;
                    }
                }
            }
            // a pattern without a value, which was reported
            Expr::Missing => return,
            _ => {
                let src = match self.body.exprs[val] {
                    Expr::Path { ref path, port: false } => {
                        path.as_ident().and_then(|name| self.find_array(stmt, &name))
                    }
                    _ => None,
                };
                let Some(src) = src else {
                    // errors of the value itself first
                    self.infere_expr(stmt, val);
                    let name = match self.body.exprs[dst] {
                        Expr::Path { ref path, .. } => path.as_ident(),
                        _ => None,
                    };
                    if let Some(name) = name {
                        self.result.diagnostics.push(mismatch(ArrayAssignError::NoArray { name }));
                    }
                    return;
                };
                let src_ty = match src.first {
                    ArrayElemId::Var(first) => db.var_data(first).ty.clone(),
                    ArrayElemId::Param(first) => {
                        let src_ty = db.param_ty(first);
                        unknown_elems |= src_ty == Type::Err;
                        src_ty
                    }
                };
                if !unknown_elems && !src_ty.is_semantically_equivalent(&elem_ty) {
                    let err = ArrayAssignError::ElemTy { expected: elem_ty, found: src_ty };
                    self.result.diagnostics.push(mismatch(err));
                    return;
                }
                if src.dims.shape() != array.dims.shape() {
                    let err = if rank == 1 && src.dims.rank() == 1 {
                        ArrayAssignError::Len { expected: len, found: src.len() as usize }
                    } else {
                        ArrayAssignError::Shape {
                            expected: array.dims.display(),
                            found: src.dims.display(),
                        }
                    };
                    self.result.diagnostics.push(mismatch(err));
                    return;
                }
                let elems = src.elements(db.upcast());
                self.result.array_refs.insert(val, elems.clone());
                ArrayAssignSrc::Array(elems)
            }
        };
        if let Some(ArrayElems::Vars(dst)) = dst_elems {
            self.result.array_assigns.insert(stmt, ArrayAssign { dst, src });
        }
    }

    /// Type checks the constraint of an indirect branch assignment
    /// (`<dst> : <val>;`). `val` must be a top-level `==` expression; its
    /// two operands are type checked as `Real` (matching `dst_ty`, which is
    /// always `Type::Real` for a valid branch-access destination) and
    /// recorded in `indirect_branch_constraints` for later use by HIR
    /// lowering, instead of being type checked as a single boolean value.
    fn infere_indirect_branch_constraint(
        &mut self,
        stmt: StmtId,
        val: ExprId,
        dst_ty: Option<Type>,
    ) {
        let (lhs, rhs) = match self.body.exprs[val] {
            Expr::BinaryOp { lhs, rhs, op: Some(BinaryOp::EqualityTest) } => (lhs, rhs),
            // an expression that is missing was reported where it is missing (`V(a) : ;` and
            // `V(a) : ();` by the parser)
            Expr::Missing => return,
            _ => {
                self.result
                    .diagnostics
                    .push(InferenceDiagnostic::IndirectAssignRequiresEquality { e: val });
                return;
            }
        };

        for operand in [lhs, rhs] {
            if let Some(operand_ty) = self.infere_expr(stmt, operand) {
                if let Some(value_ty) = operand_ty.to_value() {
                    if let Some(dst_ty) = dst_ty.clone() {
                        if dst_ty.is_assignable_to(&value_ty) {
                            if dst_ty != value_ty {
                                self.result.casts.insert(operand, dst_ty);
                            }
                        } else {
                            self.result.diagnostics.push(
                                TypeMismatch {
                                    expected: Cow::Owned(vec![TyRequirement::Val(dst_ty)]),
                                    found_ty: operand_ty,
                                    expr: operand,
                                }
                                .into(),
                            );
                        }
                    }
                } else {
                    let expected = dst_ty.clone().map_or(TyRequirement::AnyVal, TyRequirement::Val);
                    self.result.diagnostics.push(
                        TypeMismatch {
                            expected: Cow::Owned(vec![expected]),
                            found_ty: operand_ty,
                            expr: operand,
                        }
                        .into(),
                    );
                }
            }
        }

        self.result.indirect_branch_constraints.insert(stmt, (lhs, rhs));
    }

    pub fn infere_assignment_dst(
        &mut self,
        stmt: StmtId,
        expr: ExprId,
        assignment_kind: ast::AssignOp,
    ) -> Option<Type> {
        let e = self.infere_expr(stmt, expr);

        let (dst, ty) = match e? {
            Ty::Var(ty, var) => (AssignDst::Var(var), ty),
            Ty::VarElem(ty) => (AssignDst::ArrayElem(expr), ty),
            Ty::FunctionVar { fun, ty, arg } => (AssignDst::FunVar { fun, arg }, ty),
            Ty::Val(Type::Real)
                if matches!(
                    self.result.resolved_calls.get(&expr),
                    Some(ResolvedFun::BuiltIn(BuiltIn::potential | BuiltIn::flow))
                ) =>
            {
                let mut args = Vec::new();
                self.body.exprs[expr].walk_child_exprs(|e| args.push(&self.result.expr_types[e]));
                let kind = match *self.result.resolved_signatures.get(&expr)? {
                    NATURE_ACCESS_BRANCH => {
                        let branch = args[0].unwrap_branch();
                        // a port branch that is declared (`branch (<a>) pa;`) is the flow
                        // into a port as well
                        let port_branch = self.db.branch_info(branch).map_or(false, |info| {
                            matches!(info.kind, crate::lower::BranchKind::PortFlow(_))
                        });
                        if port_branch {
                            self.result.diagnostics.push(InferenceDiagnostic::PortFlowDst {
                                e: expr,
                                assignment_kind,
                            });
                            return None;
                        }
                        BranchWrite::Named(branch)
                    }
                    NATURE_ACCESS_NODES => BranchWrite::Unnamed {
                        hi: args[0].unwrap_node(),
                        lo: Some(args[1].unwrap_node()),
                    },

                    NATURE_ACCESS_NODE_GND => {
                        BranchWrite::Unnamed { hi: args[0].unwrap_node(), lo: None }
                    }

                    NATURE_ACCESS_PORT_FLOW => {
                        self.result
                            .diagnostics
                            .push(InferenceDiagnostic::PortFlowDst { e: expr, assignment_kind });
                        return None;
                    }
                    _ => unreachable!(),
                };

                let dst = match self.result.resolved_calls[&expr] {
                    ResolvedFun::BuiltIn(BuiltIn::potential) => AssignDst::Potential(kind),
                    ResolvedFun::BuiltIn(BuiltIn::flow) => AssignDst::Flow(kind),
                    _ => unreachable!(),
                };
                (dst, Type::Real)
            }
            _ => {
                // the access of a branch whose declaration was refused: that is the error,
                // as is what the syntax check has said of an argument that is none
                // (`I($root)`)
                let mut refused = false;
                self.body.exprs[expr].walk_child_exprs(|arg| {
                    refused |= self.refused_uses.contains(&arg)
                        || matches!(self.body.exprs[arg], Expr::Missing)
                });
                if !refused {
                    self.result.diagnostics.push(InferenceDiagnostic::InvalidAssignDst {
                        e: expr,
                        maybe_different_operand: None,
                        assignment_kind,
                    });
                }
                return None;
            }
        };

        // check that the correct operator is used
        match (&dst, assignment_kind) {
            (
                AssignDst::Var(_) | AssignDst::ArrayElem(_) | AssignDst::FunVar { .. },
                ast::AssignOp::Contribute | ast::AssignOp::IndirectBranch,
            ) => {
                self.result.diagnostics.push(InferenceDiagnostic::InvalidAssignDst {
                    e: expr,
                    maybe_different_operand: Some(ast::AssignOp::Assign),
                    assignment_kind,
                });
            }
            (AssignDst::Flow(_) | AssignDst::Potential(_), ast::AssignOp::Assign) => {
                self.result.diagnostics.push(InferenceDiagnostic::InvalidAssignDst {
                    e: expr,
                    maybe_different_operand: Some(ast::AssignOp::Contribute),
                    assignment_kind,
                });
            }
            _ => {
                self.result.assignment_destination.insert(stmt, dst);
            }
        }
        Some(ty)
    }

    fn infere_cond(&mut self, stmt: StmtId, expr: ExprId) {
        if let Some(ty) = self.infere_expr(stmt, expr) {
            self.expect::<false>(expr, None, ty, Cow::Borrowed(&[TyRequirement::Condition]));
        }
    }

    fn infere_expr(&mut self, stmt: StmtId, expr: ExprId) -> Option<Ty> {
        let ty = match self.body.exprs[expr] {
            Expr::Missing => return None,
            Expr::Path { ref path, port: true } => {
                // a bus port has the flow into each of its bits: `<a[1]>`
                if let Some(name) = path.as_ident().filter(|name| self.find_bus(name).is_some()) {
                    self.result.diagnostics.push(InferenceDiagnostic::BareBusReference {
                        expr,
                        name,
                        ranges: 1,
                    });
                    return None;
                }
                if let Some(name) = self.bare_vector_branch(stmt, path) {
                    self.result
                        .diagnostics
                        .push(InferenceDiagnostic::BareVectorBranchReference { expr, name });
                    return None;
                }
                let port = self.resolve_item_path(stmt, expr, path)?;
                Ty::PortFlow(port)
            }

            Expr::Path { ref path, port: false } => {
                if self.refused_branch(stmt, path) {
                    self.refused_uses.insert(expr);
                    return None;
                }
                if let Some(name) = path.as_ident() {
                    let array = self.find_array(stmt, &name);
                    if let Some(ArrayDecl { first: ArrayElemId::Param(first), .. }) = array {
                        // an array parameter is given or not as a whole: for `$param_given`
                        // it is its first element, all of them are set at once
                        if self.whole_array_params.contains(&expr) {
                            let ty = Ty::Param(self.param_ty(first), first);
                            self.result.expr_types[expr] = ty.clone();
                            return Some(ty);
                        }
                    }
                    if self.find_bus(&name).is_some() || array.is_some() {
                        let ranges = array.map_or(1, |array| array.dims.rank());
                        self.result.diagnostics.push(InferenceDiagnostic::BareBusReference {
                            expr,
                            name,
                            ranges,
                        });
                        return None;
                    }
                }
                if let Some(name) = self.bare_vector_branch(stmt, path) {
                    self.result
                        .diagnostics
                        .push(InferenceDiagnostic::BareVectorBranchReference { expr, name });
                    return None;
                }
                match self.resolve_path(stmt, expr, path)? {
                    ScopeDefItem::BlockId(_)
                    | ScopeDefItem::ModuleId(_)
                    | ScopeDefItem::InstantiationId(_) => Ty::Scope,
                    ScopeDefItem::NatureId(nature) => Ty::Nature(nature),
                    ScopeDefItem::DisciplineId(discipline) => Ty::Discipline(discipline),
                    ScopeDefItem::NodeId(node) => Ty::Node(node),
                    ScopeDefItem::VarId(var) => Ty::Var(self.db.var_data(var).ty.clone(), var),
                    ScopeDefItem::ParamId(param) => Ty::Param(self.param_ty(param), param),
                    ScopeDefItem::AliasParamId(param) => match self.db.resolve_alias(param)? {
                        Alias::Cycel => return None,
                        Alias::Param(param) => Ty::Param(self.param_ty(param), param),
                        Alias::ParamSysFun(param) => {
                            self.result.resolved_calls.insert(expr, ResolvedFun::Param(param));
                            Ty::Val(Type::Real)
                        }
                    },
                    ScopeDefItem::BranchId(branch) => Ty::Branch(branch),
                    ScopeDefItem::BuiltIn(_) | ScopeDefItem::NatureAccess(_) => Ty::BuiltInFunction,

                    ScopeDefItem::FunctionId(fun) => Ty::UserFunction(fun),
                    ScopeDefItem::FunctionReturn(fun) => Ty::FunctionVar {
                        fun,
                        ty: self.db.function_data(fun).return_ty.clone(),
                        arg: None,
                    },
                    ScopeDefItem::FunctionArgId(arg) => {
                        let FunctionArgLoc { fun, id } = arg.lookup(self.db.upcast());
                        Ty::FunctionVar {
                            fun,
                            ty: self.db.function_data(fun).args[id].ty.clone(),
                            arg: Some(id),
                        }
                    }
                    ScopeDefItem::NatureAttrId(attr) => {
                        Ty::NatureAttr(self.db.nature_attr_ty(attr)?, attr)
                    }
                    ScopeDefItem::ParamSysFun(_) => Ty::Val(Type::Real),
                    ScopeDefItem::NamedEventId(event) => Ty::NamedEvent(event),
                    // Never the case: where the body is lowered a genvar is replaced by
                    // its value or reported, and no name of one is left.
                    item @ ScopeDefItem::GenvarId(_) => {
                        let err = PathResolveError::ExpectedItemKind {
                            name: path.segments.last()?.clone(),
                            expected: "a value",
                            found: ResolvedPath::ScopeDefItem(item),
                        };
                        self.result
                            .diagnostics
                            .push(InferenceDiagnostic::PathResolveError { err, expr });
                        return None;
                    }
                }
            }

            Expr::BitSelect { ref base, ref indices, port: false } => {
                self.infere_bit_select(stmt, expr, base, indices)?
            }

            // The flow into a bit of a bus port, `<a[1]>` ("port_identifier [
            // constant_expression ]", Verilog-AMS 2023, Syntax 5-3). The bit is found as any
            // bit of a bus is, and whether it is a port is checked as for the flow into a
            // port. An element of an array is no net.
            Expr::BitSelect { ref base, ref indices, port: true } => {
                let array = match base.as_ident() {
                    Some(name) if self.find_bus(&name).is_none() => {
                        self.find_array(stmt, &name).map(|array| (name, array))
                    }
                    _ => None,
                };
                if let Some((name, array)) = array {
                    for &index in indices {
                        self.infere_expr(stmt, index);
                    }
                    let err = PathResolveError::ExpectedItemKind {
                        name,
                        expected: <NodeId as ScopeDefItemKind>::NAME,
                        found: ResolvedPath::ScopeDefItem(array.first.into()),
                    };
                    self.result
                        .diagnostics
                        .push(InferenceDiagnostic::PathResolveError { err, expr });
                    return None;
                }
                match self.infere_bit_select(stmt, expr, base, indices)? {
                    Ty::Node(node) => Ty::PortFlow(node),
                    // an element of a vector branch is a branch, and no net as any other one
                    Ty::Branch(branch) => {
                        let err = PathResolveError::ExpectedItemKind {
                            name: self.db.branch_data(branch).name.clone(),
                            expected: <NodeId as ScopeDefItemKind>::NAME,
                            found: ResolvedPath::ScopeDefItem(branch.into()),
                        };
                        self.result
                            .diagnostics
                            .push(InferenceDiagnostic::PathResolveError { err, expr });
                        return None;
                    }
                    _ => {
                        self.result
                            .diagnostics
                            .push(InferenceDiagnostic::InvalidBusReference { expr });
                        return None;
                    }
                }
            }

            Expr::BinaryOp { op: None, lhs, rhs } => {
                self.infere_expr(stmt, lhs);
                self.infere_expr(stmt, rhs);
                return None;
            }

            Expr::BinaryOp { lhs, rhs, op: Some(op) } => {
                self.infere_bin_op(stmt, expr, lhs, rhs, op)?
            }

            Expr::UnaryOp { expr: arg, op: UnaryOp::Identity } => self.infere_expr(stmt, arg)?,
            Expr::UnaryOp { expr: arg, op: UnaryOp::Neg } => {
                let ty = self.infere_expr(stmt, arg)?;
                // the type is that of the operand, which is not known
                if ty.is_unknown() {
                    self.result.expr_types[expr] = Ty::Val(Type::Err);
                    return Some(Ty::Val(Type::Err));
                }
                let variant = self.expect::<false>(
                    arg,
                    Some(expr),
                    ty,
                    Cow::Borrowed(&[
                        TyRequirement::Val(Type::Integer),
                        TyRequirement::Val(Type::Real),
                    ]),
                )?;
                let ty = match variant {
                    0 => Type::Integer,
                    1 => Type::Real,
                    _ => unreachable!(),
                };
                Ty::Val(ty)
            }

            Expr::UnaryOp { expr: arg, op: UnaryOp::BitNegate } => {
                let ty = self.infere_expr(stmt, arg)?;
                // TODO bool
                self.expect::<false>(
                    arg,
                    Some(expr),
                    ty,
                    Cow::Borrowed(&[TyRequirement::Val(Type::Integer)]),
                );
                Ty::Val(Type::Integer)
            }

            Expr::UnaryOp { expr: arg, op: UnaryOp::Not } => {
                let ty = self.infere_expr(stmt, arg)?;
                self.expect::<false>(
                    arg,
                    Some(expr),
                    ty,
                    Cow::Borrowed(&[TyRequirement::Condition]),
                );
                Ty::Val(Type::Bool)
            }

            Expr::Select { cond, then_val, else_val } => {
                self.infere_cond(stmt, cond);
                self.resolve_function_args(
                    stmt,
                    expr,
                    &[then_val, else_val],
                    Cow::Borrowed(TiSlice::from_ref(SignatureData::SELECT)),
                    None,
                )
                .0?
            }

            Expr::Call { ref fun, ref args } => {
                self.infere_fun_call(stmt, expr, fun.as_ref()?, args)?
            }
            Expr::Array { ref vals, repeat } if vals.is_empty() || repeat == 0 => {
                Ty::Val(Type::EmptyArray)
            }
            Expr::Array { ref vals, repeat } => self.infere_array(stmt, vals, repeat)?,
            Expr::Literal(Literal::Float(_)) => Ty::Literal(Type::Real),
            Expr::Literal(Literal::Int(_)) => Ty::Literal(Type::Integer),
            // +/- inf can only appear in param bounds.
            // This is checked during ast validation and when it appears it is always correct
            Expr::Literal(Literal::Inf) => {
                if let Some(ty) = &self.expr_stmt_ty {
                    self.result.expr_types[expr] = Ty::Val(ty.clone());
                }
                return None;
            }
            Expr::Literal(Literal::String(_)) => Ty::Literal(Type::String),
        };

        self.result.expr_types[expr] = ty.clone();

        Some(ty)
    }

    fn infere_fun_call(
        &mut self,
        stmt: StmtId,
        expr: ExprId,
        fun: &Path,
        args: &[ExprId],
    ) -> Option<Ty> {
        let def = self.resolve_path(stmt, expr, fun)?;
        match def {
            ScopeDefItem::NatureAccess(access) => {
                self.infere_nature_access(stmt, expr, access, args);
                Some(Ty::Val(Type::Real))
            }
            ScopeDefItem::FunctionId(fun) => self.infere_user_fun_call(stmt, expr, fun, args),
            ScopeDefItem::BuiltIn(builtin) => {
                self.result.resolved_calls.insert(expr, ResolvedFun::BuiltIn(builtin));
                self.infere_builtin(stmt, expr, builtin, args).0
            }
            ScopeDefItem::ParamSysFun(param) => {
                self.result.resolved_calls.insert(expr, ResolvedFun::Param(param));
                if !args.is_empty() {
                    let err = InferenceDiagnostic::ArgCntMismatch {
                        expected: 0,
                        found: args.len(),
                        expr,
                        exact: true,
                    };
                    self.result.diagnostics.push(err);
                }
                Some(Ty::Val(Type::Real))
            }
            found => {
                self.result.diagnostics.push(InferenceDiagnostic::PathResolveError {
                    err: PathResolveError::ExpectedItemKind {
                        expected: "a function",
                        found: ResolvedPath::ScopeDefItem(found),
                        name: fun.segments.last().unwrap().to_owned(),
                    },
                    expr,
                });
                None
            }
        }
    }

    fn infere_user_fun_call(
        &mut self,
        stmt: StmtId,
        expr: ExprId,
        func: FunctionId,
        args: &[ExprId],
    ) -> Option<Ty> {
        self.result.resolved_calls.insert(expr, ResolvedFun::User { func, limit: false });
        let fun_info = self.db.function_data(func);
        if fun_info.args.len() != args.len() {
            self.result.diagnostics.push(InferenceDiagnostic::ArgCntMismatch {
                expected: fun_info.args.len(),
                found: args.len(),
                expr,
                exact: true,
            });
            return Some(Ty::Val(fun_info.return_ty.clone()));
        }

        // An argument that is an array takes an array; the others are checked together
        // against the types of their declarations.
        let mut values = Vec::with_capacity(args.len());
        let mut signature = Vec::with_capacity(args.len());
        for ((id, arg), &val) in zip(fun_info.args.iter_enumerated(), args) {
            if let Some(array) = fun_info.arg_array(self.db.upcast(), func, id) {
                self.infere_array_arg(stmt, val, func, id, array);
                continue;
            }
            values.push(val);
            signature.push(if arg.is_output {
                // Output arguments must be variables
                TyRequirement::Var(arg.ty.clone())
            } else {
                // the value is assigned to the input: a real is rounded for an integer
                TyRequirement::Assigned(arg.ty.clone())
            });
        }
        let args = &values;

        self.resolve_function_args(
            stmt,
            expr,
            args,
            Cow::Owned(TiVec::from(vec![SignatureData {
                args: Cow::Owned(signature),
                return_ty: fun_info.return_ty.clone(),
            }])),
            Some(func),
        )
        .0
    }

    /// `val` for the argument `arg` of `func`, which is the array `array` of variables of
    /// the function (Verilog-AMS 2023, 4.7.1: "inout [0:1]a; input [0:1]b; real a[0:1],
    /// b[0:1];"). It takes an array with as many elements, as the assignment of a whole
    /// array does (`infere_array_assignment`): the name of an array with elements of its
    /// type, or an assignment pattern, whose values are converted one by one. "If the
    /// output argument is defined as an array then the argument passed into the function
    /// must be an analog variable or an array assignment pattern of analog variables of
    /// equivalent size." (4.7.2.3), and the same holds for an `inout` argument (4.7.2.4).
    ///
    /// The name of an array is recorded in `InferenceResult::array_refs`.
    fn infere_array_arg(
        &mut self,
        stmt: StmtId,
        val: ExprId,
        func: FunctionId,
        arg: LocalFunctionArgId,
        array: ArrayDecl,
    ) {
        let db = self.db;
        let fun_info = db.function_data(func);
        let (elem_ty, is_output) = (fun_info.args[arg].ty.clone(), fun_info.args[arg].is_output);
        let len = array.len() as usize;
        let rank = array.dims.rank();
        let mismatch = |err| InferenceDiagnostic::ArrayArgMismatch { val, func, arg, err };

        match self.body.exprs[val] {
            Expr::Array { .. } => {
                let pattern = self.pattern_values(val, &array.dims.shape());
                for elem in self.pattern_leaves(val, rank) {
                    if is_output {
                        // a variable of the type of the elements: what the function leaves
                        // in the element is written to it
                        if let Some(ty) = self.infere_expr(stmt, elem) {
                            let req = vec![TyRequirement::Var(elem_ty.clone())];
                            self.expect::<false>(elem, None, ty, Cow::Owned(req));
                        }
                    } else {
                        self.infere_assignment(stmt, elem, Some(elem_ty.clone()));
                    }
                }
                match pattern {
                    Ok(pattern) if is_output && pattern.repeats() => {
                        self.result.diagnostics.push(mismatch(ArrayArgError::RepeatedOutput));
                    }
                    Ok(pattern) => {
                        self.result.array_patterns.insert(val, pattern);
                    }
                    Err(PatternShapeError::Reported) => (),
                    Err(PatternShapeError::Values { expected, found, .. }) if rank == 1 => {
                        let err = ArrayArgError::Values { expected: expected as usize, found };
                        self.result.diagnostics.push(mismatch(err));
                    }
                    Err(err) => {
                        self.result
                            .diagnostics
                            .push(mismatch(ArrayArgError::Pattern { err, rank }));
                    }
                }
            }
            // a pattern without a value, which was reported
            Expr::Missing => (),
            _ => {
                let src = match self.body.exprs[val] {
                    Expr::Path { ref path, port: false } => {
                        path.as_ident().and_then(|name| self.find_array(stmt, &name))
                    }
                    _ => None,
                };
                let Some(src) = src else {
                    // errors of the value itself first
                    self.infere_expr(stmt, val);
                    self.result.diagnostics.push(mismatch(ArrayArgError::NoArray));
                    return;
                };
                // the elements of an array of parameters that have the error type are read
                // with the error of their declaration: nothing is said of their type
                let (src_ty, unknown_elems) = match src.first {
                    ArrayElemId::Var(first) => (db.var_data(first).ty.clone(), false),
                    ArrayElemId::Param(first) => {
                        let src_ty = self.param_ty(first);
                        let unknown = src_ty == Type::Err;
                        (src_ty, unknown)
                    }
                };
                if !unknown_elems && !src_ty.is_semantically_equivalent(&elem_ty) {
                    let err = ArrayArgError::ElemTy { expected: elem_ty, found: src_ty };
                    self.result.diagnostics.push(mismatch(err));
                    return;
                }
                if src.dims.shape() != array.dims.shape() {
                    let err = if rank == 1 && src.dims.rank() == 1 {
                        ArrayArgError::Len { expected: len, found: src.len() as usize }
                    } else {
                        ArrayArgError::Shape {
                            expected: array.dims.display(),
                            found: src.dims.display(),
                        }
                    };
                    self.result.diagnostics.push(mismatch(err));
                    return;
                }
                if is_output && matches!(src.first, ArrayElemId::Param(_)) {
                    self.result.diagnostics.push(mismatch(ArrayArgError::ParamOutput));
                    return;
                }
                self.result.array_refs.insert(val, src.elements(db.upcast()));
            }
        }
    }

    fn infere_nature_access(
        &mut self,
        stmt: StmtId,
        expr: ExprId,
        access: NatureAccess,
        args: &[ExprId],
    ) {
        // resolve as flow first because we don't yet know if this is a flow or pot access
        // This choice is arbitrary (but must be consistent with the code below
        if !self.infere_builtin(stmt, expr, BuiltIn::flow, args).1 {
            return;
        }

        let nature = access.0.lookup(self.db.upcast()).nature;
        // Now that we know that the arguments are valid actually resolve whether this is flow or
        // pot access
        let access = self.infere_access_kind(nature, expr, args);

        // update resolved_calls in case this is actually a pot and not a flow access
        match access {
            Some(DisciplineAccess::Potential) => {
                self.result.resolved_calls.insert(expr, ResolvedFun::BuiltIn(BuiltIn::potential));
            }

            Some(DisciplineAccess::Flow) => {
                self.result.resolved_calls.insert(expr, ResolvedFun::BuiltIn(BuiltIn::flow));
            }

            None => {
                self.result.resolved_calls.insert(expr, ResolvedFun::InvalidNatureAccess(nature));
            }
        }
    }

    fn infere_access_kind(
        &self,
        nature: NatureId,
        expr: ExprId,
        args: &[ExprId],
    ) -> Option<DisciplineAccess> {
        let signature = self.result.resolved_signatures.get(&expr);
        let nets = match *signature? {
            NATURE_ACCESS_BRANCH => {
                let branch = self.result.expr_types[args[0]].unwrap_branch();
                self.db.branch_info(branch)?.kind.nets()
            }
            NATURE_ACCESS_NODES => vec![
                self.result.expr_types[args[0]].unwrap_node(),
                self.result.expr_types[args[1]].unwrap_node(),
            ],
            NATURE_ACCESS_NODE_GND => vec![self.result.expr_types[args[0]].unwrap_node()],
            NATURE_ACCESS_PORT_FLOW => vec![self.result.expr_types[args[0]].unwrap_port_flow()],
            var => unreachable!("{:?}", var),
        };
        nets_access(self.db, &nets, nature)
    }

    fn infere_builtin(
        &mut self,
        stmt: StmtId,
        expr: ExprId,
        builtin: BuiltIn,
        args: &[ExprId],
    ) -> (Option<Ty>, bool) {
        let info: BuiltinInfo = builtin.into();

        let exact = Some(info.min_args) == info.max_args;
        if args.len() < info.min_args {
            let err = InferenceDiagnostic::ArgCntMismatch {
                expected: info.min_args,
                found: args.len(),
                expr,
                exact,
            };
            self.result.diagnostics.push(err);
            return (default_return_ty(info.signatures), false);
        }

        if let Some(max_args) = info.max_args.filter(|&max_args| max_args < args.len()) {
            self.result.diagnostics.push(InferenceDiagnostic::ArgCntMismatch {
                expected: max_args,
                found: args.len(),
                expr,
                exact,
            });
            return (default_return_ty(info.signatures), false);
        }

        let mut infere_args = args;
        let signatures = match builtin {
            BuiltIn::ddx => {
                self.infere_ddx(stmt, expr, args[0], args[1]);
                return (Some(Ty::Val(Type::Real)), true);
            }

            BuiltIn::laplace_nd
            | BuiltIn::laplace_np
            | BuiltIn::laplace_zd
            | BuiltIn::laplace_zp => {
                return self.infere_laplace(stmt, expr, args);
            }

            BuiltIn::table_model => return self.infere_table_model(stmt, expr, args),

            BuiltIn::noise_table | BuiltIn::noise_table_log => {
                let log = builtin == BuiltIn::noise_table_log;
                return self.infere_noise_table(stmt, expr, log, args);
            }

            BuiltIn::limit => {
                if args.len() >= 2 {
                    infere_args = &args[0..2];
                }
                Cow::Borrowed(TiSlice::from_ref(info.signatures))
            }

            BuiltIn::param_given | BuiltIn::port_connected => {
                if builtin == BuiltIn::param_given {
                    self.whole_array_params.insert(args[0]);
                }
                // "The behavioral code of a module can depend on the way in which it was
                // instantiated." (Verilog-AMS 2023, 9.19): the argument is a parameter or
                // a port of the module, and none of an instance of it
                let body = self.body;
                let path = match &body.exprs[args[0]] {
                    Expr::Path { path, .. } => Some(path),
                    Expr::BitSelect { base, .. } => Some(base),
                    _ => None,
                };
                let instance = path.filter(|path| path.segments.len() > 1).and_then(|path| {
                    body.stmt_scopes[stmt].instance_of_path(self.db.upcast(), path)
                });
                if let Some(instance) = instance {
                    let function = match builtin {
                        BuiltIn::param_given => "$param_given",
                        _ => "$port_connected",
                    };
                    let err = PathResolveError::DetectionOfInstance { function, instance };
                    self.result
                        .diagnostics
                        .push(InferenceDiagnostic::PathResolveError { err, expr: args[0] });
                }
                Cow::Borrowed(TiSlice::from_ref(info.signatures))
            }

            // every name of the list of analysis() is a string
            BuiltIn::analysis => {
                let mut signatures = Vec::from(info.signatures);
                for sig in &mut signatures {
                    sig.args.to_mut().resize(args.len(), TyRequirement::Val(Type::String))
                }
                Cow::Owned(TiVec::from(signatures))
            }

            _ if info.max_args.is_none() => {
                let mut signatures = Vec::from(info.signatures);
                for sig in &mut signatures {
                    sig.args.to_mut().resize(args.len(), TyRequirement::AnyVal)
                }
                Cow::Owned(TiVec::from(signatures))
            }
            _ => Cow::Borrowed(TiSlice::from_ref(info.signatures)),
        };

        debug_assert_ne!(&signatures.raw, &[]);

        let (ty, valid) = if let (Some(ty), valid) =
            self.resolve_function_args(stmt, expr, infere_args, signatures, None)
        {
            (ty, valid)
        } else {
            return (default_return_ty(info.signatures), false);
        };

        match builtin {
            BuiltIn::limit => self.infere_limit(stmt, expr, args),
            BuiltIn::write
            | BuiltIn::display
            | BuiltIn::strobe
            | BuiltIn::monitor
            | BuiltIn::debug
            | BuiltIn::warning
            | BuiltIn::error
            | BuiltIn::info
            | BuiltIn::fatal => self.infere_display(stmt, builtin, args),
            // "These counterpart tasks [...] accept the same type of arguments as the tasks
            // upon which they are based, with one exception: The first argument shall be
            // either a multichannel descriptor or a file descriptor" (Verilog-AMS 2023,
            // 9.5.2)
            BuiltIn::fdisplay
            | BuiltIn::fwrite
            | BuiltIn::fstrobe
            | BuiltIn::fmonitor
            | BuiltIn::fdebug => self.infere_display(stmt, builtin, &args[1..]),
            // "The first argument to $swrite shall be a string variable to which the
            // resulting string shall be written" (9.5.3); the others are those of `$write`
            BuiltIn::swrite => {
                self.check_text_dst(args[0]);
                self.infere_display(stmt, builtin, &args[1..])
            }
            BuiltIn::sformat => {
                self.check_text_dst(args[0]);
                self.infere_sformat(stmt, args)
            }
            BuiltIn::sscanf => self.infere_sscanf(args),

            _ => (),
        }

        (Some(ty), valid)
    }

    fn check_display_dynamic_arg(
        &mut self,
        task: BuiltIn,
        fmt_expr: ExprId,
        arg: Option<ExprId>,
        off: TextSize,
    ) {
        let arg = if let Some(arg) = arg {
            arg
        } else {
            self.result.diagnostics.push(InferenceDiagnostic::MissingFmtArg {
                task,
                fmt_lit: fmt_expr,
                lit_range: TextRange::at(off, 1u32.into()),
            });

            return;
        };
        match self.result.expr_types[arg].to_value() {
            Some(Type::Integer) => (),

            Some(ty) if ty.is_convertible_to(&Type::Integer) => {
                self.result.casts.insert(arg, Type::Integer);
            }
            _ => self.result.diagnostics.push(InferenceDiagnostic::DisplayTypeMismatch {
                err: TypeMismatch {
                    expected: Cow::Borrowed(&[TyRequirement::Val(Type::Integer)]),
                    found_ty: self.result.expr_types[arg].clone(),
                    expr: arg,
                },
                fmt_lit: fmt_expr,
                lit_range: TextRange::at(off, 1u32.into()),
                lint_ctx: None,
            }),
        }
    }

    fn check_display_arg_val(
        &mut self,
        stmt: StmtId,
        task: BuiltIn,
        fmt_expr: ExprId,
        arg: Option<ExprId>,
        lit_range: TextRange,
        ty: Type,
    ) {
        let arg = if let Some(arg) = arg {
            arg
        } else {
            self.result.diagnostics.push(InferenceDiagnostic::MissingFmtArg {
                task,
                fmt_lit: fmt_expr,
                lit_range,
            });

            return;
        };
        match self.result.expr_types[arg].to_value() {
            Some(ty_) if ty_ == ty => (),

            Some(ty_) if ty_.is_convertible_to(&ty) => {
                self.result.casts.insert(arg, ty);
            }

            Some(ty_) if ty_.is_assignable_to(&ty) => {
                self.result.casts.insert(arg, ty.clone());
                self.result.diagnostics.push(InferenceDiagnostic::DisplayTypeMismatch {
                    err: TypeMismatch {
                        expected: Cow::Owned(vec![TyRequirement::Val(ty)]),
                        found_ty: self.result.expr_types[arg].clone(),
                        expr: arg,
                    },
                    fmt_lit: fmt_expr,
                    lit_range,
                    lint_ctx: Some(stmt),
                })
            }
            _ => self.result.diagnostics.push(InferenceDiagnostic::DisplayTypeMismatch {
                err: TypeMismatch {
                    expected: Cow::Owned(vec![TyRequirement::Val(ty)]),
                    found_ty: self.result.expr_types[arg].clone(),
                    expr: arg,
                },
                fmt_lit: fmt_expr,
                lit_range,
                lint_ctx: None,
            }),
        }
    }

    /// The arguments `args` of the display task `task`: strings with conversions, and values
    fn infere_display(&mut self, stmt: StmtId, task: BuiltIn, args: &[ExprId]) {
        let mut i = 0;
        while let Some(fmt_expr) = args.get(i) {
            i += 1;
            // An argument without a format specification
            match self.result.expr_types[*fmt_expr].to_value() {
                // A comparison and a logical value are the integers 1 and 0, displayed "using
                // the default decimal format" (Verilog-AMS 2023, 9.4.3)
                Some(Type::Bool) => {
                    self.result.casts.insert(*fmt_expr, Type::Integer);
                }
                // "IEEE Std 1800 SystemVerilog disallows the usage of the assignment pattern
                // in particular contexts e.g. arguments to system tasks [...]. Verilog-AMS
                // also adopts these restrictions." (4.2.14)
                Some(Type::Array { .. } | Type::EmptyArray) => {
                    self.result
                        .diagnostics
                        .push(InferenceDiagnostic::DisplayPatternArg { expr: *fmt_expr });
                }
                _ => (),
            }
            let body = self.body;
            if let Expr::Literal(Literal::String(ref lit)) = body.exprs[*fmt_expr] {
                self.infere_display_fmt(stmt, task, *fmt_expr, lit, args, &mut i);
            }
        }
    }

    /// The format `lit`, the string literal `fmt_expr`, of the task `task`: its conversions
    /// take the arguments `args[*i]` and those behind it. Returns whether every conversion
    /// could be read.
    fn infere_display_fmt(
        &mut self,
        stmt: StmtId,
        task: BuiltIn,
        fmt_expr: ExprId,
        lit: &str,
        args: &[ExprId],
        i: &mut usize,
    ) -> bool {
        let mut read = true;
        let mut chars = lit.char_indices();
        while let Some((start, c)) = chars.next() {
            if c == '%' {
                let pos = chars.next();
                let mut end: TextSize = (start + 2).try_into().unwrap();
                let ty = match pos.map(|(_, c)| c) {
                    Some('%' | 'm' | 'M' | 'l' | 'L') => continue, // escape sequences, always correct
                    _ => {
                        let res = parse_fmt_spec(start as u32, fmt_expr, pos, &mut chars);
                        if let Some(err) = res.err {
                            self.result.diagnostics.push(err);
                            *i += 1 + res.dynamic_args.len();
                            read = false;
                            continue;
                        }

                        for pos in res.dynamic_args {
                            let arg = args.get(*i).copied();
                            self.check_display_dynamic_arg(task, fmt_expr, arg, pos);
                            *i += 1;
                        }

                        end = res.end;
                        res.ty
                    }
                };

                let arg = args.get(*i).copied();
                let range = TextRange::new(start.try_into().unwrap(), end);
                self.check_display_arg_val(stmt, task, fmt_expr, arg, range, ty);

                *i += 1;
            }
        }
        read
    }

    /// The string that `$swrite` and `$sformat` assign is what an assignment can write. The
    /// signature takes the attribute of a nature as a reference to a variable; no
    /// assignment writes one.
    fn check_text_dst(&mut self, dst: ExprId) {
        if matches!(self.result.expr_types[dst], Ty::NatureAttr(..)) {
            self.result.diagnostics.push(InferenceDiagnostic::InvalidAssignDst {
                e: dst,
                maybe_different_operand: None,
                assignment_kind: ast::AssignOp::Assign,
            });
        }
    }

    /// `$sformat(string, format, values)`: "$sformat always interprets its second argument,
    /// and only its second argument, as a format string" (Verilog-AMS 2023, 9.5.3). The
    /// format is a string literal here; its conversions take the values, each of them one,
    /// and a string literal among the values is a value.
    fn infere_sformat(&mut self, stmt: StmtId, args: &[ExprId]) {
        let [_, fmt_expr, vals @ ..] = args else { return };
        let body = self.body;
        let Expr::Literal(Literal::String(ref lit)) = body.exprs[*fmt_expr] else {
            // what is no string was reported as that
            if self.result.expr_types[*fmt_expr].to_value() == Some(Type::String) {
                let expr = *fmt_expr;
                self.result.diagnostics.push(InferenceDiagnostic::SformatFormat { expr });
            }
            return;
        };
        let mut i = 0;
        if self.infere_display_fmt(stmt, BuiltIn::sformat, *fmt_expr, lit, vals, &mut i) {
            if let Some(&expr) = vals.get(i) {
                self.result.diagnostics.push(InferenceDiagnostic::SformatSurplusArg { expr });
            }
        }
    }

    /// `$sscanf(str, format, args)`: "Both expect as arguments a control string, format,
    /// and a set of arguments specifying where to place the results." (Verilog-AMS 2023,
    /// 9.5.4.2) The format is a string literal here. Each of its conversions that assigns
    /// takes a destination, in their order: a number goes to an integer or a real variable,
    /// a text to a string variable. "If there are insufficient arguments for the format,
    /// the behavior is undefined.": it is an error here. "If the format is exhausted while
    /// arguments remain, the excess arguments are ignored.": they are values.
    fn infere_sscanf(&mut self, args: &[ExprId]) {
        let [_, fmt_expr, dsts @ ..] = args else { return };
        let fmt_lit = *fmt_expr;
        let body = self.body;
        let Expr::Literal(Literal::String(ref lit)) = body.exprs[fmt_lit] else {
            // what is no string was reported as that
            if self.result.expr_types[fmt_lit].to_value() == Some(Type::String) {
                self.result.diagnostics.push(InferenceDiagnostic::ScanFormat { expr: fmt_lit });
            }
            return;
        };
        let conversions = match scan_conversions(lit) {
            Ok(conversions) => conversions,
            Err((ScanFormatError::End, lit_range)) => {
                self.result
                    .diagnostics
                    .push(InferenceDiagnostic::InvalidFmtSpecifierEnd { fmt_lit, lit_range });
                return;
            }
            Err((err, lit_range)) => {
                self.result.diagnostics.push(InferenceDiagnostic::ScanConversion {
                    fmt_lit,
                    lit_range,
                    err,
                });
                return;
            }
        };

        const NUMBER: &[TyRequirement] =
            &[TyRequirement::Var(Type::Integer), TyRequirement::Var(Type::Real)];
        const TEXT: &[TyRequirement] = &[TyRequirement::Var(Type::String)];
        let mut dsts = dsts.iter();
        for conversion in conversions.iter().filter(|conversion| !conversion.suppressed) {
            let lit_range = conversion.range;
            let Some(&dst) = dsts.next() else {
                self.result
                    .diagnostics
                    .push(InferenceDiagnostic::ScanMissingDst { fmt_lit, lit_range });
                return;
            };
            let found_ty = self.result.expr_types[dst].clone();
            // the attribute of a nature counts as a variable, and no assignment writes one
            if matches!(found_ty, Ty::NatureAttr(..)) {
                self.check_text_dst(dst);
                continue;
            }
            let expected = if conversion.is_text() { TEXT } else { NUMBER };
            // what has no type was reported
            if !found_ty.is_unknown()
                && !expected.iter().any(|requirement| found_ty.satisfies_exact(requirement))
            {
                // one error for a destination that is no value (a net): the signature
                // refused it as an argument, and this error says what a destination is
                self.retract_signature_mismatch(dst);
                self.result.diagnostics.push(InferenceDiagnostic::DisplayTypeMismatch {
                    err: TypeMismatch { expected: Cow::Borrowed(expected), found_ty, expr: dst },
                    fmt_lit,
                    lit_range,
                    lint_ctx: None,
                });
            }
        }
    }

    /// Takes back the type mismatch that the signature of a call reported for its argument
    /// `arg`, and the whole error if that was its only one
    fn retract_signature_mismatch(&mut self, arg: ExprId) {
        let diagnostics = &mut self.result.diagnostics;
        let reported = diagnostics.iter().rposition(|diagnostic| {
            matches!(diagnostic, InferenceDiagnostic::SignatureMismatch(err)
                if err.type_mismatches.iter().any(|mismatch| mismatch.expr == arg))
        });
        let Some(at) = reported else { return };
        let InferenceDiagnostic::SignatureMismatch(err) = &mut diagnostics[at] else { return };
        let mut mismatches = mem::take(&mut err.type_mismatches).into_vec();
        mismatches.retain(|mismatch| mismatch.expr != arg);
        err.type_mismatches = mismatches.into_boxed_slice();
        if err.type_mismatches.is_empty() {
            diagnostics.remove(at);
        }
    }

    fn infere_limit(&mut self, stmt: StmtId, expr: ExprId, args: &[ExprId]) {
        let sig = if let Some(sig) = self.result.resolved_signatures.get(&expr) {
            *sig
        } else {
            // already reported an error no need to repeat
            return;
        };

        let probe = args[0];
        if self.result.expr_types[probe] != Ty::Val(Type::Err)
            && !matches!(
                self.result.resolved_calls.get(&probe),
                Some(ResolvedFun::BuiltIn(BuiltIn::potential | BuiltIn::flow))
            )
        {
            self.result.diagnostics.push(InferenceDiagnostic::ExpectedProbe { e: probe })
        }

        if args.len() == 1 {
            // only one argument (no limit function specified)
        } else if let Some(Ty::UserFunction(func)) = self.result.expr_types.get(args[1]).cloned() {
            debug_assert_eq!(sig, LIMIT_USER_FUNCTION);
            let fun_info = self.db.function_data(func);

            // user-function needs two extra arguments but $limit also accepts two arguments that are
            // not passed directly to the function so these must just be equal
            if fun_info.args.len() != args.len() {
                self.result.diagnostics.push(InferenceDiagnostic::ArgCntMismatch {
                    expected: fun_info.args.len(),
                    found: args.len(),
                    expr,
                    exact: true,
                });
                return;
            }

            // the arguments of a function that $limit calls are single values
            if fun_info.args.iter().any(|arg| arg.is_array) {
                self.result
                    .diagnostics
                    .push(InferenceDiagnostic::LimitFunctionArrayArg { expr, func });
                return;
            }

            let output_args: Vec<_> = fun_info
                .args
                .iter_enumerated()
                .filter_map(|(id, info)| info.is_output.then_some(id))
                .collect();

            let invalid_ret = !matches!(fun_info.return_ty, Type::Real | Type::Err);
            let invalid_arg0 = !matches!(fun_info.args.raw[0].ty, Type::Real | Type::Err);
            let invalid_arg1 = !matches!(fun_info.args.raw[1].ty, Type::Real | Type::Err);

            if invalid_ret || invalid_arg0 || invalid_arg1 || !output_args.is_empty() {
                self.result.diagnostics.push(InferenceDiagnostic::InvalidLimitFunction {
                    expr,
                    func,
                    invalid_arg0,
                    invalid_arg1,
                    invalid_ret,
                    output_args,
                })
            }

            let signature = fun_info.args.raw[2..]
                .iter()
                .map(|arg| TyRequirement::Val(arg.ty.clone()))
                .collect();

            self.resolve_function_args(
                stmt,
                expr,
                &args[2..],
                Cow::Owned(TiVec::from(vec![SignatureData {
                    args: Cow::Owned(signature),
                    return_ty: fun_info.return_ty.clone(),
                }])),
                Some(func),
            );

            self.result.resolved_calls.insert(expr, ResolvedFun::User { func, limit: true });
        } else if sig == LIMIT_BUILTIN_FUNCTION {
            self.resolve_function_args(
                stmt,
                expr,
                &args[2..],
                Cow::Owned(TiVec::from(vec![SignatureData {
                    args: Cow::Owned(vec![TyRequirement::Val(Type::Real); args.len() - 2]),
                    return_ty: Type::Real,
                }])),
                None,
            );
        }
    }

    fn infere_ddx(&mut self, stmt: StmtId, expr: ExprId, val: ExprId, unknown: ExprId) {
        // the first argument is the value that is a real number: an integer is cast there,
        // and a mismatch is marked there (the call itself is a real number already)
        if let Some(ty) = self.infere_expr(stmt, val) {
            self.expect::<false>(val, None, ty, Cow::Borrowed(&[TyRequirement::Val(Type::Real)]));
        }

        let ty = self.infere_expr(stmt, unknown);
        if ty.is_some() {
            let (call, signature) = match (
                self.result.resolved_calls.get(&unknown),
                self.result.resolved_signatures.get(&unknown),
            ) {
                // `$abstime` is a simulator parameter like `$temperature`: ddx gives the
                // partial derivative where `$abstime` appears directly
                (Some(ResolvedFun::BuiltIn(BuiltIn::abstime)), _) => {
                    self.result
                        .diagnostics
                        .push(InferenceDiagnostic::NonStandardUnknown { e: unknown, stmt });
                    return;
                }
                (Some(ResolvedFun::BuiltIn(fun)), Some(signature)) => (*fun, *signature),
                // `$temperature` without parentheses has no signature
                (Some(ResolvedFun::BuiltIn(BuiltIn::temperature)), None) => return,
                // a variable, a parameter, a literal, an operator or a user function
                _ => {
                    self.result
                        .diagnostics
                        .push(InferenceDiagnostic::InvalidUnknown { e: unknown });
                    return;
                }
            };

            let signature = match (call, signature) {
                (BuiltIn::potential, NATURE_ACCESS_NODES) => {
                    self.result
                        .diagnostics
                        .push(InferenceDiagnostic::NonStandardUnknown { e: unknown, stmt });
                    DDX_POT_DIFF
                }
                (BuiltIn::potential, NATURE_ACCESS_NODE_GND) => DDX_POT,
                // "the flow through a branch": of a named one, and of the unnamed one
                // between two nodes or from a node to the ground
                (
                    BuiltIn::flow,
                    NATURE_ACCESS_BRANCH | NATURE_ACCESS_NODES | NATURE_ACCESS_NODE_GND,
                ) => DDX_FLOW,
                (BuiltIn::temperature, _) => {
                    self.result
                        .diagnostics
                        .push(InferenceDiagnostic::NonStandardUnknown { e: unknown, stmt });
                    DDX_TEMP
                }
                _ => {
                    self.result
                        .diagnostics
                        .push(InferenceDiagnostic::InvalidUnknown { e: unknown });
                    return;
                }
            };

            self.result.resolved_signatures.insert(expr, signature);
        }
    }

    /// Type-checks a `laplace_*(in, num, den[, tol|nature])` call. `num`/`den` are handled by
    /// `infere_laplace_array_arg` (array literal *or* bare array-variable reference, see there);
    /// this can't go through the generic `resolve_function_args` machinery (used by every other
    /// builtin) because that always calls `infere_expr` on every argument, which would reject a
    /// bare array-variable reference with `BareBusReference` before `infere_laplace_array_arg`
    /// gets a chance to special-case it.
    fn infere_laplace(
        &mut self,
        stmt: StmtId,
        expr: ExprId,
        args: &[ExprId],
    ) -> (Option<Ty>, bool) {
        let mut valid = true;

        if let Some(ty) = self.infere_expr(stmt, args[0]) {
            self.expect::<false>(
                args[0],
                None,
                ty,
                Cow::Borrowed(&[TyRequirement::Val(Type::Real)]),
            );
        } else {
            valid = false;
        }

        for &arg in &args[1..3] {
            if self.infere_laplace_array_arg(stmt, arg).is_none() {
                valid = false;
            }
        }

        // optional trailing tolerance (real) or nature argument; still required to be a
        // constant expression (validated separately in hir_ty::validation::body), since unlike
        // num/den it isn't used by the state-space realization at all (see Enhancement-4.md §1.3)
        let signature = if let Some(&tol_or_nature) = args.get(3) {
            match self.infere_expr(stmt, tol_or_nature) {
                Some(ty @ Ty::Nature(_)) => {
                    self.result.expr_types[tol_or_nature] = ty;
                    LAPLACE_NATURE_TOL
                }
                Some(ty) => {
                    self.expect::<false>(
                        tol_or_nature,
                        None,
                        ty,
                        Cow::Borrowed(&[TyRequirement::Val(Type::Real), TyRequirement::Nature]),
                    );
                    LAPALCE_TOL
                }
                None => {
                    valid = false;
                    LAPALCE_TOL
                }
            }
        } else {
            LAPLACE_NO_TOL
        };
        self.result.resolved_signatures.insert(expr, signature);

        (Some(Ty::Val(Type::Real)), valid)
    }

    /// Type-checks a single `num`/`den` (or `zero`/`pole`) argument of a `laplace_*` call.
    /// Accepts two shapes:
    /// - an array-literal expression (`'{...}'`/`{...}`), handled exactly as before via
    ///   `infere_array`;
    /// - the bare name of an array of variables or of parameters (`coeffs` for `real
    ///   coeffs[0:n];` or `parameter real coeffs[0:n] = '{...};`) — equivalent to writing out
    ///   `'{coeffs[0], coeffs[1], ..., coeffs[n]}'` by hand. The elements (from the left
    ///   bound of the range to the right one) are recorded in `InferenceResult::array_refs`
    ///   for `hir_lower` to read directly, with no MIR array-value representation needed
    ///   (mirroring how literal-array elements are lowered).
    ///
    /// Anything else falls back to ordinary `infere_expr`, preserving the normal
    /// "expected array" diagnostic from signature mismatch (e.g. a plain scalar argument, or a
    /// genuine typo that doesn't name a known array variable). A name that is not a value (a
    /// named event, a net) is rejected here: nothing else would.
    fn infere_laplace_array_arg(&mut self, stmt: StmtId, arg: ExprId) -> Option<Ty> {
        if let Expr::Array { vals: ref elems, repeat } = self.body.exprs[arg] {
            let elems = elems.clone();
            let ty = if elems.is_empty() || repeat == 0 {
                Ty::Val(Type::EmptyArray)
            } else {
                self.infere_array(stmt, &elems, repeat)?
            };
            // a list with a value whose type is not known: nothing is said of it
            if ty.is_unknown() {
                return None;
            }
            // a list of real values: no strings, and no pattern of patterns
            let is_list = match &ty {
                Ty::Val(Type::EmptyArray) => true,
                Ty::Val(Type::Array { ty: elem, .. }) => elem.is_convertible_to(&Type::Real),
                _ => false,
            };
            if !is_list {
                self.result.diagnostics.push(
                    TypeMismatch {
                        expected: Cow::Borrowed(&[TyRequirement::ArrayAnyLength {
                            ty: Type::Real,
                        }]),
                        found_ty: ty,
                        expr: arg,
                    }
                    .into(),
                );
                return None;
            }
            self.result.expr_types[arg] = ty.clone();
            return Some(ty);
        }

        if let Expr::Path { ref path, port: false } = self.body.exprs[arg] {
            if let Some(name) = path.as_ident() {
                if let Some(array) = self.find_array(stmt, &name) {
                    // the coefficients are a list: an array with one range
                    if array.dims.rank() > 1 {
                        self.result.diagnostics.push(InferenceDiagnostic::ArrayIndexCount {
                            expr: arg,
                            name,
                            ranges: array.dims.rank(),
                            indices: 0,
                            whole: Some(1),
                        });
                        return None;
                    }
                    // from the left bound to the right one: `d` stands for the assignment
                    // pattern of its elements, '{d[left], ..., d[right]}
                    let elems = array.elements(self.db.upcast());
                    let len = elems.len() as u32;
                    self.result.array_refs.insert(arg, elems);
                    let ty = Ty::Val(Type::Array { ty: Box::new(Type::Real), len });
                    self.result.expr_types[arg] = ty.clone();
                    return Some(ty);
                }
            }
        }

        let ty = self.infere_expr(stmt, arg)?;
        if ty.to_value().is_none() {
            let req = Cow::Borrowed(&[TyRequirement::ArrayAnyLength { ty: Type::Real }][..]);
            self.expect::<false>(arg, None, ty, req);
            return None;
        }
        Some(ty)
    }

    /// The arguments of `noise_table` and `noise_table_log` (Verilog-AMS 2023, Syntax 4-4):
    ///
    /// "noise_table ( noise_table_input_arg [ , string ] )", "noise_table_input_arg ::=
    /// parameter_identifier | parameter_identifier [ msb_constant_expression :
    /// lsb_constant_expression ] | string | constant_assignment_pattern".
    ///
    /// "When the input is a vector it contains pairs of real numbers: the first number in
    /// each pair is the frequency in Hertz and the second is the power." "When the input is
    /// a file name, the indicated file will contain the frequency / power pairs. The file
    /// name argument shall be constant and will be either a string literal or a string
    /// parameter."
    ///
    /// The vector is inferred as the coefficients of a Laplace filter are: an assignment
    /// pattern, or the name of an array as a whole, which the common way to infer an
    /// argument refuses. That its values are constants is checked with the body
    /// (`hir_ty::validation::body`).
    fn infere_noise_table(
        &mut self,
        stmt: StmtId,
        expr: ExprId,
        log: bool,
        args: &[ExprId],
    ) -> (Option<Ty>, bool) {
        let ty = Some(Ty::Val(Type::Real));
        let mut valid = true;
        let mut err = |sel: &mut Self, arg: ExprId, err: NoiseTableError| {
            sel.result.diagnostics.push(InferenceDiagnostic::NoiseTable { expr, arg, log, err });
            valid = false;
        };

        let input = args[0];
        let is_array = match self.body.exprs[input] {
            Expr::Array { .. } => true,
            Expr::Path { ref path, port: false } => {
                path.as_ident().and_then(|name| self.find_array(stmt, &name)).is_some()
            }
            _ => false,
        };
        let mut failed = false;
        let file = if is_array {
            let vector = self.infere_laplace_array_arg(stmt, input);
            let is_variable =
                self.result.array_refs.get(&input).is_some_and(|elems| !elems.vars().is_empty());
            match vector {
                Some(_) if is_variable => err(self, input, NoiseTableError::Variable),
                Some(Ty::Val(Type::Array { len, .. })) if len % 2 == 0 => (),
                Some(Ty::Val(Type::Array { len, .. })) => {
                    err(self, input, NoiseTableError::Pairs { len })
                }
                Some(_) => err(self, input, NoiseTableError::Pairs { len: 0 }),
                None => failed = true,
            }
            false
        } else {
            match self.infere_expr(stmt, input) {
                Some(found) if matches!(found.to_value(), Some(Type::String)) => {
                    let is_literal =
                        matches!(self.body.exprs[input], Expr::Literal(Literal::String(_)));
                    if !is_literal && !matches!(found, Ty::Param(..)) {
                        err(self, input, NoiseTableError::FileName);
                    }
                    true
                }
                // a value whose type is not known may be the name of a file
                Some(found) if found.is_unknown() => {
                    failed = true;
                    false
                }
                Some(_) => {
                    err(self, input, NoiseTableError::Input);
                    false
                }
                None => {
                    failed = true;
                    false
                }
            }
        };
        let named = match args.get(1) {
            Some(&name) => {
                self.infere_expr(stmt, name);
                if !matches!(self.body.exprs[name], Expr::Literal(Literal::String(_))) {
                    err(self, name, NoiseTableError::Name);
                }
                true
            }
            None => false,
        };
        let signature = match (file, named) {
            (false, false) => NOISE_TABLE_INLINE,
            (false, true) => NOISE_TABLE_INLINE_NAME,
            (true, false) => NOISE_TABLE_FILE,
            (true, true) => NOISE_TABLE_FILE_NAME,
        };
        self.result.resolved_signatures.insert(expr, signature);
        (ty, valid && !failed)
    }

    /// The arguments of `$table_model` (Verilog-AMS 2023, Syntax 9-16):
    ///
    /// "table_model_function ::= $table_model ( table_inputs , table_data_source [,
    /// table_control_string] )", "table_data_source ::= file_name | table_model_array",
    /// "table_model_array ::= 1st_dim_array_identifier [, 2nd_dim_array_identifier [,
    /// nth_dim_array_identifier]], output_array_identifier".
    ///
    /// The inputs end where the data source begins: at the first argument that is an array
    /// ("Arrays may be specified directly via the concatenation operator or via array
    /// variable names.") or a string, the name of a file ("file_name ::= string_literal |
    /// string_parameter"). The call with its data source is recorded in
    /// `InferenceResult::table_models`.
    fn infere_table_model(
        &mut self,
        stmt: StmtId,
        expr: ExprId,
        args: &[ExprId],
    ) -> (Option<Ty>, bool) {
        let ty = Some(Ty::Val(Type::Real));
        let err = |sel: &mut Self, arg: Option<ExprId>, err: TableModelError| {
            sel.result.diagnostics.push(InferenceDiagnostic::TableModel { expr, arg, err });
            (Some(Ty::Val(Type::Real)), false)
        };
        let array_of = |sel: &Self, arg: ExprId| match sel.body.exprs[arg] {
            Expr::Path { ref path, port: false } => {
                path.as_ident().and_then(|name| sel.find_array(stmt, &name))
            }
            _ => None,
        };
        let is_array = |sel: &Self, arg: ExprId| {
            matches!(sel.body.exprs[arg], Expr::Array { .. }) || array_of(sel, arg).is_some()
        };

        let mut valid = true;
        let mut inputs = Vec::new();
        let mut file = None;
        let mut rest: &[ExprId] = &[];
        for (i, &arg) in args.iter().enumerate() {
            if is_array(self, arg) {
                rest = &args[i..];
                break;
            }
            let Some(arg_ty) = self.infere_expr(stmt, arg) else {
                valid = false;
                inputs.push(arg);
                continue;
            };
            // A value whose type is not known may be an input or the name of the file:
            // which of the arguments are the data source is not known, and nothing more
            // is said of the call.
            if arg_ty.is_unknown() {
                return (ty, false);
            }
            if matches!(arg_ty.to_value(), Some(Type::String)) {
                file = Some((arg, matches!(arg_ty, Ty::Param(..))));
                rest = &args[i + 1..];
                break;
            }
            // "The lookup variables ... may be any legal expression that can be assigned
            // to an analog signal."
            let req = Cow::Borrowed(&[TyRequirement::Val(Type::Real)][..]);
            valid &= self.expect::<false>(arg, None, arg_ty, req).is_some();
            inputs.push(arg);
        }
        if let Some((file, is_param)) = file {
            if inputs.is_empty() {
                return err(self, Some(file), TableModelError::NoInput);
            }
            let is_literal = matches!(self.body.exprs[file], Expr::Literal(Literal::String(_)));
            if !is_literal && !is_param {
                return err(self, Some(file), TableModelError::FileName);
            }
            // "$table_model ( table_inputs , table_data_source [, table_control_string] )"
            let ctrl = match *rest {
                [] => None,
                [ctrl] => {
                    self.infere_expr(stmt, ctrl);
                    Some(ctrl)
                }
                [_, extra, ..] => {
                    let what = TableModelError::AfterFile { args: rest.len() };
                    return err(self, Some(extra), what);
                }
            };
            let control = match ctrl.map(|ctrl| &self.body.exprs[ctrl]) {
                Some(Expr::Literal(Literal::String(lit))) => match TableControl::parse(lit) {
                    Ok(control) => control,
                    Err(what) => return err(self, ctrl, TableModelError::Control(what)),
                },
                Some(_) => return err(self, ctrl, TableModelError::ControlNotLiteral),
                None => TableControl { columns: Vec::new(), dependent: None },
            };
            if !valid {
                return (ty, false);
            }
            let (dims, columns) = match control.file_columns(inputs.len()) {
                Ok(read) => read,
                Err(what) => return err(self, ctrl, what),
            };
            if TableLayout::new(&dims, 0).is_none() {
                return err(self, None, TableModelError::TooLarge);
            }
            let source = TableSource::File { name: file, columns };
            self.result.table_models.insert(expr, TableModel { inputs, dims, source });
            return (ty, true);
        }
        let Some((&last, before)) = rest.split_last() else {
            return err(self, None, TableModelError::NoSource);
        };
        if inputs.is_empty() {
            return err(self, Some(rest[0]), TableModelError::NoInput);
        }

        // the control string: a string that is the last argument
        let mut last_ty = None;
        let (arrays, ctrl) = if is_array(self, last) {
            (rest, None)
        } else {
            last_ty = self.infere_expr(stmt, last);
            let is_string = matches!(last_ty.as_ref().and_then(Ty::to_value), Some(Type::String));
            match self.body.exprs[last] {
                Expr::Literal(Literal::String(_)) => (before, Some(last)),
                _ if is_string => return err(self, Some(last), TableModelError::ControlNotLiteral),
                // no array either: it is held against one below
                _ => (rest, None),
            }
        };

        // (array, number of elements)
        let mut lens = Vec::new();
        for &arg in arrays {
            if !is_array(self, arg) {
                let found = if arg == last { last_ty.take() } else { self.infere_expr(stmt, arg) };
                // nothing is said of a value whose type is not known
                if let Some(found_ty) = found.filter(|found| !found.is_unknown()) {
                    let expected =
                        Cow::Borrowed(&[TyRequirement::ArrayAnyLength { ty: Type::Real }][..]);
                    self.result
                        .diagnostics
                        .push(TypeMismatch { expected, found_ty, expr: arg }.into());
                }
                valid = false;
                continue;
            }
            // "The numbers shall be real or integer."
            let elem_ty = array_of(self, arg).map(|array| match array.first {
                ArrayElemId::Var(first) => self.db.var_data(first).ty.clone(),
                ArrayElemId::Param(first) => self.param_ty(first),
            });
            if let Some(found) = elem_ty.filter(|ty| !ty.is_convertible_to(&Type::Real)) {
                err(self, Some(arg), TableModelError::ElemTy { found });
                valid = false;
                continue;
            }
            match self.infere_laplace_array_arg(stmt, arg) {
                Some(Ty::Val(Type::Array { len, .. })) => lens.push((arg, len)),
                Some(Ty::Val(Type::EmptyArray)) => lens.push((arg, 0)),
                _ => valid = false,
            }
        }
        if !valid {
            return (ty, false);
        }

        let control = match ctrl {
            Some(ctrl) => {
                let parsed = match self.body.exprs[ctrl] {
                    Expr::Literal(Literal::String(ref lit)) => TableControl::parse(lit),
                    _ => unreachable!("the control string is a literal"),
                };
                match parsed {
                    Ok(control) => control,
                    Err(what) => return err(self, Some(ctrl), TableModelError::Control(what)),
                }
            }
            None => TableControl { columns: Vec::new(), dependent: None },
        };
        // the last array has the values, each one before it is a column of the samples
        let Some((&values, of_inputs)) = arrays.split_last().filter(|(_, rest)| !rest.is_empty())
        else {
            return err(self, Some(arrays[0]), TableModelError::Arrays);
        };
        let mut columns = control.columns;
        if columns.len() > of_inputs.len() {
            let what = TableModelError::Columns { subs: columns.len(), arrays: of_inputs.len() };
            return err(self, ctrl, what);
        }
        // a sub-string that is not there is the default one
        columns.resize(of_inputs.len(), TableColumn::Input(TableDim::default()));
        let mut dims = Vec::new();
        let mut kept = Vec::new();
        for (&array, column) in zip(of_inputs, &columns) {
            if let TableColumn::Input(dim) = *column {
                dims.push(dim);
                kept.push(array);
            }
        }
        kept.push(values);
        if dims.len() != inputs.len() {
            let what = TableModelError::Inputs { inputs: inputs.len(), arrays: dims.len() };
            return err(self, None, what);
        }
        // the arrays have one dependent variable: "This is the default behavior when there
        // are multiple dependent variables in the file and there is no dependent variable
        // selector specified in the control string"
        if let Some(selector) = control.dependent.filter(|&selector| selector != 1) {
            return err(self, ctrl, TableModelError::Dependent { selector });
        }
        // "thus keeping the input data as a set of data rows all with the same number of
        // points"
        let points = lens[0].1;
        if let Some(&(arg, found)) = lens.iter().find(|(_, len)| *len != points) {
            return err(self, Some(arg), TableModelError::Len { expected: points, found });
        }
        if dims.len() > crate::table_model::TABLE_MAX_INPUTS {
            return err(self, None, TableModelError::TooLarge);
        }
        // two samples along each input at least
        if (points as u64) < 1 << dims.len() {
            let what = TableModelError::Points { points, inputs: dims.len() };
            return err(self, None, what);
        }
        if TableLayout::new(&dims, points).is_none() {
            return err(self, None, TableModelError::TooLarge);
        }
        let source = TableSource::Arrays { columns: kept, points };
        self.result.table_models.insert(expr, TableModel { inputs, dims, source });
        (ty, true)
    }

    /// The type of the assignment pattern with the list `args`, which stands `repeat`
    /// times (`'{repeat{...}}`): each value of the list is looked at once.
    fn infere_array(&mut self, stmt: StmtId, args: &[ExprId], repeat: u32) -> Option<Ty> {
        // A value whose type is not known ([`Ty::is_unknown`]): the list has no type that
        // is known, and nothing is said of the types of the values from that one on.
        let unknown = Cell::new(false);
        let infere_value_ty = |sel: &mut Self, arg| -> Option<Type> {
            sel.infere_expr(stmt, arg).and_then(|ty| {
                let res = ty.to_value();
                if res.is_none() {
                    sel.result.diagnostics.push(
                        TypeMismatch {
                            expected: Cow::Borrowed(&[TyRequirement::AnyVal]),
                            found_ty: ty,
                            expr: arg,
                        }
                        .into(),
                    )
                } else if ty.is_unknown() {
                    unknown.set(true);
                }
                res.filter(|_| !unknown.get())
            })
        };

        let mut iter = args.iter();
        let first = loop {
            let arg = match iter.next() {
                Some(arg) => arg,
                None => break None,
            };

            if let Some(ty) = infere_value_ty(self, *arg) {
                break Some((ty, *arg));
            }
        };
        let Some((ty, first_expr)) = first else {
            return unknown.get().then_some(Ty::Val(Type::Err));
        };

        // the type of the values so far, and the value that it comes from: the first one,
        // or the one that made a real of integers
        let (ty, _) = iter.fold((ty, first_expr), |(ty, of), arg| {
            let arg_ty = match infere_value_ty(self, *arg) {
                Some(arg_ty) => arg_ty,
                None => return (ty, of),
            };
            match ty.union(&arg_ty) {
                Some(union) => {
                    let of = if union == ty { of } else { *arg };
                    (union, of)
                }
                None => {
                    self.result.diagnostics.push(
                        ArrayTypeMismatch {
                            expected: ty.clone(),
                            found_ty: arg_ty,
                            found_expr: *arg,
                            expected_expr: of,
                        }
                        .into(),
                    );
                    (ty, of)
                }
            }
        });

        if unknown.get() {
            return Some(Ty::Val(Type::Err));
        }

        for arg in args {
            if let Some(arg_ty) = self.result.expr_types[*arg].to_value() {
                if arg_ty != ty {
                    self.result.casts.insert(*arg, ty.clone());
                }
            }
        }

        let len = (args.len() as u32).saturating_mul(repeat);
        Some(Ty::Val(Type::Array { ty: Box::new(ty), len }))
    }

    fn infere_bin_op(
        &mut self,
        stmt: StmtId,
        expr: ExprId,
        lhs: ExprId,
        rhs: ExprId,
        op: BinaryOp,
    ) -> Option<Ty> {
        let signatures = match op {
            BinaryOp::BooleanOr | BinaryOp::BooleanAnd => &[SignatureData::CONDITIONAL_BIN_OP],

            BinaryOp::LesserEqualTest
            | BinaryOp::GreaterEqualTest
            | BinaryOp::LesserTest
            | BinaryOp::GreaterTest => SignatureData::ORDER_COMPARISON,

            BinaryOp::Addition
            | BinaryOp::Multiplication
            | BinaryOp::Subtraction
            | BinaryOp::Division
            | BinaryOp::Remainder => SignatureData::NUMERIC_BIN_OP,

            BinaryOp::LeftShift
            | BinaryOp::RightShift
            | BinaryOp::BitwiseXor
            | BinaryOp::BitwiseEq
            | BinaryOp::BitwiseOr
            | BinaryOp::BitwiseAnd => &[SignatureData::INT_BIN_OP],
            BinaryOp::Power => &[SignatureData::REAL_BIN_OP],
            BinaryOp::EqualityTest | BinaryOp::NegatedEqualityTest => SignatureData::ANY_COMPARISON,
        };
        let signatures = Cow::Borrowed(TiSlice::from_ref(signatures));

        self.resolve_function_args(stmt, expr, &[lhs, rhs], signatures, None).0
    }

    /// Resolves the arguments of a function Call
    /// **NOTE** The argument count needs to be check otherwise useless error messages will be
    /// produced
    fn resolve_function_args(
        &mut self,
        stmt: StmtId,
        expr: ExprId,
        args: &[ExprId],
        signatures: Cow<'static, TiSlice<Signature, SignatureData>>,
        src: Option<FunctionId>,
    ) -> (Option<Ty>, bool) {
        debug_assert!(signatures.iter().any(|sig| sig.args.len() == args.len()));
        let arg_types: Vec<_> = args.iter().map(|arg| self.infere_expr(stmt, *arg)).collect();
        // An argument whose type is not known ([`Ty::is_unknown`]) fits whatever is
        // expected of it, like an argument without a type. No signature is chosen by it,
        // so that what the other arguments do not fit is not known either: nothing is
        // said of the arguments, and the call has the type that all signatures give or
        // none that is known. (It had the type of the first signature that the other
        // arguments fit: `q + 1` was an integer whatever `q` is.)
        let unknown = arg_types.iter().flatten().any(Ty::is_unknown);
        let mut valid_args = true;

        let mut candidates: Vec<_> = signatures.keys().collect();
        let mut new_candidates = Vec::new();
        let mut errors = Vec::new();
        // the count of arguments of the signatures that the arguments in front fit, where
        // all of them end before an argument that is there
        let mut too_many = None;
        for (i, (arg, ty)) in zip(args, &arg_types).enumerate() {
            if let Some(ty) = ty.as_ref().filter(|ty| !ty.is_unknown()) {
                new_candidates.clone_from(&candidates);
                new_candidates.retain(|candidate| {
                    signatures[*candidate]
                        .args
                        .get(i)
                        .map_or(false, |req| ty.satisfies_with_conversion(req))
                });
                if new_candidates.is_empty() {
                    let candidate_types: Vec<TyRequirement> = candidates
                        .iter()
                        .filter_map(|candidate| signatures[*candidate].args.get(i).cloned())
                        .collect();
                    // The arguments in front fit only signatures that end before this one:
                    // `I(<a>, b)` (the flow into a port has the port alone) or
                    // `V(br, a)` with a branch br. No type is expected here: there is an
                    // argument too many.
                    if candidate_types.is_empty() {
                        too_many = candidates.iter().map(|sig| signatures[*sig].args.len()).max();
                        break;
                    }
                    errors.push(TypeMismatch {
                        expected: Cow::from(candidate_types),
                        found_ty: ty.clone(),
                        expr: *arg,
                    });
                } else {
                    mem::swap(&mut new_candidates, &mut candidates)
                }
            } else if candidates.iter().all(|sig| signatures[*sig].args.len() <= i) {
                // an argument without a type (`I(<a>, $root)`: it was reported where it
                // stands) is an argument too many as well
                too_many = candidates.iter().map(|sig| signatures[*sig].args.len()).max();
                break;
            } else {
                valid_args = false;
            }
        }

        if let Some(expected) = too_many {
            self.result.diagnostics.push(InferenceDiagnostic::ArgCntMismatch {
                expected,
                found: args.len(),
                expr,
                exact: true,
            });
            return (default_return_ty(&signatures.raw), false);
        }

        candidates.retain(|sig| signatures[*sig].args.len() == args.len());

        if unknown {
            let ty = default_return_ty(&signatures.raw).unwrap_or(Ty::Val(Type::Err));
            return (Some(ty), false);
        }

        if !errors.is_empty() || candidates.is_empty() {
            self.result.diagnostics.push(
                SignatureMismatch {
                    type_mismatches: errors.into_boxed_slice(),
                    signatures: signatures.clone(),
                    src,
                    found: arg_types
                        .iter()
                        .map(|it| it.clone().unwrap_or(Ty::Val(Type::Err)))
                        .collect(),
                }
                .into(),
            );
            return (default_return_ty(&signatures.raw), false);
        }

        let res = match candidates.as_slice() {
            [] => {
                unreachable!()
            }
            [res] => *res,
            _ if arg_types.iter().any(|ty| ty.is_none()) => {
                return (default_return_ty(&signatures.raw), false)
            }
            _ => {
                new_candidates.clone_from(&candidates);
                candidates.retain(|candidate| {
                    zip(&arg_types, signatures[*candidate].args.as_ref())
                        .all(|(ty, req)| ty.as_ref().map_or(false, |ty| ty.satisfies_semantic(req)))
                });
                // e.g. integer arguments of real parameters (casts) satisfy no candidate
                if candidates.is_empty() {
                    candidates.clone_from(&new_candidates);
                }

                if candidates.len() > 1 {
                    new_candidates.clone_from(&candidates);
                    candidates.retain(|candidate| {
                        zip(&arg_types, signatures[*candidate].args.as_ref()).all(|(ty, req)| {
                            ty.as_ref().map_or(false, |ty| ty.satisfies_exact(req))
                        })
                    });
                    if candidates.is_empty() {
                        candidates = new_candidates;
                    }
                }

                candidates[0]
            }
        };

        for (dst, (src, arg)) in zip(signatures[res].args.as_ref(), zip(arg_types, args)) {
            if let Some(src) = src.and_then(|ty| ty.to_value()) {
                if let Some(cast) = dst.cast(&src) {
                    self.result.casts.insert(*arg, cast);
                }
            }
        }

        if signatures.len() > 1 {
            self.result.resolved_signatures.insert(expr, res);
        }

        (Some(Ty::Val(signatures[res].return_ty.clone())), valid_args)
    }

    fn expect<const EXACT: bool>(
        &mut self,
        expr: ExprId,
        parent_fun: Option<ExprId>,
        ty: Ty,
        req: Cow<'static, [TyRequirement]>,
    ) -> Option<usize> {
        let fun = if EXACT { Ty::satisfies_semantic } else { Ty::satisfies_with_conversion };

        let res = req.iter().position(|req| fun(&ty, req));
        match res {
            Some(matched) => {
                if !EXACT {
                    if let Some(parent_fun) = parent_fun {
                        self.result
                            .resolved_signatures
                            .insert(parent_fun, Signature::from(matched));
                    }
                    if let Some(ty) = ty.to_value() {
                        if let Some(cast) = req[matched].cast(&ty) {
                            self.result.casts.insert(expr, cast);
                        }
                    }
                }
            }
            // nothing is said of a value whose type is not known where another kind of
            // thing is expected (a net, a variable, a named event)
            None if ty.is_unknown() => (),
            None => self
                .result
                .diagnostics
                .push(TypeMismatch { expected: req, found_ty: ty, expr }.into()),
        }

        res
    }

    /// "Access of parameters can be done hierarchically. However, parameter declaration
    /// statements shall not make out-of-module references (e.g., for setting default
    /// values)." (Verilog-AMS 2023, 6.7.1): whether `path` is refused for that
    fn out_of_module(&mut self, stmt: StmtId, expr: ExprId, path: &Path) -> bool {
        if !matches!(self.owner, DefWithBodyId::ParamId(_)) || path.segments.len() < 2 {
            return false;
        }
        let instance = self.body.stmt_scopes[stmt].instance_of_path(self.db.upcast(), path);
        let Some(instance) = instance else { return false };
        let err = PathResolveError::ParamDeclOutOfModule { instance };
        self.result.diagnostics.push(InferenceDiagnostic::PathResolveError { err, expr });
        true
    }

    fn resolve_path(&mut self, stmt: StmtId, expr: ExprId, path: &Path) -> Option<ScopeDefItem> {
        let resolved_path = match self.body.stmt_scopes[stmt].resolve_path(self.db.upcast(), path) {
            Ok(_) if self.out_of_module(stmt, expr, path) => return None,
            Ok(resolved_path) => resolved_path,
            Err(err) => {
                self.result.diagnostics.push(InferenceDiagnostic::PathResolveError { err, expr });
                return None;
            }
        };

        let attr = match resolved_path {
            ResolvedPath::FlowAttriubte { branch, ref name } => {
                BranchTy::flow_attr(self.db, branch, name)?
            }

            ResolvedPath::PotentialAttribute { branch, ref name } => {
                BranchTy::potential_attr(self.db, branch, name)?
            }

            ResolvedPath::NatureAttribute(node, ref slot, ref name) => {
                DisciplineTy::attr(self.db, self.db.node_discipline(node)?, slot, name)
            }

            ResolvedPath::ScopeDefItem(def) => return Some(def),
        };

        match attr {
            Ok(attr) => Some(attr.into()),
            Err(err) => {
                self.result.diagnostics.push(InferenceDiagnostic::PathResolveError { err, expr });
                None
            }
        }
    }

    /// Looks up a vectored net/port declaration by its base name in the module that owns the
    /// current body. Returns `None` outside a module body or if `name` isn't a known bus.
    fn find_bus(&self, name: &Name) -> Option<BusDecl> {
        let DefWithBodyId::ModuleId { module, .. } = self.owner else { return None };
        let loc = module.lookup(self.db.upcast());
        let tree = loc.item_tree(self.db.upcast());
        tree[loc.id].buses.iter().find(|bus| &bus.base_name == name).cloned()
    }

    /// The array `name` (`real name[0:3];`, `parameter real name[0:3] = '{...};`) as seen
    /// from the scope of `stmt`.
    fn find_array(&self, stmt: StmtId, name: &Name) -> Option<ArrayDecl> {
        self.body.stmt_scopes[stmt].resolve_array(self.db.upcast(), name)
    }

    /// The vector branch `name` (`branch (a, b) name;` with a bus as a terminal, Verilog-AMS
    /// 2023, 3.12) of the module that owns the current body, with the range of its
    /// elements (`Module::vector_branches`). `None` outside the body of a module. A name
    /// that is declared twice, which is reported there, is that of its last declaration, as
    /// the names of its elements are in the scope of the module.
    fn find_vector_branch(&self, name: &Name) -> Option<BusDecl> {
        let DefWithBodyId::ModuleId { module, .. } = self.owner else { return None };
        let loc = module.lookup(self.db.upcast());
        let tree = loc.item_tree(self.db.upcast());
        tree[loc.id].vector_branches.iter().rfind(|vector| &vector.base_name == name).cloned()
    }

    /// Whether the vector branch `vector` of the module that owns the current body has a
    /// range on its name in its declaration (`branch (a, b) br[4:1];`): its elements are
    /// indexed by that range, and from 0 without one. As [`Self::find_vector_branch`] has
    /// it, a name that is declared twice is that of its last declaration.
    fn has_declared_range(&self, vector: &BusDecl) -> bool {
        let DefWithBodyId::ModuleId { module, .. } = self.owner else { return false };
        let loc = module.lookup(self.db.upcast());
        let tree = loc.item_tree(self.db.upcast());
        let elem = tree[loc.id].items.iter().rev().find_map(|item| match *item {
            ModuleItem::Branch(branch) => {
                tree[branch].elem.as_ref().filter(|elem| elem.vector == vector.base_name)
            }
            _ => None,
        });
        elem.map_or(false, |elem| elem.ranged)
    }

    /// Whether `path` is the name of a branch of the module that owns the current body
    /// whose declaration was refused (`Module::refused_branches`). The declaration is the
    /// error: a use of the name, with an index or without one, is no error of its own.
    /// What a block around the statement declares with the name is that, and not the
    /// branch.
    fn refused_branch(&self, stmt: StmtId, path: &Path) -> bool {
        let Some(name) = path.as_ident() else { return false };
        if !self.is_refused_branch(&name) {
            return false;
        }
        match self.body.stmt_scopes[stmt].resolve_path(self.db.upcast(), path) {
            Ok(declared) => {
                matches!(declared, ResolvedPath::ScopeDefItem(ScopeDefItem::BranchId(_)))
            }
            Err(_) => true,
        }
    }

    /// Whether `name` is one of the `Module::refused_branches` of the module that owns
    /// the current body.
    fn is_refused_branch(&self, name: &Name) -> bool {
        let DefWithBodyId::ModuleId { module, .. } = self.owner else { return false };
        let loc = module.lookup(self.db.upcast());
        let tree = loc.item_tree(self.db.upcast());
        tree[loc.id].refused_branches.contains(name)
    }

    /// Whether `path` leads to the module that owns the current body (`top` in `top`).
    fn is_own_module(&self, stmt: StmtId, path: &Path) -> bool {
        let DefWithBodyId::ModuleId { module: own, .. } = self.owner else { return false };
        let found = self.body.stmt_scopes[stmt].resolve_path(self.db.upcast(), path);
        matches!(found, Ok(ResolvedPath::ScopeDefItem(ScopeDefItem::ModuleId(it))) if it == own)
    }

    /// The name of the vector branch that `path` names without an index. A vector branch
    /// is declared element by element, as a bus is bit by bit: its name alone is no item
    /// and resolves to nothing. A name that does resolve is what was declared with it (in
    /// a block of the module), and no vector branch.
    fn bare_vector_branch(&self, stmt: StmtId, path: &Path) -> Option<Name> {
        let name = path.as_ident()?;
        self.find_vector_branch(&name)?;
        let declared = self.body.stmt_scopes[stmt].resolve_path(self.db.upcast(), path).is_ok();
        (!declared).then_some(name)
    }

    /// An element of the vector branch `vector`: `br[2]`. An access function takes one
    /// element of a vector, which one index selects. "The index must be a constant
    /// expression, though it may include genvar variables." (Verilog-AMS 2023, 5.5.2) The
    /// index is what that of a bit of a bus is: an integer that is known when the module
    /// is compiled, which is a literal here (`collect_bus_index` lowers a genvar
    /// expression to its value). The element is the branch that the module declares with
    /// the name of the vector branch and the index (`item_tree::Branch::elem`).
    fn infere_vector_branch_elem(
        &mut self,
        stmt: StmtId,
        expr: ExprId,
        vector: &BusDecl,
        indices: &[ExprId],
    ) -> Option<Ty> {
        for &index in indices {
            self.infere_expr(stmt, index);
        }
        // a vector branch has one range
        let &[index] = indices else {
            self.result.diagnostics.push(InferenceDiagnostic::ArrayIndexCount {
                expr,
                name: vector.base_name.clone(),
                ranges: 1,
                indices: indices.len(),
                whole: None,
            });
            return None;
        };
        let idx = match self.body.exprs[index] {
            Expr::Literal(Literal::Int(i)) => Some(i),
            Expr::UnaryOp { expr: inner, op: UnaryOp::Neg } => match self.body.exprs[inner] {
                Expr::Literal(Literal::Int(i)) => Some(-i),
                _ => None,
            },
            _ => None,
        };
        let Some(idx) = idx else {
            self.result
                .diagnostics
                .push(InferenceDiagnostic::NonConstantVectorBranchIndex { expr });
            return None;
        };
        if !vector.contains_bit(idx) {
            self.result.diagnostics.push(InferenceDiagnostic::VectorBranchIndexOutOfRange {
                expr,
                index: idx,
                msb: vector.msb,
                lsb: vector.lsb,
                ranged: self.has_declared_range(vector),
            });
            return None;
        }
        // The element is an item of the module, whatever a block around the statement
        // declares. Anything but a branch is another declaration with the name of the
        // element, which was reported where it is.
        let DefWithBodyId::ModuleId { module, .. } = self.owner else { return None };
        let scope = module.lookup(self.db.upcast()).scope;
        let elem = Path::new_ident(vector.bit_name(idx));
        let branch: BranchId = scope.resolve_item_path(self.db.upcast(), &elem).ok()?;
        Some(Ty::Branch(branch))
    }

    fn infere_bit_select(
        &mut self,
        stmt: StmtId,
        expr: ExprId,
        base: &Path,
        indices: &[ExprId],
    ) -> Option<Ty> {
        let Some(base_name) = base.as_ident() else {
            return self.infere_bit_select_of_path(stmt, expr, base, indices);
        };
        if self.refused_branch(stmt, base) {
            // an index is an expression like any other
            for &index in indices {
                self.infere_expr(stmt, index);
            }
            self.refused_uses.insert(expr);
            return None;
        }

        // a bus (the bits are nodes) or an array (the elements are variables or parameters)
        let bus = self.find_bus(&base_name);
        let array = match bus {
            Some(_) => None,
            None => self.find_array(stmt, &base_name),
        };
        if bus.is_none() && array.is_none() {
            // or a vector branch (the elements are branches)
            if let Some(vector) = self.find_vector_branch(&base_name) {
                return self.infere_vector_branch_elem(stmt, expr, &vector, indices);
            }
            // Not a known bus/array: resolve normally so an ordinary "unresolved identifier"
            // diagnostic is produced (e.g. for a genuine typo), rather than a bus-specific one.
            self.resolve_path(stmt, expr, base)?;
            // a name that is declared but is no bus/array (a named event, a scalar) has no bits
            self.result.diagnostics.push(InferenceDiagnostic::InvalidBusReference { expr });
            return None;
        }

        // one index for each range: a bus has one range, an array one or more
        let ranges: Vec<(i32, i32)> = match (&bus, &array) {
            (Some(bus), _) => vec![(bus.msb, bus.lsb)],
            (None, Some(array)) => array.dims.ranges().to_vec(),
            (None, None) => unreachable!(),
        };
        if indices.len() != ranges.len() {
            for &index in indices {
                self.infere_expr(stmt, index);
            }
            self.result.diagnostics.push(InferenceDiagnostic::ArrayIndexCount {
                expr,
                name: base_name,
                ranges: ranges.len(),
                indices: indices.len(),
                whole: None,
            });
            return None;
        }

        // An index is type-checked like any other expression (e.g. so a bad sub-expression
        // still gets ordinary diagnostics). The index of a bus must also constant-fold to an
        // integer: the nodes of a branch are fixed when the module is compiled. An index
        // of an array that is no constant selects when the module runs.
        let mut consts: Vec<Option<i32>> = Vec::with_capacity(indices.len());
        let mut failed = false;
        for (&index, &(left, right)) in indices.iter().zip(&ranges) {
            let index_ty = self.infere_expr(stmt, index);
            let idx = match self.body.exprs[index] {
                Expr::Literal(Literal::Int(i)) => Some(i),
                Expr::UnaryOp { expr: inner, op: UnaryOp::Neg } => match self.body.exprs[inner] {
                    Expr::Literal(Literal::Int(i)) => Some(-i),
                    _ => None,
                },
                _ => None,
            };
            match idx {
                Some(idx) => {
                    if idx < left.min(right) || idx > left.max(right) {
                        self.result.diagnostics.push(InferenceDiagnostic::BitSelectOutOfRange {
                            expr,
                            index: idx,
                            msb: left,
                            lsb: right,
                            array: array.is_some(),
                        });
                        failed = true;
                    }
                }
                None if array.is_none() => {
                    self.result
                        .diagnostics
                        .push(InferenceDiagnostic::NonConstantBitSelectIndex { expr });
                    return None;
                }
                None => {
                    // "variable_identifier [ analog_expression ]" (Syntax 5-7): an element
                    // that is selected when the module runs. The index is an integer.
                    let req = Cow::Borrowed(&[TyRequirement::Val(Type::Integer)][..]);
                    let is_int = index_ty.and_then(|ty| self.expect::<false>(index, None, ty, req));
                    failed |= is_int.is_none();
                }
            }
            consts.push(idx);
        }
        if failed {
            return None;
        }

        if let Some(array) = array.filter(|_| consts.iter().any(Option::is_none)) {
            // the constant indices leave a part of the array (all of it if there is none);
            // the others select in it, by their ranges
            let all = array.elements(self.db.upcast());
            let elems = if consts.iter().all(Option::is_none) {
                all.clone()
            } else {
                let kept: Vec<usize> = (0..array.len())
                    .filter(|&pos| {
                        let at = array.dims.indices(pos);
                        consts.iter().zip(&at).all(|(idx, at)| idx.map_or(true, |idx| idx == *at))
                    })
                    .map(|pos| pos as usize)
                    .collect();
                match &all {
                    ArrayElems::Vars(all) => {
                        ArrayElems::Vars(kept.iter().map(|&pos| all[pos]).collect())
                    }
                    ArrayElems::Params(all) => {
                        ArrayElems::Params(kept.iter().map(|&pos| all[pos]).collect())
                    }
                }
            };
            if elems.len() > MAX_ARRAY_INDEX_LEN as usize {
                self.result.diagnostics.push(InferenceDiagnostic::ArrayIndexTooLong {
                    expr,
                    len: elems.len(),
                    of: all.len(),
                });
            }
            let run_time = |it: (usize, &Option<i32>)| it.1.is_none().then_some(it.0);
            let select = ArraySelect {
                dims: consts.iter().enumerate().filter_map(run_time).map(|at| ranges[at]).collect(),
                elems,
                indices: consts
                    .iter()
                    .enumerate()
                    .filter_map(run_time)
                    .map(|at| indices[at])
                    .collect(),
            };
            self.result.array_selects.insert(expr, select);
            return Some(match array.first {
                ArrayElemId::Var(first) => Ty::VarElem(self.db.var_data(first).ty.clone()),
                // the value of one of the parameters: nothing that can be assigned. The
                // type of an array parameter is declared (an array without one was
                // reported with its declaration).
                ArrayElemId::Param(first) => {
                    Ty::Val(self.db.param_data(first).ty.clone().unwrap_or(Type::Err))
                }
            });
        }

        // all indices are constants: the node, the variable or the parameter of that name
        let consts: Vec<i32> = consts.into_iter().flatten().collect();
        let synth_path = Path::new_ident(hir_def::ArrayDims::elem_name(&base_name, &consts));
        match self.resolve_path(stmt, expr, &synth_path)? {
            ScopeDefItem::NodeId(node) => Some(Ty::Node(node)),
            ScopeDefItem::VarId(var) => Some(Ty::Var(self.db.var_data(var).ty.clone(), var)),
            ScopeDefItem::ParamId(param) => Some(Ty::Param(self.param_ty(param), param)),
            _ => None,
        }
    }

    /// A bit of a bus, an element of an array or an element of a vector branch, by a path:
    /// `x1.w[1]` is the bit 1 of the bus `w` of the instance `x1`, and `top.w[1]` in `top`
    /// the bit of its own bus. The bits of a bus, the elements of an array and the elements
    /// of a vector branch are items of their scope, each with the name of the bus, the
    /// array or the vector branch and its index: the path leads to that one. The index is
    /// an integer literal, as that of a bus is.
    fn infere_bit_select_of_path(
        &mut self,
        stmt: StmtId,
        expr: ExprId,
        base: &Path,
        indices: &[ExprId],
    ) -> Option<Ty> {
        let mut consts = Vec::with_capacity(indices.len());
        for &index in indices {
            self.infere_expr(stmt, index);
            let idx = match self.body.exprs[index] {
                Expr::Literal(Literal::Int(i)) => Some(i),
                Expr::UnaryOp { expr: inner, op: UnaryOp::Neg } => match self.body.exprs[inner] {
                    Expr::Literal(Literal::Int(i)) => Some(-i),
                    _ => None,
                },
                _ => None,
            };
            let Some(idx) = idx else {
                self.result
                    .diagnostics
                    .push(InferenceDiagnostic::NonConstantBitSelectIndex { expr });
                return None;
            };
            consts.push(idx);
        }
        let (name, front) = base.segments.split_last()?;
        // A vector branch of this module by its path (`top.br[0]` in `top`) is what it is
        // by its name: a use of one whose declaration was refused is no error of its own,
        // and an index outside the range on its name is reported with that range. (Without
        // a range on the name, the path to an element that is not there says what the path
        // to a bit of a bus that is not there says: `br[4]` was not found in `top`.)
        let front_path = Path { is_root_path: base.is_root_path, segments: front.to_vec() };
        if self.is_own_module(stmt, &front_path) {
            if self.is_refused_branch(name) {
                self.refused_uses.insert(expr);
                return None;
            }
            let vector = self.find_vector_branch(name).filter(|it| self.has_declared_range(it));
            if let (Some(vector), &[idx]) = (vector, &consts[..]) {
                if !vector.contains_bit(idx) {
                    self.result.diagnostics.push(
                        InferenceDiagnostic::VectorBranchIndexOutOfRange {
                            expr,
                            index: idx,
                            msb: vector.msb,
                            lsb: vector.lsb,
                            ranged: true,
                        },
                    );
                    return None;
                }
            }
        }
        let mut segments = front.to_vec();
        segments.push(hir_def::ArrayDims::elem_name(name, &consts));
        let path = Path { is_root_path: base.is_root_path, segments };
        match self.resolve_path(stmt, expr, &path)? {
            ScopeDefItem::NodeId(node) => Some(Ty::Node(node)),
            ScopeDefItem::VarId(var) => Some(Ty::Var(self.db.var_data(var).ty.clone(), var)),
            ScopeDefItem::ParamId(param) => Some(Ty::Param(self.param_ty(param), param)),
            // an element of a vector branch (`top.br[1]`): "hierarchical_branch_identifier [
            // constant_expression ]" (Verilog-AMS 2023, Syntax 5-3)
            ScopeDefItem::BranchId(branch) if self.db.branch_data(branch).elem.is_some() => {
                Some(Ty::Branch(branch))
            }
            _ => {
                self.result.diagnostics.push(InferenceDiagnostic::InvalidBusReference { expr });
                None
            }
        }
    }

    fn resolve_item_path<T: ScopeDefItemKind>(
        &mut self,
        stmt: StmtId,
        expr: ExprId,
        path: &Path,
    ) -> Option<T> {
        match self.body.stmt_scopes[stmt].resolve_item_path(self.db.upcast(), path) {
            Ok(_) if self.out_of_module(stmt, expr, path) => None,
            Ok(item) => Some(item),
            Err(err) => {
                self.result.diagnostics.push(InferenceDiagnostic::PathResolveError { err, expr });
                None
            }
        }
    }

    // fn collect_fmt_literal(&mut self, stmt: StmtId, args: &[ExprId]){
    //     self.body
    // }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InferenceDiagnostic {
    InvalidAssignDst {
        e: ExprId,
        maybe_different_operand: Option<ast::AssignOp>,
        assignment_kind: ast::AssignOp,
    },
    PathResolveError {
        err: PathResolveError,
        expr: ExprId,
    },
    ArgCntMismatch {
        expected: usize,
        found: usize,
        expr: ExprId,
        exact: bool,
    },

    ExpectedProbe {
        e: ExprId,
    },

    /// The flow into a port (`I(<a>)`, or a port branch that is declared) as the
    /// destination of a contribution or of an indirect branch assignment. "The port access
    /// function shall not be used on the left side of a contribution operator <+."
    /// (Verilog-AMS 2023, 5.4.3)
    PortFlowDst {
        e: ExprId,
        assignment_kind: ast::AssignOp,
    },

    /// An event expression that is neither a global event, the call of an
    /// event function nor the name of a named event
    UnsupportedEvent {
        expr: ExprId,
    },

    IndirectAssignRequiresEquality {
        e: ExprId,
    },

    /// A bus bit-select (`bus[i]`) was used but `bus` is not a known vectored net/port.
    InvalidBusReference {
        expr: ExprId,
    },

    /// A bus bit-select index was not a compile-time-constant integer literal.
    NonConstantBitSelectIndex {
        expr: ExprId,
    },

    /// A bus bit-select index was outside the bus's declared `[msb:lsb]` width.
    BitSelectOutOfRange {
        expr: ExprId,
        index: i32,
        msb: i32,
        lsb: i32,
        /// of an array variable, not of a bus
        array: bool,
    },

    /// A vectored net/port was referenced by its base name without a bit-select, or an
    /// array without an index. `ranges` is the number of ranges of the array (1 for a bus).
    BareBusReference {
        expr: ExprId,
        name: Name,
        ranges: usize,
    },

    /// A vector branch (`branch (a, b) br;` with a bus as a terminal) was referenced by
    /// its name without an index: an access function takes one element of it.
    BareVectorBranchReference {
        expr: ExprId,
        name: Name,
    },

    /// The index of an element of a vector branch is no integer that is known when the
    /// module is compiled.
    NonConstantVectorBranchIndex {
        expr: ExprId,
    },

    /// The index of an element of a vector branch is outside the range `[msb:lsb]` of
    /// its elements (`Module::vector_branches`). `ranged`: the range is that on the name
    /// of the branch in its declaration; without one a vector branch is indexed from 0.
    VectorBranchIndexOutOfRange {
        expr: ExprId,
        index: i32,
        msb: i32,
        lsb: i32,
        ranged: bool,
    },

    /// `expr` is an element that its indices select when the module runs among `len`
    /// elements of an array of `of` elements: more than `MAX_ARRAY_INDEX_LEN`. `len` is
    /// less than `of` if the array has more than one range and an index of `expr` is a
    /// constant.
    ArrayIndexTooLong {
        expr: ExprId,
        len: usize,
        of: usize,
    },

    /// `expr` names the bus or the array `name`, which has `ranges` ranges, with `indices`
    /// indices: an element has one index for each range. `whole` is `Some` where the
    /// array is named as a whole in a place that takes an array with that many ranges
    /// (the coefficients of a Laplace filter: one).
    ArrayIndexCount {
        expr: ExprId,
        name: Name,
        ranges: usize,
        indices: usize,
        whole: Option<usize>,
    },

    /// `val` is given to the argument `arg` of the analog function `func`, which is an
    /// array, and is not what such an argument takes.
    ArrayArgMismatch {
        val: ExprId,
        func: FunctionId,
        arg: LocalFunctionArgId,
        err: ArrayArgError,
    },
    /// The call `expr` of `$table_model` is none: `arg` is the argument that shows it.
    TableModel {
        expr: ExprId,
        arg: Option<ExprId>,
        err: TableModelError,
    },
    /// The call `expr` of `noise_table`, or of `noise_table_log` if `log`, is none: `arg`
    /// is the argument that shows it.
    NoiseTable {
        expr: ExprId,
        arg: ExprId,
        log: bool,
        err: NoiseTableError,
    },
    /// The function `func` that `$limit` calls at `expr` has an argument that is an array.
    LimitFunctionArrayArg {
        expr: ExprId,
        func: FunctionId,
    },
    /// `dst = val;` where `dst` names an array variable as a whole and `val` is not what
    /// it can be assigned.
    ArrayAssignMismatch {
        dst: ExprId,
        val: ExprId,
        err: ArrayAssignError,
    },

    InvalidLimitFunction {
        expr: ExprId,
        func: FunctionId,
        invalid_arg0: bool,
        invalid_arg1: bool,
        invalid_ret: bool,
        output_args: Vec<LocalFunctionArgId>,
    },

    DisplayTypeMismatch {
        err: TypeMismatch,
        fmt_lit: ExprId,
        lit_range: TextRange,
        lint_ctx: Option<StmtId>,
    },

    /// A conversion of a format of the display task `task` has no value
    MissingFmtArg {
        task: BuiltIn,
        fmt_lit: ExprId,
        lit_range: TextRange,
    },

    InvalidFmtSpecifierChar {
        fmt_lit: ExprId,
        lit_range: TextRange,
        err_char: char,
        candidates: Vec<char>,
    },

    /// The field width or the precision of a format specification is larger than
    /// [`MAX_FMT_FIELD`](fmt_parser::MAX_FMT_FIELD)
    FmtSpecifierFieldTooLarge {
        fmt_lit: ExprId,
        lit_range: TextRange,
        val: u64,
        precision: bool,
    },

    /// An assignment pattern as an argument of a display task
    DisplayPatternArg {
        expr: ExprId,
    },

    /// The format of `$sformat` is no string literal
    SformatFormat {
        expr: ExprId,
    },

    /// A value of `$sformat` that no conversion of its format takes: the first of them
    SformatSurplusArg {
        expr: ExprId,
    },

    InvalidFmtSpecifierEnd {
        fmt_lit: ExprId,
        lit_range: TextRange,
    },

    /// The format of `$sscanf` is no string literal
    ScanFormat {
        expr: ExprId,
    },

    /// A conversion specification of the format of `$sscanf` that is not read
    ScanConversion {
        fmt_lit: ExprId,
        lit_range: TextRange,
        err: ScanFormatError,
    },

    /// A conversion of the format of `$sscanf` that assigns and has no destination: the
    /// first of them
    ScanMissingDst {
        fmt_lit: ExprId,
        lit_range: TextRange,
    },

    TypeMismatch(TypeMismatch),
    SignatureMismatch(SignatureMismatch),
    ArrayTypeMismatch(ArrayTypeMismatch),
    InvalidUnknown {
        e: ExprId,
    },
    NonStandardUnknown {
        e: ExprId,
        stmt: StmtId,
    },
}

impl_from!(TypeMismatch,SignatureMismatch, ArrayTypeMismatch for InferenceDiagnostic);
