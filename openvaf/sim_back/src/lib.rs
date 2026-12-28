use bitset::BitSet;
use hir::{BranchWrite, CompilationDB, Node, Parameter};
use hir_lower::fmt::DisplayKind;
use hir_lower::{
    CallBackKind, CallTooDeep, CurrentKind, HiddenStateKey, HirInterner, ImplicitEquation,
    ParamKind, PlaceKind, RetFlag, TransitionSlot,
};
use lasso::Rodeo;
use mir::builder::InstBuilder;
use mir::cursor::{Cursor, FuncCursor};
use mir::{Block, ControlFlowGraph, Function, Inst, InstructionData, Opcode};
use mir_opt::{simplify_cfg, sparse_conditional_constant_propagation};
pub use module_info::{collect_modules, ModuleInfo};
use stdx::impl_debug_display;
// `print!` and `println!` of stdx, not those of the standard library: a dump that cannot be
// written is no panic
use stdx::{print, println};

use typed_index_collections::TiVec;

use crate::context::{Context, OptimiziationStage};
use crate::dae::{DaeSystem, MatrixEntryId};
use crate::init::Initialization;
pub use crate::jacobian_const::JacobianConstness;
use crate::node_collapse::NodeCollapse;
use crate::topology::Topology;

mod context;
pub mod dae;
pub mod init;
mod jacobian_const;
mod module_info;
pub mod node_collapse;
mod noise;
mod port_flow;
mod topology;

mod util;

// #[cfg(test)]
// mod tests;

#[derive(PartialEq, Eq, Clone, Copy, Hash)]
pub enum SimUnknownKind {
    KirchoffLaw(Node),
    Current(CurrentKind),
    Implicit(ImplicitEquation),
}

impl_debug_display! {
    match SimUnknownKind{
        SimUnknownKind::KirchoffLaw(node) => "{node:?}";
        SimUnknownKind::Current(curr) => "br[{curr:?}]";
        SimUnknownKind::Implicit(node) => "{node}";
    }
}

pub struct CompiledModule<'a> {
    pub info: &'a ModuleInfo,
    pub dae_system: DaeSystem,
    /// Constness of the entries in `dae_system.jacobian`
    pub jacobian_constness: TiVec<MatrixEntryId, JacobianConstness>,
    pub eval: Function,
    pub intern: HirInterner,
    pub init: Initialization,
    pub model_param_setup: Function,
    pub model_param_intern: HirInterner,
    pub node_collapse: NodeCollapse,
    /// Values that must be kept between evaluations: detected variables and the
    /// state of `slew()`, `last_crossing()`, and `transition()` call sites (none
    /// of these unless compiled with full Verilog-A semantics), and the offset of
    /// each `idt(expr, ic, assert)` call site (in a compact model too)
    pub hidden_state: Vec<HiddenStateKey>,
    /// Compiled as a compact model (without full Verilog-A semantics, `-s`)
    pub compact: bool,
    /// Every evaluation of the module runs `$fatal`: the task stands on every way through
    /// the analog block. "$fatal shall generate a run-time fatal assertion error"
    /// (Verilog-AMS 2023, 9.7.3), so the module is compiled, and an instance of it ends
    /// the simulation with the text of the task. The compiler says so with a warning.
    pub always_fatal: bool,
}

pub fn print_module(
    pfx: &str,
    db: &CompilationDB,
    module: &ModuleInfo,
    dae_system: &DaeSystem,
    init: &Initialization,
) {
    let m = module.module;

    println!("{pfx}Module: {:?}", m.name(&db));
    println!("{pfx}Ports: {:?}", m.ports(&db));
    println!("{pfx}Internal nodes: {:?}", m.internal_nodes(&db));

    let dae_str = format!("{dae_system:#?}");
    println!("{pfx}{}", dae_str);
    println!("");

    println!("Cached values during instance setup");
    init.cached_vals.iter().for_each(|(val, slot)| {
        println!("  {:?} -> {:?}", val, slot);
    });
    init.cache_slots.iter_enumerated().for_each(|(slot, (cls, ty))| {
        println!("  {:?} -> {:?} {:?}", slot, cls, ty);
    });
}

