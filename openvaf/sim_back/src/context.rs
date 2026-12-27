use ahash::{AHashMap, AHashSet};
use bitset::{BitSet, SparseBitMatrix};
use hir::{CompilationDB, StmtId, Variable};
use hir_lower::{
    CallBackKind, CallTooDeep, EventKind, EventSite, HiddenStateKey, HirInterner, LoweredBlocks,
    MirBuilder, ParamKind, PlaceKind, SetupStatements,
};
use lasso::Rodeo;
use mir::{
    strip_optbarrier, Block, ControlFlowGraph, DominatorTree, Function, Inst, InstructionData,
    Opcode, Value, FALSE,
};
use mir_opt::{
    aggressive_dead_code_elimination, aggressive_dead_code_elimination_with_param_edges,
    dead_code_elimination, inst_combine, propagate_direct_taint, propagate_taint, simplify_cfg,
    simplify_cfg_no_phi_merge, sparse_conditional_constant_propagation, GVN,
};
use stdx::packed_option::PackedOption;

use crate::ModuleInfo;

#[cfg(test)]
mod tests;

pub(crate) struct Context<'a> {
    pub(crate) func: Function,
    pub(crate) cfg: ControlFlowGraph,
    pub(crate) dom_tree: DominatorTree,
    pub(crate) intern: HirInterner,
    pub(crate) db: &'a CompilationDB,
    pub(crate) module: &'a ModuleInfo,
    pub(crate) output_values: BitSet<Value>,
    pub(crate) op_dependent_insts: BitSet<Inst>,
    pub(crate) op_dependent_vals: Vec<Value>,
    /// Variables whose value is carried from one evaluation to the next.
    /// Their `HiddenState` parameter is the value from the previous evaluation
    /// and their final value is an output.
    pub(crate) hidden_state: AHashSet<Variable>,
}

#[derive(PartialEq, Eq, Debug)]
pub enum OptimiziationStage {
    Initial,
    PostDerivative,
    Final,
}

impl<'a> Context<'a> {
    /// The module with every statement of an event at its event, also the statements
    /// `@(initial_step) statement` that the compiler makes statements of the set-up
    /// ([`with_setup_statements`](Self::with_setup_statements)).
    pub fn new(
        db: &'a CompilationDB,
        literals: &mut Rodeo,
        module: &'a ModuleInfo,
        hidden_state_vars: &[Variable],
        compact: bool,
    ) -> Result<Self, CallTooDeep> {
        Self::with_setup_statements(db, literals, module, hidden_state_vars, compact, None)
    }

    /// `setup_statements`: of [`detect_setup_statements`](Self::detect_setup_statements),
    /// with full Verilog-A semantics.
    ///
    /// The error, here and in the two functions below, is a call of an analog function
    /// that the lowering refused: there is no code of the module then.
    pub fn with_setup_statements(
        db: &'a CompilationDB,
        literals: &mut Rodeo,
        module: &'a ModuleInfo,
        hidden_state_vars: &[Variable],
        compact: bool,
        setup_statements: Option<&SetupStatements>,
    ) -> Result<Self, CallTooDeep> {
        let hidden_state: AHashSet<Variable> = hidden_state_vars.iter().copied().collect();
        let (mut func, mut intern) = MirBuilder::new(
            db,
            module.module,
            &|kind| match kind {
                PlaceKind::Contribute { .. }
                | PlaceKind::ImplicitResidual { .. }
                | PlaceKind::CollapseImplicitEquation(_)
                | PlaceKind::CollapseFlow(_)
                | PlaceKind::IsVoltageSrc(_)
                | PlaceKind::IsVoltageSrcOrTie(_)
                | PlaceKind::BoundStep
                | PlaceKind::AbsDelayTime(_)
                | PlaceKind::AbsDelayMax(_)
                | PlaceKind::SlewOutput(_)
                | PlaceKind::LastCrossingOutput(..)
                | PlaceKind::Transition(..)
                | PlaceKind::EventArg(..)
                | PlaceKind::EventRaised(_)
                // until `remove_unreached_events`
                | PlaceKind::EventReached { .. }
                | PlaceKind::RandomOutput(_)
                | PlaceKind::IdtOffsetOutput(_)
                | PlaceKind::ReactRef(_) => true,
                PlaceKind::Var(var) => {
                    module.op_vars.contains_key(&var) || hidden_state.contains(&var)
                }
                _ => false,
            },
            &mut module.op_vars.keys().copied().chain(hidden_state.iter().copied()),
        )
        .with_equations()
        .with_tagged_writes()
        .with_hidden_state(hidden_state_vars)
        .with_compact(compact)
        .with_setup_statements(setup_statements)
        .build(literals)?;
        // The HiddenState parameters of hidden state variables are kept. They are
        // read from the accepted state slot. Their initializers are lowered by the
        // MirBuilder before the analog initial blocks.
        intern.insert_var_init(db, &mut func, literals, |var| !hidden_state.contains(&var))?;

        Ok(Context {
            hidden_state,
            output_values: BitSet::new_empty(func.dfg.num_values()),
            func,
            cfg: ControlFlowGraph::new(),
            dom_tree: DominatorTree::default(),
            intern,
            db,
            module,
            op_dependent_insts: BitSet::new_empty(0),
            op_dependent_vals: Vec::new(),
        })
    }

