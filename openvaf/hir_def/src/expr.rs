//! This module describes hir-level representation of expressions.
//!
//! This representation is:
//!
//! 1. Identity-based. Each expression has an `id`, so we can distinguish
//!    between different `1` in `1 + 1`.
//! 2. Independent of syntax. Though syntactic provenance information can be
//!    attached separately via id-based side map.
//! 3. Unresolved. Paths are stored as sequences of names, and not as defs the
//!    names refer to.
//!
//! See also a neighboring `body` module.

use std::fmt::Debug;

use arena::Idx;
use stdx::{impl_debug, Ieee64};
use syntax::ast::{self, BinaryOp, UnaryOp};
use syntax::name::{kw, Name};

use crate::Path;

pub type ExprId = Idx<Expr>;

#[derive(Clone, Eq, PartialEq)]
pub enum Literal {
    String(Box<str>),
    Int(i32),
    Float(Ieee64),
    Inf,
}

impl Literal {
    pub fn unwrap_str(&self) -> &str {
        if let Literal::String(lit) = self {
            lit
        } else {
            unreachable!("called unwrap str on {self:?}")
        }
    }
    pub fn is_zero(&self) -> bool {
        match self {
            Literal::Int(0) => true,
            Literal::Float(val) => val.is_zero(),
            _ => false,
        }
    }
}

impl_debug! {
    match Literal{
        Literal::String(_) => "\"<literal>\"";
        Literal::Int(val) => "{}",val;
        Literal::Float(val) => "{}",f64::from(*val);
        Literal::Inf => "inf";
    }
}

#[derive(Debug, Clone, Eq, PartialEq)]
pub enum Expr {
    /// This is produced if the syntax tree does not have a required expression piece.
    Missing,
    Path {
        path: Path,
        port: bool,
    },
    /// A vectored-net bit-select, e.g. `bus[2]`, or an element of an array, `x[i]`. An
    /// array with more than one range has an index for each of them: `x[i][j]`. There is
    /// at least one index. With `port` it is the flow into a bit of a bus port, `<bus[2]>`
    /// ("port_identifier [ constant_expression ]", Verilog-AMS 2023, Syntax 5-3), as
    /// `Path` with `port` is the flow into a port.
    BitSelect {
        base: Path,
        indices: Vec<ExprId>,
        port: bool,
    },
    BinaryOp {
        lhs: ExprId,
        rhs: ExprId,
        op: Option<BinaryOp>,
    },
    UnaryOp {
        expr: ExprId,
        op: UnaryOp,
    },
    Select {
        cond: ExprId,
        then_val: ExprId,
        else_val: ExprId,
    },
    Call {
        fun: Option<Path>,
        args: Vec<ExprId>,
    },
    /// An assignment pattern (Verilog-AMS 2023, 4.2.14): the list `vals`, `repeat` times.
    /// `'{a, b, c}` stands once; `'{n{a, b}}` is `a, b` taken `n` times, where each of
    /// `vals` is evaluated once ("the operands shall be evaluated exactly once", 4.2.13).
    /// [`pattern_values`] has the values in their order.
    Array {
        vals: Vec<ExprId>,
        repeat: u32,
    },
    Literal(Literal),
}

/// The values of an assignment pattern in their order: the list `vals`, `repeat` times
/// (`Expr::Array`).
pub fn pattern_values(vals: &[ExprId], repeat: u32) -> impl Iterator<Item = ExprId> + '_ {
    (0..repeat).flat_map(move |_| vals.iter().copied())
}

