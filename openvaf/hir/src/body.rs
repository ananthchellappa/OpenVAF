use std::sync::Arc;

use basedb::BaseDB;
use hir_def::db::HirDefDB;
pub use hir_def::expr::{Event, GlobalEvent, MonitoredEvent};
use hir_def::nameres::{function_vars, ArrayElems};
use hir_def::DefWithBodyId;
pub use hir_def::{/*expr::CaseCond,*/ BuiltIn, Case, ExprId, Literal, ParamSysFun, StmtId, Type,};
use hir_ty::builtin::LIMIT_BUILTIN_FUNCTION;
use hir_ty::db::HirTyDB;
use hir_ty::inference;
use hir_ty::types::{Signature, Ty};
use syntax::ast;
pub use syntax::ast::{BinaryOp, UnaryOp};
use syntax::name::AsName;
use syntax::sourcemap::FileSpan;
use syntax::{AstNode, TextRange};

use crate::{
    Branch, BranchWrite, CompilationDB, Function, FunctionArg, NamedEvent, NatureAttribute, Node,
    Parameter, RandomForm, Variable,
};

#[derive(Debug, Clone)]
pub struct Body {
    id: DefWithBodyId,
    body: Arc<hir_def::body::Body>,
    infere: Arc<inference::InferenceResult>,
}
impl Body {
    pub(crate) fn new(id: DefWithBodyId, db: &CompilationDB) -> Body {
        Body { id, body: db.body(id), infere: db.inference_result(id) }
    }

    pub fn borrow(&self) -> BodyRef<'_> {
        BodyRef { id: self.id, body: &self.body, infere: &self.infere }
    }

    /// Kinds of all global events (`@(initial_step)`, `@(final_step)`) in this body
    pub fn global_events(&self) -> impl Iterator<Item = GlobalEvent> + '_ {
        self.body
            .stmts
            .iter()
            .filter_map(|stmt| match stmt {
                hir_def::Stmt::EventControl { events, .. } => Some(events),
                _ => None,
            })
            .flatten()
            .filter_map(|event| match event {
                Event::Global { kind, .. } => Some(*kind),
                _ => None,
            })
    }

    /// What the expressions of this body read of the parameters: the parameters, by their
    /// name, as an element of an array (all of them, where the index is not constant) and
    /// as the argument of `$param_given`, and whether one of the hierarchical system
    /// parameters is read (`$mfactor` and the like, Verilog-AMS 2023, 6.3.6). What an
    /// analog function reads that the body calls, itself or through the functions it
    /// calls, is read as if it stood in the body: a call is compiled in place.
    ///
    /// For the body of a parameter that is what its default value and its range are made
    /// of ("Parameter dependence", 6.3.4).
    pub fn params_read(&self, db: &CompilationDB) -> (Vec<Parameter>, bool) {
        let mut params: Vec<Parameter> = Vec::new();
        let mut sys_fun = false;
        let mut read = |id| {
            let param = Parameter { id };
            if !params.contains(&param) {
                params.push(param)
            }
        };
        // the functions that are called, each once: functions may call each other
        let mut functions = Vec::new();
        let mut bodies = vec![(self.body.clone(), self.infere.clone())];
        while let Some((body, infere)) = bodies.pop() {
            for (expr, _) in body.exprs.iter_enumerated() {
                if let Some(&Ty::Param(_, id)) = infere.expr_types.get(expr) {
                    read(id)
                }
                if let Some(ArrayElems::Params(ids)) = infere.array_refs.get(&expr) {
                    ids.iter().copied().for_each(&mut read)
                }
                if let Some(select) = infere.array_selects.get(&expr) {
                    if let ArrayElems::Params(ids) = &select.elems {
                        ids.iter().copied().for_each(&mut read)
                    }
                }
                match infere.resolved_calls.get(&expr) {
                    Some(inference::ResolvedFun::Param(_)) => sys_fun = true,
                    Some(&inference::ResolvedFun::User { func, .. })
                        if !functions.contains(&func) =>
                    {
                        functions.push(func);
                        // with the initial values of its variables, which a call starts
                        // with (`Function::variables`)
                        let vars = function_vars(db, func).into_iter().map(DefWithBodyId::from);
                        for id in vars.chain([DefWithBodyId::from(func)]) {
                            bodies.push((db.body(id), db.inference_result(id)))
                        }
                    }
                    _ => (),
                }
            }
        }
        (params, sys_fun)
    }

    /// The variables that the statement of an event assigns (`@(...) statement`), see
    /// [`InferenceResult::event_assigned_vars`](inference::InferenceResult::event_assigned_vars)
    pub fn event_assigned_vars(&self, db: &CompilationDB) -> Vec<Variable> {
        let vars = self.infere.event_assigned_vars(db, &self.body);
        vars.into_iter().map(|id| Variable { id }).collect()
    }
}