pub fn print_intern(pfx: &str, db: &CompilationDB, intern: &HirInterner) {
    println!("{pfx}Parameters:");
    intern.params.iter().for_each(|(p, val)| {
        print!("{pfx}  {:?}", p);
        match p {
            ParamKind::Param(param) => {
                println!("{pfx} .. {:?} -> {:?}", param.name(db), val);
            }
            ParamKind::ParamGiven { param } => {
                println!("{pfx} .. {:?} -> {:?}", param.name(db), val);
            }
            ParamKind::Voltage { hi, lo } => {
                if lo.is_some() {
                    print!("{pfx} .. V({:?},{:?})", hi.name(db), lo.unwrap().name(db));
                } else {
                    print!("{pfx} .. V({:?})", hi.name(db));
                }
                println!(" -> {:?}", val);
            }
            ParamKind::Current(ck) => match ck {
                CurrentKind::Branch(br) => {
                    println!("{pfx} .. {:?} -> {:?}", br.name(db), val);
                }
                CurrentKind::Unnamed { hi, lo } => {
                    if lo.is_some() {
                        print!("{pfx} .. I({:?},{:?})", hi.name(db), lo.unwrap().name(db));
                    } else {
                        print!("{pfx} .. I({:?})", hi.name(db));
                    }
                    println!(" -> {:?}", val);
                }
                CurrentKind::Port(n) => {
                    println!("{pfx} .. {:?} -> {:?}", n.name(db), val);
                }
            },
            ParamKind::HiddenState(HiddenStateKey::Var(var)) => {
                println!("{pfx} .. {:?} -> {:?}", var.name(db), val);
            }
            // ParamKind::ImplicitUnknown
            ParamKind::PortConnected { port } => {
                println!("{pfx} .. {:?} -> {:?}", port.name(db), val);
            }
            _ => {
                println!("{pfx} -> {:?}", val);
            }
        }
    });
    println!("");

    println!("{pfx}Outputs:");
    intern.outputs.iter().for_each(|(p, val)| {
        if val.is_some() {
            println!("{pfx}  {:?} -> {:?}", p, val.unwrap());
        } else {
            println!("{pfx}  {:?} -> None", p);
        }
    });
    println!("");

    println!("{pfx}Tagged reads:");
    intern.tagged_reads.iter().for_each(|(val, var)| {
        println!("{pfx}  {:?} -> {:?}", val, var);
    });
    println!("");

    println!("{pfx}Implicit equations:");
    for (i, &iek) in intern.implicit_equations.iter().enumerate() {
        println!("{pfx}  {:?} : {:?}", i, iek);
    }
}

pub fn print_mir(literals: &Rodeo, func: &Function) {
    println!("{}", func.print(&literals));
}

/// The text of `--dump-hs`: the hidden state of a module, one line for each value
fn hidden_state_dump(
    db: &CompilationDB,
    module: &ModuleInfo,
    hidden_state: &[HiddenStateKey],
) -> String {
    let mut dump = format!("Hidden state of {}\n", module.module.name(db));
    for key in hidden_state {
        let line = match *key {
            HiddenStateKey::Var(var) => var.name(db).to_string(),
            HiddenStateKey::Slew(i) => format!("slew #{i}"),
            HiddenStateKey::LastCrossing(i, slot) => format!("last_crossing #{i} {slot:?}"),
            HiddenStateKey::Transition(i) => format!("transition #{i}"),
            HiddenStateKey::Random(i) => format!("random generator #{i}"),
            HiddenStateKey::IdtOffset(i) => format!("idt offset #{i}"),
        };
        dump.push_str(&format!("  {line}\n"));
    }
    dump
}

