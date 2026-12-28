use ahash::AHashSet;
use hir::{BranchWrite, CompilationDB, Node, Parameter, StmtId, Type, Variable};
use mir::builder::{InsertBuilder, InstBuilder};
use mir::cursor::{Cursor, FuncCursor};
use mir::{
    Block, DataFlowGraph, FuncRef, Inst, Opcode, SourceLoc, Value, FALSE, F_ZERO, INFINITY, TRUE,
};
use mir_build::{FuncInstBuilder, FunctionBuilder, Place};
use typed_indexmap::TiSet;

use crate::{
    CallBackKind, CallTooDeep, HiddenStateKey, HirInterner, ImplicitEquation, ImplicitEquationKind,
    LimitState, ParamKind, PlaceKind, SetupStatements,
};

/// A call of `$limit` that is being lowered: what [`LoweringCtx::start_limit`] hands to
/// [`LoweringCtx::finish_limit`]
pub struct LimitCall {
    /// The state of the probe that the call limits
    pub state: LimitState,
    /// The place of the call in the list of the calls of its probe
    /// ([`HirInterner::lim_state`])
    entry: usize,
    /// Whether the call stands in an argument of another call of `$limit`
    nested: bool,
}

pub struct LoweringCtx<'a, 'c> {
    pub db: &'a CompilationDB,
    pub func: FunctionBuilder<'c>,
    pub no_equations: bool,
    pub intern: &'a mut HirInterner,
    pub places: TiSet<Place, PlaceKind>,
    tagged_vars: AHashSet<Variable>,
    pub inside_lim: bool,
    /// Compact model: event bodies (`@(initial_step)`) run in every evaluation.
    /// Otherwise they are gated on their events.
    pub compact: bool,
    /// We create a dedicated callback for each noise source
    /// by giving each callback a unique index. Kind of ineffcient
    /// but necessary to avoid accidental correlation/opimization.
    /// For example white_noise(x) - white_noise(x) is not zero.
    pub num_noise_sources: u32,
    /// Number of `slew()` call sites with hidden state lowered so far
    pub num_slews: u32,
    /// Number of `idt(expr, ic, assert)` call sites lowered so far
    pub num_idt_offsets: u32,
    /// Number of `last_crossing()` call sites with hidden state lowered so far
    pub num_last_crossings: u32,
    /// Number of `transition()` call sites with hidden state lowered so far
    pub num_transitions: u32,
    /// The transition time of the `` `default_transition `` directive that precedes the
    /// module (`Module::default_transition`)
    pub default_transition: Option<f64>,
    /// The collapse hints that were lowered: the branch, the nodes of the hint, and the
    /// call
    pub hints: Vec<(BranchWrite, Node, Option<Node>, Inst)>,
    /// The branches that a flow of zero was contributed to (`I(a, b) <+ 0;`).
    ///
    /// "contributing a flow to a branch which already has a value retained for the potential
    /// results in the potential being discarded and the branch being converted to a flow
    /// source" (Verilog-AMS 2023, 5.6.1.3), and a flow of zero is the standard's statement
    /// of an open switch (`if (closed) V(p,n) <+ 0; else I(p,n) <+ 0;`, same section). The
    /// collapse hint of a branch with a potential of zero and a flow of zero
    /// (`V(a, b) <+ 0; if (open) I(a, b) <+ 0;`) is not where its potential of zero is but
    /// at the end of the analog block, under `PlaceKind::IsTie`: the simulator makes one
    /// node of the two nets where the branch is closed at the set-up of the instance, and
    /// none where that depends on the solution (the hint is no part of the set-up then).
    ///
    /// Any other flow behind a potential of zero leaves the hint as it is: the nets are one
    /// node, the flow is nothing, and models are written for that.
    pub opened: Vec<BranchWrite>,
    /// The branches that a potential was contributed to that is not the literal zero: the
    /// sources of potential of the module
    pub potentials: Vec<BranchWrite>,
    /// Number of random number generators with hidden state (site ids) so far
    pub num_randoms: u32,
    /// Lowering an initializer: random number generators are pure
    pub pure_random: bool,
    /// Site id, body and seed of each `$arandom(constant)` with hidden state
    pub random_seeds: Vec<(u32, hir::Body, hir::ExprId)>,
    /// Number of monitored and named events of event controls lowered so far
    pub num_event_waits: u32,
    /// The loops around the statement that is lowered, the innermost last: where its
    /// `break` and its `continue` jump to (Verilog-AMS 2023, 5.11)
    pub(crate) loops: Vec<LoopTargets>,
    /// The analog functions whose bodies are lowered where they are called, the innermost
    /// last: the block that a `return` of the function jumps to. It is made by the first
    /// `return`, so that a function without one is lowered as it was.
    pub(crate) returns: Vec<Option<Block>>,
    /// Lowering the default value or the range of a parameter
    /// ([`HirInterner::insert_param_init`]). It is computed where the model or the instance
    /// is set up, which has kept nothing for the variables of an analog function: each call
    /// starts with their initial values.
    pub(crate) param_value: bool,
    /// Lowering the first value of a variable of the module
    /// ([`Self::lower_var_init`]): a call of an analog function starts with the initial
    /// values of the function's variables there too, and leaves them as they were.
    pub(crate) first_value: bool,
    /// The functions whose variables are getting their initial values for such a call,
    /// the innermost last
    pub(crate) var_inits: Vec<hir::Function>,
    /// Lowering an analog initial block that the set-up of the instance runs: that of a
    /// module with full Verilog-A semantics (`-s`). Without them the block is a part of
    /// every evaluation.
    pub(crate) initial_block: bool,
    /// Lowering, for the set-up of the model, the value or the range of a parameter that
    /// is kept with the instance ([`HirInterner::insert_model_param_init`]). The set-up of
    /// each instance works it out again, with the values of the instance, and it is the
    /// one that runs the system tasks of a function that the value calls: here they are
    /// left out, and `$fatal` leaves the working out of the value.
    pub(crate) model_copy: bool,
    /// The block that a `$fatal` of such a value jumps to, made by the first one
    pub(crate) abandon: Option<Block>,
    /// The parameters whose working out, in the set-up of the model, has such a block: it
    /// may have stopped at a `$fatal` that was taken out. What reads one of them there is
    /// not worked out either ([`Self::read_parameter`]).
    pub(crate) stopped: Vec<Stopped>,
    /// How the statements of the set-up are lowered ([`SetupStatements`])
    pub(crate) setup_statements: SetupStatements,
    /// The statements `@(initial_step) statement` at the top of the analog block, while it
    /// is lowered with [`setup_statements`](Self::setup_statements): the candidates
    pub(crate) setup_candidates: AHashSet<StmtId>,
    /// The statement of the set-up whose body is lowered
    pub(crate) setup_stmt: Option<SetupStmt>,
    /// How many statements and expressions the lowering is in: the calls of `lower_stmt`
    /// and `lower_expr` of `BodyLoweringCtx` that have not returned. The statements of an
    /// analog function are lowered where it is called, so this goes on through the
    /// functions on the way to a call: see [`MAX_CALL_DEPTH`](crate::MAX_CALL_DEPTH).
    pub(crate) depth: u32,
    /// The first call that stands deeper than [`MAX_CALL_DEPTH`](crate::MAX_CALL_DEPTH).
    /// The lowering ends there: no statement and no call of an analog function is lowered
    /// behind it, and what was lowered is of no use. Every function of this crate that
    /// lowers returns it as its error ([`Self::ended`]).
    pub(crate) call_too_deep: Option<CallTooDeep>,
}

