use std::hash::BuildHasherDefault;
use std::iter::FilterMap;

use ahash::{AHashMap, AHashSet};
use bitset::HybridBitSet;
pub use callbacks::{
    CallBackKind, NoiseTable, ParamInfoKind, RandomGen, RetFlag, TABLE_STORE_VALS,
};
use hir::{
    Branch, BranchWrite, CompilationDB, Module, MonitoredEvent, NamedEvent, Node, ParamSysFun,
    Parameter, StmtId, Type, Variable,
};
use indexmap::IndexMap;
use lasso::Rodeo;
use mir::builder::InstBuilder;
use mir::{DataFlowGraph, FuncRef, Function, Inst, KnownDerivatives, Param, Unknown, Value};
use mir_build::{FunctionBuilder, FunctionBuilderContext, RetBuilder};
use rustc_hash::FxHasher;
use stdx::packed_option::PackedOption;
use stdx::{impl_debug_display, impl_idx_from};
use syntax::sourcemap::FileSpan;
use typed_index_collections::TiVec;
use typed_indexmap::{map, TiMap, TiSet};

use crate::body::BodyLoweringCtx;
use crate::ctx::LoweringCtx;

macro_rules! match_signature {
    ($signature:ident: $($case:ident $(| $extra_case:ident)* => $res:expr),*) => {
        match $signature {
            $($case $(|$extra_case)* => $res,)*
            signature => unreachable!("invalid signature {:?}",signature)
        }

    };
}

mod body;
mod callbacks;
mod ctx;
mod expr;
pub mod fmt;
mod parameters;
mod state;
mod stmt;

/// The deepest level at which the call of an analog function is lowered. A level is a
/// statement or an expression that the lowering is in: of `analog begin x = f(1.0); end`
/// the block is level 1, the assignment level 2 and the call level 3, and in a function
/// that is called at level L its statement is level L + 1. The value of a parameter and
/// the first value of a variable are level 1.
///
/// The lowering calls itself once for each level, and it lowers the statements of an
/// analog function where the function is called. The limit of the nesting of a source
/// bounds each function, not a chain of them: 25 functions that each call the next one
/// as the first of 9,900 terms of a sum are 247,528 levels and filled the stack of the
/// compile (256 MiB). A call that stands deeper than this is not lowered, the lowering
/// ends there, and the module is not compiled ([`CallTooDeep`]).
///
/// Measured before there was this limit, in a debug build: the heaviest level is a call
/// of an analog function in an argument of a call of one, which filled that stack
/// between 40,003 and 42,003 levels (the call in the index of an output argument) and
/// between 44,003 and 46,003 (in an input argument); calls of `exp` in one another
/// filled it between 66,003 and 68,003 levels, a sum between 198,023 and 247,528. Below
/// the deepest call that is lowered a function adds what the nesting of a source
/// allows: at most 4,998 levels of such calls of `exp`, or 9,995 of a sum. With the
/// limit the compile of the heaviest chain needs 61 MiB of stack for its 10,000 levels,
/// and 81 MiB with such calls of `exp` below them.
pub const MAX_CALL_DEPTH: u32 = 10_000;

/// The first call of an analog function that stands deeper than [`MAX_CALL_DEPTH`], where
/// the lowering ended. What was lowered has the initial value of the function in the
/// place of that call and nothing of what follows it: it is of no use. So this is the
/// error of every function of this crate that lowers ([`MirBuilder::build`] and the
/// functions of [`HirInterner`] that lower into a function that exists), and nothing gets
/// the code without it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CallTooDeep {
    /// The function that is called
    pub function: hir::Function,
    /// The level of the call
    pub level: u32,
    /// Where the call is written
    pub call: Option<FileSpan>,
}

impl CallTooDeep {
    /// What a message says below the error
    pub const NOTE: &'static str = "the compiler puts the statements of an analog function \
                                    where it is called: the levels are the statements and \
                                    expressions around the call, and around the call of each \
                                    function on the way to it";

    /// The error, for the module `module` whose lowering it ended
    pub fn message(&self, db: &CompilationDB, module: &str) -> String {
        Self::message_of(&self.function.name(db), module)
    }

    /// The error of a call of the function `function` in the module `module`
    pub fn message_of(function: &str, module: &str) -> String {
        format!(
            "the call of analog function '{function}' in module '{module}' is nested more than \
             {MAX_CALL_DEPTH} levels deep"
        )
    }

