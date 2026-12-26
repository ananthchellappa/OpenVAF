use std::mem::replace;

use ahash::{HashMap, HashSet};
use hir_def::body::{Body, ConstraintValue};
use hir_def::expr::{CaseCond, Event, GlobalEvent};
use hir_def::nameres::{
    function_vars, var_function, ArrayElems, DefMapSource, ResolvedPath, ScopeDefItem,
};
use hir_def::{
    AliasParamId, BranchId, BuiltIn, DefWithBodyId, Expr, ExprId, FunctionArgLoc, FunctionId,
    Literal, Lookup, NamedEventId, NatureId, NodeId, ParamId, Path, Stmt, StmtId, Type, VarId,
};
use stdx::impl_display;
use syntax::ast::AssignOp;
use syntax::name::{AsIdent, Name};

use crate::builtin::{
    ABSDELAY_MAX, ARANDOM_CONST_SEED, ARANDOM_NO_SEED, ARANDOM_SEED, ARANDOM_TYPED, DDT_TOL,
    IDT_IC_ASSERT_TOL, NATURE_ACCESS_BRANCH, NATURE_ACCESS_NODES, NATURE_ACCESS_NODE_GND,
    NATURE_ACCESS_PORT_FLOW, NOISE_TABLE_INLINE, NOISE_TABLE_INLINE_NAME, RANDOM_NO_SEED,
    RANDOM_SEED, RDIST_1_ARG_CONST_SEED, RDIST_1_ARG_SEED, RDIST_1_ARG_TYPED,
    RDIST_2_ARG_CONST_SEED, RDIST_2_ARG_SEED, RDIST_2_ARG_TYPED, RDIST_NORMAL_CONST_SEED,
    RDIST_NORMAL_SEED, RDIST_NORMAL_TYPED, RDIST_UNIFORM_CONST_SEED, RDIST_UNIFORM_SEED,
    RDIST_UNIFORM_TYPED, TRANSITION_DELAY_RISET_FALLT_TOL,
};
use crate::db::HirTyDB;
use crate::inference::{
    scan_dsts, ArraySelect, AssignDst, BranchWrite, InferenceResult, ResolvedFun,
};
use crate::lower::{nets_slot_ok, BranchKind, DisciplineSlot, DisciplineTy, NatureKey};
use crate::types::{Signature, Ty};
use crate::validation::contribution_discarded;
use crate::validation::event_value::{self, NotKeptCause};

#[derive(PartialEq, Eq, Clone, Debug)]
pub enum IllegalCtxAccessKind {
    NatureAccess,
    AnalogOperator { name: Name, is_standard: bool, non_const_dominator: Box<[ExprId]> },
    // like an analog operator an event function must be reached in every evaluation
    EventFunction { name: Name, non_const_dominator: Box<[ExprId]> },
    AnalysisFun { name: Name },
    Builtin { name: Name },
    // A call of an analog function that reads the system function `name`, which is not
    // allowed where the call stands: `via` are the functions from the one that is called
    // on, each called by the one before it, of which the last reads `name`
    BuiltinInFunction { name: Name, via: Vec<FunctionId> },
    // The same for the analysis function `name` (`analysis`), with the message of
    // `AnalysisFun`
    AnalysisFunInFunction { name: Name, via: Vec<FunctionId> },
    Var(VarId),
    // An array of variables that is read as a whole (`fsum(w)`): its first element. The
    // label names the array (`w`) and not that element (`w[0]`)
    VarArray(VarId),
    // An argument of an analog function, an element of one or the value of the function,
    // in the value or the range of a parameter that the function declares
    FunctionVar,
}

#[derive(PartialEq, Eq, Clone, Debug)]
pub struct IllegalCtxAccess {
    pub kind: IllegalCtxAccessKind,
    pub ctx: BodyCtx,
    pub expr: ExprId,
}

#[derive(PartialEq, Eq, Clone, Debug)]
pub enum BodyValidationDiagnostic {
    ExpectedPort {
        expr: ExprId,
        node: NodeId,
    },
    /// The lint `trivial_probe`: `expr` in `stmt` reads the flow of `branch`, which nothing
    /// contributes to. It is a flow probe, with a potential of zero ("The branch potential
    /// of a flow probe is zero (0).", Verilog-AMS 2023, 5.4.2.1), between the two nets of
    /// the branch `across`, which has a contribution: a short across that one.
    TrivialBranchAccess {
        branch: BranchWrite,
        expr: ExprId,
        stmt: StmtId,
        across: BranchWrite,
    },
    /// The lint `probe_potential_and_flow`: `expr` in `stmt` reads the potential of
    /// `branch`, which nothing contributes to and whose flow `flow` reads. "Using both the
    /// potential and the flow of a probe branch is illegal." (Verilog-AMS 2023, 5.4.2.1)
    ProbePotentialAndFlow {
        branch: BranchWrite,
        expr: ExprId,
        stmt: StmtId,
        flow: ExprId,
    },
    PotentialOfPortFlow {
        expr: ExprId,
        branch: Option<BranchId>,
    },
    IllegalContribute {
        stmt: StmtId,
        ctx: BodyCtx,
    },
    IllegalEventControl {
        stmt: StmtId,
        ctx: BodyCtx,
    },
    /// `-> name;` that is not in the statement of an event control
    IllegalEventTrigger {
        stmt: StmtId,
    },
    /// The lint `infinite_loop`: the condition `cond` of the while or for loop `stmt` is a
    /// number that is not zero, and no break statement of the loop and no return statement
    /// leaves it
    InfiniteLoop {
        stmt: StmtId,
        cond: ExprId,
    },
    /// The lint `contribution_discarded`: the contribution `stmt`, a potential if `potential`
    /// and a flow otherwise, discards what the contributions `discarded` of the other kind
    /// have contributed to the same branch: those that may be retained there, in the order
    /// of the source. See [`contribution_discarded`](super::contribution_discarded) for the
    /// rule.
    ContributionDiscarded {
        stmt: StmtId,
        discarded: Box<[StmtId]>,
        potential: bool,
    },
    /// `@(name)` in the statement of another event control
    NestedNamedEvent {
        name: ExprId,
        event: NamedEventId,
    },
    /// `@(name)` under a condition that is not constant or in a loop
    ConditionalNamedEvent {
        name: ExprId,
        event: NamedEventId,
        non_const_dominator: Box<[ExprId]>,
    },
    /// A named event that is triggered or waited for above its declaration
    EventUsedBeforeDeclaration {
        name: ExprId,
        event: NamedEventId,
    },

    WriteToInputArg {
        expr: ExprId,
        arg: FunctionArgLoc,
    },

    /// `expr` in the value of the parameter `def` reads the parameter `param`, which is
    /// declared after `def`. With `whole` it is an array that is read as a whole (`fsum(arr)`),
    /// of which `param` is an element. `via` is empty if `expr` names `param`. Else `expr`
    /// is a call of an analog function, and `via` are the functions from that one on, each
    /// called by the one before it, of which the last reads `param`.
    ///
    /// `param` is `def` where `expr` names the parameter itself (`parameter real q = q;`),
    /// which is not defined before its own declaration either. `alias` is then the alias
    /// of `def` that `expr` names, if it names one (`parameter p = a; aliasparam a = p;`).
    IllegalParamAccess {
        def: ParamId,
        expr: ExprId,
        param: ParamId,
        whole: bool,
        alias: Option<AliasParamId>,
        via: Vec<FunctionId>,
    },
    /// A range of values (`from ["a":"c"]`) of the parameter `param`, which has no declared
    /// type and the type of its value: a string, where a range is one of numbers. `bound`
    /// is the first bound of the range.
    NonNumericRange {
        param: ParamId,
        bound: ExprId,
    },

    IllegalCtxAccess(IllegalCtxAccess),

    /// A call of `$simparam` or `$simparam$str` that is answered where the model or the
    /// instance is set up: in a constant and, with `initial`, in an analog initial block
    /// of a module with full Verilog-A semantics (`-s`), which the set-up of the instance
    /// runs. `known`: the name is one that the compiler takes as fixed.
    ConstSimparam {
        known: bool,
        initial: bool,
        expr: ExprId,
        stmt: StmtId,
    },

    UnsupportedFunction {
        expr: ExprId,
        func: BuiltIn,
    },

    IncompatibleNatureAccess {
        candidates: [Option<(Name, Name)>; 2],
        access_nature: Option<NatureId>,
        access_expr: ExprId,
        branch: String,
    },

    IllegalNatureAccess {
        is_pot: bool,
        access_expr: ExprId,
    },

    IncompatibleImplicitBranch {
        access: ExprId,
        node1: NodeId,
        node2: NodeId,
    },

    /// The lint `access_same_net`: an access function, in a statement, that has the same net
    /// twice (`V(a, a)`): "V(n1,n1) Error", "I(n1,n1) Error" (Verilog-AMS 2023, 4.4, Table
    /// 4-16). It is found wherever the two are one node; where that is nothing to report
    /// (the text that the flattening makes, an element of a bus by a genvar expression) and
    /// where one node is not one net (a path into an instance, before the flattening) is
    /// known where the diagnostics are collected.
    SameNetTwice(ExprId, StmtId),

    /// The lint `file_task_in_event`: the file task `task` is called at `expr` (in the
    /// statement `stmt`) in the statement of the event control `event_stmt`, which has the
    /// global event `event`, in a module that is compiled without `-s`: that statement then
    /// runs in every evaluation, and the task with it. With `via` the call at `expr` is
    /// one of an analog function, and `via` are the functions from it to the one that has
    /// the task ([`file_task_in`]).
    FileTaskInEvent {
        expr: ExprId,
        stmt: StmtId,
        event_stmt: StmtId,
        task: Name,
        event: GlobalEvent,
        via: Vec<FunctionId>,
    },

    /// A call in the function `fun` that leads back to `fun`: `callee` is the function that
    /// is called at `expr`, and `via` are the functions from `callee` on, each called by
    /// the one before it, of which the last calls `fun` (`via` is `[callee]` if `callee`
    /// calls `fun` itself). "shall not call itself directly or indirectly, i.e., recursive
    /// functions are not permitted" (Verilog-AMS 2023, 4.7.3).
    RecursiveFunction {
        expr: ExprId,
        fun: FunctionId,
        via: Vec<FunctionId>,
    },

    /// The initial value of the variable `var` of the analog function `fun` reads at `expr`
    /// the argument `arg` of the function (for an argument that is an array: an element of
    /// it, or the array), or without `arg` the value of the function. "real_identifier =
    /// constant_expression" (Verilog-AMS 2023, Syntax 3-1): the initial value is worked out
    /// once, where no call has given the arguments a value.
    InitReadsFunction {
        expr: ExprId,
        var: VarId,
        fun: FunctionId,
        arg: Option<Name>,
    },

    /// Illegal `$random`/`$arandom` call. If `fun` is set, `expr` is a call of
    /// that function, which (possibly indirectly) contains the illegal call.
    IllegalRandom {
        expr: ExprId,
        kind: IllegalRandomKind,
        fun: Option<FunctionId>,
    },

