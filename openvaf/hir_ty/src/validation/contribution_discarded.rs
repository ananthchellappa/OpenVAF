//! The lint `contribution_discarded`: a contribution that discards what was contributed to
//! its branch before.
//!
//! "When solving an analog block during an iteration, multiple contributions to the same
//! potential branch or same flow branch will be additive. However, contributing a flow to a
//! branch which already has a value retained for the potential results in the potential
//! being discarded and the branch being converted to a flow source. Conversely, contributing
//! a potential to a branch which already has a value retained for the flow results in the
//! flow being discarded and the branch being converted into a potential source."
//! (Verilog-AMS 2023, 5.6.1.3)
//!
//! That is how a switch is written (`if (closed) V(p, n) <+ 0; else I(p, n) <+ 0;`): the two
//! kinds stand on different paths. On one path it is the loss of a part of the model without
//! a word. The BSIM4 of the integration tests has it: with `` `define __XYCE_VAMS__ ``, as it
//! is distributed, each resistance of its body network is a flow
//! (`I(sbulk, bi) <+ V(sbulk, bi) * grbps;`), and the noise of the resistance is a potential
//! that is contributed to the same branch later (`V(bi, sbulk) <+ white_noise(...);`). The
//! branch is a source of 0 V with that noise, the resistance is gone, and the five such
//! branches are rings of sources of potential: the matrix of the model has no inverse.
//!
//! # What is reported
//!
//! A contribution of one kind at which a contribution of the other kind to the same branch
//! may be retained: on some path through the statements of the analog block the other one
//! runs before it, and nothing between them discards it. The conditions are not evaluated
//! (but for an integer literal): two statements under two conditions that exclude each other
//! are on one path here, unless they are the two branches of one `if`, or two arms of one
//! `case`.
//!
//! Two contributions do not count:
//!
//! - A potential of the literal zero (`V(a, b) <+ 0;`). It makes one node of the two nets,
//!   and what flows between them is nothing, contributed before it or behind it: the noise
//!   of a series resistance that is zero is written that way.
//! - A flow of the literal zero (`I(a, b) <+ 0;`): the statement of an open switch. It is
//!   there to discard the potential.
//!
//! A pass of a loop discards what the pass before it has contributed. The statement of a
//! loop is walked once for that, from what may be retained in front of the loop and what a
//! pass leaves behind at its end, which is found by a walk of the statement from nothing
//! (kept for each loop: a loop in a loop is not walked once more for every level around
//! it). `break` and `continue` end a path: what is contributed in front of a `break` is
//! retained behind the loop and in no later pass.
//!
//! The unnamed branch between two nets is one branch in both directions, and a branch that
//! is declared is another one ("There shall be at most one unnamed branch between any two
//! nets or between a net and implicit ground (in addition to any number of named
//! branches).", Verilog-AMS 2023, 3.12).

use ahash::AHashMap;
use hir_def::body::Body;
use hir_def::expr::CaseCond;
use hir_def::{DefWithBodyId, Expr, Literal, Stmt, StmtId};
use syntax::ast::AssignOp;

use crate::inference::{AssignDst, BranchWrite, InferenceResult};
use crate::validation::body::BodyValidationDiagnostic;

/// What may be retained for a branch: the statements of the flows that are not the literal
/// zero, and those of such potentials, each in the order of the source
#[derive(Clone, Default)]
struct Retained {
    flow: Vec<StmtId>,
    potential: Vec<StmtId>,
}

/// One entry for each branch of [`Walk::branches`]
type State = Vec<Retained>;

fn join(state: &mut State, other: &State) {
    fn add(stmts: &mut Vec<StmtId>, other: &[StmtId]) {
        if !other.is_empty() && stmts.as_slice() != other {
            stmts.extend_from_slice(other);
            stmts.sort_unstable();
            stmts.dedup();
        }
    }
    for (retained, other) in state.iter_mut().zip(other) {
        add(&mut retained.flow, &other.flow);
        add(&mut retained.potential, &other.potential);
    }
}

struct Contribution {
    /// the index of its branch in [`Walk::branches`]
    branch: usize,
    potential: bool,
    /// the literal 0
    zero: bool,
}

/// A path through the statements: what may be retained on it, and whether it is one (it
/// is none behind a jump)
#[derive(Clone)]
struct Path {
    state: State,
    live: bool,
}

