//! Two lints about a value that the statement of an event assigns to a variable and that the
//! rest of the module does not get: `event_value_not_kept` and `event_value_not_solved`.
//!
//! # How events are compiled
//!
//! `eval()` runs the statement of an event control only if the trigger of one of its events
//! is set. The simulator schedules the monitored events (`cross`, `above`, `timer`,
//! `absdelta`, named events) and sets their triggers. It may set a trigger while it solves
//! the time point of the event, or only for one more evaluation of the solved time point
//! (ngspice does the latter), so a module must not depend on either. What a contribution
//! gets in that one evaluation is in no solution.
//!
//! - Compiled with `-s` (full Verilog-A semantics) a variable that is read before it is
//!   assigned in an evaluation is hidden state: it is kept from one evaluation to the next.
//!   An output variable (one with a `desc` or `units` attribute; as the compiler stands
//!   one that is declared in a named block as well, see `is_output_var`) is kept only if
//!   the statement of an event assigns it; any other output variable starts every
//!   evaluation from its initial value. The statement of a global event (`initial_step`,
//!   `final_step`) runs only at its event.
//! - Compiled without `-s` (a compact model, the default) nothing is kept: a variable that
//!   is read before it is assigned has its initial value in every evaluation, and the
//!   statement of a global event runs in every evaluation. `transition()` and `slew()`
//!   are compiled as their first argument.
//!
//! # The terms
//!
//! - A *monitored statement* is an event control all of whose events are `cross`, `above`,
//!   `timer`, `absdelta` or named events. An event control with `initial_step` or
//!   `final_step` in its list is a *global statement*.
//! - A variable is *assigned* by an assignment to it, by a call of an analog function that
//!   has it as an `output` or `inout` argument, and by a `$random`/`$dist_*`/`$rdist_*` call
//!   that has it as the seed. It is *assigned in a monitored statement* if one of these
//!   stands in the statement of a monitored statement.
//! - A read of `v` is *not preceded by an assignment* if there is a path through the analog
//!   block from its start to the read on which `v` is not assigned. On a path every
//!   monitored statement runs or not, like an `if` without `else`; a loop (`while`, `for`,
//!   `repeat`) makes no pass or one, and a `break` or a `continue` in it ends no path (what
//!   stands behind the jump counts as reached); a `case` without `default` takes an arm or none; an
//!   `if` whose condition is an integer literal takes the branch that the literal selects,
//!   any other `if` either branch. An assignment that is evaluated only under a condition
//!   of an expression (an arm of `?:`, the right side of `&&` and `||`) is not on every
//!   path. Every read counts: in a statement, a condition, the statement of an event, an
//!   argument of an event function or of an analog operator.
//!   A global statement runs or not *with `-s`*, and always *without `-s`*: the same read
//!   can be preceded by an assignment without `-s` and not with `-s`.
//! - Such a read is *in doubt* if it stands in a loop, under a condition inside that loop
//!   (an `if`, an arm of a `case` or of `?:`, the right side of `&&` and `||`, a loop in
//!   the loop), and every pass of the loop assigns `v` behind it: the condition may be there
//!   to keep the first pass from reading (`if (i > 0) acc = acc + prev; prev = ...;`).
//! - `v` is *carried over* if some read of `v` is not preceded by an assignment and is not
//!   in doubt. If every such read is in doubt, nothing is known about `v` and nothing is
//!   reported for it.
//! - An assignment to `v` *reaches* a place if there is a path from it to the place on
//!   which `v` is not assigned on every way through (an assignment under a condition of an
//!   expression does not stop it).
//! - A read of `v` that is not preceded by an assignment *sees the event* if it stands
//!   outside of the statements of events and an assignment to `v` in a monitored statement
//!   reaches it: in the evaluation of that event it has the value of the event, in every
//!   other one what `v` has kept. Every other such read has only what `v` has kept: one in
//!   front of the assignment, one in the statement of a monitored event, and one in the
//!   statement of a global event, which is written for the first or the last point of an
//!   analysis also where it runs in every evaluation.
//! - The right-hand side of a contribution statement reads `v` *directly* if the read is
//!   not inside the arguments of an analog operator (`ddt`, `idt`, `idtmod`, `absdelay`,
//!   `transition`, `slew`, `last_crossing`, the Laplace and Z filters) or of `$limit`.
//!   Without `-s` `transition()` and `slew()` are compiled as their first argument, so a
//!   read there is a direct one.
//! - The *branches* of two places *are nested* if the list of the branches of `if` and
//!   `case` statements that one stands in is the start of that of the other. Else the two
//!   may stand under conditions that exclude each other (`if (dbg == 1) @(cross(...)) x = 1;`
//!   and `if (dbg == 0) I(out) <+ x;`), and nothing is concluded from one about the other.
//! - The value of `v` *goes on* into `w` if an assignment to `w` reads `v` anywhere in its
//!   right-hand side or stands under a condition that reads `v`, if an analog function has
//!   `w` as an output argument in a call that reads `v` or stands under such a condition,
//!   and from `w` into what the value of `w` goes on into. The order of the statements is
//!   not looked at here, so more goes on than really does.
//! - Something *takes up* the value of `v` if it stands outside of the statements of events
//!   and can make use of a value that is there in one evaluation: a system task (`$strobe`,
//!   `$bound_step`, `$finish`, ...), a random or noise function, `last_crossing()`, the
//!   `assert` argument of `idt()`, with `-s` `transition()` and `slew()`, an indirect
//!   branch assignment, a call of an analog function that has an output argument or
//!   anything of this list in its body: each of these if it reads `v` or stands under a
//!   condition that reads `v`. Measured in ngspice: an argument of an event function and
//!   of `absdelay()` does not. What stands in the statement of an event runs at the event
//!   only and says nothing about the other evaluations.
//! - *Nothing takes up the value of the event* of `v` if nothing takes up `v` or a variable
//!   that the value of `v` goes on into.
//!
//! # `event_value_not_kept`
//!
//! `v` is assigned in a monitored statement, such an assignment reaches the end of the
//! analog block (it can be the last assignment to `v` in an evaluation, whose value is the
//! one that is kept), `v` is carried over, and
//!
//! 1. without `-s`: `v` is carried over as it is compiled (global statements run always).
//!    The read has the initial value of `v` where the author expects what an event
//!    assigned. `-s` makes `v` hidden state.
//! 2. without `-s`: `v` is not carried over as it is compiled, but it is with `-s` (global
//!    statements run or not): the only assignments in front of some read are in statements
//!    of global events, which run in every evaluation without `-s` and so assign `v` again
//!    in each. `-s` makes these statements run at their event only, and `v` hidden state.
//!
//! With `-s` the lint is silent: a variable that a monitored statement assigns and that is
//! read before it is assigned is hidden state, an output variable as well.
//!
//! If every read that makes `v` carried over sees the event, a module may be written for
//! a value that is there in the evaluation of the event only: `@(timer(...)) reset = 1;
//! V(out) <+ idt(x, 0, reset);` without `reset = 0;` resets at every tick without `-s` and
//! once with it, and a flag for a `$strobe` prints once per event without `-s`. Then one of
//! these is asked for as well:
//!
//! - one of these reads is a direct read of the right-hand side of a contribution, and the
//!   branches of the read and of the monitored statement are nested: what the contribution
//!   gets in the evaluation of the event is in no solution; or
//! - nothing takes up the value of the event; or
//! - the statement of another monitored event sets `v` back: it assigns the literal 0 to
//!   `v`, whose initial value is 0 (the module has no `analog initial` block), at a place
//!   where no assignment of the same evaluation precedes it but for those of other
//!   monitored statements, and a monitored statement other than this one assigns `v`
//!   something else (`@(timer(t1, p)) rst = 1; @(timer(t2, p)) rst = 0;`). Such a statement
//!   does nothing unless `v` has kept the value, so the module is written for a value that
//!   is kept, whatever takes it up.
//!
//! The same loss through another variable, without `-s` only: no read of `v` is not
//! preceded by an assignment, an assignment to another variable `w` reads `v` directly
//! where an assignment to `v` in a monitored statement reaches (outside of the statements
//! of events), `w` is carried over by a read that does not see an event (it is a variable
//! that `-s` keeps and not itself assigned in a monitored statement), and the right-hand
//! side of a contribution reads `v` directly where such an assignment reaches, or nothing
//! takes up the value of the event (`qn = q; @(cross(...)) qn = !q; q = qn;`). One
//! assignment is followed, not a chain of them, and not a condition.
//!
//! Reported at an assignment to `v` in a monitored statement (one that reaches the end of
//! the analog block or the assignment to `w`, the first one in the source), once per
//! variable, with a label at one read that is not preceded by an assignment (one that does
//! not see the event if there is one, and of these one outside of the statements of
//! monitored events; else the read of the contribution), in case 2 at the assignment in
//! the statement of the global event, and at the assignment that sets `v` back where the
//! report rests on it.
//!
//! A variable that is assigned in a monitored statement and assigned again behind it in
//! every evaluation (a scratch variable that the block clears at its end) is not reported:
//! no evaluation leaves the value of the event behind, with `-s` either.
//!
//! # `event_value_not_solved`
//!
//! In both modes: no read of `v` is not preceded by an assignment, with `-s` and without,
//! in doubt or not (so `v` itself is never kept), `v` is assigned in a monitored statement
//! all of whose events are `cross` or `timer`, the right-hand side of a contribution
//! statement reads `v` directly at a place that this assignment can reach without `v`
//! being assigned in between, the branches of the two are nested, and the value of `v`
//! goes on into no variable that some read finds not preceded by an assignment (an output
//! variable that no statement of an event assigns does not count: `-s` does not keep it).
//! With `-s` such a variable is hidden state and can keep the
//! value: `x = hold; @(cross(...)) x = V(in); hold = x;` holds. Without `-s` that module
//! gets `event_value_not_kept`, or nothing where more than one assignment lies between.
//!
//! Nor is it given if the value of such a variable goes on into `v`, where that variable is
//! one that the lints look at (a monitored statement assigns it, or the value of one that
//! a monitored statement assigns goes on into it): the assignment that precedes the read
//! can then bring back what the event has left in that variable. `held = keep;
//! @(cross(...)) begin keep = V(in); held = keep; end V(out) <+ held;` holds with `-s`.
//! Without `-s` that module gets `event_value_not_kept` for `keep`. A variable that is kept
//! and that no event writes (`@(initial_step) base = 0.25; x = base;`) does not turn the
//! warning off. The order of the statements is not looked at here either.
//!
//! Then what the event assigned exists only in the evaluation that runs its statement, and
//! this contribution reads it there: a simulator that runs the statement after the time
//! point is solved never has it in a solution, any other has it at that one time point.
//!
//! Only `cross` and `timer`: `above` and `absdelta` also occur where no time passes (an
//! operating point, a point of a DC sweep), and so can a named event that such a statement
//! or `@(initial_step)` raises. The simulator solves such a point again with the
//! statement, and its value is in the solution.
//!
//! Reported at the assignment in the monitored statement that reaches the read, once per
//! variable, with labels at the read in the contribution and at an assignment that precedes
//! it in every evaluation.
//!
//! # What is not detected, and what is reported although a path cannot be taken
//!
//! The analysis does not evaluate conditions (but for an integer literal) nor counts of
//! loops. A variable that is assigned on every path that can really be taken, but not on
//! every path as defined above (`repeat (1) x = 0;`, `if (c) x = 0; if (!c) x = 0;`), counts
//! as carried over: without `-s` the report is `event_value_not_kept`, whose help (`-s`)
//! does not repair such a module, and with `-s` nothing is reported. Where the value of
//! the event is read behind such an assignment it is lost in both modes.
//!
//! # The cost
//!
//! A first pass (`Flows`) looks at each statement once and finds where the values go on
//! and what takes them up. The walk then looks at each statement once, the statement of a
//! loop like that of an `if` (no event control stands in a loop, so no assignment of a
//! monitored statement in one pass reaches a contribution of the next), and only at the
//! variables that are assigned in a monitored statement and those that their values go on
//! into, of which it copies what it knows at every branch. The time grows with the size of
//! the block, not with the depth of its loops; a module whose events assign nothing is not walked.