    /// Finds the statements `@(initial_step) statement` at the top of the analog block that
    /// are statements of the set-up, and the variables that have the value of their
    /// statement in every evaluation: see [`SetupStatements`] for what that means and why
    /// it is what the standard says.
    ///
    /// The module is lowered once to ask ([`SetupStatements::asking`]): every such
    /// statement computes its values in every evaluation, and each variable that it
    /// assigns is behind the statement a value of its own. A variable has the value of its
    /// statement in every evaluation if
    /// - in front of the statement it is what was kept from the evaluation before (its
    ///   `HiddenState` parameter): nothing assigns it in front of the statement,
    /// - at the end of the analog block it is the value behind the statement: nothing
    ///   assigns it behind the statement (so one of those statements assigns it, and no
    ///   more), and
    /// - the value that the statement computes does not depend on the operating point, as
    ///   the compiler knows that for the set-up of an instance: on a potential or a flow,
    ///   the time, what was kept from an earlier evaluation, a flag of an event or of the
    ///   analysis, what the simulator is asked for with a call.
    ///
    /// A variable that fails one of the first two is, behind its statement, the value of
    /// the statement at the event only, which depends on the flag of the event. So its
    /// value behind the statement is taken as one that depends on the operating point when
    /// the others are asked the third. That is no less than the module will
    /// have: there the variable is one of the two values under the flag.
    ///
    /// A statement with something that must run at its event only and that is no system
    /// task is lowered like any statement of an event (the lowering says which, see
    /// [`SetupStatements::at_event`]): all of its variables fail. So is a statement that is
    /// left with no such variable: it would compute in every evaluation for nothing.
    pub fn detect_setup_statements(
        db: &CompilationDB,
        literals: &mut Rodeo,
        module: &ModuleInfo,
    ) -> Result<SetupStatements, CallTooDeep> {
        let asking = SetupStatements { asking: true, ..SetupStatements::default() };
        let (mut func, intern) = MirBuilder::new(
            db,
            module.module,
            &|kind| {
                matches!(
                    kind,
                    PlaceKind::Var(_)
                        | PlaceKind::InitialStepValue(_)
                        | PlaceKind::InitialStepEntry(_)
                )
            },
            &mut module.op_vars.keys().copied(),
        )
        .with_equations()
        .with_blocks(LoweredBlocks::Analog)
        .with_compact(false)
        .with_setup_statements(Some(&asking))
        .build(literals)?;

        let mut plan = SetupStatements::default();
        plan.at_event.extend(intern.setup_stmts.iter().copied());
        if intern.setup_stmt_vars.is_empty() {
            return Ok(plan);
        }

        // the same passes as for the hidden state, with every value that is asked about
        // kept alive
        let mut output_values = BitSet::new_empty(func.dfg.num_values() + 1);
        output_values.extend(intern.outputs.values().copied().filter_map(PackedOption::expand));
        let mut cfg = ControlFlowGraph::new();
        cfg.compute(&func);
        dead_code_elimination(&mut func, &output_values);
        sparse_conditional_constant_propagation(&mut func, &cfg);
        inst_combine(&mut func);
        simplify_cfg(&mut func, &mut cfg);
        let mut dom_tree = DominatorTree::default();
        dom_tree.compute(&func, &cfg, true, true, false);
        let mut gvn = GVN::default();
        gvn.init(&func, &dom_tree, intern.params.len() as u32);
        gvn.solve(&mut func);
        gvn.remove_unnecessary_insts(&mut func, &dom_tree);

        // The variables that one statement assigns, with nothing else that assigns them:
        // the variable, its statement, and its value behind the statement
        let output = |kind: PlaceKind| intern.outputs.get(&kind).and_then(|val| val.expand());
        let mut candidates: Vec<(Variable, StmtId, Value)> = Vec::new();
        for &(stmt, var) in &intern.setup_stmt_vars {
            if intern.setup_stmts_refused.contains(&stmt) {
                continue;
            }
            let kept = intern.params.get(&ParamKind::HiddenState(HiddenStateKey::Var(var)));
            let (Some(behind), Some(in_front), Some(at_end), Some(&kept)) = (
                output(PlaceKind::InitialStepValue(var)),
                output(PlaceKind::InitialStepEntry(var)),
                output(PlaceKind::Var(var)),
                kept,
            ) else {
                continue;
            };
            // the value at the end is the value behind the statement, or an optbarrier of
            // it (the output of a value that the function builder read through a phi)
            let mut at_end = at_end;
            while at_end != behind {
                match func.dfg.value_def(at_end).inst().map(|inst| &func.dfg.insts[inst]) {
                    Some(&InstructionData::Unary { opcode: Opcode::OptBarrier, arg }) => {
                        at_end = arg
                    }
                    _ => break,
                }
            }
            if strip_optbarrier(&func, in_front) == kept && at_end == behind {
                candidates.push((var, stmt, behind));
            }
        }

        // What depends on the operating point: the parameters that do, the result of every
        // call (the simulator answers it, or it keeps something), and every variable of
        // such a statement that is no candidate, behind its statement
        let mut dom_frontiers = SparseBitMatrix::new_square(func.layout.num_blocks());
        dom_tree.compute_dom_frontiers(&cfg, &mut dom_frontiers);
        let mut tainted: Vec<Value> = Vec::new();
        let mut calls: Vec<Inst> = Vec::new();
        for block in func.layout.blocks() {
            for inst in func.layout.block_insts(block) {
                if let InstructionData::Call { func_ref, .. } = func.dfg.insts[inst] {
                    // the text of `$swrite` and `$sformat` follows from its operands, and
                    // so does what `$sscanf` reads
                    if matches!(
                        intern.callbacks[func_ref],
                        CallBackKind::StrFormat { .. }
                            | CallBackKind::ScanCount
                            | CallBackKind::ScanInt
                            | CallBackKind::ScanReal
                            | CallBackKind::ScanStr
                    ) {
                        continue;
                    }
                    calls.push(inst);
                    tainted.extend(func.dfg.inst_results(inst));
                }
            }
        }
        for (param, &val) in intern.params.iter() {
            if !func.dfg.value_dead(val) && param.op_dependent() {
                tainted.push(val)
            }
        }
        for &(_, var) in &intern.setup_stmt_vars {
            if !candidates.iter().any(|it| it.0 == var) {
                tainted.extend(output(PlaceKind::InitialStepValue(var)));
            }
        }
        let mut op_dependent: BitSet<Inst> = BitSet::new_empty(func.dfg.num_insts());
        for &call in &calls {
            op_dependent.insert(call);
        }
        propagate_direct_taint(&func, &dom_frontiers, tainted.iter().copied(), &mut op_dependent);
        // a value that depends on the operating point makes what reads it depend on it, so
        // one answer for each candidate is the answer for all of them together
        candidates.retain(|&(_, _, behind)| {
            let value = strip_optbarrier(&func, behind);
            !crate::util::is_op_dependent(&func, value, &op_dependent, &intern)
        });

        for &(var, stmt, _) in &candidates {
            plan.vars.insert(var);
            plan.at_event.remove(&stmt);
        }
        Ok(plan)
    }