#[derive(Debug, Clone, Copy)]
pub struct BodyRef<'a> {
    id: DefWithBodyId,
    body: &'a Arc<hir_def::body::Body>,
    infere: &'a Arc<inference::InferenceResult>,
}

impl<'a> BodyRef<'a> {
    /// The body this reference points to
    pub fn to_body(&self) -> Body {
        Body { id: self.id, body: self.body.clone(), infere: self.infere.clone() }
    }

    /// Where the expression `expr` is written: the name of its file and its line, counted
    /// from 1. For a message that the module gives when it runs.
    ///
    /// The file is named without its directory: what the library has of it is then the
    /// same wherever the source is compiled, and the library carries nothing of the
    /// directories of whoever compiled it.
    pub fn expr_location(&self, db: &CompilationDB, expr: ExprId) -> Option<(String, u32)> {
        let root_file = db.compilation_unit().root_file();
        let src = db.body_source_map(self.id).expr_map_back[expr].as_ref()?.range();
        let span = db.parse(root_file).to_file_span(src, &db.sourcemap(root_file));
        let line = db.line_index(span.file).line_col(span.range.start()).line;
        let path = db.file_path(span.file);
        Some((path.name().unwrap_or_else(|| path.to_string()), line + 1))
    }

    /// Where the expression `expr` is written: its file and its place there. For a message
    /// of the compiler about the expression.
    pub fn expr_span(&self, db: &CompilationDB, expr: ExprId) -> Option<FileSpan> {
        let root_file = db.compilation_unit().root_file();
        let src = db.body_source_map(self.id).expr_map_back[expr].as_ref()?.range();
        Some(db.parse(root_file).to_file_span(src, &db.sourcemap(root_file)))
    }

    /// What `%m` prints behind the name of the instance of the simulator in the display
    /// task whose text is the string `expr`: one `.name` for each level between the
    /// compiled module and the task that is known here. "the hierarchical name of the
    /// module, task, function, or named block which invokes the system task" (Verilog-AMS
    /// 2023, 9.4.4), and "each module instance and named begin-end block define a new
    /// branch of the hierarchy" (6.7).
    ///
    /// From the outside in: the instances of modules inside the compiled module on the way
    /// down to the module whose text holds the task (`x1`, an element of an array as
    /// `z[0]`), the analog function whose text holds the task, and the named blocks around
    /// the task. They are read from where the task is written: a function is one level
    /// wherever it is called from, and what has no name (an unnamed block, a conditional,
    /// a loop, the statement of an event) is none.
    ///
    /// The names are those of the source. Where the instantiations are flattened, the
    /// text of an instance stands in the module under other names (`x1__blk`): the
    /// flattening says which instance has a place of that text, and what a name that it
    /// wrote there is in the source (`Hierarchy` in `elaborate.rs`).
    pub fn levels_below_instance(&self, db: &CompilationDB, expr: ExprId) -> String {
        let root_file = db.compilation_unit().root_file();
        let Some(src) = db.body_source_map(self.id).expr_map_back[expr].clone() else {
            return String::new();
        };
        let parse = db.parse(root_file);
        let task = src.to_node(parse.tree().syntax());
        // the place of a piece of the syntax tree in the flattened file
        let flattened = db.hierarchy();
        let sm = (!flattened.is_empty()).then(|| db.sourcemap(root_file));
        let place = |range: TextRange| {
            let span = parse.to_file_span(range, sm.as_deref()?);
            (span.file == root_file).then(|| span.range.start())
        };
        let source = |name: ast::Name| {
            let at = place(name.syntax().text_range());
            let source = at.and_then(|at| flattened.name(at));
            source.map_or_else(|| name.as_name().to_string(), str::to_owned)
        };
        // from the inside out
        let mut levels = Vec::new();
        for node in task.syntax().ancestors() {
            if let Some(function) = ast::Function::cast(node.clone()) {
                levels.extend(function.name().map(source));
                break;
            }
            let scope = ast::BlockStmt::cast(node).and_then(|block| block.block_scope());
            levels.extend(scope.and_then(|scope| scope.name()).map(source));
        }
        let instance = place(task.syntax().text_range()).map(|at| flattened.instance(at));
        levels.extend(instance.filter(|path| !path.is_empty()).map(str::to_owned));
        levels.iter().rev().map(|level| format!(".{level}")).collect()
    }