use ahash::{AHashMap, AHashSet};
use hir_def::body::Body;
use hir_def::expr::{CaseCond, Event, MonitoredEvent};
use hir_def::nameres::DefMapSource;
use hir_def::{
    BuiltIn, DefWithBodyId, Expr, ExprId, FunctionId, Literal, Lookup, Stmt, StmtId, VarId,
};
use syntax::ast::{AssignOp, BinaryOp};

use crate::db::HirTyDB;
use crate::inference::{scan_dsts, ArrayAssignSrc, AssignDst, InferenceResult, ResolvedFun};
use crate::types::Ty;
use crate::validation::body::{BodyValidationDiagnostic, BuiltinWrite};

/// Why a variable does not keep the value that the statement of an event assigns to it
#[derive(PartialEq, Eq, Clone, Copy, Debug)]
pub enum NotKeptCause {
    /// Compiled without `-s`: a read that no assignment precedes has the initial value
    /// (case 1)
    Compact,
    /// Compiled without `-s`: the assignment `reset` in the statement of a global event, which
    /// runs in every evaluation, precedes the read (case 2)
    CompactGlobal { reset: ExprId },
}

/// An assignment to a variable in a monitored statement
#[derive(PartialEq, Eq, Clone, Copy, Debug)]
struct EventAssign {
    /// The expression that names the variable: the destination of the assignment, or the
    /// argument of the call that writes it
    dst: ExprId,
    /// The statement that the assignment belongs to
    stmt: StmtId,
    /// The event control statement
    event: StmtId,
    /// The branches of `if` and `case` statements that the event control statement stands
    /// in (an index into `Walk::event_branches`)
    branches: u32,
}

/// A read of a variable by the right-hand side of a contribution that an assignment in the
/// statement of a `cross`/`timer` event reaches
#[derive(PartialEq, Eq, Clone, Copy, Debug)]
struct ContributionRead {
    assign: EventAssign,
    read: ExprId,
    contribute: StmtId,
    /// An assignment that precedes the read on every path
    reset: ExprId,
    /// The read stands in the first argument of `transition()` or `slew()` (without `-s`)
    through_operator: bool,
}

/// What precedes a read that no assignment precedes with `-s`
#[derive(PartialEq, Eq, Clone, Copy, Debug)]
enum ReadKind {
    /// No assignment as the module is compiled
    Unassigned,
    /// Compiled without `-s`: this assignment in a global statement, which runs in every
    /// evaluation
    Global(ExprId),
}

/// A read of a variable that no assignment precedes with `-s`
#[derive(Clone, Copy, Debug)]
struct Read {
    var: VarId,
    expr: ExprId,
    kind: ReadKind,
    /// It stands in the statement of a monitored event
    in_event: bool,
    /// It sees the event: it stands outside of the monitored statements and an assignment
    /// of one reaches it
    sees_event: bool,
    /// It sees the event, and the right-hand side of a contribution reads it directly
    /// (the branches of the two are nested): what it gets there is in no solution
    contributed: bool,
}

/// What the walk has found for one variable
#[derive(Default)]
struct VarInfo {
    /// The first assignment in a monitored statement
    event_assign: Option<EventAssign>,
    /// Some read is not preceded by an assignment with `-s`, in doubt or not: with `-s` the
    /// variable can be hidden state
    read_unassigned: bool,
    /// The first read that no assignment precedes as the module is compiled and that does
    /// not see the event: outside of the monitored statements, and in one
    unassigned_read: Option<ExprId>,
    unassigned_read_in_event: Option<ExprId>,
    /// The first read that only an assignment in a global statement (the second expression)
    /// precedes, compiled without `-s`, and that does not see the event: outside of the
    /// monitored statements, and in one
    global_read: Option<(ExprId, ExprId)>,
    global_read_in_event: Option<(ExprId, ExprId)>,
    /// The first reads of these two kinds that see the event
    seeing_read: Option<ExprId>,
    seeing_global_read: Option<(ExprId, ExprId)>,
    /// The first read that sees the event and that the right-hand side of a contribution
    /// reads directly
    contributed_read: Option<(ExprId, ReadKind)>,
    /// The right-hand side of a contribution reads the variable directly where an
    /// assignment precedes it and one of a monitored statement, whatever its events,
    /// reaches
    contributed: bool,
    /// The first read of a contribution that an assignment of a `cross`/`timer` statement
    /// reaches
    contribution_read: Option<ContributionRead>,
    /// The assignments to other variables that read the variable where an assignment of a
    /// monitored statement reaches: the other variable, the read, that assignment
    goes_on: Vec<(VarId, ExprId, EventAssign)>,
    /// The monitored statements that assign the variable something else than its initial
    /// value
    set_by: Vec<StmtId>,
    /// The first assignment in a monitored statement that sets the variable back to its
    /// initial value where it can only have another one if it has kept it, and that
    /// statement
    set_back: Option<(ExprId, StmtId)>,
}

impl VarInfo {
    /// A read that makes the variable carried over and that does not see the event, and
    /// what precedes it
    fn kept_read(&self) -> Option<(ExprId, ReadKind)> {
        let unassigned = self.unassigned_read.or(self.unassigned_read_in_event);
        let global = self.global_read.or(self.global_read_in_event);
        unassigned
            .map(|read| (read, ReadKind::Unassigned))
            .or(global.map(|(read, reset)| (read, ReadKind::Global(reset))))
    }

    /// The assignment of a monitored statement that sets the variable back to its initial
    /// value, if another monitored statement assigns it something else: the variable is
    /// meant to keep that until then
    fn set_back_by_another_event(&self) -> Option<ExprId> {
        let (set_back, event) = self.set_back?;
        self.set_by.iter().any(|other| *other != event).then_some(set_back)
    }

    /// The same of the reads that see the event
    fn seeing_read(&self) -> Option<(ExprId, ReadKind)> {
        self.seeing_read
            .map(|read| (read, ReadKind::Unassigned))
            .or(self.seeing_global_read.map(|(read, reset)| (read, ReadKind::Global(reset))))
    }
}

/// What is known where the walk stands
#[derive(Clone, Default)]
struct State {
    /// The variables that are assigned on every path to here as the module is compiled,
    /// each with the assignment that was the last one on one of these paths
    assigned: AHashMap<VarId, ExprId>,
    /// The same if every global statement runs or not (as it does with `-s`). A subset of
    /// `assigned`, and equal to it with `-s`.
    assigned_full: AHashMap<VarId, ExprId>,
    /// For each variable an assignment in the statement of a `cross`/`timer` event that
    /// reaches this place
    pending: AHashMap<VarId, EventAssign>,
    /// For each variable an assignment in a monitored statement, whatever its events, that
    /// reaches this place
    last_event: AHashMap<VarId, EventAssign>,
}

