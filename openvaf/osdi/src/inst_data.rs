use core::ffi::c_uint;
use core::ptr::NonNull;
use std::hash::BuildHasherDefault;

use hir::{CompilationDB, ParamSysFun, Parameter, TableLayout, Variable};
use hir_lower::{
    CallBackKind, EventKind, EventSite, HiddenStateKey, HirInterner, ImplicitEquation, LimitState,
    ParamKind, PlaceKind, TransitionSlot,
};
use indexmap::IndexMap;
use llvm_sys::core::{
    LLVMBuildFAdd,
    LLVMBuildFSub,
    LLVMBuildGEP2,
    LLVMBuildICmp,
    LLVMBuildIntCast2,
    LLVMBuildLoad2,
    LLVMBuildSelect,
    LLVMBuildStore,
    LLVMBuildStructGEP2,
    LLVMConstInt,
    //    LLVMSetFastMath
};
use llvm_sys::target::{LLVMOffsetOfElement, LLVMTargetDataRef};
use llvm_sys::LLVMIntPredicate;
use mir::{strip_optbarrier, Const, Function, InstructionData, Param, ValueDef, F_ZERO};
use mir_llvm::{CodegenCx, MemLoc, UNNAMED};
use rustc_hash::FxHasher;
use sim_back::dae::{self, MatrixEntryId, SimUnknown};
use sim_back::init::CacheSlot;
use sim_back::node_collapse::CollapsePair;
use sim_back::SimUnknownKind;
use stdx::packed_option::PackedOption;
use stdx::{impl_debug_display, impl_idx_from};
use typed_index_collections::TiVec;
use typed_indexmap::{TiMap, TiSet};

use crate::compilation_unit::{OsdiCompilationUnit, OsdiModule};
use crate::{bitfield, lltype, Offset};

#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
pub enum OsdiInstanceParam {
    Builtin(ParamSysFun),
    User(Parameter),
}

pub const NUM_CONST_FIELDS: u32 = 8;
pub const PARAM_GIVEN: u32 = 0;
pub const JACOBIAN_PTR_RESIST: u32 = 1;
pub const JACOBIAN_PTR_REACT: u32 = 2;
pub const NODE_MAPPING: u32 = 3;
pub const COLLAPSED: u32 = 4;
pub const TEMPERATURE: u32 = 5;
pub const CONNECTED: u32 = 6;
pub const STATE_IDX: u32 = 7;

#[derive(PartialEq, Eq, Debug, Clone, Copy)]
pub enum EvalOutput {
    Calculated(EvalOutputSlot),
    Const(Const, PackedOption<EvalOutputSlot>),
    Param(Param),
    Cache(CacheSlot),
}

impl EvalOutput {
    const NONE: EvalOutput = EvalOutput::Cache(CacheSlot(u32::MAX));

    fn new<'ll>(
        module: &OsdiModule<'_>,
        val: mir::Value,
        eval_outputs: &mut TiMap<EvalOutputSlot, mir::Value, &'ll llvm_sys::LLVMType>,
        requires_slot: bool,
        ty: &'ll llvm_sys::LLVMType,
    ) -> EvalOutput {
        match module.eval.dfg.value_def(val) {
            ValueDef::Result(_, _) => (),
            ValueDef::Param(param) => {
                // parameters are already stored in the model anyway so no need to create a slot
                if let Some((&kind, _)) = module.intern.params.get_index(param) {
                    if matches!(
                        kind,
                        ParamKind::Param { .. }
                            | ParamKind::ParamSysFun { .. }
                            | ParamKind::Temperature { .. }
                    ) {
                        return EvalOutput::Param(param);
                    }
                } else {
                    let slot = usize::from(param) - module.intern.params.len();
                    return EvalOutput::Cache(slot.into());
                }
            }
            ValueDef::Const(const_val) => {
                let slot = requires_slot.then(|| eval_outputs.insert_full(val, ty).0);
                return EvalOutput::Const(const_val, slot.into());
            }
            ValueDef::Invalid => unreachable!(),
        }

        EvalOutput::Calculated(eval_outputs.insert_full(val, ty).0)
    }
}

#[derive(PartialEq, Eq, PartialOrd, Ord, Clone, Copy, Hash)]
pub struct EvalOutputSlot(u32);
impl_idx_from!(EvalOutputSlot(u32));
impl_debug_display! {match EvalOutputSlot{EvalOutputSlot(id) => "out{id}";}}

/// Slot in the constants section (after eval outputs) of the instance data.
/// Holds a unique constant Jacobian entry value, stored by setup_instance.
#[derive(PartialEq, Eq, PartialOrd, Ord, Clone, Copy, Hash)]
pub struct ConstSlot(u32);
impl_idx_from!(ConstSlot(u32));
impl_debug_display! {match ConstSlot{ConstSlot(id) => "const{id}";}}

#[derive(Clone, Copy, Debug)]
pub struct Residual {
    pub resist: PackedOption<EvalOutputSlot>,
    pub react: PackedOption<EvalOutputSlot>,
    pub resist_lim_rhs: PackedOption<EvalOutputSlot>,
    pub react_lim_rhs: PackedOption<EvalOutputSlot>,
}

impl Residual {
    pub fn new<'ll>(
        residual: &dae::Residual,
        slots: &mut TiMap<EvalOutputSlot, mir::Value, &'ll llvm_sys::LLVMType>,
        ty_real: &'ll llvm_sys::LLVMType,
        func: &Function,
    ) -> Residual {
        let mut get_slot = |mut val| {
            val = strip_optbarrier(func, val);
            if val == F_ZERO {
                None.into()
            } else {
                Some(slots.insert_full(val, ty_real).0).into()
            }
        };
        Residual {
            resist: get_slot(residual.resist),
            react: get_slot(residual.react),
            resist_lim_rhs: get_slot(residual.resist_lim_rhs),
            react_lim_rhs: get_slot(residual.react_lim_rhs),
        }
    }
}

#[derive(PartialEq, Eq, Clone, Copy, Debug)]
pub struct MatrixEntry {
    pub resist: Option<EvalOutput>,
    pub react: Option<EvalOutput>,
    pub react_off: PackedOption<Offset>,
}

impl MatrixEntry {
    pub fn new<'ll>(
        entry: &dae::MatrixEntry,
        module: &OsdiModule<'_>,
        slots: &mut TiMap<EvalOutputSlot, mir::Value, &'ll llvm_sys::LLVMType>,
        ty_real: &'ll llvm_sys::LLVMType,
        num_react: &mut u32,
    ) -> MatrixEntry {
        let mut get_output = |mut val| {
            val = strip_optbarrier(module.eval, val);
            if val == F_ZERO {
                None
            } else {
                Some(EvalOutput::new(module, val, slots, false, ty_real))
            }
        };
        let react_off = if entry.react == F_ZERO {
            None
        } else {
            *num_react += 1;
            Some(Offset(*num_react - 1))
        };
        MatrixEntry {
            resist: get_output(entry.resist),
            react: get_output(entry.react),
            react_off: react_off.into(),
        }
    }
}

#[derive(Debug)]
pub struct NoiseSource {
    pub factor: EvalOutput,
    /// content of values depend on kind of noise source
    pub args: [EvalOutput; 2],
}

impl NoiseSource {
    pub fn new<'ll>(
        source: &dae::NoiseSource,
        module: &OsdiModule<'_>,
        slots: &mut TiMap<EvalOutputSlot, mir::Value, &'ll llvm_sys::LLVMType>,
        ty_real: &'ll llvm_sys::LLVMType,
    ) -> NoiseSource {
        let mut get_output = |mut val| {
            val = strip_optbarrier(module.eval, val);
            EvalOutput::new(module, val, slots, false, ty_real)
        };
        let args = match source.kind {
            dae::NoiseSourceKind::WhiteNoise { pwr } => [get_output(pwr), EvalOutput::NONE],
            dae::NoiseSourceKind::FlickerNoise { pwr, exp } => [get_output(pwr), get_output(exp)],
            dae::NoiseSourceKind::NoiseTable { ready, .. } => [get_output(ready), EvalOutput::NONE],
        };
        NoiseSource { args, factor: get_output(source.factor) }
    }

    pub fn eval_outputs(&self) -> [EvalOutput; 3] {
        [self.factor, self.args[0], self.args[1]]
    }
}

