use hir::builtin::{
    FLICKER_NOISE_NAME, NOISE_TABLE_FILE, NOISE_TABLE_FILE_NAME, NOISE_TABLE_INLINE_NAME,
    WHITE_NOISE_NAME,
};
use hir::signatures::{
    ABSDELAY_MAX, ABS_INT, ABS_REAL, BOOL_EQ, DDX_POT, IDTMOD_IC, IDTMOD_IC_MODULUS,
    IDTMOD_IC_MODULUS_OFFSET, IDTMOD_IC_MODULUS_OFFSET_NATURE, IDTMOD_IC_MODULUS_OFFSET_TOL,
    IDTMOD_NO_IC, IDT_IC, IDT_IC_ASSERT, IDT_IC_ASSERT_NATURE, IDT_IC_ASSERT_TOL, IDT_NO_IC,
    INT_EQ, INT_OP, LIMIT_BUILTIN_FUNCTION, MAX_INT, MAX_REAL, NATURE_ACCESS_BRANCH,
    NATURE_ACCESS_NODES, NATURE_ACCESS_NODE_GND, NATURE_ACCESS_PORT_FLOW, REAL_EQ, REAL_OP,
    SIMPARAM_DEFAULT, SIMPARAM_NO_DEFAULT, STR_EQ, STR_OP,
};
use hir::{
    ArrayElements, ArraySelectBy, ArraySelectElements, Body, BuiltIn, Expr, ExprId, Literal,
    /*ParamSysFun,*/ RandomForm, Ref, ResolvedFun, TableDim, TableLayout, TableSource, Type,
};
use lasso::Spur;
use mir::builder::InstBuilder;
use mir::{
    InstructionData, Opcode, Value, ValueDef, FALSE, F_ONE, F_ZERO, GRAVESTONE, INFINITY, TRUE,
    ZERO,
};
use stdx::iter::zip;
use syntax::ast::{BinaryOp, UnaryOp};

use crate::body::BodyLoweringCtx;
use crate::callbacks::TABLE_STORE_VALS;
use crate::ctx::LoweringCtx;
use crate::fmt::{DisplayKind, FmtArg, FmtArgKind};
use crate::{
    CallBackKind, CallTooDeep, CrossingSlot, CurrentKind, HiddenStateKey, IdtKind,
    ImplicitEquation, ImplicitEquationKind, NoiseTable, ParamKind, PlaceKind, RandomGen, RetFlag,
    TransitionSlot, MAX_CALL_DEPTH,
};

/// What a call gives an argument of an analog function that is an array, for its elements
/// from the left bound to the right one.
enum ArrayArgSrc {
    /// The values of an assignment pattern as they are written, and for each element the
    /// place of its value among them: a list can stand several times (`'{2{a, b}}`), and
    /// the pattern of an array with more than one range is a pattern of patterns. For an
    /// `output` or `inout` argument each value stands once.
    Pattern(Vec<ExprId>, Vec<u32>),
    /// The elements of an array of variables or of parameters.
    Vars(Vec<hir::Variable>),
    Params(Vec<hir::Parameter>),
}

/// What an argument of an analog function starts with at a call: its value, or one value
/// for each element of an argument that is an array.
enum ArgInit {
    Value(Value),
    Elements(Vec<Value>),
}