    /// Find variables whose value must be carried from one evaluation to the next.
    ///
    /// Performs a mock build of the analog blocks of the module in which the final
    /// value of every variable is an output. The analog initial blocks are not part
    /// of an evaluation. They run once during initialization. A variable is hidden
    /// state if
    /// - it is not constant, i.e. its final value can differ from its initial value, and
    /// - its `HiddenState` parameter still reaches a real output or a side effect
    ///   (the value from the previous evaluation is observable). The value may also
    ///   be observed indirectly in a later evaluation: once the `HiddenState`
    ///   parameter of a modified variable is live, its final value is live, too.
    ///   The same holds for the state of slew(), last_crossing(), transition() and
    ///   the random number generators: once their `HiddenState` parameter is live,
    ///   the value stored for the next evaluation is live.
    ///
    /// The constant variables are found optimistically. Initially all variables are
    /// assumed to be constant and their `HiddenState` parameters are replaced by their
    /// initial values, i.e. the values after the initializers and the analog initial
    /// blocks. After optimization the variables whose final value is not their initial
    /// value are no longer considered constant. This is repeated until the set of
    /// constant variables does not change. If all variables in the set hold their
    /// initial value on entry, they also hold it on exit, so by induction they hold it
    /// in every evaluation.
    ///
    /// Output variables (op vars) are never hidden state. They start from their
    /// initializer in every evaluation, so they stay in the set of constant variables.
    ///
    /// The exception is an output variable that the statement of an event assigns
    /// (`@(cross(...)) held = V(in);`). Such a statement runs only when its event
    /// occurs, so what it assigns is meant to last until the next occurrence: the
    /// variable is treated like any other variable.
    ///
    /// `setup_statements`: of [`detect_setup_statements`](Self::detect_setup_statements).
    /// A variable that has the value of its statement in every evaluation is hidden state
    /// only where it is read in front of that statement.
    pub fn detect_hidden_state(
        db: &CompilationDB,
        literals: &mut Rodeo,
        module: &ModuleInfo,
        setup_statements: &SetupStatements,
    ) -> Result<Vec<Variable>, CallTooDeep> {
        let is_real_output = |kind: PlaceKind| match kind {
            PlaceKind::Contribute { .. }
            | PlaceKind::ImplicitResidual { .. }
            | PlaceKind::CollapseImplicitEquation(_)
            | PlaceKind::CollapseFlow(_)
            | PlaceKind::IsVoltageSrc(_)
            | PlaceKind::IsVoltageSrcOrTie(_)
            | PlaceKind::BoundStep
            | PlaceKind::AbsDelayTime(_)
            | PlaceKind::AbsDelayMax(_)
            // the simulator reads the arguments of an event function and of a
            // transition(), and whether a named event was raised
            | PlaceKind::EventArg(..)
            | PlaceKind::Transition(..)
            | PlaceKind::EventRaised(_) => true,
            // PlaceKind::ReactRef is none: the reference of an unknown is made of what
            // the result of its call is made of, and the simulator takes only a
            // tolerance from it
            PlaceKind::Var(var) => module.op_vars.contains_key(&var),
            _ => false,
        };
        let (probe, probe_intern) = MirBuilder::new(
            db,
            module.module,
            &|kind| {
                is_real_output(kind)
                    || matches!(
                        kind,
                        PlaceKind::Var(_)
                            | PlaceKind::SlewOutput(_)
                            | PlaceKind::LastCrossingOutput(..)
                            | PlaceKind::RandomOutput(_)
                    )
            },
            &mut module.op_vars.keys().copied(),
        )
        .with_equations()
        .with_blocks(LoweredBlocks::Analog)
        .with_compact(false)
        .with_setup_statements(Some(setup_statements))
        .build(literals)?;

        let event_assigned: AHashSet<Variable> =
            module.module.analog_block(db).event_assigned_vars(db).into_iter().collect();

        let mut constant: AHashSet<Variable> = probe_intern
            .params
            .iter()
            .filter_map(|(kind, _)| match *kind {
                ParamKind::HiddenState(HiddenStateKey::Var(var)) => Some(var),
                _ => None,
            })
            .collect();

        let (mut func, intern, mut cfg, dom_tree, mut output_values) = loop {
            let mut func = probe.clone();
            let mut intern = probe_intern.clone();
            // Optimization replaces values. To find the optimized initial values
            // they are passed through optbarriers that are kept alive.
            let init = intern.insert_init_state(db, &mut func, literals, module.module, |var| {
                constant.contains(&var)
            })?;

            // Simplify with the final and the initial values of all variables kept alive
            let mut output_values = BitSet::new_empty(func.dfg.num_values() + 1);
            output_values.extend(intern.outputs.values().copied().filter_map(PackedOption::expand));
            output_values.extend(init.values().copied());
            let mut cfg = ControlFlowGraph::new();
            cfg.compute(&func);
            dead_code_elimination(&mut func, &output_values);
            sparse_conditional_constant_propagation(&mut func, &cfg);
            inst_combine(&mut func);
            simplify_cfg(&mut func, &mut cfg);
            let mut dom_tree = DominatorTree::default();
            dom_tree.compute(&func, &cfg, true, true, false);
            let mut gvn = GVN::default();
            gvn.init(&func, &dom_tree, intern.params.len() as u32);
            gvn.solve(&mut func);
            gvn.remove_unnecessary_insts(&mut func, &dom_tree);

            // Variables whose final value differs from their initial value are not constant.
            // Output variables always start from their initializer and stay constant,
            // unless the statement of an event assigns them.
            let mut changed = false;
            for (var, init_val) in init {
                if module.op_vars.contains_key(&var) && !event_assigned.contains(&var) {
                    continue;
                }
                let Some(out) = intern.outputs.get(&PlaceKind::Var(var)).and_then(|v| v.expand())
                else {
                    continue;
                };
                if strip_optbarrier(&func, out) != strip_optbarrier(&func, init_val) {
                    constant.remove(&var);
                    changed = true;
                }
            }
            if !changed {
                break (func, intern, cfg, dom_tree, output_values);
            }
        };

        // Variables that are not constant and whose final value differs from their
        // value on entry, with their HiddenState parameter and their final value (output)
        let modified: Vec<_> = intern
            .params
            .iter()
            .filter_map(|(kind, &param)| {
                let ParamKind::HiddenState(HiddenStateKey::Var(var)) = *kind else { return None };
                if constant.contains(&var) {
                    return None;
                }
                let out = intern.outputs.get(&PlaceKind::Var(var))?.expand()?;
                (strip_optbarrier(&func, out) != param).then_some((var, param, out))
            })
            .collect();

        // The final value of a modified variable is the value of its
        // HiddenState parameter in the next evaluation. So is the value a
        // builtin stores for the next evaluation.
        let builtin_state = intern.params.iter().filter_map(|(kind, &param)| {
            let ParamKind::HiddenState(key) = *kind else { return None };
            if matches!(key, HiddenStateKey::Var(_)) {
                return None;
            }
            let out = intern.outputs.get(&key.output())?.expand()?;
            (out != param).then_some((param, out))
        });
        let next_eval: AHashMap<Value, Value> =
            modified.iter().map(|&(_, param, out)| (param, out)).chain(builtin_state).collect();

        // Keep only the real outputs and side effects alive
        output_values.clear();
        for (&kind, val) in intern.outputs.iter() {
            if is_real_output(kind) {
                if let Some(val) = val.expand() {
                    output_values.insert(val);
                }
            }
        }
        let mut control_dep = SparseBitMatrix::new_square(0);
        dom_tree.compute_postdom_frontiers(&cfg, &mut control_dep);
        aggressive_dead_code_elimination_with_param_edges(
            &mut func,
            &mut cfg,
            &|val, _| output_values.contains(val),
            &|param| next_eval.get(&param).copied(),
            &control_dep,
        );

        Ok(modified
            .into_iter()
            .filter_map(|(var, param, _)| (!func.dfg.value_dead(param)).then_some(var))
            .collect())
    }