/// The analog block of a module has no end: a loop in it is never left, and every evaluation
/// of the module comes to that loop. The module is not compiled.
///
/// The lint `infinite_loop` finds such a loop in the source where its condition is a number
/// (`while (1)`), with the place of the loop. This is found in the control flow graph, with
/// what the constant propagation knows: a condition like `1 == 1`, or a variable that is 1
/// wherever the loop is reached.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NeverEnds;

/// Why a module whose source has no error is not compiled
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NotCompiled {
    /// See [`NeverEnds`]
    NeverEnds,
    /// The range of this parameter, or the value of this local parameter, calls an analog
    /// function that runs `$fatal` whatever the parameters are: no value of the parameter
    /// could pass, and the set-up would end there, so the module is not compiled. None of
    /// these: a default value that always runs `$fatal`, which makes a parameter that has
    /// to be given, and a `$fatal` under a condition that a parameter decides. They end
    /// the set-up of the model or of the instance that reaches them.
    AlwaysFatal(Parameter),
    /// Nothing leads to the end of the value or the range of this parameter, and a part of
    /// it leads to no `$fatal` either: a loop of an analog function that it calls is never
    /// left, whatever the parameters are. A `$fatal` beside the loop, which a parameter
    /// decides, does not make it one of [`Self::AlwaysFatal`].
    ParamNeverEnds(Parameter),
    /// With full Verilog-A semantics: the value that a variable which is kept from one
    /// evaluation to the next has after the initialisation (its first value and the
    /// analog initial blocks), or the seed of a random number generator
    /// ([`PlaceKind::HiddenStateInit`], [`PlaceKind::RandomInit`]), is not known where the
    /// instance is set up: it depends on the operating point. The set-up, which gives the
    /// hidden state its initial values, cannot work it out. What leads here passes the
    /// validation: the time as the first value of the variable (`real x = $abstime;`; the
    /// syntax of the standard is "real_identifier = constant_expression", Verilog-AMS
    /// 2023, A.2.2.1, and the time is no constant expression), `analysis()` or `$abstime`
    /// in an analog function that an analog initial block calls, and `$abstime` in one
    /// that a first value calls. Without `-s` these are compiled: nothing is kept, and
    /// every evaluation works the value out.
    NoInitialValue(PlaceKind),
    /// A call of an analog function stands more than [`hir_lower::MAX_CALL_DEPTH`]
    /// levels deep, counted through the functions that call it: the lowering ended there.
    CallTooDeep(CallTooDeep),
}

impl From<CallTooDeep> for NotCompiled {
    fn from(call: CallTooDeep) -> NotCompiled {
        NotCompiled::CallTooDeep(call)
    }
}

impl From<NeverEnds> for NotCompiled {
    fn from(NeverEnds: NeverEnds) -> NotCompiled {
        NotCompiled::NeverEnds
    }
}

/// Removes the blocks that no path from the first block leads to, with what they give to
/// the phis of the other blocks. The last block stays: the end of the function.
fn remove_unreached_blocks(func: &mut Function, cfg: &mut ControlFlowGraph) {
    cfg.compute(func);
    let mut reached = BitSet::new_empty(func.layout.num_blocks());
    for bb in cfg.postorder(func) {
        reached.insert(bb);
    }
    let last = func.layout.last_block();
    let unreached: Vec<Block> =
        func.layout.blocks().filter(|&bb| !reached.contains(bb) && Some(bb) != last).collect();
    for bb in unreached {
        for succ in cfg.succ_iter(bb).filter(|&succ| succ != bb) {
            for inst in func.layout.block_insts(succ) {
                if func.dfg.try_remove_phi_edge_at(inst, bb).is_none() {
                    break;
                }
            }
        }
        for inst in func.layout.block_insts(bb) {
            func.dfg.zap_inst(inst)
        }
        func.layout.remove_and_clear_block(bb);
    }
}

