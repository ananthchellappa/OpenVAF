//! A potential of zero in a loop that runs in the evaluation: `V(a, c) <+ 0;`.
//!
//! A simulator makes one node of the two nets of a potential of zero where the set-up of
//! the instance reaches the statement, and the module has no equation for the branch
//! there. A loop with a statement that depends on the operating point runs in the
//! evaluation as a whole (see `loops`), and the set-up reaches none of its statements. The
//! potential of zero in such a loop was in neither: the two nets were two nodes with
//! nothing between them, and
//!
//! ```text
//! for (i = 0; i < n; i = i + 1) begin
//!     V(a, c) <+ 0;
//!     q = q + V(c, b);
//! end
//! I(c, b) <+ 1m * V(c, b);
//! ```
//!
//! had no flow at 1 V from a to b, where 1 mA is right. Such a branch has its equation: no
//! potential across it where the statement is reached, with its flow as an unknown, and no
//! flow where it is not reached. That is what a potential of zero under a condition that
//! depends on the solution is ([`controls`], `switch`).
//!
//! Three kinds of such a branch are left as they were, without an equation
//! ([`left_as_before`]): the source of 0 V would have no solution in an instance that is
//! solved without it. One beside another source of potential between the same two nets;
//! one whose two nets are one node already by other potentials (or are the same net); and
//! one at a net of the module that has nothing else. [`terms`] has one module or more for
//! each term of the rule that makes a branch such a source.
//!
//! Every module here is a branch from a to the net c of the module and a conductance of
//! 1 mS from c to b. Compared are the flow into a and its derivative by the potential of a,
//! with b at the reference node and the other unknowns of the instance solved, at five
//! potentials, with `-s` and without; and the unknowns and the pairs of nodes that the
//! descriptor has.

use camino::Utf8PathBuf;
use mini_harness::Result;

use crate::compile_and_load_modules;
use crate::ddt::{solve, Cx};
use crate::load::{osdi_str, EvalFlags, OsdiDescriptor};

/// The parameters of an instance and its conductance from a to b
struct Row {
    n: i32,
    on: i32,
    p: i32,
    rs: f64,
    /// the flow into a is this times the potential of a
    g: fn(f64) -> f64,
}

struct Case {
    name: &'static str,
    /// the nets of the module (and, behind a semicolon, what else it declares)
    nets: &'static str,
    stmts: &'static str,
    rows: &'static [Row],
    /// the unknowns of the descriptor (the two terminals, the nets, the flows of branches)
    /// and its pairs of nodes; `None`: not said here
    unknowns: Option<(u32, u32)>,
}

const fn row(n: i32, on: i32, p: i32, rs: f64, g: fn(f64) -> f64) -> Row {
    Row { n, on, p, rs, g }
}

/// The two nets are tied: the 1 mS from c to b is all that is between a and b
fn tied(_: f64) -> f64 {
    1e-3
}

/// Nothing is between a and c
fn open(_: f64) -> f64 {
    0.0
}

/// 1000 Ohm from a to c, in series with the 1 mS
fn one(_: f64) -> f64 {
    1.0 / (1000.0 + 1000.0)
}

/// Three times `I(a, c) <+ V(a, c) / 1000;`: a third of 1000 Ohm, in series with the 1 mS
fn three(_: f64) -> f64 {
    1.0 / (1000.0 / 3.0 + 1000.0)
}

/// 1 Ohm from a to c, in series with the 1 mS
fn small(_: f64) -> f64 {
    1.0 / (1.0 + 1000.0)
}

/// 1 MOhm from a to c, in series with the 1 mS
fn large(_: f64) -> f64 {
    1.0 / (1e6 + 1000.0)
}

/// Tied above 0.5 V at a
fn above_half(v: f64) -> f64 {
    if v > 0.5 {
        1e-3
    } else {
        0.0
    }
}