pub struct OsdiInstanceData<'ll> {
    /// llvm type for the instance data struct
    pub ty: &'ll llvm_sys::LLVMType,

    // llvm types for static (always present) instance data struct fields
    pub param_given: &'ll llvm_sys::LLVMType,
    pub jacobian_ptr: &'ll llvm_sys::LLVMType,
    pub jacobian_ptr_react: &'ll llvm_sys::LLVMType,
    pub node_mapping: &'ll llvm_sys::LLVMType,
    pub state_idx: &'ll llvm_sys::LLVMType,
    pub collapsed: &'ll llvm_sys::LLVMType,

    // llvm types for dynamic instance data struct fields
    pub params: IndexMap<OsdiInstanceParam, &'ll llvm_sys::LLVMType, BuildHasherDefault<FxHasher>>,
    pub eval_outputs: TiMap<EvalOutputSlot, mir::Value, &'ll llvm_sys::LLVMType>,
    pub cache_slots: TiVec<CacheSlot, &'ll llvm_sys::LLVMType>,
    /// Unique constant Jacobian entry values (as f64 bits), each stored once
    /// in the constants section after the eval outputs.
    pub consts: TiSet<ConstSlot, u64>,

    pub residual: TiVec<SimUnknown, Residual>,
    pub noise: Vec<NoiseSource>,
    pub opvars: IndexMap<Variable, EvalOutput, BuildHasherDefault<FxHasher>>,
    pub jacobian: TiVec<MatrixEntryId, MatrixEntry>,
    pub bound_step: Option<EvalOutputSlot>,
    /// One eval-output slot per absdelay slot, storing the current `td` value.
    pub delay_times: Vec<EvalOutputSlot>,
    /// One eval-output slot per absdelay slot with `has_maxdelay`, storing the
    /// current raw (unclamped) `tdmax` value. `None` for slots without a maxdelay.
    pub delay_maxes: Vec<Option<EvalOutputSlot>>,
    /// Hidden state with its llvm types. Each hidden state has two slots after
    /// the constants section: all accepted slots followed by all pending slots.
    /// Eval reads the accepted slot and writes the pending slot.
    pub hidden_state:
        IndexMap<HiddenStateKey, &'ll llvm_sys::LLVMType, BuildHasherDefault<FxHasher>>,
    /// Number of `transition()` call sites. Each has the slots
    /// [`TRANSITION_SLOTS`] after the hidden state slots.
    pub num_transitions: u32,
    /// An integer slot after the transition slots holding the smallest nonnegative
    /// `$discontinuity` degree of the last eval (-1 if none)
    pub discontinuity: bool,
    /// The events table: monitored events and the named events that are waited for,
    /// without those of event controls that are never reached.
    /// After the discontinuity slot follow the argument slots (reals, written by
    /// eval) of all events and then one trigger slot (integer, written by the
    /// simulator) per event.
    pub events: Vec<EventSite>,
    /// The module keeps the offset of an `idt(expr, ic, assert)`, which is lost in a
    /// simulator that does not call `accept()`. Two slots at the end of the instance
    /// data let eval find that out (see `accept_not_called` in stdlib.c): the latest
    /// time of an evaluation (real) and the number of new times since the last
    /// `accept()` (integer).
    pub accept_watch: bool,
    /// What the instance keeps for each call of `$table_model` (Verilog-AMS 2023, 9.21),
    /// by the number of the call ([`CallBackKind::TableLocate`]): its size in doubles
    /// ([`TableLayout`]). An array of that size for each call follows every other field;
    /// `table_locate` in stdlib.c says what is in it.
    pub tables: Vec<u32>,
    /// For each call of `$table_model`, whether its samples are those of the set-up
    /// ([`tables_of_the_setup`]): then every set-up of the instance has them captured
    /// anew.
    pub tables_of_the_setup: Vec<bool>,
    /// For each call of `$table_model`, whether its samples are in a file: the set-up of
    /// an instance that starts afresh then leaves in the second number of the call's
    /// array where the set-ups are counted (`table_setup` in stdlib.c).
    pub tables_in_files: Vec<bool>,
    /// The references of the stored quantities (`react_ref_off` of the descriptor,
    /// `MODULEFLAG_REACT_REF`): the node of an implicit equation whose reactive
    /// residual is its unknown itself, and the eval-output slot of its reference r
    /// ([`PlaceKind::ReactRef`]). The unknown minus r is the result of the call that
    /// made the equation (`idt(expr, ic, assert)`, `idtmod()`).
    ///
    /// The slot is one of its own behind every other eval output, written by nothing
    /// but [`store_react_refs`](Self::store_react_refs), which eval calls exactly where
    /// it stores the reactive residuals: the residual and the reference in the
    /// instance data always belong to the same evaluation. `accept()` does not know
    /// the slot and eval never reads it. (The pending slot of the offset of an
    /// `idt(expr, ic, assert)` holds the same number, but every eval writes it, also
    /// one that stores no reactive residual, and it is state that `accept()` handles;
    /// `idtmod()` has no such slot at all.)
    ///
    /// One exception: a reference that is the unknown itself (`idt(expr, 0, assert)`
    /// with an assert that is always nonzero: the result is 0) is the same value as
    /// the reactive residual of its node and shares the slot of that residual. A
    /// reference never shares a slot with anything else.
    pub react_refs: Vec<(SimUnknown, EvalOutputSlot)>,
    /// The pairs of nets of which the set-up keeps a word of its own, one byte each behind
    /// every other field: whether its last call has marked the pair. The array `collapsed`
    /// is the simulator's, and may hold what an earlier call has set. They are the pairs
    /// that the evaluation asks about (`ParamKind::OneNode`) and those that the exit of
    /// the set-up asks about (`NodeCollapse::tie_flow`); a module without one has no word.
    pub one_node: Vec<CollapsePair>,
}

/// Whether the reactive residual of `unknown`, the node of the implicit equation `eq`,
/// is the unknown of that equation itself: the value of the unknown, or a choice
/// between it and 0 (a call site in a conditional statement stores 0 where it does
/// not run). Only such a node gets a reference of its stored quantity.
///
/// It is for `idt` and `idtmod` as they are lowered: nothing else contributes to their
/// equation, an implicit equation is not scaled by `$mfactor`, and the DAE system keeps
/// a residual that is a parameter of the function as it is. A node whose equation was
/// dropped or collapsed for good (the unknown is dead, the residual is 0) or whose
/// residual became anything else is left without a reference.
fn stores_its_unknown(module: &OsdiModule<'_>, eq: ImplicitEquation, unknown: SimUnknown) -> bool {
    let func = module.eval;
    let Some(&param) = module.intern.params.raw.get(&ParamKind::ImplicitUnknown(eq)) else {
        return false;
    };
    let mut found = false;
    let mut seen = Vec::new();
    let mut todo = vec![module.dae_system.residual[unknown].react];
    while let Some(val) = todo.pop() {
        let val = strip_optbarrier(func, val);
        if val == param {
            found = true;
        } else if val != F_ZERO && !seen.contains(&val) {
            seen.push(val);
            let ValueDef::Result(inst, _) = func.dfg.value_def(val) else { return false };
            let InstructionData::PhiNode(ref phi) = func.dfg.insts[inst] else { return false };
            todo.extend(func.dfg.phi_edges(phi).map(|(_, val)| val));
        }
    }
    found
}

/// For each of the `sites` calls of `$table_model`, whether its samples are those of the
/// set-up of the instance: a parameter does not change while a simulation runs, "The state
/// of the data source is captured on the first call to the table model function", and a
/// simulator that changes a parameter or the temperature sets the instance up again.
///
/// What the set-up function writes of the samples is of the set-up. What the evaluation
/// function writes is so if every value is a constant, a parameter, the temperature or a
/// value that the set-up computed, or is computed from such values: then the call only
/// stands where a potential decides whether it is reached (`if (V(d, s) > 0) i =
/// $table_model(...)`). A value that is chosen among several (a phi) or that a function
/// returns counts as one of the evaluation, and so does a chain of more than 64
/// operations.
///
/// The samples of a file are not of the set-up: the module reads the file at the first
/// call of an instance that starts afresh, and again where the call has another name of
/// the file than the one that the instance read (`table_locate_file` in stdlib.c).
fn tables_of_the_setup(module: &OsdiModule<'_>, sites: usize) -> Vec<bool> {
    fn of_the_setup(module: &OsdiModule<'_>, val: mir::Value, depth: u32) -> bool {
        let func = module.eval;
        match func.dfg.value_def(val) {
            ValueDef::Const(_) => true,
            // a parameter that is not one of the function is a value of the set-up
            ValueDef::Param(param) => {
                module.intern.params.get_index(param).map_or(true, |(kind, _)| !kind.op_dependent())
            }
            ValueDef::Result(inst, _) if depth < 64 => match func.dfg.insts[inst] {
                InstructionData::Unary { .. } | InstructionData::Binary { .. } => func
                    .dfg
                    .instr_args(inst)
                    .iter()
                    .all(|&arg| of_the_setup(module, arg, depth + 1)),
                _ => false,
            },
            _ => false,
        }
    }

    let func = module.eval;
    let mut tables = vec![true; sites];
    for kind in module.intern.callbacks.raw.iter() {
        if let CallBackKind::TableLocate { site, file: Some(_), .. } = *kind {
            tables[site as usize] = false;
        }
    }
    for bb in func.layout.blocks() {
        for inst in func.layout.block_insts(bb) {
            let InstructionData::Call { func_ref, .. } = func.dfg.insts[inst] else { continue };
            let CallBackKind::TableStore { site, count, .. } = module.intern.callbacks[func_ref]
            else {
                continue;
            };
            // the token of the call before, then the values
            let vals = &func.dfg.instr_args(inst)[1..=count as usize];
            if !vals.iter().all(|&val| of_the_setup(module, val, 0)) {
                tables[site as usize] = false;
            }
        }
    }
    tables
}

/// The discontinuity slot is needed if, after optimization, eval still calls
/// `$discontinuity` with an argument that is not a negative constant
fn has_discontinuity_slot(module: &OsdiModule<'_>) -> bool {
    let func = module.eval;
    func.layout.blocks().any(|bb| {
        func.layout.block_insts(bb).any(|inst| {
            let InstructionData::Call { func_ref, .. } = func.dfg.insts[inst] else {
                return false;
            };
            if !matches!(module.intern.callbacks[func_ref], CallBackKind::Discontinuity { .. }) {
                return false;
            }
            let degree = func.dfg.instr_args(inst)[0];
            !matches!(func.dfg.value_def(degree), ValueDef::Const(Const::Int(i)) if i < 0)
        })
    })
}

/// Instance data slots of a `transition()` call site, the output is written by
/// the simulator
pub const TRANSITION_SLOTS: [Option<TransitionSlot>; 5] = [
    Some(TransitionSlot::Begin),
    Some(TransitionSlot::Rise),
    Some(TransitionSlot::Fall),
    Some(TransitionSlot::TimeTol),
    None,
];