    /// The lint `event_value_not_kept`: `var` does not keep the value that is assigned to it
    /// at `assign` (in the statement `stmt`) in the statement of the monitored event control
    /// `event`. `read` is a read of `var` that no assignment precedes.
    ///
    /// `through`: `var` itself is assigned in every evaluation before it is read, and its
    /// value goes on into another variable, which an assignment gives it at the expression
    /// named here. It is that variable that does not keep the value, and `read` and `cause`
    /// are about it.
    ///
    /// `set_back`: the statement of another monitored event sets `var` back to its initial
    /// value there, which is why `var` is taken to be meant to keep the value. See
    /// [`event_value`](super::event_value) for the rule.
    EventValueNotKept {
        var: VarId,
        assign: ExprId,
        stmt: StmtId,
        event: StmtId,
        read: ExprId,
        cause: NotKeptCause,
        through: Option<(VarId, ExprId)>,
        set_back: Option<ExprId>,
    },

    /// The lint `event_value_not_solved`: the value that is assigned to `var` at `assign` (in
    /// the statement `stmt`) in the statement of the `cross`/`timer` event control `event`
    /// exists only in the evaluation that runs that statement. `read` is a read of `var` by
    /// the right-hand side of the contribution `contribute` that the assignment reaches, and
    /// `reset` an assignment that precedes that read in every evaluation.
    /// `through_operator`: the read stands in the first argument of `transition()` or
    /// `slew()`, which are compiled as that argument without `-s`. See
    /// [`event_value`](super::event_value) for the rule.
    EventValueNotSolved {
        var: VarId,
        assign: ExprId,
        stmt: StmtId,
        event: StmtId,
        read: ExprId,
        contribute: StmtId,
        reset: ExprId,
        through_operator: bool,
    },

    /// A vector of roots of a `laplace_*` filter has an odd number of elements: roots are
    /// pairs of a real and an imaginary part (Verilog-AMS 2023, 4.5.11.1). `expr` is the
    /// vector argument.
    LaplaceOddRoots {
        expr: ExprId,
        func: BuiltIn,
        len: u32,
    },

    /// The denominator coefficients of a `laplace_nd`/`laplace_zd` filter are empty or all
    /// literal zeros: the transfer function has a denominator of zero. `expr` is the vector
    /// argument.
    LaplaceZeroDenominator {
        expr: ExprId,
        func: BuiltIn,
    },
}

#[derive(PartialEq, Eq, Clone, Copy, Debug)]
pub enum IllegalRandomKind {
    /// Untyped forms need hidden state (`-s`)
    RequiresFullSemantics,
    /// Untyped forms are not allowed in analog initial blocks
    AnalogInitial,
    /// Only `$arandom` and `$rdist_*` with a constant seed are allowed in
    /// parameter initializers
    ParamInit,
    /// Only a constant seed is allowed in variable initializers
    VarInit,
    /// The seed is neither an integer variable nor a constant expression
    NonConstSeed,
    /// The type string is not "global" or "instance"
    InvalidType,
}

/// Signature of a call whose signature inference does not record (builtins with a
/// single signature), the same as `BodyRef::get_call_signature` returns
pub(super) const NO_SIGNATURE: Signature = Signature(u32::MAX);

/// Form of a `$random`/`$arandom`/`$dist_*`/`$rdist_*` call
#[derive(PartialEq, Eq, Clone, Copy, Debug)]
pub enum RandomForm {
    /// `$random()`, `$arandom()`
    NoSeed,
    /// `$random(var)`, `$arandom(var)`, `$dist_*(var, ...)`, `$rdist_*(var, ...)`
    VarSeed,
    /// `$arandom(constant)`, `$rdist_*(constant, ...)`
    ConstSeed,
    /// `$arandom(seed, type)`, `$rdist_*(seed, ..., type)`
    Typed,
}

impl RandomForm {
    /// `signature` is ignored for builtins with a single signature (inference does
    /// not record it for them)
    pub fn new(call: BuiltIn, signature: Signature) -> Option<RandomForm> {
        let form = match (call, signature) {
            (BuiltIn::random, RANDOM_NO_SEED) | (BuiltIn::arandom, ARANDOM_NO_SEED) => {
                RandomForm::NoSeed
            }
            (BuiltIn::random, RANDOM_SEED)
            | (BuiltIn::arandom, ARANDOM_SEED)
            | (
                BuiltIn::dist_uniform
                | BuiltIn::dist_normal
                | BuiltIn::dist_exponential
                | BuiltIn::dist_poisson
                | BuiltIn::dist_chi_square
                | BuiltIn::dist_t
                | BuiltIn::dist_erlang,
                _,
            ) => RandomForm::VarSeed,
            (BuiltIn::rdist_uniform, RDIST_UNIFORM_SEED)
            | (BuiltIn::rdist_normal, RDIST_NORMAL_SEED)
            | (
                BuiltIn::rdist_exponential
                | BuiltIn::rdist_poisson
                | BuiltIn::rdist_chi_square
                | BuiltIn::rdist_t,
                RDIST_1_ARG_SEED,
            )
            | (BuiltIn::rdist_erlang, RDIST_2_ARG_SEED) => RandomForm::VarSeed,
            (BuiltIn::arandom, ARANDOM_CONST_SEED)
            | (BuiltIn::rdist_uniform, RDIST_UNIFORM_CONST_SEED)
            | (BuiltIn::rdist_normal, RDIST_NORMAL_CONST_SEED)
            | (
                BuiltIn::rdist_exponential
                | BuiltIn::rdist_poisson
                | BuiltIn::rdist_chi_square
                | BuiltIn::rdist_t,
                RDIST_1_ARG_CONST_SEED,
            )
            | (BuiltIn::rdist_erlang, RDIST_2_ARG_CONST_SEED) => RandomForm::ConstSeed,
            (BuiltIn::arandom, ARANDOM_TYPED)
            | (BuiltIn::rdist_uniform, RDIST_UNIFORM_TYPED)
            | (BuiltIn::rdist_normal, RDIST_NORMAL_TYPED)
            | (
                BuiltIn::rdist_exponential
                | BuiltIn::rdist_poisson
                | BuiltIn::rdist_chi_square
                | BuiltIn::rdist_t,
                RDIST_1_ARG_TYPED,
            )
            | (BuiltIn::rdist_erlang, RDIST_2_ARG_TYPED) => RandomForm::Typed,
            _ => return None,
        };
        Some(form)
    }
}

/// The arguments that a built-in writes: its first one, or the destinations of `$sscanf`.
/// What knows an assignment asks here.
#[derive(PartialEq, Eq, Clone, Copy, Debug)]
pub(crate) enum BuiltinWrite {
    /// The seed of `$random(var)`, `$arandom(var)`, `$dist_*(var, ...)` and
    /// `$rdist_*(var, ...)`: the call reads the variable and writes the next state of the
    /// generator to it
    Seed,
    /// The string variable of `$swrite` and `$sformat`: the call gives it the text and does
    /// not read it, as an assignment ("The first argument to $swrite shall be a string
    /// variable to which the resulting string shall be written", Verilog-AMS 2023, 9.5.3)
    Text,
    /// The destinations of `$sscanf` ([`scan_dsts`]): the call gives each of them what its
    /// conversion read, and leaves those of the conversions that it did not reach as they
    /// are. A destination is read and may be assigned; it is never known to be assigned.
    Scan,
}

impl BuiltinWrite {
    /// `signature` is what inference recorded for the call, see [`RandomForm::new`]
    pub(crate) fn new(call: BuiltIn, signature: Option<Signature>) -> Option<BuiltinWrite> {
        match call {
            BuiltIn::swrite | BuiltIn::sformat => Some(BuiltinWrite::Text),
            BuiltIn::sscanf => Some(BuiltinWrite::Scan),
            _ => (RandomForm::new(call, signature.unwrap_or(NO_SIGNATURE))
                == Some(RandomForm::VarSeed))
            .then_some(BuiltinWrite::Seed),
        }
    }
}

impl BodyValidationDiagnostic {
    pub fn collect(db: &dyn HirTyDB, def: DefWithBodyId) -> Vec<BodyValidationDiagnostic> {
        let body = db.body(def);
        let infere = db.inference_result(def);

        let ctx = match def {
            DefWithBodyId::ModuleId { initial: false, .. } => BodyCtx::AnalogBlock,
            DefWithBodyId::ModuleId { initial: true, .. } => BodyCtx::AnalogInitialBlock,
            DefWithBodyId::FunctionId(_) => BodyCtx::Function,
            _ => BodyCtx::Const,
        };

        let mut validator = BodyValidator {
            db,
            owner: def,
            body: &body,
            infer: &infere,
            diagnostics: Vec::new(),
            ctx,
            in_repeat: None,
            in_refused_event_control: false,
            global_event: None,
            non_const_dominator: Box::default(),
            contributed: Vec::new(),
            flow_reads: Vec::new(),
            potential_reads: Vec::new(),
            branch_nets: HashMap::default(),
        };

        for stmt in &*body.entry_stmts {
            validator.validate_stmt(*stmt)
        }

        // The flow probes: the branches whose flow is read and that nothing contributes to.
        // "If no value is specified for either the potential or the flow, the branch is a
        // probe. If the flow of the branch appears in an expression anywhere in the module,
        // the branch is a flow probe, otherwise the branch is a potential probe. Using both
        // the potential and the flow of a probe branch is illegal." (Verilog-AMS 2023,
        // 5.4.2.1)
        for &(branch, stmt, expr) in &validator.flow_reads {
            if validator.contributed.contains(&branch) {
                continue;
            }
            // a short across a branch between the same two nets that has a contribution
            let nets = validator.branch_nets[&branch];
            let across =
                validator.contributed.iter().find(|other| validator.branch_nets[*other] == nets);
            if let Some(&across) = across {
                validator.diagnostics.push(BodyValidationDiagnostic::TrivialBranchAccess {
                    branch,
                    expr,
                    stmt,
                    across,
                })
            }
        }
        for &(branch, stmt, expr) in &validator.potential_reads {
            if validator.contributed.contains(&branch) {
                continue;
            }
            if let Some(&(_, _, flow)) = validator.flow_reads.iter().find(|it| it.0 == branch) {
                validator.diagnostics.push(BodyValidationDiagnostic::ProbePotentialAndFlow {
                    branch,
                    expr,
                    stmt,
                    flow,
                })
            }
        }

        // A range of values is one of numbers. With a declared type the syntax has the error;
        // without one the parameter has the type of its value, which is known here.
        if let DefWithBodyId::ParamId(param) = def {
            let range = db.param_exprs(param).bounds.iter().find_map(|bound| match bound.val {
                ConstraintValue::Range(range) => Some(range.start),
                ConstraintValue::Value(_) => None,
            });
            let string = matches!(db.param_ty(param).base_type(), Type::String | Type::EmptyArray);
            if let (Some(bound), None, true) = (range, &db.param_data(param).ty, string) {
                let diagnostic = BodyValidationDiagnostic::NonNumericRange { param, bound };
                validator.diagnostics.push(diagnostic)
            }
        }

        // a value from the statement of an event that the rest of the module does not get
        let mut diagnostics = validator.diagnostics;
        event_value::collect(db, def, &body, &infere, &mut diagnostics);
        // a contribution that discards what was contributed to its branch before
        contribution_discarded::collect(def, &body, &infere, &mut diagnostics);

        diagnostics
    }
}