/// Why the module is not compiled, if `func`, the set-up of the model with the parameters
/// `intern`, never comes to the end of a parameter: see [`NotCompiled::AlwaysFatal`] and
/// [`NotCompiled::ParamNeverEnds`]. `func` has every `$fatal` in its place.
///
/// The default value of a parameter is kept by an instruction behind the value and the
/// checks of its range. Its block is gone where nothing leads there. `given` has for each
/// parameter the branch on whether it is given that the set-up of that parameter made.
fn param_without_end(
    func: &Function,
    intern: &HirInterner,
    given: &[Inst],
    cfg: &mut ControlFlowGraph,
    module: &ModuleInfo,
) -> Option<NotCompiled> {
    cfg.compute(func);
    let end = func.layout.last_block();
    let end_reached = cfg.postorder(func).any(|bb| Some(bb) == end);
    // Where the value of the parameter `i` begins: where its own branch on whether it is
    // given goes if it is not. `$param_given` of it that another value asks makes a
    // branch of that value, which is none of this. `None` for a parameter that the set-up
    // never comes to.
    let value_of = |i: usize| match func.dfg.insts[given[i]] {
        InstructionData::Branch { else_dst, .. } => {
            func.layout.inst_block(given[i]).map(|_| else_dst)
        }
        _ => None,
    };
    let params: Vec<_> = module.params.keys().copied().collect();
    for (i, &param) in params.iter().enumerate() {
        let val = intern.outputs[&PlaceKind::Param(param)].unwrap_unchecked();
        let inst = func.dfg.value_def(val).unwrap_inst();
        if func.layout.inst_block(inst).is_some() {
            continue;
        }
        // What stands in the way. `$fatal` ends its block with `exit`: a block of the value
        // that leads to none is of a loop without a way out, whatever stands beside it.
        let never_ends = value_of(i).map_or(false, |value| {
            let blocks: Vec<Block> = cfg.postorder_from(value).collect();
            let mut fatal = BitSet::new_empty(func.layout.num_blocks());
            let mut changed = true;
            while changed {
                changed = false;
                for &bb in &blocks {
                    let term = func.layout.last_inst(bb);
                    let exits =
                        term.map_or(false, |term| func.dfg.insts[term].opcode() == Opcode::Exit);
                    if exits || cfg.succ_iter(bb).any(|succ| fatal.contains(succ)) {
                        changed |= fatal.insert(bb);
                    }
                }
            }
            blocks.iter().any(|&bb| !fatal.contains(bb))
        });
        if never_ends {
            return Some(NotCompiled::ParamNeverEnds(param));
        }
        // A default value that always runs `$fatal`: the parameter has to be given, and
        // where it is the set-up goes on, to the next parameter or to its end. Not where
        // the range ends with `$fatal` for what is given as well, and not for a local
        // parameter, which nothing can give.
        let goes_on = end_reached || (i + 1..params.len()).any(|next| value_of(next).is_some());
        if !goes_on || module.params[&param].is_local {
            return Some(NotCompiled::AlwaysFatal(param));
        }
    }
    None
}

/// Lowers `module`: its MIR, and what it keeps from one evaluation to the next.
/// `fatal_under_condition`: see [`Context::with_setup_statements`].
fn lower<'a>(
    db: &'a CompilationDB,
    module: &'a ModuleInfo,
    literals: &mut Rodeo,
    compact: bool,
    fatal_under_condition: bool,
) -> Result<(Context<'a>, Vec<HiddenStateKey>), CallTooDeep> {
    // full Verilog-A semantics (hidden state, events) unless compiling a compact model
    let setup_statements = (!compact)
        .then(|| Context::detect_setup_statements(db, literals, module, fatal_under_condition))
        .transpose()?;
    let hidden_vars = match &setup_statements {
        Some(setup_statements) => Context::detect_hidden_state(
            db,
            literals,
            module,
            setup_statements,
            fatal_under_condition,
        )?,
        None => Vec::new(),
    };

    // Build MIR for the module
    let cx = Context::with_setup_statements(
        db,
        literals,
        module,
        &hidden_vars,
        compact,
        setup_statements.as_ref(),
        fatal_under_condition,
    )?;

    // slew(), last_crossing(), transition(), and random number generator state
    // is always hidden state. So is the offset of an idt() with a reset, the
    // only hidden state that a compact model can have.
    let mut hidden_state: Vec<_> = hidden_vars.into_iter().map(HiddenStateKey::Var).collect();
    hidden_state.extend(cx.intern.params.raw.keys().filter_map(|kind| match *kind {
        ParamKind::HiddenState(
            key @ (HiddenStateKey::Slew(_)
            | HiddenStateKey::LastCrossing(..)
            | HiddenStateKey::Random(_)
            | HiddenStateKey::IdtOffset(_)),
        ) => Some(key),
        _ => None,
    }));
    // eval never reads the accepted input of a transition()
    hidden_state.extend(cx.intern.outputs.keys().filter_map(|kind| match *kind {
        PlaceKind::Transition(i, TransitionSlot::Input) => Some(HiddenStateKey::Transition(i)),
        _ => None,
    }));
    Ok((cx, hidden_state))
}