impl<'ll> OsdiInstanceData<'ll> {
    pub fn new(db: &CompilationDB, module: &OsdiModule<'_>, cx: &CodegenCx<'_, 'll>) -> Self {
        let ty_f64 = cx.ty_double();
        let ty_u32 = cx.ty_int();

        let builtin_inst_params = ParamSysFun::iter().filter_map(|param| {
            let is_live = |intern: &HirInterner, func| {
                intern.is_param_live(func, &ParamKind::ParamSysFun(param))
            };
            let is_live = is_live(module.intern, module.eval)
                || is_live(&module.init.intern, &module.init.func);
            is_live.then_some((OsdiInstanceParam::Builtin(param), ty_f64))
        });
        let alias_inst_params = module
            .info
            .sys_fun_alias
            .keys()
            .map(|param| (OsdiInstanceParam::Builtin(*param), ty_f64));
        let user_inst_params = module.info.params.iter().filter_map(|(param, info)| {
            info.is_instance.then(|| (OsdiInstanceParam::User(*param), lltype(&param.ty(db), cx)))
        });
        let mut params = IndexMap::with_hasher(BuildHasherDefault::<FxHasher>::default());
        params.extend(builtin_inst_params.chain(alias_inst_params).chain(user_inst_params));

        let mut eval_outputs = TiMap::default();
        let mut opvars = IndexMap::with_hasher(BuildHasherDefault::<FxHasher>::default());
        opvars.extend(module.info.op_vars.keys().map(|var| {
            let val = module.intern.outputs[&PlaceKind::Var(*var)].unwrap_unchecked();
            let ty = lltype(&var.ty(db), cx);
            let pos = EvalOutput::new(module, val, &mut eval_outputs, true, ty);
            (*var, pos)
        }));
        let residual: TiVec<SimUnknown, Residual> = module
            .dae_system
            .residual
            .iter()
            .map(|residual| Residual::new(residual, &mut eval_outputs, ty_f64, module.eval))
            .collect();
        let mut num_react = 0;
        let jacobian: TiVec<MatrixEntryId, MatrixEntry> = module
            .dae_system
            .jacobian
            .iter()
            .map(|entry| MatrixEntry::new(entry, module, &mut eval_outputs, ty_f64, &mut num_react))
            .collect();
        let mut consts = TiSet::default();
        for entry in jacobian.iter() {
            for output in [entry.resist, entry.react].into_iter().flatten() {
                if let EvalOutput::Const(Const::Float(val), _) = output {
                    consts.ensure(val.bits());
                }
            }
        }
        let noise = module
            .dae_system
            .noise_sources
            .iter()
            .map(|source| NoiseSource::new(source, module, &mut eval_outputs, ty_f64))
            .collect();
        let bound_step = module.intern.outputs.get(&PlaceKind::BoundStep).and_then(|val| {
            let mut val = val.expand()?;
            val = strip_optbarrier(module.eval, val);
            let slot = eval_outputs.insert_full(val, ty_f64).0;
            Some(slot)
        });

        let delay_times: Vec<EvalOutputSlot> = (0..module.intern.absdelay_equations.len() as u32)
            .filter_map(|i| {
                let val = module.intern.outputs.get(&PlaceKind::AbsDelayTime(i))?;
                let mut val = val.expand()?;
                val = strip_optbarrier(module.eval, val);
                Some(eval_outputs.insert_full(val, ty_f64).0)
            })
            .collect();

        let delay_maxes: Vec<Option<EvalOutputSlot>> = (0..module.intern.absdelay_equations.len()
            as u32)
            .map(|i| -> Option<EvalOutputSlot> {
                let val = module.intern.outputs.get(&PlaceKind::AbsDelayMax(i))?;
                let mut val = val.expand()?;
                val = strip_optbarrier(module.eval, val);
                Some(eval_outputs.insert_full(val, ty_f64).0)
            })
            .collect();

        // behind every other eval output: the slots before keep their places
        let react_refs: Vec<(SimUnknown, EvalOutputSlot)> = module
            .intern
            .outputs
            .iter()
            .filter_map(|(kind, val)| {
                let PlaceKind::ReactRef(eq) = *kind else { return None };
                let val = strip_optbarrier(module.eval, val.expand()?);
                let unknown = module.dae_system.unknowns.index(&SimUnknownKind::Implicit(eq))?;
                if val == F_ZERO || !stores_its_unknown(module, eq, unknown) {
                    return None;
                }
                // A slot belongs to a value. A reference that is a value of its own gets
                // a new slot. One that is the reactive residual of its node (the unknown
                // itself: an `idt(expr, 0, assert)` whose assert is always nonzero) lives
                // in the slot of that residual: the two are one double. A value that is
                // stored for anything else could be written by an eval that does not
                // write the reactive residuals, so such a node is left without a
                // reference (no case is known).
                let known = eval_outputs.len();
                let slot = eval_outputs.insert_full(val, ty_f64).0;
                let own = usize::from(slot) >= known;
                (own || residual[unknown].react.expand() == Some(slot)).then_some((unknown, slot))
            })
            .collect();

        let param_given = bitfield::arr_ty(params.len() as u32, cx);
        let jacobian_ptr = cx.ty_array(cx.ty_ptr(), module.dae_system.jacobian.len() as u32);
        let jacobian_ptr_react = cx.ty_array(cx.ty_ptr(), num_react);
        let node_mapping = cx.ty_array(ty_u32, module.dae_system.unknowns.len() as u32);
        let collapsed = cx.ty_array(cx.ty_c_bool(), module.node_collapse.num_pairs());
        let temperature = cx.ty_double();
        let connected_ports = cx.ty_int();

        let cache_slots: TiVec<_, _> =
            module.init.cache_slots.raw.values().map(|ty| lltype(ty, cx)).collect();

        let mut hidden_state = IndexMap::with_hasher(BuildHasherDefault::<FxHasher>::default());
        hidden_state.extend(module.hidden_state.iter().map(|&key| (key, lltype(&key.ty(db), cx))));
        let num_transitions =
            hidden_state.keys().filter(|key| matches!(key, HiddenStateKey::Transition(_))).count()
                as u32;
        let discontinuity = has_discontinuity_slot(module);
        let events = module.intern.events.clone();
        let accept_watch =
            hidden_state.keys().any(|key| matches!(key, HiddenStateKey::IdtOffset(_)));

        let mut tables: Vec<(u32, u32)> = module
            .intern
            .callbacks
            .raw
            .iter()
            .filter_map(|kind| match kind {
                CallBackKind::TableLocate { site, dims, points, .. } => {
                    let layout = TableLayout::new(dims, *points);
                    Some((*site, layout.expect("the limits of a table are checked").size))
                }
                _ => None,
            })
            .collect();
        tables.sort_unstable();
        debug_assert!(tables.iter().enumerate().all(|(i, &(site, _))| i as u32 == site));
        let tables: Vec<u32> = tables.into_iter().map(|(_, size)| size).collect();
        let tables_of_the_setup = tables_of_the_setup(module, tables.len());
        let mut tables_in_files = vec![false; tables.len()];
        for kind in module.intern.callbacks.raw.iter() {
            if let CallBackKind::TableLocate { site, file: Some(_), .. } = *kind {
                tables_in_files[site as usize] = true;
            }
        }

        let nets = &module.dae_system.unknowns;
        let net = |net| nets.unwrap_index(&SimUnknownKind::KirchoffLaw(net));
        let asked = module.intern.params.raw.keys().filter_map(|kind| match *kind {
            ParamKind::OneNode { hi, lo } => module.node_collapse.nets_pair(net(hi), lo.map(net)),
            _ => None,
        });
        let of_flows =
            nets.iter_enumerated().filter_map(|(flow, _)| module.node_collapse.tie_flow(flow));
        let mut one_node: Vec<CollapsePair> = asked.chain(of_flows.map(|(_, nets)| nets)).collect();
        one_node.sort_unstable();
        one_node.dedup();

        let state_idx = cx.ty_array(cx.ty_int(), module.intern.lim_state.len() as u32);
        let static_fields: [_; NUM_CONST_FIELDS as usize] = [
            param_given,
            jacobian_ptr,
            jacobian_ptr_react,
            node_mapping,
            collapsed,
            temperature,
            connected_ports,
            state_idx,
        ];

        let fields: Vec<_> = static_fields
            .into_iter()
            .chain(params.values().copied())
            .chain(cache_slots.iter().copied())
            .chain(eval_outputs.raw.values().copied())
            .chain(consts.iter().map(|_| ty_f64))
            .chain(hidden_state.values().copied())
            .chain(hidden_state.values().copied())
            .chain((0..num_transitions as usize * TRANSITION_SLOTS.len()).map(|_| ty_f64))
            .chain(discontinuity.then_some(ty_u32))
            .chain(events.iter().flat_map(|event| (0..event.kind.num_args()).map(|_| ty_f64)))
            .chain(events.iter().map(|_| cx.ty_int()))
            .chain(accept_watch.then_some(ty_f64))
            .chain(accept_watch.then_some(cx.ty_int()))
            .chain(tables.iter().map(|&size| cx.ty_array(ty_f64, size)))
            .chain(one_node.iter().map(|_| cx.ty_c_bool()))
            .collect();

        let name = &module.sym;
        let name = format!("osdi_inst_data_{name}");
        let ty = cx.ty_struct(&name, &fields);

        OsdiInstanceData {
            ty,
            param_given,
            jacobian_ptr,
            jacobian_ptr_react,
            node_mapping,
            state_idx,
            collapsed,
            params,
            eval_outputs,
            cache_slots,
            consts,
            residual,
            noise,
            opvars,
            jacobian,
            bound_step,
            delay_times,
            delay_maxes,
            hidden_state,
            num_transitions,
            discontinuity,
            events,
            accept_watch,
            tables,
            tables_of_the_setup,
            tables_in_files,
            react_refs,
            one_node,
        }
    }

    pub unsafe fn store_bound_step(
        &self,
        ptr: &'ll llvm_sys::LLVMValue,
        builder: &mir_llvm::Builder<'_, '_, 'll>,
    ) {
        if let Some(slot) = self.bound_step {
            self.store_eval_output_slot(slot, ptr, builder);
        }
    }

    pub fn bound_step_elem(&self) -> Option<u32> {
        let elem = self.eval_output_slot_elem(self.bound_step?);
        Some(elem)
    }

    pub unsafe fn store_delay_times(
        &self,
        ptr: &'ll llvm_sys::LLVMValue,
        builder: &mir_llvm::Builder<'_, '_, 'll>,
    ) {
        for &slot in &self.delay_times {
            self.store_eval_output_slot(slot, ptr, builder);
        }
    }

    pub fn delay_time_offset(&self, i: usize, target_data: &LLVMTargetDataRef) -> Option<u32> {
        let slot = *self.delay_times.get(i)?;
        let elem = self.eval_output_slot_elem(slot);
        let off =
            unsafe { LLVMOffsetOfElement(*target_data, NonNull::from(self.ty).as_ptr(), elem) }
                as u32;
        Some(off)
    }

    pub unsafe fn store_delay_maxes(
        &self,
        ptr: &'ll llvm_sys::LLVMValue,
        builder: &mir_llvm::Builder<'_, '_, 'll>,
    ) {
        for &slot in self.delay_maxes.iter().flatten() {
            self.store_eval_output_slot(slot, ptr, builder);
        }
    }

    /// Stores the reference of every node that has one. Eval calls it where it stores
    /// the reactive residuals and nowhere else, see [`react_refs`](Self::react_refs).
    pub unsafe fn store_react_refs(
        &self,
        ptr: &'ll llvm_sys::LLVMValue,
        builder: &mir_llvm::Builder<'_, '_, 'll>,
    ) {
        for &(_, slot) in &self.react_refs {
            self.store_eval_output_slot(slot, ptr, builder);
        }
    }

    /// The entries of `react_ref_off` of the descriptor: for every node the byte offset
    /// of its reference, `u32::MAX` if it has none. Empty if no node has one.
    pub fn react_ref_offsets(&self, target_data: &LLVMTargetDataRef) -> Vec<u32> {
        if self.react_refs.is_empty() {
            return Vec::new();
        }
        let mut offsets = vec![u32::MAX; self.residual.len()];
        for &(unknown, slot) in &self.react_refs {
            let elem = self.eval_output_slot_elem(slot);
            offsets[usize::from(unknown)] = unsafe {
                LLVMOffsetOfElement(*target_data, NonNull::from(self.ty).as_ptr(), elem) as u32
            };
        }
        offsets
    }

    pub fn delay_max_offset(&self, i: usize, target_data: &LLVMTargetDataRef) -> Option<u32> {
        let slot = self.delay_maxes.get(i).copied().flatten()?;
        let elem = self.eval_output_slot_elem(slot);
        let off =
            unsafe { LLVMOffsetOfElement(*target_data, NonNull::from(self.ty).as_ptr(), elem) }
                as u32;
        Some(off)
    }

    pub fn param_elem(&self, param: OsdiInstanceParam) -> Option<u32> {
        Some(NUM_CONST_FIELDS + self.params.get_index_of(&param)? as u32)
    }

    pub unsafe fn param_ptr(
        &self,
        param: OsdiInstanceParam,
        ptr: &'ll llvm_sys::LLVMValue,
        llbuilder: &llvm_sys::LLVMBuilder,
    ) -> Option<(&'ll llvm_sys::LLVMValue, &'ll llvm_sys::LLVMType)> {
        let (pos, _, ty) = self.params.get_full(&param)?;
        let elem = NUM_CONST_FIELDS + pos as u32;
        let ptr = &*LLVMBuildStructGEP2(
            NonNull::from(llbuilder).as_ptr(),
            NonNull::from(self.ty).as_ptr(),
            NonNull::from(ptr).as_ptr(),
            elem,
            UNNAMED,
        );
        Some((ptr, ty))
    }

