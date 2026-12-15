use hir::{BranchWrite, CompilationDB, Node};
use hir_lower::{
    CurrentKind, HiddenStateKey, HirInterner, ImplicitEquation, ParamKind, PlaceKind,
    TransitionSlot,
};
use lasso::Rodeo;
use mir::Function;
use mir_opt::{simplify_cfg, sparse_conditional_constant_propagation};
pub use module_info::{collect_modules, ModuleInfo};
use stdx::impl_debug_display;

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

impl<'a> CompiledModule<'a> {
    pub fn new(
        db: &CompilationDB,
        module: &'a ModuleInfo,
        literals: &mut Rodeo,
        dump_unopt_mir: bool,
        dump_mir: bool,
        compact: bool,
        dump_hs: bool,
    ) -> Result<CompiledModule<'a>, NeverEnds> {
        // full Verilog-A semantics (hidden state, events) unless compiling a compact model
        let setup_statements =
            (!compact).then(|| Context::detect_setup_statements(db, literals, module));
        let hidden_vars = match &setup_statements {
            Some(setup_statements) => {
                Context::detect_hidden_state(db, literals, module, setup_statements)
            }
            None => Vec::new(),
        };

        // Build MIR for the module
        let mut cx = Context::with_setup_statements(
            db,
            literals,
            module,
            &hidden_vars,
            compact,
            setup_statements.as_ref(),
        );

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
        if dump_hs {
            print!("{}", hidden_state_dump(db, module, &hidden_state));
        }

        if dump_unopt_mir {
            println!("Unoptimized MIR (no DAE) of {}", module.module.name(db));
            print_mir(literals, &cx.func);
        }

        // Some basic optimization
        cx.compute_outputs(true);
        cx.compute_cfg();
        cx.optimize(OptimiziationStage::Initial);
        if !cx.end_is_reached() {
            return Err(NeverEnds);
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
            return Err(NeverEnds);
        }
        dae_system.sparsify(&mut cx);
        debug_assert!(cx.func.validate());

        // Instance setup MIR - a copy of module MIR where only those instructions
        // are kept that do not depend on op.
        // This removes all instructions that do not depend on op from module MIR.
        cx.refresh_op_dependent_insts();
        let mut init = Initialization::new(&mut cx, gvn);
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
        init.intern.insert_param_init(db, &mut init.func, literals, false, true, &inst_params);

        // Model setup MIR
        let mut model_param_setup = Function::default();
        let model_params: Vec<_> = module.params.keys().copied().collect();
        let mut model_param_intern = HirInterner::default();
        model_param_intern.insert_param_init(
            db,
            &mut model_param_setup,
            literals,
            false,
            true,
            &model_params,
        );
        cx.cfg.compute(&model_param_setup);
        simplify_cfg(&mut model_param_setup, &mut cx.cfg);
        sparse_conditional_constant_propagation(&mut model_param_setup, &cx.cfg);
        simplify_cfg(&mut model_param_setup, &mut cx.cfg);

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
        })
    }
}
