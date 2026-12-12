use std::borrow::Cow;
use std::mem;
use std::sync::Arc;

use ahash::{AHashMap, AHashSet};
use arena::ArenaMap;
use hir_def::body::Body;
use hir_def::db::HirDefDB;
use hir_def::expr::{CaseCond, Event, Literal};
use hir_def::item_tree::MAX_ARRAY_INDEX_LEN;
use hir_def::nameres::diagnostics::PathResolveError;
use hir_def::nameres::{
    ArrayDecl, ArrayElemId, ArrayElems, NatureAccess, ResolvedPath, ScopeDefItem, ScopeDefItemKind,
};
use hir_def::{
    BranchId, BuiltIn, BusDecl, DefWithBodyId, Expr, ExprId, FunctionArgLoc, FunctionId,
    LocalFunctionArgId, Lookup, NatureId, NodeId, ParamSysFun, Path, Stmt, StmtId, Type, VarId,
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
    NATURE_ACCESS_NODE_GND, NATURE_ACCESS_PORT_FLOW,
};
use crate::db::{Alias, HirTyDB};
use crate::diagnostics::{ArrayTypeMismatch, SignatureMismatch, TypeMismatch};
use crate::inference::fmt_parser::parse_real_fmt_spec;
use crate::lower::{nets_access, BranchTy, DisciplineAccess};
use crate::types::{default_return_ty, BuiltinInfo, Signature, SignatureData, Ty, TyRequirement};

mod fmt_parser;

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
    pub diagnostics: Vec<InferenceDiagnostic>,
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
    /// An assignment pattern: the list `vals`, `repeat` times (`'{repeat{...}}`; 1 without
    /// a replication), which is one value for each element. A value is evaluated once and
    /// converted like one that is assigned to the element (`InferenceResult::casts`).
    Pattern { vals: Vec<ExprId>, repeat: u32 },
    /// Another array with as many elements of the same type, from its left bound to its
    /// right one. The expression that names it is in `InferenceResult::array_refs` too.
    Array(ArrayElems),
}

/// Why an array is not assigned what stands on the right-hand side (`ArrayAssignMismatch`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ArrayAssignError {
    /// An assignment pattern with another number of values.
    Values { expected: usize, found: u64 },
    /// An array with another number of elements.
    Len { expected: usize, found: usize },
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
    /// An array with another number of elements.
    Len { expected: usize, found: usize },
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