/// A parameter whose working out in the set-up of the model may have stopped at a `$fatal`
/// that was taken out ([`LoweringCtx::model_copy`]), and where
pub(crate) struct Stopped {
    pub(crate) param: Parameter,
    /// The block behind the parameter, where it is given and where it is not
    pub(crate) behind: Block,
    /// For "it is given" and for "it is not": the block that leads to `behind`, with the
    /// two blocks that lead to that one if a `$fatal` was taken out there: the one that
    /// worked the value out, and the one of `$fatal` ([`LoweringCtx::join_abandoned`])
    pub(crate) ways: [(Block, Option<(Block, Block)>); 2],
    /// Whether it stopped, as a value in `behind`: made where something first reads the
    /// parameter, so that a parameter that nothing reads is lowered as it was
    pub(crate) flag: Option<Value>,
}

/// What the body of a statement of the set-up did so far ([`SetupStatements`])
pub(crate) struct SetupStmt {
    /// The body is lowered for its values, which are computed in every evaluation: without
    /// its system tasks. Otherwise for its system tasks, under the flag of the event.
    pub(crate) values_only: bool,
    /// The variables that the body assigned, in the order of their first assignments
    pub(crate) written: Vec<Place>,
    /// The number of system tasks that were left out
    pub(crate) tasks: u32,
    /// Whether the body has something that must run at the event only and that is no
    /// system task
    pub(crate) refused: bool,
}

/// Where the jumps of a loop go
pub(crate) struct LoopTargets {
    /// `break`: the block behind the loop
    pub(crate) break_to: Block,
    /// `continue`: the block in which the next pass begins. For a `while` loop that is the
    /// block of its condition. A `for` loop has its step in front of the condition and a
    /// `repeat` loop the count of its passes: the block for them is made by the first
    /// `continue`, so that a loop without one is lowered as it was.
    pub(crate) continue_to: Option<Block>,
}

impl<'a, 'c> LoweringCtx<'a, 'c> {
    pub fn new(
        db: &'a CompilationDB,
        func: FunctionBuilder<'c>,
        no_equations: bool,
        intern: &'a mut HirInterner,
    ) -> Self {
        Self {
            db,
            func,
            no_equations,
            places: TiSet::default(),
            tagged_vars: AHashSet::default(),
            inside_lim: false,
            compact: true,
            intern,
            num_noise_sources: 0,
            num_slews: 0,
            num_idt_offsets: 0,
            num_last_crossings: 0,
            num_transitions: 0,
            default_transition: None,
            hints: Vec::new(),
            opened: Vec::new(),
            potentials: Vec::new(),
            num_randoms: 0,
            pure_random: false,
            random_seeds: Vec::new(),
            num_event_waits: 0,
            loops: Vec::new(),
            returns: Vec::new(),
            param_value: false,
            first_value: false,
            var_inits: Vec::new(),
            initial_block: false,
            model_copy: false,
            abandon: None,
            stopped: Vec::new(),
            setup_statements: SetupStatements::default(),
            setup_candidates: AHashSet::default(),
            setup_stmt: None,
            depth: 0,
            call_too_deep: None,
        }
    }

