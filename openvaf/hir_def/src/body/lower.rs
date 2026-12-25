use std::mem;

use basedb::lints::LintRegistry;
use basedb::{AstIdMap, ErasedAstId, LintAttrs};
use syntax::ast::{self, ArgListOwner, AttrIter, AttrsOwner, FunctionRef};
use syntax::name::{kw, AsIdent, AsName, Name};
use syntax::AstPtr;

// use tracing::debug;
use super::genvar::Genvars;
use super::jump::{JumpDiagnostic, JumpScope, Jumps};
use super::{Body, BodySourceMap};
use crate::db::HirDefDB;
use crate::expr::{CaseCond, Event, GlobalEvent, MonitoredEvent};
use crate::nameres::DefMapSource;
use crate::{BlockLoc, Case, Expr, ExprId, Intern, Literal, Path, ScopeId, Stmt, StmtId};

pub(super) struct LowerCtx<'a> {
    pub(super) db: &'a dyn HirDefDB,
    pub(super) body: &'a mut Body,
    pub(super) source_map: &'a mut BodySourceMap,
    pub(super) ast_id_map: &'a AstIdMap,
    pub(super) curr_scope: (ScopeId, ErasedAstId),
    pub(super) registry: &'a LintRegistry,
    /// The genvars of the file and the analog for-loops around what is lowered
    pub(super) genvars: Genvars,
    /// The function, the loops and the event controls around what is lowered
    pub(super) jumps: Jumps,
}