/// `array[index]` with an index that is only known when the module runs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArraySelect {
    /// The bounds of the array as declared.
    pub left: i32,
    pub right: i32,
    /// The elements from the left bound to the right one: variables, or parameters, which
    /// are read only.
    pub elems: ArrayElems,
    pub index: ExprId,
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
        let assigned = |vars: &mut Vec<VarId>, expr: ExprId| match body.exprs[expr] {
            // an assignment pattern of variables, as an output argument that is an array
            Expr::Array { ref vals, .. } => {
                for &val in vals {
                    assigned_one(vars, val)
                }
            }
            _ => assigned_one(vars, expr),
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
            expr_stmt_ty: None,
            owner: id,
        };
        ctx.expr_stmt_ty = match id {
            DefWithBodyId::ParamId(param) => match &db.param_data(param).ty {
                Some(ty) => Some(ty.clone()),
                // parameter type is inferred if omitted
                None => ctx
                    .infere_expr(body.entry_stmts[0], db.param_exprs(param).default)
                    .and_then(|ty| ty.to_value()),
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
    /// A Body that only represent expressions have expr stmts as entry_stmts.
    /// These need to be type checked properly.
    /// For behavioural (anlog body and function) and untype (nature attr)
    /// bodys this is simply none
    expr_stmt_ty: Option<Type>,
    owner: DefWithBodyId,
}

impl Ctx<'_> {
    pub fn infere_stmt(&mut self, stmt: StmtId) {
        match self.body.stmts[stmt] {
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
                    // is not a value (a named event, a net) can not stand here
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
                (None, db.param_ty(first))
            }
        };
        let len = array.len() as usize;
        let mismatch = |err| InferenceDiagnostic::ArrayAssignMismatch { dst, val, err };

        let src = match self.body.exprs[val] {
            Expr::Array { ref vals, repeat } => {
                for &val in vals {
                    self.infere_assignment(stmt, val, Some(elem_ty.clone()));
                }
                let found = vals.len() as u64 * u64::from(repeat);
                if found != len as u64 {
                    let err = ArrayAssignError::Values { expected: len, found };
                    self.result.diagnostics.push(mismatch(err));
                    return;
                }
                ArrayAssignSrc::Pattern { vals: vals.clone(), repeat }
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
                    ArrayElemId::Param(first) => db.param_ty(first),
                };
                if !src_ty.is_semantically_equivalent(&elem_ty) {
                    let err = ArrayAssignError::ElemTy { expected: elem_ty, found: src_ty };
                    self.result.diagnostics.push(mismatch(err));
                    return;
                }
                if src.len() != array.len() {
                    let err = ArrayAssignError::Len { expected: len, found: src.len() as usize };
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
                    NATURE_ACCESS_BRANCH => BranchWrite::Named(args[0].unwrap_branch()),
                    NATURE_ACCESS_NODES => BranchWrite::Unnamed {
                        hi: args[0].unwrap_node(),
                        lo: Some(args[1].unwrap_node()),
                    },

                    NATURE_ACCESS_NODE_GND => {
                        BranchWrite::Unnamed { hi: args[0].unwrap_node(), lo: None }
                    }

                    NATURE_ACCESS_PORT_FLOW => {
                        self.result.diagnostics.push(InferenceDiagnostic::InvalidAssignDst {
                            e: expr,
                            maybe_different_operand: None,
                            assignment_kind,
                        });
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
                self.result.diagnostics.push(InferenceDiagnostic::InvalidAssignDst {
                    e: expr,
                    maybe_different_operand: None,
                    assignment_kind,
                });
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
                let port = self.resolve_item_path(stmt, expr, path)?;
                Ty::PortFlow(port)
            }

            Expr::Path { ref path, port: false } => {
                if let Some(name) = path.as_ident() {
                    let array = self.find_array(stmt, &name);
                    if let Some(ArrayDecl { first: ArrayElemId::Param(first), .. }) = array {
                        // an array parameter is given or not as a whole: for `$param_given`
                        // it is its first element, all of them are set at once
                        if self.whole_array_params.contains(&expr) {
                            let ty = Ty::Param(self.db.param_ty(first), first);
                            self.result.expr_types[expr] = ty.clone();
                            return Some(ty);
                        }
                    }
                    if self.find_bus(&name).is_some() || array.is_some() {
                        self.result
                            .diagnostics
                            .push(InferenceDiagnostic::BareBusReference { expr, name });
                        return None;
                    }
                }
                match self.resolve_path(stmt, expr, path)? {
                    ScopeDefItem::BlockId(_)
                    | ScopeDefItem::ModuleId(_)
                    | ScopeDefItem::InstantiationId(_) => Ty::Scope,
                    ScopeDefItem::NatureId(nature) => Ty::Nature(nature),
                    ScopeDefItem::DisciplineId(discipline) => Ty::Discipline(discipline),
                    ScopeDefItem::NodeId(node) => Ty::Node(node),
                    ScopeDefItem::VarId(var) => Ty::Var(self.db.var_data(var).ty.clone(), var),
                    ScopeDefItem::ParamId(param) => Ty::Param(self.db.param_ty(param), param),
                    ScopeDefItem::AliasParamId(param) => match self.db.resolve_alias(param)? {
                        Alias::Cycel => return None,
                        Alias::Param(param) => Ty::Param(self.db.param_ty(param), param),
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

            Expr::BitSelect { ref base, index } => {
                self.infere_bit_select(stmt, expr, base, index)?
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
                TyRequirement::Val(arg.ty.clone())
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
        let mismatch = |err| InferenceDiagnostic::ArrayArgMismatch { val, func, arg, err };

        match self.body.exprs[val] {
            Expr::Array { ref vals, repeat } => {
                for &elem in vals {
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
                let found = vals.len() as u64 * u64::from(repeat);
                if found != len as u64 {
                    let err = ArrayArgError::Values { expected: len, found };
                    self.result.diagnostics.push(mismatch(err));
                } else if is_output && repeat != 1 {
                    self.result.diagnostics.push(mismatch(ArrayArgError::RepeatedOutput));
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
                let src_ty = match src.first {
                    ArrayElemId::Var(first) => db.var_data(first).ty.clone(),
                    ArrayElemId::Param(first) => db.param_ty(first),
                };
                if !src_ty.is_semantically_equivalent(&elem_ty) {
                    let err = ArrayArgError::ElemTy { expected: elem_ty, found: src_ty };
                    self.result.diagnostics.push(mismatch(err));
                    return;
                }
                if src.len() != array.len() {
                    let err = ArrayArgError::Len { expected: len, found: src.len() as usize };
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

        if info.max_args.map_or(false, |max_args| max_args < args.len()) {
            self.result.diagnostics.push(InferenceDiagnostic::ArgCntMismatch {
                expected: info.min_args,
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

            BuiltIn::limit => {
                if args.len() >= 2 {
                    infere_args = &args[0..2];
                }
                Cow::Borrowed(TiSlice::from_ref(info.signatures))
            }

            BuiltIn::param_given => {
                self.whole_array_params.insert(args[0]);
                Cow::Borrowed(TiSlice::from_ref(info.signatures))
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
            | BuiltIn::fatal => self.infere_display(stmt, args),

            _ => (),
        }

        (Some(ty), valid)
    }

    fn check_display_dynamic_arg(&mut self, fmt_expr: ExprId, arg: Option<ExprId>, off: TextSize) {
        let arg = if let Some(arg) = arg {
            arg
        } else {
            self.result.diagnostics.push(InferenceDiagnostic::MissingFmtArg {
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
        fmt_expr: ExprId,
        arg: Option<ExprId>,
        lit_range: TextRange,
        ty: Type,
    ) {
        let arg = if let Some(arg) = arg {
            arg
        } else {
            self.result
                .diagnostics
                .push(InferenceDiagnostic::MissingFmtArg { fmt_lit: fmt_expr, lit_range });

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

    fn infere_display(&mut self, stmt: StmtId, args: &[ExprId]) {
        let mut i = 0;
        while let Some(fmt_expr) = args.get(i) {
            i += 1;
            if let Expr::Literal(Literal::String(ref lit)) = self.body.exprs[*fmt_expr] {
                let mut chars = lit.char_indices();
                while let Some((start, c)) = chars.next() {
                    if c == '%' {
                        let pos = chars.next();
                        let mut end: TextSize = (start + 2).try_into().unwrap();
                        let ty = match pos.map(|(_, c)| c) {
                            Some('%' | 'm' | 'M' | 'l' | 'L') => continue, // escape sequences, always correct
                            Some('d' | 'D' | 'h' | 'H' | 'o' | 'O' | 'b' | 'B' | 'c' | 'C') => {
                                Type::Integer
                            }
                            Some('s' | 'S') => Type::String,
                            _ => {
                                let res =
                                    parse_real_fmt_spec(start as u32, *fmt_expr, pos, &mut chars);
                                if let Some(err) = res.err {
                                    self.result.diagnostics.push(err);
                                    i += 1 + res.dynamic_args.len();
                                    continue;
                                }

                                for pos in res.dynamic_args {
                                    self.check_display_dynamic_arg(
                                        *fmt_expr,
                                        args.get(i).copied(),
                                        pos,
                                    );
                                    i += 1;
                                }

                                end = res.end;
                                Type::Real
                            }
                        };

                        let arg = args.get(i).copied();
                        let range = TextRange::new(start.try_into().unwrap(), end);
                        self.check_display_arg_val(stmt, *fmt_expr, arg, range, ty);

                        i += 1;
                    }
                }
            }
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
        if let Some(ty) = self.infere_expr(stmt, val) {
            self.expect::<false>(expr, None, ty, Cow::Borrowed(&[TyRequirement::Val(Type::Real)]));
        }

        let ty = self.infere_expr(stmt, unknown);
        if ty.is_some() {
            let (call, signature) = match (
                self.result.resolved_calls.get(&unknown),
                self.result.resolved_signatures.get(&unknown),
            ) {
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
                (BuiltIn::flow, NATURE_ACCESS_BRANCH) => DDX_FLOW,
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
            self.result.expr_types[arg] = ty.clone();
            return Some(ty);
        }

        if let Expr::Path { ref path, port: false } = self.body.exprs[arg] {
            if let Some(name) = path.as_ident() {
                if let Some(array) = self.find_array(stmt, &name) {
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

    /// The type of the assignment pattern with the list `args`, which stands `repeat`
    /// times (`'{repeat{...}}`): each value of the list is looked at once.
    fn infere_array(&mut self, stmt: StmtId, args: &[ExprId], repeat: u32) -> Option<Ty> {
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
                }
                res
            })
        };

        let mut iter = args.iter();
        let (ty, first_expr) = loop {
            let arg = match iter.next() {
                Some(arg) => arg,
                None => return None,
            };

            if let Some(ty) = infere_value_ty(self, *arg) {
                break (ty, *arg);
            }
        };

        let ty = iter.fold(ty, |ty, arg| {
            let arg_ty = match infere_value_ty(self, *arg) {
                Some(arg_ty) => arg_ty,
                None => return ty,
            };
            match ty.union(&arg_ty) {
                Some(ty) => ty,
                None => {
                    self.result.diagnostics.push(
                        ArrayTypeMismatch {
                            expected: ty.clone(),
                            found_ty: arg_ty,
                            found_expr: *arg,
                            expected_expr: first_expr,
                        }
                        .into(),
                    );
                    ty
                }
            }
        });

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
            | BinaryOp::GreaterTest => SignatureData::NUMERIC_COMPARISON,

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
        let mut valid_args = true;

        let mut candidates: Vec<_> = signatures.keys().collect();
        let mut new_candidates = Vec::new();
        let mut errors = Vec::new();
        for (i, (arg, ty)) in zip(args, &arg_types).enumerate() {
            if let Some(ty) = ty {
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
                    debug_assert_ne!(&candidate_types, &[]);
                    errors.push(TypeMismatch {
                        expected: Cow::from(candidate_types),
                        found_ty: ty.clone(),
                        expr: *arg,
                    });
                } else {
                    mem::swap(&mut new_candidates, &mut candidates)
                }
            } else {
                valid_args = false;
            }
        }

        candidates.retain(|sig| signatures[*sig].args.len() == args.len());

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
            None => self
                .result
                .diagnostics
                .push(TypeMismatch { expected: req, found_ty: ty, expr }.into()),
        }

        res
    }

    fn resolve_path(&mut self, stmt: StmtId, expr: ExprId, path: &Path) -> Option<ScopeDefItem> {
        let resolved_path = match self.body.stmt_scopes[stmt].resolve_path(self.db.upcast(), path) {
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

    fn infere_bit_select(
        &mut self,
        stmt: StmtId,
        expr: ExprId,
        base: &Path,
        index: ExprId,
    ) -> Option<Ty> {
        let Some(base_name) = base.as_ident() else {
            self.result.diagnostics.push(InferenceDiagnostic::InvalidBusReference { expr });
            return None;
        };

        // a bus (the bits are nodes) or an array (the elements are variables or parameters)
        let bus = self.find_bus(&base_name);
        let array = match bus {
            Some(_) => None,
            None => self.find_array(stmt, &base_name),
        };
        if bus.is_none() && array.is_none() {
            // Not a known bus/array: resolve normally so an ordinary "unresolved identifier"
            // diagnostic is produced (e.g. for a genuine typo), rather than a bus-specific one.
            self.resolve_path(stmt, expr, base)?;
            // a name that is declared but is no bus/array (a named event, a scalar) has no bits
            self.result.diagnostics.push(InferenceDiagnostic::InvalidBusReference { expr });
            return None;
        }

        // The index is type-checked like any other expression (e.g. so a bad sub-expression
        // still gets ordinary diagnostics). The index of a bus must also constant-fold to an
        // integer: the nodes of a branch are fixed when the module is compiled.
        let index_ty = self.infere_expr(stmt, index);
        let idx = match self.body.exprs[index] {
            Expr::Literal(Literal::Int(i)) => Some(i),
            Expr::UnaryOp { expr: inner, op: UnaryOp::Neg } => match self.body.exprs[inner] {
                Expr::Literal(Literal::Int(i)) => Some(-i),
                _ => None,
            },
            _ => None,
        };
        let Some(idx) = idx else {
            let Some(array) = array else {
                self.result
                    .diagnostics
                    .push(InferenceDiagnostic::NonConstantBitSelectIndex { expr });
                return None;
            };
            // "variable_identifier [ analog_expression ]" (Syntax 5-7): an element that is
            // selected when the module runs. The index is an integer.
            self.expect::<false>(
                index,
                None,
                index_ty?,
                Cow::Borrowed(&[TyRequirement::Val(Type::Integer)]),
            )?;
            let elems = array.elements(self.db.upcast());
            if elems.len() > MAX_ARRAY_INDEX_LEN as usize {
                self.result
                    .diagnostics
                    .push(InferenceDiagnostic::ArrayIndexTooLong { expr, len: elems.len() });
            }
            let select = ArraySelect { left: array.left, right: array.right, elems, index };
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
        };

        let (in_range, left, right) = match (&bus, &array) {
            (Some(bus), _) => (bus.contains_bit(idx), bus.msb, bus.lsb),
            (None, Some(array)) => (array.contains(idx), array.left, array.right),
            (None, None) => unreachable!(),
        };
        if !in_range {
            self.result.diagnostics.push(InferenceDiagnostic::BitSelectOutOfRange {
                expr,
                index: idx,
                msb: left,
                lsb: right,
                array: array.is_some(),
            });
            return None;
        }

        let synth_path = Path::new_ident(hir_def::bus_bit_name(&base_name, idx));
        match self.resolve_path(stmt, expr, &synth_path)? {
            ScopeDefItem::NodeId(node) => Some(Ty::Node(node)),
            ScopeDefItem::VarId(var) => Some(Ty::Var(self.db.var_data(var).ty.clone(), var)),
            ScopeDefItem::ParamId(param) => Some(Ty::Param(self.db.param_ty(param), param)),
            _ => None,
        }
    }

    fn resolve_item_path<T: ScopeDefItemKind>(
        &mut self,
        stmt: StmtId,
        expr: ExprId,
        path: &Path,
    ) -> Option<T> {
        match self.body.stmt_scopes[stmt].resolve_item_path(self.db.upcast(), path) {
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

    /// A vectored net/port was referenced by its base name without a bit-select.
    BareBusReference {
        expr: ExprId,
        name: Name,
    },

    /// `expr` is an element that an index selects when the module runs of an array of
    /// `len` elements: more than `MAX_ARRAY_INDEX_LEN`.
    ArrayIndexTooLong {
        expr: ExprId,
        len: usize,
    },

    /// `val` is given to the argument `arg` of the analog function `func`, which is an
    /// array, and is not what such an argument takes.
    ArrayArgMismatch {
        val: ExprId,
        func: FunctionId,
        arg: LocalFunctionArgId,
        err: ArrayArgError,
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

    MissingFmtArg {
        fmt_lit: ExprId,
        lit_range: TextRange,
    },

    InvalidFmtSpecifierChar {
        fmt_lit: ExprId,
        lit_range: TextRange,
        err_char: char,
        candidates: &'static [char],
    },

    InvalidFmtSpecifierEnd {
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