#[derive(PartialEq, Eq, Clone, Copy, Debug)]
pub enum BodyCtx {
    AnalogBlock,
    AnalogInitialBlock,
    Conditional,
    EventControl,
    Function,
    ConstOrAnalysis,
    Const,
    /// The repeat statement (the innermost one) around what is validated. Never the context
    /// that a statement is validated in (that is the one around the loop): it stands in a
    /// diagnostic for what the loop does not allow although the context around it does, see
    /// `BodyValidator::refused_by`.
    Repeat(StmtId),
}

impl BodyCtx {
    fn allow_nature_access(self) -> bool {
        matches!(self, Self::AnalogBlock | Self::Conditional | Self::EventControl)
    }

    fn allow_contribute(self) -> bool {
        matches!(self, Self::AnalogBlock | Self::Conditional)
    }

    fn allow_analog_operator(self) -> bool {
        matches!(self, Self::AnalogBlock)
    }

    fn allow_analysis_fun(self) -> bool {
        !matches!(self, Self::Const)
    }

    /// `$stop`, `$abstime`, `analysis()` and `$discontinuity` require a running analysis
    fn allow_analysis_state(self) -> bool {
        !matches!(self, Self::AnalogInitialBlock)
    }

    fn allow_var_ref(self) -> bool {
        !matches!(self, Self::Const | Self::ConstOrAnalysis)
    }

    /// A file task ([`is_file_task`]) calls the simulator, which owns the files, in the
    /// evaluation in which its statement runs: it stands in the analog block or in an
    /// analog function. No evaluation runs an analog initial block, the first value of a
    /// variable or the value of a parameter.
    fn allow_file_task(self) -> bool {
        !matches!(self, Self::AnalogInitialBlock | Self::Const | Self::ConstOrAnalysis)
    }
}

impl_display! {
    match BodyCtx{
       BodyCtx::AnalogBlock => "analog block";
       BodyCtx::AnalogInitialBlock => "analog initial block";
       BodyCtx::Conditional => "conditions";
       BodyCtx::EventControl => "events";
       BodyCtx::Function => "analog functions";
       BodyCtx::ConstOrAnalysis => "constant or analysis";
       BodyCtx::Const => "constants";
       BodyCtx::Repeat(_) => "repeat statements";
    }
}

struct BodyValidator<'a> {
    db: &'a dyn HirTyDB,
    owner: DefWithBodyId,
    body: &'a Body,
    infer: &'a InferenceResult,
    diagnostics: Vec<BodyValidationDiagnostic>,
    ctx: BodyCtx,
    /// The repeat statement that what is validated stands in (the innermost one): analog
    /// operators, event control statements and contribution statements are not allowed
    /// there, whatever `ctx` allows (Verilog-AMS 2023, 4.5.15 and 5.9)
    in_repeat: Option<StmtId>,
    /// Whether what is validated is the statement of an event control that was refused
    /// (`ctx` is then not `BodyCtx::EventControl`): a trigger there is in its place
    in_refused_event_control: bool,
    /// Whether what is validated is the statement of an event control with a global event,
    /// in a module that is compiled without `-s`: the event, and the event control
    /// statement. Without `-s` that statement runs in every evaluation.
    global_event: Option<(GlobalEvent, StmtId)>,
    non_const_dominator: Box<[ExprId]>,
    /// The branches of the module that this body contributes to, a potential or a flow, in
    /// the order of the first contribution. The unnamed branch between two nets is one
    /// branch in both directions, and a branch that is declared is another one.
    contributed: Vec<BranchWrite>,
    /// The probes of the flow of a branch of the module, in the order of the source
    flow_reads: Vec<(BranchWrite, StmtId, ExprId)>,
    /// The probes of the potential of a branch of the module, in the order of the source
    potential_reads: Vec<(BranchWrite, StmtId, ExprId)>,
    /// The two nets of each branch of the lists above, the larger one first
    branch_nets: HashMap<BranchWrite, (NodeId, Option<NodeId>)>,
}

impl BodyValidator<'_> {
    /// The context that does not allow something a repeat statement must not hold: `ctx`
    /// if it is not `allowed` there, else the repeat statement around it, if there is one
    fn refused_by(&self, allowed: bool) -> Option<BodyCtx> {
        if !allowed {
            Some(self.ctx)
        } else {
            self.in_repeat.map(BodyCtx::Repeat)
        }
    }

    fn validate_stmt(&mut self, stmt: StmtId) {
        let cond = match self.body.stmts[stmt] {
            Stmt::Assignment { dst, val, assignment_kind } => {
                self.validate_expr(val, stmt);

                let refused_by = match assignment_kind {
                    AssignOp::Contribute => self.refused_by(self.ctx.allow_contribute()),
                    // contributes to its branch too: not in a repeat statement
                    AssignOp::IndirectBranch => self.refused_by(true),
                    _ => None,
                };
                if let Some(ctx) = refused_by {
                    self.diagnostics.push(BodyValidationDiagnostic::IllegalContribute { stmt, ctx })
                }
                // A destination that the context does not allow would be an error once more.
                // What only the repeat statement refuses still drives its branch: a probe of
                // that branch is not one of a branch that nothing drives.
                let validate_dst = match refused_by {
                    None => true,
                    Some(BodyCtx::Repeat(_)) => self.ctx.allow_contribute(),
                    Some(_) => false,
                };
                if validate_dst && self.infer.assignment_destination.contains_key(&stmt) {
                    self.validate_assignment_dst(dst, stmt);
                }
                self.validate_array_arg_write(stmt, dst);

                return;
            }
            Stmt::EventControl { ref events, body } => {
                // not in an analog initial block and, whatever its events are, not in a
                // repeat statement. The context is kept so that its body is still checked
                // for what that context does not allow.
                if let Some(ctx) = self.refused_by(self.ctx != BodyCtx::AnalogInitialBlock) {
                    self.diagnostics
                        .push(BodyValidationDiagnostic::IllegalEventControl { stmt, ctx });
                    let old = replace(&mut self.in_refused_event_control, true);
                    self.validate_stmt(body);
                    self.in_refused_event_control = old;
                    return;
                }
                // a monitored event must be reached in every evaluation
                if self.ctx != BodyCtx::AnalogBlock {
                    for event in events {
                        if let Event::Monitored { kind, call, .. } = *event {
                            let kind = IllegalCtxAccessKind::EventFunction {
                                name: kind.name(),
                                non_const_dominator: self.non_const_dominator.clone(),
                            };
                            let err = IllegalCtxAccess { kind, ctx: self.ctx, expr: call };
                            self.diagnostics.push(BodyValidationDiagnostic::IllegalCtxAccess(err));
                        }
                    }
                }
                for event in events {
                    if let Event::Named { name } = *event {
                        if let Some(event) = self.validate_named_event(name) {
                            match self.ctx {
                                // nested event controls are not allowed (Verilog-AMS 2023,
                                // 5.10)
                                BodyCtx::EventControl => self.diagnostics.push(
                                    BodyValidationDiagnostic::NestedNamedEvent { name, event },
                                ),
                                // nor, as for an event function, event controls under a
                                // condition that is not constant or in a loop (5.8.4, 5.9)
                                BodyCtx::Conditional => self.diagnostics.push(
                                    BodyValidationDiagnostic::ConditionalNamedEvent {
                                        name,
                                        event,
                                        non_const_dominator: self.non_const_dominator.clone(),
                                    },
                                ),
                                _ => (),
                            }
                        }
                    }
                }
                let old = replace(&mut self.ctx, BodyCtx::EventControl);
                // the arguments of an event function may probe the circuit but, like the
                // statement, must not use analog operators
                for event in events {
                    if let Event::Monitored { args, .. } = event {
                        for &arg in args.iter().flatten() {
                            self.validate_expr(arg, stmt);
                        }
                    }
                }
                // without `-s` one global event in the list makes the statement run in
                // every evaluation; the statement of other events runs at its events
                let global = events.iter().find_map(|event| match *event {
                    Event::Global { kind, .. } if !self.db.full_semantics() => Some((kind, stmt)),
                    _ => None,
                });
                let old_global = replace(&mut self.global_event, global);
                self.validate_stmt(body);
                self.global_event = old_global;
                self.ctx = old;
                return;
            }
            Stmt::EventTrigger { event } => {
                // a named event is triggered by the statement of an event control only
                if self.ctx != BodyCtx::EventControl && !self.in_refused_event_control {
                    self.diagnostics.push(BodyValidationDiagnostic::IllegalEventTrigger { stmt });
                }
                self.validate_named_event(event);
                return;
            }
            Stmt::Block { ref body } => {
                body.iter().for_each(|stmt| self.validate_stmt(*stmt));
                return;
            }

            Stmt::Missing | Stmt::Empty | Stmt::Break | Stmt::Continue | Stmt::Return => return,

            Stmt::Expr(e) => {
                self.validate_expr(e, stmt);
                return;
            }

            // The count is evaluated once, where the statement stands, so it makes no
            // condition for the body. It is a part of the statement: what a repeat
            // statement does not allow is not allowed in its count either.
            Stmt::RepeatLoop { count, body } => {
                let in_repeat = replace(&mut self.in_repeat, Some(stmt));
                self.validate_expr(count, stmt);
                self.validate_stmt(body);
                self.in_repeat = in_repeat;
                return;
            }

            Stmt::ForLoop { cond, body, .. } | Stmt::WhileLoop { cond, body } => {
                self.validate_loop_is_left(stmt, cond, body);
                cond
            }

            Stmt::If { cond, .. } => cond,

            Stmt::Case { discr, ref case_arms } => {
                // The item expressions of a case statement in a repeat statement are a part
                // of what the loop holds: they are validated where the case statement
                // stands. (Outside of a repeat statement they are not looked at, as before.)
                if self.in_repeat.is_some() {
                    for arm in case_arms {
                        if let CaseCond::Vals(ref vals) = arm.cond {
                            for &val in vals {
                                self.validate_expr(val, stmt);
                            }
                        }
                    }
                }
                discr
            }
        };

        self.validate_condition(cond, stmt, |s| {
            s.body.stmts[stmt].walk_child_stmts(|stmt| s.validate_stmt(stmt))
        });
    }

    /// The lint `infinite_loop`: a loop whose condition is a number that is not zero is only
    /// left by a jump statement, `while (1) begin ... if (done) break; ... end`. Without
    /// one the evaluation of the module does not end.
    ///
    /// Only the number is seen. A condition that is always true for another reason (a
    /// parameter, `1 == 1`) is not, and neither is a break statement that is never reached.
    fn validate_loop_is_left(&mut self, stmt: StmtId, cond: ExprId, body: StmtId) {
        let always = match self.body.exprs[cond] {
            Expr::Literal(Literal::Int(val)) => val != 0,
            Expr::Literal(Literal::Float(val)) => f64::from(val) != 0.0,
            Expr::Literal(Literal::Inf) => true,
            _ => false,
        };
        if always && !leaves_loop(self.body, body, true) {
            self.diagnostics.push(BodyValidationDiagnostic::InfiniteLoop { stmt, cond });
        }
    }

    /// "An event name shall be declared explicitly before it is used" (Verilog-AMS 2023,
    /// 5.10.4): the declaration of the named event that `name` triggers or waits for
    /// must stand above it in the source. Returns the event (`None` if `name` is not one,
    /// which inference has reported).
    fn validate_named_event(&mut self, name: ExprId) -> Option<NamedEventId> {
        let event = match self.infer.expr_types[name] {
            Ty::NamedEvent(event) => event,
            _ => return None,
        };
        let root_file = event.lookup(self.db.upcast()).scope.root_file;
        let parse = self.db.parse(root_file);
        let ast_id_map = self.db.ast_id_map(root_file);
        let declared = ScopeDefItem::from(event).text_range(self.db.upcast(), &ast_id_map, &parse);
        let body_sm = self.db.body_source_map(self.owner);
        let used = body_sm.expr_map_back[name].as_ref().map(|name| name.range());
        if let (Some(declared), Some(used)) = (declared, used) {
            if used.start() < declared.start() {
                self.diagnostics
                    .push(BodyValidationDiagnostic::EventUsedBeforeDeclaration { name, event });
            }
        }
        Some(event)
    }

    fn validate_condition(
        &mut self,
        cond: ExprId,
        stmt: StmtId,
        f: impl FnOnce(&mut Self),
    ) -> Option<Box<[ExprId]>> {
        if self.ctx == BodyCtx::AnalogBlock || self.ctx == BodyCtx::Conditional {
            let mut non_const_access = Vec::new();
            ExprValidator {
                parent: self,
                cond_diagnostic_sink: Some(&mut non_const_access),
                write: false,
                stmt,
            }
            .validate_expr(cond);

            if !non_const_access.is_empty() {
                let non_const_dominator =
                    replace(&mut self.non_const_dominator, non_const_access.into_boxed_slice());
                let ctx = replace(&mut self.ctx, BodyCtx::Conditional);
                f(self);
                self.ctx = ctx;
                return Some(replace(&mut self.non_const_dominator, non_const_dominator));
            }
        } else {
            self.validate_expr(cond, stmt);
        }

        f(self);
        None
    }

    /// The write to an `input` argument of an analog function that is an array. The
    /// elements of such an argument are variables of the function
    /// (`FunctionData::arg_array`), so the assignment to one of them is found here: with a
    /// constant index, with an index that is known when the module runs, and of the whole
    /// array.
    fn validate_array_arg_write(&mut self, stmt: StmtId, dst: ExprId) {
        let written: &[VarId] = match self.infer.assignment_destination.get(&stmt) {
            Some(AssignDst::Var(var)) => std::slice::from_ref(var),
            Some(AssignDst::ArrayElem(elem)) => self.infer.array_selects[elem].elems.vars(),
            Some(_) => return,
            None => match self.infer.array_assigns.get(&stmt) {
                Some(assign) => &assign.dst,
                None => return,
            },
        };
        self.validate_array_arg_vars_write(written, dst)
    }

    /// As [`Self::validate_array_arg_write`], for the argument `dst` that a built-in writes
    /// ([`BuiltinWrite`])
    fn validate_array_arg_dst(&mut self, dst: ExprId) {
        let written: &[VarId] =
            match (self.infer.array_selects.get(&dst), &self.infer.expr_types[dst]) {
                (Some(select), _) => select.elems.vars(),
                (None, Ty::Var(_, var)) => std::slice::from_ref(var),
                _ => return,
            };
        self.validate_array_arg_vars_write(written, dst)
    }

    /// The variables `written` are assigned by way of `dst`: an error if one of them is an
    /// element of an `input` argument that is an array
    fn validate_array_arg_vars_write(&mut self, written: &[VarId], dst: ExprId) {
        let DefWithBodyId::FunctionId(fun) = self.owner else { return };
        let fun_info = self.db.function_data(fun);
        for (id, arg) in fun_info.args.iter_enumerated() {
            if arg.is_output {
                continue;
            }
            let Some(array) = fun_info.arg_array(self.db.upcast(), fun, id) else { continue };
            let elems = array.elements(self.db.upcast());
            if written.iter().any(|var| elems.vars().contains(var)) {
                self.diagnostics.push(BodyValidationDiagnostic::WriteToInputArg {
                    expr: dst,
                    arg: FunctionArgLoc { fun, id },
                });
                return;
            }
        }
    }

    fn validate_expr(&mut self, expr: ExprId, stmt: StmtId) {
        ExprValidator { parent: self, cond_diagnostic_sink: None, write: false, stmt }
            .validate_expr(expr)
    }

    fn validate_assignment_dst(&mut self, expr: ExprId, stmt: StmtId) {
        ExprValidator { parent: self, cond_diagnostic_sink: None, write: true, stmt }
            .validate_expr(expr)
    }
}

