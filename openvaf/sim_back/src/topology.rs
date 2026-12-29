//! This module is responsible for building a set of coherent branch
//! defininations from the raw lowering results. These can be
//! used to build the model topology (residual, matrix, noise sources)
//! without significant additional analyze.
//!
//! This process is quite involved as many things in Verilog-A are quite
//! implicit and don't quite match our topology model. In particular this
//! module will:
//!
//! * Turn function calls like `ddt` and `whitle_noise` either into direct
//!   contributions if possible (lineraization) or into an implicit node/
//!   intenal equation if not.
//! * Determine all nodes which are statically known to always have a large signal
//!   voltage of zero (small_signal_network).
//! * Separate contributionsi made form the small signal network to the large
//!   signal network into separate values where possible (prune). Prevents the
//!   generation of unnecessary derivatives.
//!

use std::hash::BuildHasherDefault;

use ahash::AHashMap;
use bitset::{BitSet, SparseBitMatrix};
use hir_lower::{CallBackKind, CurrentKind, HirInterner, ImplicitEquation, ParamKind, PlaceKind};
use indexmap::IndexSet;
use lasso::Spur;
use mir::{strip_optbarrier, Function, Inst, Value, F_ZERO, TRUE};
use mir_build::SSAVariableBuilder;
use mir_opt::simplify_cfg_no_phi_merge;
use rustc_hash::FxHasher;
use stdx::{impl_debug_display, impl_idx_from};
use typed_index_collections::TiVec;
use typed_indexmap::TiMap;

use crate::context::Context;
use crate::noise::NoiseSourceKind;
use crate::port_flow::PortFlows;
use crate::topology::builder::Builder;
use crate::util::strip_optbarrier_if_const;
use crate::BranchWrite;

mod builder;
mod lineralize;
mod small_signal_network;
#[cfg(test)]
mod test;

#[derive(PartialEq, Eq, PartialOrd, Ord, Clone, Copy, Hash)]
pub struct BranchId(u32);
impl_idx_from!(BranchId(u32));
impl_debug_display! {match BranchId{BranchId(id) => "branch{id}";}}

/// See `BranchInfo::tie`
#[derive(Debug, Clone, Copy)]
pub(crate) struct Tie {
    /// `PlaceKind::IsTie`
    pub is_tie: Value,
    /// `PlaceKind::IsVoltageSrcOrTie`
    pub is_voltage_src_or_tie: Value,
    /// the potential of zero stays a branch: for the flow into a port, in the instances
    /// that read the flow of the branch itself (`HirInterner::flow_read_ties`), or where
    /// the set-up does not call its hint (`HirInterner::late_ties`)
    pub stays: bool,
}

#[derive(Debug)]
pub(crate) struct BranchInfo {
    pub is_voltage_src: Value,
    /// For a potential of zero that the simulator makes no node of, with a flow
    /// contributed to the branch behind it: whether the potential of zero holds
    /// (`PlaceKind::IsTie`), and whether the branch is a source of potential or that
    /// (`PlaceKind::IsVoltageSrcOrTie`).
    ///
    /// Where the simulator makes one node of the two nets of a potential of zero, a flow
    /// between them is nothing, and models are written for that: the noise of a series
    /// resistance without a condition, a capacitance beside it. A potential of zero that
    /// the simulator makes no node of is the same: a source of 0 V wherever its statement
    /// is reached. As `is_voltage_src` has it, the branch is the flow alone there, and its
    /// two nets have no connection.
    ///
    /// There are three such potentials of zero. One that stays a branch for the flow into a
    /// port (see `PortFlows`). One whose own flow is read: the instances that reach a probe
    /// of it have no collapse hint (`HirInterner::flow_read_ties`). And one that is not
    /// known at the set-up: its statement is in a loop that runs in the evaluation, under a
    /// condition that depends on the solution, or on a variable that is kept (with `-s`
    /// every variable that `@(initial_step)` assigns is one: the BSIM4 has its choices from
    /// there). Its collapse hint is no part of the set-up, so no simulator makes one node
    /// of its nets.
    pub tie: Option<Tie>,
    pub voltage_src: Contribution,
    pub current_src: Contribution,
}

#[derive(Debug, Clone)]
pub(crate) struct Contribution {
    pub unknown: Option<Value>,
    pub resist: Value,
    pub react: Value,
    pub resist_small_signal: Value,
    pub react_small_signal: Value,
    pub noise: Vec<Noise>,
}