    /// `lowered`, unless the lowering ended at a call that stands too deep
    /// ([`Self::call_too_deep`])
    pub(crate) fn ended<T>(&self, lowered: T) -> Result<T, CallTooDeep> {
        match self.call_too_deep {
            Some(call) => Err(call),
            None => Ok(lowered),
        }
    }

    pub fn with_tagged_vars(mut self, vars: AHashSet<Variable>) -> Self {
        self.tagged_vars = vars;
        self
    }

    /// This function should be used for reading variables to correctly
    /// handle value tagging
    pub fn read_variable(&mut self, var: Variable) -> Value {
        let place = self.dec_place(PlaceKind::Var(var));
        let mut val = self.func.use_var(place);
        if self.tagged_vars.contains(&var) {
            val = self.func.ins().optbarrier(val);
            self.intern.tagged_reads.insert(val, var);
        }
        val
    }

    /// Defclares a mutable memory locations (places) which will
    /// be translated to SSA (phi stmts where necessary) automatically.
    /// If the requested memory location already exists then that place
    /// will be returned. Otherwise a new memory slot is created an
    /// the place is initialized in the function entry (if necessary)
    pub fn dec_place(&mut self, kind: PlaceKind) -> Place {
        let (place, inserted) = self.places.ensure(kind);
        if inserted {
            let init = match kind {
                // always initialized
                PlaceKind::FunctionReturn { .. }
                | PlaceKind::FunctionArg { .. }
                | PlaceKind::Param(_)
                | PlaceKind::ParamMin(_)
                | PlaceKind::ParamMax(_) => return place,

                PlaceKind::Var(var) => {
                    self.use_param(ParamKind::HiddenState(HiddenStateKey::Var(var)))
                }
                // keeps its previous value if the call site is not executed
                PlaceKind::SlewOutput(i) => {
                    self.use_param(ParamKind::HiddenState(HiddenStateKey::Slew(i)))
                }
                PlaceKind::LastCrossingOutput(i, slot) => {
                    self.use_param(ParamKind::HiddenState(HiddenStateKey::LastCrossing(i, slot)))
                }
                PlaceKind::RandomOutput(i) => {
                    self.use_param(ParamKind::HiddenState(HiddenStateKey::Random(i)))
                }
                PlaceKind::IdtOffsetOutput(i) => {
                    self.use_param(ParamKind::HiddenState(HiddenStateKey::IdtOffset(i)))
                }
                PlaceKind::ImplicitResidual { .. }
                | PlaceKind::Contribute { .. }
                | PlaceKind::ReactRef(_) => F_ZERO,
                PlaceKind::CollapseImplicitEquation(_) => TRUE,
                PlaceKind::IsVoltageSrc(_)
                | PlaceKind::IsTie(_)
                | PlaceKind::IsVoltageSrcOrTie(_)
                | PlaceKind::FlowRead(_)
                | PlaceKind::CollapseFlow(_)
                | PlaceKind::PotentialContributed(_) => FALSE,
                PlaceKind::BoundStep => INFINITY,
                PlaceKind::AbsDelayTime(_) => F_ZERO,
                PlaceKind::AbsDelayMax(_) => F_ZERO,
                // transition() is never called conditionally
                PlaceKind::Transition(..) => F_ZERO,
                // defined where a statement of the set-up ends: at the top of the block
                PlaceKind::InitialStepValue(_) | PlaceKind::InitialStepEntry(_) => F_ZERO,
                // an event control that is not reached stores no arguments
                PlaceKind::EventArg(..) => F_ZERO,
                // not raised unless a statement that triggers the event runs
                PlaceKind::EventRaised(_) => F_ZERO,
                // not reached unless the event control runs
                PlaceKind::EventReached { .. } => FALSE,
                PlaceKind::HiddenStateInit(_) | PlaceKind::RandomInit(_) => {
                    unreachable!("{kind:?} is not a place")
                }
            };
            let entry = self.func.func.layout.entry_block().unwrap();
            self.func.def_var_at(place, init, entry);
        }
        place
    }

    pub fn def_place(&mut self, kind: PlaceKind, val: Value) {
        let place = self.dec_place(kind);
        if let Some(stmt) = &mut self.setup_stmt {
            match kind {
                PlaceKind::Var(_) => {
                    if !stmt.written.contains(&place) {
                        stmt.written.push(place)
                    }
                }
                // the values of an analog function that is lowered where it is called
                PlaceKind::FunctionReturn(_) | PlaceKind::FunctionArg(_) => (),
                // the bound of the time step, the trigger of a named event, the state of
                // a random number generator ...: at the event only
                _ => stmt.refused = true,
            }
        }
        self.func.def_var(place, val)
    }

    pub fn use_place(&mut self, kind: PlaceKind) -> Value {
        let place = self.dec_place(kind);
        self.func.use_var(place)
    }