struct ExprValidator<'a, 'b> {
    parent: &'a mut BodyValidator<'b>,
    cond_diagnostic_sink: Option<&'a mut Vec<ExprId>>,
    write: bool,
    stmt: StmtId,
}

impl ExprValidator<'_, '_> {
    fn report_illegal_access(&mut self, kind: IllegalCtxAccessKind, expr: ExprId) {
        let err = IllegalCtxAccess { kind, ctx: self.parent.ctx, expr };
        self.report(BodyValidationDiagnostic::IllegalCtxAccess(err));
    }

    /// `refused_by` is the context that does not allow the access, if there is one
    fn check_access(
        &mut self,
        kind: impl FnOnce(&Self) -> IllegalCtxAccessKind,
        expr: ExprId,
        refused_by: Option<BodyCtx>,
    ) {
        if let Some(sink) = &mut self.cond_diagnostic_sink {
            sink.push(expr)
        }

        if let Some(ctx) = refused_by {
            let err = IllegalCtxAccess { kind: kind(self), ctx, expr };
            self.report(BodyValidationDiagnostic::IllegalCtxAccess(err));
        }
    }

    fn report(&mut self, diagnostic: BodyValidationDiagnostic) {
        self.parent.diagnostics.push(diagnostic)
    }

    fn report_illegal_nature_access(
        &mut self,
        branch: String,
        nets: &[NodeId],
        access_nature: Option<NatureId>,
        access_expr: ExprId,
    ) {
        let db = self.parent.db;
        let disciplines: Vec<_> = nets.iter().filter_map(|&net| db.node_discipline(net)).collect();
        // nets without a discipline are reported elsewhere
        if disciplines.is_empty() {
            return;
        }
        // show the candidates of the first discipline that does not resolve the access
        let failing = access_nature.and_then(|access_nature| {
            disciplines.iter().copied().find(|&discipline| {
                let info = db.discipline_info(discipline);
                !info.is_natureless() && info.access(access_nature, db).is_none()
            })
        });
        let discipline = failing
            .or_else(|| {
                disciplines.iter().copied().find(|&it| !db.discipline_info(it).is_natureless())
            })
            .unwrap_or(disciplines[0]);
        let discipline = db.discipline_info(discipline);

        let nature_info = |nature: NatureId| {
            let access = db.nature_info(NatureKey::Decl(nature)).access.clone()?;
            Some((db.nature_data(nature).name.clone(), access))
        };
        let pot = discipline.potential.and_then(nature_info);
        let flow = discipline.flow.and_then(nature_info);
        self.parent.diagnostics.push(BodyValidationDiagnostic::IncompatibleNatureAccess {
            candidates: [pot, flow],
            access_nature,
            access_expr,
            branch,
        })
    }

    /// Checks that the disciplines of the nodes of an implicit branch are compatible
    fn validate_implicit_branch(&mut self, expr: ExprId, node1: NodeId, node2: NodeId) -> bool {
        let db = self.parent.db;
        if let (Some(discipline1), Some(discipline2)) =
            (db.node_discipline(node1), db.node_discipline(node2))
        {
            if !DisciplineTy::compatible(db, discipline1, discipline2) {
                self.report(BodyValidationDiagnostic::IncompatibleImplicitBranch {
                    access: expr,
                    node1,
                    node2,
                });
                return false;
            }
        }
        true
    }

    /// Keeps an access of a branch for what is said about the flow probes of the module at
    /// the end of the body: a contribution to the branch, or a probe of its potential or of
    /// its flow. `nets` are the nets of the branch.
    fn branch_access(
        &mut self,
        branch: BranchWrite,
        nets: (NodeId, Option<NodeId>),
        call: BuiltIn,
        expr: ExprId,
    ) {
        // The contributions to a branch of an instance are in the module of the instance,
        // and not in this body: nothing says here that the branch is a probe.
        let db = self.parent.db.upcast();
        let own = match self.parent.owner {
            DefWithBodyId::ModuleId { module, .. } => Some(module),
            _ => None,
        };
        let of_an_instance = match branch {
            BranchWrite::Named(branch) => branch.lookup(db).scope.module(db) != own,
            BranchWrite::Unnamed { hi, lo } => {
                let other = |node: NodeId| Some(node.lookup(db).module) != own;
                other(hi) && lo.map_or(true, other)
            }
        };
        if of_an_instance && !self.write {
            return;
        }
        let nets = match nets {
            (hi, Some(lo)) if hi < lo => (lo, Some(hi)),
            nets => nets,
        };
        self.parent.branch_nets.insert(branch, nets);
        if self.write {
            if !self.parent.contributed.contains(&branch) {
                self.parent.contributed.push(branch);
            }
        } else if call == BuiltIn::flow {
            self.parent.flow_reads.push((branch, self.stmt, expr))
        } else {
            self.parent.potential_reads.push((branch, self.stmt, expr))
        }
    }

    /// Checks `potential(...)` / `flow(...)` of a branch between `nets`: whether the branch
    /// has that
    fn validate_flow_or_pot(&mut self, expr: ExprId, call: BuiltIn, nets: &[NodeId]) -> bool {
        let db = self.parent.db;
        // nets without a discipline are reported elsewhere
        if nets.iter().all(|&net| db.node_discipline(net).is_none()) {
            return false;
        }
        let is_pot = call == BuiltIn::potential;
        let slot = if is_pot { DisciplineSlot::Potential } else { DisciplineSlot::Flow };
        if !nets_slot_ok(db, nets, slot) {
            self.report(BodyValidationDiagnostic::IllegalNatureAccess {
                is_pot,
                access_expr: expr,
            });
            return false;
        }
        true
    }

    fn validate_nature_access(
        &mut self,
        access_nature: NatureId,
        access_expr: ExprId,
        args: &[ExprId],
    ) {
        let db = self.parent.db;
        let (branch, nets) = match self.parent.infer.resolved_signatures.get(&access_expr).copied()
        {
            Some(NATURE_ACCESS_BRANCH) => {
                let branch = self.parent.infer.expr_types[args[0]].unwrap_branch();
                match db.branch_info(branch) {
                    Some(branch_info) => {
                        (db.branch_data(branch).name.to_string(), branch_info.kind.nets())
                    }
                    None => return,
                }
            }

            Some(NATURE_ACCESS_NODE_GND) => {
                let node = self.parent.infer.expr_types[args[0]].unwrap_node();
                (format!("({})", db.node_data(node).name), vec![node])
            }

            Some(NATURE_ACCESS_NODES) => {
                let node1 = self.parent.infer.expr_types[args[0]].unwrap_node();
                let node2 = self.parent.infer.expr_types[args[1]].unwrap_node();
                if !self.validate_implicit_branch(access_expr, node1, node2) {
                    return;
                }
                let name = format!("({}, {})", db.node_data(node1).name, db.node_data(node2).name);
                (name, vec![node1, node2])
            }

            Some(NATURE_ACCESS_PORT_FLOW) => {
                let node = self.parent.infer.expr_types[args[0]].unwrap_port_flow();
                (format!("(<{}>)", db.node_data(node).name), vec![node])
            }
            Some(_) => unreachable!(),
            None => return,
        };
        self.report_illegal_nature_access(branch, &nets, Some(access_nature), access_expr)
    }