    pub unsafe fn nth_param_ptr(
        &self,
        pos: u32,
        ptr: &'ll llvm_sys::LLVMValue,
        llbuilder: &llvm_sys::LLVMBuilder,
    ) -> (&'ll llvm_sys::LLVMValue, &'ll llvm_sys::LLVMType) {
        let ty = self.params.get_index(pos as usize).unwrap().1;
        let elem = NUM_CONST_FIELDS + pos;
        let ptr = &*LLVMBuildStructGEP2(
            NonNull::from(llbuilder).as_ptr(),
            NonNull::from(self.ty).as_ptr(),
            NonNull::from(ptr).as_ptr(),
            elem,
            UNNAMED,
        );
        (ptr, ty)
    }

    pub fn nth_param_loc(
        &self,
        cx: &CodegenCx<'_, 'll>,
        pos: u32,
        ptr: &'ll llvm_sys::LLVMValue,
    ) -> MemLoc<'ll> {
        let ty = self.params.get_index(pos as usize).unwrap().1;
        let elem = NUM_CONST_FIELDS + pos;
        MemLoc::struct_gep(ptr, self.ty, ty, elem, cx)
    }

    pub fn param_loc(
        &self,
        cx: &CodegenCx<'_, 'll>,
        param: OsdiInstanceParam,
        ptr: &'ll llvm_sys::LLVMValue,
    ) -> Option<MemLoc<'ll>> {
        let pos = self.params.get_index_of(&param)? as u32;
        let res = self.nth_param_loc(cx, pos, ptr);
        Some(res)
    }

    pub unsafe fn read_param(
        &self,
        param: OsdiInstanceParam,
        ptr: &'ll llvm_sys::LLVMValue,
        llbuilder: &llvm_sys::LLVMBuilder,
    ) -> Option<&'ll llvm_sys::LLVMValue> {
        let (ptr, ty) = self.param_ptr(param, ptr, llbuilder)?;
        let val = &*LLVMBuildLoad2(
            NonNull::from(llbuilder).as_ptr(),
            NonNull::from(ty).as_ptr(),
            NonNull::from(ptr).as_ptr(),
            UNNAMED,
        );
        Some(val)
    }

    pub unsafe fn store_nth_param(
        &self,
        param_id: u32,
        ptr: &'ll llvm_sys::LLVMValue,
        val: &'ll llvm_sys::LLVMValue,
        llbuilder: &llvm_sys::LLVMBuilder,
    ) -> &'ll llvm_sys::LLVMValue {
        let (ptr, _) = self.nth_param_ptr(param_id, ptr, llbuilder);
        &*LLVMBuildStore(
            NonNull::from(llbuilder).as_ptr(),
            NonNull::from(val).as_ptr(),
            NonNull::from(ptr).as_ptr(),
        )
    }

    pub unsafe fn read_nth_param(
        &self,
        pos: u32,
        ptr: &'ll llvm_sys::LLVMValue,
        llbuilder: &llvm_sys::LLVMBuilder,
    ) -> &'ll llvm_sys::LLVMValue {
        let (ptr, ty) = self.nth_param_ptr(pos, ptr, llbuilder);
        &*LLVMBuildLoad2(
            NonNull::from(llbuilder).as_ptr(),
            NonNull::from(ty).as_ptr(),
            NonNull::from(ptr).as_ptr(),
            UNNAMED,
        )
    }

    // pub unsafe fn opvar_ptr(
    //     &self,
    //     var: VarId,
    //     ptr: &'ll llvm_sys::LLVMValue,
    //     llbuilder: &llvm_sys::LLVMBuilder,
    // ) -> Option<(&'ll llvm_sys::LLVMValue, &'ll llvm_sys::LLVMType)> {
    //     let (pos, _, ty) = self.opvars.get_full(&var)?;
    //     let elem = NUM_CONST_FIELDS + self.params.len() as u32 + pos as u32;
    //     let ptr = LLVMBuildStructGEP2(llbuilder, self.ty, ptr, elem, UNNAMED);
    //     Some((ptr, ty))
    // }

    pub fn residual_off(
        &self,
        node: SimUnknown,
        reactive: bool,
        target_data: &LLVMTargetDataRef,
    ) -> Option<u32> {
        let residual = &self.residual[node];
        let slot = if reactive { &residual.react } else { &residual.resist };
        let elem = NUM_CONST_FIELDS
            + self.params.len() as u32
            + self.cache_slots.len() as u32
            + u32::from(slot.expand()?);

        let off =
            unsafe { LLVMOffsetOfElement(*target_data, NonNull::from(self.ty).as_ptr(), elem) }
                as u32;
        Some(off)
    }

    pub fn lim_rhs_off(
        &self,
        node: SimUnknown,
        reactive: bool,
        target_data: &LLVMTargetDataRef,
    ) -> Option<u32> {
        let residual = &self.residual[node];
        let residual = if reactive { &residual.react_lim_rhs } else { &residual.resist_lim_rhs };
        let slot = residual.expand()?;
        let elem = self.eval_output_slot_elem(slot);
        let off =
            unsafe { LLVMOffsetOfElement(*target_data, NonNull::from(self.ty).as_ptr(), elem) }
                as u32;
        Some(off)
    }

    unsafe fn eval_output_slot_ptr(
        &self,
        llbuilder: &llvm_sys::LLVMBuilder,
        ptr: &'ll llvm_sys::LLVMValue,
        slot: EvalOutputSlot,
    ) -> (&'ll llvm_sys::LLVMValue, &'ll llvm_sys::LLVMType) {
        let elem = self.eval_output_slot_elem(slot);
        let ptr = &*LLVMBuildStructGEP2(
            NonNull::from(llbuilder).as_ptr(),
            NonNull::from(self.ty).as_ptr(),
            NonNull::from(ptr).as_ptr(),
            elem,
            UNNAMED,
        );
        let ty = self.eval_outputs.get_index(slot).unwrap().1;
        (ptr, ty)
    }

    pub fn eval_output_slot_elem(&self, slot: EvalOutputSlot) -> u32 {
        NUM_CONST_FIELDS
            + self.params.len() as u32
            + self.cache_slots.len() as u32
            + u32::from(slot)
    }

    unsafe fn load_eval_output_slot(
        &self,
        llbuilder: &llvm_sys::LLVMBuilder,
        ptr: &'ll llvm_sys::LLVMValue,
        slot: EvalOutputSlot,
    ) -> &'ll llvm_sys::LLVMValue {
        let (ptr, ty) = self.eval_output_slot_ptr(llbuilder, ptr, slot);
        &*LLVMBuildLoad2(
            NonNull::from(llbuilder).as_ptr(),
            NonNull::from(ty).as_ptr(),
            NonNull::from(ptr).as_ptr(),
            UNNAMED,
        )
    }

    pub unsafe fn store_eval_output_slot(
        &self,
        slot: EvalOutputSlot,
        inst_ptr: &'ll llvm_sys::LLVMValue,
        builder: &mir_llvm::Builder<'_, '_, 'll>,
    ) {
        let val = *self.eval_outputs.get_index(slot).unwrap().0;
        let val = builder.values[val].get(builder);
        let (ptr, _) = self.eval_output_slot_ptr(builder.llbuilder, inst_ptr, slot);
        builder.store(ptr, val)
    }

    pub unsafe fn store_eval_output(
        &self,
        output: EvalOutput,
        inst_ptr: &'ll llvm_sys::LLVMValue,
        builder: &mir_llvm::Builder<'_, '_, 'll>,
    ) {
        if let EvalOutput::Calculated(slot) = output {
            self.store_eval_output_slot(slot, inst_ptr, builder)
        }
    }

    // pub unsafe fn param_given_pointer_and_mask(
    //     &self,
    //     cx: &CodegenCx<'_, 'll>,
    //     param: OsdiInstanceParam,
    //     ptr: &'ll llvm_sys::LLVMValue,
    //     llbuilder: &llvm_sys::LLVMBuilder,
    // ) -> Option<(&'ll llvm_sys::LLVMValue, &'ll llvm_sys::LLVMValue)> {
    //     let pos = self.params.get_index_of(&param)?;
    //     Some(self.nth_param_given_pointer_and_mask(cx, pos as u32, ptr, llbuilder))
    // }

    // pub unsafe fn nth_param_given_pointer_and_mask(
    //     &self,
    //     cx: &CodegenCx<'_, 'll>,
    //     pos: u32,
    //     ptr: &'ll llvm_sys::LLVMValue,
    //     llbuilder: &llvm_sys::LLVMBuilder,
    // ) -> (&'ll llvm_sys::LLVMValue, &'ll llvm_sys::LLVMValue) {
    //     let arr_ptr = LLVMBuildStructGEP2(llbuilder, self.ty, ptr, PARAM_GIVEN, UNNAMED);
    //     bitfield::word_ptr_and_mask(cx, pos, arr_ptr, self.param_given, llbuilder)
    // }

    pub unsafe fn is_nth_param_given(
        &self,
        cx: &CodegenCx<'_, 'll>,
        pos: u32,
        ptr: &'ll llvm_sys::LLVMValue,
        llbuilder: &llvm_sys::LLVMBuilder,
    ) -> &'ll llvm_sys::LLVMValue {
        let arr_ptr = &*LLVMBuildStructGEP2(
            NonNull::from(llbuilder).as_ptr(),
            NonNull::from(self.ty).as_ptr(),
            NonNull::from(ptr).as_ptr(),
            PARAM_GIVEN,
            UNNAMED,
        );
        bitfield::is_set(cx, pos, arr_ptr, self.param_given, llbuilder)
    }

    pub unsafe fn is_param_given(
        &self,
        cx: &CodegenCx<'_, 'll>,
        param: OsdiInstanceParam,
        ptr: &'ll llvm_sys::LLVMValue,
        llbuilder: &llvm_sys::LLVMBuilder,
    ) -> Option<&'ll llvm_sys::LLVMValue> {
        let pos = self.params.get_index_of(&param)?;
        let res = self.is_nth_param_given(cx, pos as u32, ptr, llbuilder);
        Some(res)
    }

    pub unsafe fn set_nth_param_given(
        &self,
        cx: &CodegenCx<'_, 'll>,
        pos: u32,
        ptr: &'ll llvm_sys::LLVMValue,
        llbuilder: &llvm_sys::LLVMBuilder,
    ) {
        let arr_ptr = &*LLVMBuildStructGEP2(
            NonNull::from(llbuilder).as_ptr(),
            NonNull::from(self.ty).as_ptr(),
            NonNull::from(ptr).as_ptr(),
            PARAM_GIVEN,
            UNNAMED,
        );
        bitfield::set_bit(cx, pos, arr_ptr, self.param_given, llbuilder)
    }

    // pub unsafe fn set_param_given(
    //     &self,
    //     cx: &CodegenCx<'_, 'll>,
    //     param: OsdiInstanceParam,
    //     ptr: &'ll llvm_sys::LLVMValue,
    //     llbuilder: &llvm_sys::LLVMBuilder,
    // ) -> bool {
    //     if let Some(pos) = self.params.get_index_of(&param) {
    //         self.set_nth_param_given(cx, pos as u32, ptr, llbuilder);
    //         true
    //     } else {
    //         false
    //     }
    // }
    pub unsafe fn read_node_off(
        &self,
        cx: &CodegenCx<'_, 'll>,
        node: SimUnknown,
        ptr: &'ll llvm_sys::LLVMValue,
        llbuilder: &llvm_sys::LLVMBuilder,
    ) -> &'ll llvm_sys::LLVMValue {
        let builder_ptr = NonNull::from(llbuilder).as_ptr();
        let ty_ptr = NonNull::from(self.ty).as_ptr();
        let ptr_value = NonNull::from(ptr).as_ptr();

        // First GEP for accessing the NODE_MAPPING field
        let ptr = LLVMBuildStructGEP2(builder_ptr, ty_ptr, ptr_value, NODE_MAPPING, UNNAMED);

        // Preparing indices for the next GEP
        let zero = cx.const_int(0) as *const llvm_sys::LLVMValue as *mut _;
        let node_val = cx.const_unsigned_int(node.into()) as *const llvm_sys::LLVMValue as *mut _;
        let mut gep_indices: [llvm_sys::prelude::LLVMValueRef; 2] = [zero, node_val];
        let gep_ptr = gep_indices.as_mut_ptr();

        // Apply GEP2 for node mapping
        let ptr = LLVMBuildGEP2(
            builder_ptr,
            NonNull::from(self.node_mapping).as_ptr(),
            ptr,
            gep_ptr,
            2,
            UNNAMED,
        );

        // Load the integer value from the final pointer
        &*LLVMBuildLoad2(builder_ptr, NonNull::from(cx.ty_int()).as_ptr(), ptr, UNNAMED)
    }

    pub unsafe fn read_state_idx(
        &self,
        cx: &CodegenCx<'_, 'll>,
        idx: LimitState,
        ptr: &'ll llvm_sys::LLVMValue,
        llbuilder: &llvm_sys::LLVMBuilder,
    ) -> &'ll llvm_sys::LLVMValue {
        let builder_ptr = NonNull::from(llbuilder).as_ptr();
        let ty_ptr = NonNull::from(self.ty).as_ptr();
        let ptr_value = NonNull::from(ptr).as_ptr();

        // First GEP for accessing the STATE_IDX field
        let ptr = LLVMBuildStructGEP2(builder_ptr, ty_ptr, ptr_value, STATE_IDX, UNNAMED);

        // Preparing indices for the next GEP
        let zero = cx.const_int(0) as *const llvm_sys::LLVMValue as *mut _;
        let state = cx.const_unsigned_int(idx.into()) as *const llvm_sys::LLVMValue as *mut _;
        let mut gep_indices: [llvm_sys::prelude::LLVMValueRef; 2] = [zero, state];
        let gep_ptr = gep_indices.as_mut_ptr();

        // Apply GEP2 for state index
        let ptr = LLVMBuildGEP2(
            builder_ptr,
            NonNull::from(self.state_idx).as_ptr(),
            ptr,
            gep_ptr,
            2,
            UNNAMED,
        );

        // Load the integer value from the final pointer
        &*LLVMBuildLoad2(builder_ptr, NonNull::from(cx.ty_int()).as_ptr(), ptr, UNNAMED)
    }

    pub unsafe fn read_node_voltage(
        &self,
        cx: &CodegenCx<'_, 'll>,
        node: SimUnknown,
        ptr: &'ll llvm_sys::LLVMValue,
        prev_result: &'ll llvm_sys::LLVMValue,
        llbuilder: &llvm_sys::LLVMBuilder,
    ) -> &'ll llvm_sys::LLVMValue {
        let off = self.read_node_off(cx, node, ptr, llbuilder);
        let off_val = off as *const llvm_sys::LLVMValue as *mut _;
        let mut gep_indices: [llvm_sys::prelude::LLVMValueRef; 1] = [off_val];
        let gep_ptr = gep_indices.as_mut_ptr();

        let ptr = LLVMBuildGEP2(
            NonNull::from(llbuilder).as_ptr(),
            NonNull::from(cx.ty_double()).as_ptr(),
            NonNull::from(prev_result).as_ptr(),
            gep_ptr,
            1,
            UNNAMED,
        );
        &*LLVMBuildLoad2(
            NonNull::from(llbuilder).as_ptr(),
            NonNull::from(cx.ty_double()).as_ptr(),
            ptr,
            UNNAMED,
        )
    }

    pub unsafe fn read_residual(
        &self,
        node: SimUnknown,
        ptr: &'ll llvm_sys::LLVMValue,
        llbuilder: &llvm_sys::LLVMBuilder,
        reactive: bool,
    ) -> Option<&'ll llvm_sys::LLVMValue> {
        let residual = &self.residual[node];
        let residual = if reactive { &residual.react } else { &residual.resist };
        let val = self.load_eval_output_slot(llbuilder, ptr, residual.expand()?);
        Some(val)
    }

    pub unsafe fn store_lim_rhs(
        &self,
        node: SimUnknown,
        ptr: &'ll llvm_sys::LLVMValue,
        builder: &mir_llvm::Builder<'_, '_, 'll>,
        reactive: bool,
    ) -> bool {
        let dst = &self.residual[node];
        let slot = if reactive { dst.react_lim_rhs } else { dst.resist_lim_rhs };
        if let Some(slot) = slot.expand() {
            self.store_eval_output_slot(slot, ptr, builder);
            true
        } else {
            false
        }
    }

    pub unsafe fn read_lim_rhs(
        &self,
        node: SimUnknown,
        ptr: &'ll llvm_sys::LLVMValue,
        llbuilder: &llvm_sys::LLVMBuilder,
        reactive: bool,
    ) -> Option<&'ll llvm_sys::LLVMValue> {
        let residual = &self.residual[node];
        let lim_rhs = if reactive { &residual.react_lim_rhs } else { &residual.resist_lim_rhs };
        let val = self.load_eval_output_slot(llbuilder, ptr, lim_rhs.expand()?);
        Some(val)
    }

    pub unsafe fn store_residual(
        &self,
        node: SimUnknown,
        ptr: &'ll llvm_sys::LLVMValue,
        builder: &mir_llvm::Builder<'_, '_, 'll>,
        reactive: bool,
    ) -> bool {
        let residual = &self.residual[node];
        let slot = if reactive { residual.react } else { residual.resist };
        if let Some(slot) = slot.expand() {
            self.store_eval_output_slot(slot, ptr, builder);
            true
        } else {
            false
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub unsafe fn store_contrib(
        &self,
        cx: &CodegenCx<'_, 'll>,
        node: SimUnknown,
        ptr: &'ll llvm_sys::LLVMValue,
        dst: &'ll llvm_sys::LLVMValue,
        contrib: &'ll llvm_sys::LLVMValue,
        llbuilder: &llvm_sys::LLVMBuilder,
        negate: bool,
    ) {
        let off = self.read_node_off(cx, node, ptr, llbuilder);
        let off_val = off as *const llvm_sys::LLVMValue as *mut _;
        let mut gep_indices: [llvm_sys::prelude::LLVMValueRef; 1] = [off_val];
        let gep_ptr = gep_indices.as_mut_ptr();

        let dst = LLVMBuildGEP2(
            NonNull::from(llbuilder).as_ptr(),
            NonNull::from(cx.ty_double()).as_ptr(),
            NonNull::from(dst).as_ptr(),
            gep_ptr,
            1,
            UNNAMED,
        );
        let old = LLVMBuildLoad2(
            NonNull::from(llbuilder).as_ptr(),
            NonNull::from(cx.ty_double()).as_ptr(),
            dst,
            UNNAMED,
        );
        let val = if negate {
            LLVMBuildFSub(
                NonNull::from(llbuilder).as_ptr(),
                old,
                NonNull::from(contrib).as_ptr(),
                UNNAMED,
            )
        } else {
            LLVMBuildFAdd(
                NonNull::from(llbuilder).as_ptr(),
                old,
                NonNull::from(contrib).as_ptr(),
                UNNAMED,
            )
        };

        let fast_math_flags: c_uint = llvm_sys::LLVMFastMathAll;
        llvm_sys::core::LLVMSetFastMathFlags(val, fast_math_flags);
        //LLVMSetFastMath(val);
        LLVMBuildStore(NonNull::from(llbuilder).as_ptr(), val, dst);
    }

    pub unsafe fn store_jacobian(
        &self,
        entry: MatrixEntryId,
        inst_ptr: &'ll llvm_sys::LLVMValue,
        builder: &mir_llvm::Builder<'_, '_, 'll>,
        reactive: bool,
    ) {
        let entry = &self.jacobian[entry];
        let dst = if reactive { entry.react } else { entry.resist };
        if let Some(EvalOutput::Calculated(slot)) = dst {
            self.store_eval_output_slot(slot, inst_ptr, builder)
        }
    }

    // Adds Jacobian contribution to destination
    pub unsafe fn store_jacobian_contrib(
        &self,
        cx: &CodegenCx<'_, 'll>,
        entry: MatrixEntryId,
        ptr: &'ll llvm_sys::LLVMValue,
        llbuilder: &llvm_sys::LLVMBuilder,
        reactive: bool,
        has_offset: bool,
        offset: &'ll llvm_sys::LLVMValue,
        val: &'ll llvm_sys::LLVMValue,
    ) {
        // Field number within instance structure
        let field = if reactive { JACOBIAN_PTR_REACT } else { JACOBIAN_PTR_RESIST };

        // Get pointer to array of double* pointers
        let ptr = LLVMBuildStructGEP2(
            NonNull::from(llbuilder).as_ptr(),
            NonNull::from(self.ty).as_ptr(),
            NonNull::from(ptr).as_ptr(),
            field,
            UNNAMED,
        );
        let zero = cx.const_int(0);
        // Get entry index
        let entry = if reactive {
            // For reactive Jacobian get index of reactive entry
            self.jacobian[entry].react_off.unwrap_unchecked().into()
        } else {
            // For resistive Jacobian the u32 value within MatrixEntryId is the index
            entry.into()
        };
        // Convert to LLVM u32
        let entry = cx.const_unsigned_int(entry);
        // Prepare type of Jacobian entry pointers array
        let ty = if reactive { self.jacobian_ptr_react } else { self.jacobian_ptr };
        // Create pointer to array entry with index entry
        let zero_val = zero as *const llvm_sys::LLVMValue as *mut _;
        let entry_val = entry as *const llvm_sys::LLVMValue as *mut _;
        let mut gep_indices: [llvm_sys::prelude::LLVMValueRef; 2] = [zero_val, entry_val];
        let gep_ptr = gep_indices.as_mut_ptr();

        let ptr = LLVMBuildGEP2(
            NonNull::from(llbuilder).as_ptr(),
            NonNull::from(ty).as_ptr(),
            ptr,
            gep_ptr,
            2,
            UNNAMED,
        );
        // Load value from destination pointed to by ptr (get pointer to Jacobian entry destination)
        let mut dst = LLVMBuildLoad2(
            NonNull::from(llbuilder).as_ptr(),
            NonNull::from(cx.ty_ptr()).as_ptr(),
            ptr,
            UNNAMED,
        );
        // Add offset to destination
        if has_offset {
            let offset_val = offset as *const llvm_sys::LLVMValue as *mut _;
            let mut gep_indices: [llvm_sys::prelude::LLVMValueRef; 1] = [offset_val];
            let gep_ptr = gep_indices.as_mut_ptr();

            dst = LLVMBuildGEP2(
                NonNull::from(llbuilder).as_ptr(),
                NonNull::from(cx.ty_double()).as_ptr(),
                dst,
                gep_ptr,
                1,
                UNNAMED,
            );
        }
        // Load value from where the Jacobian entry should be added (pointed to by dst)
        let old = LLVMBuildLoad2(
            NonNull::from(llbuilder).as_ptr(),
            NonNull::from(cx.ty_double()).as_ptr(),
            dst,
            UNNAMED,
        );
        // Add value to old
        let val = LLVMBuildFAdd(
            NonNull::from(llbuilder).as_ptr(),
            old,
            NonNull::from(val).as_ptr(),
            UNNAMED,
        );
        // Set fast math flags on result
        let fast_math_flags: c_uint = llvm_sys::LLVMFastMathAll;
        llvm_sys::core::LLVMSetFastMathFlags(val, fast_math_flags);
        // Store value where dst pointer points to
        LLVMBuildStore(NonNull::from(llbuilder).as_ptr(), val, dst);
    }

    // Writes Jacobian contribution to corresponding slot in array of doubles
    pub unsafe fn write_jacobian_contrib(
        &self,
        cx: &CodegenCx<'_, 'll>,
        entry: u32,
        ty: &'ll llvm_sys::LLVMType,
        ptr: &'ll llvm_sys::LLVMValue,
        llbuilder: &llvm_sys::LLVMBuilder,
        val: &'ll llvm_sys::LLVMValue,
    ) {
        let zero = cx.const_int(0);

        // Convert to LLVM u32
        let entry = cx.const_unsigned_int(entry);
        // Create pointer to array entry with index entry
        let zero_val = zero as *const llvm_sys::LLVMValue as *mut _;
        let entry_val = entry as *const llvm_sys::LLVMValue as *mut _;
        let mut gep_indices: [llvm_sys::prelude::LLVMValueRef; 2] = [zero_val, entry_val];
        let gep_ptr = gep_indices.as_mut_ptr();

        let ptr = LLVMBuildGEP2(
            NonNull::from(llbuilder).as_ptr(),
            NonNull::from(ty).as_ptr(),
            NonNull::from(ptr).as_ptr(),
            gep_ptr,
            2,
            UNNAMED,
        );

        // Store value where dst pointer points to
        LLVMBuildStore(NonNull::from(llbuilder).as_ptr(), NonNull::from(val).as_ptr(), ptr);
    }

    pub fn const_slot_elem(&self, slot: ConstSlot) -> u32 {
        NUM_CONST_FIELDS
            + self.params.len() as u32
            + self.cache_slots.len() as u32
            + self.eval_outputs.len() as u32
            + u32::from(slot)
    }

    /// Constants section slot holding the given constant value
    pub fn const_slot(&self, val: Const) -> Option<ConstSlot> {
        match val {
            Const::Float(val) => self.consts.index(&val.bits()),
            _ => None,
        }
    }

    // Stores all constants in the constants section of the instance data
    pub unsafe fn store_consts(
        &self,
        cx: &CodegenCx<'_, 'll>,
        ptr: &'ll llvm_sys::LLVMValue,
        llbuilder: &llvm_sys::LLVMBuilder,
    ) {
        for (slot, &bits) in self.consts.iter_enumerated() {
            let dst = LLVMBuildStructGEP2(
                NonNull::from(llbuilder).as_ptr(),
                NonNull::from(self.ty).as_ptr(),
                NonNull::from(ptr).as_ptr(),
                self.const_slot_elem(slot),
                UNNAMED,
            );
            let val = cx.const_real(f64::from_bits(bits));
            LLVMBuildStore(NonNull::from(llbuilder).as_ptr(), NonNull::from(val).as_ptr(), dst);
        }
    }

    /// Stores the empty string in every string output variable that an evaluation stores
    /// ([`EvalOutput::Calculated`]) and whose place holds a null pointer. The data of an
    /// instance start as zeros, and a simulator may read an output variable before the
    /// first evaluation, or after one that ran `$fatal` and stored nothing: after a
    /// set-up of instance data that the simulator gave zeroed, no string output variable
    /// is a null pointer. A later set-up finds the text of the last evaluation and
    /// leaves it, as it leaves a real or an integer output variable.
    ///
    /// The value of a declaration (`string t = "init";`) is not stored here: it shows
    /// from the first evaluation on, as that of a real does.
    ///
    /// An evaluation can still store a null pointer: for a text that the set-up computes
    /// where the set-up ran `$fatal`, and with `-s` for a text that the instance keeps
    /// where its first set-up did not ask for a new hidden state.
    pub unsafe fn store_empty_strings(
        &self,
        cx: &CodegenCx<'_, 'll>,
        ptr: &'ll llvm_sys::LLVMValue,
        llbuilder: &llvm_sys::LLVMBuilder,
    ) {
        let builder_ptr = NonNull::from(llbuilder).as_ptr();
        let ty_ptr = NonNull::from(cx.ty_ptr()).as_ptr();
        let null = NonNull::from(cx.const_null_ptr()).as_ptr();
        for output in self.opvars.values() {
            let EvalOutput::Calculated(slot) = *output else { continue };
            if !std::ptr::eq(*self.eval_outputs.get_index(slot).unwrap().1, cx.ty_ptr()) {
                continue;
            }
            let (dst, _) = self.eval_output_slot_ptr(llbuilder, ptr, slot);
            let dst = NonNull::from(dst).as_ptr();
            let empty = NonNull::from(cx.const_str_uninterned("")).as_ptr();
            let old = LLVMBuildLoad2(builder_ptr, ty_ptr, dst, UNNAMED);
            let eq = LLVMIntPredicate::LLVMIntEQ;
            let is_null = LLVMBuildICmp(builder_ptr, eq, old, null, UNNAMED);
            let text = LLVMBuildSelect(builder_ptr, is_null, empty, old, UNNAMED);
            LLVMBuildStore(builder_ptr, text, dst);
        }
    }

    /// Struct element of the accepted (`pending == false`) or the pending
    /// (`pending == true`) slot of the `pos`-th hidden state
    pub fn hidden_state_elem(&self, pos: u32, pending: bool) -> u32 {
        let num = self.hidden_state.len() as u32;
        NUM_CONST_FIELDS
            + self.params.len() as u32
            + self.cache_slots.len() as u32
            + self.eval_outputs.len() as u32
            + self.consts.len() as u32
            + if pending { num } else { 0 }
            + pos
    }

    pub fn hidden_state_loc(
        &self,
        cx: &CodegenCx<'_, 'll>,
        key: HiddenStateKey,
        pending: bool,
        ptr: &'ll llvm_sys::LLVMValue,
    ) -> MemLoc<'ll> {
        let (pos, _, &ty) = self.hidden_state.get_full(&key).unwrap();
        MemLoc::struct_gep(ptr, self.ty, ty, self.hidden_state_elem(pos as u32, pending), cx)
    }

    pub fn hidden_state_ptr(
        &self,
        llbuilder: &llvm_sys::LLVMBuilder,
        key: HiddenStateKey,
        pending: bool,
        ptr: &'ll llvm_sys::LLVMValue,
    ) -> (&'ll llvm_sys::LLVMValue, &'ll llvm_sys::LLVMType) {
        let (pos, _, &ty) = self.hidden_state.get_full(&key).unwrap();
        let ptr = unsafe {
            &*LLVMBuildStructGEP2(
                NonNull::from(llbuilder).as_ptr(),
                NonNull::from(self.ty).as_ptr(),
                NonNull::from(ptr).as_ptr(),
                self.hidden_state_elem(pos as u32, pending),
                UNNAMED,
            )
        };
        (ptr, ty)
    }

    /// Stores the final value of every hidden state in its pending slot
    pub unsafe fn store_hidden_state(
        &self,
        module: &OsdiModule,
        ptr: &'ll llvm_sys::LLVMValue,
        builder: &mir_llvm::Builder<'_, '_, 'll>,
    ) {
        for &key in self.hidden_state.keys() {
            let val = module.intern.outputs[&key.output()].unwrap_unchecked();
            let val = builder.values[val].get(builder);
            let (ptr, _) = self.hidden_state_ptr(builder.llbuilder, key, true, ptr);
            builder.store(ptr, val)
        }
    }

    /// Struct element of the `slot`-th entry of [`TRANSITION_SLOTS`] of the `i`-th
    /// `transition()` call site
    pub fn transition_elem(&self, i: u32, slot: usize) -> u32 {
        self.hidden_state_elem(0, false)
            + 2 * self.hidden_state.len() as u32
            + i * TRANSITION_SLOTS.len() as u32
            + slot as u32
    }

    pub fn transition_ptr(
        &self,
        llbuilder: &llvm_sys::LLVMBuilder,
        i: u32,
        slot: usize,
        ptr: &'ll llvm_sys::LLVMValue,
    ) -> &'ll llvm_sys::LLVMValue {
        unsafe {
            &*LLVMBuildStructGEP2(
                NonNull::from(llbuilder).as_ptr(),
                NonNull::from(self.ty).as_ptr(),
                NonNull::from(ptr).as_ptr(),
                self.transition_elem(i, slot),
                UNNAMED,
            )
        }
    }

    /// Location of the output slot (written by the simulator) of the `i`-th
    /// `transition()` call site
    pub fn transition_output_loc(
        &self,
        cx: &CodegenCx<'_, 'll>,
        i: u32,
        ptr: &'ll llvm_sys::LLVMValue,
    ) -> MemLoc<'ll> {
        let elem = self.transition_elem(i, TRANSITION_SLOTS.len() - 1);
        MemLoc::struct_gep(ptr, self.ty, cx.ty_double(), elem, cx)
    }

    /// Stores the slots of every `transition()` call site written by eval
    pub unsafe fn store_transitions(
        &self,
        module: &OsdiModule,
        ptr: &'ll llvm_sys::LLVMValue,
        builder: &mir_llvm::Builder<'_, '_, 'll>,
    ) {
        for i in 0..self.num_transitions {
            for (pos, slot) in TRANSITION_SLOTS.iter().enumerate() {
                let Some(slot) = *slot else { continue };
                let val = module.intern.outputs[&PlaceKind::Transition(i, slot)].unwrap_unchecked();
                let val = builder.values[val].get(builder);
                builder.store(self.transition_ptr(builder.llbuilder, i, pos, ptr), val)
            }
        }
    }

    /// Byte offsets of the [`TRANSITION_SLOTS`] of the `i`-th `transition()` call site
    pub fn transition_offsets(
        &self,
        i: u32,
        target_data: &LLVMTargetDataRef,
    ) -> [u32; TRANSITION_SLOTS.len()] {
        std::array::from_fn(|slot| unsafe {
            LLVMOffsetOfElement(
                *target_data,
                NonNull::from(self.ty).as_ptr(),
                self.transition_elem(i, slot),
            ) as u32
        })
    }

    /// Pointer to the discontinuity slot, `None` if the module has none
    pub fn discontinuity_ptr(
        &self,
        llbuilder: &llvm_sys::LLVMBuilder,
        ptr: &'ll llvm_sys::LLVMValue,
    ) -> Option<&'ll llvm_sys::LLVMValue> {
        self.discontinuity.then(|| unsafe {
            &*LLVMBuildStructGEP2(
                NonNull::from(llbuilder).as_ptr(),
                NonNull::from(self.ty).as_ptr(),
                NonNull::from(ptr).as_ptr(),
                self.transition_elem(self.num_transitions, 0),
                UNNAMED,
            )
        })
    }

    /// Byte offset of the discontinuity slot, `u32::MAX` if the module has none
    pub fn discontinuity_offset(&self, target_data: &LLVMTargetDataRef) -> u32 {
        if !self.discontinuity {
            return u32::MAX;
        }
        unsafe {
            LLVMOffsetOfElement(
                *target_data,
                NonNull::from(self.ty).as_ptr(),
                self.transition_elem(self.num_transitions, 0),
            ) as u32
        }
    }

    /// Struct element of the first argument slot of the `i`-th event
    /// (`i == events.len()`: the first trigger slot)
    fn event_args_elem(&self, i: u32) -> u32 {
        let num_args: usize =
            self.events[..i as usize].iter().map(|event| event.kind.num_args()).sum();
        self.transition_elem(self.num_transitions, 0)
            + u32::from(self.discontinuity)
            + num_args as u32
    }

    /// Struct element of the trigger slot of the `i`-th event
    fn event_trigger_elem(&self, i: u32) -> u32 {
        self.event_args_elem(self.events.len() as u32) + i
    }

    /// Location of the trigger (written by the simulator) of the event with the
    /// number `site` ([`EventSite::site`])
    pub fn event_trigger_loc(
        &self,
        cx: &CodegenCx<'_, 'll>,
        site: u32,
        ptr: &'ll llvm_sys::LLVMValue,
    ) -> MemLoc<'ll> {
        // only the statement of an event control that can be reached reads a trigger
        let i = self
            .events
            .iter()
            .position(|event| event.site == site)
            .expect("the trigger of an event that is not in the events table is read");
        MemLoc::struct_gep(ptr, self.ty, cx.ty_int(), self.event_trigger_elem(i as u32), cx)
    }

    /// Pointers to the two slots that tell whether the simulator calls `accept()`:
    /// the latest time of an evaluation and the number of new times since the last
    /// `accept()`. `None` if the module does not need them.
    pub fn accept_watch_ptrs(
        &self,
        llbuilder: &llvm_sys::LLVMBuilder,
        ptr: &'ll llvm_sys::LLVMValue,
    ) -> Option<[&'ll llvm_sys::LLVMValue; 2]> {
        let first = self.event_trigger_elem(self.events.len() as u32);
        self.accept_watch.then(|| {
            [first, first + 1].map(|elem| unsafe {
                &*LLVMBuildStructGEP2(
                    NonNull::from(llbuilder).as_ptr(),
                    NonNull::from(self.ty).as_ptr(),
                    NonNull::from(ptr).as_ptr(),
                    elem,
                    UNNAMED,
                )
            })
        })
    }

    /// Pointer to what the instance keeps for the call `site` of `$table_model`: the
    /// first of its doubles, which is zero while the samples are not captured
    pub fn table_ptr(
        &self,
        llbuilder: &llvm_sys::LLVMBuilder,
        ptr: &'ll llvm_sys::LLVMValue,
        site: u32,
    ) -> &'ll llvm_sys::LLVMValue {
        let first =
            self.event_trigger_elem(self.events.len() as u32) + 2 * u32::from(self.accept_watch);
        unsafe {
            &*LLVMBuildStructGEP2(
                NonNull::from(llbuilder).as_ptr(),
                NonNull::from(self.ty).as_ptr(),
                NonNull::from(ptr).as_ptr(),
                first + site,
                UNNAMED,
            )
        }
    }

    /// Stores the arguments of every event for the simulator: those of the event
    /// function of a monitored event, `raised` of a named event
    pub unsafe fn store_event_args(
        &self,
        module: &OsdiModule,
        ptr: &'ll llvm_sys::LLVMValue,
        builder: &mir_llvm::Builder<'_, '_, 'll>,
    ) {
        let llbuilder: &llvm_sys::LLVMBuilder = builder.llbuilder;
        for (i, event) in self.events.iter().enumerate() {
            let first = self.event_args_elem(i as u32);
            for arg in 0..event.kind.num_args() as u32 {
                let place = match event.kind {
                    EventKind::Monitored(_) => PlaceKind::EventArg(event.site, arg),
                    EventKind::Named(event) => PlaceKind::EventRaised(event),
                };
                let val = module.intern.outputs[&place].unwrap_unchecked();
                let val = builder.values[val].get(builder);
                let ptr = &*LLVMBuildStructGEP2(
                    NonNull::from(llbuilder).as_ptr(),
                    NonNull::from(self.ty).as_ptr(),
                    NonNull::from(ptr).as_ptr(),
                    first + arg,
                    UNNAMED,
                );
                builder.store(ptr, val)
            }
        }
    }

    /// Byte offsets of the first argument slot and of the trigger slot of the
    /// `i`-th event
    pub fn event_offsets(&self, i: u32, target_data: &LLVMTargetDataRef) -> (u32, u32) {
        let offset = |elem| unsafe {
            LLVMOffsetOfElement(*target_data, NonNull::from(self.ty).as_ptr(), elem) as u32
        };
        (offset(self.event_args_elem(i)), offset(self.event_trigger_elem(i)))
    }

    /// Byte offset of the accepted (`pending == false`) or the pending
    /// (`pending == true`) slot of the hidden state `key`
    pub fn hidden_state_offset(
        &self,
        key: HiddenStateKey,
        pending: bool,
        target_data: &LLVMTargetDataRef,
    ) -> u32 {
        let pos = self.hidden_state.get_index_of(&key).unwrap() as u32;
        unsafe {
            LLVMOffsetOfElement(
                *target_data,
                NonNull::from(self.ty).as_ptr(),
                self.hidden_state_elem(pos, pending),
            ) as u32
        }
    }

    pub fn cache_slot_elem(&self, slot: CacheSlot) -> u32 {
        NUM_CONST_FIELDS + self.params.len() as u32 + u32::from(slot)
    }

    fn cache_slot_ptr(
        &self,
        llbuilder: &llvm_sys::LLVMBuilder,
        slot: CacheSlot,
        ptr: &'ll llvm_sys::LLVMValue,
    ) -> (&'ll llvm_sys::LLVMValue, &'ll llvm_sys::LLVMType) {
        let elem = self.cache_slot_elem(slot);
        let ptr = unsafe {
            &*LLVMBuildStructGEP2(
                NonNull::from(llbuilder).as_ptr(),
                NonNull::from(self.ty).as_ptr(),
                NonNull::from(ptr).as_ptr(),
                elem,
                UNNAMED,
            )
        };
        let ty = self.cache_slots[slot];
        (ptr, ty)
    }

    pub unsafe fn load_cache_slot(
        &self,
        module: &OsdiModule,
        llbuilder: &llvm_sys::LLVMBuilder,
        slot: CacheSlot,
        ptr: &'ll llvm_sys::LLVMValue,
    ) -> &'ll llvm_sys::LLVMValue {
        let (ptr, ty) = self.cache_slot_ptr(llbuilder, slot, ptr);
        let mut val = &*LLVMBuildLoad2(
            NonNull::from(llbuilder).as_ptr(),
            NonNull::from(ty).as_ptr(),
            NonNull::from(ptr).as_ptr(),
            UNNAMED,
        );

        if module.init.cache_slots[slot] == hir::Type::Bool {
            val = &*LLVMBuildICmp(
                NonNull::from(llbuilder).as_ptr(),
                LLVMIntPredicate::LLVMIntNE,
                NonNull::from(val).as_ptr(),
                LLVMConstInt(NonNull::from(ty).as_ptr(), 0, 0),
                UNNAMED,
            );
        }

        val
    }

    pub unsafe fn store_cache_slot(
        &self,
        module: &OsdiModule,
        llbuilder: &llvm_sys::LLVMBuilder,
        slot: CacheSlot,
        ptr: &'ll llvm_sys::LLVMValue,
        mut val: &'ll llvm_sys::LLVMValue,
    ) {
        let (ptr, ty) = self.cache_slot_ptr(llbuilder, slot, ptr);
        if module.init.cache_slots[slot] == hir::Type::Bool {
            val = &*LLVMBuildIntCast2(
                NonNull::from(llbuilder).as_ptr(),
                NonNull::from(val).as_ptr(),
                NonNull::from(ty).as_ptr(),
                0,
                UNNAMED,
            );
        }
        LLVMBuildStore(
            NonNull::from(llbuilder).as_ptr(),
            NonNull::from(val).as_ptr(),
            NonNull::from(ptr).as_ptr(),
        );
    }
    pub unsafe fn store_is_collapsible(
        &self,
        cx: &CodegenCx<'_, 'll>,
        llbuilder: &llvm_sys::LLVMBuilder,
        ptr: &'ll llvm_sys::LLVMValue,
        idx: &'ll llvm_sys::LLVMValue,
    ) {
        let builder_ptr = NonNull::from(llbuilder).as_ptr();
        let ty_ptr = NonNull::from(self.ty).as_ptr();
        let instance = ptr;

        // Create GEP for the struct field
        let mut ptr = LLVMBuildStructGEP2(
            builder_ptr,
            ty_ptr,
            NonNull::from(ptr).as_ptr(),
            COLLAPSED,
            UNNAMED,
        );

        // Stable storage for GEP indices
        let idx_0: llvm_sys::prelude::LLVMValueRef =
            cx.const_unsigned_int(0) as *const llvm_sys::LLVMValue as *mut _;
        let idx_1: llvm_sys::prelude::LLVMValueRef = idx as *const llvm_sys::LLVMValue as *mut _;

        // Pointers array for GEP indices
        let mut gep_indices: [llvm_sys::prelude::LLVMValueRef; 2] = [idx_0, idx_1];
        let gep_ptr = gep_indices.as_mut_ptr();

        // Apply GEP2 for collapsed field
        ptr = LLVMBuildGEP2(
            builder_ptr,
            NonNull::from(self.collapsed).as_ptr(),
            ptr,
            gep_ptr,
            2,
            UNNAMED,
        );

        // Final store operation
        LLVMBuildStore(builder_ptr, NonNull::from(cx.const_c_bool(true)).as_ptr(), ptr);

        // and the word of the set-up, where the pair is one of those that have a word
        let (c_bool, eq) = (NonNull::from(cx.ty_c_bool()).as_ptr(), LLVMIntPredicate::LLVMIntEQ);
        for &pair in &self.one_node {
            let word = self.one_node_ptr(llbuilder, instance, pair);
            let pair = cx.const_unsigned_int(pair.into()) as *const llvm_sys::LLVMValue as *mut _;
            let is_pair = LLVMBuildICmp(builder_ptr, eq, idx_1, pair, UNNAMED);
            let before = LLVMBuildLoad2(builder_ptr, c_bool, word, UNNAMED);
            let marked = NonNull::from(cx.const_c_bool(true)).as_ptr();
            let now = LLVMBuildSelect(builder_ptr, is_pair, marked, before, UNNAMED);
            LLVMBuildStore(builder_ptr, now, word);
        }
    }

    /// Pointer to the word of the set-up for the pair of nets `pair`
    /// ([`one_node`](Self::one_node))
    pub unsafe fn one_node_ptr(
        &self,
        llbuilder: &llvm_sys::LLVMBuilder,
        ptr: &'ll llvm_sys::LLVMValue,
        pair: CollapsePair,
    ) -> llvm_sys::prelude::LLVMValueRef {
        let word = self.one_node.iter().position(|it| *it == pair).expect("the pair has a word");
        let elem = self.event_trigger_elem(self.events.len() as u32)
            + 2 * u32::from(self.accept_watch)
            + (self.tables.len() + word) as u32;
        let (ty, ptr) = (NonNull::from(self.ty).as_ptr(), NonNull::from(ptr).as_ptr());
        LLVMBuildStructGEP2(NonNull::from(llbuilder).as_ptr(), ty, ptr, elem, UNNAMED)
    }

    /// Whether the last call of the set-up of the instance has marked the pair of nets
    /// `pair`: the word of the set-up for it
    pub unsafe fn is_one_node(
        &self,
        cx: &CodegenCx<'_, 'll>,
        llbuilder: &llvm_sys::LLVMBuilder,
        ptr: &'ll llvm_sys::LLVMValue,
        pair: CollapsePair,
    ) -> &'ll llvm_sys::LLVMValue {
        let builder_ptr = NonNull::from(llbuilder).as_ptr();
        let mark = self.one_node_ptr(llbuilder, ptr, pair);
        let c_bool = NonNull::from(cx.ty_c_bool()).as_ptr();
        let is_marked = LLVMBuildLoad2(builder_ptr, c_bool, mark, UNNAMED);
        let unmarked = LLVMConstInt(c_bool, 0, 0);
        &*LLVMBuildICmp(builder_ptr, LLVMIntPredicate::LLVMIntNE, is_marked, unmarked, UNNAMED)
    }

    pub unsafe fn temperature_loc(
        &self,
        cx: &CodegenCx<'_, 'll>,
        ptr: &'ll llvm_sys::LLVMValue,
    ) -> MemLoc<'ll> {
        MemLoc::struct_gep(ptr, self.ty, cx.ty_double(), TEMPERATURE, cx)
    }

    pub unsafe fn store_temperature(
        &self,
        builder: &mut mir_llvm::Builder<'_, '_, 'll>,
        ptr: &'ll llvm_sys::LLVMValue,
        val: &'ll llvm_sys::LLVMValue,
    ) {
        let ptr = builder.struct_gep(self.ty, ptr, TEMPERATURE);
        builder.store(ptr, val)
    }

    pub unsafe fn load_connected_ports(
        &self,
        builder: &mut mir_llvm::Builder<'_, '_, 'll>,
        ptr: &'ll llvm_sys::LLVMValue,
    ) -> &'ll llvm_sys::LLVMValue {
        let ptr = builder.struct_gep(self.ty, ptr, CONNECTED);
        builder.load(builder.cx.ty_int(), ptr)
    }

    pub unsafe fn store_connected_ports(
        &self,
        builder: &mut mir_llvm::Builder<'_, '_, 'll>,
        ptr: &'ll llvm_sys::LLVMValue,
        val: &'ll llvm_sys::LLVMValue,
    ) {
        /*let builder_mut: &mut _ = unsafe {
            &mut *(builder as *const _ as *mut mir_llvm::Builder<'_, '_, 'll>)
        };*/
        let ptr = builder.struct_gep(self.ty, ptr, CONNECTED);
        builder.store(ptr, val)
    }
}