impl LowerCtx<'_> {
    pub fn collect_opt_expr(&mut self, expr: Option<ast::Expr>) -> ExprId {
        if let Some(expr) = expr {
            self.collect_expr(expr)
        } else {
            self.missing_expr()
        }
    }

    pub fn collect_expr(&mut self, expr: ast::Expr) -> ExprId {
        // in a pass of an analog for-loop a genvar expression is lowered to its value
        if let Some(val) = self.collect_genvar_expr(&expr) {
            return val;
        }
        let e = match &expr {
            ast::Expr::PrefixExpr(e) => {
                let expr = self.collect_opt_expr(e.expr());
                if let Some(op) = e.op_kind() {
                    Expr::UnaryOp { expr, op }
                } else {
                    Expr::Missing
                }
            }

            ast::Expr::BinExpr(e) => {
                let lhs = self.collect_opt_expr(e.lhs());
                let rhs = self.collect_opt_expr(e.rhs());
                Expr::BinaryOp { lhs, rhs, op: e.op_kind() }
            }

            ast::Expr::ParenExpr(e) => return self.collect_opt_expr(e.expr()),

            ast::Expr::ArrayExpr(e) => match e.replication() {
                None => {
                    let vals = e.exprs().map(|expr| self.collect_expr(expr)).collect();
                    Expr::Array { vals, repeat: 1 }
                }
                // '{count{a, b}}: the list stands `count` times
                Some(replication) => {
                    let vals = match replication.values() {
                        Some(list) => list.exprs().map(|expr| self.collect_expr(expr)).collect(),
                        None => Vec::new(),
                    };
                    match replication.count().and_then(|count| self.replication_count(&count)) {
                        Some(repeat) => Expr::Array { vals, repeat },
                        // no count: that was reported
                        None => return self.missing_expr(),
                    }
                }
            },

            // The zeros of a Laplace transform filter may be a null argument (Verilog-AMS
            // 2023, 4.5.11). The filter has no zero then: its numerator is 1, and it is
            // the filter of the same denominator with the numerator given by coefficients.
            ast::Expr::Call(call) if laplace_without_zeros(call).is_some() => {
                let fun = laplace_without_zeros(call).map(Path::new_ident);
                let one = self.alloc_expr_desugared(Expr::Literal(Literal::Float(1.0.into())));
                let numerator =
                    self.alloc_expr_desugared(Expr::Array { vals: vec![one], repeat: 1 });
                let args = call
                    .arg_list()
                    .into_iter()
                    .flat_map(|list| list.args_or_null().enumerate())
                    .filter_map(|(pos, arg)| match arg {
                        Some(arg) => Some(self.collect_expr(arg)),
                        None if pos == 1 => Some(numerator),
                        // one comma behind the last argument
                        None => None,
                    })
                    .collect();
                Expr::Call { fun, args }
            }

            // A null argument of a display task is one space in what it prints (Verilog-AMS
            // 2023, 9.4.1): it is lowered to the string of that space. One comma behind the
            // last argument is ignored, as in any other call. In front of the display
            // arguments of `$swrite` stands the string that gets the text: where that is
            // null, the validation of the syntax tree has reported it, and the call has no
            // value (see below).
            ast::Expr::Call(call)
                if call.null_display_args().map_or(false, |first| {
                    call.arg_list().map_or(false, |list| {
                        let mut nulls = list.null_args().map(|(pos, _)| pos).peekable();
                        nulls.peek().is_some() && nulls.all(|pos| pos >= first)
                    })
                }) =>
            {
                let fun = call.function_ref().and_then(|fun| match fun {
                    FunctionRef::Path(path) => Path::resolve(path),
                    FunctionRef::SysFun(fun) => Some(Path::new_ident(fun.as_name())),
                });
                let list = call.arg_list().unwrap();
                let trailing_comma: Vec<usize> = list
                    .null_args()
                    .map(|(pos, _)| pos)
                    .filter(|pos| list.null_args_but_trailing_comma().all(|(null, _)| null != *pos))
                    .collect();
                let args = list
                    .args_or_null()
                    .enumerate()
                    .filter_map(|(pos, arg)| match arg {
                        Some(arg) => Some(self.collect_expr(arg)),
                        None if trailing_comma.contains(&pos) => None,
                        // a message about the space names the call
                        None => Some(self.make_expr(
                            Expr::Literal(Literal::String(" ".into())),
                            Some(AstPtr::new(&expr)),
                        )),
                    })
                    .collect();
                Expr::Call { fun, args }
            }

            // Besides that only an event function takes a null argument (see
            // `collect_event`). In any other call the validation of the syntax tree has
            // reported it: the call has no value. One comma behind the last argument is no
            // null argument there.
            ast::Expr::Call(call)
                if call
                    .arg_list()
                    .map_or(false, |list| list.null_args_but_trailing_comma().next().is_some()) =>
            {
                Expr::Missing
            }

            ast::Expr::Call(call) => {
                let fun = call.function_ref().and_then(|fun| match fun {
                    FunctionRef::Path(path) => Path::resolve(path),
                    FunctionRef::SysFun(fun) => Some(Path::new_ident(fun.as_name())),
                });

                let args = if let Some(args) = call.arg_list().map(|list| list.args()) {
                    args.map(|arg| self.collect_expr(arg)).collect()
                } else {
                    vec![]
                };

                Expr::Call { fun, args }
            }

            ast::Expr::SelectExpr(e) => {
                let cond = self.collect_opt_expr(e.condition());
                let then_val = self.collect_opt_expr(e.then_val());
                let else_val = self.collect_opt_expr(e.else_val());
                Expr::Select { cond, then_val, else_val }
            }

            // TODO refactor with if let binding and default case is missing expression
            // BLOCK
            ast::Expr::PathExpr(path) => {
                if let Some(path) = path.path().and_then(Path::resolve) {
                    Expr::Path { path, port: false }
                } else {
                    return self.missing_expr();
                }
            }

            ast::Expr::PortFlow(port_flow) => {
                let Some(path) = port_flow.port().and_then(Path::resolve) else {
                    return self.missing_expr();
                };
                // `<a[1]>`, the flow into a bit of a bus port: the index is that of a bit
                let mut indices = Vec::new();
                for index in port_flow.indices() {
                    match self.collect_bus_index(index) {
                        Some(index) => indices.push(index),
                        // the index has no value: that was reported
                        None => return self.missing_expr(),
                    }
                }
                if indices.is_empty() {
                    Expr::Path { path, port: true }
                } else {
                    Expr::BitSelect { base: path, indices, port: true }
                }
            }

            ast::Expr::BitSelectExpr(bit_select) => {
                if let Some(base) = bit_select.base().and_then(Path::resolve) {
                    let mut indices = Vec::new();
                    for index in bit_select.indices() {
                        match self.collect_bus_index(index) {
                            Some(index) => indices.push(index),
                            // the index has no value: that was reported
                            None => return self.missing_expr(),
                        }
                    }
                    if indices.is_empty() {
                        indices.push(self.missing_expr());
                    }
                    Expr::BitSelect { base, indices, port: false }
                } else {
                    return self.missing_expr();
                }
            }

            // Part-selects are only parsed in instance port connections and
            // are expanded to scalar nodes by hierarchy elaboration.
            ast::Expr::PartSelectExpr(_) => return self.missing_expr(),

            ast::Expr::Literal(lit) => Expr::Literal(Literal::new(lit.kind())),
        };
        self.alloc_expr(e, AstPtr::new(&expr))
    }

    pub fn collect_opt_stmt(&mut self, stmt: Option<ast::Stmt>) -> StmtId {
        match stmt {
            Some(stmt) => self.collect_stmt(stmt),
            None => self.missing_stmt(),
        }
    }

    /// Lowers `stmt` into `dst`, a list of statements (those of a block). An analog
    /// for-loop leaves its passes there, one after the other, and an `if` on a genvar the
    /// branch that it selects: nothing of either is left. Any other statement is one
    /// statement.
    pub(super) fn collect_stmts(&mut self, stmt: ast::Stmt, dst: &mut Vec<StmtId>) {
        match &stmt {
            ast::Stmt::ForStmt(for_stmt) => {
                if let Some(head) = self.genvar_loop(for_stmt) {
                    return self.unroll(for_stmt, head, dst);
                }
            }
            ast::Stmt::IfStmt(if_stmt) => {
                if let Some(branch) = self.genvar_branch(if_stmt) {
                    if let Some(branch) = branch {
                        self.collect_stmts(branch, dst)
                    }
                    return;
                }
            }
            _ => (),
        }
        dst.push(self.collect_stmt(stmt))
    }

    /// Lowers `stmt` where one statement stands (the branch of an `if`, the statement of
    /// an event control). What an analog for-loop or an `if` on a genvar leaves there is
    /// that one statement: the only one, a block of several, or an empty statement.
    pub fn collect_stmt(&mut self, stmt: ast::Stmt) -> StmtId {
        let unrolled = match &stmt {
            ast::Stmt::ForStmt(for_stmt) => self.genvar_loop(for_stmt).is_some(),
            ast::Stmt::IfStmt(if_stmt) => self.genvar_branch(if_stmt).is_some(),
            _ => false,
        };
        if unrolled {
            let mut body = Vec::new();
            self.collect_stmts(stmt.clone(), &mut body);
            let s = match body[..] {
                [stmt] => return stmt,
                [] => Stmt::Empty,
                _ => Stmt::Block { body },
            };
            return self.alloc_stmt(s, AstPtr::new(&stmt), stmt.attrs());
        }

        let s = match &stmt {
            ast::Stmt::EmptyStmt(_) => Stmt::Empty,
            // "The genvar variable i can only be assigned within the for-loop control."
            ast::Stmt::AssignStmt(stmt)
                if stmt.assign().map_or(false, |assign| self.assigns_genvar(&assign)) =>
            {
                Stmt::Missing
            }
            ast::Stmt::AssignStmt(stmt) => match stmt.assign() {
                Some(a) => Stmt::Assignment {
                    dst: self.collect_opt_expr(a.lval()),
                    val: self.collect_opt_expr(a.rval()),
                    assignment_kind: a.op().unwrap(),
                },
                None => {
                    // debug!(
                    //     tree = debug(stmt),
                    //     src = display(stmt),
                    //     "Assign Statement without assign?"
                    // );
                    Stmt::Missing
                }
            },
            ast::Stmt::ExprStmt(stmt) => Stmt::Expr(self.collect_opt_expr(stmt.expr())),
            ast::Stmt::IfStmt(stmt) => {
                let cond = self.collect_opt_expr(stmt.condition());
                let then_branch = self.collect_opt_stmt(stmt.then_branch());
                let else_branch = self.collect_opt_stmt(stmt.else_branch());
                Stmt::If { cond, then_branch, else_branch }
            }
            ast::Stmt::WhileStmt(stmt) => {
                let cond = self.collect_opt_expr(stmt.condition());
                let body = self.collect_loop_body(stmt.body());
                Stmt::WhileLoop { cond, body }
            }
            ast::Stmt::RepeatStmt(stmt) => {
                let count = self.collect_opt_expr(stmt.count());
                let body = self.collect_loop_body(stmt.body());
                Stmt::RepeatLoop { count, body }
            }
            ast::Stmt::ForStmt(stmt) => {
                self.check_for_head(stmt);
                let cond = self.collect_opt_expr(stmt.condition());
                let init = self.collect_opt_stmt(stmt.init());
                let incr = self.collect_opt_stmt(stmt.incr());
                let body = self.collect_loop_body(stmt.for_body());
                Stmt::ForLoop { init, cond, incr, body }
            }
            ast::Stmt::BreakStmt(_) => self.collect_jump("break", Stmt::Break, &stmt),
            ast::Stmt::ContinueStmt(_) => self.collect_jump("continue", Stmt::Continue, &stmt),
            ast::Stmt::ReturnStmt(ret) => return self.collect_return(ret, &stmt),
            ast::Stmt::CaseStmt(stmt) => self.collect_case_stmt(stmt),
            ast::Stmt::EventStmt(stmt) => return self.collect_event_stmt(stmt),
            ast::Stmt::TriggerStmt(stmt) => {
                match stmt.event().and_then(|name| self.collect_event_name(name)) {
                    Some(event) => Stmt::EventTrigger { event },
                    // a syntax error was reported
                    None => Stmt::Missing,
                }
            }
            ast::Stmt::BlockStmt(stmt) => self.collect_block(stmt),
        };
        self.alloc_stmt(s, AstPtr::new(&stmt), stmt.attrs())
    }

    /// The statement of a loop that `break` leaves and `continue` ends a pass of
    fn collect_loop_body(&mut self, body: Option<ast::Stmt>) -> StmtId {
        self.jumps.scopes.push(JumpScope::Loop);
        let body = self.collect_opt_stmt(body);
        self.jumps.scopes.pop();
        body
    }

    /// `break;` and `continue;` belong to the loop around them (Verilog-AMS 2023, 5.11).
    /// Without such a loop the statement is an error and nothing.
    fn collect_jump(&mut self, keyword: &'static str, jump: Stmt, stmt: &ast::Stmt) -> Stmt {
        let stmt = AstPtr::new(stmt).syntax_node_ptr();
        let diagnostic = match self.jumps.scopes.last() {
            Some(JumpScope::Loop) => return jump,
            Some(JumpScope::AnalogFor) => JumpDiagnostic::InAnalogFor { keyword, stmt },
            Some(JumpScope::Event) => JumpDiagnostic::LeavesEvent { keyword, stmt },
            None => JumpDiagnostic::OutsideLoop { keyword, stmt },
        };
        self.jump_diagnostic(diagnostic);
        Stmt::Missing
    }

    /// The statements of an analog for loop are lowered once for every pass: what is wrong
    /// with a jump is reported once.
    fn jump_diagnostic(&mut self, diagnostic: JumpDiagnostic) {
        if !self.source_map.jump_diagnostics.contains(&diagnostic) {
            self.source_map.jump_diagnostics.push(diagnostic);
        }
    }

    /// `return expr;` in an analog function: "The return statement can only be used from
    /// within an analog user-defined function. In a function returning a value, the return
    /// statement shall have an expression of the correct type." (Verilog-AMS 2023, 5.11).
    /// It is the assignment of `expr` to the name of the function, whose value that is,
    /// and the jump out of the function.
    fn collect_return(&mut self, ret: &ast::ReturnStmt, stmt: &ast::Stmt) -> StmtId {
        let ptr = AstPtr::new(stmt);
        let s = match (self.jumps.function.clone(), ret.val()) {
            (Some(function), Some(val)) => {
                let dst = self.alloc_expr_desugared(Expr::Path {
                    path: Path::new_ident(function),
                    port: false,
                });
                let val = self.collect_expr(val);
                let assign = Stmt::Assignment { dst, val, assignment_kind: ast::AssignOp::Assign };
                let attrs = LintAttrs::empty(self.curr_scope.1);
                let assign = self.make_stmt(assign, Some(ptr.clone()), attrs.clone());
                let jump = self.make_stmt(Stmt::Return, Some(ptr.clone()), attrs);
                Stmt::Block { body: vec![assign, jump] }
            }
            (function, val) => {
                let stmt = ptr.syntax_node_ptr();
                self.jump_diagnostic(if function.is_some() {
                    JumpDiagnostic::ReturnWithoutValue { stmt }
                } else {
                    JumpDiagnostic::ReturnOutsideFunction { stmt }
                });
                // what is wrong with the expression is reported as well
                match val {
                    Some(val) => Stmt::Expr(self.collect_expr(val)),
                    None => Stmt::Missing,
                }
            }
        };
        self.alloc_stmt(s, ptr, stmt.attrs())
    }

    fn collect_event_stmt(&mut self, event_stmt: &ast::EventStmt) -> StmtId {
        let events: Vec<_> =
            event_stmt.events().filter_map(|event| self.collect_event(&event)).collect();
        if events.is_empty() {
            // a syntax error was reported
            return self.collect_opt_stmt(event_stmt.stmt());
        }
        // a jump in the statement of an event control belongs to a loop in that statement
        self.jumps.scopes.push(JumpScope::Event);
        let body = self.collect_opt_stmt(event_stmt.stmt());
        self.jumps.scopes.pop();
        let stmt = Stmt::EventControl { events, body };

        self.alloc_stmt(stmt, AstPtr::new(event_stmt).cast().unwrap(), event_stmt.attrs())
    }

    fn collect_event(&mut self, event: &ast::Event) -> Option<Event> {
        let kind = if event.initial_step_token().is_some() {
            GlobalEvent::InitialStep
        } else if event.final_step_token().is_some() {
            GlobalEvent::FinalStep
        } else {
            let expr = event.expr()?;
            // event functions are no builtins: they are only legal here
            let kind = match &expr {
                ast::Expr::Call(call) => match call.function_ref() {
                    Some(FunctionRef::Path(path)) => Path::resolve(path)
                        .filter(|path| !path.is_root_path && path.segments.len() == 1)
                        .and_then(|path| MonitoredEvent::from_name(&path.segments[0])),
                    _ => None,
                },
                _ => None,
            };
            if let (Some(kind), ast::Expr::Call(call)) = (kind, &expr) {
                // a null argument (`cross(expr, , time_tol)`) has no expression
                let args: Vec<_> = call
                    .arg_list()
                    .into_iter()
                    .flat_map(|list| list.args_or_null())
                    .map(|arg| arg.map(|arg| self.collect_expr(arg)))
                    .collect();
                // the call is never evaluated: it holds the arguments that are given
                let fun = Some(Path::new_ident(kind.name()));
                let given = args.iter().flatten().copied().collect();
                let call = self.alloc_expr(Expr::Call { fun, args: given }, AstPtr::new(&expr));
                return Some(Event::Monitored { kind, call, args });
            }
            // a name is that of a named event
            if let ast::Expr::PathExpr(name) = expr {
                return self.collect_event_name(name).map(|name| Event::Named { name });
            }
            // An expression that is missing (`@(<)`, `@(())`) was reported where it is
            // missing. It has no place in the text, and it is no event.
            let expr = self.collect_expr(expr);
            if self.source_map.expr_map_back[expr].is_none() {
                return None;
            }
            return Some(Event::Unsupported { expr });
        };

        let phases = event.sim_phases().map(|lit| lit.unescaped_value()).collect();
        Some(Event::Global { kind, phases })
    }

    /// The name of the named event of `-> name;` or `@(name)`: the identifier of an
    /// event of the module. A hierarchical name is not supported and `$root` is no
    /// name: the validation of the syntax tree has reported both (`None`).
    fn collect_event_name(&mut self, name: ast::PathExpr) -> Option<ExprId> {
        name.path().and_then(Path::resolve)?.as_ident()?;
        Some(self.collect_expr(ast::Expr::PathExpr(name)))
    }

    fn collect_case_stmt(&mut self, case_stmt: &ast::CaseStmt) -> Stmt {
        let discr = self.collect_opt_expr(case_stmt.discriminant());
        let case_arms = case_stmt
            .cases()
            .map(|case| {
                let cond = if case.default_token().is_some() {
                    debug_assert_eq!(case.exprs().next(), None);
                    CaseCond::Default
                } else {
                    let vals = case.exprs().map(|e| self.collect_expr(e)).collect();
                    CaseCond::Vals(vals)
                };
                Case { cond, body: self.collect_opt_stmt(case.stmt()) }
            })
            .collect();

        Stmt::Case { discr, case_arms }
    }

    pub fn collect_block(&mut self, block: &ast::BlockStmt) -> Stmt {
        let ast = self.ast_id_map.ast_id(block);
        let id = BlockLoc { ast, parent: self.curr_scope.0 }.intern(self.db);
        let scope = self.db.block_def_map(id);

        let parent_scope = match scope {
            Some(def_map) => {
                let scope = ScopeId {
                    root_file: self.curr_scope.0.root_file,
                    local_scope: def_map.entry(),
                    src: DefMapSource::Block(id),
                };

                mem::replace(&mut self.curr_scope, (scope, ast.into()))
            }
            None => {
                let scope = self.curr_scope.0;
                mem::replace(&mut self.curr_scope, (scope, ast.into()))
            }
        };

        let mut body = Vec::new();
        for stmt in block.body() {
            self.collect_stmts(stmt, &mut body)
        }

        self.curr_scope = parent_scope;
        Stmt::Block { body }
    }

    pub(super) fn alloc_expr(&mut self, expr: Expr, ptr: AstPtr<ast::Expr>) -> ExprId {
        let id = self.make_expr(expr, Some(ptr.clone()));
        self.source_map.expr_map.insert(ptr, id);
        id
    }
    // desugared exprs don't have ptr, that's wrong and should be fixed
    // somehow.
    pub(super) fn alloc_expr_desugared(&mut self, expr: Expr) -> ExprId {
        self.make_expr(expr, None)
    }

    pub(super) fn missing_expr(&mut self) -> ExprId {
        self.alloc_expr_desugared(Expr::Missing)
    }

    fn make_expr(&mut self, expr: Expr, src: Option<AstPtr<ast::Expr>>) -> ExprId {
        let id = self.body.exprs.push_and_get_key(expr);
        self.source_map.expr_map_back.insert(id, src);
        id
    }

    fn alloc_stmt(&mut self, stmt: Stmt, ptr: AstPtr<ast::Stmt>, attrs: AttrIter) -> StmtId {
        let attrs = LintAttrs::resolve(
            self.registry,
            attrs,
            &mut self.source_map.diagnostics,
            self.curr_scope.1,
        );
        let id = self.make_stmt(stmt, Some(ptr.clone()), attrs);
        self.source_map.stmt_map.insert(ptr, id);

        id
    }

    // desugared stmts don't have ptr, that's wrong and should be fixed
    // somehow.
    pub(super) fn alloc_stmt_desugared(&mut self, stmt: Stmt) -> StmtId {
        self.make_stmt(stmt, None, LintAttrs::empty(self.curr_scope.1))
    }

    pub(super) fn missing_stmt(&mut self) -> StmtId {
        self.alloc_stmt_desugared(Stmt::Missing)
    }

    fn make_stmt(
        &mut self,
        stmt: Stmt,
        src: Option<AstPtr<ast::Stmt>>,
        attrs: LintAttrs,
    ) -> StmtId {
        let id = self.body.stmts.push_and_get_key(stmt);
        let id2 = self.body.stmt_scopes.push_and_get_key(self.curr_scope.0);
        let id3 = self.source_map.lint_map.push_and_get_key(attrs);
        debug_assert_eq!(id, id2);
        debug_assert_eq!(id2, id3);
        self.source_map.stmt_map_back.insert(id, src);
        id
    }
}