    fn validate_expr(&mut self, expr: ExprId) {
        match self.parent.body.exprs[expr] {
            Expr::Call { ref fun, ref args, .. } => {
                match self.parent.infer.resolved_calls.get(&expr) {
                    Some(ResolvedFun::BuiltIn(builtin)) => {
                        let signature = self.parent.infer.resolved_signatures.get(&expr);
                        self.validate_builtin(fun, expr, args, *builtin, signature.cloned());
                        return;
                    }
                    Some(ResolvedFun::InvalidNatureAccess(nature)) => {
                        self.validate_nature_access(*nature, expr, args);
                        return;
                    }
                    Some(&ResolvedFun::User { func, .. }) => self.validate_user_call(expr, func),
                    _ => (),
                }
            }

            Expr::Select { cond, then_val, else_val } => {
                if let Some(non_const_dominators) =
                    self.parent.validate_condition(cond, self.stmt, |s| {
                        let mut validator = ExprValidator {
                            parent: s,
                            cond_diagnostic_sink: self.cond_diagnostic_sink.as_deref_mut(),
                            write: false,
                            stmt: self.stmt,
                        };
                        validator.validate_expr(then_val);
                        validator.validate_expr(else_val);
                    })
                {
                    if let Some(sink) = &mut self.cond_diagnostic_sink {
                        sink.extend(non_const_dominators.to_vec())
                    }
                }
                // the condition and both values are validated: once is enough
                return;
            }

            Expr::Path { port: false, .. } => {
                match self.parent.infer.expr_types[expr] {
                    Ty::FunctionVar { arg: Some(arg), fun, .. } => {
                        let is_output = self.parent.db.function_data(fun).args[arg].is_output;
                        if self.write && !is_output {
                            self.report(BodyValidationDiagnostic::WriteToInputArg {
                                expr,
                                arg: FunctionArgLoc { fun, id: arg },
                            })
                        }
                    }

                    Ty::Var(_, var) => {
                        self.check_access(
                            |__| IllegalCtxAccessKind::Var(var),
                            expr,
                            (!self.parent.ctx.allow_var_ref()).then_some(self.parent.ctx),
                        );
                    }
                    // an array that is read as a whole
                    _ => self.validate_init_element(expr),
                };
                self.validate_param_read(expr);
                self.validate_init_read(expr);
                return;
            }

            // an element of an array: the indices are looked at below
            Expr::BitSelect { port: false, .. } => {
                self.validate_param_read(expr);
                self.validate_init_read(expr);
                self.validate_init_element(expr)
            }

            _ => (),
        }

        self.parent.body.exprs[expr].walk_child_exprs(|child| self.validate_expr(child))
    }

    /// "[...] constant numbers and previously defined parameters." (Verilog-AMS 2023, 3.4)
    /// `expr` in the value of a parameter reads a parameter that is declared after it
    /// ([`later_param`]): by its name, as an element of an array (`arr[1]`, `arr[i]`) or
    /// as an array that is read as a whole (`fsum(arr)`).
    fn validate_param_read(&mut self, expr: ExprId) {
        let DefWithBodyId::ParamId(def) = self.parent.owner else { return };
        if let Some((param, whole)) = later_param(self.parent.db, self.parent.infer, def, expr) {
            self.report(BodyValidationDiagnostic::IllegalParamAccess {
                def,
                expr,
                param,
                whole,
                alias: None,
                via: Vec::new(),
            })
        } else if let Some(alias) = self.names_own_param(def, expr) {
            self.report(BodyValidationDiagnostic::IllegalParamAccess {
                def,
                expr,
                param: def,
                whole: false,
                alias,
                via: Vec::new(),
            })
        }
    }

    /// Whether `expr` in the value or the range of the parameter `def` reads `def` itself
    /// (`parameter real q = q;`, `parameter real q = 1.0 from [0:q];`): the parameter is
    /// not defined before its own declaration. `Some(None)` if `expr` is a name of `def`,
    /// `Some(Some(alias))` if it is the alias `alias` of `def`.
    ///
    /// A name of `def` is what leads to it, however it is written (`q`, `m.q`,
    /// `$root.m.q`). Where `def` is an element of an array, that is its index (`arr[1]`,
    /// `m.arr[1]`), an index that selects among elements of which it is one (`arr[k]`),
    /// and the name of the array, which is read or asked for as a whole (`fsum(arr)`,
    /// `$param_given(arr)`). The elements are defined one after the other: one that is
    /// declared before `def` is read like any parameter before it (`{1.0, arr[0]}`).
    ///
    /// An alias of `def` (`parameter real p = a; aliasparam a = p;`) is a name of `def`
    /// too, with a declared type and without one: "The alias_identifier shall not occur
    /// anywhere else in the module" (Verilog-AMS 2023, 3.4.7), and what the value would
    /// read is the parameter that it defines.
    fn names_own_param(&self, def: ParamId, expr: ExprId) -> Option<Option<AliasParamId>> {
        let (db, infer) = (self.parent.db, self.parent.infer);
        let elems = match infer.array_selects.get(&expr) {
            Some(select) => Some(&select.elems),
            None => infer.array_refs.get(&expr),
        };
        if let Some(ArrayElems::Params(elems)) = elems {
            return elems.contains(&def).then_some(None);
        }
        let &Ty::Param(_, param) = infer.expr_types.get(expr)? else { return None };
        let Expr::Path { path, .. } = &self.parent.body.exprs[expr] else {
            // an element by its index
            return (param == def).then_some(None);
        };
        let scope = self.parent.body.stmt_scopes[self.stmt];
        // the name of an array stands for the array, which is given or not as a whole
        let array = path.as_ident().and_then(|name| scope.resolve_array(db.upcast(), &name));
        if let Some(ArrayElems::Params(elems)) = array.map(|array| array.elements(db.upcast())) {
            return elems.contains(&def).then_some(None);
        }
        if param != def {
            return None;
        }
        match scope.resolve_path(db.upcast(), path) {
            Ok(ResolvedPath::ScopeDefItem(ScopeDefItem::AliasParamId(alias))) => Some(Some(alias)),
            _ => Some(None),
        }
    }

    /// `expr` in the initial value of a variable of an analog function reads an argument of
    /// the function or the value of the function ([`init_read`]). In the value or the range
    /// of a parameter that the function declares it is the error of a variable in a
    /// constant: "parameter_identifier = constant_mintypmax_expression { value_range }"
    /// (Verilog-AMS 2023, Syntax 3-2), and the set-up that works the parameter out has no
    /// call of the function.
    fn validate_init_read(&mut self, expr: ExprId) {
        let owner = self.parent.owner;
        if !matches!(owner, DefWithBodyId::VarId(_) | DefWithBodyId::ParamId(_)) {
            return;
        }
        let Some((fun, arg)) = init_read(self.parent.db, self.parent.infer, expr) else { return };
        match owner {
            DefWithBodyId::VarId(var) => {
                self.report(BodyValidationDiagnostic::InitReadsFunction { expr, var, fun, arg })
            }
            _ => self.report_illegal_access(IllegalCtxAccessKind::FunctionVar, expr),
        }
    }

    /// `expr`, an element of an array or an array as a whole, in a constant reads a
    /// variable (`real w[0:1]; real t = w[0];`, by a number or by an index, and `real t =
    /// fsum(w);`): no constant, as the name of a variable is none. The constants are the
    /// initial value of a variable, of a module, of a named block or of an analog
    /// function, and the value and the range of a parameter. An element of an argument
    /// and an argument as a whole have their own error ([`Self::validate_init_read`]); an
    /// array parameter is none of these.
    fn validate_init_element(&mut self, expr: ExprId) {
        let (db, infer) = (self.parent.db, self.parent.infer);
        let constant =
            matches!(self.parent.owner, DefWithBodyId::VarId(_) | DefWithBodyId::ParamId(_));
        if !constant || init_read(db, infer, expr).is_some() {
            return;
        }
        // an array that is read as a whole is named as the array
        let mut whole = false;
        let elem = match infer.expr_types.get(expr) {
            Some(&Ty::Var(_, var)) => Some(var),
            _ => {
                let elems = match infer.array_selects.get(&expr) {
                    Some(select) => Some(&select.elems),
                    None => {
                        whole = true;
                        infer.array_refs.get(&expr)
                    }
                };
                elems.and_then(|elems| elems.vars().first().copied())
            }
        };
        if let Some(elem) = elem {
            let ctx = self.parent.ctx;
            let kind = if whole {
                IllegalCtxAccessKind::VarArray(elem)
            } else {
                IllegalCtxAccessKind::Var(elem)
            };
            self.check_access(|_| kind, expr, (!ctx.allow_var_ref()).then_some(ctx));
        }
    }

    /// Checks a `$random`/`$arandom`/`$dist_*`/`$rdist_*` call. Typed calls
    /// (`$arandom(seed, type)`) are allowed everywhere. Untyped calls need full
    /// Verilog-A semantics and are not allowed in analog initial blocks. In
    /// initializers only a constant seed is allowed (only `$arandom` and
    /// `$rdist_*`).
    fn validate_random(
        &mut self,
        expr: ExprId,
        args: &[ExprId],
        call: BuiltIn,
        signature: Option<Signature>,
    ) {
        let signature = signature.unwrap_or(NO_SIGNATURE);
        let Some(form) = RandomForm::new(call, signature) else { return };
        let kind = match form {
            RandomForm::Typed => {
                let valid = matches!(
                    &self.parent.body.exprs[*args.last().unwrap()],
                    Expr::Literal(Literal::String(ty)) if matches!(&**ty, "global" | "instance")
                );
                if valid {
                    return;
                }
                IllegalRandomKind::InvalidType
            }
            _ if !self.parent.db.full_semantics() => IllegalRandomKind::RequiresFullSemantics,
            _ => {
                let init_kind = match self.parent.owner {
                    DefWithBodyId::ModuleId { initial: true, .. } => {
                        Some(IllegalRandomKind::AnalogInitial)
                    }
                    DefWithBodyId::VarId(_) => Some(IllegalRandomKind::VarInit),
                    DefWithBodyId::ModuleId { initial: false, .. }
                    | DefWithBodyId::FunctionId(_) => None,
                    _ => Some(IllegalRandomKind::ParamInit),
                };
                match (form, init_kind) {
                    (_, Some(IllegalRandomKind::AnalogInitial)) => IllegalRandomKind::AnalogInitial,
                    (RandomForm::ConstSeed, _) if !self.is_const_expr(args[0]) => {
                        IllegalRandomKind::NonConstSeed
                    }
                    (RandomForm::ConstSeed, _) | (_, None) => return,
                    (_, Some(kind)) => kind,
                }
            }
        };
        self.report(BodyValidationDiagnostic::IllegalRandom { expr, kind, fun: None })
    }

