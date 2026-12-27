use std::f64::NEG_INFINITY;
use std::mem::replace;

use hir::{CompilationDB, ConstraintValue, ParamConstraint, Parameter, Type};
use lasso::Rodeo;
use mir::builder::InstBuilder;
use mir::{
    Block, FuncRef, Function, Inst, Opcode, Value, FALSE, F_ZERO, GRAVESTONE, INFINITY, ZERO,
};
use mir_build::{FunctionBuilder, FunctionBuilderContext};
use stdx::packed_option::ReservedValue;
use syntax::ast::ConstraintKind;

use crate::body::BodyLoweringCtx;
use crate::callbacks::ParamInfoKind;
use crate::ctx::{LoweringCtx, Stopped};
use crate::{CallBackKind, CallTooDeep, HirInterner, ParamKind, PlaceKind};

#[derive(Clone, Copy, Debug)]
struct CmpOps {
    lt: Option<Opcode>,
    le: Option<Opcode>,
    eq: Opcode,
}

impl CmpOps {
    fn from_ty(ty: &Type) -> Self {
        match ty {
            Type::Real => CmpOps { lt: Some(Opcode::Flt), le: Some(Opcode::Fle), eq: Opcode::Feq },
            Type::Integer => {
                CmpOps { lt: Some(Opcode::Ilt), le: Some(Opcode::Ile), eq: Opcode::Ieq }
            }
            Type::String => CmpOps { lt: None, le: None, eq: Opcode::Seq },
            Type::Array { ty, .. } => Self::from_ty(ty),
            Type::EmptyArray => CmpOps { lt: None, le: None, eq: Opcode::Ieq },
            _ => unreachable!(),
        }
    }

    fn in_bound(self, inclusive: bool) -> Opcode {
        if inclusive {
            self.le.unwrap()
        } else {
            self.lt.unwrap()
        }
    }
}

// Instance parameter value in eval() is read always from instance, even if it is not given in the instance (bad)
// Instance parameter value in instance setup is read from instance, if not available there then it is read from model
// Storing the default values is performed in setup.rs at MIR->IR translation.
impl HirInterner {
    /// The error is a call of an analog function that stands too deep, in the value or
    /// the range of a parameter: `func` and the interner are of no use then.
    pub fn insert_param_init(
        &mut self,
        db: &CompilationDB,
        func: &mut Function,
        literals: &mut Rodeo,
        build_min_max: bool,
        build_stores: bool,
        params: &[Parameter],
    ) -> Result<(), CallTooDeep> {
        self.param_init(db, func, literals, build_min_max, build_stores, params, &[]).map(|_| ())
    }

    /// [`Self::insert_param_init`] for the set-up of the model, which works out every
    /// parameter. `of_instance` says for each of `params` whether it is kept with the
    /// instance and worked out for it alone: a parameter of the instance, one of the model
    /// that follows the instance, or a local one, unless that reads the model only (the
    /// parameters of the model read its one value here). The set-up of each instance
    /// works such a parameter out again, with its own values, and reports what is wrong
    /// with it, as it reports a value outside of the range. So the model's copy runs no
    /// system task of a function that the value or the range calls, and a `$fatal` there
    /// ends the working out of that parameter only: the copy of its default value is zero
    /// then (the empty string), and the set-up of the model goes on with the next
    /// parameter. What reads a parameter that was left like that is not worked out
    /// either ([`LoweringCtx::read_parameter`]): its copy is zero as well.
    ///
    /// Returns whether a `$fatal` was taken out, and for each of `params` the branch on
    /// whether it is given: its value begins where that goes if it is not. A value that
    /// asks `$param_given` of the parameter has a branch of its own. The error is that of
    /// [`Self::insert_param_init`].
    pub fn insert_model_param_init(
        &mut self,
        db: &CompilationDB,
        func: &mut Function,
        literals: &mut Rodeo,
        params: &[Parameter],
        of_instance: &[bool],
    ) -> Result<(bool, Vec<Inst>), CallTooDeep> {
        self.param_init(db, func, literals, false, true, params, of_instance)
    }

