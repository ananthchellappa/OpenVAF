use ahash::AHashSet;
use hir::{BodyRef, Event, ExprId, GlobalEvent, Node, Stmt, StmtId};
use mir::builder::InstBuilder;
use mir::{Block, Value};
use stdx::iter::zip;

use crate::ctx::LoweringCtx;
use crate::ParamKind;

pub struct BodyLoweringCtx<'a, 'c1, 'c2> {
    pub ctx: &'a mut LoweringCtx<'c1, 'c2>,
    pub body: BodyRef<'a>,
    pub path: &'a str,
}

impl<'c1, 'c2> BodyLoweringCtx<'_, 'c1, 'c2> {
    pub fn lower_entry_stmts(&mut self) {
        for &stmnt in self.body.entry() {
            self.lower_stmt(stmnt)
        }
    }

    /// The statements `@(initial_step) statement` at the top of the body: in the body
    /// itself or in a block of it, under no condition, in no loop and in no statement of
    /// another event, so that each is reached in every evaluation. With no analysis list:
    /// the event of every analysis.
    pub(crate) fn setup_candidates(&self) -> AHashSet<StmtId> {
        let mut candidates = AHashSet::new();
        let mut stmts: Vec<StmtId> = self.body.entry().to_vec();
        while let Some(stmt) = stmts.pop() {
            match self.body.get_stmt(stmt) {
                Some(Stmt::Block { body }) => stmts.extend_from_slice(body),
                Some(Stmt::EventControl {
                    events: [Event::Global { kind: GlobalEvent::InitialStep, phases }],
                    ..
                }) if phases.is_empty() => {
                    candidates.insert(stmt);
                }
                _ => (),
            }
        }
        candidates
    }

    pub fn nodes_from_args(
        &mut self,
        args: &[ExprId],
        kind: impl Fn(Node, Option<Node>) -> ParamKind,
    ) -> Value {
        let hi = self.body.into_node(args[0]);
        let lo = args.get(1).map(|&arg| self.body.into_node(arg));
        self.ctx.nodes(hi, lo, kind)
    }

    pub fn lower_select(
        &mut self,
        cond: ExprId,
        lower_then_val: impl FnMut(BodyLoweringCtx<'_, 'c1, 'c2>) -> Value,
        lower_else_val: impl FnMut(BodyLoweringCtx<'_, 'c1, 'c2>) -> Value,
    ) -> Value {
        let cond = self.lower_expr(cond);
        self.lower_select_with(cond, lower_then_val, lower_else_val)
    }

    pub fn lower_select_with(
        &mut self,
        cond: Value,
        mut lower_then_val: impl FnMut(BodyLoweringCtx<'_, 'c1, 'c2>) -> Value,
        mut lower_else_val: impl FnMut(BodyLoweringCtx<'_, 'c1, 'c2>) -> Value,
    ) -> Value {
        self.ctx.make_select(cond, |ctx, branch| {
            let ctx = BodyLoweringCtx { ctx, body: self.body, path: self.path };
            if branch {
                lower_then_val(ctx)
            } else {
                lower_else_val(ctx)
            }
        })
    }

    pub fn lower_cond_with<T>(
        &mut self,
        cond: Value,
        mut lower_body: impl FnMut(BodyLoweringCtx<'_, 'c1, 'c2>, bool) -> T,
    ) -> ((Block, T), (Block, T)) {
        self.ctx.make_cond(cond, |ctx, branch| {
            let ctx = BodyLoweringCtx { ctx, body: self.body, path: self.path };
            lower_body(ctx, branch)
        })
    }

    pub fn lower_multi_select<const N: usize>(
        &mut self,
        cond: Value,
        lower_body: impl FnMut(BodyLoweringCtx<'_, 'c1, 'c2>, bool) -> [Value; N],
    ) -> [Value; N] {
        let ((then_bb, mut then_vals), (else_bb, else_vals)) =
            self.lower_cond_with(cond, lower_body);
        for (then_val, else_val) in zip(&mut then_vals, else_vals) {
            *then_val = self.ctx.ins().phi(&[(then_bb, *then_val), (else_bb, else_val)]);
        }
        then_vals
    }
}

impl LoweringCtx<'_, '_> {
    /// Lowers a body (a variable or parameter initializer). Random number
    /// generators in initializers are pure: they return the first value of the
    /// sequence of their constant seed.
    pub fn lower_expr_body(&mut self, body: BodyRef, i: usize) -> Value {
        let pure_random = std::mem::replace(&mut self.pure_random, true);
        let val = BodyLoweringCtx { ctx: self, body, path: "" }.lower_expr(body.get_entry_expr(i));
        self.pure_random = pure_random;
        val
    }

    /// Lowers the first value of the variable `var` of the module (`real y = f(1.0);`), a
    /// constant expression like the value of a parameter. A call of an analog function in
    /// it starts with the initial values of the variables of the function, as in the
    /// value of a parameter, so that the same expression has the same value in both: the
    /// standard does not say what a variable of a function is at a call (Verilog-AMS
    /// 2023, 4.7). The call leaves the variables of the function as they were: what the
    /// analog block and the analog initial block see of them is what the instance keeps,
    /// with the first value and without it.
    pub fn lower_var_init(&mut self, var: hir::Variable) -> Value {
        self.first_value = true;
        let val = self.lower_expr_body(var.init(self.db).borrow(), 0);
        self.first_value = false;
        val
    }
}