    /// Determines if a mutable memory location (places) exists.
    /// If that location exists the corresponding place is returned
    /// otherwise returns `None`
    pub fn get_place(&self, kind: PlaceKind) -> Option<Place> {
        self.places.index(&kind)
    }

    /// Defines a new parameter (if not already present) and returns its value
    pub fn use_param(&mut self, kind: ParamKind) -> Value {
        let len = self.intern.params.len();
        let entry = self.intern.params.raw.entry(kind);
        *entry.or_insert_with(|| self.func.func.dfg.make_param(len.into()))
    }

    pub fn def_param(&mut self, kind: ParamKind, val: Value) {
        self.intern.params.insert(kind, val);
    }

    pub fn def_output(&mut self, kind: PlaceKind, val: Value) {
        self.intern.outputs.insert(kind, val.into());
    }

    pub fn get_param(&mut self, kind: ParamKind) -> Option<Value> {
        self.intern.params.get(&kind).copied()
    }

    pub fn unwrap_node(&mut self, val: Value) -> Node {
        let param = self.dfg().value_def(val).unwrap_param();
        self.intern.params.get_index(param).unwrap().0.unwrap_pot_node()
    }

    pub fn call1(&mut self, kind: CallBackKind, args: &[Value]) -> Value {
        let inst = self.call(kind, args);
        self.dfg().first_result(inst)
    }

    pub fn call(&mut self, kind: CallBackKind, args: &[Value]) -> Inst {
        // in a statement of the set-up, which computes in every evaluation
        if let Some(stmt) = &mut self.setup_stmt {
            match kind {
                // a system task: left out where the values are computed
                // (`system_task`)
                CallBackKind::Print { .. }
                | CallBackKind::FileWrite { .. }
                | CallBackKind::FileClose
                | CallBackKind::SetRetFlag(_)
                | CallBackKind::Discontinuity { .. } => debug_assert!(!stmt.values_only),
                // a value that reading it does not change
                CallBackKind::SimParam { .. }
                | CallBackKind::SimParamOpt { .. }
                | CallBackKind::SimParamStr { .. }
                | CallBackKind::Analysis
                | CallBackKind::StrFormat { .. }
                | CallBackKind::ScanCount
                | CallBackKind::ScanInt
                | CallBackKind::ScanReal
                | CallBackKind::ScanStr
                | CallBackKind::Derivative(_)
                | CallBackKind::NodeDerivative(_) => (),
                // anything else may keep something from one call to the next
                _ => stmt.refused = true,
            }
        }
        let tracked = !self.no_equations && kind.tracked();
        let func = self.dec_callback(kind);
        let res = self.func.ins().call(func, args);
        if tracked {
            self.intern.callback_uses[func].push(res)
        }
        res
    }

    /// Whether a `$simparam` or a `$simparam$str` that is lowered here is a call of the
    /// set-up of the instance ([`CallBackKind::SimParam`]): in the first value of a
    /// variable and in an analog initial block that the set-up runs, also in an analog
    /// function that is called there. Not in the value of a parameter: it is worked out
    /// in a function of its own, in which every call is one of the set-up.
    pub(crate) fn asks_at_setup(&self) -> bool {
        self.first_value || self.initial_block
    }

    /// A system task: a call that tells the simulator something and gives no value (a
    /// line of text, a discontinuity, the end of the run). Left out where a statement of
    /// the set-up is lowered for its values ([`SetupStmt::values_only`]).
    pub fn system_task(&mut self, kind: CallBackKind, args: &[Value]) {
        if !self.leaves_out_system_task() {
            self.call(kind, args);
        }
    }

    /// Whether a system task is left out here, and counts it if it is
    pub fn leaves_out_system_task(&mut self) -> bool {
        if self.model_copy {
            return true;
        }
        match &mut self.setup_stmt {
            Some(stmt) if stmt.values_only => {
                stmt.tasks += 1;
                true
            }
            _ => false,
        }
    }

    /// The block that leaves the working out of the model's copy of a value
    /// ([`Self::model_copy`]): where its `$fatal` jumps to
    pub(crate) fn abandon_block(&mut self) -> Block {
        match self.abandon {
            Some(abandon) => abandon,
            None => {
                let abandon = self.create_block();
                self.abandon = Some(abandon);
                abandon
            }
        }
    }

    /// Whether the working out of `param` stopped at a `$fatal` that was taken out, as a
    /// value of the set-up of the model: `None` for a parameter that has no such `$fatal`
    fn was_stopped(&mut self, param: Parameter) -> Option<Value> {
        let at = self.stopped.iter().position(|it| it.param == param)?;
        let Stopped { behind, ways, flag, .. } = self.stopped[at];
        if flag.is_some() {
            return flag;
        }
        let func = &mut *self.func.func;
        let ways = ways.map(|(way, left)| match left {
            Some((worked, abandon)) => {
                let mut pos = FuncCursor::new(func).at_first_insertion_point(way);
                (way, pos.ins().phi(&[(worked, FALSE), (abandon, TRUE)]))
            }
            None => (way, FALSE),
        });
        let flag = FuncCursor::new(func).at_first_insertion_point(behind).ins().phi(&ways);
        self.stopped[at].flag = Some(flag);
        Some(flag)
    }