impl State {
    /// The state behind two paths that meet
    fn join(&mut self, other: State, global: &AHashSet<ExprId>) {
        self.assigned.retain(|var, site| match other.assigned.get(var) {
            Some(other_site) => {
                // an assignment in a global statement is the one that case 2 names
                if global.contains(other_site) && !global.contains(site) {
                    *site = *other_site;
                }
                true
            }
            None => false,
        });
        self.assigned_full.retain(|var, _| other.assigned_full.contains_key(var));
        self.add_pending(&other);
    }

    /// What reaches the end of `other` reaches this place as well
    fn add_pending(&mut self, other: &State) {
        fn add(dst: &mut AHashMap<VarId, EventAssign>, src: &AHashMap<VarId, EventAssign>) {
            for (var, assign) in src {
                let known = dst.entry(*var).or_insert(*assign);
                // the first one in the source, in whatever order the paths are joined
                if assign.dst < known.dst {
                    *known = *assign;
                }
            }
        }
        add(&mut self.pending, &other.pending);
        add(&mut self.last_event, &other.last_event);
    }
}

/// What the expression that is walked is the right-hand side of
#[derive(PartialEq, Eq, Clone, Copy)]
enum Sink {
    None,
    Contribution(StmtId),
    /// An assignment to this variable
    Variable(VarId),
}

/// A loop whose pass is walked
#[derive(Default)]
struct Loop {
    /// The number of conditions inside the loop that the walk stands under
    conditions: u32,
    /// The reads of the pass that no assignment precedes and that stand under a condition
    /// inside a loop, each with the innermost loop that it stands under a condition of (an
    /// index into `Walk::loops`): a read is in doubt if that loop or one around it assigns
    /// the variable in every pass
    in_doubt: Vec<(Read, usize)>,
}

struct Walk<'a> {
    db: &'a dyn HirTyDB,
    body: &'a Body,
    infer: &'a InferenceResult,
    /// Compiled without `-s`
    compact: bool,
    /// The variables that are looked at: those that are assigned in a monitored statement
    /// and those that their values go on into
    relevant: AHashSet<VarId>,
    /// What the walk has found for the variables of the body, in the order in which it
    /// meets them
    vars: Vec<(VarId, VarInfo)>,
    var_idx: AHashMap<VarId, usize>,
    /// The assignments that stand in a global statement that runs in every evaluation
    global: AHashSet<ExprId>,
    /// The monitored statement whose statement is walked, whether all of its events are
    /// `cross` or `timer`, and its branches (an index into `event_branches`)
    monitored: Option<(StmtId, bool, u32)>,
    /// The statement of a global event that runs in every evaluation is walked
    in_global: bool,
    /// The statement of a global event is walked, with `-s` or without
    in_global_statement: bool,
    /// The branches of `if` and `case` statements that the walk stands in: the statement
    /// and the number of its branch
    branches: Vec<(StmtId, u32)>,
    /// `branches` where each monitored statement stands
    event_branches: Vec<Box<[(StmtId, u32)]>>,
    /// The loops that the walk stands in, the innermost last
    loops: Vec<Loop>,
    /// What the expression that is walked is the right-hand side of
    sink: Sink,
    /// What is walked is read by `sink` directly ...
    direct: bool,
    /// ... through the first argument of `transition()` or `slew()` (without `-s`)
    through_operator: bool,
    /// The statement that the expression that is walked belongs to
    stmt: StmtId,
    /// The right-hand side of the assignment whose destination is assigned
    assigned_value: Option<ExprId>,
    /// The module has no analog initial block: a variable starts every evaluation that
    /// has not kept it from the initial value of its declaration
    no_initial_block: bool,
}

/// The events of a monitored statement: none is global or not supported
fn is_monitored(events: &[Event]) -> bool {
    !events.is_empty()
        && events.iter().all(|event| matches!(event, Event::Monitored { .. } | Event::Named { .. }))
}

fn is_global(events: &[Event]) -> bool {
    events.iter().any(|event| matches!(event, Event::Global { .. }))
}

/// An output variable: one with a `desc` or `units` attribute that is declared in the
/// module or in a block of it. With `-s` the compiler keeps such a variable as hidden state
/// only if the statement of an event assigns it (`detect_hidden_state` in `sim_back`).
///
/// By the standard (Verilog-AMS 2023, 3.2.1) only a variable that is declared in the module
/// is an output variable. The compiler takes one that is declared in a named block for one
/// as well (`ModuleInfo::collect` in `sim_back` compares the path of the declaration, which
/// `RecDeclarations` never extends). The lint follows what is compiled (UI test
/// `a_opvar_blk`).
fn is_output_var(db: &dyn HirTyDB, var: VarId) -> bool {
    let loc = var.lookup(db.upcast());
    if matches!(loc.scope.src, DefMapSource::Function(_)) {
        return false;
    }
    let ast_id = loc.ast_id(db.upcast()).erased();
    let map = db.ast_id_map(loc.scope.root_file);
    map.get_attr(ast_id, "desc").is_some() || map.get_attr(ast_id, "units").is_some()
}

/// The variables that `expr` can assign as a destination (the left-hand side of an
/// assignment, an output argument, a seed): the variable that it names, or all elements of
/// an array if it is an element that an index selects when the module runs. `true` if the
/// assignment may leave a variable of the list as it is (one element of them is assigned).
///
/// What is given to an output argument that is an array: all elements of the array that
/// `expr` names, or the destinations of every value of an assignment pattern.
fn as_dsts(body: &Body, infer: &InferenceResult, expr: ExprId) -> (Vec<VarId>, bool) {
    if let Some(select) = infer.array_selects.get(&expr) {
        return (select.elems.vars().to_vec(), true);
    }
    if let Some(elems) = infer.array_refs.get(&expr) {
        return (elems.vars().to_vec(), false);
    }
    if let Expr::Array { ref vals, .. } = body.exprs[expr] {
        let mut dsts = Vec::new();
        let mut partial = false;
        for &val in vals {
            let (vars, some) = as_dsts(body, infer, val);
            dsts.extend(vars);
            partial |= some;
        }
        return (dsts, partial);
    }
    (as_var(body, infer, expr).into_iter().collect(), false)
}

/// Whether `expr` is a call of `$swrite` or `$sformat`, which assigns its first argument, or
/// of `$sscanf`, which assigns its destinations
fn is_text_write(infer: &InferenceResult, expr: ExprId) -> bool {
    let signature = infer.resolved_signatures.get(&expr).copied();
    match infer.resolved_calls.get(&expr) {
        Some(&ResolvedFun::BuiltIn(builtin)) => matches!(
            BuiltinWrite::new(builtin, signature),
            Some(BuiltinWrite::Text | BuiltinWrite::Scan)
        ),
        _ => false,
    }
}

/// The indices that a destination computes: that of an element which an index selects when
/// the module runs, alone or as a value of an assignment pattern (an output argument that
/// is an array).
fn dst_indices(body: &Body, infer: &InferenceResult, expr: ExprId) -> Vec<ExprId> {
    fn collect(body: &Body, infer: &InferenceResult, expr: ExprId, indices: &mut Vec<ExprId>) {
        match body.exprs[expr] {
            // a pattern, and for an array with more than one range a pattern of patterns
            Expr::Array { ref vals, .. } => {
                for &val in vals {
                    collect(body, infer, val, indices)
                }
            }
            _ => {
                if let Some(select) = infer.array_selects.get(&expr) {
                    indices.extend_from_slice(&select.indices)
                }
            }
        }
    }
    let mut indices = Vec::new();
    collect(body, infer, expr, &mut indices);
    indices
}

/// The variable that `expr` names, if it names one
fn as_var(body: &Body, infer: &InferenceResult, expr: ExprId) -> Option<VarId> {
    match (&body.exprs[expr], &infer.expr_types[expr]) {
        (Expr::Path { port: false, .. } | Expr::BitSelect { .. }, Ty::Var(_, var)) => Some(*var),
        _ => None,
    }
}

/// A function of the language that only computes: what it reads goes on into its result
fn is_plain_function(builtin: BuiltIn) -> bool {
    matches!(
        builtin,
        BuiltIn::abs
            | BuiltIn::acos
            | BuiltIn::acosh
            | BuiltIn::asin
            | BuiltIn::asinh
            | BuiltIn::atan
            | BuiltIn::atan2
            | BuiltIn::atanh
            | BuiltIn::ceil
            | BuiltIn::cos
            | BuiltIn::cosh
            | BuiltIn::exp
            | BuiltIn::floor
            | BuiltIn::hypot
            | BuiltIn::limexp
            | BuiltIn::ln
            | BuiltIn::log
            | BuiltIn::max
            | BuiltIn::min
            | BuiltIn::pow
            | BuiltIn::sin
            | BuiltIn::sinh
            | BuiltIn::sqrt
            | BuiltIn::tan
            | BuiltIn::tanh
            | BuiltIn::clog2
            | BuiltIn::rtoi
            | BuiltIn::itor
            | BuiltIn::log10
    )
}