    /// Removes the entries of the events table that no event control that can be
    /// reached waits for, as in `if (0) begin @(cross(V(in))) x = 1; end`. The
    /// simulator would monitor an event whose statement never runs.
    ///
    /// The table that is left is that of the module without the statements that are
    /// never reached: a named event stands where the first event control that can be
    /// reached waits for it.
    ///
    /// Must be called after the first optimization, which finds the blocks that are
    /// never reached: [`PlaceKind::EventReached`] of an event control is the constant
    /// false at the end exactly when no path leads to it. These flags are no output
    /// of the module: whatever they say, they are none after this call.
    ///
    /// A place that is no output any more keeps its entry in the list of the outputs,
    /// without a value: the tag of a value is the index of its place in that list.
    pub fn remove_unreached_events(&mut self) {
        // (site, wait, flag) of every event of an event control
        let waits: Vec<(u32, u32, Value)> = self
            .intern
            .outputs
            .iter_mut()
            .filter_map(|(kind, flag)| match *kind {
                PlaceKind::EventReached { site, wait } => Some((site, wait, flag.take()?)),
                _ => None,
            })
            .collect();
        if waits.is_empty() {
            return;
        }
        // by site: the first event control that waits for the event and can be reached
        let mut first_wait: Vec<Option<u32>> = vec![None; self.intern.events.len()];
        for &(site, wait, flag) in &waits {
            if strip_optbarrier(&self.func, flag) != FALSE {
                let first = &mut first_wait[site as usize];
                *first = Some(first.map_or(wait, |first| first.min(wait)));
            }
        }
        let mut removed: Vec<Value> = waits.iter().map(|&(.., flag)| flag).collect();

        // Nothing stores the arguments of an entry that is not in the table, as if no
        // statement had waited for the event
        let events = std::mem::take(&mut self.intern.events);
        for event in events.iter().filter(|event| first_wait[event.site as usize].is_none()) {
            for arg in 0..event.kind.num_args() as u32 {
                let arg = match event.kind {
                    EventKind::Monitored(_) => PlaceKind::EventArg(event.site, arg),
                    EventKind::Named(name) => PlaceKind::EventRaised(name),
                };
                if let Some(val) = self.intern.outputs.get_mut(&arg) {
                    removed.extend(val.take());
                }
            }
        }
        let mut reached: Vec<(u32, EventSite)> = events
            .into_iter()
            .filter_map(|event| Some((first_wait[event.site as usize]?, event)))
            .collect();
        reached.sort_by_key(|&(wait, _)| wait);
        self.intern.events = reached.into_iter().map(|(_, event)| event).collect();

        for val in removed {
            if let Some(inst) = self.func.dfg.value_def(val).inst() {
                self.output_values.remove(val);
                if self.func.dfg.instr_safe_to_remove(inst) {
                    self.func.dfg.zap_inst(inst);
                    self.func.layout.remove_inst(inst);
                }
            }
        }
    }

