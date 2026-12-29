use std::hash::BuildHasherDefault;

use ahash::{AHashMap, AHashSet};
use bitset::{BitSet, SparseBitMatrix};
use hir::{CompilationDB, Type};
use hir_lower::{CallBackKind, HirInterner, ParamKind, PlaceKind};
use indexmap::IndexMap;
use mir::builder::InstBuilder;
use mir::cursor::{Cursor, FuncCursor};
use mir::{
    strip_optbarrier, Block, ControlFlowGraph, DominatorTree, FuncRef, Function, Inst,
    InstructionData, Opcode, Value, FALSE,
};
use mir_opt::{
    aggressive_dead_code_elimination, simplify_cfg, simplify_cfg_init, BranchJumps, ClassId, GVN,
};
use rustc_hash::FxHasher;
use stdx::packed_option::PackedOption;
use stdx::{impl_debug_display, impl_idx_from};
use typed_indexmap::TiMap;

use crate::context::Context;
use crate::util::strip_optbarrier_if_const;

#[cfg(test)]
mod tests;

#[derive(PartialEq, Eq, PartialOrd, Ord, Clone, Copy, Hash)]
pub struct CacheSlot(pub u32);
impl_idx_from!(CacheSlot(u32));
impl_debug_display! {match CacheSlot{CacheSlot(id) => "cslot{id}";}}

/// The part of the model that is operating point independent and can be
/// computed at the start of the simulation and cached afterwards
#[derive(Debug)]
pub struct Initialization {
    pub func: Function,
    pub intern: HirInterner,
    pub cached_vals: IndexMap<Value, CacheSlot, BuildHasherDefault<FxHasher>>,
    pub cache_slots: TiMap<CacheSlot, (PackedOption<ClassId>, u32), hir::Type>,
}

impl Initialization {
    /// `Err`: the place of an initial value of the hidden state that the set-up cannot
    /// work out, because it depends on the operating point ([`PlaceKind::HiddenStateInit`]
    /// of a variable, [`PlaceKind::RandomInit`] of a seed). The module is not compiled
    /// then (see [`NotCompiled::NoInitialValue`](crate::NotCompiled::NoInitialValue)).
    pub(super) fn new(cx: &mut Context<'_>, gvn: GVN) -> Result<Initialization, PlaceKind> {
        // The values of the hidden state variables after the analog initial blocks
        // are computed and stored in the accepted state slots by init only.
        let hidden_state_init: Vec<_> = cx
            .intern
            .outputs
            .iter_mut()
            .filter(|(kind, _)| {
                matches!(kind, PlaceKind::HiddenStateInit(_) | PlaceKind::RandomInit(_))
            })
            .filter_map(|(&kind, val)| Some((kind, val.take()?)))
            .collect();
        for &(_, val) in &hidden_state_init {
            cx.output_values.remove(val);
        }

        // Create empty blocks in init MIR based on layout of module MIR
        let mut builder = Builder::new(cx);
        for _ in 0..builder.func.layout.num_blocks() {
            // prev, next references of block node are None
            // first_inst, last_inst references of block node are None
            // The block is empty and not linked to other blocks in the layout
            builder.init.func.layout.make_block();
        }
        // A branch that depends on the operating point is a jump in init: to its else
        // destination, to its then destination where that would not end. It would not
        // either in the block of a `$fatal` that the operating point decides: init has
        // the `exit` of that block and not the task, which the evaluation runs.
        builder.jumps = Some(BranchJumps::plan_for(
            builder.func,
            &|_, inst| builder.op_dependent_insts.contains(inst),
            &|inst| !builder.op_dependent_insts.contains(inst),
        ));
        // Start at first block of module MIR (cursor points to the first block with its next field)
        let mut blocks = builder.func.layout.blocks_cursor();
        // Traverse blocks in the module MIR
        while let Some(bb) = blocks.next(&builder.func.layout) {
            // Copy instructions that are not op dependent to instance setup MIR
            // and zap them in module MIR.
            builder.split_block(bb);
        }
        let (collapse_implicit, collapse_flags) = builder.build_init_itern();
        builder.build_hidden_state_init(hidden_state_init)?;
        builder.build_init_cache(&gvn, &collapse_flags);
        builder.optimize(collapse_implicit);
        Ok(builder.init)
    }
}