    /// Analog initial blocks and initializers must not call functions that contain
    /// untyped `$random`/`$arandom` calls (initializers allow a constant seed).
    fn validate_user_call(&mut self, expr: ExprId, fun: FunctionId) {
        // A call is compiled in place, with the statements of the function: one that leads
        // back to the function it stands in would never end. The initial value of a variable
        // of a function is of that function.
        let owner = match self.parent.owner {
            DefWithBodyId::FunctionId(owner) => Some(owner),
            DefWithBodyId::VarId(var) => var_function(self.parent.db.upcast(), var),
            _ => None,
        };
        if let Some(owner) = owner {
            let mut visited = HashSet::default();
            if let Some(via) = call_path(self.parent.db, fun, owner, &mut visited) {
                self.report(BodyValidationDiagnostic::RecursiveFunction { expr, fun: owner, via })
            }
        }

        // A function that reads what the place of the call does not have: the value of a
        // parameter is computed where the model is set up, the initial value of a variable
        // where the instance is.
        let def = match self.parent.owner {
            DefWithBodyId::ParamId(def) if self.is_param_value() => Some(Some(def)),
            DefWithBodyId::VarId(_) => Some(None),
            _ => None,
        };
        if let Some(def) = def {
            let mut visited = HashSet::default();
            match const_read(self.parent.db, fun, def, &mut visited) {
                Some((ConstRead::Builtin(name), via)) => {
                    let kind = IllegalCtxAccessKind::BuiltinInFunction { name, via };
                    self.report_illegal_access(kind, expr)
                }
                Some((ConstRead::AnalysisFun(name), via)) => {
                    let kind = IllegalCtxAccessKind::AnalysisFunInFunction { name, via };
                    self.report_illegal_access(kind, expr)
                }
                Some((ConstRead::LaterParam { def, param, whole }, via)) => {
                    self.report(BodyValidationDiagnostic::IllegalParamAccess {
                        def,
                        expr,
                        param,
                        whole,
                        alias: None,
                        via,
                    })
                }
                None => (),
            }
        }

        // a file task of the function, where the place of the call allows none, or where
        // it runs in every evaluation
        if self.refuses_file_task() {
            let mut visited = HashSet::default();
            if let Some((name, via)) = file_task_in(self.parent.db, fun, &mut visited) {
                let kind = IllegalCtxAccessKind::BuiltinInFunction { name, via };
                self.report_illegal_access(kind, expr)
            }
        } else if self.parent.global_event.is_some() {
            let mut visited = HashSet::default();
            if let Some((task, via)) = file_task_in(self.parent.db, fun, &mut visited) {
                self.report_file_task_in_event(expr, task, via)
            }
        }

        let (kind, allow_const) = match self.parent.owner {
            DefWithBodyId::ModuleId { initial: true, .. } => {
                (IllegalRandomKind::AnalogInitial, false)
            }
            DefWithBodyId::VarId(_) => (IllegalRandomKind::VarInit, true),
            DefWithBodyId::ParamId(_) => (IllegalRandomKind::ParamInit, true),
            _ => return,
        };
        // without full semantics the function body reports the calls
        if !self.parent.db.full_semantics() {
            return;
        }
        let mut visited = HashSet::default();
        if calls_untyped_random(self.parent.db, fun, allow_const, &mut visited) {
            self.report(BodyValidationDiagnostic::IllegalRandom { expr, kind, fun: Some(fun) })
        }
    }

    /// Whether what is validated is the default value or the range of a parameter, or the
    /// value of a local parameter, where a read of [`is_simulation_value`] is reported. The
    /// range of an array is lowered once for each element from the same syntax: what is
    /// wrong with it is reported for the first one.
    fn is_param_value(&self) -> bool {
        let DefWithBodyId::ParamId(param) = self.parent.owner else { return false };
        let is_range = self.parent.body.entry_stmts.first() != Some(&self.stmt);
        let data = self.parent.db.param_data(param);
        !(is_range && data.elem.as_ref().map_or(false, |elem| elem.pos != 0))
    }

    /// The lint `file_task_in_event` for the call `expr` of the file task `task`, or of an
    /// analog function that has it (`via`), in the statement of a global event
    fn report_file_task_in_event(&mut self, expr: ExprId, task: Name, via: Vec<FunctionId>) {
        if let Some((event, event_stmt)) = self.parent.global_event {
            let stmt = self.stmt;
            self.report(BodyValidationDiagnostic::FileTaskInEvent {
                expr,
                stmt,
                event_stmt,
                task,
                event,
                via,
            })
        }
    }

    /// Whether a file task is refused here ([`BodyCtx::allow_file_task`]). The range of
    /// an array of parameters is validated once for each element: it is reported for
    /// the first one, see [`Self::is_param_value`].
    fn refuses_file_task(&self) -> bool {
        !self.parent.ctx.allow_file_task()
            && (!matches!(self.parent.owner, DefWithBodyId::ParamId(_)) || self.is_param_value())
    }

    /// Constant expression: literals and parameters combined with operators
    fn is_const_expr(&self, expr: ExprId) -> bool {
        match self.parent.body.exprs[expr] {
            Expr::Literal(_) => true,
            Expr::Path { port: false, .. } => {
                matches!(self.parent.infer.expr_types[expr], Ty::Param(..))
            }
            Expr::UnaryOp { expr, .. } => self.is_const_expr(expr),
            Expr::BinaryOp { lhs, rhs, .. } => self.is_const_expr(lhs) && self.is_const_expr(rhs),
            Expr::Select { cond, then_val, else_val } => {
                self.is_const_expr(cond)
                    && self.is_const_expr(then_val)
                    && self.is_const_expr(else_val)
            }
            _ => false,
        }
    }