/// Two nets tied to a, with 1 mS and 2 mS to b
fn both(_: f64) -> f64 {
    3e-3
}

/// `I(c, b) <+ 1m * V(c, b) + 0.5 * I(a, c);` with the tie: what flows from a to c is what
/// flows from c to b, so the flow is 2 mA at 1 V
fn read(_: f64) -> f64 {
    2e-3
}

const LOAD: &str = "I(c, b) <+ 1m * V(c, b);";

/// The usual statement of a series resistance, in a loop
const IDIOM: &[Row] = &[
    row(1, 1, 1, 0.0, tied),
    row(3, 1, 1, 0.0, tied),
    row(40, 1, 1, 0.0, tied),
    row(0, 1, 1, 0.0, open),
    row(1, 1, 1, 1000.0, one),
    row(3, 1, 1, 1000.0, three),
    row(1, 1, 1, 1.0, small),
    row(1, 1, 1, 1e6, large),
    row(0, 1, 1, 1000.0, open),
];

const TIE_IN_LOOP: &[Row] = &[
    row(1, 1, 1, 0.0, tied),
    row(3, 1, 1, 0.0, tied),
    row(40, 1, 1, 0.0, tied),
    row(1000, 1, 1, 0.0, tied),
    row(0, 1, 1, 0.0, open),
];

/// The loops that run in the evaluation. The first four are the sources of the review
/// that found the defect.
const IN_A_LOOP: &[Case] = &[
    Case {
        name: "s1g",
        nets: "c",
        stmts: "for (i = 0; i < n && on; i = i + 1) begin V(a, c) <+ 0; q = q + V(c, b); end",
        rows: &[
            row(1, 1, 1, 0.0, tied),
            row(3, 1, 1, 0.0, tied),
            row(40, 1, 1, 0.0, tied),
            row(0, 1, 1, 0.0, open),
            row(1, 0, 1, 0.0, open),
            row(3, 0, 1, 0.0, open),
        ],
        unknowns: Some((4, 0)),
    },
    Case {
        name: "s1a",
        nets: "c",
        stmts: "for (i = 0; i < n && on; i = i + 1) begin \
                if (rs == 0.0) V(a, c) <+ 0; else I(a, c) <+ V(a, c) / rs; end",
        rows: &[
            row(1, 1, 1, 0.0, tied),
            row(3, 1, 1, 0.0, tied),
            row(0, 1, 1, 0.0, open),
            row(1, 0, 1, 0.0, open),
            row(1, 1, 1, 1000.0, one),
            row(3, 1, 1, 1000.0, three),
            row(1, 1, 1, 1.0, small),
            row(1, 1, 1, 1e6, large),
            row(3, 0, 1, 1000.0, open),
        ],
        unknowns: Some((4, 0)),
    },
    Case {
        name: "s1b",
        nets: "c",
        stmts: "for (i = 0; i < n; i = i + 1) begin \
                if (rs == 0.0) V(a, c) <+ 0; else I(a, c) <+ V(a, c) / rs; end",
        rows: IDIOM,
        unknowns: Some((4, 0)),
    },
    Case {
        name: "s1c",
        nets: "c",
        stmts: "for (i = 0; i < n; i = i + 1) begin \
                V(a, c) <+ 0; $strobe(\"L %d %g\", i, V(c, b)); end",
        rows: &[row(1, 1, 1, 0.0, tied), row(3, 1, 1, 0.0, tied), row(0, 1, 1, 0.0, open)],
        unknowns: Some((4, 0)),
    },
    Case {
        name: "while_loop",
        nets: "c",
        stmts: "q = 0.0; i = 0; \
                while (i < n) begin V(a, c) <+ 0; q = q + V(c, b); i = i + 1; end",
        rows: TIE_IN_LOOP,
        unknowns: Some((4, 0)),
    },
    Case {
        name: "under_a_parameter",
        nets: "c",
        stmts: "q = 0.0; if (p > 0) begin \
                for (i = 0; i < n; i = i + 1) begin V(a, c) <+ 0; q = q + V(c, b); end end",
        rows: &[
            row(1, 1, 1, 0.0, tied),
            row(3, 1, 1, 0.0, tied),
            row(0, 1, 1, 0.0, open),
            row(1, 1, 0, 0.0, open),
            row(3, 1, 0, 0.0, open),
        ],
        unknowns: Some((4, 0)),
    },
    Case {
        name: "two_branches",
        nets: "c, d",
        stmts: "q = 0.0; for (i = 0; i < n; i = i + 1) begin \
                V(a, c) <+ 0; V(a, d) <+ 0; q = q + V(c, b) + V(d, b); end \
                I(d, b) <+ 2m * V(d, b);",
        rows: &[row(1, 1, 1, 0.0, both), row(3, 1, 1, 0.0, both), row(0, 1, 1, 0.0, open)],
        unknowns: Some((6, 0)),
    },
    // a tie under a parameter, whose hint the set-up has, and the same in the loop
    Case {
        name: "beside_a_tie_of_the_setup",
        nets: "c",
        stmts: "q = 0.0; if (p > 0) V(a, c) <+ 0; \
                for (i = 0; i < n; i = i + 1) begin V(a, c) <+ 0; q = q + V(c, b); end",
        rows: &[
            row(1, 1, 1, 0.0, tied),
            row(0, 1, 1, 0.0, tied),
            row(1, 1, 0, 0.0, tied),
            row(3, 1, 0, 0.0, tied),
            row(0, 1, 0, 0.0, open),
        ],
        unknowns: None,
    },
];