    pub fn optimize(&mut self, stage: OptimiziationStage) -> GVN {
        if stage == OptimiziationStage::Initial {
            dead_code_elimination(&mut self.func, &self.output_values);
        }
        sparse_conditional_constant_propagation(&mut self.func, &self.cfg);
        inst_combine(&mut self.func);
        if stage == OptimiziationStage::Final {
            simplify_cfg(&mut self.func, &mut self.cfg);
        } else {
            simplify_cfg_no_phi_merge(&mut self.func, &mut self.cfg);
        }
        // What follows takes the last block for the one that every path ends in. See
        // `end_is_reached`: the caller gives the module up.
        if !self.end_is_reached() {
            return GVN::default();
        }
        self.compute_domtree(true, true, false);

        let mut gvn = GVN::default();
        gvn.init(&self.func, &self.dom_tree, self.intern.params.len() as u32);
        gvn.solve(&mut self.func);
        gvn.remove_unnecessary_insts(&mut self.func, &self.dom_tree);

        if stage == OptimiziationStage::Final {
            let mut control_dep = SparseBitMatrix::new_square(0);
            self.dom_tree.compute_postdom_frontiers(&self.cfg, &mut control_dep);
            aggressive_dead_code_elimination(
                &mut self.func,
                &mut self.cfg,
                &|val, _| self.output_values.contains(val),
                &control_dep,
            );
            simplify_cfg(&mut self.func, &mut self.cfg);
        }

        gvn
    }