impl Expr {
    #[inline]
    pub fn walk_child_exprs(&self, mut f: impl FnMut(ExprId)) {
        match *self {
            Expr::Missing | Expr::Path { .. } | Expr::Literal(_) => {}
            Expr::BitSelect { ref indices, .. } => {
                for index in indices {
                    f(*index)
                }
            }
            Expr::BinaryOp { lhs, rhs, .. } => {
                f(lhs);
                f(rhs);
            }
            Expr::UnaryOp { expr, .. } => f(expr),
            Expr::Select { cond, then_val, else_val } => {
                f(cond);
                f(then_val);
                f(else_val);
            }
            // the values of a pattern as they are written: each once, whatever `repeat` is
            Expr::Call { args: ref exprs, .. } | Expr::Array { vals: ref exprs, .. } => {
                for e in exprs {
                    f(*e)
                }
            }
        }
    }

    pub fn unwrap_literal(&self) -> &Literal {
        if let Expr::Literal(lit) = self {
            lit
        } else {
            unreachable!("called unwrap_literal on {self:?}")
        }
    }
}

pub type StmtId = Idx<Stmt>;

#[derive(Debug, Clone, Eq, PartialEq)]
pub enum Stmt {
    Missing,
    Empty,
    Expr(ExprId),
    EventControl { events: Vec<Event>, body: StmtId },
    // `-> name;` triggers a named event. `event` is the path that names it:
    // it is never evaluated, a named event has no value.
    EventTrigger { event: ExprId },
    Assignment { dst: ExprId, val: ExprId, assignment_kind: ast::AssignOp },
    Block { /*scope: Option<BlockId>,*/ body: Vec<StmtId> },
    If { cond: ExprId, then_branch: StmtId, else_branch: StmtId },
    ForLoop { init: StmtId, cond: ExprId, incr: StmtId, body: StmtId },
    WhileLoop { cond: ExprId, body: StmtId },
    // `repeat (count) body`. `count` is evaluated once, before the first pass of `body`
    // (Verilog-AMS 2023, 5.9.1): what `body` does to its variables changes no pass.
    RepeatLoop { count: ExprId, body: StmtId },
    // `break;` leaves the loop around it and `continue;` ends a pass of it; `return expr;`
    // is the assignment of `expr` to the name of its function and `Return`, which leaves
    // the function (Verilog-AMS 2023, 5.11). The body has them only where they can stand:
    // a jump anywhere else is an error of the lowering (`body::JumpDiagnostic`).
    Break,
    Continue,
    Return,
    Case { discr: ExprId, case_arms: Vec<Case> }, // TODO lint on unreachable
}

#[derive(Debug, Eq, PartialEq, Hash, Clone, Copy)]
pub enum GlobalEvent {
    InitialStep,
    FinalStep,
}

/// An event function (Verilog-AMS 2023, 5.10.3). The compiler only describes a
/// monitored event: the simulator decides when it occurs.
#[derive(Debug, Eq, PartialEq, Hash, Clone, Copy)]
pub enum MonitoredEvent {
    /// `cross(expr [, dir [, time_tol [, expr_tol [, enable]]]])`
    Cross,
    /// `above(expr [, time_tol [, expr_tol [, enable]]])`
    Above,
    /// `timer(start_time [, period [, time_tol [, enable]]])`
    Timer,
    /// `absdelta(expr, delta [, time_tol [, expr_tol [, enable]]])`
    Absdelta,
}

impl MonitoredEvent {
    pub const ALL: [MonitoredEvent; 4] = [
        MonitoredEvent::Cross,
        MonitoredEvent::Above,
        MonitoredEvent::Timer,
        MonitoredEvent::Absdelta,
    ];

    pub fn from_name(name: &Name) -> Option<MonitoredEvent> {
        MonitoredEvent::ALL.into_iter().find(|event| *name == event.name())
    }

    pub fn name(self) -> Name {
        match self {
            MonitoredEvent::Cross => kw::cross,
            MonitoredEvent::Above => kw::above,
            MonitoredEvent::Timer => kw::timer,
            MonitoredEvent::Absdelta => kw::absdelta,
        }
    }

    /// Number of arguments that must be given
    pub const fn required_args(self) -> usize {
        match self {
            MonitoredEvent::Absdelta => 2,
            _ => 1,
        }
    }