/// The flow of the branch is read behind the loop: the load is in the statements
const FLOW_READ: &[Case] = &[Case {
    name: "flow_read",
    nets: "c",
    stmts: "q = 0.0; for (i = 0; i < n; i = i + 1) begin V(a, c) <+ 0; q = q + V(c, b); end \
            I(c, b) <+ 1m * V(c, b) + 0.5 * I(a, c);",
    rows: &[row(1, 1, 1, 0.0, read), row(3, 1, 1, 0.0, read), row(0, 1, 1, 0.0, open)],
    unknowns: Some((4, 0)),
}];

/// What was right: the statement of a series resistance without a loop, a loop that holds
/// nothing but the potential of zero (the set-up runs it, and the simulator makes the one
/// node), and a potential of zero under a condition that depends on the solution, outside
/// any loop (no pair of nodes: a source of 0 V with its flow as an unknown where the
/// statement is reached, and nothing where it is not).
const CONTROLS: &[Case] = &[
    Case {
        name: "s1d",
        nets: "c",
        stmts: "if (rs == 0.0) V(a, c) <+ 0; else I(a, c) <+ V(a, c) / rs;",
        rows: &[
            row(1, 1, 1, 0.0, tied),
            row(1, 1, 1, 1000.0, one),
            row(1, 1, 1, 1.0, small),
            row(1, 1, 1, 1e6, large),
        ],
        unknowns: Some((3, 1)),
    },
    Case {
        name: "s1e",
        nets: "c",
        stmts: "for (i = 0; i < n && on; i = i + 1) begin V(a, c) <+ 0; end",
        rows: &[
            row(1, 1, 1, 0.0, tied),
            row(3, 1, 1, 0.0, tied),
            row(1000, 1, 1, 0.0, tied),
            row(0, 1, 1, 0.0, open),
            row(1, 0, 1, 0.0, open),
        ],
        unknowns: Some((3, 1)),
    },
    Case {
        name: "on_a_voltage",
        nets: "c",
        stmts: "if (V(a, b) > 0.5) V(a, c) <+ 0;",
        rows: &[row(1, 1, 1, 0.0, above_half)],
        unknowns: Some((4, 0)),
    },
];