    pub fn entry(&self) -> &'a [StmtId] {
        &self.body.entry_stmts
    }

    /// Returns the type that was inferred for this expression
    pub fn expr_type(&self, expr: ExprId) -> Type {
        self.infere.expr_types[expr].to_value().unwrap()
    }

    /// Returns whether the result of an expression
    /// needs to be cast to a different type before use.
    pub fn needs_cast(&self, expr: ExprId) -> Option<(Type, &'a Type)> {
        let dst = self.infere.casts.get(&expr)?;
        let src = self.expr_type(expr);
        debug_assert_ne!(&src, dst, "cast types must be different");
        Some((src, dst))
    }

    /// For a `laplace_*` `num`/`den` argument that is the bare name of an array of
    /// variables or of parameters (rather than an array literal): the elements of the
    /// array from the left bound of its range to the right one. See
    /// `hir_ty::inference::InferenceResult::array_refs`.
    pub fn array_ref(&self, expr: ExprId) -> Option<ArrayElements> {
        Some(match self.infere.array_refs.get(&expr)? {
            ArrayElems::Vars(ids) => {
                ArrayElements::Vars(ids.iter().map(|&id| Variable { id }).collect())
            }
            ArrayElems::Params(ids) => {
                ArrayElements::Params(ids.iter().map(|&id| Parameter { id }).collect())
            }
        })
    }

    /// The call `expr` of `$table_model` (Verilog-AMS 2023, 9.21): its inputs, the arrays
    /// or the file of its samples and how each input is looked up. See
    /// `hir_ty::table_model`.
    pub fn table_model(&self, expr: ExprId) -> Option<&'a hir_ty::table_model::TableModel> {
        self.infere.table_models.get(&expr)
    }

    /// `array[index]` with an index that is not constant (Verilog-AMS 2023, Syntax 5-7), as
    /// `expr`: the elements that the index selects from. `None` for every other expression;
    /// an element with a constant index is a variable or a parameter.
    pub fn array_select(&self, expr: ExprId) -> Option<ArraySelect<'a>> {
        let select = self.infere.array_selects.get(&expr)?;
        Some(ArraySelect { dims: &select.dims, elems: &select.elems, indices: &select.indices })
    }

    /// The values of the assignment pattern `expr` that a call gives an argument of an
    /// analog function that is an array, in the order of the elements of the argument:
    /// the values as they are written, and for each element the place of its value among
    /// them. An expression is evaluated once however often its value is used.
    pub fn array_pattern(&self, expr: ExprId) -> Option<(&'a [ExprId], &'a [u32])> {
        let pattern = self.infere.array_patterns.get(&expr)?;
        Some((&pattern.vals, &pattern.places))
    }

    fn resolve_path(&self, expr: ExprId) -> Ref {
        match self.infere.expr_types[expr] {
            Ty::Var(_, id) => Ref::Variable(Variable { id }),
            Ty::Param(_, id) => Ref::Parameter(Parameter { id }),
            Ty::FunctionVar { fun, arg: Some(arg), .. } => {
                Ref::FunctionArg(FunctionArg { fun_id: fun, arg_id: arg })
            }
            Ty::FunctionVar { fun, .. } => Ref::FunctionReturn(Function { id: fun }),
            Ty::NatureAttr(_, id) => Ref::NatureAttr(NatureAttribute { id }),

            ref it => {
                if let Some(&inference::ResolvedFun::Param(param)) =
                    self.infere.resolved_calls.get(&expr)
                {
                    return Ref::ParamSysFun(param);
                }
                panic!("invalid HIR: path {:?} was not resolved {:?}", self.body.exprs[expr], it)
            }
        }
    }

    /// Whether a function that keeps a state or an equation from one evaluation to the
    /// next is called inside `expr`: an analog operator (all of them but `ddx`,
    /// Verilog-AMS 2023, 4.5.15) or `$limit`. These are the calls that the validation of a
    /// body does not allow under a condition that can change.
    pub fn contains_analog_operator(&self, expr: ExprId) -> bool {
        let stateful = match self.infere.resolved_calls.get(&expr) {
            Some(&inference::ResolvedFun::BuiltIn(fun)) => {
                fun.is_analog_operator() && fun != BuiltIn::ddx || fun.is_analog_operator_sysfun()
            }
            Some(&inference::ResolvedFun::User { limit, .. }) => limit,
            _ => false,
        };
        if stateful {
            return true;
        }
        let mut found = false;
        self.body.exprs[expr]
            .walk_child_exprs(|child| found = found || self.contains_analog_operator(child));
        found
    }

    /// The arguments of the call `expr` of the function `fun` of the language that are
    /// evaluated, of its arguments `args`: all but those that the lowering leaves out.
    /// Without `-s` (`compact`) a `transition` and a `slew` are their first argument and
    /// `last_crossing` is a constant. In every mode the tolerance of `idtmod` is not
    /// used, and a random function with a type string is the mean of its distribution:
    /// its seed and what the mean does not need are left out.
    ///
    /// The lowering of a function of the language has its arguments from here, and
    /// [`contains_limit`](Self::contains_limit) looks into these alone: the two cannot
    /// differ in which arguments are evaluated. (A tolerance of `ddt`, `idt` and
    /// `laplace_*` is not used either; it is a constant, in which no call of `$limit`
    /// can stand.)
    pub fn evaluated_args<'b>(
        &self,
        expr: ExprId,
        fun: BuiltIn,
        args: &'b [ExprId],
        compact: bool,
    ) -> &'b [ExprId] {
        let typed = RandomForm::new(fun, self.get_call_signature(expr)) == Some(RandomForm::Typed);
        match fun {
            BuiltIn::transition | BuiltIn::slew if compact => &args[..1],
            BuiltIn::last_crossing if compact => &[],
            BuiltIn::idtmod => &args[..args.len().min(4)],
            // (seed, start, end, type), (seed, k, mean, type); no argument for a mean of 0
            BuiltIn::rdist_uniform if typed => &args[1..3],
            BuiltIn::rdist_erlang if typed => &args[2..3],
            BuiltIn::arandom | BuiltIn::rdist_t if typed => &[],
            // (seed, mean, ...)
            _ if typed => &args[1..2],
            _ => args,
        }
    }

    /// Whether a call of `$limit` that keeps a state is evaluated in one of `exprs`, at
    /// any depth: a call with a function of the simulator or of the module. (`$limit`
    /// with a probe alone is that probe and keeps none.) Such a call has to run in every
    /// evaluation. A call in an argument that a function of the language leaves out
    /// ([`evaluated_args`](Self::evaluated_args); `compact`: without `-s`) is never run
    /// and does not count.
    ///
    /// A loop over the expressions that are left to look at, and no recursion: a nest of
    /// thousands of calls costs no stack. It ends at the first such call.
    pub fn contains_limit(&self, exprs: &[ExprId], compact: bool) -> bool {
        let mut left = exprs.to_vec();
        while let Some(expr) = left.pop() {
            match (self.infere.resolved_calls.get(&expr), &self.body.exprs[expr]) {
                (Some(&inference::ResolvedFun::User { limit: true, .. }), _) => return true,
                (Some(&inference::ResolvedFun::BuiltIn(BuiltIn::limit)), _)
                    if self.get_call_signature(expr) == LIMIT_BUILTIN_FUNCTION =>
                {
                    return true
                }
                (Some(&inference::ResolvedFun::BuiltIn(fun)), hir_def::Expr::Call { args, .. }) => {
                    left.extend(self.evaluated_args(expr, fun, args, compact))
                }
                (_, other) => other.walk_child_exprs(|child| left.push(child)),
            }
        }
        false
    }

    pub fn get_call_signature(&self, expr: ExprId) -> Signature {
        self.infere.resolved_signatures.get(&expr).copied().unwrap_or(Signature(u32::MAX))
    }

    /// The conversions of the format of the call `$sscanf(args)`, in their order
    /// (`hir_ty` has made sure that the format is a string literal that it reads)
    pub fn scan_conversions(&self, args: &[ExprId]) -> Vec<inference::ScanConversion> {
        inference::scan_format(self.body, args).unwrap_or_default()
    }

    pub fn as_literal(&self, expr: ExprId) -> Option<&'a Literal> {
        match &self.body.exprs[expr] {
            hir_def::Expr::Literal(lit) => Some(lit),
            _ => None,
        }
    }

    // AB: get integer literal
    pub fn as_literalint(&self, &expr1: &ExprId) -> Option<i32> {
        match &self.body.exprs[expr1] {
            hir_def::Expr::Literal(lit) => match &lit {
                Literal::Int(ii) => Some(*ii), // Int literal
                _ => None,                     // other literals
            },
            _ => None, // not a literal
        }
    }

    // AB: get integer literal with optional negative sign
    pub fn as_literalsignedint(&self, &expr1: &ExprId) -> Option<i32> {
        match &self.body.exprs[expr1] {
            hir_def::Expr::Literal(lit) => match &lit {
                // Literal
                Literal::Int(ii) => Some(*ii), // Int literal
                _ => None,                     // other literals
            },
            hir_def::Expr::UnaryOp { expr, op } => {
                // UnaryOp
                match op {
                    UnaryOp::Neg => match self.as_literalint(expr) {
                        // Neg
                        Some(ii) => Some(-ii), // Neg Int literal
                        _ => None,             // Neg anything else
                    },
                    _ => None, // Other UnaryOp
                }
            }
            _ => None, // Neither Literal nor UnaryOp
        }
    }

    pub fn into_node(&self, expr: ExprId) -> Node {
        let id = self.infere.expr_types[expr].unwrap_node();
        Node { id }
    }

    pub fn into_port_flow(&self, expr: ExprId) -> Node {
        let id = self.infere.expr_types[expr].unwrap_port_flow();
        Node { id }
    }

    pub fn into_parameter(&self, expr: ExprId) -> Parameter {
        let id = self.infere.expr_types[expr].unwrap_param();
        Parameter { id }
    }

    /// The named event that the name of an `Event::Named` names
    pub fn into_named_event(&self, expr: ExprId) -> NamedEvent {
        let id = self.infere.expr_types[expr].unwrap_named_event();
        NamedEvent { id }
    }

    pub fn into_branch(&self, expr: ExprId) -> Branch {
        let id = self.infere.expr_types[expr].unwrap_branch();
        Branch { id }
    }

    pub fn get_expr(&self, expr: ExprId) -> Expr<'a> {
        match self.body.exprs[expr] {
            hir_def::Expr::Path { .. } | hir_def::Expr::BitSelect { .. } => {
                match self.array_select(expr) {
                    Some(select) => Expr::ArraySelect(select),
                    None => Expr::Read(self.resolve_path(expr)),
                }
            }
            hir_def::Expr::BinaryOp { lhs, rhs, op: Some(op) } => Expr::BinaryOp { lhs, rhs, op },
            hir_def::Expr::UnaryOp { expr, op } => Expr::UnaryOp { expr, op },
            hir_def::Expr::Select { cond, then_val, else_val } => {
                Expr::Select { cond, then_val, else_val }
            }
            hir_def::Expr::Call { ref args, .. } => {
                let fun = match self.infere.resolved_calls[&expr] {
                    inference::ResolvedFun::User { func, limit } => {
                        ResolvedFun::User { func: Function { id: func }, limit }
                    }
                    inference::ResolvedFun::BuiltIn(builtin) => ResolvedFun::BuiltIn(builtin),
                    // this is a special case, the VAMS standard allows these parameters
                    // to be called like functions (but its the same as direct access)
                    // we hide that detail from downstream users here
                    inference::ResolvedFun::Param(param) => {
                        return Expr::Read(Ref::ParamSysFun(param))
                    }
                    inference::ResolvedFun::InvalidNatureAccess(_) => {
                        panic!("invalid HIR: invalid nature access {:?}", self.body.exprs[expr])
                    }
                };
                Expr::Call { fun, args }
            }
            hir_def::Expr::Array { ref vals, repeat } => Expr::Array { vals, repeat },
            hir_def::Expr::Literal(ref literal) => Expr::Literal(literal),
            _ => panic!("invalid HIR: {:?}", self.body.exprs[expr]),
        }
    }

    pub fn get_entry_stmt(&self, i: usize) -> Option<Stmt<'a>> {
        self.get_stmt(self.entry()[i])
    }

    pub fn get_entry_expr(&self, i: usize) -> ExprId {
        self.get_stmt(self.entry()[i]).unwrap().unwrap_expr()
    }

    pub fn get_stmt(&self, stmnt: StmtId) -> Option<Stmt<'a>> {
        match self.body.stmts[stmnt] {
            hir_def::Stmt::Empty | hir_def::Stmt::Missing => None,
            hir_def::Stmt::Expr(e) => Some(Stmt::Expr(e)),
            hir_def::Stmt::EventControl { ref events, body } => {
                Some(Stmt::EventControl { events, body })
            }
            hir_def::Stmt::EventTrigger { event } => {
                Some(Stmt::EventTrigger { event: self.into_named_event(event) })
            }
            hir_def::Stmt::Assignment { val, .. } => {
                if let Some(&(constraint_lhs, constraint_rhs)) =
                    self.infere.indirect_branch_constraints.get(&stmnt)
                {
                    let stmt = match self.infere.assignment_destination[&stmnt] {
                        inference::AssignDst::Flow(branch) => Stmt::IndirectContribute {
                            kind: ContributeKind::Flow,
                            branch: branch.into(),
                            constraint_lhs,
                            constraint_rhs,
                        },
                        inference::AssignDst::Potential(branch) => Stmt::IndirectContribute {
                            kind: ContributeKind::Potential,
                            branch: branch.into(),
                            constraint_lhs,
                            constraint_rhs,
                        },
                        _ => {
                            unreachable!("invalid HIR: indirect branch dst must be a branch access")
                        }
                    };
                    return Some(stmt);
                }
                if let Some(assign) = self.infere.array_assigns.get(&stmnt) {
                    return Some(Stmt::ArrayAssignment(ArrayAssignment { assign }));
                }

                let stmt = match self.infere.assignment_destination[&stmnt] {
                    inference::AssignDst::Var(id) => {
                        Stmt::Assignment { lhs: AssignmentLhs::Variable(Variable { id }), rhs: val }
                    }
                    inference::AssignDst::ArrayElem(dst) => {
                        Stmt::Assignment { lhs: AssignmentLhs::ArraySelect(dst), rhs: val }
                    }
                    inference::AssignDst::FunVar { fun, arg: None } => Stmt::Assignment {
                        lhs: AssignmentLhs::FunctionReturn(Function { id: fun }),
                        rhs: val,
                    },
                    inference::AssignDst::FunVar { fun, arg: Some(arg) } => Stmt::Assignment {
                        lhs: AssignmentLhs::FunctionArg(FunctionArg { fun_id: fun, arg_id: arg }),
                        rhs: val,
                    },
                    inference::AssignDst::Flow(branch) => Stmt::Contribute {
                        kind: ContributeKind::Flow,
                        branch: branch.into(),
                        rhs: val,
                    },
                    inference::AssignDst::Potential(branch) => Stmt::Contribute {
                        kind: ContributeKind::Potential,
                        branch: branch.into(),
                        rhs: val,
                    },
                };
                Some(stmt)
            }
            hir_def::Stmt::Block { ref body } => Some(Stmt::Block { body }),
            hir_def::Stmt::If { cond, then_branch, else_branch } => {
                Some(Stmt::If { cond, then_branch, else_branch })
            }
            hir_def::Stmt::ForLoop { init, cond, incr, body } => {
                Some(Stmt::ForLoop { init, cond, incr, body })
            }
            hir_def::Stmt::WhileLoop { cond, body } => Some(Stmt::WhileLoop { cond, body }),
            hir_def::Stmt::RepeatLoop { count, body } => Some(Stmt::RepeatLoop { count, body }),
            hir_def::Stmt::Break => Some(Stmt::Break),
            hir_def::Stmt::Continue => Some(Stmt::Continue),
            hir_def::Stmt::Return => Some(Stmt::Return),
            hir_def::Stmt::Case { discr, ref case_arms } => Some(Stmt::Case { discr, case_arms }),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Copy)]