    #[allow(clippy::too_many_arguments)]
    fn param_init(
        &mut self,
        db: &CompilationDB,
        func: &mut Function,
        literals: &mut Rodeo,
        build_min_max: bool,
        build_stores: bool,
        params: &[Parameter],
        of_instance: &[bool],
    ) -> Result<(bool, Vec<Inst>), CallTooDeep> {
        let mut taken_out = false;
        let mut given = Vec::with_capacity(params.len());
        let mut default_vals = if build_stores { vec![GRAVESTONE; params.len()] } else { vec![] };

        let f_neg_inf = func.dfg.fconst(NEG_INFINITY.into());
        let f_inf = INFINITY;
        let i_inf = func.dfg.iconst(i32::MAX);
        let i_neg_inf = func.dfg.iconst(i32::MIN);

        let old_vals = func.dfg.num_values();
        let mut ctx = FunctionBuilderContext::default();
        let (builder, term) = FunctionBuilder::edit(func, literals, &mut ctx, false);
        let mut ctx = LoweringCtx::new(db, builder, true, self);
        // a random function with a constant seed is the first value of its sequence in the
        // range of a parameter too, as it is in the default value (`lower_expr_body`)
        ctx.pure_random = true;
        ctx.param_value = true;

        for (i, param) in params.iter().copied().enumerate() {
            let mut param_val = ctx.use_param(ParamKind::Param(param));
            let param_given = ctx.use_param(ParamKind::ParamGiven { param });

            // create a temporary to hold onto the uses
            let new_val = ctx.func.make_param(0u32.into());
            ctx.dfg_mut().replace_uses(param_val, new_val);

            let body = param.init(db);
            let ty = param.ty(db);
            let bounds = param.bounds(db);

            let ops = CmpOps::from_ty(&ty);
            let invalid = ctx.dec_callback(CallBackKind::ParamInfo(ParamInfoKind::Invalid, param));
            ctx.model_copy = of_instance.get(i).copied().unwrap_or(false);
            // where a `$fatal` was taken out: of what is given, of what is not
            let mut left = [None; 2];

            let entry = ctx.current_block();
            let (then_src, else_src) = ctx.make_cond(param_given, |ctx, param_given| {
                if param_given {
                    // Builds the if block for the case when param is given
                    if build_stores {
                        let exit = ctx.create_block();
                        let mut ctx =
                            BodyLoweringCtx { ctx: &mut *ctx, body: body.borrow(), path: "" };
                        ctx.check_param(
                            param_val,
                            &bounds,
                            &[],
                            ConstraintKind::From,
                            ops,
                            invalid,
                            exit,
                        );
                        ctx.check_param(
                            param_val,
                            &bounds,
                            &[],
                            ConstraintKind::Exclude,
                            ops,
                            invalid,
                            exit,
                        );
                        ctx.ctx.switch_to_block(exit);
                    }
                    // a `$fatal` of a bound: the value that is given stays
                    left[0] = ctx.join_abandoned();
                    param_val
                } else {
                    // Builds the else block for the case when param is not given
                    let mut default_val = ctx.lower_expr_body(body.borrow(), 0);
                    if build_stores {
                        let exit = ctx.create_block();
                        let mut checks =
                            BodyLoweringCtx { ctx: &mut *ctx, body: body.borrow(), path: "" };
                        checks.check_param(
                            default_val,
                            &bounds,
                            &[],
                            ConstraintKind::From,
                            ops,
                            invalid,
                            exit,
                        );
                        checks.check_param(
                            default_val,
                            &bounds,
                            &[],
                            ConstraintKind::Exclude,
                            ops,
                            invalid,
                            exit,
                        );
                        ctx.switch_to_block(exit);
                        // a `$fatal` of the value or of a bound: the model's copy is zero
                        left[1] = ctx.join_abandoned();
                        if let Some((worked, abandon)) = left[1] {
                            let zero = match ty.base_type() {
                                Type::Integer => ZERO,
                                Type::String => ctx.sconst(""),
                                _ => F_ZERO,
                            };
                            default_val = ctx.ins().phi(&[(worked, default_val), (abandon, zero)]);
                        }
                        default_vals[i] = ctx.ins().optbarrier(default_val);
                    }
                    default_val
                }
            });
            ctx.model_copy = false;
            given.push(ctx.func.func.layout.last_inst(entry).unwrap());
            if left.iter().any(Option::is_some) {
                taken_out = true;
                let ways = [(then_src.0, left[0]), (else_src.0, left[1])];
                let behind = ctx.current_block();
                ctx.stopped.push(Stopped { param, behind, ways, flag: None });
            }

            // let last_inst = builder.func.layout.last_inst(else_src.0).unwrap();
            ctx.ins().with_result(new_val).phi(&[then_src, else_src]);

            // we purposfull insert these reversed here (new val into params and old val into
            // outputs). This ensures that the code generated for other parameters uses the
            // correct value. After code generation is complete we swap these two again
            ctx.def_param(ParamKind::Param(param), new_val);
            ctx.def_output(PlaceKind::Param(param), param_val);
            param_val = new_val;

            if !build_min_max {
                continue;
            }

            let invalid = ctx.dec_callback(CallBackKind::ParamInfo(ParamInfoKind::Invalid, param));

            let precomputed_vals = if build_min_max {
                let min_inclusive =
                    ctx.dec_callback(CallBackKind::ParamInfo(ParamInfoKind::MinInclusive, param));
                let max_inclusive =
                    ctx.dec_callback(CallBackKind::ParamInfo(ParamInfoKind::MaxInclusive, param));
                let min_exclusive =
                    ctx.dec_callback(CallBackKind::ParamInfo(ParamInfoKind::MinExclusive, param));
                let max_exclusive =
                    ctx.dec_callback(CallBackKind::ParamInfo(ParamInfoKind::MaxExclusive, param));

                let mut ctx = BodyLoweringCtx { ctx: &mut ctx, body: body.borrow(), path: "" };
                let mut lowered_bounds = None;
                let precomputed_vals = bounds
                    .iter()
                    .filter_map(|bound| {
                        if matches!(bound.kind, ConstraintKind::Exclude) {
                            return None;
                        }
                        let (val0, val1) = match bound.val {
                            ConstraintValue::Value(val) => {
                                let val = ctx.lower_expr(val);

                                if let Some((min, max)) = lowered_bounds {
                                    let is_min = ctx.ctx.ins().binary1(ops.le.unwrap(), val, min);
                                    let min = ctx.ctx.make_select(is_min, |builder, is_min| {
                                        if is_min {
                                            builder.ins().call(min_inclusive, &[]);
                                            val
                                        } else {
                                            min
                                        }
                                    });

                                    let is_max = ctx.ctx.ins().binary1(ops.le.unwrap(), max, val);
                                    let max = ctx.ctx.make_select(is_max, |builder, is_max| {
                                        if is_max {
                                            builder.ins().call(max_inclusive, &[]);
                                            val
                                        } else {
                                            min
                                        }
                                    });

                                    lowered_bounds = Some((min, max));
                                } else if ops.le.is_some() {
                                    lowered_bounds = Some((val, val));
                                    ctx.ctx.ins().call(min_inclusive, &[]);
                                    ctx.ctx.ins().call(max_inclusive, &[]);
                                }
                                (val, Value::reserved_value())
                            }
                            ConstraintValue::Range(range) => {
                                let start = ctx.lower_expr(range.start);
                                let end = ctx.lower_expr(range.end);

                                if let Some((min, max)) = lowered_bounds {
                                    let (op, call) = if range.start_inclusive {
                                        (ops.le.unwrap(), min_inclusive)
                                    } else {
                                        (ops.lt.unwrap(), min_exclusive)
                                    };

                                    let is_min = ctx.ctx.ins().binary1(op, start, min);
                                    let min = ctx.ctx.make_select(is_min, |builder, is_min| {
                                        if is_min {
                                            builder.ins().call(call, &[]);
                                            start
                                        } else {
                                            min
                                        }
                                    });

                                    let (op, call) = if range.end_inclusive {
                                        (ops.le.unwrap(), max_inclusive)
                                    } else {
                                        (ops.lt.unwrap(), max_exclusive)
                                    };

                                    let is_max = ctx.ctx.ins().binary1(op, max, end);
                                    let max = ctx.ctx.make_select(is_max, |builder, is_max| {
                                        if is_max {
                                            builder.ins().call(call, &[]);
                                            start
                                        } else {
                                            min
                                        }
                                    });

                                    lowered_bounds = Some((min, max));
                                } else {
                                    if range.start_inclusive {
                                        ctx.ctx.ins().call(min_inclusive, &[]);
                                    } else {
                                        ctx.ctx.ins().call(min_exclusive, &[]);
                                    }

                                    if range.end_inclusive {
                                        ctx.ctx.ins().call(max_inclusive, &[]);
                                    } else {
                                        ctx.ctx.ins().call(max_exclusive, &[]);
                                    }

                                    lowered_bounds = Some((start, end));
                                }

                                (start, end)
                            }
                        };

                        Some((val0, val1))
                    })
                    .collect();

                let (min, max) = lowered_bounds.unwrap_or_else(|| match ty {
                    Type::Real => (f_neg_inf, f_inf),
                    Type::Integer => (i_neg_inf, i_inf),
                    _ => unreachable!(),
                });

                ctx.ctx.intern.outputs.insert(PlaceKind::ParamMin(param), min.into());
                ctx.ctx.intern.outputs.insert(PlaceKind::ParamMax(param), max.into());
                precomputed_vals
            } else {
                vec![]
            };

            // first from bounds (here we also get min/max from)
            let exit = ctx.create_block();
            let mut ctx = BodyLoweringCtx { ctx: &mut ctx, body: body.borrow(), path: "" };
            ctx.check_param(
                param_val,
                &bounds,
                &precomputed_vals,
                ConstraintKind::From,
                ops,
                invalid,
                exit,
            );
            ctx.check_param(
                param_val,
                &bounds,
                &precomputed_vals,
                ConstraintKind::Exclude,
                ops,
                invalid,
                exit,
            );
            ctx.ctx.switch_to_block(exit);
        }
        ctx.ensured_sealed();
        ctx.func.func.layout.append_inst_to_bb(term, ctx.current_block());
        let lowered = ctx.ended(());
        // What a loop of an analog function reads and does not assign is, inside of the
        // loop, another name of the value in front of it. A function that is built loses
        // these names at its end (`FunctionBuilder::finalize`); this one is edited.
        func.dfg.strip_alias_after(old_vals);

        for (i, param) in params.iter().copied().enumerate() {
            let val = &mut self.params.raw[&ParamKind::Param(param)];
            let output_val = if build_stores { default_vals[i] } else { *val };
            *val = replace(&mut self.outputs[&PlaceKind::Param(param)], Some(output_val).into())
                .unwrap_unchecked();
        }
        lowered.map(|()| (taken_out, given))
    }
}