/// Tied where the loop runs
const RUNS: &[Row] = &[row(1, 1, 1, 0.0, tied), row(3, 1, 1, 0.0, tied), row(0, 1, 1, 0.0, open)];

const ALWAYS: &[Row] = &[row(1, 1, 1, 0.0, tied), row(3, 1, 1, 0.0, tied), row(0, 1, 1, 0.0, tied)];

/// Open with `on` at 0, by a flow of zero
const OPENED: &[Row] = &[
    row(1, 1, 1, 0.0, tied),
    row(3, 1, 1, 0.0, tied),
    row(0, 1, 1, 0.0, open),
    row(1, 0, 1, 0.0, open),
    row(3, 0, 1, 0.0, open),
];

/// The branches in a loop of the evaluation, or with a hint that depends on the solution,
/// that have no equation, as before: each module was solved without one, and has no
/// solution with a source of 0 V for the branch. The load is in the statements.
const LEFT_AS_BEFORE: &[Case] = &[
    // another branch between the same two nets is a source of 0 V by its own equation
    Case {
        name: "beside_a_tie_under_a_potential",
        nets: "c; branch (a, c) br",
        stmts: "q = 0.0; if (V(a, b) > -5.0) V(a, c) <+ 0; \
                for (i = 0; i < n; i = i + 1) begin V(br) <+ 0; q = q + V(a, b); end \
                I(c, b) <+ 1m * V(c, b);",
        rows: ALWAYS,
        unknowns: Some((4, 0)),
    },
    // another branch between the same two nets is the ammeter of the language: it stays
    Case {
        name: "beside_an_ammeter",
        nets: "c; branch (a, c) br",
        stmts: "q = 0.0; V(a, c) <+ 0; $strobe(\"F %g\", I(a, c)); \
                for (i = 0; i < n; i = i + 1) begin V(br) <+ 0; q = q + V(a, b); end \
                I(c, b) <+ 1m * V(c, b);",
        rows: ALWAYS,
        unknowns: Some((4, 0)),
    },
    // two such branches between the same two nets, and a resistor on a third: c is held,
    // and nothing leaves it
    Case {
        name: "two_such_branches",
        nets: "c; branch (a, c) br, rb",
        stmts: "q = 0.0; for (i = 0; i < n; i = i + 1) begin \
                V(a, c) <+ 0; V(br) <+ 0; q = q + V(a, b); end I(rb) <+ 1m * V(rb);",
        rows: &[row(1, 1, 1, 0.0, open), row(3, 1, 1, 0.0, open), row(0, 1, 1, 0.0, open)],
        unknowns: Some((3, 0)),
    },
    // another branch between the same two nets is a source of potential with no potential
    // of zero in its text
    Case {
        name: "beside_a_potential_under_a_potential",
        nets: "c; branch (a, c) br",
        stmts: "q = 0.0; if (V(a, b) > -5.0) V(br) <+ 0.0 * rs; \
                for (i = 0; i < n; i = i + 1) begin V(a, c) <+ 0; q = q + V(a, b); end \
                I(c, b) <+ 1m * V(c, b);",
        rows: ALWAYS,
        unknowns: None,
    },
    // the two nets are one node through d where rs is 0, by such a source and a tie
    Case {
        name: "across_a_potential_and_a_tie",
        nets: "c, d",
        stmts: "q = 0.0; V(a, d) <+ rs * I(a, d); V(d, c) <+ 0; \
                for (i = 0; i < n; i = i + 1) begin V(a, c) <+ 0; q = q + V(c, b); end \
                I(c, b) <+ 1m * V(c, b);",
        rows: &[
            row(1, 1, 1, 0.0, tied),
            row(3, 1, 1, 0.0, tied),
            row(0, 1, 1, 0.0, tied),
            row(0, 1, 1, 1000.0, one),
        ],
        unknowns: None,
    },
    // the two nets are one node through d
    Case {
        name: "across_two_ties",
        nets: "c, d",
        stmts: "q = 0.0; V(a, d) <+ 0; V(d, c) <+ 0; \
                for (i = 0; i < n; i = i + 1) begin V(a, c) <+ 0; q = q + V(c, b); end \
                I(c, b) <+ 1m * V(c, b);",
        rows: ALWAYS,
        unknowns: Some((4, 2)),
    },
    // the same without a loop: the hint on both ways of a condition on a potential
    Case {
        name: "across_two_ties_on_both_ways",
        nets: "c, d",
        stmts: "if (p > 0) begin V(a, d) <+ 0; V(d, c) <+ 0; end \
                if (V(a, b) > 0.5) V(a, c) <+ 0; else V(a, c) <+ 0; \
                I(c, b) <+ 1m * V(c, b);",
        rows: &[row(1, 1, 1, 0.0, tied)],
        unknowns: Some((4, 2)),
    },
    // from a net to itself
    Case {
        name: "net_to_itself",
        nets: "c",
        stmts: "q = 0.0; for (i = 0; i < n; i = i + 1) begin V(c, c) <+ 0; q = q + V(a, b); end \
                I(a, c) <+ 1m * V(a, c); I(c, b) <+ 1m * V(c, b);",
        rows: &[row(1, 1, 1, 0.0, one), row(3, 1, 1, 0.0, one), row(0, 1, 1, 0.0, one)],
        unknowns: Some((3, 0)),
    },
    // nothing else at c: no flow, whether the loop runs or not
    Case {
        name: "lone_net",
        nets: "c",
        stmts: "q = 0.0; for (i = 0; i < n; i = i + 1) begin V(a, c) <+ 0; q = q + V(a, b); end",
        rows: &[row(1, 1, 1, 0.0, open), row(3, 1, 1, 0.0, open), row(0, 1, 1, 0.0, open)],
        unknowns: Some((3, 1)),
    },
];