    /// Leaves the working out of the model's copy of a value where `stopped` holds, as a
    /// `$fatal` does
    fn abandon_if(&mut self, stopped: Value) {
        let abandon = self.abandon_block();
        let next = self.create_block();
        self.ins().br(stopped, abandon, next);
        self.seal_block(next);
        self.switch_to_block(next);
    }

    /// The value of the parameter `param` that a value reads. In the model's copy of a
    /// value ([`Self::model_copy`]) the working out ends at the read, as at a `$fatal`, if
    /// that of `param` stopped at a `$fatal` that was taken out: the author of the module
    /// put the `$fatal` there so that nothing sees such a value, and the zero that the
    /// model keeps for it is none that a loop of a function was written for. The set-up
    /// of the instance, which works every value out again, ends at the `$fatal` itself.
    pub fn read_parameter(&mut self, param: Parameter) -> Value {
        if self.model_copy {
            if let Some(stopped) = self.was_stopped(param) {
                self.abandon_if(stopped);
            }
        }
        self.use_param(ParamKind::Param(param))
    }

    /// Behind the model's copy of a value ([`Self::model_copy`]): the block that its
    /// `$fatal`s jumped to, if there is one, meets what worked the value out. Returns the
    /// two blocks that lead to where the lowering goes on: that one, and the one of `$fatal`.
    pub(crate) fn join_abandoned(&mut self) -> Option<(Block, Block)> {
        let abandon = self.abandon.take()?;
        let worked = self.current_block();
        let done = self.create_block();
        self.ins().jump(done);
        self.switch_to_block(abandon);
        self.seal_block(abandon);
        self.ins().jump(done);
        self.switch_to_block(done);
        self.seal_block(done);
        Some((worked, abandon))
    }

    /// The number of a new call of `$table_model`: an instance keeps the samples of each
    /// call on their own (see [`CallBackKind::TableLocate`])
    pub fn new_table_site(&mut self) -> u32 {
        let sites = self
            .intern
            .callbacks
            .raw
            .iter()
            .filter(|kind| matches!(kind, CallBackKind::TableLocate { .. }));
        sites.count() as u32
    }

    /// The number of a new `$monitor` or `$fmonitor`, from 0 in the order in which the
    /// tasks are lowered ([`DisplayKind::Monitor`](crate::fmt::DisplayKind::Monitor)). A
    /// task that is left out ([`Self::leaves_out_system_task`]) uses no number up.
    pub fn new_monitor_site(&mut self) -> u32 {
        let monitors = self.intern.callbacks.raw.iter().filter_map(CallBackKind::monitor_site);
        monitors.count() as u32
    }

    pub fn dec_callback(&mut self, kind: CallBackKind) -> FuncRef {
        let data = kind.signature();
        let (func_ref, changed) = self.intern.callbacks.ensure(kind);
        if changed {
            self.intern.callback_uses.push(Vec::new());
            let sig = self.func.func.import_function(data);
            debug_assert_eq!(func_ref, sig);
        }
        func_ref
    }

    /// Whether a contribution to the branch, of a potential or of a flow, was lowered
    pub fn contributes_to(&self, dst: BranchWrite) -> bool {
        [true, false].into_iter().any(|voltage_src| {
            self.get_place(PlaceKind::Contribute { dst, reactive: false, voltage_src }).is_some()
        })
    }

    pub fn node(&self, node: Node) -> Option<Node> {
        if node.is_gnd(self.db) {
            None
        } else {
            Some(node)
        }
    }

    pub fn nodes(
        &mut self,
        hi: Node,
        lo: Option<Node>,
        kind: impl Fn(Node, Option<Node>) -> ParamKind,
    ) -> Value {
        let hi = self.node(hi);
        let lo = lo.and_then(|lo| self.node(lo));
        match (hi, lo) {
            (Some(hi), None) => self.read_param(kind(hi, None)),
            (None, Some(lo)) => {
                let lo = self.read_param(kind(lo, None));
                self.func.ins().fneg(lo)
            }
            (Some(hi), Some(lo)) => {
                let forward = kind(hi, Some(lo));
                let reverse = kind(lo, Some(hi));
                // "There shall be at most one unnamed branch between any two nets"
                // (Verilog-AMS 2023, 3.12): its flow has one direction, that of the first
                // contribution to the branch or of the first probe of the flow, whichever
                // comes first, and a probe in the other direction is the negative of it.
                // A source of potential makes no parameter for its flow, so the branch is
                // asked for its contributions as well.
                let reversed = self.get_param(reverse).is_some()
                    || (matches!(reverse, ParamKind::Current(_))
                        && self.get_param(forward).is_none()
                        && self.contributes_to(BranchWrite::Unnamed { hi: lo, lo: Some(hi) }));
                if reversed {
                    let inverted = self.read_param(reverse);
                    self.func.ins().fneg(inverted)
                } else {
                    self.read_param(forward)
                }
            }
            (None, None) => F_ZERO,
        }
    }