    fn validate_builtin(
        &mut self,
        name: &Option<Path>,
        expr: ExprId,
        mut args: &[ExprId],
        call: BuiltIn,
        signature: Option<Signature>,
    ) {
        let writes = BuiltinWrite::new(call, signature);
        if matches!(
            call,
            BuiltIn::random
                | BuiltIn::arandom
                | BuiltIn::dist_uniform
                | BuiltIn::dist_normal
                | BuiltIn::dist_exponential
                | BuiltIn::dist_poisson
                | BuiltIn::dist_chi_square
                | BuiltIn::dist_t
                | BuiltIn::dist_erlang
                | BuiltIn::rdist_uniform
                | BuiltIn::rdist_normal
                | BuiltIn::rdist_exponential
                | BuiltIn::rdist_poisson
                | BuiltIn::rdist_chi_square
                | BuiltIn::rdist_t
                | BuiltIn::rdist_erlang
        ) {
            self.validate_random(expr, args, call, signature.clone());
        }

        match call {
            _ if call.is_unsupported() => self
                .parent
                .diagnostics
                .push(BodyValidationDiagnostic::UnsupportedFunction { expr, func: call }),
            BuiltIn::potential | BuiltIn::flow => self.check_access(
                |_| IllegalCtxAccessKind::NatureAccess,
                expr,
                (!self.parent.ctx.allow_nature_access()).then_some(self.parent.ctx),
            ),

            _ if call.is_analog_operator() && call != BuiltIn::ddx
                || call.is_analog_operator_sysfun() =>
            {
                // let non_const_dominator = if self.cond_diagnostic_sink.is_none() {
                // self.parent.non_const_dominator.clone()
                // } else {
                // vec![].into_boxed_slice()
                // };

                self.check_access(
                    |sel| IllegalCtxAccessKind::AnalogOperator {
                        name: name.as_ref().and_then(|p| p.as_ident()).unwrap(),
                        is_standard: call.is_analog_operator(),
                        non_const_dominator: sel.parent.non_const_dominator.clone(),
                    },
                    expr,
                    self.parent.refused_by(self.parent.ctx.allow_analog_operator()),
                )
            }

            _ if call.is_analysis_var() && !self.parent.ctx.allow_analysis_fun() => self
                .report_illegal_access(
                    IllegalCtxAccessKind::AnalysisFun {
                        name: name.as_ref().and_then(|p| p.as_ident()).unwrap(),
                    },
                    expr,
                ),
            BuiltIn::stop | BuiltIn::abstime | BuiltIn::analysis | BuiltIn::discontinuity
                if !self.parent.ctx.allow_analysis_state() =>
            {
                self.report_illegal_access(
                    IllegalCtxAccessKind::Builtin {
                        name: name.as_ref().and_then(|p| p.as_ident()).unwrap(),
                    },
                    expr,
                )
            }
            _ if is_file_task(call) && self.refuses_file_task() => self.report_illegal_access(
                IllegalCtxAccessKind::Builtin {
                    name: name.as_ref().and_then(|p| p.as_ident()).unwrap(),
                },
                expr,
            ),
            // in the statement of a global event without `-s`: in every evaluation
            _ if is_file_task(call) && self.parent.global_event.is_some() => {
                let task = name.as_ref().and_then(|p| p.as_ident()).unwrap();
                self.report_file_task_in_event(expr, task, Vec::new())
            }
            // The value of a parameter is computed where the model is set up: without a
            // temperature, a time and the ports of an instance. "[...] the initializer,
            // shall be a constant expression, that is, an expression containing only
            // constant numbers and previously defined parameters." (Verilog-AMS 2023,
            // 3.4) The initial value of a variable is that of the instance, which has
            // them.
            _ if is_simulation_value(call, args) && self.is_param_value() => self
                .report_illegal_access(
                    IllegalCtxAccessKind::Builtin {
                        name: name.as_ref().and_then(|p| p.as_ident()).unwrap(),
                    },
                    expr,
                ),
            // the samples are captured by an instance: no constant has them
            BuiltIn::table_model
                if matches!(self.parent.ctx, BodyCtx::Const | BodyCtx::ConstOrAnalysis) =>
            {
                self.report_illegal_access(
                    IllegalCtxAccessKind::Builtin {
                        name: name.as_ref().and_then(|p| p.as_ident()).unwrap(),
                    },
                    expr,
                )
            }
            _ => (),
        }

        match (call, signature) {
            (BuiltIn::potential | BuiltIn::flow, Some(NATURE_ACCESS_NODES)) => {
                let hi = self.parent.infer.expr_types[args[0]].unwrap_node();
                let lo = self.parent.infer.expr_types[args[1]].unwrap_node();
                if hi == lo {
                    self.report(BodyValidationDiagnostic::SameNetTwice(expr, self.stmt));
                }
                let branch = if hi >= lo {
                    BranchWrite::Unnamed { hi, lo: Some(lo) }
                } else {
                    BranchWrite::Unnamed { hi: lo, lo: Some(hi) }
                };
                if self.validate_implicit_branch(expr, hi, lo)
                    && self.validate_flow_or_pot(expr, call, &[hi, lo])
                {
                    self.branch_access(branch, (hi, Some(lo)), call, expr);
                }
            }

            (BuiltIn::potential | BuiltIn::flow, Some(NATURE_ACCESS_NODE_GND)) => {
                let node = self.parent.infer.expr_types[args[0]].unwrap_node();
                if self.parent.db.node_discipline(node).is_some() {
                    if self.validate_flow_or_pot(expr, call, &[node]) {
                        self.branch_access(
                            BranchWrite::Unnamed { hi: node, lo: None },
                            (node, None),
                            call,
                            expr,
                        );
                    }
                }
            }

            (BuiltIn::flow, Some(NATURE_ACCESS_PORT_FLOW)) => {
                let node = self.parent.infer.expr_types[args[0]].unwrap_port_flow();
                let node_data = self.parent.db.node_data(node);
                if !(node_data.is_input | node_data.is_output) {
                    self.report(BodyValidationDiagnostic::ExpectedPort { node, expr })
                }

                self.validate_flow_or_pot(expr, BuiltIn::flow, &[node]);
            }

            (BuiltIn::potential, Some(NATURE_ACCESS_PORT_FLOW)) => {
                self.report(BodyValidationDiagnostic::PotentialOfPortFlow { expr, branch: None })
            }

            (BuiltIn::potential | BuiltIn::flow, Some(NATURE_ACCESS_BRANCH)) => {
                let branch = self.parent.infer.expr_types[args[0]].unwrap_branch();

                if let Some(branch_info) = self.parent.db.branch_info(branch) {
                    match branch_info.kind {
                        BranchKind::PortFlow(_) => {
                            if call == BuiltIn::potential {
                                self.report(BodyValidationDiagnostic::PotentialOfPortFlow {
                                    expr,
                                    branch: Some(branch),
                                })
                            } else if !self.write {
                                self.validate_flow_or_pot(
                                    expr,
                                    BuiltIn::flow,
                                    &branch_info.kind.nets(),
                                );
                            }
                        }
                        // a branch that is declared is a branch of its own, beside
                        // the unnamed branch between its two nets
                        BranchKind::NodeGnd(node) => {
                            if self.validate_flow_or_pot(expr, call, &[node]) {
                                let branch = BranchWrite::Named(branch);
                                self.branch_access(branch, (node, None), call, expr);
                            }
                        }
                        BranchKind::Nodes(hi, lo) => {
                            if self.validate_flow_or_pot(expr, call, &[hi, lo]) {
                                let branch = BranchWrite::Named(branch);
                                self.branch_access(branch, (hi, Some(lo)), call, expr);
                            }
                        }
                    }
                }
            }

            (BuiltIn::port_connected, _) => {
                // inference has reported an argument that is not a net (a named event), and
                // a call without an argument
                let port = args.first().map(|&arg| &self.parent.infer.expr_types[arg]);
                if let Some(&Ty::Node(node)) = port {
                    let node_data = self.parent.db.node_data(node);
                    if !(node_data.is_input | node_data.is_output) {
                        self.report(BodyValidationDiagnostic::ExpectedPort { node, expr })
                    }
                }
            }

            (
                BuiltIn::noise_table | BuiltIn::noise_table_log,
                Some(NOISE_TABLE_INLINE | NOISE_TABLE_INLINE_NAME),
            ) => self.validate_const_expr(args[0]),
            (BuiltIn::discontinuity, _) if !args.is_empty() => self.validate_const_expr(args[0]),
            // `$param_given(arr[1])` asks whether the array is given, which is no read of
            // the element: its indices are looked at, as before
            (BuiltIn::param_given, _) => {
                let arg = args.first().map(|&arg| &self.parent.body.exprs[arg]);
                if let Some(Expr::BitSelect { indices, .. }) = arg {
                    for &index in indices {
                        self.validate_expr(index)
                    }
                    args = &[];
                }
            }
            (func @ (BuiltIn::simparam | BuiltIn::simparam_str), _) => {
                // With full Verilog-A semantics the set-up of the instance runs the analog
                // initial block: a call in it is answered there, as one in a constant is
                let initial = self.parent.ctx == BodyCtx::AnalogInitialBlock
                    && self.parent.db.full_semantics();
                let at_setup = self.parent.ctx == BodyCtx::Const || initial;
                // a call without the name of the parameter: inference has reported it, and
                // that is all there is to say about it
                if let (true, Some(&param)) = (at_setup, args.first()) {
                    let known = if let Expr::Literal(Literal::String(name)) =
                        &self.parent.body.exprs[param]
                    {
                        matches!(
                            (func, &**name),
                            (
                                BuiltIn::simparam,
                                "minr"
                                    | "imelt"
                                    | "shrink"
                                    | "imax"
                                    | "rthresh"
                                    | "scale"
                                    | "simulatorSubversion"
                                    | "simulatorVersion"
                                    | "tnom"
                            ) | (BuiltIn::simparam_str, "cwd" | "module" | "instance" | "path")
                        )
                    } else {
                        false
                    };

                    self.report(BodyValidationDiagnostic::ConstSimparam {
                        known,
                        initial,
                        expr,
                        stmt: self.stmt,
                    });
                }
            }

            (BuiltIn::absdelay, Some(ABSDELAY_MAX))
            | (BuiltIn::transition, Some(TRANSITION_DELAY_RISET_FALLT_TOL))
            | (BuiltIn::ddt, Some(DDT_TOL))
            | (BuiltIn::idt | BuiltIn::idtmod, Some(IDT_IC_ASSERT_TOL)) => {
                if let [other_args @ .., const_expr] = args {
                    // Do not type check const expr twice
                    args = other_args;
                    self.validate_const_expr(*const_expr);
                };
            }

            (
                func @ (BuiltIn::laplace_nd
                | BuiltIn::laplace_np
                | BuiltIn::laplace_zp
                | BuiltIn::laplace_zd),
                Some(_),
            ) => {
                // Roots are pairs of a real and an imaginary part (Verilog-AMS 2023,
                // 4.5.11.1): a vector of roots must have an even number of elements
                let roots: &[usize] = match func {
                    BuiltIn::laplace_zp => &[1, 2],
                    BuiltIn::laplace_zd => &[1],
                    BuiltIn::laplace_np => &[2],
                    _ => &[],
                };
                for &i in roots {
                    let Some(&arg) = args.get(i) else { continue };
                    if let Ty::Val(Type::Array { len, .. }) = &self.parent.infer.expr_types[arg] {
                        if len % 2 != 0 {
                            self.report(BodyValidationDiagnostic::LaplaceOddRoots {
                                expr: arg,
                                func,
                                len: *len,
                            });
                        }
                    }
                }

                // Denominator coefficients that are empty or all literal zeros: the
                // denominator is zero. (Only literals are known here; an array variable
                // or a parameter is not checked.)
                if matches!(func, BuiltIn::laplace_nd | BuiltIn::laplace_zd) {
                    if let Some(&den) = args.get(2) {
                        if let Expr::Array { vals: elems, .. } = &self.parent.body.exprs[den] {
                            let is_zero = |&e: &ExprId| match self.parent.body.exprs[e] {
                                Expr::Literal(Literal::Int(0)) => true,
                                Expr::Literal(Literal::Float(val)) => f64::from(val) == 0.0,
                                _ => false,
                            };
                            if elems.iter().all(is_zero) {
                                self.report(BodyValidationDiagnostic::LaplaceZeroDenominator {
                                    expr: den,
                                    func,
                                });
                            }
                        }
                    }
                }

                // args[0] (input signal) and args[1]/args[2] (num/den, or zero/pole) are
                // validated normally below: num/den may be either an array literal (whose
                // elements may be ordinary runtime expressions, e.g. parameters) or a bare
                // reference to a module-body array variable (Enhancement-4) -- neither is
                // required to be a compile-time constant, since each element is lowered as an
                // ordinary MIR value, not constant-folded. Only the optional trailing
                // tolerance/nature argument (unused, see Enhancement-4.md §1.3) still must be
                // constant.
                if let [_in, _num, _den, const_args @ ..] = args {
                    args = &args[..3];
                    for arg in const_args {
                        self.validate_const_expr(*arg)
                    }
                }
            }

            (BuiltIn::zi_nd | BuiltIn::zi_np | BuiltIn::zi_zd | BuiltIn::zi_zp, Some(_)) => {
                if let [_expr, const_args @ ..] = args {
                    args = &args[..1];
                    for arg in const_args {
                        self.validate_const_expr(*arg)
                    }
                }
            }

            _ => (),
        }

        // `$swrite` and `$sformat` assign their first argument
        if let (Some(BuiltinWrite::Text), [dst, vals @ ..]) = (writes, args) {
            let write = replace(&mut self.write, true);
            self.validate_expr(*dst);
            self.write = write;
            self.parent.validate_array_arg_dst(*dst);
            args = vals;
        }

        // `$sscanf` assigns the destinations of its conversions; the string that is read and
        // the format come before them, the arguments that it ignores behind them
        if writes == Some(BuiltinWrite::Scan) {
            let dsts = scan_dsts(self.parent.body, args);
            let (src, vals) = args.split_at(args.len().min(2));
            for arg in src {
                self.validate_expr(*arg)
            }
            for dst in dsts {
                let write = replace(&mut self.write, true);
                self.validate_expr(*dst);
                self.write = write;
                self.parent.validate_array_arg_dst(*dst);
            }
            args = &vals[dsts.len()..];
        }

        for arg in args {
            self.validate_expr(*arg)
        }
    }

    fn validate_const_expr(&mut self, expr: ExprId) {
        let old = replace(&mut self.parent.ctx, BodyCtx::Const);
        let sink = self.cond_diagnostic_sink.take();
        self.validate_expr(expr);
        self.cond_diagnostic_sink = sink;
        self.parent.ctx = old;
    }
}

/// The functions from `from` to one that calls `target`, each called by the one before it;
/// `None` if no call that `from` makes, itself or through the functions it calls, reaches
/// `target`. The calls of a function are those of its statements and, behind them, those
/// of the initial values of its variables.
fn call_path(
    db: &dyn HirTyDB,
    from: FunctionId,
    target: FunctionId,
    visited: &mut HashSet<FunctionId>,
) -> Option<Vec<FunctionId>> {
    if from == target {
        return Some(Vec::new());
    }
    if !visited.insert(from) {
        return None;
    }
    let vars = function_vars(db.upcast(), from).into_iter().map(DefWithBodyId::VarId);
    [DefWithBodyId::FunctionId(from)].into_iter().chain(vars).find_map(|owner| {
        let infer = db.inference_result(owner);
        // in the order of the source, so that the same path is reported in every run
        let mut callees: Vec<_> = infer
            .resolved_calls
            .iter()
            .filter_map(|(&expr, call)| match *call {
                ResolvedFun::User { func, .. } => Some((expr, func)),
                _ => None,
            })
            .collect();
        callees.sort_unstable_by_key(|&(expr, _)| expr);
        callees.into_iter().find_map(|(_, callee)| {
            let mut path = call_path(db, callee, target, visited)?;
            path.insert(0, from);
            Some(path)
        })
    })
}