/// One module or more for each term of the rule: the hint depends on the solution outside
/// any loop; the loop holds only what an evaluation asks the simulator; the hint is at the
/// end of the analog block (a flow of zero); a flow is behind the potential of zero; the
/// loop holds a noise source that two branches read. Five modules are next to the three
/// places of `LEFT_AS_BEFORE` and are not left as before.
const TERMS: &[Case] = &[
    Case {
        name: "on_both_ways",
        nets: "c",
        stmts: "if (V(a, b) > 0.5) V(a, c) <+ 0; else V(a, c) <+ 0;",
        rows: &[row(1, 1, 1, 0.0, tied)],
        unknowns: Some((4, 0)),
    },
    Case {
        name: "under_a_variable_of_a_loop",
        nets: "c; real x",
        stmts: "q = 0.0; x = 0.0; \
                for (i = 0; i < n; i = i + 1) begin x = x + 1.0; q = q + V(a, b); end \
                if (x > 0.5) V(a, c) <+ 0;",
        rows: RUNS,
        unknowns: Some((4, 0)),
    },
    Case {
        name: "loop_with_discontinuity",
        nets: "c",
        stmts: "for (i = 0; i < n; i = i + 1) begin V(a, c) <+ 0; $discontinuity(0); end",
        rows: RUNS,
        unknowns: Some((4, 0)),
    },
    Case {
        name: "loop_with_simparam",
        nets: "c",
        stmts: "q = 0.0; for (i = 0; i < n; i = i + 1) begin \
                V(a, c) <+ 0; q = q + $simparam(\"gmin\", 1e-12); end $strobe(\"Q %g\", q);",
        rows: RUNS,
        unknowns: Some((4, 0)),
    },
    Case {
        name: "flow_of_zero_in_the_loop",
        nets: "c",
        stmts: "q = 0.0; for (i = 0; i < n; i = i + 1) begin \
                V(a, c) <+ 0; q = q + V(a, b); if (on == 0) I(a, c) <+ 0; end",
        rows: OPENED,
        unknowns: Some((4, 0)),
    },
    Case {
        name: "flow_of_zero_behind_the_loop",
        nets: "c",
        stmts: "q = 0.0; for (i = 0; i < n; i = i + 1) begin V(a, c) <+ 0; q = q + V(a, b); end \
                if (on == 0) I(a, c) <+ 0;",
        rows: OPENED,
        unknowns: Some((4, 0)),
    },
    Case {
        name: "flow_behind_the_loop",
        nets: "c",
        stmts: "q = 0.0; for (i = 0; i < n; i = i + 1) begin V(a, c) <+ 0; q = q + V(a, b); end \
                I(a, c) <+ 1m * V(a, c);",
        rows: &[row(1, 1, 1, 0.0, tied), row(3, 1, 1, 0.0, tied), row(0, 1, 1, 0.0, one)],
        unknowns: Some((4, 0)),
    },
    Case {
        name: "flow_behind_it_in_the_loop",
        nets: "c",
        stmts: "for (i = 0; i < n; i = i + 1) begin V(a, c) <+ 0; I(a, c) <+ 1m * V(a, c); end",
        rows: RUNS,
        unknowns: Some((4, 0)),
    },
    Case {
        name: "kept_loop_and_flow",
        nets: "c",
        stmts: "q = 0.0; if (p > 0) V(a, c) <+ 0; \
                for (i = 0; i < n; i = i + 1) begin V(a, c) <+ 0; q = q + V(a, b); end \
                I(a, c) <+ 1m * V(a, c);",
        rows: &[
            row(1, 1, 1, 0.0, tied),
            row(0, 1, 1, 0.0, tied),
            row(1, 1, 0, 0.0, tied),
            row(3, 1, 0, 0.0, tied),
            row(0, 1, 0, 0.0, one),
        ],
        unknowns: Some((4, 2)),
    },
    // not left as before: the other branch between the nets is a tie that the set-up knows,
    // and the flow goes with the one node
    Case {
        name: "beside_a_tie_of_the_setup_on_another_branch",
        nets: "c; branch (a, c) br",
        stmts: "q = 0.0; if (p > 0) V(br) <+ 0; \
                for (i = 0; i < n; i = i + 1) begin V(a, c) <+ 0; q = q + V(a, b); end",
        rows: &[
            row(1, 1, 1, 0.0, tied),
            row(0, 1, 1, 0.0, tied),
            row(1, 1, 0, 0.0, tied),
            row(3, 1, 0, 0.0, tied),
            row(0, 1, 0, 0.0, open),
        ],
        unknowns: Some((4, 2)),
    },
    // not left as before: the net d of the branch has another source of potential with an
    // equation of its own: an ammeter, a tie under a potential, a resistance
    Case {
        name: "net_held_by_an_ammeter",
        nets: "c, d",
        stmts: "q = 0.0; V(d, c) <+ 0; $strobe(\"F %g\", I(d, c)); \
                for (i = 0; i < n; i = i + 1) begin V(a, d) <+ 0; q = q + V(a, b); end",
        rows: RUNS,
        unknowns: None,
    },
    Case {
        name: "net_held_by_a_tie_under_a_potential",
        nets: "c, d",
        stmts: "q = 0.0; if (V(a, b) > -5.0) V(d, c) <+ 0; \
                for (i = 0; i < n; i = i + 1) begin V(a, d) <+ 0; q = q + V(a, b); end",
        rows: RUNS,
        unknowns: None,
    },
    Case {
        name: "net_held_by_a_potential",
        nets: "c, d",
        stmts: "q = 0.0; V(d, c) <+ 1k * I(d, c); \
                for (i = 0; i < n; i = i + 1) begin V(a, d) <+ 0; q = q + V(a, b); end",
        rows: &[row(1, 1, 1, 0.0, one), row(3, 1, 1, 0.0, one), row(0, 1, 1, 0.0, open)],
        unknowns: None,
    },
    // not left as before: the way from a to c over d has a branch that a flow of zero opens
    Case {
        name: "across_an_opened_branch",
        nets: "c, d",
        stmts: "q = 0.0; V(a, d) <+ 0; V(d, c) <+ 0; I(d, c) <+ 0; \
                for (i = 0; i < n; i = i + 1) begin V(a, c) <+ 0; q = q + V(a, b); end",
        rows: RUNS,
        unknowns: None,
    },
    Case {
        name: "noise_of_two_branches",
        nets: "c; real x",
        stmts: "for (i = 0; i < n; i = i + 1) begin V(a, c) <+ 0; \
                x = white_noise(1e-20, \"w\"); I(c, b) <+ x; I(a, b) <+ x; end",
        rows: RUNS,
        unknowns: Some((5, 0)),
    },
];