impl<'ll> OsdiCompilationUnit<'_, '_, 'll> {
    pub unsafe fn load_eval_output(
        &self,
        output: EvalOutput,
        inst_ptr: &'ll llvm_sys::LLVMValue,
        model_ptr: &'ll llvm_sys::LLVMValue,
        llbuilder: &llvm_sys::LLVMBuilder,
    ) -> &'ll llvm_sys::LLVMValue {
        let OsdiCompilationUnit { inst_data, model_data, cx, module, .. } = self;
        let (ptr, ty) = match output {
            EvalOutput::Calculated(slot) => {
                inst_data.eval_output_slot_ptr(llbuilder, inst_ptr, slot)
            }
            EvalOutput::Const(val, _) => {
                return cx.const_val(&val);
            }
            EvalOutput::Param(param) => {
                let intern = &module.intern;
                let (kind, _) = intern.params.get_index(param).unwrap();
                match *kind {
                    ParamKind::Param(param) => inst_data
                        .param_ptr(OsdiInstanceParam::User(param), inst_ptr, llbuilder)
                        .unwrap_or_else(|| {
                            model_data.param_ptr(param, model_ptr, llbuilder).unwrap()
                        }),
                    ParamKind::Temperature => (
                        &*LLVMBuildStructGEP2(
                            NonNull::from(llbuilder).as_ptr(),
                            NonNull::from(inst_data.ty).as_ptr(),
                            NonNull::from(inst_ptr).as_ptr(),
                            TEMPERATURE,
                            UNNAMED,
                        ),
                        cx.ty_double(),
                    ),
                    ParamKind::ParamSysFun(func) => inst_data
                        .param_ptr(OsdiInstanceParam::Builtin(func), inst_ptr, llbuilder)
                        .unwrap(),

                    ParamKind::HiddenState(var) => {
                        inst_data.hidden_state_ptr(llbuilder, var, false, inst_ptr)
                    }

                    ParamKind::Voltage { .. }
                    | ParamKind::Current(_)
                    | ParamKind::PortConnected { .. }
                    | ParamKind::ParamGiven { .. }
                    | ParamKind::Abstime
                    | ParamKind::TimeStep
                    | ParamKind::EnableIntegration
                    | ParamKind::EnableLim
                    | ParamKind::InitialStep
                    | ParamKind::FinalStep
                    | ParamKind::PrevState(_)
                    | ParamKind::NewState(_)
                    | ParamKind::TransitionOutput(_)
                    | ParamKind::EventTrigger(_)
                    | ParamKind::ImplicitUnknown(_)
                    | ParamKind::OneNode { .. } => unreachable!(),
                }
            }
            EvalOutput::Cache(slot) => inst_data.cache_slot_ptr(llbuilder, slot, inst_ptr),
        };