impl Literal {
    pub fn new(ast: ast::LiteralKind) -> Literal {
        match ast {
            ast::LiteralKind::String(lit) => {
                Literal::String(lit.unescaped_value().into_boxed_str())
            }
            ast::LiteralKind::IntNumber(lit) => match lit.value() {
                Some(int) => Literal::Int(int),
                // doesn't fit in i32 (Verilog-A `integer`'s width) -- still a valid real
                // constant (e.g. a laplace_nd coefficient spelled without a decimal point),
                // so fall back to a float literal instead of erroring/panicking.
                None => Literal::Float(lit.value_as_f64().into()),
            },
            ast::LiteralKind::SiRealNumber(lit) => Literal::Float(lit.value().into()),
            ast::LiteralKind::StdRealNumber(lit) => Literal::Float(lit.value().into()),
            ast::LiteralKind::Inf => {
                // TODO check that this allowed somewhere?
                Literal::Inf
            }
        }
    }
}

/// `laplace_np` for `laplace_zp(expr, , poles ...)` and `laplace_nd` for
/// `laplace_zd(expr, , den ...)`: a Laplace transform filter whose zeros are a null
/// argument and that has no other null argument.
fn laplace_without_zeros(call: &ast::Call) -> Option<Name> {
    if !call.takes_null_zeros() {
        return None;
    }
    let fun = match call.function_ref()? {
        FunctionRef::Path(path) if path.segment_token()?.text() == kw::raw::laplace_zp => {
            kw::laplace_np
        }
        _ => kw::laplace_nd,
    };
    let mut nulls = call.arg_list()?.null_args_but_trailing_comma().map(|(pos, _)| pos);
    (nulls.next() == Some(1) && nulls.next().is_none()).then_some(fun)
}