/// The potentials of a: above and below the 0.5 V of `on_a_voltage`, over five decades
const POTENTIALS: [f64; 5] = [1.0, 0.25, -2.0, 1e-3, 100.0];

fn text(case: &Case, load: &str) -> String {
    format!(
        r#"`include "disciplines.vams"
module zv(a, b);
    inout a, b;
    electrical a, b, {};
    parameter integer n = 1;
    parameter integer on = 1;
    parameter integer p = 1;
    parameter real rs = 0.0;
    real q;
    integer i;
    analog begin
        {}
        {load}
    end
endmodule
"#,
        case.nets, case.stmts
    )
}

fn close(found: f64, hand: f64) -> bool {
    (found - hand).abs() <= 1e-9 * hand.abs() + 1e-15
}

/// The flow into a and its derivative by the potential of a, with a at `v`, b at the
/// reference node and the other unknowns of the instance solved; or what is wrong with
/// the equations
fn flow_into_a(
    desc: &'static OsdiDescriptor,
    row: &Row,
    v: f64,
) -> Result<std::result::Result<(f64, f64), String>> {
    let evaluate = |values: &[f64]| -> Result<_> {
        let model = desc.new_model();
        model.set_int_param(desc.param_id("n"), row.n);
        model.set_int_param(desc.param_id("on"), row.on);
        model.set_int_param(desc.param_id("p"), row.p);
        model.set_real_param(desc.param_id("rs"), row.rs);
        model.process_params()?;
        let mut instance = model.new_instance();
        let mut sim = instance.mock_simulation(&model, desc.num_terminals, 300.0)?;
        let nodes: Vec<&'static str> =
            sim.nodes.iter().copied().filter(|node| *node != "gnd").collect();
        for (node, value) in nodes.iter().zip(values) {
            sim.set_voltage(node, *value);
        }
        let flags = EvalFlags::ANALYSIS_DC | EvalFlags::CALC_OP | EvalFlags::INITIAL_STEP;
        instance.eval(&model, &mut sim, flags);
        instance.load_dae(&model, &mut sim);
        Ok((sim, nodes))
    };

    let nodes = evaluate(&[])?.1;
    let a = nodes.iter().position(|node| *node == "a").unwrap();
    let inside: Vec<usize> =
        (0..nodes.len()).filter(|&k| !["a", "b"].contains(&nodes[k])).collect();
    let mut values = vec![0.0; nodes.len()];
    values[a] = v;
    for _ in 0..20 {
        let (sim, nodes) = evaluate(&values)?;
        let entry = |row: usize, col: usize| {
            Cx(sim.read_jacobian_entry(nodes[row], nodes[col]).map_or(0.0, |it| it.0), 0.0)
        };
        let matrix = || -> Vec<Vec<Cx>> {
            inside.iter().map(|&row| inside.iter().map(|&col| entry(row, col)).collect()).collect()
        };
        let leaves = |k: usize| sim.read_residual(nodes[k]).0;
        if inside.iter().all(|&k| leaves(k).abs() < 1e-12 * (1.0 + v.abs())) {
            // the derivative with the unknowns inside eliminated
            let to_a: Vec<Cx> = inside.iter().map(|&row| entry(row, a)).collect();
            let Some(moves) = solve(matrix(), to_a) else {
                return Ok(Err(format!("the matrix of {nodes:?} has no inverse")));
            };
            let through: f64 =
                inside.iter().zip(moves).map(|(&col, it)| entry(a, col).0 * it.0).sum();
            return Ok(Ok((leaves(a), entry(a, a).0 - through)));
        }
        let rhs: Vec<Cx> = inside.iter().map(|&k| Cx(-leaves(k), 0.0)).collect();
        let Some(step) = solve(matrix(), rhs) else {
            return Ok(Err(format!("the matrix of {nodes:?} has no inverse")));
        };
        for (&k, step) in inside.iter().zip(step) {
            values[k] += step.0;
        }
    }
    Ok(Err("the equations were not solved in 20 steps".to_owned()))
}