        &*LLVMBuildLoad2(
            NonNull::from(llbuilder).as_ptr(),
            NonNull::from(ty).as_ptr(),
            NonNull::from(ptr).as_ptr(),
            UNNAMED,
        )
    }

    pub unsafe fn load_jacobian_entry(
        &self,
        entry: MatrixEntryId,
        inst_ptr: &'ll llvm_sys::LLVMValue,
        model_ptr: &'ll llvm_sys::LLVMValue,
        llbuilder: &llvm_sys::LLVMBuilder,
        reactive: bool,
    ) -> Option<&'ll llvm_sys::LLVMValue> {
        let entry = &self.inst_data.jacobian[entry];
        let entry = if reactive { entry.react } else { entry.resist };
        let val = self.load_eval_output(entry?, inst_ptr, model_ptr, llbuilder);
        Some(val)
    }

    pub unsafe fn nth_opvar_ptr(
        &self,
        pos: u32,
        inst_ptr: &'ll llvm_sys::LLVMValue,
        model_ptr: &'ll llvm_sys::LLVMValue,
        llbuilder: &llvm_sys::LLVMBuilder,
    ) -> (&'ll llvm_sys::LLVMValue, &'ll llvm_sys::LLVMType) {
        let OsdiCompilationUnit { inst_data, model_data, cx, module, .. } = self;
        match *inst_data.opvars.get_index(pos as usize).unwrap().1 {
            EvalOutput::Calculated(slot) => {
                inst_data.eval_output_slot_ptr(llbuilder, inst_ptr, slot)
            }
            EvalOutput::Const(val, slot) => {
                let (ptr, ty) = inst_data.eval_output_slot_ptr(llbuilder, inst_ptr, slot.unwrap());
                LLVMBuildStore(
                    NonNull::from(llbuilder).as_ptr(),
                    NonNull::from(cx.const_val(&val)).as_ptr(),
                    NonNull::from(ptr).as_ptr(),
                );
                (ptr, ty)
            }
            EvalOutput::Param(param) => {
                let intern = &module.intern;
                let (kind, _) = intern.params.get_index(param).unwrap();
                match *kind {
                    ParamKind::Param(param) => inst_data
                        .param_ptr(OsdiInstanceParam::User(param), inst_ptr, llbuilder)
                        .unwrap_or_else(|| {
                            model_data.param_ptr(param, model_ptr, llbuilder).unwrap()
                        }),
                    ParamKind::Temperature => (
                        &*LLVMBuildStructGEP2(
                            NonNull::from(llbuilder).as_ptr(),
                            NonNull::from(inst_data.ty).as_ptr(),
                            NonNull::from(inst_ptr).as_ptr(),
                            TEMPERATURE,
                            UNNAMED,
                        ),
                        cx.ty_double(),
                    ),
                    ParamKind::ParamSysFun(func) => inst_data
                        .param_ptr(OsdiInstanceParam::Builtin(func), inst_ptr, llbuilder)
                        .unwrap(),

                    ParamKind::HiddenState(var) => {
                        inst_data.hidden_state_ptr(llbuilder, var, false, inst_ptr)
                    }

                    ParamKind::Voltage { .. }
                    | ParamKind::Current(_)
                    | ParamKind::PortConnected { .. }
                    | ParamKind::ParamGiven { .. }
                    | ParamKind::EnableIntegration { .. }
                    | ParamKind::Abstime
                    | ParamKind::TimeStep
                    | ParamKind::EnableLim
                    | ParamKind::InitialStep
                    | ParamKind::FinalStep
                    | ParamKind::PrevState(_)
                    | ParamKind::NewState(_)
                    | ParamKind::TransitionOutput(_)
                    | ParamKind::EventTrigger(_)
                    | ParamKind::ImplicitUnknown(_)
                    | ParamKind::OneNode { .. } => unreachable!(),
                }
            }
            EvalOutput::Cache(slot) => inst_data.cache_slot_ptr(llbuilder, slot, inst_ptr),
        }
    }
}