/// The parts of a `$fatal` in the block `bb` of `func`, if the block ends with `exit`: the
/// calls that set the flag which ends the simulation, and whether the block has the text of
/// the task. The lowering puts the text, the flag and the `exit` in one block, in this
/// order, and nothing else makes an `exit`.
fn fatal_parts(func: &Function, intern: &HirInterner, bb: Block) -> Option<(Vec<Inst>, bool)> {
    let term = func.layout.last_inst(bb)?;
    if func.dfg.insts[term].opcode() != Opcode::Exit {
        return None;
    }
    let mut flags = Vec::new();
    let mut has_text = false;
    for inst in func.layout.block_insts(bb) {
        if let InstructionData::Call { func_ref, .. } = func.dfg.insts[inst] {
            match intern.callbacks[func_ref] {
                CallBackKind::SetRetFlag(RetFlag::Abort) => flags.push(inst),
                CallBackKind::Print { kind: DisplayKind::Fatal, .. } => has_text = true,
                _ => (),
            }
        }
    }
    Some((flags, has_text))
}

/// The flag of a `$fatal` follows its text: no call of the library ends with the error
/// and without the text of the task.
///
/// Where the text of a `$fatal` depends on the operating point (`$fatal(1, "v=%g",
/// V(a, b));`) and whether the task runs does not (`if (p) ...`), the evaluation has the
/// text, and the set-up of the instance had the flag and the `exit`, which do not depend
/// on the operating point: the simulation ended at the set-up without a word. Here the
/// flag goes where the text is. The set-up still ends at the task, without the error: what
/// stands behind the task does not run there either (a loop that the task guards). The
/// first evaluation comes to the task by the same conditions, says the text and ends with
/// the error. What the set-up left undone behind the task, no evaluation reads.
///
/// For the functions as [`Initialization::new`] leaves them, before the values of the
/// parameters are lowered into the set-up: their `$fatal` is whole.
fn flag_follows_text(cx: &mut Context<'_>, init: &mut Initialization) {
    let blocks: Vec<Block> = init.func.layout.blocks().collect();
    for bb in blocks {
        if let Some((flags, false)) = fatal_parts(&init.func, &init.intern, bb) {
            for flag in flags {
                init.func.dfg.zap_inst(flag);
                init.func.layout.remove_inst(flag);
            }
        }
    }

    let abort = CallBackKind::SetRetFlag(RetFlag::Abort);
    let Some(abort) = cx.intern.callbacks.index(&abort) else { return };
    let blocks: Vec<Block> = cx.func.layout.blocks().collect();
    for bb in blocks {
        let Some((flags, true)) = fatal_parts(&cx.func, &cx.intern, bb) else { continue };
        if !flags.is_empty() {
            continue;
        }
        let Some(exit) = cx.func.layout.last_inst(bb) else { continue };
        let flag = FuncCursor::new(&mut cx.func).at_inst(exit).ins().call(abort, &[]);
        cx.intern.callback_uses[abort].push(flag);
    }
}