impl Contribution {
    pub fn is_trivial(&self) -> bool {
        self.resist == F_ZERO
            && self.react == F_ZERO
            && self.resist_small_signal == F_ZERO
            && self.react_small_signal == F_ZERO
            && self.noise.is_empty()
    }
}

impl Default for Contribution {
    fn default() -> Self {
        Contribution {
            unknown: None,
            resist: F_ZERO,
            react: F_ZERO,
            resist_small_signal: F_ZERO,
            react_small_signal: F_ZERO,
            noise: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ContributeKind {
    Branch { id: BranchId, is_voltage_src: bool, is_reactive: bool },
    ImplicitEquation { equation: ImplicitEquation, is_reactive: bool },
}

impl ContributeKind {
    pub fn is_reactive(self) -> bool {
        match self {
            ContributeKind::Branch { is_reactive, .. }
            | ContributeKind::ImplicitEquation { is_reactive, .. } => is_reactive,
        }
    }

    /// The part with the time derivative of the same branch or equation
    fn reactive(self) -> ContributeKind {
        match self {
            ContributeKind::Branch { id, is_voltage_src, .. } => {
                ContributeKind::Branch { id, is_voltage_src, is_reactive: true }
            }
            ContributeKind::ImplicitEquation { equation, .. } => {
                ContributeKind::ImplicitEquation { equation, is_reactive: true }
            }
        }
    }
}

#[derive(Debug, Clone)]
pub struct Noise {
    pub name: Spur,
    pub kind: NoiseSourceKind,
    pub factor: Value,
}

impl Noise {
    pub fn new(
        inst: Inst,
        cb: &CallBackKind,
        factor: Value,
        ssa_builder: &mut SSAVariableBuilder,
        func: &mut Function,
    ) -> Noise {
        let (kind, name) = match *cb {
            CallBackKind::WhiteNoise { name, .. } => {
                let mut pwr = func.dfg.instr_args(inst)[0];
                pwr = ssa_builder.define_at_exit(func, F_ZERO, pwr, inst);
                (NoiseSourceKind::WhiteNoise { pwr }, name)
            }
            CallBackKind::FlickerNoise { name, .. } => {
                let pwr = func.dfg.instr_args(inst)[0];
                let exp = func.dfg.instr_args(inst)[1];
                (
                    NoiseSourceKind::FlickerNoise {
                        pwr: ssa_builder.define_at_exit(func, F_ZERO, pwr, inst),
                        exp: ssa_builder.define_at_exit(func, F_ZERO, exp, inst),
                    },
                    name,
                )
            }
            CallBackKind::NoiseTable(ref table) => {
                let ready = func.dfg.instr_args(inst)[0];
                let ready = ssa_builder.define_at_exit(func, F_ZERO, ready, inst);
                let (log, site, file) = (table.log, table.site, table.file);
                (NoiseSourceKind::NoiseTable { log, site, file, ready }, table.name)
            }
            _ => unreachable!(),
        };
        Noise { name, kind, factor }
    }
}

/// An intermediat representation the toplology of a circuit. It represents circuit
/// topology as a set of contributions to branches and implicit equations. These contributions
/// are divided into resistive/reactive voltage/current
#[derive(Debug)]
pub(crate) struct Topology {
    pub(crate) branches: TiMap<BranchId, BranchWrite, BranchInfo>,
    pub(crate) implicit_equations: TiVec<ImplicitEquation, Contribution>,
    pub(crate) small_signal_vals: IndexSet<Value, BuildHasherDefault<FxHasher>>,
    contributes: AHashMap<Value, ContributeKind>,
}

/// Whether the potential of zero of `branch`, whose hint the set-up does not call, is left
/// as it was, with the hint alone and no equation. As a source of 0 V with its flow as an
/// unknown it has no solution in three places where the instance was solved without it:
/// beside another branch between the same two nets that is such a branch as well or a
/// source of potential with an equation; where its nets are one node already, as the same
/// net or through other potentials; and at a net of the module that has nothing else.
fn left_as_before(ctx: &Context, later: &[BranchWrite], branch: BranchWrite) -> bool {
    let nets = |branch: BranchWrite| {
        let (hi, lo) = branch.nodes(ctx.db);
        (Some(hi).filter(|net| !net.is_gnd(ctx.db)), lo.filter(|net| !net.is_gnd(ctx.db)))
    };
    let set = |kind: PlaceKind, unset: Value| {
        let val = ctx.intern.outputs.get(&kind).and_then(|val| val.expand());
        val.is_some_and(|val| strip_optbarrier_if_const(&ctx.func, val) != unset)
    };
    let contributes = |dst: BranchWrite, voltage_src: bool| {
        let part = |reactive| set(PlaceKind::Contribute { dst, reactive, voltage_src }, F_ZERO);
        part(false) || part(true)
    };
    // a potential of zero that an instance can reach: its hint is called, or its flow is read
    let live = |hint: &&(BranchWrite, Inst)| ctx.func.layout.inst_block(hint.1).is_some();
    let ties: Vec<_> = ctx.intern.hint_calls.iter().filter(live).map(|hint| hint.0).collect();
    let stays = |it: BranchWrite| later.contains(&it) || ctx.intern.flow_read_ties.contains(&it);
    let tie = |it: BranchWrite| ties.contains(&it) || stays(it);
    let potential = |it: BranchWrite| tie(it) || set(PlaceKind::IsVoltageSrc(it), mir::FALSE);
    // a source of potential with an equation of its own, or one that would have one here
    let source = |it: BranchWrite| stays(it) || contributes(it, true);
    let late = |it: BranchWrite| ctx.intern.late_ties.contains(&it) || (!tie(it) && potential(it));
    let others = ctx.intern.outputs.iter().filter_map(|(kind, _)| match *kind {
        PlaceKind::IsVoltageSrc(other) if other != branch => Some(other),
        _ => None,
    });
    let others: Vec<BranchWrite> = others.collect();
    let (hi, lo) = nets(branch);
    let beside = |it: BranchWrite| nets(it) == (hi, lo) || nets(it) == (lo, hi);
    let parallel = others.iter().any(|&it| beside(it) && (source(it) || late(it)));
    // the nets that are one node with `hi` where every other potential holds
    let ways = others.iter().filter(|&&it| !beside(it) && potential(it)).map(|&it| nets(it));
    let ways: Vec<_> = ways.collect();
    let mut one_node = vec![hi];
    for _ in 0..ways.len() {
        for &(from, to) in &ways {
            if one_node.contains(&from) != one_node.contains(&to) {
                one_node.extend([from, to]);
            }
        }
    }
    let ports = ctx.module.module.ports(ctx.db);
    let holds = |it: BranchWrite| source(it) || contributes(it, false);
    let at = |it: BranchWrite, net: hir::Node| nets(it).0 == Some(net) || nets(it).1 == Some(net);
    let held = |net: hir::Node| others.iter().any(|&it| at(it, net) && holds(it));
    let lone = [hi, lo].into_iter().flatten().any(|net| !ports.contains(&net) && !held(net));
    parallel || one_node.contains(&lo) || lone
}

impl Topology {
    pub(crate) fn new(ctx: &mut Context) -> Self {
        let mut branches = TiMap::with_capacity(128);
        let mut contributes = AHashMap::with_capacity(128);
        // Build one entry per equation so that original ImplicitEquation indices
        // remain valid as TiVec indices.  Equations whose ImplicitUnknown value
        // is dead (e.g. absdelay output nodes whose V(z) * sin(0) was folded
        // away by the optimizer) or that are never referenced get a default
        // zero-contribution entry — the simulator (ngspice) will stamp the real
        // equation for those rows.  Collapsed equations still get replace_uses
        // called so the rest of the compiler sees V(node) = 0, but they too
        // keep a placeholder entry so indices stay aligned.
        let mut implicit_equations: TiVec<_, _> = ctx
            .intern
            .implicit_equations
            .keys()
            .map(|eq| {
                let eq_val = ctx.intern.params.get(&ParamKind::ImplicitUnknown(eq));
                let eq_val = if let Some(&eq_val) = eq_val {
                    if ctx.func.dfg.value_dead(eq_val) {
                        return Contribution::default();
                    }
                    eq_val
                } else {
                    return Contribution::default();
                };
                if Self::is_never_reached(ctx, eq) {
                    ctx.func.dfg.replace_uses(eq_val, F_ZERO);
                    return Contribution::default();
                }

                Contribution {
                    unknown: ctx.intern.params.get(&ParamKind::ImplicitUnknown(eq)).copied(),
                    ..Contribution::default()
                }
            })
            .collect();
        // the potentials of zero that stay branches, as the equations are built with them
        let port_flows =
            PortFlows::new(ctx.db, ctx.module.module, ctx.intern.callbacks.iter(), |port| {
                let flow = ParamKind::Current(CurrentKind::Port(port));
                ctx.intern.is_param_live(&ctx.func, &flow)
            });
        // the potentials of zero whose hint the set-up does not call
        ctx.intern.late_ties = ctx.late_ties();
        // the potentials of zero that are not known at the set-up
        let later: Vec<BranchWrite> = {
            let ties: Vec<(BranchWrite, Value)> = ctx
                .intern
                .outputs
                .iter()
                .filter_map(|(kind, val)| match *kind {
                    PlaceKind::IsTie(branch) => Some((branch, val.expand()?)),
                    _ => None,
                })
                .collect();
            if ties.is_empty() {
                Vec::new()
            } else {
                let vals: Vec<Value> = ties.iter().map(|tie| tie.1).collect();
                let depends = ctx.op_dependent_before_topology(&vals);
                ties.iter()
                    .zip(depends)
                    .filter(|(_, depends)| *depends)
                    .map(|(tie, _)| tie.0)
                    .collect()
            }
        };
        // ... but for those that are left as they were, without an equation
        let late = |branch: &BranchWrite| !left_as_before(ctx, &later, *branch);
        ctx.intern.late_ties = ctx.intern.late_ties.iter().copied().filter(late).collect();
        for (kind, val) in &ctx.intern.outputs {
            if let Some(mut val) = val.expand() {
                val = strip_optbarrier_if_const(&ctx.func, val);
                match *kind {
                    PlaceKind::ImplicitResidual { equation, reactive: false } => {
                        implicit_equations[equation].resist = val;
                        contributes.insert(
                            val,
                            ContributeKind::ImplicitEquation { equation, is_reactive: false },
                        );
                    }
                    PlaceKind::ImplicitResidual { equation, reactive: true } => {
                        implicit_equations[equation].react = val;
                        contributes.insert(
                            val,
                            ContributeKind::ImplicitEquation { equation, is_reactive: true },
                        );
                    }
                    PlaceKind::IsVoltageSrc(branch) => {
                        let id: BranchId = branches.next_index();
                        let (hi, lo) = branch.nodes(ctx.db);
                        let is_voltage_src = val;
                        // a potential of zero that the simulator makes no node of, with a
                        // flow contributed to the branch behind it: see `BranchInfo::tie`
                        let stays = port_flows.keeps_between(ctx.db, hi, lo)
                            || ctx.intern.flow_read_ties.contains(&branch)
                            || ctx.intern.late_ties.contains(&branch);
                        let tie = if stays || later.contains(&branch) {
                            let output = |kind: PlaceKind| {
                                let val = ctx.intern.outputs.get(&kind)?.expand()?;
                                Some(strip_optbarrier_if_const(&ctx.func, val))
                            };
                            output(PlaceKind::IsTie(branch))
                                .zip(output(PlaceKind::IsVoltageSrcOrTie(branch)))
                                .map(|(is_tie, is_voltage_src_or_tie)| Tie {
                                    is_tie,
                                    is_voltage_src_or_tie,
                                    stays,
                                })
                        } else {
                            None
                        };
                        let has_voltage_probe =
                            ctx.intern.is_param_live(&ctx.func, &ParamKind::Voltage { hi, lo })
                                || is_voltage_src != mir::FALSE
                                || tie.is_some();
                        let has_current_probe =
                            ctx.intern.is_param_live(&ctx.func, &ParamKind::Current(branch.into()))
                                || is_voltage_src != mir::FALSE
                                || tie.is_some();
                        let voltage = has_voltage_probe.then(|| {
                            HirInterner::ensure_param_(
                                &mut ctx.intern.params,
                                &mut ctx.func,
                                ParamKind::Voltage { hi, lo },
                            )
                        });
                        let current = has_current_probe.then(|| {
                            HirInterner::ensure_param_(
                                &mut ctx.intern.params,
                                &mut ctx.func,
                                ParamKind::Current(branch.into()),
                            )
                        });
                        let mut get_contrib = |is_reactive: bool, is_voltage_src: bool| {
                            ctx.intern
                                .outputs
                                .get(&PlaceKind::Contribute {
                                    dst: branch,
                                    reactive: is_reactive,
                                    voltage_src: is_voltage_src,
                                })
                                .and_then(|it| it.expand())
                                .map(|mut val| {
                                    val = strip_optbarrier_if_const(&ctx.func, val);
                                    contributes.insert(
                                        val,
                                        ContributeKind::Branch { id, is_voltage_src, is_reactive },
                                    );
                                    val
                                })
                                .unwrap_or(F_ZERO)
                        };
                        let contrib = BranchInfo {
                            is_voltage_src,
                            tie,
                            voltage_src: Contribution {
                                unknown: voltage,
                                resist: get_contrib(false, true),
                                react: get_contrib(true, true),
                                resist_small_signal: F_ZERO,
                                react_small_signal: F_ZERO,
                                noise: Vec::new(),
                            },
                            current_src: Contribution {
                                unknown: current,
                                resist: get_contrib(false, false),
                                react: get_contrib(true, false),
                                resist_small_signal: F_ZERO,
                                react_small_signal: F_ZERO,
                                noise: Vec::new(),
                            },
                        };
                        branches.insert_full(branch, contrib);
                    }
                    _ => {}
                }
            }
        }
        let mut postdom_frontiers = SparseBitMatrix::new_square(ctx.func.layout.num_blocks());
        ctx.init_op_dependent_insts(&mut postdom_frontiers);
        ctx.dom_tree.compute_postdom_frontiers(&ctx.cfg, &mut postdom_frontiers);
        let mut topology = Topology {
            branches,
            contributes,
            implicit_equations,
            small_signal_vals: IndexSet::with_capacity_and_hasher(
                128,
                BuildHasherDefault::<FxHasher>::default(),
            ),
        };
        let num_insts = ctx.func.dfg.num_insts();
        let mut builder = Builder {
            topology: &mut topology,
            db: ctx.db,
            func: &mut ctx.func,
            output_values: &ctx.output_values,
            cfg: &mut ctx.cfg,
            scratch_buf: BitSet::new_empty(num_insts),
            postorder: Vec::with_capacity(128),
            val_map: AHashMap::with_capacity(128),
            edges: Vec::with_capacity(128),
            phis: Vec::with_capacity(128),
            op_dependent_insts: &ctx.op_dependent_insts,
            op_dependent_vals: &ctx.op_dependent_vals,
        };
        let operators = builder.analog_operator_evaluations(&postdom_frontiers, &mut ctx.intern);
        drop(postdom_frontiers);
        builder.builid_analog_operators(operators, &mut ctx.intern);
        simplify_cfg_no_phi_merge(builder.func, builder.cfg);
        builder.prune_small_signal(&ctx.intern);
        topology.contributes = AHashMap::new();
        topology
    }

    fn as_contribution(&self, val: Value) -> Option<ContributeKind> {
        self.contributes.get(&val).copied()
    }

    fn get_branch_mut(&mut self, branch: BranchId) -> &mut BranchInfo {
        &mut self.branches[branch]
    }
    fn get_mut(&mut self, contrib: ContributeKind) -> &mut Contribution {
        match contrib {
            ContributeKind::Branch { id, is_voltage_src: true, .. } => {
                &mut self.get_branch_mut(id).voltage_src
            }
            ContributeKind::Branch { id, is_voltage_src: false, .. } => {
                &mut self.get_branch_mut(id).current_src
            }
            ContributeKind::ImplicitEquation { equation: eq, .. } => {
                &mut self.implicit_equations[eq]
            }
        }
    }

    fn branches(&self) -> typed_indexmap::map::Iter<'_, BranchId, BranchWrite, BranchInfo> {
        self.branches.iter_enumerated()
    }

    /// Whether the statement that made the implicit equation `eq` is never reached, as in
    /// `if (0) x = idt(y);`.
    ///
    /// The flag that collapses the unknown of the equation is true at the start and is set
    /// to false where the statement runs. It is the constant true at the end exactly when
    /// no path leads to the statement.
    pub(crate) fn is_never_reached(ctx: &Context, eq: ImplicitEquation) -> bool {
        let collapse = ctx
            .intern
            .outputs
            .get(&PlaceKind::CollapseImplicitEquation(eq))
            .and_then(|val| val.expand())
            .map(|val| strip_optbarrier(&ctx.func, val));
        collapse == Some(TRUE)
    }

    fn new_implicit_equation(&mut self, eq: ImplicitEquation, contributes: Contribution) {
        if contributes.resist != F_ZERO {
            self.contributes.insert(
                contributes.resist,
                ContributeKind::ImplicitEquation { equation: eq, is_reactive: false },
            );
        }
        if contributes.react != F_ZERO {
            self.contributes.insert(
                contributes.react,
                ContributeKind::ImplicitEquation { equation: eq, is_reactive: true },
            );
        }
        let eq_ = self.implicit_equations.push_and_get_key(contributes);
        debug_assert_eq!(eq_, eq);
    }
}