pub enum AssignmentLhs {
    Variable(Variable),
    /// An element of an array variable whose index is not constant. The expression is the
    /// left-hand side: `BodyRef::array_select` has the elements and the index.
    ArraySelect(ExprId),
    FunctionReturn(Function),
    FunctionArg(FunctionArg),
}

#[derive(Debug, Clone, Eq, PartialEq)]
pub enum ContributeKind {
    Flow,
    Potential,
}

#[derive(Debug, Clone, Eq, PartialEq)]
pub enum Stmt<'a> {
    Expr(ExprId),
    EventControl {
        events: &'a [Event],
        body: StmtId,
    },
    /// `-> event;`
    EventTrigger {
        event: NamedEvent,
    },
    Contribute {
        kind: ContributeKind,
        branch: BranchWrite,
        rhs: ExprId,
    },
    IndirectContribute {
        kind: ContributeKind,
        branch: BranchWrite,
        constraint_lhs: ExprId,
        constraint_rhs: ExprId,
    },
    Assignment {
        lhs: AssignmentLhs,
        rhs: ExprId,
    },
    /// `array = '{a, b, c};` or `array = other_array;`
    ArrayAssignment(ArrayAssignment<'a>),
    Block {
        body: &'a [StmtId],
    },
    If {
        cond: ExprId,
        then_branch: StmtId,
        else_branch: StmtId,
    },
    ForLoop {
        init: StmtId,
        cond: ExprId,
        incr: StmtId,
        body: StmtId,
    },
    WhileLoop {
        cond: ExprId,
        body: StmtId,
    },
    /// `repeat (count) body`: `count` is an integer (inference casts it) that is evaluated
    /// once, before the first pass of `body`
    RepeatLoop {
        count: ExprId,
        body: StmtId,
    },
    /// `break;` leaves the loop around it (Verilog-AMS 2023, 5.11)
    Break,
    /// `continue;` ends a pass of the loop around it: a `for` loop goes on with its step
    Continue,
    /// Leaves the analog function whose body this is. `return expr;` is the assignment of
    /// `expr` to the function and this.
    Return,
    Case {
        discr: ExprId,
        case_arms: &'a [Case],
    }, // TODO lint on unreachable
}
impl Stmt<'_> {
    #[inline]
    pub fn unwrap_expr(&self) -> ExprId {
        if let Stmt::Expr(e) = self {
            *e
        } else {
            unreachable!("Called unwrap_expr on {:?}", self)
        }
    }
}