impl<'a> CompiledModule<'a> {
    pub fn new(
        db: &CompilationDB,
        module: &'a ModuleInfo,
        literals: &mut Rodeo,
        dump_unopt_mir: bool,
        dump_mir: bool,
        compact: bool,
        dump_hs: bool,
    ) -> Result<CompiledModule<'a>, NotCompiled> {
        // What `--dump-hs` and `--dump-unopt-mir` print of a lowering
        let dump = |cx: &Context<'_>, hidden_state: &[HiddenStateKey], literals: &Rodeo| {
            let mut dump = String::new();
            if dump_hs {
                dump.push_str(&hidden_state_dump(db, module, hidden_state));
            }
            if dump_unopt_mir {
                let name = module.module.name(db);
                dump.push_str(&format!("Unoptimized MIR (no DAE) of {name}\n"));
                dump.push_str(&format!("{}\n", cx.func.print(literals)));
            }
            dump
        };

        let (mut cx, mut hidden_state) = lower(db, module, literals, compact, false)?;
        // A module with a `$fatal` may be lowered again below. Its dumps wait until the
        // lowering that is compiled is known, so that each of them is printed once.
        let mut waiting = dump(&cx, &hidden_state, literals);
        if !cx.has_exit() {
            print!("{}", std::mem::take(&mut waiting));
        }

        // Some basic optimization
        cx.compute_outputs(true);
        cx.compute_cfg();
        cx.optimize(OptimiziationStage::Initial);
        let mut always_fatal = false;
        if cx.end_is_reached() {
            print!("{}", waiting);
        } else if !cx.runs_fatal_only() {
            print!("{}", waiting);
            return Err(NeverEnds.into());
        } else {
            // Nothing but `$fatal` stands in the way to the end: every evaluation runs the
            // task. "$fatal shall generate a run-time fatal assertion error" (Verilog-AMS
            // 2023, 9.7.3), so the module is compiled. It is lowered again with the flow
            // going on behind each `$fatal`: so the module has its end, and what stands
            // behind the task has its places in the library, as in any module.
            (cx, hidden_state) = lower(db, module, literals, compact, true)?;
            print!("{}", dump(&cx, &hidden_state, literals));
            cx.compute_outputs(true);
            cx.compute_cfg();
            cx.optimize(OptimiziationStage::Initial);
            // a loop that is never left is refused as it was
            if !cx.ends_without_fatal() {
                return Err(NeverEnds.into());
            }
            always_fatal = true;
        }
        debug_assert!(cx.func.validate());
        // The blocks that are never reached are known now
        cx.remove_unreached_events();
        debug_assert!(cx.func.validate());

        // Add extra stuff needed for evaluating the DAE system
        let topology = Topology::new(&mut cx);
        debug_assert!(cx.func.validate());
        let mut dae_system = DaeSystem::new(&mut cx, topology);

        if dump_unopt_mir {
            println!("Partially optimized MIR (with DAE) of {}", module.module.name(db));
            print_mir(literals, &cx.func);
        }

        debug_assert!(cx.func.validate());

        // Optimization
        cx.compute_cfg();
        let gvn = cx.optimize(OptimiziationStage::PostDerivative);
        if !cx.end_is_reached() {
            return Err(NeverEnds.into());
        }
        dae_system.sparsify(&mut cx);
        debug_assert!(cx.func.validate());

        // Instance setup MIR - a copy of module MIR where only those instructions
        // are kept that do not depend on op.
        // This removes all instructions that do not depend on op from module MIR.
        cx.refresh_op_dependent_insts();
        let mut init = Initialization::new(&mut cx, gvn).map_err(NotCompiled::NoInitialValue)?;
        flag_follows_text(&mut cx, &mut init);
        // What the set-up asks the simulator with `$simparam` is no call of an evaluation:
        // the evaluation reads what the set-up was given. A call that the set-up cannot
        // make is not meant, one that depends on the operating point (under `analysis()`
        // in an analog function that the analog initial block calls): it stays a call of
        // the evaluation.
        debug_assert!(!cx.func.layout.blocks().any(|bb| {
            cx.func.layout.block_insts(bb).any(|inst| match cx.func.dfg.insts[inst] {
                InstructionData::Call { func_ref, .. } => {
                    cx.intern.callbacks[func_ref].asked_at_setup()
                        && usize::from(inst) < cx.op_dependent_insts.domain_size()
                        && !cx.op_dependent_insts.contains(inst)
                }
                _ => false,
            })
        }));
        // Build node collapse pairs
        let node_collapse = NodeCollapse::new(&init, &dae_system, &cx);
        debug_assert!(cx.func.validate());
        debug_assert!(init.func.validate());

        // Constness of Jacobian entries, computed on the final eval MIR
        let jacobian_constness = jacobian_const::jacobian_constness(&mut cx, &dae_system);

        // TODO: refactor param intilization to use tables
        // Make a list of instance parameters
        let inst_params: Vec<_> = module
            .params
            .iter()
            .filter_map(|(param, info)| info.is_instance.then_some(*param))
            .collect();
        // Add initialization of instance parameters
        init.intern.insert_param_init(db, &mut init.func, literals, false, true, &inst_params)?;
        // A `$fatal` and a jump statement of an analog function that such a value calls
        // leave a block behind them that nothing leads to. This function is not simplified
        // again, as the set-up of the model below is.
        remove_unreached_blocks(&mut init.func, &mut cx.cfg);

        // Model setup MIR. What is kept with the instance (a parameter of the instance, a
        // local one, one of the model that follows the instance) is worked out, and
        // refused, by the set-up of each instance, as a value outside of its range is: the
        // model's copy of it runs no system task and ends with no `$fatal`. Not so a
        // local parameter that reads the model only: parameters of the model, which do
        // not follow the instance, read its one value here.
        let model_params: Vec<_> = module.params.keys().copied().collect();
        let of_instance: Vec<_> =
            module.params.values().map(|info| info.is_instance && !info.of_model_only).collect();
        let mut set_up = |of_instance: &[bool]| {
            let mut func = Function::default();
            let mut intern = HirInterner::default();
            let (taken_out, given) = intern.insert_model_param_init(
                db,
                &mut func,
                literals,
                &model_params,
                of_instance,
            )?;
            cx.cfg.compute(&func);
            simplify_cfg(&mut func, &mut cx.cfg);
            sparse_conditional_constant_propagation(&mut func, &cx.cfg);
            simplify_cfg(&mut func, &mut cx.cfg);
            Ok::<_, CallTooDeep>((func, intern, taken_out, given))
        };
        let (model_param_setup, model_param_intern, taken_out, given) = set_up(&of_instance)?;
        // whether every parameter comes to its end is seen with each `$fatal` in its place
        let plain = taken_out.then(|| set_up(&[])).transpose()?;
        let (func, intern, given) = match &plain {
            Some((func, intern, _, given)) => (func, intern, given),
            None => (&model_param_setup, &model_param_intern, &given),
        };
        if let Some(err) = param_without_end(func, intern, given, &mut cx.cfg, module) {
            return Err(err);
        }

        if dump_mir {
            println!("Optimized model setup MIR of {}", module.module.name(db));
            print_mir(literals, &model_param_setup);
            println!();

            println!("Optimized instance setup MIR of {}", module.module.name(db));
            print_mir(literals, &init.func);
            println!();

            println!("Optimized evaluation MIR of {}", module.module.name(db));
            print_mir(literals, &cx.func);
            println!();
        }

        Ok(CompiledModule {
            eval: cx.func,
            intern: cx.intern,
            info: module,
            dae_system,
            jacobian_constness,
            init,
            model_param_intern,
            model_param_setup,
            node_collapse,
            hidden_state,
            compact,
            always_fatal,
        })
    }
}