    /// What a message says at the place of the call
    pub fn label(&self) -> String {
        format!("this call is at level {}", self.level)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ImplicitEquationKind {
    Ddt,
    NoiseSrc,
    Idt(IdtKind),
    /// Synthetic input node y_synth for absdelay slot `i`; enforces V(y_synth) = y_expr.
    AbsDelayInput(u32),
    /// Output node z for absdelay slot `i`; its equation row is stamped by the simulator.
    AbsDelayOutput(u32),
    /// Free unknown driven into the LHS branch of indirect branch assignment slot `i`
    /// (`<dst> : <lhs> == <rhs>;`); its equation row enforces `lhs == rhs`.
    IndirectBranch(u32),
    /// State variable `i` of a `laplace_*` transfer-function realization (controllable
    /// canonical form); its reactive/resistive residuals encode `dx_i/dt = ...`.
    LaplaceState(u32),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CurrentKind {
    Branch(Branch),
    Unnamed { hi: Node, lo: Option<Node> },
    Port(Node),
}

impl From<BranchWrite> for CurrentKind {
    fn from(kind: BranchWrite) -> Self {
        match kind {
            BranchWrite::Named(branch) => CurrentKind::Branch(branch),
            BranchWrite::Unnamed { hi, lo } => CurrentKind::Unnamed { hi, lo },
        }
    }
}

impl TryFrom<CurrentKind> for BranchWrite {
    type Error = ();
    fn try_from(kind: CurrentKind) -> Result<BranchWrite, ()> {
        match kind {
            CurrentKind::Branch(branch) => Ok(BranchWrite::Named(branch)),
            CurrentKind::Unnamed { hi, lo } => Ok(BranchWrite::Unnamed { hi, lo }),
            CurrentKind::Port(_) => Err(()),
        }
    }
}

/// A value carried from one evaluation to the next
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum HiddenStateKey {
    Var(Variable),
    /// Output of the `i`-th `slew()` call site
    Slew(u32),
    /// State of the `i`-th `last_crossing()` call site
    LastCrossing(u32, CrossingSlot),
    /// Input of the `i`-th `transition()` call site
    Transition(u32),
    /// Generator state of the random number generator with site id `i`
    /// (`$random()`, `$arandom()`, `$arandom(constant)`)
    Random(u32),
    /// Offset of the `i`-th `idt(expr, ic, assert)` call site: what is subtracted
    /// from the integral to get the result (0 until the result is first held)
    IdtOffset(u32),
}

/// What an entry of the events table describes
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum EventKind {
    /// A monitored event: the call site of an event function in an event expression
    Monitored(MonitoredEvent),
    /// A named event that some statement waits for. All its `@(name)` share the
    /// entry. Its one argument is `raised`, see [`PlaceKind::EventRaised`].
    Named(NamedEvent),
}

impl EventKind {
    /// Number of argument slots that eval stores for the simulator
    pub const fn num_args(self) -> usize {
        match self {
            EventKind::Monitored(kind) => kind.num_args(),
            EventKind::Named(_) => 1,
        }
    }
}

/// An entry of the events table. The compiler only describes the event (kind and
/// arguments), the simulator decides when it occurs and says so with its trigger.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct EventSite {
    pub kind: EventKind,
    /// Bit `i` is set if argument `i` was given
    pub args_given: u32,
    /// Number of the entry when the module was lowered: what [`PlaceKind::EventArg`],
    /// [`PlaceKind::EventReached`] and [`ParamKind::EventTrigger`] name the event by.
    /// It is the index of the entry unless the entry of an event control that is
    /// never reached was removed from the table.
    pub site: u32,
}

/// Slot of a `transition()` call site written by eval
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TransitionSlot {
    /// Time at which a new transition begins (`$abstime + td`), cleared by accept
    /// if no new transition was posted
    Begin,
    /// Rise time
    Rise,
    /// Fall time
    Fall,
    /// Time tolerance
    TimeTol,
    /// Value of the input, stored in the pending slot of its hidden state
    Input,
}

impl TransitionSlot {
    /// Slots stored in the instance data of a `transition()` call site
    /// (the input is hidden state)
    pub const STORED: [TransitionSlot; 4] = [
        TransitionSlot::Begin,
        TransitionSlot::Rise,
        TransitionSlot::Fall,
        TransitionSlot::TimeTol,
    ];
}

/// Hidden state of a `last_crossing()` call site
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CrossingSlot {
    /// Time of the last rising crossing (-1 if none)
    Rising,
    /// Time of the last falling crossing (-1 if none)
    Falling,
    /// Last nonzero value of the input
    LastNonZero,
    /// Value of the input
    Input,
}

impl HiddenStateKey {
    pub fn ty(&self, db: &CompilationDB) -> Type {
        match *self {
            HiddenStateKey::Var(var) => var.ty(db),
            HiddenStateKey::Slew(_)
            | HiddenStateKey::LastCrossing(..)
            | HiddenStateKey::Transition(_)
            | HiddenStateKey::IdtOffset(_) => Type::Real,
            HiddenStateKey::Random(_) => Type::Integer,
        }
    }

    /// The output holding the value at the end of an evaluation
    pub fn output(&self) -> PlaceKind {
        match *self {
            HiddenStateKey::Var(var) => PlaceKind::Var(var),
            HiddenStateKey::Slew(i) => PlaceKind::SlewOutput(i),
            HiddenStateKey::LastCrossing(i, slot) => PlaceKind::LastCrossingOutput(i, slot),
            HiddenStateKey::Transition(i) => PlaceKind::Transition(i, TransitionSlot::Input),
            HiddenStateKey::Random(i) => PlaceKind::RandomOutput(i),
            HiddenStateKey::IdtOffset(i) => PlaceKind::IdtOffsetOutput(i),
        }
    }

    /// Value of the accepted slot after initialization if not zero
    pub fn init_value(&self) -> Option<f64> {
        match *self {
            HiddenStateKey::LastCrossing(_, CrossingSlot::Rising | CrossingSlot::Falling) => {
                Some(-1.0)
            }
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ParamKind {
    Param(Parameter),
    Abstime,
    /// Time step of the current transient step, zero outside transient analysis
    TimeStep,
    EnableIntegration,
    EnableLim,
    InitialStep,
    FinalStep,
    PrevState(LimitState),
    NewState(LimitState),
    Voltage {
        hi: Node,
        lo: Option<Node>,
    },
    Current(CurrentKind),
    Temperature,
    ParamGiven {
        param: Parameter,
    },
    PortConnected {
        port: Node,
    },
    ParamSysFun(ParamSysFun),
    HiddenState(HiddenStateKey),
    /// Output of the `i`-th `transition()` call site, written by the simulator
    TransitionOutput(u32),
    /// Trigger (integer) of the event with the number `site` ([`EventSite::site`]),
    /// written by the simulator: nonzero in an evaluation in which the event occurs
    EventTrigger(u32),
    ImplicitUnknown(ImplicitEquation),
    /// Whether the two nets are one node in this instance: whether the last call of its
    /// set-up has marked their pair. The evaluation reads the word that the set-up keeps
    /// of that; the array of the marks is the simulator's and may hold more. For the flow
    /// of a branch whose potential of zero is not known at the set-up, between two nets
    /// that the potential of zero of another branch makes one node (`sim_back::dae`).
    OneNode {
        hi: Node,
        lo: Option<Node>,
    },
}

impl ParamKind {
    fn unwrap_pot_node(&self) -> Node {
        match self {
            ParamKind::Voltage { hi, lo: None } => *hi,
            _ => unreachable!("called unwrap_pot_node on {:?}", self),
        }
    }

    pub fn op_dependent(&self) -> bool {
        matches!(
            self,
            ParamKind::Voltage { .. }
                | ParamKind::Current(_)
                | ParamKind::ImplicitUnknown(_)
                | ParamKind::Abstime
                | ParamKind::TimeStep
                | ParamKind::EnableIntegration
                | ParamKind::HiddenState(_)
                | ParamKind::TransitionOutput(_)
                | ParamKind::EventTrigger(_)
                | ParamKind::PrevState(_)
                | ParamKind::NewState(_)
                | ParamKind::EnableLim
                | ParamKind::InitialStep
                | ParamKind::FinalStep
                // what the set-up has left for the evaluation: no part of the set-up itself
                | ParamKind::OneNode { .. }
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum IdtKind {
    Basic,
    Ic,
    Assert,
    Modulus,
    ModulusOffset,
}

impl IdtKind {
    pub const fn num_params(self) -> u16 {
        match self {
            IdtKind::Basic => 1,
            IdtKind::Ic => 2,
            IdtKind::Assert | IdtKind::Modulus => 3,
            IdtKind::ModulusOffset => 4,
        }
    }
    pub const fn has_ic(self) -> bool {
        !matches!(self, IdtKind::Basic)
    }

    pub const fn has_assert(self) -> bool {
        matches!(self, IdtKind::Assert)
    }

    pub const fn has_modulus(self) -> bool {
        matches!(self, IdtKind::Modulus | IdtKind::ModulusOffset)
    }

    pub const fn has_offset(self) -> bool {
        matches!(self, IdtKind::ModulusOffset)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PlaceKind {
    Var(Variable),
    FunctionReturn(hir::Function),
    FunctionArg(hir::FunctionArg),
    Contribute {
        dst: BranchWrite,
        reactive: bool,
        voltage_src: bool,
    },
    ImplicitResidual {
        equation: ImplicitEquation,
        reactive: bool,
    },
    CollapseImplicitEquation(ImplicitEquation),
    IsVoltageSrc(BranchWrite),
    /// Whether a potential of zero was contributed to the branch (`V(a, b) <+ 0;`, the
    /// statement of a collapse hint) and no flow of zero behind it (`I(a, b) <+ 0;`, the
    /// statement of an open switch): whether the two nets are one node. No other flow and
    /// no other potential that is contributed to the branch behind it changes this. An
    /// output where `IsVoltageSrcOrTie` is one.
    IsTie(BranchWrite),
    /// Whether the branch is a source of potential, or was made one node by a potential of
    /// zero with a flow contributed to it behind that (`IsVoltageSrc` or `IsTie`).
    ///
    /// "contributing a flow to a branch which already has a value retained for the potential
    /// results in the potential being discarded and the branch being converted to a flow
    /// source" (Verilog-AMS 2023, 5.6.1.3), and `IsVoltageSrc` is that. A potential of zero
    /// is a collapse hint as well: the simulator makes one node of the two nets, where a
    /// flow between them is nothing, and models are written for that (the noise of a series
    /// resistance behind `if (r > 0) I(a, b) <+ V(a, b) / r; else V(a, b) <+ 0;`). Where the
    /// potential of zero stays a branch because the flow into a port is read (see
    /// `sim_back::port_flow`), the branch is what the one node would be: a source of
    /// potential wherever the hint is reached at the set-up of the instance (`IsTie` does
    /// not depend on the solution), of 0 V where a flow was contributed last, which is
    /// where the simulator has the one node (a branch that is a source of potential at the
    /// end is that source, with or without the hint). The same holds for a branch whose
    /// potential of zero is not known at the set-up (`IsTie` depends on the solution, or
    /// on a variable that is kept from one evaluation to the next): the hint is no part of
    /// the set-up, no simulator makes one node of its nets, and the branch is a source of
    /// 0 V while the potential of zero holds. A place of the branches where it is not
    /// `IsVoltageSrc`, and where `IsTie` is not the constant true but in a module that
    /// reads the flow into a port (there the hint does it, at the set-up).
    IsVoltageSrcOrTie(BranchWrite),
    /// Whether a probe of the flow of the branch was reached (`I(a, b)`, `I(br)`).
    ///
    /// A potential of zero is a source of potential, and its flow is what the rest of the
    /// circuit sends through it (the ammeter of the language: `V(a, n) <+ 0;` with
    /// `I(a, n)` read). Where the simulator makes one node of the two nets there is no
    /// branch that the flow is an unknown of. The hint of such a branch is not where its
    /// potential of zero is but at the end of the analog block, where no probe of its flow
    /// was reached: an instance that reads the flow keeps the branch, and one that does not
    /// (`if (r > 0) V(a, n) <+ r * I(a, n); else V(a, n) <+ 0;` without a resistance) has
    /// the one node. A probe under a condition that depends on the solution is not known
    /// at the set-up, and the hint is no part of the set-up then. Never an output: see
    /// `HirInterner::flow_read_ties` for what the equations are built with.
    FlowRead(BranchWrite),
    /// Whether the flow of the branch is no unknown in this instance: the branch is a source
    /// of flow whose flow is read somewhere in the module, its two nets are one node here
    /// (by the potential of zero of another branch between them), and no probe of its flow
    /// was reached.
    ///
    /// The flow of a source of flow that is read is an unknown, and its equation holds with
    /// the one node as well: the flow is what is contributed to the branch, with a potential
    /// of zero across it (`V(br) <+ 0; I(a, n) <+ V(a, n) / r + is; x = I(a, n);` has `is`
    /// in `x`). An instance that reaches no probe of it needs no unknown for it there, and
    /// has none: the simulator takes it away with the one node, as it did in every instance
    /// before (the BSIM4 of VACASK has the three branches of its noise network between a
    /// net and the reference node, a potential of zero there unless the network is used,
    /// and the flows read where it is). An output of the set-up only, as
    /// `CollapseImplicitEquation` is: where it is not known at the set-up, the unknown stays.
    ///
    /// And for a branch with a potential of zero of its own that a potential which is not
    /// the literal zero is contributed to somewhere in the module, or whose flow is read
    /// somewhere in the module, whatever else is contributed to it, where another branch
    /// has a potential of zero between the same two nets, in either order: whether this
    /// branch is the potential of zero at the end of the analog block (`IsTie`; no flag
    /// where that is true whatever is reached). Where the flag is known at the set-up, the
    /// flow is no unknown in an instance in which it holds and that call of the set-up has
    /// marked the pair of the two nets. Where it is not (it depends on the solution), the
    /// unknown stays, and the row of the flow is the flow itself (the flow is zero) only
    /// in an evaluation in which the flag holds, the last set-up of the instance has
    /// marked the pair of the two nets (`ParamKind::OneNode`), and no source of potential
    /// is contributed to the branch (`PotentialContributed`). Everywhere else the row is
    /// the equation of the branch: where the branch is the source beside the potential of
    /// zero of the other one, its flow is what that equation gives.
    CollapseFlow(BranchWrite),
    /// Whether the branch is a source of potential at this point of the evaluation: a
    /// potential that is not the literal zero was contributed to it, and no flow behind
    /// that ("contributing a flow to a branch which already has a value retained for the
    /// potential results in the potential being discarded", Verilog-AMS 2023, 5.6.1.3). A
    /// potential of zero changes nothing of it: "multiple contributions to the same
    /// potential branch or same flow branch will be additive" (5.6.1.3), and it adds
    /// nothing. An output for a branch that has the flag `CollapseFlow` for its potential
    /// of zero: the equations ask it where that potential of zero is not known at the
    /// set-up (`sim_back::dae`).
    PotentialContributed(BranchWrite),
    /// A parameter during param initiliztion is mutable (write default in case its not given)
    Param(Parameter),
    ParamMin(Parameter),
    ParamMax(Parameter),
    BoundStep,
    /// Stores the current value of `td` for absdelay slot `i` into instance data.
    AbsDelayTime(u32),
    /// Stores the raw (unclamped) value of `tdmax` for absdelay slot `i` into instance data.
    AbsDelayMax(u32),
    /// Value of a hidden state variable after the analog initial blocks. Only an
    /// output (never a place), it is stored in the accepted state slot.
    HiddenStateInit(Variable),
    /// Output of the `i`-th `slew()` call site, stored in the pending slot of
    /// its hidden state
    SlewOutput(u32),
    /// New state of the `i`-th `last_crossing()` call site, stored in the
    /// pending slot of its hidden state
    LastCrossingOutput(u32, CrossingSlot),
    /// Slot of the `i`-th `transition()` call site written by eval
    Transition(u32, TransitionSlot),
    /// Argument `arg` of the monitored event with the number `site`
    /// ([`EventSite::site`]) `(site, arg)`, stored by eval for the simulator
    EventArg(u32, u32),
    /// Whether the `wait`-th event of the event controls of the module, in the order
    /// of the source, is reached: false at the start, set where the event control
    /// stands. `site` is the number of the event that it waits for
    /// ([`EventSite::site`]); several event controls can wait for one named event.
    /// It is the constant false at the end exactly when no path leads to the event
    /// control, as in `if (0) begin @(cross(V(in))) x = 1; end`. Nothing stores it:
    /// it tells the compiler which entries the events table needs.
    EventReached {
        site: u32,
        wait: u32,
    },
    /// `raised` of a named event: 1 if a statement that triggers it (`-> name;`) ran
    /// in this evaluation, 0 otherwise. Eval stores it for the simulator as the
    /// argument of the event's entry of the events table. It is no output if no
    /// statement waits for the event (there is no entry then).
    EventRaised(NamedEvent),
    /// New generator state of the random number generator with site id `i`,
    /// stored in the pending slot of its hidden state
    RandomOutput(u32),
    /// Seed of the random number generator with site id `i` given as a constant
    /// (`$arandom(constant)`). Only an output (never a place), init stores it in
    /// the accepted state slot.
    RandomInit(u32),
    /// New offset of the `i`-th `idt(expr, ic, assert)` call site, stored in the
    /// pending slot of its hidden state
    IdtOffsetOutput(u32),
    /// The reference of what the implicit equation stores: its reactive residual
    /// is its unknown, and the unknown minus this value is the result of the call
    /// that made the equation (`idt(expr, ic, assert)`, `idtmod()`). Eval stores it
    /// for the simulator together with the reactive residual
    /// (`MODULEFLAG_REACT_REF` in the header of the osdi crate). 0 where the call
    /// site does not run, like the residuals.
    ReactRef(ImplicitEquation),
    /// The variable behind a statement of the set-up that assigns it, where `sim_back`
    /// asks ([`SetupStatements::asking`]): a value of its own (an `optbarrier` of the
    /// value that the statement computes), so that what reads the variable behind the
    /// statement is told from what reads the value in the statement. Nothing stores it.
    InitialStepValue(Variable),
    /// The value that the variable has in front of that statement, where `sim_back` asks.
    /// Nothing stores it.
    InitialStepEntry(Variable),
}

/// How the statements `@(initial_step) statement` at the top of the analog block are lowered
/// with full Verilog-A semantics (`-s`): the statements of the set-up.
///
/// "initial_step and final_step generate global events on the first and the last point in
/// an analysis respectively." (Verilog-AMS 2023, 5.10.2) A statement of an event runs at the
/// event only, and what it assigns is kept until the event occurs again. Compact models
/// compute in such a statement what follows from the parameters and the temperature, among
/// it the switches that decide which nets are one node. Kept values are not known at the
/// set-up of an instance, so every such switch was a branch with a flow of its own.
///
/// A statement of the set-up computes in every evaluation, and
/// - its system tasks run at the event only (under the flag of the event),
/// - a variable of [`vars`](Self::vars) has the value that the statement computes, and
/// - every other variable that it assigns has that value at the event only, and the value
///   that it had in front of the statement otherwise.
///
/// That is what the standard says where, for each variable of `vars`,
/// - the statement is reached in every evaluation (it stands at the top of the analog
///   block, under no condition and in no loop),
/// - the value is made of nothing but what the set-up knows, so it is the same in every
///   evaluation that follows the first point of the analysis, and
/// - nothing else assigns the variable: in front of the statement the variable has the
///   value that was kept, and at the end of the analog block the value of the statement.
///
/// The value that is kept is then the value that the statement computes again. `sim_back`
/// finds the variables (`Context::detect_setup_statements`) in a lowering of its own
/// ([`asking`](Self::asking)).
///
/// What differs from a statement that runs at the event only: the value follows the set-up.
/// A parameter or a temperature that changes without a first point of an analysis (a sweep
/// of the temperature has one first point, Table 5-1) changes the value, as it does without
/// `-s`. And an evaluation that no first point of an analysis preceded has the value
/// already.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SetupStatements {
    /// The statements that are lowered like any statement of an event after all: their
    /// bodies have something that must run at the event only and that cannot be put under
    /// the flag (another event control, a trigger of a named event, `$bound_step`, a
    /// random number: [`HirInterner::setup_stmts_refused`])
    pub at_event: AHashSet<StmtId>,
    /// The variables that have the value of their statement in every evaluation
    pub vars: AHashSet<Variable>,
    /// The lowering in which `sim_back` asks which variables those are. Every statement
    /// `@(initial_step) statement` at the top of the analog block is lowered for its
    /// values alone (its system tasks are left out: they give no variable a value), and
    /// every variable that it assigns is behind it [`PlaceKind::InitialStepValue`], with
    /// [`PlaceKind::InitialStepEntry`] for what it was in front. No module is built from
    /// this lowering.
    pub asking: bool,
}

impl PlaceKind {
    pub fn ty(&self, db: &CompilationDB) -> Type {
        match *self {
            PlaceKind::Var(var)
            | PlaceKind::HiddenStateInit(var)
            | PlaceKind::InitialStepValue(var)
            | PlaceKind::InitialStepEntry(var) => var.ty(db),
            PlaceKind::FunctionReturn(fun) => fun.return_ty(db),
            PlaceKind::FunctionArg(arg) => arg.ty(db),

            PlaceKind::ImplicitResidual { .. }
            | PlaceKind::Contribute { .. }
            | PlaceKind::BoundStep
            | PlaceKind::AbsDelayTime(_)
            | PlaceKind::AbsDelayMax(_)
            | PlaceKind::SlewOutput(_)
            | PlaceKind::LastCrossingOutput(..)
            | PlaceKind::Transition(..)
            | PlaceKind::EventArg(..)
            | PlaceKind::EventRaised(_)
            | PlaceKind::IdtOffsetOutput(_)
            | PlaceKind::ReactRef(_) => Type::Real,
            PlaceKind::ParamMin(param) | PlaceKind::ParamMax(param) | PlaceKind::Param(param) => {
                param.ty(db)
            }
            PlaceKind::IsVoltageSrc(_)
            | PlaceKind::IsTie(_)
            | PlaceKind::IsVoltageSrcOrTie(_)
            | PlaceKind::FlowRead(_)
            | PlaceKind::CollapseFlow(_)
            | PlaceKind::PotentialContributed(_)
            | PlaceKind::CollapseImplicitEquation(_)
            | PlaceKind::EventReached { .. } => Type::Bool,
            PlaceKind::RandomOutput(_) | PlaceKind::RandomInit(_) => Type::Integer,
        }
    }

    pub fn is_init_only(&self) -> bool {
        matches!(
            self,
            Self::CollapseImplicitEquation(_)
                | Self::CollapseFlow(_)
                | Self::HiddenStateInit(_)
                | Self::RandomInit(_)
        )
    }
}

impl From<hir::AssignmentLhs> for PlaceKind {
    fn from(hir: hir::AssignmentLhs) -> Self {
        match hir {
            hir::AssignmentLhs::Variable(var) => PlaceKind::Var(var),
            hir::AssignmentLhs::ArraySelect(_) => {
                unreachable!("an element that is selected when the module runs is no place")
            }
            hir::AssignmentLhs::FunctionReturn(fun) => PlaceKind::FunctionReturn(fun),
            hir::AssignmentLhs::FunctionArg(arg) => PlaceKind::FunctionArg(arg),
        }
    }
}

#[derive(Copy, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ImplicitEquation(u32);
impl_idx_from!(ImplicitEquation(u32));
impl_debug_display! {
    match ImplicitEquation {ImplicitEquation(i) => "inode{}", i;}
}

#[derive(Copy, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct LimitState(u32);
impl_idx_from!(LimitState(u32));
impl_debug_display! {
    match LimitState {LimitState(i) => "lim_state{}", i;}
}

/// A mapping between abstractions used in the MIR and the corresponding
/// information from the HIR. This allows the MIR to remain independent of the frontend/HIR
#[derive(Debug, PartialEq, Clone)]
pub struct HirInterner {
    pub outputs: IndexMap<PlaceKind, PackedOption<Value>, BuildHasherDefault<FxHasher>>,
    pub params: TiMap<Param, ParamKind, Value>,
    pub callbacks: TiSet<FuncRef, CallBackKind>,
    pub callback_uses: TiVec<FuncRef, Vec<Inst>>,
    pub tagged_reads: IndexMap<Value, Variable, BuildHasherDefault<FxHasher>>,
    pub implicit_equations: TiVec<ImplicitEquation, ImplicitEquationKind>,
    pub lim_state: TiMap<LimitState, Value, Vec<(Value, bool)>>,
    /// Per absdelay slot: (eq_y = synthetic input node, eq_z = output node,
    /// has_maxdelay = whether the 3-arg `absdelay(y, td, tdmax)` form was used).
    pub absdelay_equations: Vec<(ImplicitEquation, ImplicitEquation, bool)>,
    /// Per indirect branch assignment slot: the free unknown's implicit equation.
    pub indirect_branch_equations: Vec<ImplicitEquation>,
    /// The events table: a monitored event for every call of an event function and
    /// every named event that is waited for (where its first `@` stands), in the
    /// order of the source
    pub events: Vec<EventSite>,
    /// The branches with a potential of zero whose flow is read: the hint of each is where
    /// no probe of its flow was reached (`PlaceKind::FlowRead`), or nowhere. An instance
    /// that reads the flow has no hint, so the branch has its equation (a source of 0 V
    /// while the potential of zero holds) whether the hint makes one node of its nets in
    /// another instance or not.
    pub flow_read_ties: Vec<BranchWrite>,
    /// The calls of the collapse hints, each with the branch whose potential of zero it
    /// belongs to: where the statement stands, or at the end of the analog block
    pub hint_calls: Vec<(BranchWrite, mir::Inst)>,
    /// The branches whose collapse hint the set-up of an instance does not call wherever
    /// the statement is reached: one of its calls stands in what runs in the evaluation (a
    /// loop with a statement that depends on the operating point). Such a branch has its
    /// equation as well, unless `left_as_before` of the topology takes it out. They are found
    /// before the equations (`sim_back::Context::late_ties`): the lowering leaves the list empty.
    pub late_ties: Vec<BranchWrite>,
    /// The branches with a potential of zero of their own (`V(br) <+ 0;`, and a flow probe,
    /// which has one): each has a collapse hint somewhere in the module. A branch between
    /// the same two nets that is not among them is beside the potential of zero where the
    /// nets are one node, with its own equation: see `sim_back::node_collapse`.
    pub ties: Vec<BranchWrite>,
    /// The statements that were lowered as statements of the set-up ([`SetupStatements`]),
    /// in the order of the source
    pub setup_stmts: Vec<StmtId>,
    /// The variables that they assign, with their statements, in the order of the source.
    /// A variable that two of them assign stands twice.
    pub setup_stmt_vars: Vec<(StmtId, Variable)>,
    /// The statements that were lowered as statements of the set-up and must not be: see
    /// [`SetupStatements::at_event`]. What was lowered is of no use then.
    pub setup_stmts_refused: Vec<StmtId>,
    /// Each `$fatal` is lowered under a condition that is always true and that no pass
    /// looks into: see [`MirBuilder::with_fatal_under_condition`]. It is kept here for
    /// what is lowered into the function of the module later, the first values of its
    /// variables and its analog initial blocks ([`Self::insert_var_init`],
    /// [`Self::insert_init_state`]). Never set for the values of the parameters.
    pub fatal_under_condition: bool,
}

pub type LiveParams<'a> = FilterMap<
    map::Iter<'a, Param, ParamKind, Value>,
    fn((Param, (&'a ParamKind, &'a Value))) -> Option<(Param, &'a ParamKind, Value)>,
>;

impl Default for HirInterner {
    fn default() -> Self {
        Self {
            outputs: IndexMap::with_hasher(BuildHasherDefault::<FxHasher>::default()),
            params: TiMap::default(),
            callbacks: TiSet::default(),
            callback_uses: TiVec::default(),
            tagged_reads: IndexMap::with_hasher(BuildHasherDefault::<FxHasher>::default()),
            implicit_equations: TiVec::default(),
            lim_state: TiMap::default(),
            absdelay_equations: Vec::default(),
            indirect_branch_equations: Vec::default(),
            events: Vec::default(),
            flow_read_ties: Vec::default(),
            hint_calls: Vec::default(),
            late_ties: Vec::default(),
            ties: Vec::default(),
            setup_stmts: Vec::default(),
            setup_stmt_vars: Vec::default(),
            setup_stmts_refused: Vec::default(),
            fatal_under_condition: false,
        }
    }
}

impl HirInterner {
    fn contains_ddx(
        ddx_calls: &mut AHashMap<FuncRef, (HybridBitSet<Unknown>, HybridBitSet<Unknown>)>,
        func: &Function,
        callbacks: &TiSet<FuncRef, CallBackKind>,
        ddx: &CallBackKind,
        val: Unknown,
        neg: bool,
    ) -> bool {
        if let Some(ddx) = callbacks.index(ddx) {
            let (pos_dst, neg_dst) = ddx_calls.entry(ddx).or_default();
            if neg {
                neg_dst.insert(val, func.dfg.num_values());
            } else {
                pos_dst.insert(val, func.dfg.num_values());
            }
            true
        } else {
            false
        }
    }

    pub fn unknowns(&self, func: impl AsRef<Function>, sim_derivatives: bool) -> KnownDerivatives {
        let func = func.as_ref();
        let mut unknowns = TiSet::default();
        let mut ddx_calls = AHashMap::new();
        // let mut nodes: AHashMap<NodeId, HybridBitSet<Value>> = AHashMap::new();
        // let mut required_nodes: IndexSet<NodeId, RandomState> = IndexSet::default();
        for (param, (kind, &val)) in self.params.iter_enumerated() {
            if func.dfg.value_dead(val) {
                continue;
            }

            let param_required = Self::contains_ddx(
                &mut ddx_calls,
                func,
                &self.callbacks,
                &CallBackKind::Derivative(param),
                unknowns.len().into(),
                false,
            );

            let mut node_required = |node, neg| {
                Self::contains_ddx(
                    &mut ddx_calls,
                    func,
                    &self.callbacks,
                    &CallBackKind::NodeDerivative(node),
                    unknowns.len().into(),
                    neg,
                )
            };

            let required = match *kind {
                ParamKind::Voltage { hi, lo: Some(lo) } => {
                    sim_derivatives | node_required(hi, false) | node_required(lo, true)
                }
                ParamKind::Voltage { hi, lo: None } => sim_derivatives | node_required(hi, false),
                ParamKind::Current(_) | ParamKind::ImplicitUnknown(_) => sim_derivatives,
                _ => param_required,
            };

            if required {
                unknowns.insert(val);
            }
        }

        for (param, vals) in self.lim_state.iter() {
            for &(val, neg) in vals {
                let param = func.dfg.value_def(*param).unwrap_param();

                let mut required = Self::contains_ddx(
                    &mut ddx_calls,
                    func,
                    &self.callbacks,
                    &CallBackKind::Derivative(param),
                    unknowns.len().into(),
                    neg,
                );

                let mut node_required = |node, neg| {
                    Self::contains_ddx(
                        &mut ddx_calls,
                        func,
                        &self.callbacks,
                        &CallBackKind::NodeDerivative(node),
                        unknowns.len().into(),
                        neg,
                    )
                };

                match *self.params.get_index(param).unwrap().0 {
                    ParamKind::Voltage { hi, lo: None } => required |= node_required(hi, neg),
                    // `neg`: the limited potential is that of the reverse of the probe, from
                    // lo to hi. Its derivative by the potential of hi is -1 then, and by
                    // that of lo it is 1.
                    ParamKind::Voltage { hi, lo: Some(lo) } => {
                        required |= node_required(hi, neg) | node_required(lo, !neg);
                    }
                    _ => (),
                };

                if required | sim_derivatives {
                    unknowns.insert(val);
                }
            }
        }

        KnownDerivatives { unknowns, ddx_calls }
    }

    pub fn is_param_live(&self, func: impl AsRef<Function>, kind: &ParamKind) -> bool {
        let func = func.as_ref();
        if let Some(val) = self.params.raw.get(kind) {
            !func.dfg.value_dead(*val)
        } else {
            false
        }
    }

    pub fn is_param_live_(
        params: &TiMap<Param, ParamKind, Value>,
        func: &Function,
        kind: &ParamKind,
    ) -> bool {
        if let Some(val) = params.raw.get(kind) {
            !func.dfg.value_dead(*val)
        } else {
            false
        }
    }

    pub fn ensure_param(&mut self, func: impl AsMut<Function>, kind: ParamKind) -> Value {
        Self::ensure_param_(&mut self.params, func, kind)
    }

    pub fn ensure_param_(
        params: &mut TiMap<Param, ParamKind, Value>,
        mut func: impl AsMut<Function>,
        kind: ParamKind,
    ) -> Value {
        let len = params.len();
        let entry = params.raw.entry(kind);
        *entry.or_insert_with(|| func.as_mut().dfg.make_param(len.into()))
    }

    pub fn live_params<'a>(
        &'a self,
        dfg: &'a DataFlowGraph,
    ) -> FilterMap<
        map::Iter<'a, Param, ParamKind, Value>,
        impl FnMut((Param, (&'a ParamKind, &'a Value))) -> Option<(Param, &'a ParamKind, Value)> + Clone,
    > {
        self.params.iter_enumerated().filter_map(|(param, (kind, val))| {
            if dfg.value_dead(*val) {
                None
            } else {
                Some((param, kind, *val))
            }
        })
    }
}

/// The analog blocks of a module lowered by [`MirBuilder`]
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum LoweredBlocks {
    /// analog initial blocks followed by normal analog blocks
    All,
    /// only normal analog blocks
    Analog,
}

pub struct MirBuilder<'a> {
    db: &'a CompilationDB,
    module: Module,
    blocks: LoweredBlocks,
    is_output: &'a dyn Fn(PlaceKind) -> bool,
    required_vars: &'a mut dyn Iterator<Item = Variable>,
    hidden_state: &'a [Variable],
    tagged_reads: AHashSet<Variable>,
    tag_writes: bool,
    ctx: Option<&'a mut FunctionBuilderContext>,
    lower_equations: bool,
    compact: bool,
    setup_statements: Option<&'a SetupStatements>,
    fatal_under_condition: bool,
}

impl<'a> MirBuilder<'a> {
    pub fn new(
        db: &'a CompilationDB,
        module: Module,
        is_output: &'a dyn Fn(PlaceKind) -> bool,
        required_vars: &'a mut dyn Iterator<Item = Variable>,
    ) -> MirBuilder<'a> {
        MirBuilder {
            db,
            module,
            blocks: LoweredBlocks::All,
            hidden_state: &[],
            tagged_reads: AHashSet::new(),
            is_output,
            required_vars,
            ctx: None,
            lower_equations: false,
            tag_writes: false,
            compact: true,
            setup_statements: None,
            fatal_under_condition: false,
        }
    }

    pub fn tag_reads(&mut self, var: Variable) -> bool {
        self.tagged_reads.insert(var)
    }

    pub fn with_tagged_reads(mut self, tagged_vars: AHashSet<Variable>) -> Self {
        self.tagged_reads = tagged_vars;
        self
    }

    pub fn tag_writes(&mut self) {
        self.tag_writes = true;
    }

    pub fn with_tagged_writes(mut self) -> Self {
        self.tag_writes = true;
        self
    }

    pub fn lower_equations(&mut self) {
        self.lower_equations = true;
    }

    pub fn with_equations(mut self) -> Self {
        self.lower_equations = true;
        self
    }

    pub fn with_blocks(mut self, blocks: LoweredBlocks) -> Self {
        self.blocks = blocks;
        self
    }

    /// Variables whose value is carried from one evaluation to the next. In the
    /// analog initial blocks they start from their initializers. Their values after
    /// the analog initial blocks are `HiddenStateInit` outputs. In the analog blocks
    /// they start from their `HiddenState` parameters.
    pub fn with_hidden_state(mut self, hidden_state: &'a [Variable]) -> Self {
        self.hidden_state = hidden_state;
        self
    }

    /// Compact-model Verilog-A (default): `@(initial_step)` bodies run in every
    /// evaluation. Otherwise (full Verilog-A event semantics) they run only when the
    /// `InitialStep` parameter is set (and one of the phases is the current analysis).
    pub fn with_compact(mut self, compact: bool) -> Self {
        self.compact = compact;
        self
    }

    /// With full Verilog-A semantics: the statements `@(initial_step) statement` at the
    /// top of the analog block are statements of the set-up ([`SetupStatements`]). With
    /// `None`, as without this call, they run at their event only, like every statement
    /// of an event.
    pub fn with_setup_statements(mut self, setup_statements: Option<&'a SetupStatements>) -> Self {
        self.setup_statements = setup_statements;
        self
    }

    /// For a module whose every evaluation runs `$fatal`, which has no end as it is
    /// written: "$fatal shall generate a run-time fatal assertion error" (Verilog-AMS
    /// 2023, 9.7.3), so the module is compiled, and what stands behind the task needs its
    /// places (the unknowns, the entries of the matrix, what is kept). Each `$fatal` of
    /// the module is lowered as `if (always) $fatal(...);`, where `always` is the constant
    /// 1 behind an `optbarrier`: no pass of this compiler takes the flow behind the task
    /// away. The task still ends the flow where it runs, and it runs wherever the flow
    /// comes to it.
    pub fn with_fatal_under_condition(mut self, fatal_under_condition: bool) -> Self {
        self.fatal_under_condition = fatal_under_condition;
        self
    }

    pub fn with_ctx(mut self, ctx: &'a mut FunctionBuilderContext) -> Self {
        self.ctx = Some(ctx);
        self
    }

    pub fn with_builder_ctx(mut self, ctx: &'a mut FunctionBuilderContext) -> Self {
        self.ctx = Some(ctx);
        self
    }

    /// Lowers the module. The error is a call of an analog function that stands too deep:
    /// nothing of the module is returned then.
    pub fn build(self, literals: &mut Rodeo) -> Result<(Function, HirInterner), CallTooDeep> {
        let mut func = Function::default();
        let mut interner = HirInterner::default();
        interner.fatal_under_condition = self.fatal_under_condition;

        let mut ctx_;
        let ctx = if let Some(ctx) = self.ctx {
            ctx
        } else {
            ctx_ = FunctionBuilderContext::new();
            &mut ctx_
        };

        let builder: FunctionBuilder<'_> =
            FunctionBuilder::new(&mut func, literals, ctx, self.tag_writes);
        let path = self.module.name(self.db);
        let analog_initial_body = self.module.analog_initial_block(self.db);
        let analog_body = self.module.analog_block(self.db);

        let mut ctx = LoweringCtx::new(self.db, builder, !self.lower_equations, &mut interner)
            .with_tagged_vars(self.tagged_reads);
        ctx.compact = self.compact;
        ctx.default_transition = self.module.default_transition(self.db);
        let mut body_ctx =
            BodyLoweringCtx { ctx: &mut ctx, body: analog_initial_body.borrow(), path: &path };

        // lower analog initial blocks first
        let mut hidden_state_init = Vec::with_capacity(self.hidden_state.len());
        if self.blocks == LoweredBlocks::All {
            for &var in self.hidden_state {
                let val = body_ctx.ctx.lower_var_init(var);
                body_ctx.ctx.def_place(PlaceKind::Var(var), val);
            }
            // with full Verilog-A semantics the set-up of the instance runs the block
            body_ctx.ctx.initial_block = !self.compact;
            body_ctx.lower_entry_stmts();
            body_ctx.ctx.initial_block = false;
            for &var in self.hidden_state {
                let mut val = body_ctx.ctx.use_place(PlaceKind::Var(var));
                // also for constants: the value must be an instruction that init computes
                val = body_ctx.ctx.func.ins().optbarrier(val);
                hidden_state_init.push((PlaceKind::HiddenStateInit(var), val.into()));
                let state =
                    body_ctx.ctx.use_param(ParamKind::HiddenState(HiddenStateKey::Var(var)));
                body_ctx.ctx.def_place(PlaceKind::Var(var), state);
            }
        }
        // ... and normal analog blocks afterwards
        body_ctx.body = analog_body.borrow();
        if let (Some(setup_statements), false) = (self.setup_statements, self.compact) {
            let candidates = body_ctx.setup_candidates();
            body_ctx.ctx.setup_candidates = candidates;
            body_ctx.ctx.setup_statements = setup_statements.clone();
        }
        body_ctx.lower_entry_stmts();
        body_ctx.ctx.setup_candidates.clear();
        // the branches whose flow is read and that nothing contributes to: flow probes,
        // with a potential of zero
        body_ctx.lower_flow_probes();

        // Seeds of $arandom(constant), lowered at the end so that they are
        // computed unconditionally (by init, they depend only on parameters)
        for (i, body, expr) in std::mem::take(&mut ctx.random_seeds) {
            let mut val = BodyLoweringCtx { ctx: &mut ctx, body: body.borrow(), path: &path }
                .lower_expr(expr);
            val = ctx.func.ins().optbarrier(val);
            hidden_state_init.push((PlaceKind::RandomInit(i), val.into()));
        }

        for var in self.required_vars {
            ctx.dec_place(PlaceKind::Var(var));
        }
        // The hint of a potential of zero is where its statement is, but for two kinds of
        // branch that have it at the end of the analog block, under what the block has
        // reached by then. No module without such a branch has an instruction or a value
        // from this.
        //
        // The branches with a potential of zero and a flow of zero (`LoweringCtx::opened`):
        // the hint is where the branch is closed at the end (`PlaceKind::IsTie`).
        //
        // The branches with a potential of zero whose flow is read: the hint is where no
        // probe of the flow was reached (`PlaceKind::FlowRead`).
        let mut stale_hints: Vec<mir::Inst> = Vec::new();
        let mut at_the_end = std::mem::take(&mut ctx.opened);
        for k in 0..ctx.hints.len() {
            let branch = ctx.hints[k].0;
            if ctx.get_place(PlaceKind::FlowRead(branch)).is_some() && !at_the_end.contains(&branch)
            {
                at_the_end.push(branch);
            }
        }
        for branch in at_the_end {
            let hints: Vec<_> = ctx.hints.iter().filter(|hint| hint.0 == branch).copied().collect();
            let Some(&(_, hi, lo, _)) = hints.first() else { continue };
            let tie = ctx.use_place(PlaceKind::IsTie(branch));
            let read = if ctx.get_place(PlaceKind::FlowRead(branch)).is_some() {
                ctx.use_place(PlaceKind::FlowRead(branch))
            } else {
                mir::FALSE
            };
            if read != mir::FALSE && !ctx.intern.flow_read_ties.contains(&branch) {
                ctx.intern.flow_read_ties.push(branch);
            }
            // closed at the end whatever was reached, and its flow read nowhere: the last
            // statement of the branch that is reached is a potential of zero, and its hint
            // with it
            if tie == mir::TRUE && read == mir::FALSE {
                continue;
            }
            stale_hints.extend(hints.iter().map(|hint| hint.3));
            // open at the end, or its flow read, whatever was reached: no hint
            if tie == mir::FALSE || read == mir::TRUE {
                continue;
            }
            let hint = ctx.dec_callback(CallBackKind::CollapseHint(hi, lo));
            let call = std::cell::Cell::new(None);
            let not_read = |func: &mut FunctionBuilder| {
                if read == mir::FALSE {
                    call.set(Some(func.ins().call(hint, &[])));
                } else {
                    func.make_cond(read, |func, read| {
                        if !read {
                            call.set(Some(func.ins().call(hint, &[])));
                        }
                    });
                }
            };
            if tie == mir::TRUE {
                not_read(&mut ctx.func);
            } else {
                ctx.func.make_cond(tie, |func, closed| {
                    if closed {
                        not_read(func);
                    }
                });
            }
            if !ctx.no_equations {
                ctx.intern.callback_uses[hint].extend(call.get());
            }
            ctx.intern.hint_calls.extend(call.get().map(|call| (branch, call)));
        }

        // `PlaceKind::CollapseFlow`, for the branches whose flow is read and that have no
        // potential of zero of their own, between two nets that the potential of zero of
        // another branch can make one node: where one of those holds at the end with its
        // hint, and no probe of the flow of this branch was reached.
        let read_flows: Vec<BranchWrite> = ctx
            .places
            .iter()
            .filter_map(|kind| match *kind {
                PlaceKind::FlowRead(branch) => Some(branch),
                _ => None,
            })
            .collect();
        for branch in read_flows {
            if ctx.hints.iter().any(|hint| hint.0 == branch) {
                continue;
            }
            let (hi, lo) = branch.nodes(ctx.db);
            let nets = (ctx.node(hi), lo.and_then(|lo| ctx.node(lo)));
            let mut ties: Vec<BranchWrite> = Vec::new();
            for &(tie, hi, lo, _) in &ctx.hints {
                let of_tie = (Some(hi), lo);
                if (of_tie == nets || of_tie == (nets.1, nets.0)) && !ties.contains(&tie) {
                    ties.push(tie);
                }
            }
            let mut one_node = mir::FALSE;
            for tie in ties {
                let closed = ctx.use_place(PlaceKind::IsTie(tie));
                let read = if ctx.get_place(PlaceKind::FlowRead(tie)).is_some() {
                    ctx.use_place(PlaceKind::FlowRead(tie))
                } else {
                    mir::FALSE
                };
                let with_hint = and_not(&mut ctx.func, closed, read);
                one_node = or(&mut ctx.func, one_node, with_hint);
            }
            let read = ctx.use_place(PlaceKind::FlowRead(branch));
            let collapse = and_not(&mut ctx.func, one_node, read);
            if collapse != mir::FALSE {
                ctx.def_place(PlaceKind::CollapseFlow(branch), collapse);
            }
        }

        // `PlaceKind::CollapseFlow` as well, for a branch with a potential of zero of its
        // own (a hint) that a potential which is not the literal zero is contributed to
        // somewhere in the module (`LoweringCtx::potentials`), or whose flow is read
        // somewhere in the module, whatever else is contributed to it (a flow, or nothing
        // at all), where another branch has a hint between the same two nets, in either
        // order: the nets can be one node where this branch is no potential of zero, by the
        // hint of the other one. The flag is `PlaceKind::IsTie` of the branch at the end of
        // the analog block, and there is none where that is true whatever is reached. Its
        // flow goes with the one node where the branch itself is the potential of zero. (A
        // branch that alone has a hint between its nets gets no flag here: only its own
        // hint makes the one node. No module without two branches with a hint between the
        // same two nets has a value from this.)
        let mut beside_a_tie: Vec<BranchWrite> = Vec::new();
        for k in 0..ctx.hints.len() {
            let (branch, hi, lo, _) = ctx.hints[k];
            let is_source = ctx.potentials.contains(&branch)
                || ctx.get_place(PlaceKind::FlowRead(branch)).is_some();
            if !is_source || ctx.hints[..k].iter().any(|hint| hint.0 == branch) {
                continue;
            }
            let beside_another = ctx.hints.iter().any(|&(tie, tie_hi, tie_lo, _)| {
                let same_nets =
                    (tie_hi, tie_lo) == (hi, lo) || (Some(tie_hi), tie_lo) == (lo, Some(hi));
                tie != branch && same_nets
            });
            if beside_another {
                // the potential of zero in every instance: its flow goes with the pair of
                // its nets as it is
                let tie = ctx.use_place(PlaceKind::IsTie(branch));
                if tie != mir::TRUE {
                    ctx.def_place(PlaceKind::CollapseFlow(branch), tie);
                    beside_a_tie.push(branch);
                }
            }
        }

        // `PlaceKind::IsVoltageSrcOrTie`, for the branches with a potential of zero that
        // can be one that the simulator makes no node of: where it is not known at the
        // set-up (which is not known here: every potential of zero under a condition), in
        // a module that reads the flow into a port, where it can stay a branch, and where
        // the flow of the branch itself is read, where it stays one.
        let reads_port_flow = ctx
            .intern
            .params
            .raw
            .keys()
            .any(|kind| matches!(kind, ParamKind::Current(CurrentKind::Port(_))));
        let mut with_tie: Vec<BranchWrite> = Vec::new();
        {
            let ties: Vec<BranchWrite> = ctx
                .places
                .iter()
                .filter_map(|kind| match *kind {
                    PlaceKind::IsTie(branch) => Some(branch),
                    _ => None,
                })
                .collect();
            for branch in ties {
                let tie = ctx.use_place(PlaceKind::IsTie(branch));
                let is_voltage_src = ctx.use_place(PlaceKind::IsVoltageSrc(branch));
                // reached whatever the parameters and the solution are: the hint is part
                // of the set-up, and the simulator makes the one node
                if tie == mir::TRUE
                    && !reads_port_flow
                    && !ctx.intern.flow_read_ties.contains(&branch)
                {
                    continue;
                }
                let either =
                    if tie == mir::FALSE || is_voltage_src == mir::TRUE || tie == is_voltage_src {
                        continue;
                    } else if is_voltage_src == mir::FALSE || tie == mir::TRUE {
                        tie
                    } else {
                        let tie = ctx.func.ins().bicast(tie);
                        let is_voltage_src = ctx.func.ins().bicast(is_voltage_src);
                        let either = ctx.func.ins().ior(tie, is_voltage_src);
                        ctx.func.ins().ibcast(either)
                    };
                ctx.def_place(PlaceKind::IsVoltageSrcOrTie(branch), either);
                with_tie.push(branch);
            }
        }
        let is_output = self.is_output;
        // nothing reads `raised` of a named event that no statement waits for
        let events = ctx.intern.events.clone();
        let is_output = |kind: PlaceKind| match kind {
            PlaceKind::EventRaised(event) => {
                events.iter().any(|site| site.kind == EventKind::Named(event)) && is_output(kind)
            }
            PlaceKind::IsTie(branch) => {
                with_tie.contains(&branch) && is_output(PlaceKind::IsVoltageSrcOrTie(branch))
            }
            PlaceKind::PotentialContributed(branch) => {
                beside_a_tie.contains(&branch) && is_output(PlaceKind::CollapseFlow(branch))
            }
            _ => is_output(kind),
        };
        ctx.intern.outputs = ctx
            .places
            .iter_enumerated()
            .map(|(place, kind)| {
                if is_output(*kind) {
                    let mut val = ctx.func.use_var(place);
                    val = ctx.func.ins().ensure_optbarrier(val);
                    (*kind, val.into())
                } else {
                    (*kind, None.into())
                }
            })
            .collect();
        ctx.intern.outputs.extend(hidden_state_init);
        ctx.func.ins().ret();
        ctx.func.finalize();
        let lowered = ctx.ended(());
        // the hints of the branches that a flow of zero opens are at the end
        for &inst in &stale_hints {
            func.dfg.zap_inst(inst);
            func.layout.remove_inst(inst);
        }
        for uses in interner.callback_uses.iter_mut() {
            uses.retain(|inst| !stale_hints.contains(inst));
        }
        lowered.map(|()| (func, interner))
    }
}

/// `a && !b` of two flags
fn and_not(func: &mut FunctionBuilder, a: Value, b: Value) -> Value {
    if a == mir::FALSE || b == mir::TRUE {
        return mir::FALSE;
    }
    if b == mir::FALSE {
        return a;
    }
    let not_b = func.ins().bnot(b);
    if a == mir::TRUE {
        return not_b;
    }
    let a = func.ins().bicast(a);
    let not_b = func.ins().bicast(not_b);
    let both = func.ins().iand(a, not_b);
    func.ins().ibcast(both)
}

/// `a || b` of two flags
fn or(func: &mut FunctionBuilder, a: Value, b: Value) -> Value {
    if a == mir::TRUE || b == mir::TRUE {
        return mir::TRUE;
    }
    if a == mir::FALSE {
        return b;
    }
    if b == mir::FALSE {
        return a;
    }
    let a = func.ins().bicast(a);
    let b = func.ins().bicast(b);
    let either = func.ins().ior(a, b);
    func.ins().ibcast(either)
}