    /// Number of arguments of the event function
    pub const fn num_args(self) -> usize {
        match self {
            MonitoredEvent::Cross | MonitoredEvent::Absdelta => 5,
            MonitoredEvent::Above | MonitoredEvent::Timer => 4,
        }
    }
}

// non_exhaustive because currently the full standard is not implemented
#[derive(Debug, Eq, PartialEq, Hash, Clone)]
#[non_exhaustive]
pub enum Event {
    Global {
        kind: GlobalEvent,
        phases: Vec<String>,
    },
    /// Call of an event function. `call` is the call expression, it is never
    /// evaluated (event functions have no value) and only locates the event.
    /// `args` are the positions of the argument list, `None` is a null argument
    /// (`cross(expr, , time_tol)`): an argument that is not given.
    Monitored {
        kind: MonitoredEvent,
        call: ExprId,
        args: Vec<Option<ExprId>>,
    },
    /// A named event (`event name;`). `name` is the path that names it: it is
    /// never evaluated, a named event has no value.
    Named {
        name: ExprId,
    },
    /// An event expression that is not supported
    Unsupported {
        expr: ExprId,
    },
}

#[derive(Debug, Clone, Eq, PartialEq)]
pub enum CaseCond {
    Default,
    Vals(Vec<ExprId>), // TODO PROFILE: SmallVec<[ExprId; 1]> here
}

#[derive(Debug, Clone, Eq, PartialEq)]
pub struct Case {
    pub cond: CaseCond,
    pub body: StmtId,
}

impl Stmt {
    #[inline]
    pub fn walk_child_exprs(&self, mut f: impl FnMut(ExprId)) {
        match *self {
            Stmt::Empty
            | Stmt::Missing
            | Stmt::Block { .. }
            | Stmt::EventTrigger { .. }
            | Stmt::Break
            | Stmt::Continue
            | Stmt::Return => (),
            Stmt::EventControl { ref events, .. } => {
                for event in events {
                    if let Event::Monitored { args, .. } = event {
                        args.iter().flatten().copied().for_each(&mut f)
                    }
                }
            }
            Stmt::If { cond: expr, .. }
            | Stmt::ForLoop { cond: expr, .. }
            | Stmt::WhileLoop { cond: expr, .. }
            | Stmt::RepeatLoop { count: expr, .. }
            | Stmt::Expr(expr) => f(expr),
            Stmt::Assignment { dst, val, .. } => {
                f(dst);
                f(val)
            }
            Stmt::Case { discr, ref case_arms, .. } => {
                f(discr);
                for case in case_arms {
                    if let CaseCond::Vals(ref vals) = case.cond {
                        for val in vals {
                            f(*val)
                        }
                    }
                }
            }
        }
    }

    #[inline]
    pub fn walk_child_stmts(&self, mut f: impl FnMut(StmtId)) {
        match *self {
            Stmt::Expr(_)
            | Stmt::Assignment { .. }
            | Stmt::EventTrigger { .. }
            | Stmt::Break
            | Stmt::Continue
            | Stmt::Return
            | Stmt::Missing
            | Stmt::Empty => (),
            Stmt::WhileLoop { body, .. }
            | Stmt::RepeatLoop { body, .. }
            | Stmt::EventControl { body, .. } => f(body),
            Stmt::If { then_branch: true_stmt, else_branch: false_stmt, .. } => {
                f(true_stmt);
                f(false_stmt);
            }
            Stmt::ForLoop { init, incr, body, .. } => {
                f(init);
                f(incr);
                f(body);
            }
            Stmt::Case { ref case_arms, .. } => {
                for arm in case_arms {
                    f(arm.body)
                }
            }
            Stmt::Block { ref body, .. } => {
                for stmt in body {
                    f(*stmt)
                }
            }
        }
    }

    #[inline]
    pub fn unwrap_expr(&self) -> ExprId {
        if let Stmt::Expr(e) = self {
            *e
        } else {
            unreachable!("Called unwrap_expr on {:?}", self)
        }
    }
}