/// A function of the language that does nothing but return a value and that can make no use
/// of a value that exists in one evaluation: the analog operators but `transition()`,
/// `slew()`, `last_crossing()` and the `assert` argument of `idt()`, the accesses and the
/// functions of the environment. (Measured for `absdelay()` and for the arguments of event
/// functions, which are described the same way: the value never shows.)
fn makes_no_use(builtin: BuiltIn) -> bool {
    matches!(
        builtin,
        BuiltIn::absdelay
            | BuiltIn::ddt
            | BuiltIn::idt
            | BuiltIn::idtmod
            | BuiltIn::ddx
            | BuiltIn::zi_nd
            | BuiltIn::zi_np
            | BuiltIn::zi_zd
            | BuiltIn::zi_zp
            | BuiltIn::laplace_nd
            | BuiltIn::laplace_np
            | BuiltIn::laplace_zd
            | BuiltIn::laplace_zp
            | BuiltIn::limit
            | BuiltIn::flow
            | BuiltIn::potential
            | BuiltIn::abstime
            | BuiltIn::temperature
            | BuiltIn::vt
            | BuiltIn::simparam
            | BuiltIn::simparam_str
            | BuiltIn::param_given
            | BuiltIn::port_connected
            | BuiltIn::analysis
    )
}

/// Where the values of the variables of an analog block go, whatever the order of its
/// statements is: see "goes on" and "takes up" in the [module](self).
struct Flows<'a> {
    db: &'a dyn HirTyDB,
    body: &'a Body,
    infer: &'a InferenceResult,
    compact: bool,
    /// For a variable the variables that its value goes on into by one assignment
    goes_on: AHashMap<VarId, Vec<VarId>>,
    /// The variables whose value something takes up
    taken: AHashSet<VarId>,
    /// The variables that the conditions read which the statement that is looked at stands
    /// under
    conditions: Vec<VarId>,
    /// The variables that the expression that is looked at reads
    reads: Vec<VarId>,
    /// The expression that is looked at has something that takes up a value
    takes: bool,
    /// The statement of an event control is looked at: what stands there runs at the event
    /// only, and no module is written for a value that is gone in the other evaluations
    /// because of it
    in_event: bool,
    /// The statement of a monitored event is looked at
    in_monitored: bool,
    /// The variables that are assigned in a monitored statement
    event_assigned: AHashSet<VarId>,
    /// Whether an analog function only computes
    plain_functions: AHashMap<FunctionId, bool>,
}