impl BodyLoweringCtx<'_, '_, '_> {
    /// What finds the element of `select` among `ArraySelect::elements` when the module
    /// runs: its index, or with more than one index the position that they give.
    pub(crate) fn lower_array_index(&mut self, select: &hir::ArraySelect) -> Value {
        match select.by() {
            ArraySelectBy::Index(index) => self.lower_expr(index),
            ArraySelectBy::Position(indices, dims) => {
                let indices: Vec<Value> =
                    indices.iter().map(|&index| self.lower_expr(index)).collect();
                self.ctx.array_position(&indices, dims)
            }
        }
    }

    /// Whether `val` is made of numbers alone: a literal, also one that is cast or negated
    /// (`0` where a real value is expected), or an operation on such values
    fn is_number(&self, val: Value, depth: u32) -> bool {
        match self.ctx.dfg().value_def(val) {
            ValueDef::Const(_) => true,
            ValueDef::Result(inst, _) if depth > 0 => {
                if matches!(
                    self.ctx.dfg().insts[inst],
                    InstructionData::Call { .. } | InstructionData::PhiNode(_)
                ) {
                    return false;
                }
                self.ctx.dfg().instr_args(inst).iter().all(|&arg| self.is_number(arg, depth - 1))
            }
            _ => false,
        }
    }

    pub fn lower_expr(&mut self, expr: ExprId) -> Value {
        let old_loc = self.ctx.get_srcloc();
        self.ctx.set_srcloc(mir::SourceLoc::new(u32::from(expr) as i32 + 1));
        // one level deeper, until this returns (`LoweringCtx::depth`)
        self.ctx.depth += 1;

        let mut res = match self.body.get_expr(expr) {
            Expr::Read(Ref::Variable(var)) => self.ctx.read_variable(var),
            Expr::ArraySelect(select) => {
                let index = self.lower_array_index(&select);
                match select.elements() {
                    ArraySelectElements::Vars(elems) => self.ctx.read_array_element(index, &elems),
                    ArraySelectElements::Params(elems) => {
                        self.ctx.read_param_array_element(index, &elems)
                    }
                }
            }
            Expr::Read(Ref::ParamSysFun(param)) => {
                self.ctx.use_param(ParamKind::ParamSysFun(param))
            }
            Expr::Read(Ref::Parameter(param)) => self.ctx.read_parameter(param),
            Expr::Read(Ref::FunctionReturn(fun)) => {
                self.ctx.use_place(PlaceKind::FunctionReturn(fun))
            }
            Expr::Read(Ref::FunctionArg(fun)) => self.ctx.use_place(PlaceKind::FunctionArg(fun)),
            Expr::Read(Ref::NatureAttr(attr)) => self.lower_body(attr.value(self.ctx.db), 0),
            Expr::BinaryOp { lhs, rhs, op } => self.lower_bin_op(expr, lhs, rhs, op),
            Expr::UnaryOp { expr: arg, op } => self.lower_unary_op(expr, arg, op),
            Expr::Select { cond, then_val, else_val } => {
                let cond = self.lower_expr(cond);
                let (then_src, else_src) = self.lower_cond_with(cond, |mut ctx, then| {
                    let expr = if then { then_val } else { else_val };
                    ctx.lower_expr(expr)
                });

                self.ctx.ins().phi(&[then_src, else_src])
            }
            Expr::Call { args, fun } => match fun {
                ResolvedFun::User { func, limit } => self.lower_user_fun(expr, func, limit, args),
                ResolvedFun::BuiltIn(builtin) => self.lower_builtin(expr, builtin, args),
            },
            Expr::Array { vals, .. } => self.lower_array(expr, vals),
            Expr::Literal(lit) => match *lit {
                Literal::String(ref str) => self.ctx.sconst(str),
                Literal::Int(val) => self.ctx.iconst(val),
                Literal::Float(val) => self.ctx.fconst(val.into()),
                Literal::Inf => {
                    self.ctx.set_srcloc(old_loc);
                    self.ctx.depth -= 1;
                    match self.body.expr_type(expr) {
                        Type::Real => return INFINITY,
                        Type::Integer => return self.ctx.iconst(i32::MAX),
                        _ => unreachable!(),
                    }
                }
            },
        };

        if let Some((src, dst)) = self.body.needs_cast(expr) {
            res = self.ctx.insert_cast(res, &src, dst)
        };
        self.ctx.set_srcloc(old_loc);
        self.ctx.depth -= 1;
        res
    }

    fn lower_unary_op(&mut self, expr: ExprId, arg: ExprId, op: UnaryOp) -> Value {
        let is_inf = self.body.as_literal(arg) == Some(&Literal::Inf);
        let arg_ = self.lower_expr(arg);
        match op {
            UnaryOp::BitNegate => self.ctx.ins().inot(arg_),
            UnaryOp::Not => self.ctx.ins().bnot(arg_),
            UnaryOp::Neg => {
                // Special case INFINITY
                if is_inf {
                    match self.body.expr_type(arg) {
                        Type::Real => return self.ctx.fconst(f64::NEG_INFINITY),
                        Type::Integer => return self.ctx.iconst(i32::MIN),
                        ty => unreachable!("{ty:?}"),
                    }
                }
                match self.body.get_call_signature(expr) {
                    REAL_OP => self.ctx.ins().fneg(arg_),
                    INT_OP => self.ctx.ins().ineg(arg_),
                    _ => unreachable!(),
                }
            }
            UnaryOp::Identity => arg_,
        }
    }

    fn lower_array(&mut self, _expr: ExprId, _args: &[ExprId]) -> Value {
        todo!("arrays")
    }
    fn lower_bin_op(&mut self, expr: ExprId, lhs: ExprId, rhs: ExprId, op: BinaryOp) -> Value {
        let signature = self.body.get_call_signature(expr);
        let op = match op {
            BinaryOp::BooleanOr => {
                // lhs || rhs if lhs { true } else { rhs }
                return self.lower_select(lhs, |_| TRUE, |mut s| s.lower_expr(rhs));
            }

            BinaryOp::BooleanAnd => {
                // lhs && rhs if lhs { rhs } else { false }
                return self.lower_select(lhs, |mut s| s.lower_expr(rhs), |_| FALSE);
            }

            BinaryOp::EqualityTest => match_signature! {
                signature:
                    BOOL_EQ => Opcode::Beq,
                    INT_EQ  => Opcode::Ieq,
                    REAL_EQ => Opcode::Feq,
                    STR_EQ  => Opcode::Seq
            },
            BinaryOp::NegatedEqualityTest => match_signature! {
                signature:
                    BOOL_EQ => Opcode::Bne,
                    INT_EQ  => Opcode::Ine,
                    REAL_EQ => Opcode::Fne,
                    STR_EQ  => Opcode::Sne
            },
            BinaryOp::GreaterEqualTest => {
                match_signature! {
                    signature:
                        INT_OP => Opcode::Ige,
                        REAL_OP => Opcode::Fge,
                        STR_OP => Opcode::Sge
                }
            }
            BinaryOp::GreaterTest => {
                match_signature! {
                    signature:
                        INT_OP => Opcode::Igt,
                        REAL_OP => Opcode::Fgt,
                        STR_OP => Opcode::Sgt
                }
            }
            BinaryOp::LesserEqualTest => {
                match_signature! {
                    signature:
                        INT_OP => Opcode::Ile,
                        REAL_OP => Opcode::Fle,
                        STR_OP => Opcode::Sle
                }
            }
            BinaryOp::LesserTest => {
                match_signature! {
                    signature:
                        INT_OP => Opcode::Ilt,
                        REAL_OP => Opcode::Flt,
                        STR_OP => Opcode::Slt
                }
            }
            BinaryOp::Addition => {
                match_signature!(signature: INT_OP => Opcode::Iadd, REAL_OP => Opcode::Fadd)
            }
            BinaryOp::Subtraction => {
                match_signature!(signature: INT_OP => Opcode::Isub, REAL_OP => Opcode::Fsub)
            }
            BinaryOp::Multiplication => {
                match_signature!(signature: INT_OP => Opcode::Imul, REAL_OP => Opcode::Fmul)
            }
            BinaryOp::Division => {
                match_signature!(signature: INT_OP => Opcode::Idiv, REAL_OP => Opcode::Fdiv)
            }
            BinaryOp::Remainder => {
                match_signature!(signature: INT_OP => Opcode::Irem, REAL_OP => Opcode::Frem)
            }
            BinaryOp::Power => Opcode::Pow,

            BinaryOp::LeftShift => Opcode::Ishl,
            BinaryOp::RightShift => Opcode::Ishr,

            BinaryOp::BitwiseXor => Opcode::Ixor,
            BinaryOp::BitwiseEq => {
                let lhs = self.lower_expr(lhs);
                let rhs = self.lower_expr(rhs);
                let res = self.ctx.ins().ixor(lhs, rhs);
                return self.ctx.ins().inot(res);
            }
            BinaryOp::BitwiseOr => Opcode::Ior,
            BinaryOp::BitwiseAnd => Opcode::Iand,
        };

        let lhs_ = self.lower_expr(lhs);
        let rhs_ = self.lower_expr(rhs);
        self.ctx.ins().binary1(op, lhs_, rhs_)
    }

    /// `call` is the expression of the call, for the place of a call that is refused
    fn lower_user_fun(
        &mut self,
        call: ExprId,
        fun: hir::Function,
        lim: bool,
        args: &[ExprId],
    ) -> Value {
        if lim {
            if self.ctx.no_equations {
                return self.lower_expr(args[0]);
            }
            let new_val = self.lower_expr(args[0]);
            let limit = self.ctx.start_limit(new_val);
            let old_val = self.ctx.use_param(ParamKind::PrevState(limit.state));
            // The function is lowered where it runs, in the branch of an evaluation with
            // limiting, and its arguments with it. A call of `$limit` among them has to
            // run in every evaluation, as it does in a statement in front of this one:
            // without limiting it stores what its probe reads, and the next iteration
            // with limiting starts from that. So an argument that holds such a call is
            // lowered here, in front of the branch, as a whole, like the arguments of a
            // function of the simulator. Every other argument stays in the branch: a
            // task or an analog operator in it runs only while the simulator limits, as
            // it does where no argument holds such a call. A call that is never run,
            // in an argument that a function of the language leaves out, is no such
            // call (`BodyRef::evaluated_args`).
            let compact = self.ctx.compact;
            let early: Vec<Option<Value>> = args[2..]
                .iter()
                .map(|&arg| self.body.contains_limit(&[arg], compact).then(|| self.lower_expr(arg)))
                .collect();
            let enable_lim = self.ctx.use_param(ParamKind::EnableLim);
            let res = self.lower_select_with(
                enable_lim,
                |mut cx| {
                    let lim = Some([new_val, old_val]);
                    cx.lower_user_fun_impl(call, fun, args, lim, &early)
                },
                |_| new_val,
            );

            self.ctx.finish_limit(limit, res)
        } else {
            self.lower_user_fun_impl(call, fun, args, None, &[])
        }
    }

    /// Assigns `val` to what the expression `dst` names: a variable, an argument or the
    /// return value of a function, or the element of an array that an index selects when
    /// the module runs. `index` is the value of that index if it was computed before.
    fn assign(&mut self, dst: ExprId, index: Option<Value>, val: Value) {
        match self.body.array_select(dst) {
            Some(select) => {
                let index = index.unwrap_or_else(|| self.lower_array_index(&select));
                self.ctx.write_array_element(index, &select.var_elements(), val)
            }
            None => {
                let dst = self.body.get_expr(dst).as_assignment_lhs();
                self.ctx.def_place(dst.into(), val)
            }
        }
    }

    /// `$sscanf(str, format, args)` (Verilog-AMS 2023, 9.5.4.2): "The number of
    /// successfully matched and assigned input items is returned in code". `hir_ty` has
    /// made sure that the format is a string literal and that each of its conversions that
    /// assigns has a destination of its type.
    ///
    /// The operands are read from left to right: the string, then the places of the
    /// destinations (the index of an element that is selected when the module runs), then
    /// the arguments behind the last destination, which are values that the call ignores.
    /// The library scans the string by the format and says how many conversions assign
    /// ([`CallBackKind::ScanCount`]). Then the destinations are assigned in the order of
    /// their conversions: conversion `k` gives its destination what it read if the count is
    /// above `k`, and else the destination keeps what it has at that moment.
    ///
    /// A `%d` goes to an integer as it is and to a real as the number it is; a real
    /// conversion goes to an integer as an assignment of a real does. `%m` is the text that
    /// `$swrite` makes of it at this place.
    fn lower_sscanf(&mut self, args: &[ExprId]) -> Value {
        let conversions = self.body.scan_conversions(args);
        let assigning: Vec<_> =
            conversions.iter().filter(|conversion| !conversion.suppressed).collect();
        let src = self.lower_expr(args[0]);
        let fmt = self.lower_expr(args[1]);
        let dsts: Vec<(ExprId, Option<Value>)> = zip(&assigning, &args[2..])
            .map(|(_, &dst)| {
                let select = self.body.array_select(dst);
                (dst, select.map(|select| self.lower_array_index(&select)))
            })
            .collect();
        for &arg in &args[2 + dsts.len()..] {
            self.lower_expr(arg);
        }

        let count = self.ctx.call1(CallBackKind::ScanCount, &[src, fmt]);
        for (k, (conversion, (dst, index))) in zip(assigning, dsts).enumerate() {
            let ty = self.body.expr_type(dst);
            let k = self.ctx.iconst(k as i32);
            let assigned = self.ctx.ins().igt(count, k);
            let fmt_expr = args[1];
            let val = self.lower_select_with(
                assigned,
                |ctx| match (conversion.code, &ty) {
                    ('m', _) => {
                        let (body, db) = (ctx.body, ctx.ctx.db);
                        let levels = body.levels_below_instance(db, fmt_expr).replace('%', "%%");
                        let name = FmtArg {
                            ty: Type::String,
                            kind: FmtArgKind::InstanceName,
                            time: false,
                        };
                        let text = ctx.ctx.sconst(&format!("%s{levels}"));
                        ctx.ctx
                            .call1(CallBackKind::StrFormat { arg_tys: Box::new([name]) }, &[text])
                    }
                    ('s', _) => ctx.ctx.call1(CallBackKind::ScanStr, &[src, fmt, k]),
                    ('d', Type::Integer) => ctx.ctx.call1(CallBackKind::ScanInt, &[src, fmt, k]),
                    (_, Type::Integer) => {
                        let val = ctx.ctx.call1(CallBackKind::ScanReal, &[src, fmt, k]);
                        ctx.ctx.insert_cast(val, &Type::Real, &Type::Integer)
                    }
                    _ => ctx.ctx.call1(CallBackKind::ScanReal, &[src, fmt, k]),
                },
                |mut ctx| match (ctx.body.array_select(dst), index) {
                    (Some(select), Some(index)) => {
                        ctx.ctx.read_array_element(index, &select.var_elements())
                    }
                    _ => ctx.lower_expr(dst),
                },
            );
            self.assign(dst, index, val);
        }
        count
    }

    /// What the value of an analog function and an `output` argument start with: "This
    /// internal variable is initialized to zero (0) if the inherited type is numerical, or
    /// the empty string (“”) if a string" (Verilog-AMS 2023, 4.7.2.1), "All output arguments
    /// of an analog user-defined function are initialized, zero (0) if numeric, empty
    /// string (“”) if a string" (4.7.2.3).
    fn initial_value(&mut self, ty: &Type) -> Value {
        match ty {
            Type::Real => F_ZERO,
            Type::Integer => ZERO,
            Type::String => self.ctx.sconst(""),
            ty => unreachable!("an analog function with a value or an argument of {ty:?}"),
        }
    }

    /// `$fatal(args)`: its text, the flag that ends the simulation, and the end of the
    /// flow. What is lowered behind it goes into a block that nothing leads to.
    fn lower_fatal(&mut self, args: &[ExprId]) {
        self.ins_display(DisplayKind::Fatal, true, args);
        let ends = if self.ctx.model_copy {
            // The model's copy of a value that is kept with the instance: its
            // working out ends here and the set-up of the model goes on
            // (`LoweringCtx::join_abandoned`). The set-up of the instance is the
            // one that ends with the `$fatal`.
            let abandon = self.ctx.abandon_block();
            self.ctx.ins().jump(abandon);
            true
        } else if !self.ctx.leaves_out_system_task() {
            // the values of a statement of the set-up are computed as if the run
            // went on: it ends where the system tasks of the statement run
            // Fatal code is 0 (used for translation MIR->IR)
            let call_args = vec![];
            self.ctx.call(CallBackKind::SetRetFlag(RetFlag::Abort), &call_args);
            self.ctx.ins().exit();
            true
        } else {
            false
        };
        if ends {
            // Create unreachable block for the remainder of iftrue (after $fatal).
            // Seal it (it is the replacement of the original iftrue block).
            // Because it has no incoming edges it will be removed from MIR.
            let unreachable_bb = self.ctx.create_block();
            self.ctx.switch_to_block(unreachable_bb);
            self.ctx.seal_block(unreachable_bb);
        }
    }

    /// The call `call` of `fun` that is not lowered: the first one that stands deeper than
    /// [`MAX_CALL_DEPTH`], which is kept with its place and its level
    /// ([`LoweringCtx::call_too_deep`](crate::ctx::LoweringCtx::call_too_deep)), or one
    /// that the lowering comes to behind that one. Its value is the initial value of the
    /// function, so what is lowered is of no use. A function of its own:
    /// `lower_user_fun_impl` is on the stack once for each call that is open, and its
    /// frame is to hold nothing of this.
    #[cold]
    #[inline(never)]
    fn refuse_call(&mut self, call: ExprId, fun: hir::Function) -> Value {
        if self.ctx.call_too_deep.is_none() {
            let place = self.body.expr_span(self.ctx.db, call);
            let level = self.ctx.depth;
            self.ctx.call_too_deep = Some(CallTooDeep { function: fun, level, call: place });
        }
        self.initial_value(&fun.return_ty(self.ctx.db))
    }

    /// The call of an analog function, compiled in place: the arguments get their values,
    /// the statements of the function follow, and the `output` and `inout` arguments are
    /// written back. `lim` has the values of the first two arguments of a function that
    /// `$limit` calls (the new and the old value of what is limited); `args` are then the
    /// arguments of `$limit`, of which the first two are not arguments of the function.
    /// `early` has, for each argument behind these two, its value if the caller has lowered
    /// it already ([`Self::lower_user_fun`]): such an argument is not lowered again. An
    /// argument without an entry or with `None` is lowered here.
    ///
    /// The arguments of a function are the same places for every call of it. A call can
    /// stand in an argument of a call of the same function (`f(a, f(b, c))`, Verilog-AMS
    /// 2023, 4.7.3: "An analog user-defined function call is an operand within an
    /// expression."), so the values of all arguments are computed before the first is put
    /// in its place: the inner call would otherwise leave its own `b` where the outer one
    /// reads `a`.
    ///
    /// An argument that is an array is an array variable of the function (`real a[0:1];`
    /// for `inout [0:1] a;`, 4.7.1). The call gives its elements the values of the array
    /// or of the assignment pattern it is called with, and behind the statements of the
    /// function writes the elements of an `output` or `inout` argument to the variables of
    /// the call: "inout arguments are not “pass by reference”, but more closely related to
    /// “copy in” and “copy out”" (4.7.2.4). The elements of an `output` argument start
    /// as zero or as the empty string, like a single `output` argument.
    ///
    /// The statements of the function are lowered here, inside the expression that calls
    /// it, so a chain of functions is as deep as all of them together: the limit of the
    /// nesting of a source (`parser::MAX_DEPTH`) bounds each function and not the chain.
    /// A call that stands deeper than [`MAX_CALL_DEPTH`] is not lowered, and the lowering
    /// ends there: no call that it comes to afterwards is lowered either
    /// ([`Self::refuse_call`]), so a text in which many paths lead to such a call costs
    /// what one path costs. `call` is the expression of the call.
    fn lower_user_fun_impl(
        &mut self,
        call: ExprId,
        fun: hir::Function,
        args: &[ExprId],
        lim: Option<[Value; 2]>,
        early: &[Option<Value>],
    ) -> Value {
        if self.ctx.depth > MAX_CALL_DEPTH || self.ctx.call_too_deep.is_some() {
            return self.refuse_call(call, fun);
        }

        // FIXME proper path for functions
        let mut path = self.path.to_owned();
        path.push_str(&fun.name(self.ctx.db));

        let db = self.ctx.db;
        let mut args = zip(fun.args(db), args.iter().copied());
        let lim_args: Vec<_> = lim
            .into_iter()
            .flatten()
            .map(|val| {
                let (arg, _) = args.next().expect("a function of $limit has two arguments");
                (arg, val)
            })
            .collect();
        let args: Vec<(hir::FunctionArg, ExprId)> = args.collect();

        // An argument that is an array (Verilog-AMS 2023, 4.7.1): its elements are variables
        // of the function, and the call gives one value for each of them.
        let arrays: Vec<Option<(Vec<hir::Variable>, ArrayArgSrc)>> = args
            .iter()
            .map(|&(arg, expr)| {
                let elems = arg.array(db)?;
                // the name of an array is no expression with a value: it is looked up first
                let src = match self.body.array_ref(expr) {
                    Some(ArrayElements::Vars(vars)) => ArrayArgSrc::Vars(vars),
                    Some(ArrayElements::Params(params)) => ArrayArgSrc::Params(params),
                    None => match self.body.array_pattern(expr) {
                        Some((vals, places)) => {
                            ArrayArgSrc::Pattern(vals.to_vec(), places.to_vec())
                        }
                        None => unreachable!("an argument that is an array is given an array"),
                    },
                };
                Some((elems, src))
            })
            .collect();

        // the element of an array as an output, alone or as a value of an assignment
        // pattern: its index is that of the call
        let output_index: Vec<Vec<Option<Value>>> = zip(&args, &arrays)
            .map(|(&(arg, expr), array)| {
                if !arg.is_output(db) {
                    return Vec::new();
                }
                let dsts = match array {
                    None => std::slice::from_ref(&expr),
                    Some((_, ArrayArgSrc::Pattern(dsts, _))) => dsts.as_slice(),
                    Some(_) => &[],
                };
                dsts.iter()
                    .map(|&dst| {
                        self.body.array_select(dst).map(|select| self.lower_array_index(&select))
                    })
                    .collect()
            })
            .collect();

        // the values of all arguments, then their places
        let inits: Vec<ArgInit> = zip(&args, &arrays)
            .enumerate()
            .map(|(i, (&(arg, expr), array))| {
                let is_input = arg.is_input(db);
                match array {
                    // a function of `$limit` has no other arguments than these
                    None if is_input => ArgInit::Value(match early.get(i) {
                        Some(&Some(val)) => val,
                        _ => self.lower_expr(expr),
                    }),
                    None => ArgInit::Value(self.initial_value(&arg.ty(db))),
                    Some((elems, _)) if !is_input => {
                        let init = self.initial_value(&arg.ty(db));
                        ArgInit::Elements(vec![init; elems.len()])
                    }
                    // a list that stands several times ('{n{a, b}}): each value is computed
                    // once
                    Some((elems, ArrayArgSrc::Pattern(vals, places))) => {
                        let vals: Vec<Value> =
                            vals.iter().map(|&val| self.lower_expr(val)).collect();
                        debug_assert_eq!(places.len(), elems.len());
                        ArgInit::Elements(places.iter().map(|&at| vals[at as usize]).collect())
                    }
                    Some((_, ArrayArgSrc::Vars(vars))) => ArgInit::Elements(
                        vars.iter().map(|&var| self.ctx.read_variable(var)).collect(),
                    ),
                    Some((_, ArrayArgSrc::Params(params))) => ArgInit::Elements(
                        params.iter().map(|&param| self.ctx.read_parameter(param)).collect(),
                    ),
                }
            })
            .collect();
        // The call of a parameter's value starts with the initial values of the variables
        // of the function, behind the values of its arguments (a call among them has its
        // own) and in front of the elements of an argument that is an array. An initial
        // value that calls back into the function is not followed a second time.
        //
        // So does the call of the first value of a variable of the module
        // (`LoweringCtx::lower_var_init`), which also puts back what the variables of the
        // function were (`kept`): the analog block is lowered behind the first values.
        let mut kept = Vec::new();
        let starts = self.ctx.param_value || self.ctx.first_value;
        if starts && !self.ctx.var_inits.contains(&fun) {
            self.ctx.var_inits.push(fun);
            for var in fun.variables(db) {
                let init = self.ctx.lower_expr_body(var.init(db).borrow(), 0);
                if self.ctx.first_value {
                    kept.push((var, self.ctx.use_place(PlaceKind::Var(var))));
                }
                self.ctx.def_place(PlaceKind::Var(var), init);
            }
            self.ctx.var_inits.pop();
        }
        for (arg, init) in lim_args {
            self.ctx.def_place(PlaceKind::FunctionArg(arg), init);
        }
        for ((&(arg, _), array), init) in zip(zip(&args, &arrays), inits) {
            match (array, init) {
                (None, ArgInit::Value(init)) => {
                    self.ctx.def_place(PlaceKind::FunctionArg(arg), init)
                }
                (Some((elems, _)), ArgInit::Elements(inits)) => {
                    for (&elem, init) in zip(elems, inits) {
                        self.ctx.def_place(PlaceKind::Var(elem), init);
                    }
                }
                _ => unreachable!("an array has elements and a single argument a value"),
            }
        }

        let init = self.initial_value(&fun.return_ty(db));
        self.ctx.def_place(PlaceKind::FunctionReturn(fun), init);

        // A `return` of the function jumps to the block behind its body (Verilog-AMS 2023,
        // 5.11), which the first `return` makes. The loops of the function are its own: a
        // jump in it never belongs to a loop around the call.
        self.ctx.returns.push(None);
        let body = fun.body(db);
        BodyLoweringCtx { body: body.borrow(), path: self.path, ctx: self.ctx }.lower_entry_stmts();
        if let Some(exit) = self.ctx.returns.pop().unwrap() {
            self.ctx.ins().jump(exit);
            self.ctx.switch_to_block(exit);
            self.ctx.seal_block(exit);
        }

        // write outputs back to original (including possibly required cast)
        for ((&(arg, expr), array), index) in zip(zip(&args, &arrays), output_index) {
            if !arg.is_output(db) {
                continue;
            }
            match array {
                None => {
                    let mut val = self.ctx.use_place(PlaceKind::FunctionArg(arg));
                    // casting in reverse here since we write back
                    if let Some((dst, src)) = self.body.needs_cast(expr) {
                        val = self.ctx.insert_cast(val, src, &dst)
                    }
                    self.assign(expr, index[0], val);
                }
                // what the function left in the elements, then the variables of the call:
                // "copy out" (4.7.2.4)
                Some((elems, src)) => {
                    let vals: Vec<Value> =
                        elems.iter().map(|&elem| self.ctx.read_variable(elem)).collect();
                    match src {
                        ArrayArgSrc::Pattern(dsts, _) => {
                            for ((&dst, index), val) in zip(zip(dsts, index), vals) {
                                self.assign(dst, index, val)
                            }
                        }
                        ArrayArgSrc::Vars(vars) => {
                            for (&var, val) in zip(vars, vals) {
                                self.ctx.def_place(PlaceKind::Var(var), val)
                            }
                        }
                        ArrayArgSrc::Params(_) => {
                            unreachable!("an array of parameters is given to no output argument")
                        }
                    }
                }
            }
        }
        for (var, val) in kept {
            self.ctx.def_place(PlaceKind::Var(var), val);
        }

        self.ctx.use_place(PlaceKind::FunctionReturn(fun))
    }

    fn lower_builtin(&mut self, expr: ExprId, builtin: BuiltIn, args: &[ExprId]) -> Value {
        let signature = self.body.get_call_signature(expr);
        // The arguments that are evaluated, and no others: what is left out by the mode
        // (`transition`, `slew`, `last_crossing`) or always (`idtmod`, a random function
        // with a type string) is decided there, also for `lower_user_fun`, which looks
        // for a call of `$limit` in an argument.
        let args = self.body.evaluated_args(expr, builtin, args, self.ctx.compact);
        match builtin {
            BuiltIn::abs => {
                let (negate, comparison, zero) = match_signature!(signature:
                    ABS_REAL => (Opcode::Fneg, Opcode::Flt,  F_ZERO),
                    ABS_INT => (Opcode::Ineg, Opcode::Ilt, ZERO)
                );
                let val = self.lower_expr(args[0]);
                let (inst, dfg) = self.ctx.ins().binary(comparison, val, zero);
                let cond = dfg.first_result(inst);

                self.lower_select_with(
                    cond,
                    |sel| {
                        let (inst, dfg) = sel.ctx.ins().unary(negate, val);
                        dfg.first_result(inst)
                    },
                    |_| val,
                )
            }
            BuiltIn::acos => {
                let arg0 = self.lower_expr(args[0]);
                self.ctx.ins().acos(arg0)
            }
            BuiltIn::acosh => {
                let arg0 = self.lower_expr(args[0]);
                self.ctx.ins().acosh(arg0)
            }
            BuiltIn::asin => {
                let arg0 = self.lower_expr(args[0]);
                self.ctx.ins().asin(arg0)
            }
            BuiltIn::asinh => {
                let arg0 = self.lower_expr(args[0]);
                self.ctx.ins().asinh(arg0)
            }
            BuiltIn::atan => {
                let arg0 = self.lower_expr(args[0]);
                self.ctx.ins().atan(arg0)
            }
            BuiltIn::atan2 => {
                let arg0 = self.lower_expr(args[0]);
                let arg1 = self.lower_expr(args[1]);
                self.ctx.ins().atan2(arg0, arg1)
            }
            BuiltIn::atanh => {
                let arg0 = self.lower_expr(args[0]);
                self.ctx.ins().atanh(arg0)
            }
            BuiltIn::cos => {
                let arg0 = self.lower_expr(args[0]);
                self.ctx.ins().cos(arg0)
            }
            BuiltIn::cosh => {
                let arg0 = self.lower_expr(args[0]);
                self.ctx.ins().cosh(arg0)
            }
            // TODO implement limexp properly
            BuiltIn::exp => {
                let arg0 = self.lower_expr(args[0]);
                self.ctx.ins().exp(arg0)
            }
            BuiltIn::expm1 => {
                let arg0 = self.lower_expr(args[0]);
                self.ctx.ins().expm1(arg0)
            }

            BuiltIn::limexp => {
                let arg0 = self.lower_expr(args[0]);
                // let (state, store) = self.stateful_callback(CallBackKind::StoreState);
                let cut_off = self.ctx.fconst(1e30f64.ln());
                let off = self.ctx.fconst(1e30f64);

                // let change = self.ctx.ins().fsub(arg0, state);
                let linearize = self.ctx.ins().fgt(arg0, cut_off);
                self.ctx.make_select(linearize, |func, linearize| {
                    if linearize {
                        let delta = func.ins().fsub(arg0, cut_off);
                        let lin = func.ins().fmul(off, delta);
                        func.ins().fadd(off, lin)
                    } else {
                        func.ins().exp(arg0)
                    }
                })
            }
            BuiltIn::floor => {
                let arg0 = self.lower_expr(args[0]);
                self.ctx.ins().floor(arg0)
            }
            BuiltIn::hypot => {
                let arg0 = self.lower_expr(args[0]);
                let arg1 = self.lower_expr(args[1]);
                self.ctx.ins().hypot(arg0, arg1)
            }
            BuiltIn::ln => {
                let arg0 = self.lower_expr(args[0]);
                self.ctx.ins().ln(arg0)
            }
            BuiltIn::ln1p => {
                let arg0 = self.lower_expr(args[0]);
                self.ctx.ins().ln1p(arg0)
            }
            BuiltIn::sin => {
                let arg0 = self.lower_expr(args[0]);
                self.ctx.ins().sin(arg0)
            }
            BuiltIn::sinh => {
                let arg0 = self.lower_expr(args[0]);
                self.ctx.ins().sinh(arg0)
            }
            BuiltIn::sqrt => {
                let arg0 = self.lower_expr(args[0]);
                self.ctx.ins().sqrt(arg0)
            }
            BuiltIn::tan => {
                let arg0 = self.lower_expr(args[0]);
                self.ctx.ins().tan(arg0)
            }
            BuiltIn::tanh => {
                let arg0 = self.lower_expr(args[0]);
                self.ctx.ins().tanh(arg0)
            }
            BuiltIn::clog2 => {
                let arg0 = self.lower_expr(args[0]);
                self.ctx.ins().clog2(arg0)
            }
            // $rtoi cuts the fraction of the real off (IEEE Std 1364-2005, 17.8, to which
            // Verilog-AMS 2023, 9.11 refers): the floor, and one more for a negative value
            // that has a fraction. The conversion of a real to an integer rounds instead.
            BuiltIn::rtoi => {
                let arg0 = self.lower_expr(args[0]);
                let floor = self.ctx.ins().floor(arg0);
                let negative = self.ctx.ins().flt(arg0, F_ZERO);
                let negative = self.ctx.ins().bicast(negative);
                let fraction = self.ctx.ins().fne(floor, arg0);
                let fraction = self.ctx.ins().bicast(fraction);
                let one_more = self.ctx.ins().iand(negative, fraction);
                // added as a real: the floor of -2147483648.5 is not an integer value, the
                // result -2147483648 is
                let one_more = self.ctx.ins().ifcast(one_more);
                let truncated = self.ctx.ins().fadd(floor, one_more);
                self.ctx.ins().ficast(truncated)
            }
            BuiltIn::itor => {
                let arg0 = self.lower_expr(args[0]);
                self.ctx.ins().ifcast(arg0)
            }
            BuiltIn::log10 | BuiltIn::log => {
                let arg0 = self.lower_expr(args[0]);
                self.ctx.ins().log(arg0)
            }
            BuiltIn::ceil => {
                let arg0 = self.lower_expr(args[0]);
                self.ctx.ins().ceil(arg0)
            }

            BuiltIn::max => {
                let comparison = match_signature!(signature: MAX_REAL => InstBuilder::fgt, MAX_INT => InstBuilder::igt);
                let arg0 = self.lower_expr(args[0]);
                let arg1 = self.lower_expr(args[1]);
                let cond = comparison(self.ctx.ins(), arg0, arg1);
                self.lower_select_with(cond, |_| arg0, |_| arg1)
            }
            BuiltIn::min => {
                let comparison = match_signature!(signature: MAX_REAL => InstBuilder::flt, MAX_INT => InstBuilder::ilt);
                let arg0 = self.lower_expr(args[0]);
                let arg1 = self.lower_expr(args[1]);
                let cond = comparison(self.ctx.ins(), arg0, arg1);
                self.lower_select_with(cond, |_| arg0, |_| arg1)
            }
            BuiltIn::pow => {
                let arg0 = self.lower_expr(args[0]);
                let arg1 = self.lower_expr(args[1]);
                self.ctx.ins().pow(arg0, arg1)
            }

            // the text is a value, and the task assigns it to its first argument
            BuiltIn::swrite | BuiltIn::sformat => {
                let text = self.str_format(args);
                self.assign(args[0], None, text);
                GRAVESTONE
            }
            BuiltIn::sscanf => self.lower_sscanf(args),
            BuiltIn::write => {
                self.ins_display(DisplayKind::Display, false, args);
                GRAVESTONE
            }
            BuiltIn::display | BuiltIn::strobe => {
                self.ins_display(DisplayKind::Display, true, args);
                GRAVESTONE
            }
            // The text of `$strobe` at every execution. The simulator knows which step is
            // accepted and what the task showed last: it is told which task this is and
            // what to compare (`DisplayKind::Monitor`), and shows the text or not.
            BuiltIn::monitor => {
                let site = self.ctx.new_monitor_site();
                self.ins_display(DisplayKind::Monitor(site), true, args);
                GRAVESTONE
            }
            BuiltIn::debug => {
                self.ins_display(DisplayKind::Debug, true, args);
                GRAVESTONE
            }

            // The file tasks (Verilog-AMS 2023, 9.5). The simulator owns the files: the
            // module calls it where the statement runs (`CallBackKind::FileOpen`). An
            // `$fopen` gives a value that is kept from one call to the next, so in a
            // statement of the set-up it runs at the event only (`LoweringCtx::call`);
            // the others are system tasks.
            BuiltIn::fopen => {
                let typed = args.len() == 2;
                let call_args: Vec<Value> = args.iter().map(|&arg| self.lower_expr(arg)).collect();
                self.ctx.call1(CallBackKind::FileOpen { typed }, &call_args)
            }
            BuiltIn::fclose => {
                let descriptor = self.lower_expr(args[0]);
                self.ctx.system_task(CallBackKind::FileClose, &[descriptor]);
                GRAVESTONE
            }
            BuiltIn::fwrite => {
                self.ins_file_display(DisplayKind::Display, false, args);
                GRAVESTONE
            }
            // as `$display`, `$strobe` and `$monitor` above: a text at every execution
            BuiltIn::fdisplay | BuiltIn::fstrobe => {
                self.ins_file_display(DisplayKind::Display, true, args);
                GRAVESTONE
            }
            BuiltIn::fmonitor => {
                let site = self.ctx.new_monitor_site();
                self.ins_file_display(DisplayKind::Monitor(site), true, args);
                GRAVESTONE
            }
            BuiltIn::fdebug => {
                self.ins_file_display(DisplayKind::Debug, true, args);
                GRAVESTONE
            }

            BuiltIn::warning => {
                self.ins_display(DisplayKind::Warn, true, args);
                GRAVESTONE
            }
            BuiltIn::error => {
                self.ins_display(DisplayKind::Error, true, args);
                GRAVESTONE
            }
            BuiltIn::info => {
                self.ins_display(DisplayKind::Info, true, args);
                GRAVESTONE
            }

            BuiltIn::fatal => {
                if self.ctx.intern.fatal_under_condition {
                    // `if (always) $fatal(...);`: the flow goes on behind the task, see
                    // `MirBuilder::with_fatal_under_condition`
                    let always = self.ctx.ins().optbarrier(TRUE);
                    self.lower_cond_with(always, |mut ctx, reached| {
                        if reached {
                            ctx.lower_fatal(args);
                        }
                    });
                } else {
                    self.lower_fatal(args);
                }

                GRAVESTONE
            }
            // "returns one (1) if any argument matches the current analysis type"
            // (Verilog-AMS 2023, 4.6.1)
            BuiltIn::analysis => {
                let mut any = None;
                for &arg in args {
                    let name = self.lower_expr(arg);
                    let matches = self.ctx.call1(CallBackKind::Analysis, &[name]);
                    any = Some(match any {
                        Some(any) => self.ctx.ins().ior(any, matches),
                        None => matches,
                    });
                }
                any.unwrap()
            }

            BuiltIn::noise_table
            | BuiltIn::noise_table_log
            | BuiltIn::white_noise
            | BuiltIn::ac_stim
            | BuiltIn::flicker_noise
                if self.ctx.no_equations =>
            {
                F_ZERO
            }

            BuiltIn::white_noise => {
                // we create a dedicated callback for each noise source
                // by giving every source a unique index. Kind of ineffcient
                // but necessary to avoid accidental correlation/opimization
                // (for example white_noise(x) - white_noise(x) is not zero)
                let idx = self.ctx.num_noise_sources;
                self.ctx.num_noise_sources += 1;
                let name = if signature == WHITE_NOISE_NAME {
                    let name = self.body.as_literal(args[1]).unwrap().unwrap_str();
                    self.ctx.func.interner.get_or_intern(name)
                } else {
                    let name = format!("unnamed{idx}");
                    self.ctx.func.interner.get_or_intern(name)
                };
                let pwr = self.lower_expr(args[0]);
                self.ctx.call1(CallBackKind::WhiteNoise { name, idx }, &[pwr])
            }
            BuiltIn::flicker_noise => {
                // see above
                let idx = self.ctx.num_noise_sources;
                self.ctx.num_noise_sources += 1;
                let name = if signature == FLICKER_NOISE_NAME {
                    let name = self.body.as_literal(args[2]).unwrap().unwrap_str();
                    self.ctx.func.interner.get_or_intern(name)
                } else {
                    let name = format!("unnamed{idx}");
                    self.ctx.func.interner.get_or_intern(name)
                };
                let pwr = self.lower_expr(args[0]);
                let exp = self.lower_expr(args[1]);
                self.ctx.call1(CallBackKind::FlickerNoise { name, idx }, &[pwr, exp])
            }
            BuiltIn::noise_table | BuiltIn::noise_table_log => {
                // see above
                let idx = self.ctx.num_noise_sources;
                self.ctx.num_noise_sources += 1;
                let name = if matches!(signature, NOISE_TABLE_INLINE_NAME | NOISE_TABLE_FILE_NAME) {
                    let name = self.body.as_literal(args[1]).unwrap().unwrap_str();
                    self.ctx.func.interner.get_or_intern(name)
                } else {
                    let name = format!("unnamed{idx}");
                    self.ctx.func.interner.get_or_intern(name)
                };
                let log = builtin == BuiltIn::noise_table_log;
                let file = matches!(signature, NOISE_TABLE_FILE | NOISE_TABLE_FILE_NAME);
                self.lower_noise_table(expr, args[0], file, log, name, idx)
            }

            BuiltIn::abstime => self.ctx.use_param(ParamKind::Abstime),

            BuiltIn::ddt => {
                if self.ctx.no_equations {
                    return F_ZERO;
                }
                let arg = self.lower_expr(args[0]);
                self.ctx.call1(CallBackKind::TimeDerivative, &[arg])
            }

            BuiltIn::idt | BuiltIn::idtmod if self.ctx.no_equations => {
                match signature {
                    IDT_NO_IC => F_ZERO, // fair enough approximation
                    _ => self.lower_expr(args[1]),
                }
            }

            BuiltIn::idt => {
                let kind = match_signature! {
                    signature:
                        IDT_NO_IC => IdtKind::Basic,
                        IDT_IC => IdtKind::Ic,
                        // we currently do not support tolerance
                        IDT_IC_ASSERT | IDT_IC_ASSERT_TOL | IDT_IC_ASSERT_NATURE => IdtKind::Assert
                };

                self.lower_integral(kind, args)
            }

            BuiltIn::idtmod => {
                let kind = match_signature! {
                    signature:
                        IDTMOD_NO_IC => IdtKind::Basic,
                        IDTMOD_IC => IdtKind::Ic,
                        IDTMOD_IC_MODULUS => IdtKind::Modulus,
                        // we currently do not support tolerance
                        IDTMOD_IC_MODULUS_OFFSET
                        | IDTMOD_IC_MODULUS_OFFSET_TOL
                        | IDTMOD_IC_MODULUS_OFFSET_NATURE => IdtKind::ModulusOffset
                };

                self.lower_integral(kind, args)
            }

            BuiltIn::flow => {
                let res = match_signature! {
                    signature:
                        NATURE_ACCESS_NODES|NATURE_ACCESS_NODE_GND => self.nodes_from_args(
                            args,
                            |hi, lo| ParamKind::Current(CurrentKind::Unnamed{hi,lo})
                        ),
                        NATURE_ACCESS_BRANCH => {
                            let branch = self.body.into_branch(args[0]);
                            // a port branch that is declared (`branch (<a>) pa;`) has the
                            // flow into its port, as `I(<a>)` has
                            let kind = match branch.kind(self.ctx.db) {
                                hir::BranchKind::PortFlow(port) => CurrentKind::Port(port),
                                _ => CurrentKind::Branch(branch),
                            };
                            self.ctx.read_param(ParamKind::Current(kind))
                        },
                        NATURE_ACCESS_PORT_FLOW => self.ctx.use_param(ParamKind::Current(
                            CurrentKind::Port(self.body.into_port_flow(args[0]))
                        ))
                };
                // AB: Do not divide flow probe.
                //     Flow unknowns correspond to the flow of a single parallel instance.
                //     HIR equation describes a single parallel instance.
                //     Handle $mfactor at a lower level.
                // let mfactor = self.ctx.use_param(ParamKind::ParamSysFun(ParamSysFun::mfactor));
                // return self.ctx.ins().fdiv(res, mfactor);
                return res;
            }
            BuiltIn::potential => {
                match_signature! {
                    signature:
                        NATURE_ACCESS_NODES|NATURE_ACCESS_NODE_GND => self.nodes_from_args( args, |hi,lo|ParamKind::Voltage{hi,lo}),
                        NATURE_ACCESS_BRANCH => {
                            let branch = self.body.into_branch(args[0]).kind(self.ctx.db);
                            self.ctx.nodes(branch.unwrap_hi_node(), branch.lo_node(), |hi, lo| ParamKind::Voltage{ hi, lo })
                        }
                }
            }
            BuiltIn::vt => {
                // TODO make this a database input
                const KB: f64 = 1.3806488e-23;
                const Q: f64 = 1.602176565e-19;

                let fac = self.ctx.fconst(KB / Q);
                let temp = match args.get(0) {
                    Some(temp) => self.lower_expr(*temp),
                    None => self.ctx.use_param(ParamKind::Temperature),
                };

                self.ctx.ins().fmul(fac, temp)
            }

            BuiltIn::table_model => self.lower_table_model(expr),

            BuiltIn::ddx => {
                let val = self.lower_expr(args[0]);
                let unknown = self.lower_expr(args[1]);
                // What a probe is lowered to: its parameter; the negative of the parameter
                // of the reverse probe, where the module reads that one too or where the
                // plus node is the ground; the constant zero for the ground alone.
                let (unknown, reversed) = match self.ctx.dfg().value_def(unknown) {
                    ValueDef::Param(_) => (unknown, false),
                    ValueDef::Result(inst, _) => {
                        debug_assert_eq!(self.ctx.dfg().insts[inst].opcode(), Opcode::Fneg);
                        (self.ctx.dfg().instr_args(inst)[0], true)
                    }
                    // The potential of the ground is no unknown of the simulator, and
                    // nothing depends on it: "If the expression does not depend explicitly
                    // on the unknown, then ddx() returns zero (0)."
                    _ => return F_ZERO,
                };
                let call = if signature == DDX_POT {
                    let node = self.ctx.unwrap_node(unknown);
                    CallBackKind::NodeDerivative(node)
                } else {
                    CallBackKind::Derivative(self.ctx.dfg().value_def(unknown).unwrap_param())
                };
                let derivative = self.ctx.call1(call, &[val]);
                // the derivative by the reverse of a probe is the negative of that by the
                // probe
                if reversed {
                    self.ctx.ins().fneg(derivative)
                } else {
                    derivative
                }
            }
            BuiltIn::temperature => self.ctx.use_param(ParamKind::Temperature),
            BuiltIn::simparam => {
                let arg0 = self.lower_expr(args[0]);
                let at_setup = self.ctx.asks_at_setup();
                match_signature! {signature:
                    SIMPARAM_NO_DEFAULT => {
                        self.ctx.call1(CallBackKind::SimParam { at_setup }, &[arg0])
                    },
                    SIMPARAM_DEFAULT => {
                        let arg1 = self.lower_expr(args[1]);
                        let with_default = CallBackKind::SimParamOpt { at_setup };
                        if self.is_number(arg1, 8) {
                            self.ctx.call1(with_default, &[arg0, arg1])
                        } else {
                            // Where the simulator does not have the parameter, the value is
                            // that of the default expression, with its derivatives: the
                            // result of the call has none. The simulator has the parameter
                            // if the call gives the same value for two defaults.
                            let with_zero = self.ctx.call1(with_default.clone(), &[arg0, F_ZERO]);
                            let with_one = self.ctx.call1(with_default, &[arg0, F_ONE]);
                            let known = self.ctx.ins().feq(with_zero, with_one);
                            self.ctx.make_select(known, |_, known| {
                                if known {
                                    with_zero
                                } else {
                                    arg1
                                }
                            })
                        }
                    }
                }
            }
            BuiltIn::simparam_str => {
                let arg0 = self.lower_expr(args[0]);
                let at_setup = self.ctx.asks_at_setup();
                self.ctx.call1(CallBackKind::SimParamStr { at_setup }, &[arg0])
            }
            BuiltIn::param_given => self
                .ctx
                .use_param(ParamKind::ParamGiven { param: self.body.into_parameter(args[0]) }),
            BuiltIn::port_connected => {
                self.ctx.use_param(ParamKind::PortConnected { port: self.body.into_node(args[0]) })
            }
            BuiltIn::bound_step => {
                let step_size = self.lower_expr(args[0]);
                self.ctx.def_place(PlaceKind::BoundStep, step_size);
                GRAVESTONE
            }

            BuiltIn::limit if signature == LIMIT_BUILTIN_FUNCTION && !self.ctx.no_equations => {
                let new_val = self.lower_expr(args[0]);
                let limit = self.ctx.start_limit(new_val);
                let prev_val = self.ctx.use_param(ParamKind::PrevState(limit.state));
                let name = self.body.as_literal(args[1]).unwrap().unwrap_str();
                let name = self.ctx.func.interner.get_or_intern(name);
                let mut call_args = vec![new_val, prev_val];
                call_args.extend(args[2..].iter().map(|arg| self.lower_expr(*arg)));

                let enable_lim = self.ctx.use_param(ParamKind::EnableLim);
                let res = self.ctx.make_select(enable_lim, |func, lim| {
                    if lim {
                        func.call1(
                            CallBackKind::BuiltinLimit { name, num_args: args.len() as u32 },
                            &call_args,
                        )
                    } else {
                        new_val
                    }
                });

                self.ctx.finish_limit(limit, res)
            }
            BuiltIn::discontinuity => {
                // without an argument it behaves as $discontinuity(0)
                let degree = args.first().map_or(ZERO, |&arg| self.lower_expr(arg));
                let in_limit = self.ctx.inside_lim;
                self.ctx.system_task(CallBackKind::Discontinuity { in_limit }, &[degree]);
                GRAVESTONE
            }
            BuiltIn::finish => {
                // Finish code is 1 (used for translation MIR->IR)
                let call_args = vec![];
                self.ctx.system_task(CallBackKind::SetRetFlag(RetFlag::Finish), &call_args);
                GRAVESTONE
            }

            BuiltIn::stop => {
                // Stop code is 2 (used for translation MIR->IR)
                let call_args = vec![];
                self.ctx.system_task(CallBackKind::SetRetFlag(RetFlag::Stop), &call_args);
                GRAVESTONE
            }

            BuiltIn::absdelay => {
                let delay_idx = self.ctx.intern.absdelay_equations.len() as u32;
                let y_expr = self.lower_expr(args[0]);
                let mut td = self.lower_expr(args[1]);
                let has_maxdelay = signature == ABSDELAY_MAX;
                if has_maxdelay {
                    let tdmax = self.lower_expr(args[2]);
                    // Store the raw (unclamped) upper bound for OSDI exposure.
                    self.ctx.def_place(PlaceKind::AbsDelayMax(delay_idx), tdmax);
                    let use_td = self.ctx.ins().fle(td, tdmax);
                    td = self.lower_select_with(use_td, |_| td, |_| tdmax);
                }

                // Synthetic input node: equation V(y_synth) = y_expr
                let (eq_y, y_val) =
                    self.ctx.implicit_equation(ImplicitEquationKind::AbsDelayInput(delay_idx));
                // Output node: equation stamped entirely by the simulator (history lookup)
                let (eq_z, z_val) =
                    self.ctx.implicit_equation(ImplicitEquationKind::AbsDelayOutput(delay_idx));

                self.ctx.intern.absdelay_equations.push((eq_y, eq_z, has_maxdelay));

                // Resistive residual for eq_y: y_expr - V(y_synth) = 0
                let resist_y = self.ctx.ins().fsub(y_expr, y_val);
                self.ctx.def_resist_residual(resist_y, eq_y);

                // Store td so the simulator can read it during matrix stamping
                self.ctx.def_place(PlaceKind::AbsDelayTime(delay_idx), td);

                // The absdelay result is V(z); eq_z's equation is handled by the simulator
                z_val
            }
            // a compact model has the first argument of these two alone (`args`, see above)
            BuiltIn::slew if args.len() > 1 => self.lower_slew(args),
            BuiltIn::transition if !self.ctx.compact => self.lower_transition(args),
            BuiltIn::slew | BuiltIn::transition | BuiltIn::limit => self.lower_expr(args[0]),
            BuiltIn::last_crossing if !args.is_empty() => self.lower_last_crossing(args),
            // compact models have no crossings, and no argument of the call
            BuiltIn::last_crossing => self.ctx.fconst(-1.0),

            BuiltIn::laplace_nd
            | BuiltIn::laplace_np
            | BuiltIn::laplace_zd
            | BuiltIn::laplace_zp => self.lower_laplace(builtin, args),

            BuiltIn::random
            | BuiltIn::arandom
            | BuiltIn::dist_uniform
            | BuiltIn::dist_normal
            | BuiltIn::dist_exponential
            | BuiltIn::dist_poisson
            | BuiltIn::dist_chi_square
            | BuiltIn::dist_t
            | BuiltIn::dist_erlang
            | BuiltIn::rdist_uniform
            | BuiltIn::rdist_normal
            | BuiltIn::rdist_exponential
            | BuiltIn::rdist_poisson
            | BuiltIn::rdist_chi_square
            | BuiltIn::rdist_t
            | BuiltIn::rdist_erlang => self.lower_random(builtin, signature, args),

            _ => unreachable!(),
        }
    }

    /// Lowers `$random`/`$arandom`/`$dist_*`/`$rdist_*`.
    ///
    /// - `$arandom(seed, type)`, `$rdist_*(seed, ..., type)` return the mean of the
    ///   distribution (0, (start + end) / 2, mean, df; 0 for `$rdist_t`), the seed
    ///   is ignored.
    /// - `$random(var)`, `$arandom(var)`, `$dist_*(var, ...)`,
    ///   `$rdist_*(var, ...)`: the generator state is the variable.
    /// - In initializers `$arandom(constant)` and `$rdist_*(constant, ...)` are
    ///   pure: they return the first value of the sequence of the seed.
    /// - `$random()`, `$arandom()`, `$arandom(constant)`,
    ///   `$rdist_*(constant, ...)`: the generator state is hidden state. Each
    ///   call site gets a site id. Init seeds the state with the constant or
    ///   (without one) with the entity seed mixed with the site id.
    ///
    /// A generator call computes the next state and returns its random value.
    fn lower_random(
        &mut self,
        builtin: BuiltIn,
        signature: hir::signatures::Signature,
        args: &[ExprId],
    ) -> Value {
        // IEEE 1364-2005 generator (--ieee1364)
        let ieee1364 = self.ctx.db.ieee1364_flag();
        let gen = match builtin {
            BuiltIn::dist_uniform => RandomGen::UniformInt,
            BuiltIn::dist_normal => RandomGen::NormalInt,
            BuiltIn::dist_exponential => RandomGen::ExponentialInt,
            BuiltIn::dist_poisson => RandomGen::PoissonInt,
            BuiltIn::dist_chi_square => RandomGen::ChiSquareInt,
            BuiltIn::dist_t => RandomGen::TInt,
            BuiltIn::dist_erlang => RandomGen::ErlangInt,
            BuiltIn::rdist_uniform => RandomGen::UniformReal,
            BuiltIn::rdist_normal => RandomGen::NormalReal,
            BuiltIn::rdist_exponential => RandomGen::ExponentialReal,
            BuiltIn::rdist_poisson => RandomGen::PoissonReal,
            BuiltIn::rdist_chi_square => RandomGen::ChiSquareReal,
            BuiltIn::rdist_t => RandomGen::TReal,
            BuiltIn::rdist_erlang => RandomGen::ErlangReal,
            _ => RandomGen::Random,
        };
        let next_cb = CallBackKind::RandomNext { gen, ieee1364 };
        let value_cb = CallBackKind::RandomValue { gen, ieee1364 };
        let zero = if gen.is_real() { F_ZERO } else { ZERO };
        // RandomNext and RandomValue both take the old state (followed by the
        // generator arguments)
        match RandomForm::new(builtin, signature).unwrap() {
            // `args` of a call with a type string are what its mean needs
            // (`BodyRef::evaluated_args`): start and end
            RandomForm::Typed if builtin == BuiltIn::rdist_uniform => {
                let start = self.lower_expr(args[0]);
                let end = self.lower_expr(args[1]);
                let sum = self.ctx.ins().fadd(start, end);
                let half = self.ctx.fconst(0.5);
                self.ctx.ins().fmul(sum, half)
            }
            // mean, mean, df
            RandomForm::Typed
                if matches!(
                    builtin,
                    BuiltIn::rdist_normal
                        | BuiltIn::rdist_exponential
                        | BuiltIn::rdist_poisson
                        | BuiltIn::rdist_chi_square
                ) =>
            {
                self.lower_expr(args[0])
            }
            // mean
            RandomForm::Typed if builtin == BuiltIn::rdist_erlang => self.lower_expr(args[0]),
            // $arandom, $rdist_t (0 also for df <= 1, where the mean is undefined)
            RandomForm::Typed => zero,
            RandomForm::VarSeed => {
                let state = self.lower_expr(args[0]);
                let mut operands = vec![state];
                operands.extend(args[1..].iter().map(|&arg| self.lower_expr(arg)));
                let next = self.ctx.call1(next_cb, &operands);
                self.assign(args[0], None, next);
                self.ctx.call1(value_cb, &operands)
            }
            RandomForm::ConstSeed if self.ctx.pure_random => {
                let operands: Vec<_> = args.iter().map(|&arg| self.lower_expr(arg)).collect();
                self.ctx.call1(value_cb, &operands)
            }
            // rejected by validation (requires full Verilog-A semantics)
            _ if self.ctx.compact || self.ctx.pure_random => zero,
            _ => {
                let idx = self.ctx.num_randoms;
                self.ctx.num_randoms += 1;
                if let Some(&seed) = args.first() {
                    self.ctx.random_seeds.push((idx, self.body.to_body(), seed));
                }
                // the current state (initialized with the accepted state at entry) so that
                // each execution of the call (e.g. in a loop) advances the generator
                let state = self.ctx.use_place(PlaceKind::RandomOutput(idx));
                // the arguments after the (constant) seed
                let mut operands = vec![state];
                operands.extend(args.iter().skip(1).map(|&arg| self.lower_expr(arg)));
                let next = self.ctx.call1(next_cb, &operands);
                self.ctx.def_place(PlaceKind::RandomOutput(idx), next);
                self.ctx.call1(value_cb, &operands)
            }
        }
    }

    /// Lowers `slew(x, max_pos_slew_rate [, max_neg_slew_rate])`.
    ///
    /// The output of each call site is hidden state (`last_x`). If `dt != 0` and
    /// `$abstime != 0` the change `x - last_x` is limited to
    /// `[max_neg_slew_rate * dt, max_pos_slew_rate * dt]`. Otherwise the output is
    /// `x`. The negative rate defaults to `-max_pos_slew_rate`. While slewing the
    /// derivative of the output with respect to `x` is zero.
    fn lower_slew(&mut self, args: &[ExprId]) -> Value {
        let x = self.lower_expr(args[0]);
        let max_slew = self.lower_expr(args[1]);
        let min_slew = if let Some(&arg) = args.get(2) {
            self.lower_expr(arg)
        } else {
            self.ctx.ins().fneg(max_slew)
        };

        let idx = self.ctx.num_slews;
        self.ctx.num_slews += 1;
        let last_x = self.ctx.use_param(ParamKind::HiddenState(HiddenStateKey::Slew(idx)));
        let dt = self.ctx.use_param(ParamKind::TimeStep);
        let t = self.ctx.use_param(ParamKind::Abstime);

        let dt_nonzero = self.ctx.ins().fne(dt, F_ZERO);
        let t_nonzero = self.ctx.ins().fne(t, F_ZERO);
        let limit = self.lower_select_with(dt_nonzero, |_| t_nonzero, |_| FALSE);
        let x = self.lower_select_with(
            limit,
            |mut ctx| {
                let delta = ctx.ctx.ins().fsub(x, last_x);
                let max_delta = ctx.ctx.ins().fmul(max_slew, dt);
                let rising = ctx.ctx.ins().fgt(delta, max_delta);
                ctx.lower_select_with(
                    rising,
                    |ctx| ctx.ctx.ins().fadd(last_x, max_delta),
                    |mut ctx| {
                        let min_delta = ctx.ctx.ins().fmul(min_slew, dt);
                        let falling = ctx.ctx.ins().flt(delta, min_delta);
                        ctx.lower_select_with(
                            falling,
                            |ctx| ctx.ctx.ins().fadd(last_x, min_delta),
                            |_| x,
                        )
                    },
                )
            },
            |_| x,
        );
        self.ctx.def_place(PlaceKind::SlewOutput(idx), x);
        x
    }

    /// Lowers `transition(x [, td [, tr [, tf [, time_tol]]]])`.
    ///
    /// The input of each call site is hidden state. Eval stores `$abstime + td`,
    /// `tr`, `tf`, and `time_tol` for the simulator, which computes the output
    /// waveform. If `dt > 0` the output is read from the slot written by the
    /// simulator (its derivative with respect to `x` is zero). Otherwise the output
    /// is `x`. `td`, `tr`, and `time_tol` default to 0, `tf` defaults to `tr`.
    /// Negative values are clamped to 0. Where `tr` and `tf` are both zero then, they are
    /// the time of the `` `default_transition `` that precedes the module, if there is one.
    fn lower_transition(&mut self, args: &[ExprId]) -> Value {
        let x = self.lower_expr(args[0]);
        let mut arg = |i: usize| args.get(i).map(|&arg| self.lower_expr(arg));
        let td = arg(1).unwrap_or(F_ZERO);
        let tr = arg(2).unwrap_or(F_ZERO);
        let tf = arg(3).unwrap_or(tr);
        let time_tol = arg(4).unwrap_or(F_ZERO);
        // negative delays, transition times and tolerances are treated as 0
        let [td, mut tr, mut tf, time_tol] = [td, tr, tf, time_tol].map(|val| {
            let positive = self.ctx.ins().fgt(val, F_ZERO);
            self.lower_select_with(positive, |_| val, |_| F_ZERO)
        });
        // "If neither rise_time nor fall_time are specified or are equal to zero (0.0), the
        // rise and fall time default to the value defined by `default_transition."
        // (Verilog-AMS 2023, 4.5.8). Without the directive, or with a time of zero, they
        // stay zero: "transition_time is controlled by the simulator" (10.3).
        if let Some(time) = self.ctx.default_transition {
            let time = self.ctx.fconst(time);
            // neither is negative here: both are zero where their sum is
            let sum = self.ctx.ins().fadd(tr, tf);
            let neither = self.ctx.ins().feq(sum, F_ZERO);
            tr = self.lower_select_with(neither, |_| time, |_| tr);
            tf = self.lower_select_with(neither, |_| time, |_| tf);
        }

        let idx = self.ctx.num_transitions;
        self.ctx.num_transitions += 1;
        let t = self.ctx.use_param(ParamKind::Abstime);
        let begin = self.ctx.ins().fadd(t, td);
        for (slot, val) in [
            (TransitionSlot::Input, x),
            (TransitionSlot::Begin, begin),
            (TransitionSlot::Rise, tr),
            (TransitionSlot::Fall, tf),
            (TransitionSlot::TimeTol, time_tol),
        ] {
            self.ctx.def_place(PlaceKind::Transition(idx, slot), val);
        }

        let dt = self.ctx.use_param(ParamKind::TimeStep);
        let advanced = self.ctx.ins().fgt(dt, F_ZERO);
        self.lower_select_with(
            advanced,
            |ctx| ctx.ctx.use_param(ParamKind::TransitionOutput(idx)),
            |_| x,
        )
    }

    /// Lowers `last_crossing(x [, direction])`.
    ///
    /// Each call site keeps the times of the last rising and falling zero crossings
    /// (-1 if none), the last nonzero value of `x`, and `x` as hidden state. If
    /// `dt > 0` and `x` changed its sign since the last accepted point (a zero
    /// counts as the sign of the last nonzero value) the crossing time is
    /// interpolated linearly. Returns the time of the last falling (`direction < 0`),
    /// rising (`direction > 0`), or any (`direction == 0`, default) crossing.
    fn lower_last_crossing(&mut self, args: &[ExprId]) -> Value {
        let x = self.lower_expr(args[0]);
        let dir = args.get(1).map(|&arg| self.lower_expr(arg));

        let idx = self.ctx.num_last_crossings;
        self.ctx.num_last_crossings += 1;
        let state = |ctx: &mut LoweringCtx, slot| {
            ctx.use_param(ParamKind::HiddenState(HiddenStateKey::LastCrossing(idx, slot)))
        };
        let rising_t = state(self.ctx, CrossingSlot::Rising);
        let falling_t = state(self.ctx, CrossingSlot::Falling);
        let last_nz = state(self.ctx, CrossingSlot::LastNonZero);
        let last_x = state(self.ctx, CrossingSlot::Input);
        let dt = self.ctx.use_param(ParamKind::TimeStep);
        let t = self.ctx.use_param(ParamKind::Abstime);

        let x_zero = self.ctx.ins().feq(x, F_ZERO);
        let new_nz = self.lower_select_with(x_zero, |_| last_nz, |_| x);
        self.ctx.def_place(PlaceKind::LastCrossingOutput(idx, CrossingSlot::LastNonZero), new_nz);
        self.ctx.def_place(PlaceKind::LastCrossingOutput(idx, CrossingSlot::Input), x);

        // sign of the last point, a zero has the sign of the last nonzero value
        let last_zero = self.ctx.ins().feq(last_x, F_ZERO);
        let last_sign = self.lower_select_with(last_zero, |_| last_nz, |_| last_x);

        let crossing_time = |ctx: &mut LoweringCtx| {
            // t - x / (x - last_x) * dt
            let dx = ctx.ins().fsub(x, last_x);
            let frac = ctx.ins().fdiv(x, dx);
            let back = ctx.ins().fmul(frac, dt);
            ctx.ins().fsub(t, back)
        };
        let advanced = self.ctx.ins().fgt(dt, F_ZERO);
        let x_pos = self.ctx.ins().fgt(x, F_ZERO);
        let x_neg = self.ctx.ins().flt(x, F_ZERO);
        let last_pos = self.ctx.ins().fgt(last_sign, F_ZERO);
        let last_neg = self.ctx.ins().flt(last_sign, F_ZERO);
        let rises = self.lower_select_with(
            advanced,
            |mut ctx| ctx.lower_select_with(x_pos, |_| last_neg, |_| FALSE),
            |_| FALSE,
        );
        let falls = self.lower_select_with(
            advanced,
            |mut ctx| ctx.lower_select_with(x_neg, |_| last_pos, |_| FALSE),
            |_| FALSE,
        );
        let rising_t = self.lower_select_with(rises, |ctx| crossing_time(ctx.ctx), |_| rising_t);
        let falling_t = self.lower_select_with(falls, |ctx| crossing_time(ctx.ctx), |_| falling_t);
        self.ctx.def_place(PlaceKind::LastCrossingOutput(idx, CrossingSlot::Rising), rising_t);
        self.ctx.def_place(PlaceKind::LastCrossingOutput(idx, CrossingSlot::Falling), falling_t);

        let falling_later = self.ctx.ins().fgt(falling_t, rising_t);
        let any_t = self.lower_select_with(falling_later, |_| falling_t, |_| rising_t);
        let Some(dir) = dir else { return any_t };
        let falling = self.ctx.ins().ilt(dir, ZERO);
        self.lower_select_with(
            falling,
            |_| falling_t,
            |mut ctx| {
                let rising = ctx.ctx.ins().igt(dir, ZERO);
                ctx.lower_select_with(rising, |_| rising_t, |_| any_t)
            },
        )
    }

    /// Lowers `laplace_nd`/`laplace_np`/`laplace_zd`/`laplace_zp(in, num_or_zero, den_or_pole
    /// [, tol|nature])`.
    ///
    /// The transfer function `H(s) = num(s)/den(s)` is converted at compile time into an
    /// equivalent controllable-canonical-form state-space realization (a small system of
    /// first-order ODEs), reusing the same `idt`-style implicit-equation + resistive/reactive
    /// residual machinery as the `idt()` builtin. The output is then a purely algebraic
    /// combination of the resulting state values, so this needs no special-casing anywhere
    /// downstream (`sim_back`/`osdi` treat the states as ordinary implicit unknowns).
    /// The optional trailing tolerance/nature argument is accepted for signature compatibility
    /// but has no effect: the realization is an exact algebraic transformation, not an
    /// approximation that could benefit from an error tolerance.
    fn lower_laplace(&mut self, kind: BuiltIn, args: &[ExprId]) -> Value {
        let input = self.lower_expr(args[0]);

        let num_is_roots = matches!(kind, BuiltIn::laplace_zd | BuiltIn::laplace_zp);
        let den_is_roots = matches!(kind, BuiltIn::laplace_np | BuiltIn::laplace_zp);

        let num = self.lower_laplace_array_arg(args[1]);
        let den = self.lower_laplace_array_arg(args[2]);

        let num = if num_is_roots { self.laplace_roots_to_poly(&num) } else { num };
        let den = if den_is_roots { self.laplace_roots_to_poly(&den) } else { den };

        self.laplace_state_space(input, &num, &den)
    }

    /// `$table_model` (Verilog-AMS 2023, 9.21).
    ///
    /// The look-up is done by the module itself (`table_locate` in stdlib.c), with what
    /// the instance keeps for the call ([`TableLayout`]): the samples, "The state of the
    /// data source is captured on the first call to the table model function. Any change
    /// after this point is ignored.", and what the last look-up has. The values of the
    /// arrays and the inputs go there first; a token leads from each call to the next
    /// one, so that they stay in that order. The samples of a file are read by the
    /// look-up itself (`table_locate_file`), which gets the name of the file.
    ///
    /// Around its inputs the interpolant is a polynomial of each of them: of the degree
    /// 0 for the closest point, 1 for linear interpolation, 3 for a cubic spline. What
    /// the look-up has are its Taylor coefficients at the inputs. Here that polynomial
    /// is evaluated at the inputs: the differences to the inputs that the look-up kept
    /// are zero, so the value is the first coefficient, and the derivatives by the
    /// unknowns, of every order, are those of the polynomial. The result of a callback
    /// has none.
    fn lower_table_model(&mut self, expr: ExprId) -> Value {
        let table = self.body.table_model(expr).expect("a $table_model call is inferred");
        let points = table.points();
        let layout = TableLayout::new(&table.dims, points).expect("the limits are checked");
        let site = self.ctx.new_table_site();
        let inputs: Vec<Value> = table.inputs.iter().map(|&input| self.lower_expr(input)).collect();

        let mut tok = F_ZERO;
        let mut file = None;
        match table.source {
            TableSource::Arrays { ref columns, .. } => {
                let columns: Vec<Vec<Value>> =
                    columns.iter().map(|&array| self.lower_laplace_array_arg(array)).collect();
                // the samples: for each one its inputs from the outermost one, and its value
                let mut at = layout.rows_at;
                let vals: Vec<Value> = (0..points as usize)
                    .flat_map(|row| columns.iter().map(move |column| column[row]))
                    .collect();
                for vals in vals.chunks(TABLE_STORE_VALS) {
                    let count = vals.len() as u32;
                    let mut args = vec![tok];
                    args.extend_from_slice(vals);
                    args.resize(1 + TABLE_STORE_VALS, F_ZERO);
                    tok = self.ctx.call1(CallBackKind::TableStore { site, at, count }, &args);
                    at += count;
                }
            }
            TableSource::File { name, ref columns } => {
                file = Some((self.lower_expr(name), columns.clone().into_boxed_slice()));
            }
        }
        for (i, &input) in inputs.iter().enumerate() {
            let at = layout.inputs_at + i as u32;
            tok = self.ctx.call1(CallBackKind::TableInput { site, at }, &[tok, input]);
        }
        let dims: Box<[TableDim]> = table.dims.clone().into_boxed_slice();
        let written = match self.body.expr_location(self.ctx.db, expr) {
            Some((file, line)) => format!("{file}:{line}").into_boxed_str(),
            None => Box::default(),
        };
        tok = match file {
            None => {
                let (file, noise) = (None, None);
                let locate = CallBackKind::TableLocate { site, dims, points, file, written, noise };
                self.ctx.call1(locate, &[tok])
            }
            Some((name, columns)) => {
                let (file, noise) = (Some(columns), None);
                let locate = CallBackKind::TableLocate { site, dims, points, file, written, noise };
                self.ctx.call1(locate, &[tok, name])
            }
        };

        // the difference of each input to what the look-up kept of it
        let diffs: Vec<Option<Value>> = zip(&inputs, &table.dims)
            .enumerate()
            .map(|(i, (&input, dim))| {
                (dim.interp.degree() > 0).then(|| {
                    let at = layout.inputs_at + i as u32;
                    let kept = self.ctx.call1(CallBackKind::TableCoeff { site, at }, &[tok]);
                    self.ctx.ins().fsub(input, kept)
                })
            })
            .collect();
        // strides[k]: the number of coefficients of the inputs from k on
        let mut strides = vec![1u32; table.dims.len() + 1];
        for k in (0..table.dims.len()).rev() {
            strides[k] = strides[k + 1] * (table.dims[k].interp.degree() + 1);
        }
        let first = layout.coeffs_at;
        let val = self.table_polynomial(site, tok, &table.dims, &diffs, &strides, 0, first);
        if diffs.iter().all(Option::is_none) {
            return val;
        }
        // An infinite input has no difference to what the look-up kept of it, so the
        // polynomial is no number there. The value is then the first coefficient: what
        // the look-up has beyond that end of the samples, without a derivative. For an
        // input that is no number the first coefficient is none either.
        let beyond = self.ctx.call1(CallBackKind::TableCoeff { site, at: first }, &[tok]);
        let is_number = self.ctx.ins().feq(val, val);
        self.ctx.make_select(is_number, |_, is_number| if is_number { val } else { beyond })
    }

    /// `noise_table` and `noise_table_log` (Verilog-AMS 2023, 4.6.4.3 and 4.6.4.4): "The
    /// noise_table() function interpolates a set of values to model a process where the
    /// spectral density of the noise varies as a piecewise linear function of frequency."
    ///
    /// The module looks the frequency up itself, when the simulator asks for the densities
    /// of its noise sources at a frequency (`table_noise` in stdlib.c, called by the
    /// function that loads the noise). The instance keeps the pairs for that, as it keeps
    /// the samples of a `$table_model` call with one input ([`TableDim::NOISE`]). Here the
    /// values of the vector go there, and a callback captures them: it sorts them,
    /// "the simulator shall internally sort the pairs into ascending frequency if
    /// required", checks them, and returns 1, or 0 with a fatal error for pairs that are no
    /// table. The pairs of a file are read by that callback, which gets the name of the
    /// file.
    ///
    /// What the callback returns is the argument of the noise source: where the call is
    /// not reached the source has none, as a source of white noise has no power there.
    fn lower_noise_table(
        &mut self,
        expr: ExprId,
        input: ExprId,
        file: bool,
        log: bool,
        name: Spur,
        idx: u32,
    ) -> Value {
        let site = self.ctx.new_table_site();
        let dims: Box<[TableDim]> = Box::new([TableDim::NOISE]);
        let mut tok = F_ZERO;
        let mut points = 0;
        let mut file_name = None;
        if file {
            file_name = Some(self.lower_expr(input));
        } else {
            // a frequency and its power, pair after pair: the rows of the table
            let vals = self.lower_laplace_array_arg(input);
            points = (vals.len() / 2) as u32;
            let layout = TableLayout::new(&dims, points).expect("the limits are checked");
            let mut at = layout.rows_at;
            for vals in vals.chunks(TABLE_STORE_VALS) {
                let count = vals.len() as u32;
                let mut args = vec![tok];
                args.extend_from_slice(vals);
                args.resize(1 + TABLE_STORE_VALS, F_ZERO);
                tok = self.ctx.call1(CallBackKind::TableStore { site, at, count }, &args);
                at += count;
            }
        }
        let written = match self.body.expr_location(self.ctx.db, expr) {
            Some((file, line)) => format!("{file}:{line}").into_boxed_str(),
            None => Box::default(),
        };
        // the columns of a file: the frequency, then the power
        let columns: Option<Box<[u32]>> = file.then(|| Box::from([0, 1]));
        let locate = CallBackKind::TableLocate {
            site,
            dims,
            points,
            file: columns,
            written,
            noise: Some(log),
        };
        let ready = match file_name {
            None => self.ctx.call1(locate, &[tok]),
            Some(file_name) => self.ctx.call1(locate, &[tok, file_name]),
        };
        let table = NoiseTable { name, log, site, file, idx };
        self.ctx.call1(CallBackKind::NoiseTable(Box::new(table)), &[ready])
    }

    /// The polynomial of the inputs from `k` on whose coefficients the look-up has from
    /// the place `at` on: the coefficient of the power `a` of the input `k` is a
    /// polynomial of the inputs after it, at `at + a * strides[k + 1]`.
    #[allow(clippy::too_many_arguments)]
    fn table_polynomial(
        &mut self,
        site: u32,
        tok: Value,
        dims: &[TableDim],
        diffs: &[Option<Value>],
        strides: &[u32],
        k: usize,
        at: u32,
    ) -> Value {
        if k == dims.len() {
            return self.ctx.call1(CallBackKind::TableCoeff { site, at }, &[tok]);
        }
        let degree = dims[k].interp.degree();
        let inner = |sel: &mut Self, a: u32| {
            sel.table_polynomial(site, tok, dims, diffs, strides, k + 1, at + a * strides[k + 1])
        };
        let mut val = inner(self, degree);
        for a in (0..degree).rev() {
            let diff = diffs[k].expect("an input of a degree above zero has a difference");
            let rest = self.ctx.ins().fmul(val, diff);
            let coeff = inner(self, a);
            val = self.ctx.ins().fadd(coeff, rest);
        }
        val
    }

    /// Lowers a `num`/`den` (or `zero`/`pole`) argument of a `laplace_*` call to its element
    /// `Value`s, in ascending order. Two shapes are accepted (see `hir_ty::inference::
    /// infere_laplace_array_arg`): a bare reference to a module-body array variable, read
    /// directly via `ctx.read_variable` per element (no array-literal `ExprId`s exist for this
    /// case at all); or an ordinary array-literal expression (`'{a, b, c}'`/`{a, b, c}`), whose
    /// elements are lowered individually via `lower_expr` (falling back to treating the whole
    /// expression as a single-element array if it's neither — defensive, not expected to
    /// trigger given the type-level `ArrayAnyLength` requirement).
    fn lower_laplace_array_arg(&mut self, expr: ExprId) -> Vec<Value> {
        // The coefficients are real numbers. An element is cast here if it is an integer:
        // a vector of integers only (`{0, 1}`) is of an integer type as a whole, and the
        // cast of the whole vector is not part of its elements.
        match self.body.array_ref(expr) {
            Some(ArrayElements::Vars(vars)) => {
                return vars
                    .iter()
                    .map(|&var| {
                        let val = self.ctx.read_variable(var);
                        match var.ty(self.ctx.db) {
                            Type::Integer => self.ctx.insert_cast(val, &Type::Integer, &Type::Real),
                            _ => val,
                        }
                    })
                    .collect();
            }
            Some(ArrayElements::Params(params)) => {
                return params
                    .iter()
                    .map(|&param| {
                        let val = self.ctx.use_param(ParamKind::Param(param));
                        match param.ty(self.ctx.db) {
                            Type::Integer => self.ctx.insert_cast(val, &Type::Integer, &Type::Real),
                            _ => val,
                        }
                    })
                    .collect();
            }
            None => (),
        }

        // a list that stands several times ('{n{a, b}}): each value is computed once
        let (elem_ids, repeat): (Vec<ExprId>, u32) = match self.body.get_expr(expr) {
            Expr::Array { vals, repeat } => (vals.to_vec(), repeat),
            _ => (vec![expr], 1),
        };
        let vals: Vec<Value> = elem_ids
            .iter()
            .map(|&e| {
                // A literal 0 is F_ZERO, also in a vector that casts its integers: zero
                // stays recognizable as zero (see laplace_state_space)
                if matches!(self.body.get_expr(e), Expr::Literal(Literal::Int(0))) {
                    return F_ZERO;
                }
                let val = self.lower_expr(e);
                match self.resolved_ty(e) {
                    Type::Integer => self.ctx.insert_cast(val, &Type::Integer, &Type::Real),
                    _ => val,
                }
            })
            .collect();
        (0..repeat).flat_map(|_| vals.iter().copied()).collect()
    }

    /// Expands roots into the coefficients of their polynomial, `poly[i]` being the
    /// coefficient of `s^i`.
    ///
    /// The roots are pairs of numbers, the real and the imaginary part of each root, and
    /// the polynomial is the product of `1 - s/root`, with the factor `s` for a root at
    /// the origin (Verilog-AMS 2023, 4.5.11.1). A complex root comes with its conjugate
    /// and the coefficients of the product are real; they are complex on the way, since
    /// the factors are multiplied one at a time.
    fn laplace_roots_to_poly(&mut self, roots: &[Value]) -> Vec<Value> {
        let mut poly = vec![(F_ONE, F_ZERO)];
        for root in roots.chunks(2) {
            let re = root[0];
            let im = root.get(1).copied().unwrap_or(F_ZERO);
            let re2 = self.ctx.ins().fmul(re, re);
            let im2 = self.ctx.ins().fmul(im, im);
            let norm = self.ctx.ins().fadd(re2, im2);
            let at_origin = self.ctx.ins().feq(norm, F_ZERO);
            // the factor c0 + c1 s: s at the origin, 1 - s conj(root) / |root|^2 elsewhere
            let [c0, c1_re, c1_im] = self.lower_multi_select(at_origin, |ctx, at_origin| {
                if at_origin {
                    [F_ZERO, F_ONE, F_ZERO]
                } else {
                    let neg_re = ctx.ctx.ins().fneg(re);
                    [F_ONE, ctx.ctx.ins().fdiv(neg_re, norm), ctx.ctx.ins().fdiv(im, norm)]
                }
            });

            let n = poly.len();
            let mut next = Vec::with_capacity(n + 1);
            for i in 0..=n {
                // c0 * poly[i] + c1 * poly[i - 1]
                let (mut sum_re, mut sum_im) = (F_ZERO, F_ZERO);
                if i < n {
                    let (p_re, p_im) = poly[i];
                    sum_re = self.ctx.ins().fmul(c0, p_re);
                    sum_im = self.ctx.ins().fmul(c0, p_im);
                }
                if i >= 1 {
                    let (p_re, p_im) = poly[i - 1];
                    let re_re = self.ctx.ins().fmul(c1_re, p_re);
                    let im_im = self.ctx.ins().fmul(c1_im, p_im);
                    let term_re = self.ctx.ins().fsub(re_re, im_im);
                    let re_im = self.ctx.ins().fmul(c1_re, p_im);
                    let im_re = self.ctx.ins().fmul(c1_im, p_re);
                    let term_im = self.ctx.ins().fadd(re_im, im_re);
                    sum_re = self.ctx.ins().fadd(sum_re, term_re);
                    sum_im = self.ctx.ins().fadd(sum_im, term_im);
                }
                next.push((sum_re, sum_im));
            }
            poly = next;
        }
        poly.into_iter().map(|(re, _)| re).collect()
    }

    /// Builds a realization of `H(s) = num(s)/den(s)` (both ascending-power coefficient lists,
    /// `den` non-empty) driven by `input`, and returns the algebraic output value `y`.
    ///
    /// `num = quot * den + rem` with a remainder of a lower degree than `den`. The remainder
    /// over `den` is realized in controllable canonical form. The quotient is a polynomial in
    /// `s`, empty if `num` is of a lower degree than `den`: its constant is a direct
    /// feedthrough, and every further power of `s` is one more unknown, the time derivative of
    /// the one before it.
    fn laplace_state_space(&mut self, input: Value, num: &[Value], den: &[Value]) -> Value {
        // Coefficients that are zero at compile time at the top of the denominator do not
        // count for its degree: the highest coefficient is divided by. A denominator of
        // literal zeros only is rejected by the validation; should one get here, its
        // lowest coefficient is kept.
        let den_len = den.iter().rposition(|&a| a != F_ZERO).map_or(1, |i| i + 1);
        let den = &den[..den_len.min(den.len())];
        assert!(!den.is_empty(), "laplace filter without denominator coefficients");

        let n = den.len() - 1;
        let a_n = den[n];

        // Coefficients that are zero at compile time at the top of the numerator do not
        // count for its degree: each of them would add a quotient term of zero, with an
        // equation of its own for one more time derivative.
        let num_len = num.iter().rposition(|&b| b != F_ZERO).map_or(0, |i| i + 1);
        let num = &num[..num_len];

        let mut rem = num.to_vec();
        let mut quot = vec![F_ZERO; num.len().saturating_sub(n)];
        for k in (0..quot.len()).rev() {
            let q = self.ctx.ins().fdiv(rem[n + k], a_n);
            quot[k] = q;
            for i in 0..n {
                let term = self.ctx.ins().fmul(q, den[i]);
                rem[i + k] = self.ctx.ins().fsub(rem[i + k], term);
            }
        }
        rem.truncate(n);

        // y = quot(s) u + ...
        let mut y = F_ZERO;
        let mut derivative = input;
        for (k, &q) in quot.iter().enumerate() {
            if k > 0 {
                // unknown - ddt(derivative) = 0
                let idx = self.ctx.intern.implicit_equations.len() as u32;
                let (eq, unknown) =
                    self.ctx.implicit_equation(ImplicitEquationKind::LaplaceState(idx));
                let react = self.ctx.ins().fneg(derivative);
                self.ctx.def_resist_residual(unknown, eq);
                self.ctx.def_react_residual(react, eq);
                derivative = unknown;
            }
            let term = self.ctx.ins().fmul(q, derivative);
            y = self.ctx.ins().fadd(y, term);
        }
        if n == 0 {
            return y;
        }

        // Normalized (monic) denominator coefficients a_bar_i = den[i] / a_n, i in 0..n.
        let a_bar: Vec<Value> = (0..n).map(|i| self.ctx.ins().fdiv(den[i], a_n)).collect();

        // c_i = rem[i] / a_n, i in 0..n (0 if out of range).
        let c: Vec<Value> = (0..n)
            .map(|i| {
                let r_i = rem.get(i).copied().unwrap_or(F_ZERO);
                self.ctx.ins().fdiv(r_i, a_n)
            })
            .collect();

        // n state implicit equations, each an idt-style reactive/resistive residual pair.
        let mut states = Vec::with_capacity(n);
        for _ in 0..n {
            let idx = self.ctx.intern.implicit_equations.len() as u32;
            let state = self.ctx.implicit_equation(ImplicitEquationKind::LaplaceState(idx));
            states.push(state);
        }

        for i in 0..n {
            let (eq, _) = states[i];
            let resist = if i + 1 < n {
                // dx_i/dt = x_{i+1}  =>  resistive residual = -x_{i+1}
                self.ctx.ins().fneg(states[i + 1].1)
            } else {
                // dx_{n-1}/dt = u - sum_j a_bar_j * x_j  =>  resistive residual = (sum) - u
                let mut acc = F_ZERO;
                for j in 0..n {
                    let term = self.ctx.ins().fmul(a_bar[j], states[j].1);
                    acc = self.ctx.ins().fadd(acc, term);
                }
                self.ctx.ins().fsub(acc, input)
            };
            self.ctx.def_resist_residual(resist, eq);
            self.ctx.def_react_residual(states[i].1, eq);
        }

        // y += sum_i c_i * x_i
        for i in 0..n {
            let term = self.ctx.ins().fmul(c[i], states[i].1);
            y = self.ctx.ins().fadd(y, term);
        }
        y
    }

    /// Lowers `idt` and `idtmod`.
    ///
    /// The unknown of the implicit equation is the integral, and the integral is
    /// what the module stores for the simulator (the reactive residual). While the
    /// analysis does not integrate (an operating point, the initial condition of a
    /// transient) the unknown is the initial condition, and the module stores it
    /// like any other value of the integral: a simulator that takes the integral
    /// at the start of a transient from that evaluation then starts from the
    /// initial condition. The initial condition is not looked at again once the
    /// integration runs.
    ///
    /// The circular integrator takes the integral into its range
    /// `offset <= idtmod < offset + modulus`: the unknown itself is not limited.
    ///
    /// The integral with a reset, `idt(expr, ic, assert)`, keeps the reset out of
    /// what the simulator integrates. Its unknown is a running integral that a
    /// reset does not set back, so nothing that the simulator integrates ever
    /// jumps. The reset is in the result. Each call site keeps one value of
    /// hidden state, the offset, which is 0 after initialization. The result is
    /// held while the analysis does not integrate, and while `assert` is not
    /// zero:
    /// - held: the result is `ic`, the evaluation writes `unknown - ic` as the
    ///   new offset, and the integrator integrates 0;
    /// - not held: the result is `unknown - offset`, with the offset of the last
    ///   accepted point, which the evaluation leaves as it is, and the
    ///   integrator integrates `expr`.
    ///
    /// The result is thus `ic` at every point of a reset, and after the reset it
    /// is the value `ic` had at the last accepted point of the reset plus the
    /// integral since the reset. If `assert` is never nonzero the offset stays 0
    /// and the result is that of `idt(expr, ic)`.
    ///
    /// The integrand does not count while the result is held ("idt() returns the
    /// initial conditions ... whenever assert is nonzero"), and it is not
    /// evaluated there: it may be anything, also not finite. (An integrand with
    /// an analog operator in it is evaluated all the same, for the operator, and
    /// its value is not used: see `lower_integral_reset`.) The unknown stands
    /// still during a reset. It is never taken back: over a long run it grows
    /// by what is integrated between the resets, and the result is the
    /// difference of two numbers of that size.
    ///
    /// The reference of the unknown. The unknown of `idt(expr, ic, assert)` and
    /// that of `idtmod` grow without bound while the result stays small, and a
    /// simulator that takes a tolerance from the size of what the module stores
    /// (the truncation error of the time step) loosens it as the unknown grows.
    /// Both forms therefore define a reference r of their equation
    /// ([`PlaceKind::ReactRef`]) such that the unknown minus r is the result of
    /// the call in every evaluation:
    /// - `idt(expr, ic, assert)`: the offset as the evaluation leaves it, that is
    ///   `unknown - ic` while the result is held and the accepted offset
    ///   otherwise;
    /// - `idtmod`: the unknown minus the value that the call returns.
    ///
    /// It is a value of its own in the instance data, which eval writes where it
    /// writes the reactive residual, and the descriptor tells the simulator where
    /// it is (`react_ref_off`, see the header of the osdi crate). The pending
    /// slot of the offset holds the same number for the integral with a reset,
    /// but it is not that value: eval writes the pending slots in every
    /// evaluation, also in one that writes no reactive residual, so the stored
    /// integral and a reference read from there need not belong to the same
    /// evaluation, and the slot is part of the state that `accept()` handles.
    /// Nothing reads the reference in the module, and the equations do not
    /// change with it.
    ///
    /// Where the integration starts when a reset ends:
    /// - `assert` falls to zero in the solution, between the last held point and
    ///   the first point that is not held. The integrand is 0 at the one and
    ///   `expr` at the other, so that step counts half with the trapezoidal rule
    ///   and whole with backward Euler: the integration starts inside the step
    ///   in which `assert` became zero, which is as far as the simulator has
    ///   resolved that instant.
    /// - A statement of an event sets `assert` to zero. The evaluation that runs
    ///   the statement, at the time point of the event, is not held, and what
    ///   it writes replaces the offset that the solution of that point wrote:
    ///   the offset of the accepted point before. The unknown has not moved
    ///   between these two points, so the two offsets differ only by what `ic`
    ///   moved. With a constant `ic` the integration starts at the time of the
    ///   event; an `ic` that moves is taken one time point early.
    ///
    /// The offset is kept in a compact model too, so such a model needs
    /// `accept()`; the module reports a simulator that does not call it
    /// (`accept_not_called` in the stdlib of the osdi crate). A tolerance or a
    /// nature as fourth argument is not used.
    fn lower_integral(&mut self, kind: IdtKind, args: &[ExprId]) -> Value {
        let (equation, val) = self.ctx.implicit_equation(ImplicitEquationKind::Idt(kind));

        let enable_integral = self.ctx.use_param(ParamKind::EnableIntegration);
        if kind.has_assert() {
            return self.lower_integral_reset(equation, val, enable_integral, args);
        }

        // An argument with an analog operator in it is lowered in front of the choice
        // between the two analyses, where every evaluation gets to it (see
        // `lower_integral_reset`). Lowered where it counts, the operator was evaluated in one
        // kind of analysis only: `idt(idt(x))` had the equation of the inner integral where
        // the analysis integrates and none in the analysis of the operating point, so that
        // the unknown of the inner integral had nothing in its row there, and the flag that
        // takes the unknown away where the statement does not run depended on the analysis
        // and was not known at the set-up of the instance.
        let early_expr =
            self.body.contains_analog_operator(args[0]).then(|| self.lower_expr(args[0]));
        let early_ic = (kind.has_ic() && self.body.contains_analog_operator(args[1]))
            .then(|| self.lower_expr(args[1]));
        let residual = self.lower_multi_select(enable_integral, |mut ctx, enabled| {
            if !enabled {
                let ic = match early_ic {
                    Some(ic) => ic,
                    None if kind.has_ic() => ctx.lower_expr(args[1]),
                    None => F_ZERO,
                };
                return [ctx.ctx.ins().fsub(val, ic), val];
            }
            let arg = early_expr.unwrap_or_else(|| ctx.lower_expr(args[0]));
            [ctx.ctx.ins().fneg(arg), val]
        });

        self.ctx.def_resist_residual(residual[0], equation);
        self.ctx.def_react_residual(residual[1], equation);

        if !kind.has_modulus() {
            return val;
        }

        // offset + (integral - offset) modulo modulus, the modulo that is never negative
        let modulus = self.lower_expr(args[2]);
        let offset = if kind.has_offset() { self.lower_expr(args[3]) } else { F_ZERO };
        let distance = self.ctx.ins().fsub(val, offset);
        let turns = self.ctx.ins().fdiv(distance, modulus);
        let turns = self.ctx.ins().floor(turns);
        let whole = self.ctx.ins().fmul(turns, modulus);
        let rem = self.ctx.ins().fsub(distance, whole);
        // rounding can leave the remainder one ulp outside of [0, modulus)
        let below = self.ctx.ins().flt(rem, F_ZERO);
        let [rem] = self.lower_multi_select(below, |ctx, below| {
            [if below { ctx.ctx.ins().fadd(rem, modulus) } else { rem }]
        });
        let above = self.ctx.ins().fge(rem, modulus);
        let [rem] = self.lower_multi_select(above, |ctx, above| {
            [if above { ctx.ctx.ins().fsub(rem, modulus) } else { rem }]
        });
        let result = self.ctx.ins().fadd(rem, offset);
        // The unknown is not wrapped: it grows by the modulus with every period
        // while the result stays within one modulus. The reference is what the
        // unknown is ahead of the result, so that a simulator can take its
        // tolerances from the size of the result.
        let reference = self.ctx.ins().fsub(val, result);
        self.ctx.def_react_ref(reference, equation);
        result
    }

    /// The result and the equation of `idt(expr, ic, assert)`, see
    /// [`lower_integral`](Self::lower_integral). `integral` is the unknown of
    /// `equation`. Each argument is lowered once: `assert` where the analysis
    /// integrates, `ic` where the result is held, `expr` where it is not.
    ///
    /// An argument with an analog operator in it is lowered in front of all that
    /// instead, where every evaluation gets to it: the operator keeps a state or
    /// an equation, and "all analog operators are evaluated every iteration of a
    /// simulation to ensure that the internal state is maintained" (Verilog-AMS
    /// 2023, 4.5.15; 4.2.3 has the same for the operands that `&&`, `||` and `?:`
    /// may leave out: only "as long as the expression contains no analog
    /// operators"). The module is then the one with the argument assigned to a
    /// variable first. Its value is still used only where the argument counts.
    fn lower_integral_reset(
        &mut self,
        equation: ImplicitEquation,
        integral: Value,
        enable_integral: Value,
        args: &[ExprId],
    ) -> Value {
        let idx = self.ctx.num_idt_offsets;
        self.ctx.num_idt_offsets += 1;
        let offset = self.ctx.use_param(ParamKind::HiddenState(HiddenStateKey::IdtOffset(idx)));

        let [expr, ic, assert] = [args[0], args[1], args[2]];
        let [early_assert, early_ic, early_expr] = [assert, ic, expr]
            .map(|arg| self.body.contains_analog_operator(arg).then(|| self.lower_expr(arg)));

        // held: the analysis does not integrate, or assert is not zero
        let held = self.lower_select_with(
            enable_integral,
            |mut ctx| {
                let assert = early_assert.unwrap_or_else(|| ctx.lower_expr(assert));
                ctx.ctx.ins().fne(assert, F_ZERO)
            },
            |_| TRUE,
        );
        // The equation is that of an integral. What it integrates is `expr`, and 0
        // while the result is held. An analysis that does not integrate holds the
        // result and has the equation `integral = ic`: its residual is the new
        // offset.
        let [result, new_offset, resist] = self.lower_multi_select(held, |mut ctx, held| {
            if held {
                let ic = early_ic.unwrap_or_else(|| ctx.lower_expr(ic));
                let new_offset = ctx.ctx.ins().fsub(integral, ic);
                let resist = ctx.lower_select_with(enable_integral, |_| F_ZERO, |_| new_offset);
                [ic, new_offset, resist]
            } else {
                let arg = early_expr.unwrap_or_else(|| ctx.lower_expr(expr));
                [ctx.ctx.ins().fsub(integral, offset), offset, ctx.ctx.ins().fneg(arg)]
            }
        });
        self.ctx.def_place(PlaceKind::IdtOffsetOutput(idx), new_offset);
        self.ctx.def_resist_residual(resist, equation);
        self.ctx.def_react_residual(integral, equation);
        // The offset as this evaluation leaves it is the reference of the unknown:
        // the unknown minus it is the result, held or not.
        self.ctx.def_react_ref(new_offset, equation);
        result
    }

    pub fn resolved_ty(&self, expr: ExprId) -> Type {
        self.body
            .needs_cast(expr)
            .map(|(_, dst)| dst.to_owned())
            .unwrap_or_else(|| self.body.expr_type(expr))
    }

    pub fn lower_body(&mut self, body: Body, i: usize) -> Value {
        let expr = body.borrow().get_entry_expr(i);
        BodyLoweringCtx { ctx: self.ctx, body: body.borrow(), path: self.path }.lower_expr(expr)
    }
}