    /// Whether a path leads from the first block to the last one, the end of the analog
    /// block, where the results of the module are taken from. None does if a loop is never
    /// left and stands where every evaluation comes to it: `while (1 == 1) x = x + 1;`.
    /// The constant propagation has found the condition to be true and the branch at the
    /// head of the loop is a jump into it.
    ///
    /// Such a module is not compiled (see [`NeverEnds`](crate::NeverEnds)). The passes and
    /// the code generation are not made for it: they would read values of a block that
    /// they never came to.
    pub fn end_is_reached(&self) -> bool {
        let end = self.func.layout.last_block();
        self.cfg.postorder(&self.func).any(|bb| Some(bb) == end)
    }

    pub fn compute_cfg(&mut self) {
        self.cfg.compute(&self.func);
    }

    pub fn compute_domtree(&mut self, dom: bool, pdom: bool, postorder: bool) {
        self.dom_tree.compute(&self.func, &self.cfg, dom, pdom, postorder);
    }

    pub fn compute_outputs(&mut self, contributes: bool) {
        self.output_values.clear();
        self.output_values.ensure(self.func.dfg.num_values() + 1);
        if contributes {
            self.output_values
                .extend(self.intern.outputs.values().copied().filter_map(PackedOption::expand));
        } else {
            for (kind, val) in self.intern.outputs.iter() {
                if matches!(kind, PlaceKind::Var(var) if self.module.op_vars.contains_key(var)
                    || self.hidden_state.contains(var))
                    || matches!(
                        kind,
                        PlaceKind::CollapseImplicitEquation(_)
                            | PlaceKind::CollapseFlow(_)
                            | PlaceKind::BoundStep
                            | PlaceKind::AbsDelayTime(_)
                            | PlaceKind::AbsDelayMax(_)
                            | PlaceKind::HiddenStateInit(_)
                            | PlaceKind::SlewOutput(_)
                            | PlaceKind::LastCrossingOutput(..)
                            | PlaceKind::Transition(..)
                            | PlaceKind::RandomOutput(_)
                            | PlaceKind::RandomInit(_)
                            | PlaceKind::IdtOffsetOutput(_)
                            | PlaceKind::ReactRef(_)
                    )
                {
                    self.output_values.insert(val.unwrap_unchecked());
                }
                // No output: `raised` of a named event that no statement waits for, and
                // what belongs to an event that is not in the events table
                if let (PlaceKind::EventArg(..) | PlaceKind::EventRaised(_), Some(val)) =
                    (kind, val.expand())
                {
                    self.output_values.insert(val);
                }
            }
        }
    }