impl<'a> Flows<'a> {
    fn new(
        db: &'a dyn HirTyDB,
        body: &'a Body,
        infer: &'a InferenceResult,
        compact: bool,
    ) -> Flows<'a> {
        let mut flows = Flows {
            db,
            body,
            infer,
            compact,
            goes_on: AHashMap::default(),
            taken: AHashSet::default(),
            conditions: Vec::new(),
            reads: Vec::new(),
            takes: false,
            in_event: false,
            in_monitored: false,
            event_assigned: AHashSet::default(),
            plain_functions: AHashMap::default(),
        };
        for &stmt in &*body.entry_stmts {
            flows.stmt(stmt);
        }
        flows
    }

    /// The variables that the value of `var` goes on into, `var` among them, and whether
    /// something takes up one of them
    fn of(&self, var: VarId) -> (AHashSet<VarId>, bool) {
        let vars = self.reach([var]);
        let taken = vars.iter().any(|var| self.taken.contains(var));
        (vars, taken)
    }

    /// The variables that the values of the variables `from` go on into, these among them
    fn reach(&self, from: impl IntoIterator<Item = VarId>) -> AHashSet<VarId> {
        let mut vars = AHashSet::default();
        let mut todo: Vec<VarId> = from.into_iter().filter(|var| vars.insert(*var)).collect();
        while let Some(var) = todo.pop() {
            for &next in self.goes_on.get(&var).into_iter().flatten() {
                if vars.insert(next) {
                    todo.push(next);
                }
            }
        }
        vars
    }

    /// The variables that the lints are about: those that are assigned in a monitored
    /// statement, and those that their values go on into. The walk looks at no other one.
    fn relevant(&self) -> AHashSet<VarId> {
        let mut relevant = AHashSet::default();
        for &var in &self.event_assigned {
            if !relevant.contains(&var) {
                relevant.extend(self.of(var).0);
            }
        }
        relevant
    }

    /// An analog function that only computes: it has no output argument, and it calls
    /// nothing but functions of the language that only compute and analog functions of
    /// this kind
    fn is_plain_user_function(&mut self, func: FunctionId) -> bool {
        if let Some(&known) = self.plain_functions.get(&func) {
            return known;
        }
        // a function that calls itself is not looked into
        self.plain_functions.insert(func, false);
        let mut plain = !self.db.function_data(func).args.iter().any(|arg| arg.is_output);
        if plain {
            let def = DefWithBodyId::FunctionId(func);
            let body = self.db.body(def);
            let infer = self.db.inference_result(def);
            for (expr, data) in body.exprs.iter_enumerated() {
                if !matches!(data, Expr::Call { .. }) {
                    continue;
                }
                plain &= match infer.resolved_calls.get(&expr) {
                    Some(&ResolvedFun::BuiltIn(builtin)) => {
                        is_plain_function(builtin) || makes_no_use(builtin)
                    }
                    Some(&ResolvedFun::User { func, limit: false }) => {
                        self.is_plain_user_function(func)
                    }
                    Some(ResolvedFun::Param(_)) => true,
                    _ => false,
                };
            }
        }
        self.plain_functions.insert(func, plain);
        plain
    }

    /// The expression that is looked at reads `var`. `taken`: something takes the value up.
    fn read(&mut self, var: VarId, taken: bool) {
        self.reads.push(var);
        if taken && !self.in_event {
            self.taken.insert(var);
        }
    }

    /// Looks at an expression. What it reads goes on into what the expression is part of:
    /// the result of a call can depend on each of its arguments. `taken`: something that
    /// the expression is an argument of takes its value up.
    fn expr(&mut self, expr: ExprId, taken: bool) {
        if let Some(vars) = self.infer.array_refs.get(&expr).map(|elems| elems.vars()) {
            for &var in vars {
                self.read(var, taken);
            }
            return;
        }
        // an element of an array that the index selects when the module runs: any of them
        if let Some(select) = self.infer.array_selects.get(&expr) {
            for &var in select.elems.vars() {
                self.read(var, taken);
            }
            for &index in &select.indices {
                self.expr(index, taken);
            }
            return;
        }
        if let Some(var) = as_var(self.body, self.infer, expr) {
            return self.read(var, taken);
        }
        match self.body.exprs[expr] {
            Expr::Missing | Expr::Path { .. } | Expr::BitSelect { .. } | Expr::Literal(_) => (),
            Expr::UnaryOp { expr, .. } => self.expr(expr, taken),
            Expr::BinaryOp { lhs, rhs, .. } => {
                self.expr(lhs, taken);
                self.expr(rhs, taken);
            }
            Expr::Select { cond, then_val, else_val } => {
                self.expr(cond, taken);
                self.expr(then_val, taken);
                self.expr(else_val, taken);
            }
            Expr::Array { ref vals, .. } => {
                for &val in vals {
                    self.expr(val, taken)
                }
            }
            Expr::Call { ref args, .. } => self.call(expr, args, taken),
        }
    }

    fn call(&mut self, expr: ExprId, args: &[ExprId], taken: bool) {
        let takes = match self.infer.resolved_calls.get(&expr) {
            Some(&ResolvedFun::User { func, limit: false }) => {
                let takes = !self.is_plain_user_function(func);
                let fun = self.db.function_data(func);
                let first_read = self.reads.len();
                let mut outputs = Vec::new();
                for (arg, &expr) in fun.args.iter().zip(args) {
                    // an argument that is only an output is not read (the index of an
                    // element of an array is)
                    let (mut written, _) = as_dsts(self.body, self.infer, expr);
                    if !arg.is_output {
                        written.clear();
                    }
                    if written.is_empty() || arg.is_input {
                        self.expr(expr, taken || takes)
                    } else {
                        for index in dst_indices(self.body, self.infer, expr) {
                            self.expr(index, taken || takes)
                        }
                    }
                    outputs.extend(written);
                }
                // what the function is given goes on into what it writes
                for from in self.reads[first_read..].iter().chain(&self.conditions) {
                    for &to in &outputs {
                        self.goes_on.entry(*from).or_default().push(to);
                    }
                }
                if self.in_monitored {
                    self.event_assigned.extend(outputs);
                }
                takes
            }
            Some(&ResolvedFun::BuiltIn(builtin)) => {
                // the call advances the generator, whose state is the variable
                let signature = self.infer.resolved_signatures.get(&expr).copied();
                let writes = BuiltinWrite::new(builtin, signature);
                // `$sscanf` may assign each of its destinations, which keeps what it had
                // where its conversion is not reached: it is read. The string that is read,
                // and what selects an element, go on into them. Nothing is taken up: the
                // value of the call is what it read.
                if writes == Some(BuiltinWrite::Scan) {
                    let dsts = 2..2 + scan_dsts(self.body, args).len();
                    let first_read = self.reads.len();
                    let mut written = Vec::new();
                    for (i, &arg) in args.iter().enumerate() {
                        let is_dst = dsts.contains(&i);
                        self.expr(arg, taken && !is_dst);
                        if is_dst {
                            written.extend(as_dsts(self.body, self.infer, arg).0);
                        }
                    }
                    for from in self.reads[first_read..].iter().chain(&self.conditions) {
                        for &to in &written {
                            self.goes_on.entry(*from).or_default().push(to);
                        }
                    }
                    if self.in_monitored {
                        self.event_assigned.extend(written);
                    }
                    return;
                }
                if let (Some(_), Some(&arg), true) = (writes, args.first(), self.in_monitored) {
                    self.event_assigned.extend(as_dsts(self.body, self.infer, arg).0);
                }
                // `$swrite` and `$sformat` assign: the values, and what selects the element,
                // go on into the variable, which is not read. Nothing is taken up.
                if let (Some(BuiltinWrite::Text), Some((&dst, vals))) = (writes, args.split_first())
                {
                    let first_read = self.reads.len();
                    for index in dst_indices(self.body, self.infer, dst) {
                        self.expr(index, taken)
                    }
                    for &val in vals {
                        self.expr(val, taken)
                    }
                    let (written, _) = as_dsts(self.body, self.infer, dst);
                    for from in self.reads[first_read..].iter().chain(&self.conditions) {
                        for &to in &written {
                            self.goes_on.entry(*from).or_default().push(to);
                        }
                    }
                    return;
                }
                // without -s transition() and slew() are their first argument
                let passed = self.compact && matches!(builtin, BuiltIn::transition | BuiltIn::slew);
                let takes = !(is_plain_function(builtin) || makes_no_use(builtin) || passed);
                // idt(expr, ic, assert): a reset in one evaluation is a reset
                let assert = if builtin == BuiltIn::idt { args.get(2) } else { None };
                for arg in args {
                    self.expr(*arg, taken || takes || assert == Some(arg))
                }
                takes || assert.is_some()
            }
            // a system function of a parameter has no argument
            Some(ResolvedFun::Param(_)) => false,
            // $limit with a function of the module, or an error
            _ => {
                for &arg in args {
                    self.expr(arg, true)
                }
                true
            }
        };
        self.takes |= takes;
    }

    /// Looks at the expression `expr` of a statement. Returns the variables that it reads:
    /// their values go on into what the expression is the right-hand side or the condition
    /// of. If something in it takes up a value, it takes up the conditions that the
    /// statement stands under as well.
    fn reads(&mut self, expr: ExprId) -> Vec<VarId> {
        self.reads.clear();
        self.takes = false;
        self.expr(expr, false);
        if self.takes {
            self.take_conditions();
        }
        std::mem::take(&mut self.reads)
    }

    fn take_conditions(&mut self) {
        if !self.in_event {
            self.taken.extend(self.conditions.iter().copied());
        }
    }

    /// Looks at the statement `stmt` under one more condition, which reads `vars`
    fn under(&mut self, vars: &[VarId], stmt: StmtId) {
        let outside = self.conditions.len();
        self.conditions.extend_from_slice(vars);
        self.stmt(stmt);
        self.conditions.truncate(outside);
    }

    fn stmt(&mut self, stmt: StmtId) {
        match self.body.stmts[stmt] {
            Stmt::Missing | Stmt::Empty => (),
            // a jump decides what runs behind it: the conditions that it stands under are
            // taken up, as they are by a statement that acts where it stands
            Stmt::EventTrigger { .. } | Stmt::Break | Stmt::Continue | Stmt::Return => {
                self.take_conditions()
            }
            // `$swrite` and `$sformat` are assignments of their first argument, `$sscanf`
            // of its destinations
            Stmt::Expr(expr) if is_text_write(self.infer, expr) => {
                self.reads(expr);
            }
            // a call that is a statement acts where it stands
            Stmt::Expr(expr) => {
                for var in self.reads(expr) {
                    self.read(var, true)
                }
                self.take_conditions();
            }
            // a whole array: each element gets the value at its place
            Stmt::Assignment { .. } if self.infer.array_assigns.contains_key(&stmt) => {
                let assign = &self.infer.array_assigns[&stmt];
                for (place, &var) in assign.dst.iter().enumerate() {
                    let on = match assign.src {
                        ArrayAssignSrc::Pattern(ref pattern) => {
                            self.reads(pattern.vals[pattern.places[place] as usize])
                        }
                        ArrayAssignSrc::Array(ref elems) => {
                            elems.vars().get(place).copied().into_iter().collect()
                        }
                    };
                    for from in on.iter().chain(&self.conditions) {
                        self.goes_on.entry(*from).or_default().push(var);
                    }
                    if self.in_monitored {
                        self.event_assigned.insert(var);
                    }
                }
            }
            Stmt::Assignment { val, assignment_kind, .. } => {
                let on = self.reads(val);
                match self.infer.assignment_destination.get(&stmt) {
                    Some(&AssignDst::Var(var)) => {
                        for from in on.iter().chain(&self.conditions) {
                            self.goes_on.entry(*from).or_default().push(var);
                        }
                        if self.in_monitored {
                            self.event_assigned.insert(var);
                        }
                    }
                    // an element that the index selects when the module runs: the value
                    // and the index go on into any of the elements
                    Some(&AssignDst::ArrayElem(dst)) => {
                        let select = &self.infer.array_selects[&dst];
                        let mut on = on;
                        for &index in &select.indices {
                            on.extend(self.reads(index));
                        }
                        for &var in select.elems.vars() {
                            for from in on.iter().chain(&self.conditions) {
                                self.goes_on.entry(*from).or_default().push(var);
                            }
                            if self.in_monitored {
                                self.event_assigned.insert(var);
                            }
                        }
                    }
                    // what a contribution gets in the evaluation of an event is in no
                    // solution
                    Some(AssignDst::Flow(_) | AssignDst::Potential(_))
                        if assignment_kind == AssignOp::Contribute => {}
                    // an indirect branch assignment, a variable of a function, or an error
                    _ => {
                        for var in on {
                            self.read(var, true)
                        }
                        self.take_conditions();
                    }
                }
            }
            Stmt::Block { ref body } => {
                for &stmt in body {
                    self.stmt(stmt)
                }
            }
            Stmt::If { cond, then_branch, else_branch } => {
                let on = self.reads(cond);
                self.under(&on, then_branch);
                self.under(&on, else_branch);
            }
            Stmt::Case { discr, ref case_arms } => {
                let mut on = self.reads(discr);
                for arm in case_arms {
                    if let CaseCond::Vals(ref vals) = arm.cond {
                        for &val in vals {
                            on.extend(self.reads(val));
                        }
                    }
                }
                for arm in case_arms {
                    self.under(&on, arm.body);
                }
            }
            Stmt::WhileLoop { cond, body } => {
                let on = self.reads(cond);
                self.under(&on, body);
            }
            Stmt::ForLoop { init, cond, incr, body } => {
                self.stmt(init);
                let on = self.reads(cond);
                self.under(&on, body);
                self.under(&on, incr);
            }
            Stmt::RepeatLoop { count, body } => {
                let on = self.reads(count);
                self.under(&on, body);
            }
            Stmt::EventControl { ref events, body } => {
                // an argument of an event function makes no use of a value that exists in
                // one evaluation (measured), but something in it may
                for event in events {
                    if let Event::Monitored { args, .. } = event {
                        for &arg in args.iter().flatten() {
                            self.reads(arg);
                        }
                    }
                }
                let outside = std::mem::replace(&mut self.in_event, true);
                let monitored = self.in_monitored || is_monitored(events);
                let outside_monitored = std::mem::replace(&mut self.in_monitored, monitored);
                self.stmt(body);
                self.in_event = outside;
                self.in_monitored = outside_monitored;
            }
        }
    }
}