#[derive(Debug, Clone, Eq, PartialEq)]
pub enum Expr<'a> {
    Read(Ref),
    /// The element of an array variable that an index selects when the module runs.
    ArraySelect(ArraySelect<'a>),
    BinaryOp {
        lhs: ExprId,
        rhs: ExprId,
        op: BinaryOp,
    },
    UnaryOp {
        expr: ExprId,
        op: UnaryOp,
    },
    Select {
        cond: ExprId,
        then_val: ExprId,
        else_val: ExprId,
    },
    Call {
        fun: ResolvedFun,
        args: &'a [ExprId],
    },
    /// An assignment pattern: the list `vals`, `repeat` times (`'{repeat{...}}`; 1 without
    /// a replication). Each of `vals` is evaluated once.
    Array {
        vals: &'a [ExprId],
        repeat: u32,
    },
    Literal(&'a Literal),
}
impl Expr<'_> {
    pub fn is_zero(&self) -> bool {
        if let Expr::Literal(lit) = self {
            lit.is_zero()
        } else {
            false
        }
    }

    pub fn as_assignment_lhs(&self) -> AssignmentLhs {
        match *self {
            Expr::Read(Ref::Variable(var)) => AssignmentLhs::Variable(var),
            Expr::Read(Ref::FunctionArg(arg)) => AssignmentLhs::FunctionArg(arg),
            Expr::Read(Ref::FunctionReturn(fun)) => AssignmentLhs::FunctionReturn(fun),
            _ => panic!("{self:?} is not a lhs reference"),
        }
    }
}