    /// Whether each of these values depends on the operating point, as
    /// `init_op_dependent_insts` finds it. For the topology, which asks it of the potentials
    /// of zero (`PlaceKind::IsTie`) before it makes the unknowns of the branches; nothing of
    /// the context changes.
    pub fn op_dependent_before_topology(&self, vals: &[Value]) -> Vec<bool> {
        let mut dom_frontiers = SparseBitMatrix::new_square(self.func.layout.num_blocks());
        self.dom_tree.compute_dom_frontiers(&self.cfg, &mut dom_frontiers);
        let dfg = &self.func.dfg;
        let mut insts: BitSet<Inst> = BitSet::new_empty(dfg.num_insts());
        let mut tainted: Vec<Value> = Vec::new();
        for (cb, uses) in self.intern.callback_uses.iter_enumerated() {
            if self.intern.callbacks[cb].is_noise() {
                for &inst in uses {
                    if self.func.layout.inst_block(inst).is_some() {
                        insts.insert(inst);
                        tainted.extend(dfg.inst_results(inst));
                    }
                }
            }
        }
        for (param, &val) in self.intern.params.iter() {
            if !dfg.value_dead(val) && param.op_dependent() {
                tainted.push(val)
            }
        }
        propagate_direct_taint(&self.func, &dom_frontiers, tainted.iter().copied(), &mut insts);
        vals.iter()
            .map(|&val| {
                let val = strip_optbarrier(&self.func, val);
                crate::util::is_op_dependent(&self.func, val, &insts, &self.intern)
            })
            .collect()
    }