impl Path {
    /// The paths `self` and `other` meet
    fn meet(&mut self, other: Path) {
        match (self.live, other.live) {
            (true, true) => join(&mut self.state, &other.state),
            (false, true) => *self = other,
            _ => (),
        }
    }
}

/// What the jumps of a loop leave it with
#[derive(Default)]
struct Jumps {
    breaks: Option<State>,
    continues: Option<State>,
}

fn join_into(dst: &mut Option<State>, state: &State) {
    match dst {
        Some(dst) => join(dst, state),
        None => *dst = Some(state.clone()),
    }
}

struct Walk<'a> {
    body: &'a Body,
    infer: &'a InferenceResult,
    /// the branches that have a flow and a potential that are not the literal zero
    branches: Vec<BranchWrite>,
    /// the loops around the statement that is walked
    loops: Vec<Jumps>,
    /// what a pass of a loop leaves behind at its end, walked from nothing
    passes: AHashMap<StmtId, State>,
    /// a walk for [`Walk::passes`]: nothing is reported
    silent: bool,
    dst: &'a mut Vec<BodyValidationDiagnostic>,
}

fn same_branch(a: BranchWrite, b: BranchWrite) -> bool {
    match (a, b) {
        (
            BranchWrite::Unnamed { hi: hi_a, lo: Some(lo_a) },
            BranchWrite::Unnamed { hi: hi_b, lo: Some(lo_b) },
        ) => (hi_a, lo_a) == (hi_b, lo_b) || (hi_a, lo_a) == (lo_b, hi_b),
        _ => a == b,
    }
}

/// The contribution statement `stmt`: its branch, whether it is a potential, and whether
/// what it contributes is the literal 0
fn contribution(
    body: &Body,
    infer: &InferenceResult,
    stmt: StmtId,
) -> Option<(BranchWrite, bool, bool)> {
    let Stmt::Assignment { val, assignment_kind: AssignOp::Contribute, .. } = body.stmts[stmt]
    else {
        return None;
    };
    let (branch, potential) = match *infer.assignment_destination.get(&stmt)? {
        AssignDst::Flow(branch) => (branch, false),
        AssignDst::Potential(branch) => (branch, true),
        _ => return None,
    };
    let zero = matches!(body.exprs[val], Expr::Literal(ref lit) if lit.is_zero());
    Some((branch, potential, zero))
}