/// Raises `event_value_not_kept` and `event_value_not_solved` for the analog block `def`,
/// see the [module](self) for the rule.
pub(super) fn collect(
    db: &dyn HirTyDB,
    def: DefWithBodyId,
    body: &Body,
    infer: &InferenceResult,
    dst: &mut Vec<BodyValidationDiagnostic>,
) {
    let DefWithBodyId::ModuleId { initial: false, module } = def else { return };
    // nearly every module has no monitored statement: nothing to do
    let any_monitored = body
        .stmts
        .iter()
        .any(|stmt| matches!(stmt, Stmt::EventControl { events, .. } if is_monitored(events)));
    if !any_monitored {
        return;
    }
    let Some(&first) = body.entry_stmts.first() else { return };

    let compact = !db.full_semantics();
    let initial_block = db.body(DefWithBodyId::ModuleId { initial: true, module });
    let no_initial_block = initial_block.entry_stmts.is_empty();
    let flows = Flows::new(db, body, infer, compact);
    if flows.event_assigned.is_empty() {
        // the monitored statements assign no variable
        return;
    }
    let mut walk = Walk {
        db,
        body,
        infer,
        compact,
        relevant: flows.relevant(),
        vars: Vec::new(),
        var_idx: AHashMap::default(),
        global: AHashSet::default(),
        monitored: None,
        in_global: false,
        in_global_statement: false,
        branches: Vec::new(),
        event_branches: Vec::new(),
        loops: Vec::new(),
        sink: Sink::None,
        direct: false,
        through_operator: false,
        stmt: first,
        assigned_value: None,
        no_initial_block,
    };
    let mut state = State::default();
    for stmt in &*body.entry_stmts {
        walk.stmt(*stmt, &mut state);
    }
    let Walk { vars, var_idx, .. } = walk;
    let info_of = |var: VarId| var_idx.get(&var).map(|&idx| &vars[idx].1);
    // with -s a variable that is read before it is assigned is hidden state, unless it is
    // an output variable that no statement of an event assigns
    let event_assigned: AHashSet<VarId> =
        infer.event_assigned_vars(db.upcast(), body).into_iter().collect();
    let kept_with_s = |var: VarId| !is_output_var(db, var) || event_assigned.contains(&var);
    let is_kept =
        |var: VarId| info_of(var).map_or(false, |info| info.read_unassigned) && kept_with_s(var);
    // what the values of these variables go on into: an assignment that precedes every read
    // of such a variable can bring back what an event has left in the one that is kept
    let fed_by_kept = flows.reach(vars.iter().map(|(var, _)| *var).filter(|var| is_kept(*var)));

    let mut diagnostics = Vec::new();
    for (var, info) in &vars {
        let var = *var;
        if info.event_assign.is_none() {
            continue;
        }
        let not_kept = |assign: EventAssign,
                        read: ExprId,
                        kind: ReadKind,
                        through: Option<(VarId, ExprId)>,
                        set_back: Option<ExprId>| {
            let EventAssign { dst, stmt, event, .. } = assign;
            let cause = match kind {
                ReadKind::Unassigned => NotKeptCause::Compact,
                ReadKind::Global(reset) => NotKeptCause::CompactGlobal { reset },
            };
            (
                dst,
                BodyValidationDiagnostic::EventValueNotKept {
                    var,
                    assign: dst,
                    stmt,
                    event,
                    read,
                    cause,
                    through,
                    set_back,
                },
            )
        };

        let diagnostic = if info.read_unassigned {
            // an assignment of a monitored statement that can be the last one of an
            // evaluation: else every evaluation assigns the variable again behind the
            // statements of the events, and none leaves the value of an event behind
            let Some(&assign) = state.last_event.get(&var) else { continue };
            // with -s the variable is hidden state: a monitored statement assigns it, so
            // it is kept also if it is an output variable
            if !compact {
                continue;
            }
            if let Some((read, kind)) = info.kept_read() {
                // the read has only what the variable has kept
                not_kept(assign, read, kind, None, None)
            } else if let Some((read, kind)) = info.contributed_read {
                // every read sees the event, and a contribution is one of them: what it
                // gets in the evaluation of the event is in no solution
                not_kept(assign, read, kind, None, None)
            } else if let Some((read, kind)) = info.seeing_read() {
                // every read sees the event: the value is there in its evaluation, and a
                // module can be written for that, unless another event sets the variable
                // back
                let set_back = info.set_back_by_another_event();
                let (_, taken) = flows.of(var);
                if set_back.is_none() && taken {
                    continue;
                }
                not_kept(assign, read, kind, None, set_back)
            } else {
                // every such read is in doubt
                continue;
            }
        } else {
            // never kept, with -s and without
            let (vars, taken) = flows.of(var);
            let kept = vars.iter().any(|&other| other != var && is_kept(other));
            if !kept {
                // a variable that -s keeps goes on into this one (`held = keep;` in front
                // of the event statement, and `keep = V(in); held = keep;` in it)
                if fed_by_kept.contains(&var) {
                    continue;
                }
                let Some(read) = info.contribution_read else { continue };
                (
                    read.assign.dst,
                    BodyValidationDiagnostic::EventValueNotSolved {
                        var,
                        assign: read.assign.dst,
                        stmt: read.assign.stmt,
                        event: read.assign.event,
                        read: read.read,
                        contribute: read.contribute,
                        reset: read.reset,
                        through_operator: read.through_operator,
                    },
                )
            } else if compact && (info.contributed || !taken) {
                // the value goes on into a variable that -s keeps: one assignment is
                // followed
                let through = info.goes_on.iter().find_map(|&(other, read, assign)| {
                    let other_info = info_of(other)?;
                    if other_info.event_assign.is_some() || !kept_with_s(other) {
                        return None;
                    }
                    let (kept_read, kind) = other_info.kept_read()?;
                    Some((assign, kept_read, kind, (other, read)))
                });
                let Some((assign, read, kind, through)) = through else { continue };
                not_kept(assign, read, kind, Some(through), None)
            } else {
                // with -s that variable is hidden state and keeps the value; without -s
                // something may take the value up in the evaluation of the event
                continue;
            }
        };
        diagnostics.push(diagnostic);
    }
    // in the order of the source
    diagnostics.sort_by_key(|(pos, _)| *pos);
    // what holds for the elements of an array is said once, of the array: of its first
    // element in the order of the source
    let mut arrays = AHashSet::new();
    diagnostics.retain(|(_, diagnostic)| {
        let (var, solved) = match *diagnostic {
            BodyValidationDiagnostic::EventValueNotKept { var, .. } => (var, false),
            BodyValidationDiagnostic::EventValueNotSolved { var, .. } => (var, true),
            _ => return true,
        };
        match db.var_data(var).array {
            Some(ref array) => {
                arrays.insert((var.lookup(db.upcast()).scope, array.clone(), solved))
            }
            None => true,
        }
    });
    dst.extend(diagnostics.into_iter().map(|(_, diagnostic)| diagnostic));
}