    pub fn init_op_dependent_insts(&mut self, dom_frontiers: &mut SparseBitMatrix<Block, Block>) {
        self.dom_tree.compute_dom_frontiers(&self.cfg, dom_frontiers);
        let dfg = &mut self.func.dfg;
        self.op_dependent_insts.ensure(dfg.num_insts());

        for (cb, uses) in self.intern.callback_uses.iter_mut_enumerated() {
            if self.intern.callbacks[cb].is_noise() {
                uses.retain(|&inst| {
                    if self.func.layout.inst_block(inst).is_none() {
                        return false;
                    }
                    self.op_dependent_insts.insert(inst);
                    for &result in dfg.inst_results(inst) {
                        self.op_dependent_vals.push(result);
                    }
                    true
                })
            }
        }
        for (param, &val) in self.intern.params.iter() {
            if !dfg.value_dead(val) && param.op_dependent() {
                self.op_dependent_vals.push(val)
            }
        }

        // Propagate taint
        propagate_direct_taint(
            &self.func,
            dom_frontiers,
            self.op_dependent_vals.iter().copied(),
            &mut self.op_dependent_insts,
        );
    }

    pub fn refresh_op_dependent_insts(&mut self) {
        let dfg = &mut self.func.dfg;
        self.op_dependent_vals.clear();
        self.op_dependent_insts.clear();
        self.op_dependent_insts.ensure(dfg.num_insts());
        // Go through all callbacks and their uses
        for (cb, uses) in self.intern.callback_uses.iter_mut_enumerated() {
            // Ff callback is op dependent
            if self.intern.callbacks[cb].op_dependent() {
                // Remove uses that appear in instructions that are not inserted into the layout.
                // Add to op dependent instructions.
                // Add the results of these instructions to op dependent values.
                uses.retain(|&inst| {
                    if self.func.layout.inst_block(inst).is_none() {
                        return false;
                    }
                    self.op_dependent_insts.insert(inst);
                    for &result in dfg.inst_results(inst) {
                        self.op_dependent_vals.push(result);
                    }
                    true
                })
            }
        }
        // Go through parameters, if the corresponding value is not dead and is op dependent
        // (i.e. current, voltage, abstime, ...) add it to op dependent values.
        for (param, &val) in self.intern.params.iter() {
            if !dfg.value_dead(val) && param.op_dependent() {
                self.op_dependent_vals.push(val)
            }
        }

        // Propagate taint
        propagate_taint(
            &self.func,
            &self.dom_tree,
            &self.cfg,
            self.op_dependent_vals.iter().copied(),
            &mut self.op_dependent_insts,
        );
    }
}