    /// The parameter of a probe that is read here: the flow of a branch is marked as read
    /// (`PlaceKind::FlowRead`)
    pub fn read_param(&mut self, kind: ParamKind) -> Value {
        if let ParamKind::Current(flow) = kind {
            if let Ok(branch) = BranchWrite::try_from(flow) {
                self.def_place(PlaceKind::FlowRead(branch), TRUE);
            }
        }
        self.use_param(kind)
    }

    /// Start lowering a `$limit` function by allocating a state slot
    /// for the limit call. `probe` is the first argument (voltage or current probe)
    /// to `$limit`.
    ///
    /// The returned call *must* be passed to `finish_limit` to ensure corectness.
    ///
    /// An argument of the call may be a call of `$limit` again, which is started and
    /// finished in between. It behaves as the same call in a statement before this one:
    /// each call has an entry of its own in the list of its probe.
    pub fn start_limit(&mut self, probe: Value) -> LimitCall {
        if let Some(stmt) = &mut self.setup_stmt {
            stmt.refused = true;
        }
        let mut unknown = probe;
        if let Some(inst) = self.func.func.dfg.value_def(unknown).inst() {
            debug_assert_eq!(self.func.func.dfg.insts[inst].opcode(), Opcode::Fneg);
            unknown = self.func.func.dfg.instr_args(inst)[0];
        }
        let dst = self.intern.lim_state.raw.entry(unknown);
        let state = LimitState::from(dst.index());
        let calls = dst.or_default();
        let entry = calls.len();
        // value is a placeholder that will be populated by finish_limit
        calls.push((F_ZERO, probe != unknown));
        let nested = std::mem::replace(&mut self.inside_lim, true);
        LimitCall { state, entry, nested }
    }

    pub fn finish_limit(&mut self, call: LimitCall, mut val: Value) -> Value {
        val = self.call1(CallBackKind::StoreLimit(call.state), &[val]);
        // not the last entry of the list: a call in an argument has made one behind it
        self.intern.lim_state[call.state][call.entry].0 = val;
        debug_assert!(self.inside_lim);
        self.inside_lim = call.nested;
        val
    }

    pub fn implicit_equation(&mut self, kind: ImplicitEquationKind) -> (ImplicitEquation, Value) {
        if let Some(stmt) = &mut self.setup_stmt {
            stmt.refused = true;
        }
        let equation = self.intern.implicit_equations.push_and_get_key(kind);
        let place = self.dec_place(PlaceKind::CollapseImplicitEquation(equation));
        self.func.def_var(place, FALSE);
        let val = self.use_param(ParamKind::ImplicitUnknown(equation));
        (equation, val)
    }

    pub fn def_resist_residual(&mut self, residual_val: Value, equation: ImplicitEquation) {
        let place = PlaceKind::ImplicitResidual { equation, reactive: false };
        let place = self.dec_place(place);
        self.func.def_var(place, residual_val);
    }

    pub fn def_react_residual(&mut self, residual_val: Value, equation: ImplicitEquation) {
        let place = PlaceKind::ImplicitResidual { equation, reactive: true };
        let place = self.dec_place(place);
        self.func.def_var(place, residual_val);
    }

    /// Defines the reference of what `equation` stores, for an equation whose
    /// reactive residual is its unknown: the unknown minus `reference` is the
    /// result of the call that made the equation (see [`PlaceKind::ReactRef`])
    pub fn def_react_ref(&mut self, reference: Value, equation: ImplicitEquation) {
        self.def_place(PlaceKind::ReactRef(equation), reference);
    }

    pub fn insert_cast(&mut self, val: Value, src: &Type, dst: &Type) -> Value {
        let op = match (dst, src) {
            (Type::Real, Type::Integer) => Opcode::IFcast,
            (Type::Integer, Type::Real) => Opcode::FIcast,
            (Type::Bool, Type::Real) => Opcode::FBcast,
            (Type::Real, Type::Bool) => Opcode::BFcast,
            (Type::Integer, Type::Bool) => Opcode::BIcast,
            (Type::Bool, Type::Integer) => Opcode::IBcast,
            (Type::Array { .. }, Type::EmptyArray) | (Type::EmptyArray, Type::Array { .. }) => {
                return val
            }
            _ => unreachable!("unknown cast found  {:?} -> {:?}", src, dst),
        };
        let inst = self.func.ins().unary(op, val).0;
        self.func.func.dfg.first_result(inst)
    }