impl Walk<'_> {
    fn info(&mut self, var: VarId) -> &mut VarInfo {
        let idx = match self.var_idx.get(&var) {
            Some(&idx) => idx,
            None => {
                self.vars.push((var, VarInfo::default()));
                self.var_idx.insert(var, self.vars.len() - 1);
                self.vars.len() - 1
            }
        };
        &mut self.vars[idx].1
    }

    /// The variable that `expr` names, if it names one
    fn as_var(&self, expr: ExprId) -> Option<VarId> {
        as_var(self.body, self.infer, expr)
    }

    /// `expr` is the literal 0
    fn is_zero(&self, expr: ExprId) -> bool {
        matches!(self.body.exprs[expr], Expr::Literal(ref lit) if lit.is_zero())
    }

    /// The initial value of `var` is 0: that of its declaration, which no analog initial
    /// block can have changed
    fn starts_at_zero(&self, var: VarId) -> bool {
        if !self.no_initial_block {
            return false;
        }
        let init = self.db.body(DefWithBodyId::VarId(var));
        match init.entry_stmts.first().map(|&stmt| &init.stmts[stmt]) {
            Some(&Stmt::Expr(expr)) => {
                matches!(init.exprs[expr], Expr::Literal(ref lit) if lit.is_zero())
            }
            _ => false,
        }
    }

    /// The branches that the walk stands in and those of a monitored statement are nested:
    /// one list is the start of the other
    fn nested_with(&self, event_branches: u32) -> bool {
        let event = &self.event_branches[event_branches as usize];
        let common = event.len().min(self.branches.len());
        event[..common] == self.branches[..common]
    }

    /// `expr` reads `var`, on every path that reaches the place (`definite`) or under a
    /// condition of an expression
    fn read(&mut self, var: VarId, expr: ExprId, state: &State, definite: bool) {
        if !self.relevant.contains(&var) {
            return;
        }
        let in_event = self.monitored.is_some();
        let kind = match (state.assigned.get(&var), state.assigned_full.get(&var)) {
            (None, _) => ReadKind::Unassigned,
            (Some(&reset), None) => ReadKind::Global(reset),
            (Some(_), Some(&reset)) => return self.read_assigned(var, expr, state, reset),
        };
        self.info(var).read_unassigned = true;
        // the statement of a global event is written for its event (the first or the last
        // point of an analysis), also where it runs in every evaluation: a read in it has
        // what the variable has kept
        let outside = !in_event && !self.in_global_statement;
        let event_assign = if outside { state.last_event.get(&var) } else { None };
        let sees_event = event_assign.is_some();
        let contributed = self.direct
            && matches!(self.sink, Sink::Contribution(_))
            && event_assign.map_or(false, |assign| self.nested_with(assign.branches));
        let read = Read { var, expr, kind, in_event, sees_event, contributed };

        // under a condition inside a loop: in doubt if the loop assigns the variable in
        // every pass. A loop inside a loop is such a condition of the outer one.
        let innermost = self.loops.len().checked_sub(1);
        let under = match innermost {
            Some(innermost) if !definite || self.loops[innermost].conditions > 0 => Some(innermost),
            Some(innermost) => innermost.checked_sub(1),
            None => None,
        };
        match (innermost, under) {
            (Some(innermost), Some(under)) => self.loops[innermost].in_doubt.push((read, under)),
            _ => self.keep_read(read),
        }
    }

    /// A read that no assignment precedes and that is not in doubt
    fn keep_read(&mut self, read: Read) {
        let Read { var, expr, kind, in_event, sees_event, contributed } = read;
        let info = self.info(var);
        if contributed {
            info.contributed_read.get_or_insert((expr, kind));
        }
        match (kind, sees_event, in_event) {
            (ReadKind::Unassigned, true, _) => {
                info.seeing_read.get_or_insert(expr);
            }
            (ReadKind::Unassigned, false, false) => {
                info.unassigned_read.get_or_insert(expr);
            }
            (ReadKind::Unassigned, false, true) => {
                info.unassigned_read_in_event.get_or_insert(expr);
            }
            (ReadKind::Global(reset), true, _) => {
                info.seeing_global_read.get_or_insert((expr, reset));
            }
            (ReadKind::Global(reset), false, false) => {
                info.global_read.get_or_insert((expr, reset));
            }
            (ReadKind::Global(reset), false, true) => {
                info.global_read_in_event.get_or_insert((expr, reset));
            }
        }
    }

    /// `expr` reads `var`, which the assignment `reset` precedes on every path
    fn read_assigned(&mut self, var: VarId, expr: ExprId, state: &State, reset: ExprId) {
        if !self.direct || self.monitored.is_some() {
            return;
        }
        match self.sink {
            Sink::Contribution(contribute) => {
                if let Some(&assign) = state.last_event.get(&var) {
                    if self.nested_with(assign.branches) {
                        self.info(var).contributed = true;
                    }
                }
                let Some(&assign) = state.pending.get(&var) else { return };
                if !self.nested_with(assign.branches) {
                    return;
                }
                let through_operator = self.through_operator;
                self.info(var).contribution_read.get_or_insert(ContributionRead {
                    assign,
                    read: expr,
                    contribute,
                    reset,
                    through_operator,
                });
            }
            Sink::Variable(other) if other != var => {
                let Some(&assign) = state.last_event.get(&var) else { return };
                let goes_on = &mut self.info(var).goes_on;
                if !goes_on.iter().any(|&(known, ..)| known == other) {
                    goes_on.push((other, expr, assign));
                }
            }
            _ => (),
        }
    }

    /// `dst` names `var`, which is assigned there: on every path that reaches the place
    /// (`definite`), or under a condition of an expression
    fn assign(&mut self, var: VarId, dst: ExprId, state: &mut State, definite: bool) {
        if !self.relevant.contains(&var) {
            return;
        }
        let assign = self.monitored.map(|(event, transient, branches)| {
            (EventAssign { dst, stmt: self.stmt, event, branches }, transient)
        });
        if let Some((assign, _)) = assign {
            // sets the variable back to its initial value, where it has that value already
            // unless it has kept another one (or the statement of another event has just
            // assigned it): written for a variable that is kept
            let set_back = self.assigned_value.map_or(false, |val| self.is_zero(val))
                && !state.assigned_full.contains_key(&var)
                && state.last_event.get(&var).map_or(true, |before| before.event != assign.event)
                && self.starts_at_zero(var);
            let info = self.info(var);
            info.event_assign.get_or_insert(assign);
            if set_back {
                info.set_back.get_or_insert((dst, assign.event));
            } else if !info.set_by.contains(&assign.event) {
                info.set_by.push(assign.event);
            }
        }
        if definite {
            state.assigned.insert(var, dst);
            state.assigned_full.insert(var, dst);
            if self.in_global {
                self.global.insert(dst);
            }
            state.pending.remove(&var);
            state.last_event.remove(&var);
        }
        if let Some((assign, transient)) = assign {
            if transient {
                state.pending.entry(var).or_insert(assign);
            }
            state.last_event.entry(var).or_insert(assign);
        }
    }

    /// Walks an expression that is evaluated on every path that reaches it (`definite`) or
    /// under a condition of an expression
    fn expr(&mut self, expr: ExprId, state: &mut State, definite: bool) {
        // a bare array variable as the coefficients of a Laplace filter reads its elements
        if let Some(vars) = self.infer.array_refs.get(&expr).map(|elems| elems.vars()) {
            for &var in vars {
                self.read(var, expr, state, definite);
            }
            return;
        }
        // an element of an array that the index selects when the module runs: any of
        // them, so each under a condition
        if let Some(select) = self.infer.array_selects.get(&expr) {
            for &var in select.elems.vars() {
                self.read(var, expr, state, false);
            }
            for &index in &select.indices {
                self.expr(index, state, definite);
            }
            return;
        }
        if let Some(var) = self.as_var(expr) {
            self.read(var, expr, state, definite);
            return;
        }
        match self.body.exprs[expr] {
            Expr::Missing | Expr::Path { .. } | Expr::BitSelect { .. } | Expr::Literal(_) => (),
            Expr::UnaryOp { expr, .. } => self.expr(expr, state, definite),
            Expr::BinaryOp { lhs, rhs, op } => {
                self.expr(lhs, state, definite);
                let always = !matches!(op, Some(BinaryOp::BooleanOr) | Some(BinaryOp::BooleanAnd));
                self.expr(rhs, state, definite && always);
            }
            Expr::Select { cond, then_val, else_val } => {
                self.expr(cond, state, definite);
                self.expr(then_val, state, false);
                self.expr(else_val, state, false);
            }
            Expr::Array { ref vals, .. } => {
                for &val in vals {
                    self.expr(val, state, definite)
                }
            }
            Expr::Call { ref args, .. } => self.call(expr, args, state, definite),
        }
    }

    #[inline(never)]
    fn call(&mut self, expr: ExprId, args: &[ExprId], state: &mut State, definite: bool) {
        match self.infer.resolved_calls.get(&expr) {
            // an analog function writes its output arguments back when it returns
            Some(&ResolvedFun::User { func, limit: false }) => {
                let fun = self.db.function_data(func);
                let mut written = Vec::new();
                for (arg, &expr) in fun.args.iter().zip(args) {
                    let (vars, some) = as_dsts(self.body, self.infer, expr);
                    if !arg.is_output || vars.is_empty() {
                        self.expr(expr, state, definite);
                        continue;
                    }
                    // an element of an array that the index selects when the module runs:
                    // one of the elements is written
                    for index in dst_indices(self.body, self.infer, expr) {
                        self.expr(index, state, definite);
                    }
                    for var in vars {
                        if arg.is_input {
                            self.read(var, expr, state, definite && !some);
                        }
                        written.push((var, expr, definite && !some));
                    }
                }
                for (var, expr, definite) in written {
                    self.assign(var, expr, state, definite)
                }
            }
            Some(&ResolvedFun::BuiltIn(builtin)) => {
                let signature = self.infer.resolved_signatures.get(&expr).copied();
                let writes = BuiltinWrite::new(builtin, signature);
                // `$swrite` and `$sformat` assign: the values are a right-hand side of each
                // variable that the call may assign, and the variable is not read
                if let (Some(BuiltinWrite::Text), Some((&dst, vals))) = (writes, args.split_first())
                {
                    let (vars, some) = as_dsts(self.body, self.infer, dst);
                    for index in dst_indices(self.body, self.infer, dst) {
                        self.expr(index, state, definite);
                    }
                    let (sink, direct) = (self.sink, self.direct);
                    if vars.is_empty() {
                        for &val in vals {
                            self.expr(val, state, definite);
                        }
                    }
                    for &var in &vars {
                        self.sink = Sink::Variable(var);
                        self.direct = true;
                        for &val in vals {
                            self.expr(val, state, definite);
                        }
                    }
                    self.sink = sink;
                    self.direct = direct;
                    for var in vars {
                        self.assign(var, dst, state, definite && !some);
                    }
                    return;
                }
                // `$sscanf` may assign each of its destinations: the variable is read, since
                // a conversion that is not reached leaves it as it is, and it is assigned on
                // no path for sure. The string that is read is a right-hand side of it, and
                // of what the value of the call goes to.
                if writes == Some(BuiltinWrite::Scan) {
                    let dsts = scan_dsts(self.body, args);
                    let (src, vals) = args.split_at(args.len().min(2));
                    for &arg in src {
                        self.expr(arg, state, definite);
                    }
                    let (sink, direct) = (self.sink, self.direct);
                    let mut written = Vec::new();
                    for &dst in dsts {
                        let (vars, some) = as_dsts(self.body, self.infer, dst);
                        for index in dst_indices(self.body, self.infer, dst) {
                            self.expr(index, state, definite);
                        }
                        for &var in &vars {
                            self.sink = Sink::Variable(var);
                            self.direct = true;
                            self.read(var, dst, state, definite && !some);
                            for &arg in src {
                                self.expr(arg, state, definite);
                            }
                            written.push((var, dst));
                        }
                        self.sink = sink;
                        self.direct = direct;
                    }
                    for &val in &vals[dsts.len()..] {
                        self.expr(val, state, definite);
                    }
                    for (var, dst) in written {
                        self.assign(var, dst, state, false);
                    }
                    return;
                }
                let seed = match writes {
                    // the call advances the generator, whose state is the variable
                    Some(BuiltinWrite::Seed) => {
                        args.first().map(|&arg| as_dsts(self.body, self.infer, arg))
                    }
                    _ => None,
                };
                let stateful = builtin.is_analog_operator() && builtin != BuiltIn::ddx
                    || builtin.is_analog_operator_sysfun();
                // compiled as their first argument without -s
                let is_input =
                    self.compact && matches!(builtin, BuiltIn::transition | BuiltIn::slew);
                for (i, &arg) in args.iter().enumerate() {
                    let direct = self.direct;
                    let through_operator = self.through_operator;
                    if stateful {
                        self.direct = direct && is_input && i == 0;
                        self.through_operator = self.direct;
                    }
                    self.expr(arg, state, definite);
                    self.direct = direct;
                    self.through_operator = through_operator;
                }
                if let Some((vars, some)) = seed {
                    for var in vars {
                        self.assign(var, args[0], state, definite && !some);
                    }
                }
            }
            // $limit with a function of the module keeps a state like an analog operator;
            // anything else was reported by inference
            _ => {
                let direct = std::mem::replace(&mut self.direct, false);
                for &arg in args {
                    self.expr(arg, state, definite);
                }
                self.direct = direct;
            }
        }
    }

    /// Walks the right-hand side `val` of the statement `stmt`, which `sink` reads
    fn rhs(&mut self, stmt: StmtId, val: ExprId, sink: Sink, state: &mut State) {
        self.stmt = stmt;
        self.sink = sink;
        self.direct = sink != Sink::None;
        self.expr(val, state, true);
        self.direct = false;
        self.sink = Sink::None;
    }

    /// A statement that runs or not: the state behind it is that of both paths
    fn optional(&mut self, stmt: StmtId, state: &mut State) {
        let mut ran = Box::new(state.clone());
        self.stmt(stmt, &mut ran);
        state.join(*ran, &self.global);
    }

    /// The branch number `branch` of the `if` or `case` statement `stmt`
    fn branch(&mut self, stmt: StmtId, branch: u32, body: StmtId, state: &mut State) {
        self.branches.push((stmt, branch));
        if let Some(innermost) = self.loops.last_mut() {
            innermost.conditions += 1;
        }
        self.stmt(body, state);
        if let Some(innermost) = self.loops.last_mut() {
            innermost.conditions -= 1;
        }
        self.branches.pop();
    }

    /// A loop makes no pass or one: what a pass assigns is not assigned on every path
    /// behind the loop, nor for a later pass. `pass` walks the condition and the statement
    /// of one pass. (No event control stands in a loop, so no assignment of a monitored
    /// statement in a pass reaches a contribution of the next one.)
    #[inline(never)]
    fn repeated(&mut self, state: &mut State, pass: impl FnOnce(&mut Self, &mut State)) {
        self.loops.push(Loop::default());
        let mut end = Box::new(state.clone());
        pass(self, &mut end);
        let Loop { in_doubt, .. } = self.loops.pop().unwrap();
        let this = self.loops.len();
        for (read, under) in in_doubt {
            let assigned = match read.kind {
                ReadKind::Unassigned => end.assigned.contains_key(&read.var),
                ReadKind::Global(_) => end.assigned_full.contains_key(&read.var),
            };
            if under >= this && assigned {
                // the pass before has assigned the variable: the condition may be there
                // to keep the first pass from reading
                continue;
            }
            match self.loops.last_mut() {
                Some(outer) => outer.in_doubt.push((read, under)),
                None => self.keep_read(read),
            }
        }
        state.add_pending(&end);
    }

    #[inline(never)]
    fn if_stmt(
        &mut self,
        stmt: StmtId,
        cond: ExprId,
        then_branch: StmtId,
        else_branch: StmtId,
        state: &mut State,
    ) {
        self.stmt = stmt;
        self.expr(cond, state, true);
        match self.body.exprs[cond] {
            Expr::Literal(Literal::Int(0)) => self.stmt(else_branch, state),
            Expr::Literal(Literal::Int(_)) => self.stmt(then_branch, state),
            _ => {
                let mut then_state = Box::new(state.clone());
                self.branch(stmt, 0, then_branch, &mut then_state);
                self.branch(stmt, 1, else_branch, state);
                state.join(*then_state, &self.global);
            }
        }
    }

    #[inline(never)]
    fn case_stmt(&mut self, stmt: StmtId, discr: ExprId, state: &mut State) {
        let Stmt::Case { ref case_arms, .. } = self.body.stmts[stmt] else { return };
        self.stmt = stmt;
        self.expr(discr, state, true);
        // the values of an arm are compared only if no arm before it was taken
        for arm in case_arms {
            if let CaseCond::Vals(ref vals) = arm.cond {
                for &val in vals {
                    self.stmt = stmt;
                    self.expr(val, state, false);
                }
            }
        }
        let entry = Box::new(state.clone());
        let mut joined: Option<Box<State>> = None;
        let mut has_default = false;
        for (i, arm) in case_arms.iter().enumerate() {
            has_default |= matches!(arm.cond, CaseCond::Default);
            let mut arm_state = entry.clone();
            self.branch(stmt, i as u32, arm.body, &mut arm_state);
            match &mut joined {
                Some(joined) => joined.join(*arm_state, &self.global),
                None => joined = Some(arm_state),
            }
        }
        match joined {
            Some(mut joined) => {
                if !has_default {
                    joined.join(*entry, &self.global);
                }
                *state = *joined;
            }
            None => *state = *entry,
        }
    }

    #[inline(never)]
    fn event_control(&mut self, stmt: StmtId, state: &mut State) {
        let Stmt::EventControl { ref events, body } = self.body.stmts[stmt] else { return };
        // the arguments of an event function are evaluated in every evaluation
        for event in events {
            if let Event::Monitored { args, .. } = event {
                for &arg in args.iter().flatten() {
                    self.stmt = stmt;
                    self.expr(arg, state, true);
                }
            }
        }
        if is_monitored(events) {
            let transient = events.iter().all(|event| {
                matches!(
                    event,
                    Event::Monitored { kind: MonitoredEvent::Cross | MonitoredEvent::Timer, .. }
                )
            });
            self.event_branches.push(self.branches.as_slice().into());
            let branches = (self.event_branches.len() - 1) as u32;
            let monitored = self.monitored.replace((stmt, transient, branches));
            self.optional(body, state);
            self.monitored = monitored;
        } else if is_global(events) && self.compact {
            // runs in every evaluation, but not with -s
            let assigned_full = state.assigned_full.clone();
            let in_global = std::mem::replace(&mut self.in_global, true);
            let in_statement = std::mem::replace(&mut self.in_global_statement, true);
            self.stmt(body, state);
            self.in_global = in_global;
            self.in_global_statement = in_statement;
            state.assigned_full = assigned_full;
        } else {
            // a global statement with -s, or an event that is not supported
            let in_statement = std::mem::replace(&mut self.in_global_statement, true);
            self.optional(body, state);
            self.in_global_statement = in_statement;
        }
    }

    fn stmt(&mut self, stmt: StmtId, state: &mut State) {
        match self.body.stmts[stmt] {
            Stmt::Missing | Stmt::Empty | Stmt::EventTrigger { .. } => (),
            // A jump ends no path here: what stands behind it counts as reached. A loop
            // makes no pass or one in any case, so that nothing that a pass assigns is
            // assigned behind the loop, with a `break` in it or without.
            Stmt::Break | Stmt::Continue | Stmt::Return => (),
            Stmt::Expr(expr) => self.rhs(stmt, expr, Sink::None, state),
            // a whole array: every value is read before an element changes
            Stmt::Assignment { dst, val, .. } if self.infer.array_assigns.contains_key(&stmt) => {
                let assign = &self.infer.array_assigns[&stmt];
                for (place, &var) in assign.dst.iter().enumerate() {
                    match assign.src {
                        ArrayAssignSrc::Pattern(ref pattern) => {
                            let val = pattern.vals[pattern.places[place] as usize];
                            self.rhs(stmt, val, Sink::Variable(var), state)
                        }
                        ArrayAssignSrc::Array(ref elems) => {
                            if let Some(&from) = elems.vars().get(place) {
                                self.stmt = stmt;
                                self.sink = Sink::Variable(var);
                                self.direct = true;
                                self.read(from, val, state, true);
                                self.direct = false;
                                self.sink = Sink::None;
                            }
                        }
                    }
                }
                for (place, &var) in assign.dst.iter().enumerate() {
                    if let ArrayAssignSrc::Pattern(ref pattern) = assign.src {
                        self.assigned_value = Some(pattern.vals[pattern.places[place] as usize]);
                    }
                    self.assign(var, dst, state, true);
                    self.assigned_value = None;
                }
            }
            Stmt::Assignment { dst, val, assignment_kind } => {
                match self.infer.assignment_destination.get(&stmt) {
                    Some(&AssignDst::Var(var)) => {
                        self.rhs(stmt, val, Sink::Variable(var), state);
                        self.assigned_value = Some(val);
                        self.assign(var, dst, state, true);
                        self.assigned_value = None;
                    }
                    // an element that the index selects when the module runs: one of the
                    // elements is assigned, the others stay as they are
                    Some(&AssignDst::ArrayElem(select)) => {
                        let select = &self.infer.array_selects[&select];
                        for &index in &select.indices {
                            self.rhs(stmt, index, Sink::None, state);
                        }
                        for &var in select.elems.vars() {
                            self.rhs(stmt, val, Sink::Variable(var), state);
                        }
                        for &var in select.elems.vars() {
                            self.assign(var, dst, state, false);
                        }
                    }
                    Some(AssignDst::Flow(_) | AssignDst::Potential(_))
                        if assignment_kind == AssignOp::Contribute =>
                    {
                        self.rhs(stmt, val, Sink::Contribution(stmt), state)
                    }
                    // an indirect branch assignment, a variable of a function, or an error
                    _ => self.rhs(stmt, val, Sink::None, state),
                }
            }
            Stmt::Block { ref body } => {
                for &stmt in body {
                    self.stmt(stmt, state)
                }
            }
            Stmt::If { cond, then_branch, else_branch } => {
                self.if_stmt(stmt, cond, then_branch, else_branch, state)
            }
            Stmt::Case { discr, .. } => self.case_stmt(stmt, discr, state),
            Stmt::WhileLoop { cond, body } => self.repeated(state, |walk, state| {
                walk.stmt = stmt;
                walk.expr(cond, state, true);
                walk.stmt(body, state);
            }),
            Stmt::ForLoop { init, cond, incr, body } => {
                self.stmt(init, state);
                self.repeated(state, |walk, state| {
                    walk.stmt = stmt;
                    walk.expr(cond, state, true);
                    walk.stmt(body, state);
                    walk.stmt(incr, state);
                })
            }
            Stmt::RepeatLoop { count, body } => {
                self.stmt = stmt;
                self.expr(count, state, true);
                self.repeated(state, |walk, state| walk.stmt(body, state))
            }
            Stmt::EventControl { .. } => self.event_control(stmt, state),
        }
    }
}