fn check(tag: &str, cases: &[Case], load: &str) -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    let mut differences: Vec<String> = Vec::new();
    let mut count = 0;
    for case in cases {
        for compact in [true, false] {
            let root_file = Utf8PathBuf::try_from(std::env::temp_dir())?
                .join(format!("openvaf_zero_volt_loop_{tag}_{}_{compact}.va", case.name));
            std::fs::write(&root_file, text(case, load))?;
            let libs = compile_and_load_modules(&root_file, compact);
            let desc = libs.iter().find(|desc| unsafe { osdi_str(desc.name) } == "zv").unwrap();
            let at = format!("compact={compact} {}", case.name);
            if let Some(hand) = case.unknowns {
                count += 1;
                let found = (desc.num_nodes, desc.num_collapsible);
                if found != hand {
                    differences.push(format!(
                        "{at}: {} unknowns and {} pairs of nodes, {} and {} are right: {}",
                        found.0, found.1, hand.0, hand.1, case.stmts
                    ));
                }
            }
            for row in case.rows {
                for v in POTENTIALS {
                    count += 1;
                    let at =
                        format!("{at} n={} on={} p={} rs={} v={v}", row.n, row.on, row.p, row.rs);
                    let hand = ((row.g)(v) * v, (row.g)(v));
                    match flow_into_a(desc, row, v)? {
                        Ok(found) if close(found.0, hand.0) && close(found.1, hand.1) => (),
                        Ok(found) => differences.push(format!(
                            "{at}: {:e} A and {:e} S, {:e} A and {:e} S are right: {}",
                            found.0, found.1, hand.0, hand.1, case.stmts
                        )),
                        Err(wrong) => differences.push(format!(
                            "{at}: {wrong}, {:e} A and {:e} S are right: {}",
                            hand.0, hand.1, case.stmts
                        )),
                    }
                }
            }
        }
    }
    println!("zero_volt_loop {tag}: {count} comparisons, {} differences", differences.len());
    for difference in &differences {
        println!("zero_volt_loop {tag}: {difference}");
    }
    assert!(
        differences.is_empty(),
        "{} differences in {count} comparisons, the first of them:\n{}",
        differences.len(),
        differences[..differences.len().min(8)].join("\n")
    );
    Ok(())
}

pub fn in_a_loop() -> Result<()> {
    check("in_a_loop", IN_A_LOOP, LOAD)
}

pub fn flow_read() -> Result<()> {
    check("flow_read", FLOW_READ, "")
}

pub fn controls() -> Result<()> {
    check("controls", CONTROLS, LOAD)
}

pub fn left_as_before() -> Result<()> {
    check("left_as_before", LEFT_AS_BEFORE, "")
}

pub fn terms() -> Result<()> {
    check("terms", TERMS, LOAD)
}