/// What `expr`, in the initial value of a variable of an analog function, reads of that
/// function: an argument (its name: `expr` names it, or it is an element of an argument
/// that is an array, by a number or by an index, or such an array as a whole), or the
/// value of the function (no name). `None` if it reads neither.
fn init_read(
    db: &dyn HirTyDB,
    infer: &InferenceResult,
    expr: ExprId,
) -> Option<(FunctionId, Option<Name>)> {
    // an element of an array that is an argument: a variable of the function
    let of_argument = |var: VarId| {
        let DefMapSource::Function(fun) = var.lookup(db.upcast()).scope.src else { return None };
        let array = db.var_data(var).array.clone()?;
        let is_arg = db.function_data(fun).args.iter().any(|arg| arg.is_array && arg.name == array);
        is_arg.then_some((fun, Some(array)))
    };
    match infer.expr_types.get(expr) {
        Some(&Ty::FunctionVar { fun, arg, .. }) => {
            let name = arg.map(|arg| db.function_data(fun).args[arg].name.clone());
            return Some((fun, name));
        }
        Some(&Ty::Var(_, var)) => return of_argument(var),
        _ => (),
    }
    let elems = match infer.array_selects.get(&expr) {
        Some(select) => &select.elems,
        None => infer.array_refs.get(&expr)?,
    };
    of_argument(*elems.vars().first()?)
}

/// Whether `call` with `args` is a value of the simulation that the set-up of a model does
/// not have: the temperature (`$temperature`, and `$vt` without an argument, the thermal
/// voltage at it), the time (`$abstime`) and the ports of an instance (`$port_connected`
/// of a port: written without its argument it asks for none, and the argument count is
/// its error)
fn is_simulation_value(call: BuiltIn, args: &[ExprId]) -> bool {
    match call {
        BuiltIn::temperature | BuiltIn::abstime => true,
        BuiltIn::port_connected => !args.is_empty(),
        BuiltIn::vt => args.is_empty(),
        _ => false,
    }
}

/// Whether `call` is a file task that is supported (Verilog-AMS 2023, 9.5): `$fopen`,
/// `$fclose` and the tasks that write to a file
fn is_file_task(call: BuiltIn) -> bool {
    matches!(
        call,
        BuiltIn::fopen
            | BuiltIn::fclose
            | BuiltIn::fdisplay
            | BuiltIn::fwrite
            | BuiltIn::fstrobe
            | BuiltIn::fmonitor
            | BuiltIn::fdebug
    )
}

/// The first file task ([`is_file_task`]) in `fun` or in a function it calls, by its
/// name, and the functions from `fun` to the one that has it, each called by the one
/// before it. `None` if there is none. The rule goes by the text of the function, as
/// that of [`const_read`]. (A file task in the first value of a variable of a function is
/// refused there.)
fn file_task_in(
    db: &dyn HirTyDB,
    fun: FunctionId,
    visited: &mut HashSet<FunctionId>,
) -> Option<(Name, Vec<FunctionId>)> {
    if !visited.insert(fun) {
        return None;
    }
    let owner = DefWithBodyId::FunctionId(fun);
    let (body, infer) = (db.body(owner), db.inference_result(owner));
    // in the order of the source, so that the same task is named in every run
    body.exprs.iter_enumerated().find_map(|(expr, data)| match infer.resolved_calls.get(&expr) {
        Some(&ResolvedFun::User { func, .. }) => {
            let (name, mut via) = file_task_in(db, func, visited)?;
            via.insert(0, fun);
            Some((name, via))
        }
        Some(&ResolvedFun::BuiltIn(builtin)) if is_file_task(builtin) => {
            let Expr::Call { fun: Some(name), .. } = data else { return None };
            Some((name.as_ident()?, vec![fun]))
        }
        _ => None,
    })
}

/// What an analog function reads that the place of a call of it does not have
enum ConstRead {
    /// The system function `name`: a value of the simulation ([`is_simulation_value`]), or
    /// `$table_model`, whose samples are those of an instance
    Builtin(Name),
    /// The analysis function `name` (`analysis`, `ac_stim`, a noise function): no analysis
    /// runs where a constant is computed
    AnalysisFun(Name),
    /// The parameter `param`, which is declared after the parameter `def`, whose value
    /// calls the function; with `whole` an array that is read as a whole, of which `param`
    /// is an element
    LaterParam { def: ParamId, param: ParamId, whole: bool },
}

/// The parameter that `expr` reads and that is declared after the parameter `def`: `expr`
/// is the name of a parameter, an element of an array of parameters (`arr[1]`), the
/// elements that an index selects when the module runs (`arr[i]`), or the name of an array
/// that is read as a whole (`t = arr;`, `fsum(arr)`), for which the flag is set. Of several
/// elements it is the first that is declared after `def`.
fn later_param(
    db: &dyn HirTyDB,
    infer: &InferenceResult,
    def: ParamId,
    expr: ExprId,
) -> Option<(ParamId, bool)> {
    let is_later = |param: &ParamId| def.lookup(db.upcast()).id < param.lookup(db.upcast()).id;
    if let Some(&Ty::Param(_, param)) = infer.expr_types.get(expr) {
        return is_later(&param).then_some((param, false));
    }
    if let Some(ArraySelect { elems: ArrayElems::Params(elems), .. }) =
        infer.array_selects.get(&expr)
    {
        return elems.iter().copied().find(is_later).map(|param| (param, false));
    }
    match infer.array_refs.get(&expr) {
        Some(ArrayElems::Params(elems)) => {
            elems.iter().copied().find(is_later).map(|param| (param, true))
        }
        _ => None,
    }
}

/// The first read in `fun` or in a function it calls that the place of the call does not
/// have, and the functions from `fun` to the one that makes it, each called by the one
/// before it. `None` if there is none.
///
/// `def` is the parameter whose default value or range (for a local parameter: whose
/// value) calls `fun`. It is computed where the model is set up: without the values of the
/// simulation, without the samples of a table, without an analysis and without the
/// parameters that are declared after `def` ("[...] constant numbers and previously
/// defined parameters.", Verilog-AMS 2023, 3.4; [`later_param`]). Without `def` the call
/// stands in the initial value of a variable, which is computed for an instance: of these
/// it lacks the analysis, which is what the functions that are refused there when they
/// are written in the value itself ask for (`BuiltIn::is_analysis_var`).
///
/// The rule goes by the text of the function: a read that the call does not reach or use
/// counts like any other. Not a read: `$param_given(p)`, which names a parameter, and
/// `def` itself. (An analog function has no ports to ask `$port_connected` for: that is an
/// error of the function.)
///
/// The initial values of the variables of the function are of its text: a call that
/// stands in the value of a parameter starts with them, so they come before the
/// statements.
fn const_read(
    db: &dyn HirTyDB,
    fun: FunctionId,
    def: Option<ParamId>,
    visited: &mut HashSet<FunctionId>,
) -> Option<(ConstRead, Vec<FunctionId>)> {
    if !visited.insert(fun) {
        return None;
    }
    let vars = function_vars(db.upcast(), fun).into_iter().map(DefWithBodyId::VarId);
    vars.chain([DefWithBodyId::FunctionId(fun)])
        .find_map(|owner| const_read_in(db, fun, owner, def, visited))
}

/// [`const_read`] in one body of `fun`: `owner` is the function, for its statements, or one
/// of its variables, for the initial value.
fn const_read_in(
    db: &dyn HirTyDB,
    fun: FunctionId,
    owner: DefWithBodyId,
    def: Option<ParamId>,
    visited: &mut HashSet<FunctionId>,
) -> Option<(ConstRead, Vec<FunctionId>)> {
    let (body, infer) = (db.body(owner), db.inference_result(owner));
    let given: Vec<ExprId> = infer
        .resolved_calls
        .iter()
        .filter_map(|(&call, resolved)| match (resolved, &body.exprs[call]) {
            (ResolvedFun::BuiltIn(BuiltIn::param_given), Expr::Call { args, .. }) => {
                args.first().copied()
            }
            _ => None,
        })
        .collect();
    // in the order of the source, so that the same read is named in every run
    body.exprs.iter_enumerated().find_map(|(expr, data)| {
        let read = match infer.resolved_calls.get(&expr) {
            Some(&ResolvedFun::User { func, .. }) => {
                let (read, mut via) = const_read(db, func, def, visited)?;
                via.insert(0, fun);
                return Some((read, via));
            }
            Some(&ResolvedFun::BuiltIn(builtin)) => {
                let Expr::Call { fun: Some(name), args, .. } = data else { return None };
                let name = name.as_ident()?;
                match builtin {
                    _ if builtin.is_analysis_var() => ConstRead::AnalysisFun(name),
                    BuiltIn::port_connected => return None,
                    BuiltIn::table_model if def.is_some() => ConstRead::Builtin(name),
                    _ if def.is_some() && is_simulation_value(builtin, args) => {
                        ConstRead::Builtin(name)
                    }
                    _ => return None,
                }
            }
            _ if given.contains(&expr) => return None,
            _ => {
                let def = def?;
                let (param, whole) = later_param(db, &infer, def, expr)?;
                ConstRead::LaterParam { def, param, whole }
            }
        };
        Some((read, vec![fun]))
    })
}

/// Whether `fun` or a function it calls contains an untyped `$random`/`$arandom`/
/// `$rdist_*` or a `$dist_*` call (other than a constant seed if
/// `allow_const` is set)
fn calls_untyped_random(
    db: &dyn HirTyDB,
    fun: FunctionId,
    allow_const: bool,
    visited: &mut HashSet<FunctionId>,
) -> bool {
    if !visited.insert(fun) {
        return false;
    }
    let infer = db.inference_result(DefWithBodyId::FunctionId(fun));
    infer.resolved_calls.iter().any(|(expr, call)| match *call {
        ResolvedFun::BuiltIn(
            builtin @ (BuiltIn::random
            | BuiltIn::arandom
            | BuiltIn::dist_uniform
            | BuiltIn::dist_normal
            | BuiltIn::dist_exponential
            | BuiltIn::dist_poisson
            | BuiltIn::dist_chi_square
            | BuiltIn::dist_t
            | BuiltIn::dist_erlang
            | BuiltIn::rdist_uniform
            | BuiltIn::rdist_normal
            | BuiltIn::rdist_exponential
            | BuiltIn::rdist_poisson
            | BuiltIn::rdist_chi_square
            | BuiltIn::rdist_t
            | BuiltIn::rdist_erlang),
        ) => {
            let sig = infer.resolved_signatures.get(expr).cloned().unwrap_or(NO_SIGNATURE);
            let form = RandomForm::new(builtin, sig);
            match form {
                Some(RandomForm::Typed) | None => false,
                Some(RandomForm::ConstSeed) => !allow_const,
                Some(_) => true,
            }
        }
        ResolvedFun::User { func, .. } => calls_untyped_random(db, func, allow_const, visited),
        _ => false,
    })
}

/// Whether a jump statement in `stmt` leaves the loop whose body `stmt` is a part of: a
/// break statement of that loop (`own` is false inside of a loop of the loop, whose break
/// statements leave that one), or a return statement, which leaves the function.
fn leaves_loop(body: &Body, stmt: StmtId, own: bool) -> bool {
    match body.stmts[stmt] {
        Stmt::Break => own,
        Stmt::Return => true,
        Stmt::ForLoop { body: inner, .. }
        | Stmt::WhileLoop { body: inner, .. }
        | Stmt::RepeatLoop { body: inner, .. } => leaves_loop(body, inner, false),
        ref other => {
            let mut leaves = false;
            other.walk_child_stmts(|child| leaves = leaves || leaves_loop(body, child, own));
            leaves
        }
    }
}
