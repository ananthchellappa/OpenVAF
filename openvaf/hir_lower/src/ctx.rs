use ahash::AHashSet;
use hir::{CompilationDB, Node, Parameter, Type, Variable};
use mir::builder::{InsertBuilder, InstBuilder};
use mir::{
    Block, DataFlowGraph, FuncRef, Inst, Opcode, SourceLoc, Value, FALSE, F_ZERO, INFINITY, TRUE,
};
use mir_build::{FuncInstBuilder, FunctionBuilder, Place};
use typed_indexmap::TiSet;

use crate::{
    CallBackKind, HiddenStateKey, HirInterner, ImplicitEquation, ImplicitEquationKind, LimitState,
    ParamKind, PlaceKind,
};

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
    /// Number of random number generators with hidden state (site ids) so far
    pub num_randoms: u32,
    /// Lowering an initializer: random number generators are pure
    pub pure_random: bool,
    /// Site id, body and seed of each `$arandom(constant)` with hidden state
    pub random_seeds: Vec<(u32, hir::Body, hir::ExprId)>,
    /// Number of monitored and named events of event controls lowered so far
    pub num_event_waits: u32,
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
            num_randoms: 0,
            pure_random: false,
            random_seeds: Vec::new(),
            num_event_waits: 0,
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
                PlaceKind::IsVoltageSrc(_) => FALSE,
                PlaceKind::BoundStep => INFINITY,
                PlaceKind::AbsDelayTime(_) => F_ZERO,
                PlaceKind::AbsDelayMax(_) => F_ZERO,
                // transition() is never called conditionally
                PlaceKind::Transition(..) => F_ZERO,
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
        let tracked = !self.no_equations && kind.tracked();
        let func = self.dec_callback(kind);
        let res = self.func.ins().call(func, args);
        if tracked {
            self.intern.callback_uses[func].push(res)
        }
        res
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
            (Some(hi), None) => self.use_param(kind(hi, None)),
            (None, Some(lo)) => {
                let lo = self.use_param(kind(lo, None));
                self.func.ins().fneg(lo)
            }
            // TODO refactor to nice if let binding when stable
            (Some(hi), Some(lo)) => {
                if let Some(inverted) = self.get_param(kind(lo, Some(hi))) {
                    self.func.ins().fneg(inverted)
                } else {
                    self.use_param(kind(hi, Some(lo)))
                }
            }
            (None, None) => F_ZERO,
        }
    }

    /// Start lowering a `$limit` function by allocating a state slot
    /// for the limit call. `probe` is the first argument (voltage or current probe)
    /// to `$limit`.
    ///
    /// The returned limit state *must* be passed to `finish_limit` to ensure corectness
    pub fn start_limit(&mut self, probe: Value) -> LimitState {
        let mut unknown = probe;
        if let Some(inst) = self.func.func.dfg.value_def(unknown).inst() {
            debug_assert_eq!(self.func.func.dfg.insts[inst].opcode(), Opcode::Fneg);
            unknown = self.func.func.dfg.instr_args(inst)[0];
        }
        let dst = self.intern.lim_state.raw.entry(unknown);
        let state = LimitState::from(dst.index());
        // value is a placeholder that will be populated by insert_limit
        dst.or_default().push((F_ZERO, probe != unknown));
        debug_assert!(!self.inside_lim);
        self.inside_lim = true;
        state
    }

    pub fn finish_limit(&mut self, state: LimitState, mut val: Value) -> Value {
        val = self.call1(CallBackKind::StoreLimit(state), &[val]);
        self.intern.lim_state[state].last_mut().unwrap().0 = val;
        debug_assert!(self.inside_lim);
        self.inside_lim = false;
        val
    }

    pub fn implicit_equation(&mut self, kind: ImplicitEquationKind) -> (ImplicitEquation, Value) {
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

    /// Runs `lower_elem` where `index` is the index of an element of an array (of variables
    /// or of parameters), with that element, and `lower_miss` where it is the index of none.
    /// `elems` are the elements of the array with their indices in ascending order
    /// (`hir::ArraySelect`).
    /// The values that the two return are joined. The module finds the element with a
    /// binary search for the index.
    ///
    /// An index outside of the range of the array reads the default of the type and
    /// assigns nothing: Verilog-AMS 2023 says that its array assignments "are a subset of
    /// the requirements of IEEE Std 1800 SystemVerilog" (5.7), and that is what IEEE Std
    /// 1800 gives for a fixed-size array.
    pub fn with_array_element<T: Copy>(
        &mut self,
        index: Value,
        elems: &[(i32, T)],
        lower_elem: &mut dyn FnMut(&mut Self, T) -> Option<Value>,
        lower_miss: &mut dyn FnMut(&mut Self) -> Option<Value>,
    ) -> Option<Value> {
        let (first, last) = (elems[0].0, elems[elems.len() - 1].0);
        debug_assert_eq!(i64::from(last) - i64::from(first) + 1, elems.len() as i64);
        let first = self.iconst(first);
        let cond = self.func.ins().ige(index, first);
        let branches = self.make_cond(cond, |ctx, not_below| {
            if !not_below {
                return lower_miss(ctx);
            }
            let last = ctx.iconst(last);
            let cond = ctx.func.ins().ile(index, last);
            let branches = ctx.make_cond(cond, |ctx, in_range| {
                if in_range {
                    ctx.search_array_element(index, elems, lower_elem)
                } else {
                    lower_miss(ctx)
                }
            });
            ctx.join(branches)
        });
        self.join(branches)
    }

    /// The binary search of `with_array_element` among `elems`, of which `index` is known
    /// to select one.
    fn search_array_element<T: Copy>(
        &mut self,
        index: Value,
        elems: &[(i32, T)],
        lower_elem: &mut dyn FnMut(&mut Self, T) -> Option<Value>,
    ) -> Option<Value> {
        if let [(_, elem)] = *elems {
            return lower_elem(self, elem);
        }
        let (lower, upper) = elems.split_at(elems.len() / 2);
        let first_upper = self.iconst(upper[0].0);
        let cond = self.func.ins().ilt(index, first_upper);
        let branches = self.make_cond(cond, |ctx, is_lower| {
            ctx.search_array_element(index, if is_lower { lower } else { upper }, lower_elem)
        });
        self.join(branches)
    }

    /// The value that the two branches of `make_cond` leave, if they leave one.
    fn join(
        &mut self,
        branches: ((Block, Option<Value>), (Block, Option<Value>)),
    ) -> Option<Value> {
        let ((then_bb, then_val), (else_bb, else_val)) = branches;
        Some(self.func.ins().phi(&[(then_bb, then_val?), (else_bb, else_val?)]))
    }

    /// The value of the element of an array variable that `index` selects when the module
    /// runs: 0, or the empty string, if there is none.
    pub fn read_array_element(&mut self, index: Value, elems: &[(i32, Variable)]) -> Value {
        let ty = elems[0].1.ty(self.db);
        self.with_array_element(
            index,
            elems,
            &mut |ctx, elem| Some(ctx.read_variable(elem)),
            &mut |ctx| Some(ctx.array_miss(&ty)),
        )
        .unwrap()
    }

    /// The value of the element of an array parameter that `index` selects when the
    /// module runs: 0, or the empty string, if there is none.
    pub fn read_param_array_element(&mut self, index: Value, elems: &[(i32, Parameter)]) -> Value {
        let ty = elems[0].1.ty(self.db);
        self.with_array_element(
            index,
            elems,
            &mut |ctx, elem| Some(ctx.use_param(ParamKind::Param(elem))),
            &mut |ctx| Some(ctx.array_miss(&ty)),
        )
        .unwrap()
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
    /// Every element is asked whether the index is its own, one after the other: `if (index
    /// == k) elem_k = val;`. A search like that of a read would be shorter when the module
    /// runs, but it leaves each of the n elements with a value that depends on which of
    /// the n ways through the search was taken: n*n operands in the code that follows,
    /// which no array of some hundred elements compiles with.
    pub fn write_array_element(&mut self, index: Value, elems: &[(i32, Variable)], val: Value) {
        for &(elem_index, elem) in elems {
            let elem_index = self.iconst(elem_index);
            let selected = self.func.ins().ieq(index, elem_index);
            self.make_cond(selected, |ctx, selected| {
                if selected {
                    ctx.def_place(PlaceKind::Var(elem), val);
                }
            });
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