impl BodyLoweringCtx<'_, '_, '_> {
    #[allow(clippy::too_many_arguments)]
    fn check_param(
        &mut self,
        param_val: Value,
        bounds: &[ParamConstraint],
        precomputed_vals: &[(Value, Value)],
        kind: ConstraintKind,
        ops: CmpOps,
        invalid: FuncRef,
        global_exit: Block,
    ) {
        let mut exit = None;

        for (i, bound) in bounds.iter().enumerate() {
            if bound.kind != kind {
                continue;
            }

            let exit = match exit {
                Some(exit) => exit,
                None => {
                    let bb = self.ctx.create_block();
                    exit = Some(bb);
                    bb
                }
            };

            match bound.val {
                ConstraintValue::Value(val) => {
                    let val = precomputed_vals
                        .get(i)
                        .map_or_else(|| self.lower_expr(val), |(val, _)| *val);

                    let is_ok = self.ctx.ins().binary1(ops.eq, val, param_val);
                    let next_bb = self.ctx.create_block();
                    self.ctx.ins().br(is_ok, exit, next_bb);
                    self.ctx.switch_to_block(next_bb);
                }
                ConstraintValue::Range(range) => {
                    let (start, end) = precomputed_vals.get(i).map_or_else(
                        || (self.lower_expr(range.start), self.lower_expr(range.end)),
                        |(start, end)| (*start, *end),
                    );

                    let op = ops.in_bound(range.start_inclusive);
                    let is_lo_ok = self.ctx.ins().binary1(op, start, param_val);

                    let is_ok = self.ctx.make_select(is_lo_ok, |builder, is_ok| {
                        if is_ok {
                            let op = ops.in_bound(range.end_inclusive);
                            builder.ins().binary1(op, param_val, end)
                        } else {
                            FALSE
                        }
                    });

                    let next_bb = self.ctx.create_block();
                    self.ctx.ins().br(is_ok, exit, next_bb);
                    self.ctx.switch_to_block(next_bb);
                }
            }
        }

        match kind {
            ConstraintKind::From => {
                if let Some(exit) = exit {
                    // error on fallthrough
                    self.ctx.ins().call(invalid, &[]);
                    self.ctx.ins().jump(global_exit);

                    self.ctx.switch_to_block(exit);
                }
            }

            ConstraintKind::Exclude => {
                self.ctx.ins().jump(global_exit);

                if let Some(exit) = exit {
                    // error on fallthrough
                    self.ctx.switch_to_block(exit);
                    self.ctx.ins().call(invalid, &[]);
                    self.ctx.ins().jump(global_exit);
                }
            }
        }
    }
}