/// The elements of an array from the left bound of its range to the right one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ArrayElements {
    Vars(Vec<Variable>),
    Params(Vec<Parameter>),
}

/// The assignment of a whole array (Verilog-AMS 2023, 4.2.14 and 5.7): `array = '{a, b, c};`
/// or `array = other_array;`. Every element gets the value at its place in the range, from
/// the left bound to the right one, and every value is read before an element changes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ArrayAssignment<'a> {
    assign: &'a inference::ArrayAssign,
}

/// What an array is assigned: as many values as it has elements.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ArrayAssignmentRhs<'a> {
    /// An assignment pattern: the values `vals` as they are written, and for each element
    /// the place of its value among them (a list can stand several times, and the pattern
    /// of an array with more than one range is a pattern of patterns). Each expression is
    /// evaluated once and converted to the type of the elements where it has another one
    /// (`BodyRef::needs_cast`).
    Pattern { vals: &'a [ExprId], places: &'a [u32] },
    /// The elements of another array variable, of the same type.
    Vars(Vec<Variable>),
    /// The elements of an array parameter, of the same type.
    Params(Vec<Parameter>),
}

impl<'a> ArrayAssignment<'a> {
    /// The elements that are assigned, from the left bound of the array to the right one.
    pub fn dst(&self) -> impl Iterator<Item = Variable> + 'a {
        self.assign.dst.iter().map(|&id| Variable { id })
    }

    /// The values, in the order of [`ArrayAssignment::dst`].
    pub fn rhs(&self) -> ArrayAssignmentRhs<'a> {
        match self.assign.src {
            inference::ArrayAssignSrc::Pattern(ref pattern) => {
                ArrayAssignmentRhs::Pattern { vals: &pattern.vals, places: &pattern.places }
            }
            inference::ArrayAssignSrc::Array(ArrayElems::Vars(ref ids)) => {
                ArrayAssignmentRhs::Vars(ids.iter().map(|&id| Variable { id }).collect())
            }
            inference::ArrayAssignSrc::Array(ArrayElems::Params(ref ids)) => {
                ArrayAssignmentRhs::Params(ids.iter().map(|&id| Parameter { id }).collect())
            }
        }
    }
}

