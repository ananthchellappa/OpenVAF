use ahash::AHashMap;
use hir::{CompilationDB, Module, Variable};
use lasso::Rodeo;
use mir::builder::InstBuilder;
use mir::{Function, Value};
use mir_build::{FunctionBuilder, FunctionBuilderContext};

use crate::body::BodyLoweringCtx;
use crate::ctx::LoweringCtx;
use crate::{CallTooDeep, HiddenStateKey, HirInterner, ParamKind, PlaceKind};

impl HirInterner {
    /// Replaces the `HiddenState` parameters of the variables selected by `filter`
    /// with the variable initializers, which are lowered in a new entry block.
    /// Returns the initial value of each replaced variable. The error is a call of an
    /// analog function that stands too deep in such an initializer: `func` and the
    /// interner are of no use then.
    pub fn insert_var_init(
        &mut self,
        db: &CompilationDB,
        func: &mut Function,
        literals: &mut Rodeo,
        filter: impl Fn(Variable) -> bool,
    ) -> Result<AHashMap<Variable, Value>, CallTooDeep> {
        let old_vals = func.dfg.num_values();
        let mut ctx = FunctionBuilderContext::default();
        let (builder, term) = FunctionBuilder::edit(func, literals, &mut ctx, false);
        let mut ctx = LoweringCtx::new(db, builder, true, self);
        let mut init = AHashMap::default();
        for (kind, param) in ctx.intern.params.clone().iter() {
            if let ParamKind::HiddenState(HiddenStateKey::Var(var)) = *kind {
                if !filter(var) || ctx.dfg().value_dead(*param) {
                    continue;
                }
                let new_vals = ctx.dfg().num_values();
                let val = ctx.lower_var_init(var);
                // A value that is looked up through the blocks of a loop or of a
                // condition has the number of its place as its tag. The places of this
                // builder are not those of the function, whose tags say which variable
                // a value belongs to and so which type it is kept with: without its tag
                // the value takes that of the variable it is the first value of.
                for new in new_vals..ctx.dfg().num_values() {
                    ctx.dfg_mut().set_tag(new.into(), None);
                }
                ctx.dfg_mut().replace_uses(*param, val);
                init.insert(var, val);
            }
        }

        ctx.ensured_sealed();
        ctx.func.func.layout.append_inst_to_bb(term, ctx.current_block());
        let init = ctx.ended(init);
        // What a loop of an analog function that a first value calls reads and does not
        // assign is, inside of the loop, another name of the value in front of it. A
        // function that is built loses these names at its end; this one is edited
        // (as in `HirInterner::insert_param_init`).
        func.dfg.strip_alias_after(old_vals);
        init
    }

    /// Replaces the `HiddenState` parameters of the variables selected by `filter`
    /// with the values the variables hold after initialization. In a new entry
    /// block the variables are set to their initializers and then the analog
    /// initial blocks of `module` are lowered.
    ///
    /// Returns the value of each replaced variable after initialization. The values
    /// are passed through optbarriers placed at the end of the initialization so
    /// that they can be kept alive and tracked through optimization.
    ///
    /// For a module with full Verilog-A semantics, the only kind that keeps a variable:
    /// the set-up of the instance runs the analog initial blocks, and what they ask the
    /// simulator with `$simparam` is a call of the set-up ([`crate::CallBackKind::SimParam`]).
    ///
    /// The error is that of [`Self::insert_var_init`], also for a call in an analog
    /// initial block.
    pub fn insert_init_state(
        &mut self,
        db: &CompilationDB,
        func: &mut Function,
        literals: &mut Rodeo,
        module: Module,
        filter: impl Fn(Variable) -> bool,
    ) -> Result<AHashMap<Variable, Value>, CallTooDeep> {
        let old_vals = func.dfg.num_values();
        let mut ctx = FunctionBuilderContext::default();
        let (builder, term) = FunctionBuilder::edit(func, literals, &mut ctx, false);
        let mut ctx = LoweringCtx::new(db, builder, true, self);
        let vars: Vec<_> = ctx
            .intern
            .params
            .iter()
            .filter_map(|(kind, &param)| match *kind {
                ParamKind::HiddenState(HiddenStateKey::Var(var))
                    if !ctx.dfg().value_dead(param) =>
                {
                    Some((var, param))
                }
                _ => None,
            })
            .collect();

        // Analog initial blocks start from the initializers. Variables that are
        // not used by the function and are read in analog initial blocks before
        // they are written get a new HiddenState parameter (unknown value).
        for &(var, _) in &vars {
            let val = ctx.lower_var_init(var);
            ctx.def_place(PlaceKind::Var(var), val);
        }
        let body = module.analog_initial_block(db);
        let path = module.name(db);
        ctx.initial_block = true;
        BodyLoweringCtx { ctx: &mut ctx, body: body.borrow(), path: &path }.lower_entry_stmts();
        ctx.initial_block = false;

        let mut init = AHashMap::default();
        for (var, param) in vars {
            if !filter(var) {
                continue;
            }
            let place = ctx.dec_place(PlaceKind::Var(var));
            let val = ctx.func.use_var(place);
            ctx.dfg_mut().replace_uses(param, val);
            init.insert(var, ctx.func.ins().optbarrier(val));
        }

        ctx.ensured_sealed();
        ctx.func.func.layout.append_inst_to_bb(term, ctx.current_block());
        let init = ctx.ended(init);
        // the other names that a loop makes, as in `insert_var_init`
        func.dfg.strip_alias_after(old_vals);
        init
    }
}