    /// The value among `vals` that `index` selects when the module runs, and `miss` if it
    /// selects none. `vals` are the values of the elements of an array (of variables or of
    /// parameters) with their indices in ascending order (`hir::ArraySelect`), read where
    /// this is called. The module finds the element with a binary search for the index.
    ///
    /// An index outside of the range of the array reads the default of the type and
    /// assigns nothing: Verilog-AMS 2023 says that its array assignments "are a subset of
    /// the requirements of IEEE Std 1800 SystemVerilog" (5.7), and that is what IEEE Std
    /// 1800 gives for a fixed-size array.
    ///
    /// The search is as many blocks as the array has elements, and none of them defines a
    /// place. That is declared (`FunctionBuilder::declare_bypass`): the places that are
    /// read after the search, the elements of every array among them, are otherwise each
    /// looked up through each of these blocks.
    fn select_array_element(&mut self, index: Value, vals: &[(i32, Value)], miss: Value) -> Value {
        let (first, last) = (vals[0].0, vals[vals.len() - 1].0);
        debug_assert_eq!(i64::from(last) - i64::from(first) + 1, vals.len() as i64);
        let entry = self.func.current_block();
        let defs = self.func.num_defs();
        let first = self.iconst(first);
        let cond = self.func.ins().ige(index, first);
        let val = self.make_select(cond, |ctx, not_below| {
            if !not_below {
                return miss;
            }
            let last = ctx.iconst(last);
            let cond = ctx.func.ins().ile(index, last);
            ctx.make_select(cond, |ctx, in_range| {
                if in_range {
                    ctx.search_array_element(index, vals)
                } else {
                    miss
                }
            })
        });
        debug_assert_eq!(defs, self.func.num_defs());
        self.func.declare_bypass(entry);
        val
    }

    /// The binary search of `select_array_element` among `vals`, of which `index` is known
    /// to select one.
    fn search_array_element(&mut self, index: Value, vals: &[(i32, Value)]) -> Value {
        if let [(_, val)] = *vals {
            return val;
        }
        let (lower, upper) = vals.split_at(vals.len() / 2);
        let first_upper = self.iconst(upper[0].0);
        let cond = self.func.ins().ilt(index, first_upper);
        self.make_select(cond, |ctx, is_lower| {
            ctx.search_array_element(index, if is_lower { lower } else { upper })
        })
    }

    /// The position that `indices` select in an array with the ranges `dims` when the
    /// module runs: an array with more than one range (`x[i][j]`), whose elements stand in
    /// the order of its patterns, so that the last index runs first. `-1` if an index is
    /// outside of its range: such an element reads the default of the type and assigns
    /// nothing, as for one range (`select_array_element`), and that for each range on its
    /// own (`x[0][3]` of `real x[0:1][0:2];` is no element, not `x[1][0]`).
    ///
    /// No block: the position is `in_range*(position + 1) - 1`, with integers that wrap.
    pub fn array_position(&mut self, indices: &[Value], dims: &[(i32, i32)]) -> Value {
        debug_assert_eq!(indices.len(), dims.len());
        let zero = self.iconst(0);
        let one = self.iconst(1);
        let mut pos = zero;
        let mut in_range = one;
        for (&index, &(left, right)) in indices.iter().zip(dims) {
            let len = left.abs_diff(right) + 1;
            // the place in this range, counted from its left bound
            let ascends = left <= right;
            let left = self.iconst(left);
            let at = if ascends {
                self.func.ins().isub(index, left)
            } else {
                self.func.ins().isub(left, index)
            };
            let last = self.iconst((len - 1) as i32);
            let not_below = self.func.ins().ige(at, zero);
            let not_above = self.func.ins().ile(at, last);
            let not_below = self.func.ins().bicast(not_below);
            let not_above = self.func.ins().bicast(not_above);
            in_range = self.func.ins().iand(in_range, not_below);
            in_range = self.func.ins().iand(in_range, not_above);
            let len = self.iconst(len as i32);
            pos = self.func.ins().imul(pos, len);
            pos = self.func.ins().iadd(pos, at);
        }
        let pos = self.func.ins().iadd(pos, one);
        let pos = self.func.ins().imul(in_range, pos);
        self.func.ins().isub(pos, one)
    }

    /// The value of the element of an array variable that `index` selects when the module
    /// runs: 0, or the empty string, if there is none.
    pub fn read_array_element(&mut self, index: Value, elems: &[(i32, Variable)]) -> Value {
        let ty = elems[0].1.ty(self.db);
        let vals: Vec<_> = elems
            .iter()
            .map(|&(elem_index, elem)| (elem_index, self.read_variable(elem)))
            .collect();
        let miss = self.array_miss(&ty);
        self.select_array_element(index, &vals, miss)
    }

    /// The value of the element of an array parameter that `index` selects when the
    /// module runs: 0, or the empty string, if there is none.
    pub fn read_param_array_element(&mut self, index: Value, elems: &[(i32, Parameter)]) -> Value {
        let ty = elems[0].1.ty(self.db);
        if self.model_copy {
            // the element that the index selects is the one that is read
            // ([`Self::read_parameter`])
            let flags: Vec<_> = elems
                .iter()
                .map(|&(elem_index, elem)| (elem_index, self.was_stopped(elem)))
                .collect();
            if flags.iter().any(|(_, flag)| flag.is_some()) {
                let flags: Vec<_> = flags
                    .iter()
                    .map(|&(elem_index, flag)| (elem_index, flag.unwrap_or(FALSE)))
                    .collect();
                let stopped = self.select_array_element(index, &flags, FALSE);
                self.abandon_if(stopped);
            }
        }
        let vals: Vec<_> = elems
            .iter()
            .map(|&(elem_index, elem)| (elem_index, self.use_param(ParamKind::Param(elem))))
            .collect();
        let miss = self.array_miss(&ty);
        self.select_array_element(index, &vals, miss)
    }