/// `array[index]` where the index is not constant: one of the elements, or none of them
/// if the index is outside of the range of the array.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ArraySelect<'a> {
    /// The ranges, as declared (`real x[left:right];`), of the indices that are not
    /// constant. An array with more than one range has an index for each: `x[i][j]`.
    dims: &'a [(i32, i32)],
    elems: &'a ArrayElems,
    /// The indices that are not constant, one for each range of `dims`.
    indices: &'a [ExprId],
}

/// How the indices of an [`ArraySelect`] find the element.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArraySelectBy<'a> {
    /// One index: the element with that index ([`ArraySelect::elements`] has the elements
    /// with their indices).
    Index(ExprId),
    /// More than one index, each with its range `(left, right)`: the element at the
    /// position that they give in the order of the elements, where the last index runs
    /// first ([`ArraySelect::elements`] has the elements with their positions, from 0).
    /// An index outside of its range selects nothing.
    Position(&'a [ExprId], &'a [(i32, i32)]),
}

/// The elements that an index selects from, with their indices, in ascending order of the
/// index. For more than one index: with their positions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ArraySelectElements {
    Vars(Vec<(i32, Variable)>),
    Params(Vec<(i32, Parameter)>),
}

impl<'a> ArraySelect<'a> {
    /// The indices that are not constant, the first one first.
    pub fn indices(&self) -> &'a [ExprId] {
        self.indices
    }

    pub fn by(&self) -> ArraySelectBy<'a> {
        match *self.indices {
            [index] => ArraySelectBy::Index(index),
            _ => ArraySelectBy::Position(self.indices, self.dims),
        }
    }

    /// The elements with their indices, in ascending order of the index (for more than
    /// one index: with their positions, see [`ArraySelectBy`]).
    pub fn elements(&self) -> ArraySelectElements {
        match self.elems {
            ArrayElems::Vars(elems) => {
                ArraySelectElements::Vars(self.with_indices(elems, |id| Variable { id }))
            }
            ArrayElems::Params(elems) => {
                ArraySelectElements::Params(self.with_indices(elems, |id| Parameter { id }))
            }
        }
    }

    /// The elements of an array variable, as [`ArraySelect::elements`]. Only a variable is
    /// assigned to: this is what a destination selects from.
    pub fn var_elements(&self) -> Vec<(i32, Variable)> {
        match self.elements() {
            ArraySelectElements::Vars(elems) => elems,
            ArraySelectElements::Params(_) => {
                unreachable!("the element of an array parameter is no destination")
            }
        }
    }

    fn with_indices<I: Copy, T>(&self, elems: &[I], elem: impl Fn(I) -> T) -> Vec<(i32, T)> {
        let &[(left, right)] = self.dims else {
            // more than one index: the positions
            return elems.iter().enumerate().map(|(pos, &id)| (pos as i32, elem(id))).collect();
        };
        let step = if left <= right { 1 } else { -1 };
        let mut elems: Vec<_> = elems
            .iter()
            .enumerate()
            .map(|(pos, &id)| (left + step * pos as i32, elem(id)))
            .collect();
        if step < 0 {
            elems.reverse();
        }
        elems
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Ref {
    Variable(Variable),
    Parameter(Parameter),
    FunctionArg(FunctionArg),
    FunctionReturn(Function),
    NatureAttr(NatureAttribute),
    ParamSysFun(ParamSysFun),
}

#[derive(Debug, Clone, PartialEq, Eq, Copy)]
pub enum ResolvedFun {
    User { func: Function, limit: bool },
    BuiltIn(BuiltIn),
}