impl Walk<'_> {
    fn contribution(&self, stmt: StmtId) -> Option<Contribution> {
        let (branch, potential, zero) = contribution(self.body, self.infer, stmt)?;
        let branch = self.branches.iter().position(|&it| same_branch(it, branch))?;
        Some(Contribution { branch, potential, zero })
    }

    /// What a pass of the loop `stmt` with the statement `body` leaves behind at its end
    fn pass(&mut self, stmt: StmtId, body: StmtId) -> State {
        if let Some(pass) = self.passes.get(&stmt) {
            return pass.clone();
        }
        let silent = std::mem::replace(&mut self.silent, true);
        let loops = std::mem::take(&mut self.loops);
        let mut path = Path { state: vec![Retained::default(); self.branches.len()], live: true };
        self.loops.push(Jumps::default());
        self.stmt(body, &mut path);
        let Jumps { continues, .. } = self.loops.pop().unwrap();
        let mut end = continues;
        if path.live {
            join_into(&mut end, &path.state);
        }
        let end = end.unwrap_or_else(|| vec![Retained::default(); self.branches.len()]);
        self.loops = loops;
        self.silent = silent;
        self.passes.insert(stmt, end.clone());
        end
    }

    /// The loop `stmt` makes no pass of its statement `body`, or one behind another
    fn repeated(&mut self, stmt: StmtId, body: StmtId, path: &mut Path) {
        let before = self.pass(stmt, body);
        let front = path.state.clone();
        join(&mut path.state, &before);
        self.loops.push(Jumps::default());
        self.stmt(body, path);
        let Jumps { breaks, continues } = self.loops.pop().unwrap();
        // behind the loop: no pass, the end of a pass, or a break
        let mut behind = front;
        if path.live {
            join(&mut behind, &path.state);
        }
        for left in [breaks, continues].into_iter().flatten() {
            join(&mut behind, &left);
        }
        *path = Path { state: behind, live: true };
    }

    fn stmt(&mut self, stmt: StmtId, path: &mut Path) {
        if !path.live {
            return;
        }
        match self.body.stmts[stmt] {
            Stmt::Missing | Stmt::Empty | Stmt::Expr(_) | Stmt::EventTrigger { .. } => (),
            // no contribution stands in the statement of an event control
            Stmt::EventControl { .. } => (),
            Stmt::Break => {
                if let Some(innermost) = self.loops.last_mut() {
                    join_into(&mut innermost.breaks, &path.state);
                }
                path.live = false;
            }
            Stmt::Continue => {
                if let Some(innermost) = self.loops.last_mut() {
                    join_into(&mut innermost.continues, &path.state);
                }
                path.live = false;
            }
            Stmt::Return => path.live = false,
            Stmt::Assignment { .. } => {
                let Some(Contribution { branch, potential, zero }) = self.contribution(stmt) else {
                    return;
                };
                let retained = &mut path.state[branch];
                let (this, other) = if potential {
                    (&mut retained.potential, &mut retained.flow)
                } else {
                    (&mut retained.flow, &mut retained.potential)
                };
                let discarded = std::mem::take(other);
                if zero {
                    return;
                }
                if !this.contains(&stmt) {
                    this.push(stmt);
                    this.sort_unstable();
                }
                if !discarded.is_empty() && !self.silent {
                    self.dst.push(BodyValidationDiagnostic::ContributionDiscarded {
                        stmt,
                        discarded: discarded.into(),
                        potential,
                    });
                }
            }
            Stmt::Block { ref body } => {
                for &stmt in body {
                    self.stmt(stmt, path)
                }
            }
            Stmt::If { cond, then_branch, else_branch } => match self.body.exprs[cond] {
                Expr::Literal(Literal::Int(0)) => self.stmt(else_branch, path),
                Expr::Literal(Literal::Int(_)) => self.stmt(then_branch, path),
                _ => {
                    let mut then_path = path.clone();
                    self.stmt(then_branch, &mut then_path);
                    self.stmt(else_branch, path);
                    path.meet(then_path);
                }
            },
            Stmt::Case { ref case_arms, .. } => {
                let entry = path.clone();
                let has_default = case_arms.iter().any(|arm| matches!(arm.cond, CaseCond::Default));
                if has_default {
                    // one of the arms runs
                    path.live = false;
                }
                for arm in case_arms {
                    let mut arm_path = entry.clone();
                    self.stmt(arm.body, &mut arm_path);
                    path.meet(arm_path);
                }
            }
            Stmt::WhileLoop { body, .. } | Stmt::RepeatLoop { body, .. } => {
                self.repeated(stmt, body, path)
            }
            // `init` and `incr` are assignments to a variable
            Stmt::ForLoop { body, .. } => self.repeated(stmt, body, path),
        }
    }
}

pub(super) fn collect(
    def: DefWithBodyId,
    body: &Body,
    infer: &InferenceResult,
    dst: &mut Vec<BodyValidationDiagnostic>,
) {
    let DefWithBodyId::ModuleId { initial: false, .. } = def else { return };
    // nearly every module has no branch with a flow and a potential that is not zero:
    // nothing to do
    let mut kinds: Vec<(BranchWrite, [bool; 2])> = Vec::new();
    for (stmt, _) in body.stmts.iter_enumerated() {
        let Some((branch, potential, false)) = contribution(body, infer, stmt) else { continue };
        match kinds.iter_mut().find(|(it, _)| same_branch(*it, branch)) {
            Some((_, kinds)) => kinds[potential as usize] = true,
            None => {
                let mut both = [false; 2];
                both[potential as usize] = true;
                kinds.push((branch, both))
            }
        }
    }
    let branches: Vec<BranchWrite> = kinds
        .into_iter()
        .filter_map(|(branch, kinds)| (kinds == [true; 2]).then_some(branch))
        .collect();
    if branches.is_empty() {
        return;
    }

    let mut path = Path { state: vec![Retained::default(); branches.len()], live: true };
    let mut walk = Walk {
        body,
        infer,
        branches,
        loops: Vec::new(),
        passes: AHashMap::default(),
        silent: false,
        dst,
    };
    for &stmt in &*body.entry_stmts {
        walk.stmt(stmt, &mut path);
    }
}