    /// What an index outside of the range of an array of `ty` reads.
    fn array_miss(&mut self, ty: &Type) -> Value {
        match ty {
            Type::Real => self.fconst(0.0),
            Type::Integer => self.iconst(0),
            Type::String => self.sconst(""),
            ty => unreachable!("an array of {ty:?}"),
        }
    }

    /// Assigns `val` to the element of an array variable that `index` selects when the
    /// module runs, to nothing if there is none.
    ///
    /// Every element gets a new value: `val` if the index is its own, else the value that
    /// it has (`elem_k = index == k ? val : elem_k`). The values that the elements have
    /// are read before the first of these choices and the new ones are assigned after the
    /// last: between the two no place is defined, which is declared as for a read
    /// (`select_array_element`). With an assignment under each condition the value of an
    /// element after the n conditions is looked up through each of them, for each
    /// element that is read later.
    ///
    /// A search like that of a read would not be shorter: each of the n elements has a
    /// new value that depends on the index. Halving the array down to runs of some
    /// elements and choosing only in the run that the index is in was tried (runs of 64,
    /// 256 and 1024): the code generator then needs a third of the memory and three to
    /// seven times the time for an array of 4000 elements. Its cost is why the array of
    /// such an assignment has at most `hir_def::item_tree::MAX_ARRAY_INDEX_LEN` elements.
    pub fn write_array_element(&mut self, index: Value, elems: &[(i32, Variable)], val: Value) {
        let old_vals: Vec<_> =
            elems.iter().map(|&(_, elem)| self.use_place(PlaceKind::Var(elem))).collect();
        let entry = self.func.current_block();
        let defs = self.func.num_defs();
        let new_vals: Vec<_> = elems
            .iter()
            .zip(old_vals)
            .map(|(&(elem_index, _), old_val)| {
                let elem_index = self.iconst(elem_index);
                let selected = self.func.ins().ieq(index, elem_index);
                self.make_select(selected, |_, selected| if selected { val } else { old_val })
            })
            .collect();
        debug_assert_eq!(defs, self.func.num_defs());
        self.func.declare_bypass(entry);
        for (&(_, elem), new_val) in elems.iter().zip(new_vals) {
            self.def_place(PlaceKind::Var(elem), new_val);
        }
    }

    pub fn make_select(
        &mut self,
        cond: Value,
        lower_branch: impl FnMut(&mut Self, bool) -> Value,
    ) -> Value {
        let (then_src, else_src) = self.make_cond(cond, lower_branch);

        self.func.ins().phi(&[then_src, else_src])
    }

    pub fn make_cond<T>(
        &mut self,
        cond: Value,
        mut lower_branch: impl FnMut(&mut Self, bool) -> T,
    ) -> ((Block, T), (Block, T)) {
        let then_dst = self.func.create_block();
        let else_dst = self.func.create_block();
        let next_bb = self.func.create_block();

        self.func.ensure_inserted_block();
        let entry = self.func.current_block();
        let defs = self.func.num_defs();
        self.func.ins().br(cond, then_dst, else_dst);
        self.func.seal_block(then_dst);
        self.func.seal_block(else_dst);

        self.func.switch_to_block(then_dst);
        self.func.ensure_inserted_block();
        let then_val = lower_branch(self, true);
        self.func.ins().jump(next_bb);
        let then_tail = self.func.current_block();

        self.func.switch_to_block(else_dst);
        self.func.ensure_inserted_block();
        let else_val = lower_branch(self, false);
        self.func.ins().jump(next_bb);
        let else_tail = self.func.current_block();

        self.func.switch_to_block(next_bb);
        self.func.ensure_inserted_block();
        self.func.seal_block(next_bb);
        // every way to it leads through the condition: a variable that neither branch
        // assigned is looked up there
        self.func.declare_bypass_except(entry, defs);

        ((then_tail, then_val), (else_tail, else_val))
    }

    pub(crate) fn get_srcloc(&self) -> SourceLoc {
        self.func.get_srcloc()
    }

    pub(crate) fn set_srcloc(&mut self, loc: SourceLoc) {
        self.func.set_srcloc(loc)
    }

    pub(crate) fn ins(&mut self) -> InsertBuilder<'_, FuncInstBuilder<'_, 'c>> {
        self.func.ins()
    }

    pub fn fconst(&mut self, val: f64) -> Value {
        self.func.fconst(val)
    }

    pub fn iconst(&mut self, val: i32) -> Value {
        self.func.iconst(val)
    }

    pub fn sconst(&mut self, val: &str) -> Value {
        self.func.sconst(val)
    }

    pub(crate) fn create_block(&mut self) -> Block {
        self.func.create_block()
    }

    pub(crate) fn switch_to_block(&mut self, bb: Block) {
        self.func.switch_to_block(bb)
    }

    pub(crate) fn seal_block(&mut self, bb: Block) {
        self.func.seal_block(bb)
    }

    pub(crate) fn dfg(&self) -> &DataFlowGraph {
        &self.func.func.dfg
    }

    pub(crate) fn dfg_mut(&mut self) -> &mut DataFlowGraph {
        &mut self.func.func.dfg
    }

    pub(crate) fn ensured_sealed(&mut self) {
        self.func.ensured_sealed()
    }

    pub(crate) fn current_block(&self) -> Block {
        self.func.current_block()
    }
}