struct Builder<'a> {
    init: Initialization,
    init_cache: IndexMap<Value, Inst, BuildHasherDefault<FxHasher>>,
    /// Values stored in the accepted state slots of the hidden state variables
    hidden_state_init: AHashSet<Value>,
    /// Which destination an operating point dependent branch is a jump to in init
    jumps: Option<BranchJumps>,
    // inputs
    func: &'a mut Function,
    cfg: &'a mut ControlFlowGraph,
    dom_tree: &'a mut DominatorTree,
    intern: &'a mut HirInterner,
    op_dependent_insts: &'a BitSet<Inst>,
    output_values: &'a BitSet<Value>,
    db: &'a CompilationDB,
    // temporary state
    val_map: AHashMap<Value, Value>,
    control_dep: SparseBitMatrix<Block, Block>,
}

impl<'a> Builder<'a> {
    fn new(ctx: &'a mut Context) -> Builder<'a> {
        Builder {
            init: Initialization {
                func: Function::with_name(format!("{}_init", &ctx.func.name)),
                cached_vals: IndexMap::with_capacity_and_hasher(
                    128,
                    BuildHasherDefault::<FxHasher>::default(),
                ),
                cache_slots: TiMap::default(),
                intern: HirInterner::default(),
            },
            init_cache: IndexMap::with_capacity_and_hasher(
                256,
                BuildHasherDefault::<FxHasher>::default(),
            ),
            hidden_state_init: AHashSet::new(),
            jumps: None,
            func: &mut ctx.func,
            cfg: &mut ctx.cfg,
            dom_tree: &mut ctx.dom_tree,
            intern: &mut ctx.intern,
            op_dependent_insts: &ctx.op_dependent_insts,
            output_values: &ctx.output_values,
            db: ctx.db,
            val_map: AHashMap::with_capacity(1024),
            control_dep: SparseBitMatrix::new_square(0),
        }
    }

    fn split_block(&mut self, bb: Block) {
        // Insert block bb at the end of the layout, i.e. define its prev and next pointers
        self.init.func.layout.append_block(bb);
        // This cursor spans a range of instructions in the module MIR.
        // Range is from first to last instruction in bb (head..tail)
        let mut bb_cursor = self.func.layout.block_inst_cursor(bb);
        // Traverse instructions by moving the cursor head forward
        while let Some(inst) = bb_cursor.next(&self.func.layout) {
            // don't copy operating point dependent instructions to the new
            // function
            if self.op_dependent_insts.contains(inst) {
                // Instruction depends on op
                // Branch that depends on op is converted into a jump to the else block
                // (to the then block where the else block leads back to the branch, see
                // BranchJumps).
                // Therefore the whole branch and its successors cannot be copied to init...
                // we just create a jump to the else branch and remove this whole branch and
                // its successors later.
                match self.func.dfg.insts[inst] {
                    // We need to copy terminators to ensure the control structure remains intact
                    InstructionData::Branch { then_dst, else_dst, .. } => {
                        let takes_then = self.jumps.as_ref().is_some_and(|it| it.takes_then(bb));
                        let destination = if takes_then { then_dst } else { else_dst };
                        FuncCursor::new(&mut self.init.func).at_bottom(bb).ins().jump(destination);
                        let srcloc = self.func.srclocs.get(inst).copied().unwrap_or_default();
                        self.init.func.srclocs.push(srcloc);
                    }
                    InstructionData::Jump { destination } => {
                        FuncCursor::new(&mut self.init.func).at_bottom(bb).ins().jump(destination);
                        let srcloc = self.func.srclocs.get(inst).copied().unwrap_or_default();
                        self.init.func.srclocs.push(srcloc);
                    }
                    InstructionData::Exit => {
                        FuncCursor::new(&mut self.init.func).at_bottom(bb).ins().exit();
                        let srcloc = self.func.srclocs.get(inst).copied().unwrap_or_default();
                        self.init.func.srclocs.push(srcloc);
                    }
                    // Some callbacks (collapse hints) have no meaning if not operating point dependent
                    InstructionData::Call { func_ref, .. }
                        if self.intern.callbacks[func_ref].ignore_if_op_dependent() =>
                    {
                        cov_mark::hit!(ignore_if_op_dependent);
                        self.func.dfg.zap_inst(inst);
                        self.func.layout.remove_inst(inst);
                    }
                    _ => (),
                }
            } else {
                // Instruction does not depend on op, copy it
                self.copy_instruction(inst, bb)
            }
        }
    }

    fn copy_callback(&mut self, cb: FuncRef) -> FuncRef {
        let cb = self.intern.callbacks[cb].clone();
        let signature = cb.signature();
        let (func, changed) = self.init.intern.callbacks.ensure(cb);
        if changed {
            let func_ = self.init.func.import_function(signature);
            debug_assert_eq!(func_, func);
        }
        func
    }

    fn copy_instruction(&mut self, inst: Inst, bb: Block) {
        // copy the instruction to the new function
        let mut inst_data = self.func.dfg.insts[inst].to_pool(
            &self.func.dfg.insts.value_lists,
            &self.func.dfg.phi_forest,
            &mut self.init.func.dfg.insts.value_lists,
            &mut self.init.func.dfg.phi_forest,
        );
        if let InstructionData::Call { func_ref, .. } = &mut inst_data {
            *func_ref = self.copy_callback(*func_ref)
        }
        let mut map_val = |val| {
            *self.val_map.entry(val).or_insert_with(|| {
                if let Some(val) = self.func.dfg.value_def(val).as_const() {
                    self.init.func.dfg.values.make_const(val)
                } else {
                    self.init.func.dfg.values.make_invalid_value()
                }
            })
        };
        for &val in self.func.dfg.inst_results(inst) {
            map_val(val);
        }
        for val in inst_data.arguments_mut(&mut self.init.func.dfg.insts.value_lists) {
            *val = map_val(*val);
        }
        let new_inst = self.init.func.dfg.make_inst(inst_data);
        self.init.func.dfg.make_inst_results_reusing(
            new_inst,
            self.func.dfg.inst_results(inst).iter().map(|val| Some(self.val_map[val])),
        );
        self.init.func.layout.append_inst_to_bb(new_inst, bb);
        let srcloc = self.func.srclocs.get(inst).copied().unwrap_or_default();
        let new_inst_ = self.init.func.srclocs.push_and_get_key(srcloc);
        debug_assert_eq!(new_inst_, new_inst);

        // we cache all instructions that produce an output or were tagged
        // (writte to a variable by a user). These instructions can be removed.
        // Otherwise we only remove the inrsuction insrtuction if possible. If
        // its not possible we let DCE deal with later
        //
        // outputs receive special treatment as we always want to cache them
        // if possible but outputs may not be places. There are also some special
        // consideratinos required for optbarriers.
        let is_output = self.func.dfg.insts[inst].opcode() == Opcode::OptBarrier
            && self.output_values.contains(self.func.dfg.first_result(inst));
        // What the set-up asks the simulator with `$simparam` is cached like a value that
        // is written to a variable: the evaluation, whose simulation parameters are its
        // own, reads what the set-up was given and never asks again. Without this the
        // call stayed in the evaluation where a call with a side effect that stays there
        // as well read its result (what `$table_model` stores for the instance).
        let asked_at_setup = match self.func.dfg.insts[inst] {
            InstructionData::Call { func_ref, .. } => {
                self.intern.callbacks[func_ref].asked_at_setup()
            }
            _ => false,
        };
        let cache_inst = !is_output
            && (asked_at_setup
                || self
                    .func
                    .dfg
                    .inst_results(inst)
                    .iter()
                    .any(|val| self.func.dfg.tag(*val).is_some()));

        if is_output {
            cov_mark::hit!(op_independent_output);
            let val = self.func.dfg.first_result(inst);
            let arg = strip_optbarrier(&*self.func, val);
            // if the argument is already cached, just keep the opt barrier
            let needs_cache = self.func.dfg.tag(arg).is_none();
            let inst = self.func.dfg.value_def(arg).inst().filter(|_| needs_cache);
            if let Some(inst) = inst {
                cov_mark::hit!(cache_output);
                let param = self.init_cache.insert_full(arg, inst).0 + self.intern.params.len();
                // needed to ensure the type is calculated correctly
                if let Some(tag) = self.func.dfg.tag(val) {
                    self.func.dfg.set_tag(arg, Some(tag));
                }
                self.func.dfg.values.make_param_at(param.into(), arg);
            }
            return;
        } else if cache_inst {
            for &val in self.func.dfg.insts.results(inst) {
                let param = self.init_cache.insert_full(val, inst).0 + self.intern.params.len();
                self.func.dfg.values.make_param_at(param.into(), val);
            }
        }

        if cache_inst
            || self.func.dfg.instr_safe_to_remove(inst)
                && !self.func.dfg.insts[inst].is_terminator()
        {
            self.func.dfg.zap_inst(inst);
            self.func.layout.remove_inst(inst);
        }
    }

    /// `collapse_flags` are the values of this function (not of the set-up function) that
    /// say whether the unknown of an implicit equation is taken away.
    fn build_init_cache(&mut self, gvn: &GVN, collapse_flags: &AHashSet<Value>) {
        // first run deadcode elimination on the main function to figure out which cached
        // initialization values are actually used
        self.dom_tree.compute_postdom_frontiers(self.cfg, &mut self.control_dep);
        aggressive_dead_code_elimination(
            self.func,
            self.cfg,
            &|val, _| self.output_values.contains(val),
            &self.control_dep,
        );

        // now create a cache slot for every equivalence class of values
        // that was cached
        let mut extra_class = 0;
        let mut ensure_cache_slot = |inst: Option<Inst>, res, ty| {
            let class = inst.and_then(|inst| gvn.inst_class(inst).expand());
            let equiv_class = class.unwrap_or_else(|| {
                let class = gvn.num_class() + extra_class;
                extra_class += 1;
                class.into()
            });
            self.init.cache_slots.insert_full((equiv_class.into(), res as u32), ty).0
        };
        self.init.cached_vals = self
            .init_cache
            .iter()
            .filter_map(|(&val, &old_inst)| {
                if self.func.dfg.value_dead(val)
                    && (!self.output_values.contains(val) || collapse_flags.contains(&val))
                {
                    // make some other value here so there isn't an undefined parameter
                    self.func.dfg.values.fconst_at(0.0.into(), val);
                    return None;
                }

                let ty = if let Some(tag) = self.func.dfg.tag(val) {
                    let idx = usize::from(tag);
                    let place = self.intern.outputs.get_index(idx).unwrap().0;
                    place.ty(self.db)
                } else if collapse_flags.contains(&val) {
                    Type::Bool
                } else if self.func.dfg.func_ref(old_inst).is_some_and(|cb| {
                    matches!(self.intern.callbacks[cb], CallBackKind::SimParamStr { .. })
                }) {
                    // the text that the set-up was given for `$simparam$str`
                    Type::String
                } else {
                    Type::Real
                };

                let idx = self
                    .func
                    .dfg
                    .inst_results(old_inst)
                    .iter()
                    .position(|&res| res == val)
                    .unwrap();
                let cache_slot = ensure_cache_slot(Some(old_inst), idx, ty);

                let new_val = self.val_map[&val];
                let (new_inst, _) = self.init.func.dfg.value_def(new_val).unwrap_result();

                self.func
                    .dfg
                    .values
                    .make_param_at((cache_slot.0 as usize + self.intern.params.len()).into(), val);
                let val = FuncCursor::new(&mut self.init.func)
                    .after_inst_no_phi(new_inst)
                    .ins()
                    .ensure_optbarrier(new_val);

                Some((val, cache_slot))
            })
            .collect();
    }

    fn optimize(&mut self, collapse_implicit: AHashSet<Value>) {
        // perform final optimization/DCE
        simplify_cfg(self.func, self.cfg);
        self.cfg.compute(&self.init.func);
        aggressive_dead_code_elimination(
            &mut self.init.func,
            self.cfg,
            &|val, _| {
                self.init.cached_vals.contains_key(&val)
                    || collapse_implicit.contains(&val)
                    || self.hidden_state_init.contains(&val)
            },
            &self.control_dep,
        );
        simplify_cfg_init(&mut self.init.func, self.cfg);
    }

    /// The flags that take the unknown of an implicit equation away: their values in the
    /// set-up function, and their values in the function that is evaluated (with and
    /// without their `optbarrier`).
    ///
    /// The two sets are kept apart because a value is a number that means something in one
    /// function only. With one set, of the values of the set-up function, the cache of the
    /// set-up asked it about values of the other function: a value there that happened to
    /// have the number of a flag here got a slot of the type of a flag. A real value in such
    /// a slot (the power of a noise source that depends on the temperature only, in the module
    /// that showed it) is stored and read as a byte: code that LLVM does not accept, and
    /// that a build without its checks writes into the library.
    fn build_init_itern(&mut self) -> (AHashSet<Value>, AHashSet<Value>) {
        for (&kind, val) in self.intern.params.iter() {
            if let Some(&val) = self.val_map.get(val) {
                let (param, _) = self.init.intern.params.insert_full(kind, val);
                self.init.func.dfg.values.make_param_at(param, val);
            }
        }
        let mut collapse_implicit = AHashSet::new();
        let mut collapse_flags = AHashSet::new();
        for (&kind, val) in &mut self.intern.outputs {
            // the unknown that the flag takes away: that of an implicit equation, or the
            // flow of a branch (`PlaceKind::CollapseFlow`)
            let unknown = match kind {
                PlaceKind::CollapseImplicitEquation(eq) => ParamKind::ImplicitUnknown(eq),
                PlaceKind::CollapseFlow(branch) => ParamKind::Current(branch.into()),
                _ => continue,
            };
            if let Some(mut val) = val.take() {
                collapse_flags.insert(val);
                collapse_flags.insert(strip_optbarrier(&*self.func, val));
                val = strip_optbarrier_if_const(&self.func, val);

                // the flow of a branch that nothing reads any more is no unknown
                let dead = match self.intern.params.get(&unknown) {
                    Some(&unknown) => self.func.dfg.value_dead(unknown),
                    None => true,
                };
                if dead || val == FALSE {
                    continue;
                }
                // a flag that is not known at the set-up is none: the unknown stays
                if let Some(&val) = self.val_map.get(&val) {
                    collapse_implicit.insert(val);
                    self.init.intern.outputs.insert(kind, val.into());
                }
            }
        }
        (collapse_implicit, collapse_flags)
    }

    /// `Err`: the first of the places whose value was not copied to init.
    ///
    /// What an analog initial block and a first value hold does not depend on the
    /// operating point as a rule, so the value was copied: a potential, a flow, the time
    /// and the analysis are refused in the block, and what it asks the simulator with
    /// `$simparam` is a call of the set-up. Three things that depend on it pass the
    /// validation: the time as a first value (`real x = $abstime;`, where the standard has
    /// "real_identifier = constant_expression", Verilog-AMS 2023, A.2.2.1), `analysis()` or
    /// `$abstime` in an analog function that the block calls, and `$abstime` in one that a
    /// first value calls. Such a value has no place in the set-up, and the caller gives
    /// the module up with an error that names the place.
    fn build_hidden_state_init(
        &mut self,
        hidden_state_init: Vec<(PlaceKind, Value)>,
    ) -> Result<(), PlaceKind> {
        for (kind, val) in hidden_state_init {
            let val = *self.val_map.get(&val).ok_or(kind)?;
            self.hidden_state_init.insert(val);
            self.init.intern.outputs.insert(kind, val.into());
        }
        Ok(())
    }
}
