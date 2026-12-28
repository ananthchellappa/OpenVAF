//! `$limit` in an argument of `$limit`.
//!
//! "If more than two arguments are given to the $limit() function, then the third and
//! subsequent arguments are passed as the third and subsequent arguments of the
//! user-defined function." (Verilog-AMS 2023, 9.17.3) Such an argument may be a call of
//! `$limit` again, and so may an argument of a function of the simulator. The call inside
//! behaves as the same call in a statement before the outer one.
//!
//! Every module of these tests is compiled twice: with the call inside ("nested") and
//! with the calls in statements of their own ("flat"). A simulator reads the same of
//! both: the limiting flag, the residuals with the right-hand side of the limiting, the
//! Jacobian and the number of states. What the flat module gives is computed here as
//! well, so the comparison is not one of two modules that are wrong alike.
//!
//! Before, the compiler ended with a panic on the nested call (`assertion failed:
//! !self.inside_lim`).
//!
//! A simulator also evaluates without limiting, VACASK at every point that it has solved.
//! Every call of `$limit` then stores what its probe reads, the call inside as well: the
//! next iteration with limiting starts from it. The arguments of a function of the module
//! are computed only while the simulator limits, so one of them that holds a call of
//! `$limit` is computed in front of that, as a whole. The arguments beside it are computed
//! where they were, only while the simulator limits: a task or an analog operator in them
//! behaves as it did before. Every run of these tests has such an evaluation in its middle,
//! and what the module has stored is compared as well.
//!
//! An argument holds a call of `$limit` only where that call is evaluated. Some functions
//! of the language leave arguments out: without `-s` a `transition` and a `slew` are their
//! first argument and `last_crossing` is a constant; in every mode the tolerance of
//! `idtmod` is not used, and a random function with a type string is the mean of its
//! distribution. A call of `$limit` that stands there is never run: the module is the
//! same module without that call, as it was before.

use camino::Utf8PathBuf;
use mini_harness::Result;

use crate::load::{osdi_str, record_log, take_log, EvalFlags, EvalRetFlags, OsdiDescriptor};
use crate::{compile_and_load_modules, compiles};

/// The voltage of the branch (a, b) and of the node c in the seven evaluations of a run:
/// three iterations with limiting, the first of them with `INIT_LIM`, one evaluation
/// without limiting, and three iterations with limiting that start from what that one
/// has stored. The flow of the branch (c, d), where a module reads it, and the node e,
/// where a module has one, are what the node c is at; every other unknown is at 0.
type Run = [(f64, f64); 7];

const RUNS: [Run; 5] = [
    [(0.3, 0.75), (0.3, 0.75), (1.5, 0.15), (0.8, 0.5), (0.9, 0.72), (2.4, 1.6), (0.2, -0.9)],
    [(1.5, 0.15), (1.5, 0.15), (-2.0, 1.9), (2.5, -0.35), (2.6, 0.9), (2.7, 0.7), (-1.0, 2.0)],
    [(-2.0, 1.9), (-2.0, 1.9), (3.0, -0.6), (-0.7, 1.25), (2.0, 0.6), (0.5, 1.4), (3.2, 0.7)],
    [(3.0, -0.6), (3.0, -0.6), (0.3, 0.75), (1.2, 0.3), (1.3, 0.45), (2.6, 0.9), (0.7, -1.5)],
    [(2.9, -0.55), (2.9, -0.55), (0.5, 0.65), (1.0, 0.4), (1.1, -0.62), (1.9, -1.4), (0.6, 0.8)],
];

/// The evaluation of a run in which the simulator does not limit
const UNLIMITED: usize = 3;

/// The frequency at which the noise of a module is read
const FREQ: f64 = 2.0;

/// One evaluation
#[derive(Clone, Copy)]
struct Step {
    /// the voltage of the node a
    va: f64,
    /// the voltage of the nodes c and e and the flow of the branch (c, d)
    vc: f64,
    /// whether the simulator limits (`ENABLE_LIM`)
    limiting: bool,
    /// whether it starts the limiting (`INIT_LIM`)
    init: bool,
}

fn steps(run: &Run) -> [Step; 7] {
    std::array::from_fn(|i| {
        let (va, vc) = run[i];
        Step { va, vc, limiting: i != UNLIMITED, init: i == 0 }
    })
}

/// What the probes of the two states of a module read: that of the outer call and that
/// of a call on another branch. Without limiting a call of `$limit` stores this.
type Probes = fn(&Step) -> [f64; 2];

/// The outer call limits `V(a, b)`; a call on another branch `V(c, d)`, `V(c, b)` or
/// `I(c, d)`
fn forward(step: &Step) -> [f64; 2] {
    [step.va, step.vc]
}

/// The outer call limits `V(b, a)`
fn outer_reversed(step: &Step) -> [f64; 2] {
    [-step.va, step.vc]
}

/// The call on the other branch limits `V(d, c)`
fn other_reversed(step: &Step) -> [f64; 2] {
    [step.va, -step.vc]
}

/// A module of a test, with the call inside and with the calls in statements of their own
struct Case {
    module: &'static str,
    ports: &'static str,
    /// the analog functions of the module
    functions: &'static [&'static str],
    /// the variables and the analog block with the nested call
    nested: &'static str,
    /// the same with one call in a statement
    flat: &'static str,
    /// What the outer call returns and whether a call has limited, in a step with
    /// limiting. The states of the branches (a, b) and (c, d) are those of the iteration
    /// before, and the new ones are stored.
    limit: fn(&Step, &mut [f64; 2]) -> (f64, bool),
    /// What the branch (a, b) carries, from the value of the outer call and the voltage
    /// of the branch: the current, its derivative by that value and its derivative by
    /// the voltage
    current: fn(f64, f64) -> (f64, f64, f64),
    /// the number of states: one for each branch that is limited
    states: u32,
    /// what the probes of the states read
    probes: Probes,
}

/// The source of the modules of a test
fn source(cases: &[Case], nested: bool) -> String {
    let mut src = String::from("`include \"disciplines.vams\"\n");
    for case in cases {
        let Case { module, ports, .. } = case;
        src.push_str(&format!(
            "module {module}({ports});\n    inout {ports};\n    electrical {ports};\n"
        ));
        for function in case.functions {
            src.push_str(function);
        }
        src.push_str(if nested { case.nested } else { case.flat });
        src.push_str("endmodule\n");
    }
    src
}

/// The function `pnjlim` of the loader (`osdi_pnjlim_impl` in `load`), which is not the
/// one of SPICE
fn pnjlim(init: bool, vnew: f64, vold: f64, vt: f64, vcrit: f64) -> (f64, bool) {
    if init {
        (vcrit, true)
    } else if vnew > vcrit && (vnew - vold).abs() > vt + vt {
        (vold + (vnew - vold) / 2.0, true)
    } else {
        (vnew, false)
    }
}

/// Half the way from the last value where the step is larger than `width`
const HALF: &str = r#"    analog function real half;
        input vnew, vold, width;
        real vnew, vold, width;
        begin
            half = vnew;
            if (abs(vnew - vold) > width) begin
                half = vold + (vnew - vold) / 2.0;
                $discontinuity(-1);
            end
        end
    endfunction
"#;

fn half(vnew: f64, vold: f64, width: f64) -> (f64, bool) {
    if (vnew - vold).abs() > width {
        (vold + (vnew - vold) / 2.0, true)
    } else {
        (vnew, false)
    }
}

/// Not above `top`
const CAP: &str = r#"    analog function real cap;
        input vnew, vold, top;
        real vnew, vold, top;
        begin
            cap = vnew;
            if (vnew > top) begin
                cap = top;
                $discontinuity(-1);
            end
        end
    endfunction
"#;

fn cap(vnew: f64, top: f64) -> (f64, bool) {
    if vnew > top {
        (top, true)
    } else {
        (vnew, false)
    }
}

/// A value that grows with the last one; the function never calls `$discontinuity`
const CEILING: &str = r#"    analog function real ceiling;
        input vnew, vold, least;
        real vnew, vold, least;
        begin
            ceiling = least + 0.25 * abs(vold);
        end
    endfunction
"#;

fn ceiling(vold: f64, least: f64) -> f64 {
    least + 0.25 * vold.abs()
}

/// `I(a, b) <+ vl;`
fn linear(vl: f64, _v: f64) -> (f64, f64, f64) {
    (vl, 1.0, 0.0)
}

/// `I(a, b) <+ vl * vl;`
fn square(vl: f64, _v: f64) -> (f64, f64, f64) {
    (vl * vl, 2.0 * vl, 0.0)
}

/// `I(a, b) <+ vl * vl + y;` where `y` is 0.0 or, above 1 V, the voltage of the branch
fn square_and_zero(vl: f64, v: f64) -> (f64, f64, f64) {
    if v > 1.0 {
        (vl * vl + v, 2.0 * vl, 1.0)
    } else {
        (vl * vl, 2.0 * vl, 0.0)
    }
}

/// The two calls of the report
fn limit_plain(step: &Step, states: &mut [f64; 2]) -> (f64, bool) {
    let (inner, by_inner) = pnjlim(step.init, step.va, states[0], 1.0, 1.0);
    let (outer, by_outer) = pnjlim(step.init, step.va, states[0], inner, 1.0);
    states[0] = outer;
    (outer, by_inner || by_outer)
}

/// The inner call gives the step of the outer one: it decides whether that one limits
fn limit_same_probe(step: &Step, states: &mut [f64; 2]) -> (f64, bool) {
    let (inner, by_inner) = pnjlim(step.init, step.va, states[0], 0.1, 0.4);
    let (outer, by_outer) = pnjlim(step.init, step.va, states[0], inner, 1.0);
    states[0] = outer;
    (outer, by_inner || by_outer)
}

/// The same with the inner call on the branch of the node c, which has a state of its own
fn limit_other_probe(step: &Step, states: &mut [f64; 2]) -> (f64, bool) {
    let (inner, by_inner) = pnjlim(step.init, step.vc, states[1], 0.1, 0.4);
    states[1] = inner;
    let (outer, by_outer) = pnjlim(step.init, step.va, states[0], inner, 1.0);
    states[0] = outer;
    (outer, by_inner || by_outer)
}

fn limit_user(step: &Step, states: &mut [f64; 2]) -> (f64, bool) {
    let (inner, by_inner) = half(step.va, states[0], 0.5);
    let (outer, by_outer) = cap(step.va, inner);
    states[0] = outer;
    (outer, by_inner || by_outer)
}

fn limit_builtin_in_user(step: &Step, states: &mut [f64; 2]) -> (f64, bool) {
    let (inner, by_inner) = pnjlim(step.init, step.va, states[0], 0.1, 0.4);
    let (outer, by_outer) = cap(step.va, inner);
    states[0] = outer;
    (outer, by_inner || by_outer)
}

fn limit_user_in_builtin(step: &Step, states: &mut [f64; 2]) -> (f64, bool) {
    let (inner, by_inner) = half(step.va, states[0], 0.5);
    let (outer, by_outer) = pnjlim(step.init, step.va, states[0], inner, 1.0);
    states[0] = outer;
    (outer, by_inner || by_outer)
}

/// Only the function of the outer call says that it has limited, and it is lowered
/// behind its argument, the inner call
fn limit_behind(step: &Step, states: &mut [f64; 2]) -> (f64, bool) {
    let (outer, by_outer) = cap(step.va, ceiling(states[0], 1.0));
    states[0] = outer;
    (outer, by_outer)
}

fn limit_deep(step: &Step, states: &mut [f64; 2]) -> (f64, bool) {
    let (inner, by_inner) = pnjlim(step.init, step.va, states[0], 0.05, 0.2);
    let (middle, by_middle) = pnjlim(step.init, step.va, states[0], inner, 0.4);
    let (outer, by_outer) = pnjlim(step.init, step.va, states[0], middle, 1.0);
    states[0] = outer;
    (outer, by_inner || by_middle || by_outer)
}

fn limit_two(step: &Step, states: &mut [f64; 2]) -> (f64, bool) {
    let (first, by_first) = pnjlim(step.init, step.va, states[0], 0.1, 0.4);
    let (second, by_second) = pnjlim(step.init, step.va, states[0], 0.2, 0.8);
    let (outer, by_outer) = pnjlim(step.init, step.va, states[0], first, second);
    states[0] = outer;
    (outer, by_first || by_second || by_outer)
}

fn limit_two_branches(step: &Step, states: &mut [f64; 2]) -> (f64, bool) {
    let (first, by_first) = pnjlim(step.init, step.va, states[0], 0.1, 0.4);
    let (second, by_second) = pnjlim(step.init, step.vc, states[1], 0.1, 0.4);
    states[1] = second;
    let (outer, by_outer) = cap(step.va, first + second);
    states[0] = outer;
    (outer, by_first || by_second || by_outer)
}

const SAME_PROBE: [Case; 3] = [
    // the source of the report
    Case {
        module: "plain",
        ports: "a, b",
        functions: &[],
        nested: r#"    analog begin
        I(a, b) <+ $limit(V(a, b), "pnjlim", $limit(V(a, b), "pnjlim", 1.0, 1.0), 1.0);
    end
"#,
        flat: r#"    real x;
    analog begin
        x = $limit(V(a, b), "pnjlim", 1.0, 1.0);
        I(a, b) <+ $limit(V(a, b), "pnjlim", x, 1.0);
    end
"#,
        limit: limit_plain,
        current: linear,
        states: 1,
        probes: forward,
    },
    Case {
        module: "square",
        ports: "a, b",
        functions: &[],
        nested: r#"    real vl;
    analog begin
        vl = $limit(V(a, b), "pnjlim", $limit(V(a, b), "pnjlim", 0.1, 0.4), 1.0);
        I(a, b) <+ vl * vl;
    end
"#,
        flat: r#"    real vl, x;
    analog begin
        x = $limit(V(a, b), "pnjlim", 0.1, 0.4);
        vl = $limit(V(a, b), "pnjlim", x, 1.0);
        I(a, b) <+ vl * vl;
    end
"#,
        limit: limit_same_probe,
        current: square,
        states: 1,
        probes: forward,
    },
    // A value of 0.0 reaches the branch on one path. Each call has an entry of its own
    // in the list of the limited values of its probe: where the outer call wrote that of
    // the inner call, its own stayed what it was made with, the constant 0.0, and the
    // derivatives were taken by that as well.
    Case {
        module: "zero_path",
        ports: "a, b",
        functions: &[],
        nested: r#"    real vl, y;
    analog begin
        vl = $limit(V(a, b), "pnjlim", $limit(V(a, b), "pnjlim", 0.1, 0.4), 1.0);
        y = 0.0;
        if (V(a, b) > 1.0)
            y = V(a, b);
        I(a, b) <+ vl * vl + y;
    end
"#,
        flat: r#"    real vl, x, y;
    analog begin
        x = $limit(V(a, b), "pnjlim", 0.1, 0.4);
        vl = $limit(V(a, b), "pnjlim", x, 1.0);
        y = 0.0;
        if (V(a, b) > 1.0)
            y = V(a, b);
        I(a, b) <+ vl * vl + y;
    end
"#,
        limit: limit_same_probe,
        current: square_and_zero,
        states: 1,
        probes: forward,
    },
];

const OTHER_PROBE: [Case; 2] = [
    Case {
        module: "other",
        ports: "a, b, c, d",
        functions: &[],
        nested: r#"    real vl;
    analog begin
        vl = $limit(V(a, b), "pnjlim", $limit(V(c, d), "pnjlim", 0.1, 0.4), 1.0);
        I(a, b) <+ vl * vl;
        I(c, d) <+ 2.0 * V(c, d);
    end
"#,
        flat: r#"    real vl, x;
    analog begin
        x = $limit(V(c, d), "pnjlim", 0.1, 0.4);
        vl = $limit(V(a, b), "pnjlim", x, 1.0);
        I(a, b) <+ vl * vl;
        I(c, d) <+ 2.0 * V(c, d);
    end
"#,
        limit: limit_other_probe,
        current: square,
        states: 2,
        probes: forward,
    },
    // the two branches have a node in common
    Case {
        module: "common_node",
        ports: "a, b, c",
        functions: &[],
        nested: r#"    real vl;
    analog begin
        vl = $limit(V(a, b), "pnjlim", $limit(V(c, b), "pnjlim", 0.1, 0.4), 1.0);
        I(a, b) <+ vl * vl;
    end
"#,
        flat: r#"    real vl, x;
    analog begin
        x = $limit(V(c, b), "pnjlim", 0.1, 0.4);
        vl = $limit(V(a, b), "pnjlim", x, 1.0);
        I(a, b) <+ vl * vl;
    end
"#,
        limit: limit_other_probe,
        current: square,
        states: 2,
        probes: forward,
    },
];

const USER_FUNCTION: [Case; 3] = [
    Case {
        module: "user",
        ports: "a, b",
        functions: &[HALF, CAP],
        nested: r#"    real vl;
    analog begin
        vl = $limit(V(a, b), cap, $limit(V(a, b), half, 0.5));
        I(a, b) <+ vl * vl;
    end
"#,
        flat: r#"    real vl, x;
    analog begin
        x = $limit(V(a, b), half, 0.5);
        vl = $limit(V(a, b), cap, x);
        I(a, b) <+ vl * vl;
    end
"#,
        limit: limit_user,
        current: square,
        states: 1,
        probes: forward,
    },
    Case {
        module: "builtin_in_user",
        ports: "a, b",
        functions: &[CAP],
        nested: r#"    real vl;
    analog begin
        vl = $limit(V(a, b), cap, $limit(V(a, b), "pnjlim", 0.1, 0.4));
        I(a, b) <+ vl * vl;
    end
"#,
        flat: r#"    real vl, x;
    analog begin
        x = $limit(V(a, b), "pnjlim", 0.1, 0.4);
        vl = $limit(V(a, b), cap, x);
        I(a, b) <+ vl * vl;
    end
"#,
        limit: limit_builtin_in_user,
        current: square,
        states: 1,
        probes: forward,
    },
    Case {
        module: "user_in_builtin",
        ports: "a, b",
        functions: &[HALF],
        nested: r#"    real vl;
    analog begin
        vl = $limit(V(a, b), "pnjlim", $limit(V(a, b), half, 0.5), 1.0);
        I(a, b) <+ vl * vl;
    end
"#,
        flat: r#"    real vl, x;
    analog begin
        x = $limit(V(a, b), half, 0.5);
        vl = $limit(V(a, b), "pnjlim", x, 1.0);
        I(a, b) <+ vl * vl;
    end
"#,
        limit: limit_user_in_builtin,
        current: square,
        states: 1,
        probes: forward,
    },
];

const BEHIND: [Case; 2] = [
    // `cap` runs `$discontinuity(-1)` behind its argument, which is a call of `$limit`:
    // it is still in a function of `$limit`
    Case {
        module: "behind",
        ports: "a, b",
        functions: &[CEILING, CAP],
        nested: r#"    real vl;
    analog begin
        vl = $limit(V(a, b), cap, $limit(V(a, b), ceiling, 1.0));
        I(a, b) <+ vl * vl;
    end
"#,
        flat: r#"    real vl, x;
    analog begin
        x = $limit(V(a, b), ceiling, 1.0);
        vl = $limit(V(a, b), cap, x);
        I(a, b) <+ vl * vl;
    end
"#,
        limit: limit_behind,
        current: square,
        states: 1,
        probes: forward,
    },
    // behind the outer call nothing is in a function of `$limit` any more
    Case {
        module: "after",
        ports: "a, b",
        functions: &[CEILING, CAP],
        nested: r#"    real vl;
    analog begin
        vl = $limit(V(a, b), cap, $limit(V(a, b), ceiling, 1.0));
        if (V(a, b) < 0.0)
            $discontinuity(-1);
        I(a, b) <+ vl * vl;
    end
"#,
        flat: r#"    real vl, x;
    analog begin
        x = $limit(V(a, b), ceiling, 1.0);
        vl = $limit(V(a, b), cap, x);
        if (V(a, b) < 0.0)
            $discontinuity(-1);
        I(a, b) <+ vl * vl;
    end
"#,
        limit: limit_behind,
        current: square,
        states: 1,
        probes: forward,
    },
];

/// The value of its argument; the function never calls `$discontinuity`
const FOLLOW: &str = r#"    analog function real follow;
        input vnew, vold, val;
        real vnew, vold, val;
        begin
            follow = val;
        end
    endfunction
"#;

const THREE_DEEP: [Case; 2] = [
    Case {
        module: "deep",
        ports: "a, b",
        functions: &[],
        nested: r#"    real vl;
    analog begin
        vl = $limit(V(a, b), "pnjlim",
            $limit(V(a, b), "pnjlim", $limit(V(a, b), "pnjlim", 0.05, 0.2), 0.4), 1.0);
        I(a, b) <+ vl * vl;
    end
"#,
        flat: r#"    real vl, x, y;
    analog begin
        x = $limit(V(a, b), "pnjlim", 0.05, 0.2);
        y = $limit(V(a, b), "pnjlim", x, 0.4);
        vl = $limit(V(a, b), "pnjlim", y, 1.0);
        I(a, b) <+ vl * vl;
    end
"#,
        limit: limit_deep,
        current: square,
        states: 1,
        probes: forward,
    },
    // only the function in the middle says that it has limited, behind the innermost call
    Case {
        module: "deep_user",
        ports: "a, b",
        functions: &[CEILING, CAP, FOLLOW],
        nested: r#"    real vl;
    analog begin
        vl = $limit(V(a, b), follow, $limit(V(a, b), cap, $limit(V(a, b), ceiling, 1.0)));
        I(a, b) <+ vl * vl;
    end
"#,
        flat: r#"    real vl, x, y;
    analog begin
        x = $limit(V(a, b), ceiling, 1.0);
        y = $limit(V(a, b), cap, x);
        vl = $limit(V(a, b), follow, y);
        I(a, b) <+ vl * vl;
    end
"#,
        limit: limit_behind,
        current: square,
        states: 1,
        probes: forward,
    },
];

/// Not above the sum of `p` and `q`
const CAP_SUM: &str = r#"    analog function real cap_sum;
        input vnew, vold, p, q;
        real vnew, vold, p, q;
        begin
            cap_sum = vnew;
            if (vnew > p + q) begin
                cap_sum = p + q;
                $discontinuity(-1);
            end
        end
    endfunction
"#;

const TWO_IN_ONE_CALL: [Case; 2] = [
    Case {
        module: "two",
        ports: "a, b",
        functions: &[],
        nested: r#"    real vl;
    analog begin
        vl = $limit(V(a, b), "pnjlim", $limit(V(a, b), "pnjlim", 0.1, 0.4),
            $limit(V(a, b), "pnjlim", 0.2, 0.8));
        I(a, b) <+ vl * vl;
    end
"#,
        flat: r#"    real vl, x, y;
    analog begin
        x = $limit(V(a, b), "pnjlim", 0.1, 0.4);
        y = $limit(V(a, b), "pnjlim", 0.2, 0.8);
        vl = $limit(V(a, b), "pnjlim", x, y);
        I(a, b) <+ vl * vl;
    end
"#,
        limit: limit_two,
        current: square,
        states: 1,
        probes: forward,
    },
    // one of the two on another branch
    Case {
        module: "two_branches",
        ports: "a, b, c, d",
        functions: &[CAP_SUM],
        nested: r#"    real vl;
    analog begin
        vl = $limit(V(a, b), cap_sum, $limit(V(a, b), "pnjlim", 0.1, 0.4),
            $limit(V(c, d), "pnjlim", 0.1, 0.4));
        I(a, b) <+ vl * vl;
        I(c, d) <+ 2.0 * V(c, d);
    end
"#,
        flat: r#"    real vl, x, y;
    analog begin
        x = $limit(V(a, b), "pnjlim", 0.1, 0.4);
        y = $limit(V(c, d), "pnjlim", 0.1, 0.4);
        vl = $limit(V(a, b), cap_sum, x, y);
        I(a, b) <+ vl * vl;
        I(c, d) <+ 2.0 * V(c, d);
    end
"#,
        limit: limit_two_branches,
        current: square,
        states: 2,
        probes: forward,
    },
];

/// Half the way from the last value where the step is larger than 0.2, and a hundredth
/// of `k` more
const HALF_AND: &str = r#"    analog function real half_and;
        input vnew, vold, k;
        real vnew, vold, k;
        begin
            if (abs(vnew - vold) > 0.2) begin
                half_and = vold + 0.5 * (vnew - vold) + 0.01 * k;
                $discontinuity(-1);
            end else
                half_and = vnew + 0.01 * k;
        end
    endfunction
"#;

fn half_and(vnew: f64, vold: f64, k: f64) -> (f64, bool) {
    if (vnew - vold).abs() > 0.2 {
        (vold + 0.5 * (vnew - vold) + 0.01 * k, true)
    } else {
        (vnew + 0.01 * k, false)
    }
}

/// `k` times the new value, which is not more than 1 above the last one
const STRIDE: &str = r#"    analog function real stride;
        input vnew, vold, k;
        real vnew, vold, k;
        begin
            if (vnew - vold > 1.0) begin
                stride = (vold + 1.0) * k;
                $discontinuity(-1);
            end else
                stride = vnew * k;
        end
    endfunction
"#;

fn stride(vnew: f64, vold: f64, k: f64) -> (f64, bool) {
    if vnew - vold > 1.0 {
        ((vold + 1.0) * k, true)
    } else {
        (vnew * k, false)
    }
}

/// `k` times `top` where the new value is above `top`
const SCALED_CAP: &str = r#"    analog function real scaled_cap;
        input vnew, vold, top, k;
        real vnew, vold, top, k;
        begin
            scaled_cap = vnew;
            if (vnew > top) begin
                scaled_cap = top * k;
                $discontinuity(-1);
            end
        end
    endfunction
"#;

fn scaled_cap(vnew: f64, top: f64, k: f64) -> (f64, bool) {
    if vnew > top {
        (top * k, true)
    } else {
        (vnew, false)
    }
}

/// `I(a, b) <+ 1e-3 * vl * vl + 2e-3 * vl;`
fn poly(vl: f64, _v: f64) -> (f64, f64, f64) {
    (1e-3 * vl * vl + 2e-3 * vl, 2e-3 * vl + 2e-3, 0.0)
}

/// A function of the module outside, a function of the simulator on another probe inside
fn limit_other_builtin(step: &Step, states: &mut [f64; 2], probe: f64) -> (f64, bool) {
    let (inner, by_inner) = pnjlim(step.init, probe, states[1], 0.05, 0.6);
    states[1] = inner;
    let (outer, by_outer) = half_and(step.va, states[0], inner);
    states[0] = outer;
    (outer, by_inner || by_outer)
}

fn limit_other_forward(step: &Step, states: &mut [f64; 2]) -> (f64, bool) {
    limit_other_builtin(step, states, step.vc)
}

fn limit_other_reversed(step: &Step, states: &mut [f64; 2]) -> (f64, bool) {
    limit_other_builtin(step, states, -step.vc)
}

/// Functions of the module outside and, on another branch, inside
fn limit_other_user(step: &Step, states: &mut [f64; 2]) -> (f64, bool) {
    let (inner, by_inner) = stride(step.vc, states[1], 0.4);
    states[1] = inner;
    let (outer, by_outer) = half_and(step.va, states[0], inner);
    states[0] = outer;
    (outer, by_inner || by_outer)
}

/// The inner call is the last of two arguments, which the function does not take alike
fn limit_other_last(step: &Step, states: &mut [f64; 2]) -> (f64, bool) {
    let (inner, by_inner) = pnjlim(step.init, step.vc, states[1], 0.05, 0.6);
    states[1] = inner;
    let (outer, by_outer) = scaled_cap(step.va, 0.9, inner);
    states[0] = outer;
    (outer, by_inner || by_outer)
}

/// The outer call names a function of the module and the inner call limits another
/// branch. The arguments of such a function were computed only while the simulator
/// limits: in an evaluation without limiting the inner call did not run and did not store
/// the state of its branch, and the next iteration with limiting started from an older
/// one.
const OTHER_BRANCH: [Case; 5] = [
    Case {
        module: "other_builtin",
        ports: "a, b, c, d",
        functions: &[HALF_AND],
        nested: r#"    real vl;
    analog begin
        vl = $limit(V(a, b), half_and, $limit(V(c, d), "pnjlim", 0.05, 0.6));
        I(a, b) <+ 1e-3 * vl * vl + 2e-3 * vl;
        I(c, d) <+ 1e-4 * V(c, d);
    end
"#,
        flat: r#"    real vl, x;
    analog begin
        x = $limit(V(c, d), "pnjlim", 0.05, 0.6);
        vl = $limit(V(a, b), half_and, x);
        I(a, b) <+ 1e-3 * vl * vl + 2e-3 * vl;
        I(c, d) <+ 1e-4 * V(c, d);
    end
"#,
        limit: limit_other_forward,
        current: poly,
        states: 2,
        probes: forward,
    },
    Case {
        module: "other_user",
        ports: "a, b, c, d",
        functions: &[HALF_AND, STRIDE],
        nested: r#"    real vl;
    analog begin
        vl = $limit(V(a, b), half_and, $limit(V(c, d), stride, 0.4));
        I(a, b) <+ 1e-3 * vl * vl + 2e-3 * vl;
        I(c, d) <+ 1e-4 * V(c, d);
    end
"#,
        flat: r#"    real vl, x;
    analog begin
        x = $limit(V(c, d), stride, 0.4);
        vl = $limit(V(a, b), half_and, x);
        I(a, b) <+ 1e-3 * vl * vl + 2e-3 * vl;
        I(c, d) <+ 1e-4 * V(c, d);
    end
"#,
        limit: limit_other_user,
        current: poly,
        states: 2,
        probes: forward,
    },
    // the inner call reads its branch the other way round
    Case {
        module: "other_reversed",
        ports: "a, b, c, d",
        functions: &[HALF_AND],
        nested: r#"    real vl;
    analog begin
        vl = $limit(V(a, b), half_and, $limit(V(d, c), "pnjlim", 0.05, 0.6));
        I(a, b) <+ 1e-3 * vl * vl + 2e-3 * vl;
        I(c, d) <+ 1e-4 * V(c, d);
    end
"#,
        flat: r#"    real vl, x;
    analog begin
        x = $limit(V(d, c), "pnjlim", 0.05, 0.6);
        vl = $limit(V(a, b), half_and, x);
        I(a, b) <+ 1e-3 * vl * vl + 2e-3 * vl;
        I(c, d) <+ 1e-4 * V(c, d);
    end
"#,
        limit: limit_other_reversed,
        current: poly,
        states: 2,
        probes: other_reversed,
    },
    // the inner call limits the flow of its branch
    Case {
        module: "other_flow",
        ports: "a, b, c, d",
        functions: &[HALF_AND],
        nested: r#"    real vl;
    analog begin
        V(c, d) <+ 50.0 * I(c, d);
        vl = $limit(V(a, b), half_and, $limit(I(c, d), "pnjlim", 0.05, 0.6));
        I(a, b) <+ 1e-3 * vl * vl + 2e-3 * vl;
    end
"#,
        flat: r#"    real vl, x;
    analog begin
        V(c, d) <+ 50.0 * I(c, d);
        x = $limit(I(c, d), "pnjlim", 0.05, 0.6);
        vl = $limit(V(a, b), half_and, x);
        I(a, b) <+ 1e-3 * vl * vl + 2e-3 * vl;
    end
"#,
        limit: limit_other_forward,
        current: poly,
        states: 2,
        probes: forward,
    },
    // the inner call is not the first argument of the function
    Case {
        module: "other_last",
        ports: "a, b, c, d",
        functions: &[SCALED_CAP],
        nested: r#"    real vl;
    analog begin
        vl = $limit(V(a, b), scaled_cap, 0.9, $limit(V(c, d), "pnjlim", 0.05, 0.6));
        I(a, b) <+ 1e-3 * vl * vl + 2e-3 * vl;
        I(c, d) <+ 1e-4 * V(c, d);
    end
"#,
        flat: r#"    real vl, x;
    analog begin
        x = $limit(V(c, d), "pnjlim", 0.05, 0.6);
        vl = $limit(V(a, b), scaled_cap, 0.9, x);
        I(a, b) <+ 1e-3 * vl * vl + 2e-3 * vl;
        I(c, d) <+ 1e-4 * V(c, d);
    end
"#,
        limit: limit_other_last,
        current: poly,
        states: 2,
        probes: forward,
    },
];

/// The inner call reads the branch of the outer one the other way round. The two share
/// a state, which holds what the last call has stored: that of the outer one.
fn limit_reversed_inside(step: &Step, states: &mut [f64; 2]) -> (f64, bool) {
    let (inner, by_inner) = pnjlim(step.init, -step.va, states[0], 0.1, 0.4);
    let (outer, by_outer) = pnjlim(step.init, step.va, states[0], inner, 1.0);
    states[0] = outer;
    (outer, by_inner || by_outer)
}

/// The outer call reads the branch the other way round
fn limit_reversed_outside(step: &Step, states: &mut [f64; 2]) -> (f64, bool) {
    let (inner, by_inner) = pnjlim(step.init, step.va, states[0], 0.1, 0.4);
    let (outer, by_outer) = pnjlim(step.init, -step.va, states[0], inner, 1.0);
    states[0] = outer;
    (outer, by_inner || by_outer)
}

const REVERSED: [Case; 2] = [
    Case {
        module: "reversed_inside",
        ports: "a, b",
        functions: &[],
        nested: r#"    real vl;
    analog begin
        vl = $limit(V(a, b), "pnjlim", $limit(V(b, a), "pnjlim", 0.1, 0.4), 1.0);
        I(a, b) <+ vl * vl;
    end
"#,
        flat: r#"    real vl, x;
    analog begin
        x = $limit(V(b, a), "pnjlim", 0.1, 0.4);
        vl = $limit(V(a, b), "pnjlim", x, 1.0);
        I(a, b) <+ vl * vl;
    end
"#,
        limit: limit_reversed_inside,
        current: square,
        states: 1,
        probes: forward,
    },
    // the value that reaches the branch is that of `V(b, a)`: its derivative by the
    // voltage of the branch has the other sign
    Case {
        module: "reversed_outside",
        ports: "a, b",
        functions: &[],
        nested: r#"    real vl;
    analog begin
        vl = $limit(V(b, a), "pnjlim", $limit(V(a, b), "pnjlim", 0.1, 0.4), 1.0);
        I(a, b) <+ vl * vl;
    end
"#,
        flat: r#"    real vl, x;
    analog begin
        x = $limit(V(a, b), "pnjlim", 0.1, 0.4);
        vl = $limit(V(b, a), "pnjlim", x, 1.0);
        I(a, b) <+ vl * vl;
    end
"#,
        limit: limit_reversed_outside,
        current: square,
        states: 1,
        probes: outer_reversed,
    },
];

/// The inner call limits the flow of a branch, the outer one a voltage
const FLOW: [Case; 1] = [Case {
    module: "flow_inside",
    ports: "a, b, c, d",
    functions: &[],
    nested: r#"    real vl;
    analog begin
        V(c, d) <+ 50.0 * I(c, d);
        vl = $limit(V(a, b), "pnjlim", $limit(I(c, d), "pnjlim", 0.1, 0.4), 1.0);
        I(a, b) <+ vl * vl;
    end
"#,
    flat: r#"    real vl, x;
    analog begin
        V(c, d) <+ 50.0 * I(c, d);
        x = $limit(I(c, d), "pnjlim", 0.1, 0.4);
        vl = $limit(V(a, b), "pnjlim", x, 1.0);
        I(a, b) <+ vl * vl;
    end
"#,
    limit: limit_other_probe,
    current: square,
    states: 2,
    probes: forward,
}];

/// Returns its argument and says that it runs
const SHOUT: &str = r#"    analog function real shout;
        input x;
        real x;
        begin
            shout = x;
            $strobe("shout %g", x);
        end
    endfunction
"#;

/// The argument of the function of the module is a call of an analog function with a
/// task, around the inner call. With the call of `$limit` in a statement of its own the
/// task runs in every evaluation.
const TASK: [Case; 1] = [Case {
    module: "shouted",
    ports: "a, b",
    functions: &[SHOUT, CAP],
    nested: r#"    real vl;
    analog begin
        vl = $limit(V(a, b), cap, shout($limit(V(a, b), "pnjlim", 0.1, 0.4)));
        I(a, b) <+ vl * vl;
    end
"#,
    flat: r#"    real vl, x;
    analog begin
        x = shout($limit(V(a, b), "pnjlim", 0.1, 0.4));
        vl = $limit(V(a, b), cap, x);
        I(a, b) <+ vl * vl;
    end
"#,
    limit: limit_builtin_in_user,
    current: square,
    states: 1,
    probes: forward,
}];

/// The inner call is the first of two arguments; the second is what the task returns,
/// the voltage of the node c
fn limit_task_behind(step: &Step, states: &mut [f64; 2]) -> (f64, bool) {
    let (inner, by_inner) = pnjlim(step.init, step.vc, states[1], 0.05, 0.6);
    states[1] = inner;
    let (outer, by_outer) = scaled_cap(step.va, inner, step.vc);
    states[0] = outer;
    (outer, by_inner || by_outer)
}

/// The inner call is the second of two arguments, behind the task
fn limit_task_in_front(step: &Step, states: &mut [f64; 2]) -> (f64, bool) {
    let (inner, by_inner) = pnjlim(step.init, step.vc, states[1], 0.05, 0.6);
    states[1] = inner;
    let (outer, by_outer) = scaled_cap(step.va, step.vc, inner);
    states[0] = outer;
    (outer, by_inner || by_outer)
}

/// The task returns a constant
fn limit_constant_task(step: &Step, states: &mut [f64; 2]) -> (f64, bool) {
    let (inner, by_inner) = pnjlim(step.init, step.vc, states[1], 0.05, 0.6);
    states[1] = inner;
    let (outer, by_outer) = scaled_cap(step.va, inner, 1.5);
    states[0] = outer;
    (outer, by_inner || by_outer)
}

/// A task in an argument BESIDE the one that holds the inner call. That argument holds no
/// call of `$limit`: it is computed where the function of the module runs, only while the
/// simulator limits, as it was before and as it is with the inner call in a statement of
/// its own. (With all arguments of such a call computed in front, the task ran in every
/// evaluation, and with a constant argument once for each instance.)
const BESIDE_TASK: [Case; 3] = [
    Case {
        module: "task_behind",
        ports: "a, b, c, d",
        functions: &[SHOUT, SCALED_CAP],
        nested: r#"    real vl;
    analog begin
        vl = $limit(V(a, b), scaled_cap, $limit(V(c, d), "pnjlim", 0.05, 0.6), shout(V(c, d)));
        I(a, b) <+ 1e-3 * vl * vl + 2e-3 * vl;
        I(c, d) <+ 1e-4 * V(c, d);
    end
"#,
        flat: r#"    real vl, x;
    analog begin
        x = $limit(V(c, d), "pnjlim", 0.05, 0.6);
        vl = $limit(V(a, b), scaled_cap, x, shout(V(c, d)));
        I(a, b) <+ 1e-3 * vl * vl + 2e-3 * vl;
        I(c, d) <+ 1e-4 * V(c, d);
    end
"#,
        limit: limit_task_behind,
        current: poly,
        states: 2,
        probes: forward,
    },
    Case {
        module: "task_in_front",
        ports: "a, b, c, d",
        functions: &[SHOUT, SCALED_CAP],
        nested: r#"    real vl;
    analog begin
        vl = $limit(V(a, b), scaled_cap, shout(V(c, d)), $limit(V(c, d), "pnjlim", 0.05, 0.6));
        I(a, b) <+ 1e-3 * vl * vl + 2e-3 * vl;
        I(c, d) <+ 1e-4 * V(c, d);
    end
"#,
        flat: r#"    real vl, x;
    analog begin
        x = $limit(V(c, d), "pnjlim", 0.05, 0.6);
        vl = $limit(V(a, b), scaled_cap, shout(V(c, d)), x);
        I(a, b) <+ 1e-3 * vl * vl + 2e-3 * vl;
        I(c, d) <+ 1e-4 * V(c, d);
    end
"#,
        limit: limit_task_in_front,
        current: poly,
        states: 2,
        probes: forward,
    },
    Case {
        module: "constant_task",
        ports: "a, b, c, d",
        functions: &[SHOUT, SCALED_CAP],
        nested: r#"    real vl;
    analog begin
        vl = $limit(V(a, b), scaled_cap, $limit(V(c, d), "pnjlim", 0.05, 0.6), shout(1.5));
        I(a, b) <+ 1e-3 * vl * vl + 2e-3 * vl;
        I(c, d) <+ 1e-4 * V(c, d);
    end
"#,
        flat: r#"    real vl, x;
    analog begin
        x = $limit(V(c, d), "pnjlim", 0.05, 0.6);
        vl = $limit(V(a, b), scaled_cap, x, shout(1.5));
        I(a, b) <+ 1e-3 * vl * vl + 2e-3 * vl;
        I(c, d) <+ 1e-4 * V(c, d);
    end
"#,
        limit: limit_constant_task,
        current: poly,
        states: 2,
        probes: forward,
    },
];

/// The value of its argument
const PASS: &str = r#"    analog function real pass;
        input x;
        real x;
        begin
            pass = x;
        end
    endfunction
"#;

/// The inner call stands two calls below the argument of the function of the module, and
/// limits another branch: the argument is looked through to its end for a call of
/// `$limit`, not only one call deep.
const TWO_CALLS_DEEP: [Case; 2] = [
    // below two functions of the language, which leave the value as it is
    Case {
        module: "below_builtins",
        ports: "a, b, c, d",
        functions: &[HALF_AND],
        nested: r#"    real vl;
    analog begin
        vl = $limit(V(a, b), half_and, min(max($limit(V(c, d), "pnjlim", 0.05, 0.6), -9.0), 9.0));
        I(a, b) <+ 1e-3 * vl * vl + 2e-3 * vl;
        I(c, d) <+ 1e-4 * V(c, d);
    end
"#,
        flat: r#"    real vl, x;
    analog begin
        x = $limit(V(c, d), "pnjlim", 0.05, 0.6);
        vl = $limit(V(a, b), half_and, min(max(x, -9.0), 9.0));
        I(a, b) <+ 1e-3 * vl * vl + 2e-3 * vl;
        I(c, d) <+ 1e-4 * V(c, d);
    end
"#,
        limit: limit_other_forward,
        current: poly,
        states: 2,
        probes: forward,
    },
    // below two calls of a function of the module
    Case {
        module: "below_functions",
        ports: "a, b, c, d",
        functions: &[PASS, HALF_AND],
        nested: r#"    real vl;
    analog begin
        vl = $limit(V(a, b), half_and, pass(pass($limit(V(c, d), "pnjlim", 0.05, 0.6))));
        I(a, b) <+ 1e-3 * vl * vl + 2e-3 * vl;
        I(c, d) <+ 1e-4 * V(c, d);
    end
"#,
        flat: r#"    real vl, x;
    analog begin
        x = $limit(V(c, d), "pnjlim", 0.05, 0.6);
        vl = $limit(V(a, b), half_and, pass(pass(x)));
        I(a, b) <+ 1e-3 * vl * vl + 2e-3 * vl;
        I(c, d) <+ 1e-4 * V(c, d);
    end
"#,
        limit: limit_other_forward,
        current: poly,
        states: 2,
        probes: forward,
    },
];

/// The outer call limits the flow of the branch (c, d); a call on another branch limits
/// `V(a, b)`
fn flow_outside_probes(step: &Step) -> [f64; 2] {
    [step.vc, step.va]
}

/// `I(a, b) <+ 1e-3 * il * il + 2e-3 * il + 1e-4 * V(a, b);` where `il` is the value of
/// the outer call, which limits a flow
fn poly_and_leak(il: f64, v: f64) -> (f64, f64, f64) {
    (1e-3 * il * il + 2e-3 * il + 1e-4 * v, 2e-3 * il + 2e-3, 1e-4)
}

/// A function of the module limits the flow, with a call on a voltage in its argument
fn limit_flow_user(step: &Step, states: &mut [f64; 2]) -> (f64, bool) {
    let (inner, by_inner) = pnjlim(step.init, step.va, states[1], 0.05, 0.6);
    states[1] = inner;
    let (outer, by_outer) = half_and(step.vc, states[0], inner);
    states[0] = outer;
    (outer, by_inner || by_outer)
}

/// A function of the simulator limits the flow, with a call on a voltage in its argument
fn limit_flow_builtin(step: &Step, states: &mut [f64; 2]) -> (f64, bool) {
    let (inner, by_inner) = pnjlim(step.init, step.va, states[1], 0.1, 0.4);
    states[1] = inner;
    let (outer, by_outer) = pnjlim(step.init, step.vc, states[0], inner, 1.0);
    states[0] = outer;
    (outer, by_inner || by_outer)
}

/// Both calls limit the flow: they share a state
fn limit_flow_both(step: &Step, states: &mut [f64; 2]) -> (f64, bool) {
    let (inner, by_inner) = pnjlim(step.init, step.vc, states[0], 0.1, 0.4);
    let (outer, by_outer) = pnjlim(step.init, step.vc, states[0], inner, 1.0);
    states[0] = outer;
    (outer, by_inner || by_outer)
}

/// The OUTER call limits the flow of a branch. The current of the branch (a, b) is taken
/// at the value of that call; its derivative by the voltage of the branch is that of the
/// last term alone.
const FLOW_OUTSIDE: [Case; 3] = [
    Case {
        module: "flow_user",
        ports: "a, b, c, d",
        functions: &[HALF_AND],
        nested: r#"    real il;
    analog begin
        V(c, d) <+ 50.0 * I(c, d);
        il = $limit(I(c, d), half_and, $limit(V(a, b), "pnjlim", 0.05, 0.6));
        I(a, b) <+ 1e-3 * il * il + 2e-3 * il + 1e-4 * V(a, b);
    end
"#,
        flat: r#"    real il, x;
    analog begin
        V(c, d) <+ 50.0 * I(c, d);
        x = $limit(V(a, b), "pnjlim", 0.05, 0.6);
        il = $limit(I(c, d), half_and, x);
        I(a, b) <+ 1e-3 * il * il + 2e-3 * il + 1e-4 * V(a, b);
    end
"#,
        limit: limit_flow_user,
        current: poly_and_leak,
        states: 2,
        probes: flow_outside_probes,
    },
    Case {
        module: "flow_builtin",
        ports: "a, b, c, d",
        functions: &[],
        nested: r#"    real il;
    analog begin
        V(c, d) <+ 50.0 * I(c, d);
        il = $limit(I(c, d), "pnjlim", $limit(V(a, b), "pnjlim", 0.1, 0.4), 1.0);
        I(a, b) <+ 1e-3 * il * il + 2e-3 * il + 1e-4 * V(a, b);
    end
"#,
        flat: r#"    real il, x;
    analog begin
        V(c, d) <+ 50.0 * I(c, d);
        x = $limit(V(a, b), "pnjlim", 0.1, 0.4);
        il = $limit(I(c, d), "pnjlim", x, 1.0);
        I(a, b) <+ 1e-3 * il * il + 2e-3 * il + 1e-4 * V(a, b);
    end
"#,
        limit: limit_flow_builtin,
        current: poly_and_leak,
        states: 2,
        probes: flow_outside_probes,
    },
    Case {
        module: "flow_both",
        ports: "a, b, c, d",
        functions: &[],
        nested: r#"    real il;
    analog begin
        V(c, d) <+ 50.0 * I(c, d);
        il = $limit(I(c, d), "pnjlim", $limit(I(c, d), "pnjlim", 0.1, 0.4), 1.0);
        I(a, b) <+ 1e-3 * il * il + 2e-3 * il + 1e-4 * V(a, b);
    end
"#,
        flat: r#"    real il, x;
    analog begin
        V(c, d) <+ 50.0 * I(c, d);
        x = $limit(I(c, d), "pnjlim", 0.1, 0.4);
        il = $limit(I(c, d), "pnjlim", x, 1.0);
        I(a, b) <+ 1e-3 * il * il + 2e-3 * il + 1e-4 * V(a, b);
    end
"#,
        limit: limit_flow_both,
        current: poly_and_leak,
        states: 1,
        probes: flow_outside_probes,
    },
];

/// Not above `p + q / 2 + r / 4 + s / 8`: no two of the four arguments count alike
const CAP_FOUR: &str = r#"    analog function real cap_four;
        input vnew, vold, p, q, r, s;
        real vnew, vold, p, q, r, s;
        begin
            cap_four = vnew;
            if (vnew > p + 0.5 * q + 0.25 * r + 0.125 * s) begin
                cap_four = p + 0.5 * q + 0.25 * r + 0.125 * s;
                $discontinuity(-1);
            end
        end
    endfunction
"#;

/// The second and the fourth of four arguments are calls, on the branch of the outer
/// call and on another one; the first and the third read the node c
fn limit_four(step: &Step, states: &mut [f64; 2]) -> (f64, bool) {
    let (second, by_second) = pnjlim(step.init, step.va, states[0], 0.1, 0.4);
    let (fourth, by_fourth) = pnjlim(step.init, step.vc, states[1], 0.05, 0.6);
    states[1] = fourth;
    let top = 0.2 * step.vc + 0.5 * second + 0.25 * (0.5 * step.vc + 0.9) + 0.125 * fourth;
    let (outer, by_outer) = cap(step.va, top);
    states[0] = outer;
    (outer, by_second || by_fourth || by_outer)
}

/// Four arguments for the function of the module: one without a call of `$limit`, one
/// that is such a call, and the same again. Each argument that holds a call is computed
/// in front and reaches the function at its own place, behind the second as well.
const FOUR_ARGUMENTS: [Case; 1] = [Case {
    module: "four",
    ports: "a, b, c, d",
    functions: &[CAP_FOUR],
    nested: r#"    real vl;
    analog begin
        vl = $limit(V(a, b), cap_four, 0.2 * V(c, d), $limit(V(a, b), "pnjlim", 0.1, 0.4),
            0.5 * V(c, d) + 0.9, $limit(V(c, d), "pnjlim", 0.05, 0.6));
        I(a, b) <+ 1e-3 * vl * vl + 2e-3 * vl;
        I(c, d) <+ 1e-4 * V(c, d);
    end
"#,
    flat: r#"    real vl, x, y;
    analog begin
        x = $limit(V(a, b), "pnjlim", 0.1, 0.4);
        y = $limit(V(c, d), "pnjlim", 0.05, 0.6);
        vl = $limit(V(a, b), cap_four, 0.2 * V(c, d), x, 0.5 * V(c, d) + 0.9, y);
        I(a, b) <+ 1e-3 * vl * vl + 2e-3 * vl;
        I(c, d) <+ 1e-4 * V(c, d);
    end
"#,
    limit: limit_four,
    current: poly,
    states: 2,
    probes: forward,
}];

/// What a simulator reads of one evaluation
struct Seen {
    /// the unknowns of the module, in the order of the residuals; the entry of the
    /// Jacobian of the unknowns `hi` and `lo` is at `hi * nodes.len() + lo`
    nodes: Vec<&'static str>,
    /// `EVAL_RET_FLAG_LIM`
    limited: bool,
    /// what the evaluation has stored for the next one, in ascending order: a module
    /// numbers its states in the order of its calls, and the nested one starts with the
    /// outer call
    states: Vec<f64>,
    /// the power of each noise source at `FREQ`
    noise: Vec<f64>,
    /// how often the function `shout` of the module has run
    shouts: usize,
    /// of each node the residual with the right-hand side of the limiting, resistive
    /// and reactive
    residual: Vec<(f64, f64)>,
    /// of each pair of nodes the entry of the Jacobian, `None` where the module has none
    jacobian: Vec<Option<(f64, f64)>>,
    /// the right-hand side of each node as SPICE has it
    spice_rhs: Vec<f64>,
    /// and the Jacobian that goes with it
    spice_jacobian: Vec<Option<f64>>,
}

/// The evaluations of `run` on a new instance of the module
fn evaluate(desc: &'static OsdiDescriptor, run: &Run) -> Result<Vec<Seen>> {
    let model = desc.new_model();
    model.process_params()?;
    let mut instance = model.new_instance();
    let mut sim = instance.mock_simulation(&model, desc.num_terminals, 300.0)?;
    // A simulator gives every state a place of its own in its lists. The mock simulator
    // leaves the indices as they are, all zero: the states of two branches would be one.
    for state in 0..desc.num_states {
        let offset = (desc.state_idx_off + 4 * state) as usize;
        // SAFETY: the instance holds an index for each state from `state_idx_off` on
        unsafe { (instance.data as *mut u8).add(offset).cast::<u32>().write(state) };
    }
    let nodes: Vec<&'static str> =
        sim.nodes.iter().copied().filter(|&node| node != "gnd").collect();
    let mut seen = Vec::new();
    for step in steps(run) {
        sim.next_iter();
        sim.set_voltage("a", step.va);
        for unknown in ["c", "flow(c,d)", "e"] {
            if nodes.contains(&unknown) {
                sim.set_voltage(unknown, step.vc);
            }
        }
        let mut flags = EvalFlags::empty();
        if step.limiting {
            flags |= EvalFlags::ENABLE_LIM;
        }
        if step.init {
            flags |= EvalFlags::INIT_LIM;
        }
        record_log();
        let ret = instance.eval(&model, &mut sim, flags);
        let shouts = take_log().iter().filter(|said| said.msg.starts_with("shout")).count();
        // the evaluation has written the states of the next one
        let mut states = sim.state_2.clone();
        states.sort_by(f64::total_cmp);
        if desc.num_noise_src != 0 {
            instance.load_noise(&model, &mut sim, FREQ);
        }
        let noise = sim.noise_dense.clone();
        instance.load_dae(&model, &mut sim);
        let residual = nodes.iter().map(|node| sim.read_residual(node)).collect();
        let mut jacobian = Vec::new();
        for hi in &nodes {
            for lo in &nodes {
                jacobian.push(sim.read_jacobian_entry(hi, lo));
            }
        }
        sim.clear();
        instance.load_spice(&model, &mut sim);
        let spice_rhs = nodes.iter().map(|node| sim.read_residual(node).0).collect();
        let mut spice_jacobian = Vec::new();
        for hi in &nodes {
            for lo in &nodes {
                spice_jacobian.push(sim.read_jacobian_entry(hi, lo).map(|entry| entry.0));
            }
        }
        seen.push(Seen {
            nodes: nodes.clone(),
            limited: ret.contains(EvalRetFlags::EVAL_RET_FLAG_LIM),
            states,
            noise,
            shouts,
            residual,
            jacobian,
            spice_rhs,
            spice_jacobian,
        });
    }
    Ok(seen)
}

/// Whether two numbers that a simulator reads are the same. The nested and the flat
/// module compute them in another order.
fn same(x: f64, y: f64) -> bool {
    (x - y).abs() <= 1e-12 * x.abs().max(y.abs()).max(1.0)
}

fn same_entry(x: Option<(f64, f64)>, y: Option<(f64, f64)>) -> bool {
    match (x, y) {
        (Some(x), Some(y)) => same(x.0, y.0) && same(x.1, y.1),
        (None, None) => true,
        _ => false,
    }
}

fn same_states(x: &[f64], y: &[f64]) -> bool {
    x.len() == y.len() && x.iter().zip(y).all(|(&x, &y)| same(x, y))
}

/// The power of a noise source is a small number: the two are compared by their ratio
fn same_noise(x: &[f64], y: &[f64]) -> bool {
    x.len() == y.len()
        && x.iter().zip(y).all(|(&x, &y)| (x - y).abs() <= 1e-9 * x.abs().max(y.abs()))
}

/// The flat module is what the test takes it for. The simulator reads the current of
/// the branch (a, b) at the value of the outer call, taken back to what the probe of
/// that call reads along its derivative by that value.
fn check_flat(desc: &'static OsdiDescriptor, case: &Case, what: &str) -> Result<()> {
    assert_eq!(desc.num_states, case.states, "{what}: states");
    // the derivative of the probe of the outer call by the voltage of the branch (a, b)
    let sign = (case.probes)(&Step { va: 1.0, vc: 0.0, limiting: false, init: false })[0];
    for run in &RUNS {
        let mut states = [0.0; 2];
        let seen = evaluate(desc, run)?;
        for (i, (step, seen)) in steps(run).iter().zip(&seen).enumerate() {
            let what = format!("{what}, run {run:?}, evaluation {i}");
            let probe = (case.probes)(step)[0];
            let (vl, limited) = if step.limiting {
                (case.limit)(step, &mut states)
            } else {
                // every call stores what its probe reads
                states = (case.probes)(step);
                (probe, false)
            };
            let (current, by_value, by_voltage) = (case.current)(vl, step.va);
            let residual = current - by_value * (vl - probe);
            let slope = sign * by_value + by_voltage;
            assert_eq!(seen.limited, limited, "{what}: limited");
            // the nodes a and b are the first two of every module
            let (resist, react) = seen.residual[0];
            assert!(
                same(resist, residual) && react == 0.0,
                "{what}: the residual of a is ({resist}, {react}), not {residual}"
            );
            for (lo, expected) in [(0, slope), (1, -slope)] {
                let (resist, react) = seen.jacobian[lo]
                    .unwrap_or_else(|| panic!("{what}: no entry of the Jacobian (0, {lo})"));
                assert!(
                    same(resist, expected) && react == 0.0,
                    "{what}: the entry (0, {lo}) of the Jacobian is ({resist}, {react}), not \
                     {expected}"
                );
            }
            let mut stored = states[..case.states as usize].to_vec();
            stored.sort_by(f64::total_cmp);
            assert!(
                same_states(&seen.states, &stored),
                "{what}: the stored states are {:?}, not {stored:?}",
                seen.states
            );
        }
    }
    Ok(())
}

/// The nested module gives a simulator what the flat one gives it, and stores what the
/// flat one stores. Everything that differs is collected, and returned as a text: what
/// is stored in the evaluation without limiting decides what the iterations behind it
/// read.
fn check_nested(
    nested: &'static OsdiDescriptor,
    flat: &'static OsdiDescriptor,
    what: &str,
) -> Result<Option<String>> {
    const KINDS: [&str; 8] = [
        "stored states",
        "tasks",
        "limited",
        "residual",
        "Jacobian",
        "SPICE rhs",
        "SPICE Jacobian",
        "noise",
    ];
    assert_eq!(nested.num_states, flat.num_states, "{what}: states");
    let mut differences: Vec<(usize, String)> = Vec::new();
    for (r, run) in RUNS.iter().enumerate() {
        let nested = evaluate(nested, run)?;
        let flat = evaluate(flat, run)?;
        for (i, (nested, flat)) in nested.iter().zip(&flat).enumerate() {
            let at = format!("run {r}, evaluation {i}");
            if !same_states(&nested.states, &flat.states) {
                let (n, f) = (&nested.states, &flat.states);
                differences.push((0, format!("{at}: the stored states are {n:?}, flat {f:?}")));
            }
            if nested.shouts != flat.shouts {
                let (n, f) = (nested.shouts, flat.shouts);
                differences.push((1, format!("{at}: the task has run {n} times, flat {f}")));
            }
            if nested.limited != flat.limited {
                let (n, f) = (nested.limited, flat.limited);
                differences.push((2, format!("{at}: limited is {n}, flat {f}")));
            }
            assert_eq!(nested.residual.len(), flat.residual.len(), "{what}, {at}: nodes");
            for (node, (n, f)) in nested.residual.iter().zip(&flat.residual).enumerate() {
                if !(same(n.0, f.0) && same(n.1, f.1)) {
                    let text = format!("{at}: the residual of node {node} is {n:?}, flat {f:?}");
                    differences.push((3, text));
                }
            }
            for (entry, (n, f)) in nested.jacobian.iter().zip(&flat.jacobian).enumerate() {
                if !same_entry(*n, *f) {
                    let text =
                        format!("{at}: the entry {entry} of the Jacobian is {n:?}, flat {f:?}");
                    differences.push((4, text));
                }
            }
            for (node, (n, f)) in nested.spice_rhs.iter().zip(&flat.spice_rhs).enumerate() {
                if !same(*n, *f) {
                    let text = format!("{at}: the SPICE rhs of node {node} is {n}, flat {f}");
                    differences.push((5, text));
                }
            }
            for (entry, (n, f)) in
                nested.spice_jacobian.iter().zip(&flat.spice_jacobian).enumerate()
            {
                let alike = match (n, f) {
                    (Some(n), Some(f)) => same(*n, *f),
                    (None, None) => true,
                    _ => false,
                };
                if !alike {
                    differences
                        .push((6, format!("{at}: the SPICE entry {entry} is {n:?}, flat {f:?}")));
                }
            }
            if !same_noise(&nested.noise, &flat.noise) {
                let (n, f) = (&nested.noise, &flat.noise);
                differences.push((7, format!("{at}: the noise is {n:?}, flat {f:?}")));
            }
        }
    }
    if differences.is_empty() {
        return Ok(None);
    }
    // how many of each kind, and the first two of each
    let mut report = String::new();
    for (kind, name) in KINDS.iter().enumerate() {
        let of_kind: Vec<&String> =
            differences.iter().filter(|(k, _)| *k == kind).map(|(_, text)| text).collect();
        if of_kind.is_empty() {
            continue;
        }
        report.push_str(&format!("\n  {name}: {}", of_kind.len()));
        for text in of_kind.iter().take(2) {
            report.push_str(&format!("\n    {text}"));
        }
    }
    let places = differences.len();
    Ok(Some(format!("{what}: the nested module is not the flat one in {places} places{report}")))
}

fn module_of(libs: &'static [OsdiDescriptor], name: &str) -> &'static OsdiDescriptor {
    libs.iter()
        // SAFETY: the name of a loaded descriptor is a C string of the library
        .find(|desc| unsafe { osdi_str(desc.name) } == name)
        .unwrap_or_else(|| panic!("no module '{name}'"))
}

/// Compiles `src` as the file `name` of the folder of temporary files
fn load(name: &str, src: &str, compact: bool) -> Result<&'static [OsdiDescriptor]> {
    let file = Utf8PathBuf::try_from(std::env::temp_dir())?.join(name);
    std::fs::write(&file, src)?;
    Ok(compile_and_load_modules(&file, compact))
}

/// Compiles the flat modules of a test and checks them; with `nested` it compiles the
/// nested ones too and compares the two. Each with `-s` and without.
fn compare(name: &str, cases: &[Case], nested: bool) -> Result<()> {
    let wrong = differences(name, cases, nested)?;
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    Ok(())
}

/// What [`compare`] finds: the modules that are not what their flat form is, each with
/// what differs
fn differences(name: &str, cases: &[Case], nested: bool) -> Result<Vec<String>> {
    let mut wrong = Vec::new();
    // as the other tests of `$limit`
    if stdx::IS_CI && cfg!(windows) {
        return Ok(wrong);
    }
    for compact in [true, false] {
        let mode = if compact { "without -s" } else { "with -s" };
        let flat_file = format!("openvaf_nested_limit_{name}_flat.va");
        let flat_libs = load(&flat_file, &source(cases, false), compact)?;
        assert_eq!(flat_libs.len(), cases.len(), "{name} {mode}: flat modules");
        for case in cases {
            let what = format!("flat {} {mode}", case.module);
            check_flat(module_of(flat_libs, case.module), case, &what)?;
        }
        if !nested {
            continue;
        }
        let nested_file = format!("openvaf_nested_limit_{name}.va");
        let nested_libs = load(&nested_file, &source(cases, true), compact)?;
        assert_eq!(nested_libs.len(), cases.len(), "{name} {mode}: nested modules");
        for case in cases {
            let what = format!("{} {mode}", case.module);
            let (nested, flat) =
                (module_of(nested_libs, case.module), module_of(flat_libs, case.module));
            wrong.extend(check_nested(nested, flat, &what)?);
        }
    }
    Ok(wrong)
}

/// The inner call limits the same branch as the outer one: the two share a state
pub fn nested_same_probe() -> Result<()> {
    compare("same_probe", &SAME_PROBE, true)
}

/// The inner call limits another branch, with a state of its own
pub fn nested_other_probe() -> Result<()> {
    compare("other_probe", &OTHER_PROBE, true)
}

/// Both calls with a function of the module, and one of each kind
pub fn nested_in_user_function() -> Result<()> {
    compare("user_function", &USER_FUNCTION, true)
}

/// `$discontinuity(-1)` in the function of the outer call, behind the inner call, sets
/// `EVAL_RET_FLAG_LIM`; behind the outer call it does not
pub fn discontinuity_behind_the_inner_call() -> Result<()> {
    compare("behind", &BEHIND, true)
}

/// A call in an argument of a call in an argument of a call
pub fn three_deep() -> Result<()> {
    compare("three_deep", &THREE_DEEP, true)
}

/// Two arguments of one call are calls
pub fn two_in_one_call() -> Result<()> {
    compare("two_in_one_call", &TWO_IN_ONE_CALL, true)
}

/// The outer call names a function of the module and the inner call limits another
/// branch: what the inner call stores in an evaluation without limiting, and what the
/// iterations behind that evaluation give
pub fn other_branch() -> Result<()> {
    compare("other_branch", &OTHER_BRANCH, true)
}

/// A task in an argument that holds a call of `$limit` runs in every evaluation, as with
/// the call in a statement of its own
pub fn task_in_argument() -> Result<()> {
    compare("task", &TASK, true)
}

/// A guard: one of the two calls reads the branch the other way round
pub fn reversed_probe() -> Result<()> {
    compare("reversed", &REVERSED, true)
}

/// A guard: the inner call limits the flow of a branch
pub fn flow_probe() -> Result<()> {
    compare("flow", &FLOW, true)
}

/// A guard: the outer call limits the flow of a branch
pub fn flow_outside() -> Result<()> {
    compare("flow_outside", &FLOW_OUTSIDE, true)
}

/// The inner call stands two calls deep in the argument of a function of the module
pub fn two_calls_deep() -> Result<()> {
    compare("two_calls_deep", &TWO_CALLS_DEEP, true)
}

/// Four arguments, the second and the fourth of them calls: each at its own place
pub fn four_arguments() -> Result<()> {
    compare("four_arguments", &FOUR_ARGUMENTS, true)
}

/// Writes its first argument to its second
const BUMP: &str = r#"    analog function real bump;
        input v;
        output o;
        real v, o;
        begin
            o = v;
            bump = 0.0;
        end
    endfunction
"#;

/// The call of `$limit` that the modules of [`Dropped`] have in an argument of a function
/// of the language
const DROPPED_CALL: &str = r#"$limit(V(c, d), "pnjlim", 0.05, 0.6)"#;

/// When a function of the language leaves an argument out
#[derive(Clone, Copy, PartialEq)]
enum Left {
    /// without `-s`; with `-s` the argument is evaluated
    Compact,
    /// with `-s` and without
    Always,
    /// never: the argument is evaluated with `-s` and without
    Never,
}

/// A module whose outer call names the function `cap_sum` of the module. One of the two
/// arguments for it holds a function of the language with a call of `$limit` among the
/// arguments of that function, where the `@` stands.
struct Dropped {
    module: &'static str,
    args: [&'static str; 2],
    /// when the function of the language leaves the argument with the call out
    left: Left,
}

/// What stands for the `@` of a [`Dropped`], and where
#[derive(Clone, Copy, PartialEq)]
enum Form {
    /// the call of `$limit`
    With,
    /// a constant
    Without,
    /// the call; the argument of the outer call that holds it is a statement in front of
    /// the outer call
    Before,
    /// the call is a statement in front of the outer call, and its value stands for it
    Flat,
}

fn dropped_source(modules: &[Dropped], form: Form) -> String {
    let mut src = String::from("`include \"disciplines.vams\"\n");
    for Dropped { module, args, .. } in modules {
        let held = usize::from(args[1].contains('@'));
        let inner = match form {
            Form::Without => "0.3",
            Form::Flat => "x",
            Form::With | Form::Before => DROPPED_CALL,
        };
        let mut args = args.map(|arg| arg.replace('@', inner));
        let mut before = String::new();
        if form == Form::Before {
            before = format!("        t = {};\n", args[held]);
            args[held] = String::from("t");
        } else if form == Form::Flat {
            before = format!("        x = {DROPPED_CALL};\n");
        }
        src.push_str(&format!(
            "module {module}(a, b, c, d, e, g);\n    inout a, b, c, d, e, g;\n    electrical a, b, \
             c, d, e, g;\n{SHOUT}{BUMP}{CAP_SUM}    real vl, t, x, k;\n    analog begin\n        k = \
             1.0;\n{before}        vl = $limit(V(a, b), cap_sum, {}, {});\n        I(a, b) <+ vl * \
             vl;\n        I(c, d) <+ 2.0 * V(c, d);\n        I(e, g) <+ 1e-3 * V(e, g) + 1e-4 * \
             k;\n    end\nendmodule\n",
            args[0], args[1]
        ));
    }
    src
}

/// The modules of `modules` that are not what they have to be, each with what differs,
/// with `-s` and without.
///
/// Where the function of the language leaves the argument with the call of `$limit` out,
/// the call is never run: the module has the one state of the outer call, and a simulator
/// reads of it what it reads of the same module without the call, in every evaluation.
/// (In the texts that say what differs, "flat" is that module.)
///
/// Where the argument is evaluated, the call is run: the module has a state for it, and
/// the argument of the outer call that holds it is computed in front, as a whole, as in a
/// statement in front of the outer call. With `flat` the call alone in a statement in
/// front gives the same.
fn dropped_differences(name: &str, modules: &[Dropped], flat: &[&str]) -> Result<Vec<String>> {
    let mut wrong = Vec::new();
    if stdx::IS_CI && cfg!(windows) {
        return Ok(wrong);
    }
    for compact in [true, false] {
        let mode = if compact { "without -s" } else { "with -s" };
        let load_form = |form: Form, tag: &str| {
            let file = format!("openvaf_nested_limit_{name}_{tag}.va");
            load(&file, &dropped_source(modules, form), compact)
        };
        let with = load_form(Form::With, "with")?;
        let without = load_form(Form::Without, "without")?;
        let before = load_form(Form::Before, "before")?;
        let alone = if flat.is_empty() { None } else { Some(load_form(Form::Flat, "flat")?) };
        for case in modules {
            let module = case.module;
            let left = case.left == Left::Always || case.left == Left::Compact && compact;
            let with = module_of(with, module);
            let states = if left { 1 } else { 2 };
            if with.num_states != states {
                let found = with.num_states;
                wrong.push(format!("{module} {mode}: {found} states, not {states}"));
                continue;
            }
            let (other, what) = if left {
                (without, format!("{module} {mode}, against the module without the call"))
            } else {
                (before, format!("{module} {mode}, against the argument in a statement"))
            };
            wrong.extend(check_nested(with, module_of(other, module), &what)?);
            if let (false, true, Some(alone)) = (left, flat.contains(&module), alone) {
                let what = format!("{module} {mode}, against the call in a statement");
                wrong.extend(check_nested(with, module_of(alone, module), &what)?);
            }
        }
    }
    Ok(wrong)
}

/// The call of `$limit` stands in the delay or in a transition time of a `transition`, or
/// in a rate of a `slew`. Without `-s` these are their first argument: the call is never
/// run, and such a module compiled before a call of `$limit` could stand in an argument
/// of `$limit`. What stands beside the call in that argument of the outer call, a task or
/// a `ddt`, runs only while the simulator limits, as it did then.
const DROPPED_BY_TRANSITION: [Dropped; 9] = [
    Dropped { module: "by_delay", args: ["transition(V(c, d), @)", "0.5"], left: Left::Compact },
    Dropped { module: "by_rate", args: ["slew(V(c, d), @)", "0.5"], left: Left::Compact },
    Dropped {
        module: "by_delay_task",
        args: ["transition(shout(V(c, d)), @)", "0.5"],
        left: Left::Compact,
    },
    Dropped {
        module: "by_delay_ddt",
        args: ["transition(ddt(V(c, d)), @)", "0.5"],
        left: Left::Compact,
    },
    Dropped {
        module: "by_delay_sum",
        args: ["transition(0.3, @) + 1e-9 * ddt(V(e, g))", "0.1"],
        left: Left::Compact,
    },
    Dropped {
        module: "by_rise",
        args: ["transition(shout(V(c, d)), 1e-9, @)", "0.5"],
        left: Left::Compact,
    },
    Dropped {
        module: "by_fall",
        args: ["0.5", "transition(ddt(V(c, d)), 1e-9, 1e-9, @)"],
        left: Left::Compact,
    },
    Dropped {
        module: "by_rate_task",
        args: ["slew(shout(V(c, d)), @)", "0.5"],
        left: Left::Compact,
    },
    Dropped {
        module: "by_falling_rate",
        args: ["0.5", "slew(ddt(V(c, d)), 1.0, @)"],
        left: Left::Compact,
    },
];

/// A call of `$limit` in an argument that `transition` or `slew` leaves out without `-s`
/// is never run: the module is the same module without that call, in every evaluation.
/// With `-s` it is run, and the argument of the outer call that holds it is computed in
/// front.
pub fn dropped_call() -> Result<()> {
    let wrong = dropped_differences("dropped", &DROPPED_BY_TRANSITION, &["by_delay", "by_rate"])?;
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    Ok(())
}

/// A function in an argument of the outer call writes a variable through an output
/// argument: in the argument beside the one with the call of `$limit`, which reads the
/// variable, and in that argument itself, where the module reads the variable behind the
/// outer call.
const DROPPED_AND_WRITTEN: [Dropped; 2] = [
    Dropped {
        module: "write_beside",
        args: ["bump(V(e, g), k)", "k + transition(0.3, @)"],
        left: Left::Compact,
    },
    Dropped {
        module: "write_inside",
        args: ["transition(bump(V(e, g), k) + 0.3, @)", "0.5"],
        left: Left::Compact,
    },
];

/// Where the call of `$limit` is left out, the arguments of the outer call are computed
/// in their order and only while the simulator limits, as before: a variable that one of
/// them writes has its value for the next one, and is written only then
pub fn dropped_call_beside_output() -> Result<()> {
    let wrong = dropped_differences("dropped_output", &DROPPED_AND_WRITTEN, &[])?;
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    Ok(())
}

/// The other functions of the language that leave an argument out: `last_crossing`
/// without `-s`; in every mode `idtmod` its tolerance, and a random function with a type
/// string its seed and what its mean does not need. The last five have the call in an
/// argument that these functions evaluate.
const DROPPED_BY_OTHERS: [Dropped; 19] = [
    Dropped {
        module: "by_crossing",
        args: ["last_crossing(@) + ddt(V(c, d))", "0.5"],
        left: Left::Compact,
    },
    Dropped {
        module: "by_direction",
        args: ["last_crossing(V(c, d), $rtoi(@)) + shout(V(c, d))", "0.5"],
        left: Left::Compact,
    },
    Dropped {
        module: "by_tolerance",
        args: ["idtmod(V(c, d), 0.0, 1.0, 0.0, @) + shout(V(c, d))", "0.5"],
        left: Left::Always,
    },
    Dropped {
        module: "by_arandom",
        args: ["$arandom($rtoi(@), \"global\") + shout(V(c, d))", "0.5"],
        left: Left::Always,
    },
    Dropped {
        module: "by_uniform_seed",
        args: ["$rdist_uniform($rtoi(@), V(c, d), 1.0, \"instance\") + ddt(V(e, g))", "0.5"],
        left: Left::Always,
    },
    Dropped {
        module: "by_normal_seed",
        args: ["$rdist_normal($rtoi(@), V(c, d), 1.0, \"global\") + shout(V(c, d))", "0.5"],
        left: Left::Always,
    },
    Dropped {
        module: "by_normal_deviation",
        args: ["0.5", "$rdist_normal(1, V(c, d), @, \"global\") + ddt(V(c, d))"],
        left: Left::Always,
    },
    Dropped {
        module: "by_exponential_seed",
        args: ["$rdist_exponential($rtoi(@), V(c, d), \"global\") + shout(V(c, d))", "0.5"],
        left: Left::Always,
    },
    Dropped {
        module: "by_poisson_seed",
        args: ["$rdist_poisson($rtoi(@), V(c, d), \"global\") + shout(V(c, d))", "0.5"],
        left: Left::Always,
    },
    Dropped {
        module: "by_chi_square_seed",
        args: ["$rdist_chi_square($rtoi(@), V(c, d), \"global\") + shout(V(c, d))", "0.5"],
        left: Left::Always,
    },
    Dropped {
        module: "by_t_seed",
        args: ["$rdist_t($rtoi(@), 2.0, \"global\") + shout(V(c, d))", "0.5"],
        left: Left::Always,
    },
    Dropped {
        module: "by_t_freedom",
        args: ["$rdist_t(1, @, \"global\") + ddt(V(c, d))", "0.5"],
        left: Left::Always,
    },
    Dropped {
        module: "by_erlang_seed",
        args: ["$rdist_erlang($rtoi(@), 2.0, V(c, d), \"global\") + shout(V(c, d))", "0.5"],
        left: Left::Always,
    },
    Dropped {
        module: "by_erlang_k",
        args: ["$rdist_erlang(1, @, V(c, d), \"global\") + shout(V(c, d))", "0.5"],
        left: Left::Always,
    },
    Dropped {
        module: "in_integral",
        args: ["idtmod(V(c, d), @, 1.0, 0.0, 1e-6) + shout(V(c, d))", "0.5"],
        left: Left::Never,
    },
    Dropped {
        module: "in_normal_mean",
        args: ["$rdist_normal(1, @, 1.0, \"global\") + shout(V(c, d))", "0.5"],
        left: Left::Never,
    },
    Dropped {
        module: "in_uniform_end",
        args: ["$rdist_uniform(1, 0.1, @, \"global\") + shout(V(c, d))", "0.5"],
        left: Left::Never,
    },
    Dropped {
        module: "in_erlang_mean",
        args: ["0.5", "$rdist_erlang(1, 2.0, @, \"global\") + ddt(V(c, d))"],
        left: Left::Never,
    },
    Dropped {
        module: "in_exponential_mean",
        args: ["$rdist_exponential(1, @, \"global\") + shout(V(c, d))", "0.5"],
        left: Left::Never,
    },
];

/// Every other function of the language that leaves an argument out, in each mode: a
/// call of `$limit` there is never run, and one in an argument that the function
/// evaluates is
pub fn dropped_by_other_functions() -> Result<()> {
    let wrong = dropped_differences("dropped_others", &DROPPED_BY_OTHERS, &[])?;
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    Ok(())
}

/// A module of [`task_beside_argument`]. The argument that holds the inner call is a
/// `transition` with that call as its delay. Without `-s` a `transition` is its first
/// argument and the delay is not looked at, so the inner call is never run: such a module
/// compiled before a call of `$limit` could stand in an argument of `$limit`.
fn beside_shout_source(nested: bool) -> String {
    let block = if nested {
        r#"    real vl;
    analog begin
        vl = $limit(V(a, b), scaled_cap, transition(0.3, $limit(V(c, d), "pnjlim", 0.05, 0.6)),
            shout(V(c, d)));
        I(a, b) <+ vl * vl;
        I(c, d) <+ 2.0 * V(c, d);
    end
"#
    } else {
        r#"    real vl, t;
    analog begin
        t = transition(0.3, $limit(V(c, d), "pnjlim", 0.05, 0.6));
        vl = $limit(V(a, b), scaled_cap, t, shout(V(c, d)));
        I(a, b) <+ vl * vl;
        I(c, d) <+ 2.0 * V(c, d);
    end
"#
    };
    format!(
        "`include \"disciplines.vams\"\nmodule beside_shout(a, b, c, d);\n    inout a, b, c, d;\n\
         \x20   electrical a, b, c, d;\n{SHOUT}{SCALED_CAP}{block}endmodule\n"
    )
}

/// A task in an argument beside the one that holds the inner call runs only while the
/// simulator limits: once in each evaluation with limiting and never in one without, as
/// with the inner call in a statement of its own. That is also what the compiler made of
/// the module `beside_shout` without `-s` before, when it compiled no other of these.
pub fn task_beside_argument() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }
    let mut wrong = differences("beside_task", &BESIDE_TASK, true)?;
    for compact in [true, false] {
        let mode = if compact { "without -s" } else { "with -s" };
        let flat = load(
            "openvaf_nested_limit_beside_shout_flat.va",
            &beside_shout_source(false),
            compact,
        )?;
        let nested =
            load("openvaf_nested_limit_beside_shout.va", &beside_shout_source(true), compact)?;
        wrong.extend(check_nested(&nested[0], &flat[0], &format!("beside_shout {mode}"))?);
        // the nested modules again, by themselves
        let counted = load(
            "openvaf_nested_limit_beside_task_count.va",
            &source(&BESIDE_TASK, true),
            compact,
        )?;
        let mut modules: Vec<(&str, &'static OsdiDescriptor)> =
            BESIDE_TASK.iter().map(|case| (case.module, module_of(counted, case.module))).collect();
        modules.push(("beside_shout", &nested[0]));
        for (name, desc) in modules {
            for (r, run) in RUNS.iter().enumerate() {
                let seen = evaluate(desc, run)?;
                for (i, (step, seen)) in steps(run).iter().zip(&seen).enumerate() {
                    let (ran, expected) = (seen.shouts, usize::from(step.limiting));
                    if ran != expected {
                        wrong.push(format!(
                            "{name} {mode}, run {r}, evaluation {i}: the task beside the argument \
                             has run {ran} times, not {expected}"
                        ));
                    }
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    Ok(())
}

/// Not further than `0.05 + |s| + |t| / 2` from the last value
const FLIM2: &str = r#"    analog function real flim2;
        input vnew, vold, s, t;
        real vnew, vold, s, t, w;
        begin
            w = 0.05 + abs(s) + 0.5 * abs(t);
            flim2 = vnew;
            if (vnew - vold > w) begin
                flim2 = vold + w;
                $discontinuity(-1);
            end else if (vold - vnew > w) begin
                flim2 = vold - w;
                $discontinuity(-1);
            end
        end
    endfunction
"#;

/// The module of [`operator_beside_argument`]. The argument that holds the inner call is
/// a `transition` with that call as its delay, as in [`beside_shout_source`]; the argument
/// beside it holds a `ddt`, which has an equation of its own.
fn beside_ddt_source(nested: bool) -> String {
    let block = if nested {
        r#"    real x;
    analog begin
        x = $limit(V(a, b), flim2, transition(0.3, $limit(V(c, d), "pnjlim", vt, vcrit)),
            1e-9 * ddt(V(e, g)));
        I(a, b) <+ isat * (exp(x / vt) - 1.0) + ddt(1e-12 * x);
        I(c, d) <+ gl * V(c, d);
        I(e, g) <+ gl * V(e, g);
    end
"#
    } else {
        r#"    real x, t;
    analog begin
        t = transition(0.3, $limit(V(c, d), "pnjlim", vt, vcrit));
        x = $limit(V(a, b), flim2, t, 1e-9 * ddt(V(e, g)));
        I(a, b) <+ isat * (exp(x / vt) - 1.0) + ddt(1e-12 * x);
        I(c, d) <+ gl * V(c, d);
        I(e, g) <+ gl * V(e, g);
    end
"#
    };
    format!(
        "`include \"disciplines.vams\"\nmodule beside_ddt(a, b, c, d, e, g);\n    inout a, b, c, \
         d, e, g;\n    electrical a, b, c, d, e, g;\n    parameter real isat = 1e-12 from \
         (0:inf);\n    parameter real vt = 0.025 from (0:inf);\n    parameter real vcrit = \
         0.6;\n    parameter real gl = 1e-3;\n{FLIM2}{block}endmodule\n"
    )
}

/// What a simulator read of the nested module `beside_ddt` without `-s` before a call of
/// `$limit` could stand in an argument of `$limit` (the compiler made a library of it
/// then: see [`beside_shout_source`]): the reactive residual of the equation of the `ddt`
/// in each evaluation of each run. In the evaluation without limiting it is 0: the
/// argument with the `ddt` is computed only while the simulator limits.
const BASE_DDT_RESIDUAL: [[f64; 7]; 5] = [
    [0.75, 0.75, 0.15, 0.0, 0.72, 1.6, -0.9],
    [0.15, 0.15, 1.9, 0.0, 0.9, 0.7, 2.0],
    [1.9, 1.9, -0.6, 0.0, 0.6, 1.4, 0.7],
    [-0.6, -0.6, 0.75, 0.0, 0.45, 0.9, -1.5],
    [-0.55, -0.55, 0.65, 0.0, -0.62, -1.4, 0.8],
];

/// The same of the reactive entries of the Jacobian of that equation by the nodes e and
/// g, which are those of every run
const BASE_DDT_BY_E: [f64; 7] = [1.0, 1.0, 1.0, 0.0, 1.0, 1.0, 1.0];
const BASE_DDT_BY_G: [f64; 7] = [-1.0, -1.0, -1.0, 0.0, -1.0, -1.0, -1.0];

/// An analog operator in an argument beside the one that holds the inner call is computed
/// only while the simulator limits, as it was before: the nested module is the flat one,
/// and without `-s` the equation of the `ddt` is what the compiler made of it before
pub fn operator_beside_argument() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }
    let mut wrong = Vec::new();
    for compact in [true, false] {
        let mode = if compact { "without -s" } else { "with -s" };
        let flat =
            load("openvaf_nested_limit_beside_ddt_flat.va", &beside_ddt_source(false), compact)?;
        let nested = load("openvaf_nested_limit_beside_ddt.va", &beside_ddt_source(true), compact)?;
        wrong.extend(check_nested(&nested[0], &flat[0], &format!("beside_ddt {mode}"))?);
        if !compact {
            continue;
        }
        for (r, run) in RUNS.iter().enumerate() {
            for (i, seen) in evaluate(&nested[0], run)?.iter().enumerate() {
                let node = |name: &str| {
                    seen.nodes
                        .iter()
                        .position(|&node| node == name)
                        .unwrap_or_else(|| panic!("beside_ddt: no unknown '{name}'"))
                };
                let equation = node("implicit_equation_0");
                let entry = |lo: &str| {
                    seen.jacobian[equation * seen.nodes.len() + node(lo)].map(|entry| entry.1)
                };
                let read = [Some(seen.residual[equation].1), entry("e"), entry("g")];
                let base = [BASE_DDT_RESIDUAL[r][i], BASE_DDT_BY_E[i], BASE_DDT_BY_G[i]];
                if read != base.map(Some) {
                    wrong.push(format!(
                        "beside_ddt {mode}, run {r}, evaluation {i}: the reactive residual of \
                         the equation of the ddt and its reactive entries by e and g are \
                         {read:?}, not {base:?}"
                    ));
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    Ok(())
}

/// The module of [`noise_in_argument`]: the power of the white noise is a value that a
/// function of the module limits, with a call on another branch in its argument; that of
/// the flicker noise has a call on the same branch, read the other way round
fn noise_source(nested: bool) -> String {
    let block = if nested {
        r#"    analog begin
        I(a, b) <+ 1e-3 * V(a, b)
            + white_noise(1e-20 * abs($limit(V(a, b), half_and,
                $limit(V(c, d), "pnjlim", 0.05, 0.6))), "w")
            + flicker_noise(1e-18 * abs($limit(V(a, b), "pnjlim",
                $limit(V(b, a), "pnjlim", 0.05, 0.6), 0.3)), 1.0, "f");
        I(c, d) <+ 1e-4 * V(c, d);
    end
"#
    } else {
        r#"    real x1, x2;
    analog begin
        x1 = $limit(V(c, d), "pnjlim", 0.05, 0.6);
        x2 = $limit(V(b, a), "pnjlim", 0.05, 0.6);
        I(a, b) <+ 1e-3 * V(a, b)
            + white_noise(1e-20 * abs($limit(V(a, b), half_and, x1)), "w")
            + flicker_noise(1e-18 * abs($limit(V(a, b), "pnjlim", x2, 0.3)), 1.0, "f");
        I(c, d) <+ 1e-4 * V(c, d);
    end
"#
    };
    format!(
        "`include \"disciplines.vams\"\nmodule noisy(a, b, c, d);\n    inout a, b, c, d;\n    \
         electrical a, b, c, d;\n{HALF_AND}{block}endmodule\n"
    )
}

/// The power of the two noise sources of the module `noisy` in one evaluation
fn noise_power(step: &Step, states: &mut [f64; 2]) -> [f64; 2] {
    let (white, flicker) = if step.limiting {
        let (x1, _) = pnjlim(step.init, step.vc, states[1], 0.05, 0.6);
        let (white, _) = half_and(step.va, states[0], x1);
        let (x2, _) = pnjlim(step.init, -step.va, states[0], 0.05, 0.6);
        let (flicker, _) = pnjlim(step.init, step.va, states[0], x2, 0.3);
        // the last call on the branch (a, b) is that of the flicker noise
        *states = [flicker, x1];
        (white, flicker)
    } else {
        *states = [step.va, step.vc];
        (step.va, step.va)
    };
    [1e-20 * white.abs(), 1e-18 * flicker.abs() / FREQ]
}

/// The argument of a noise source holds a call of `$limit` with a call of `$limit` in its
/// argument: the power of the source is that of the calls in statements of their own,
/// also behind an evaluation without limiting
pub fn noise_in_argument() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }
    let mut wrong = Vec::new();
    for compact in [true, false] {
        let mode = if compact { "without -s" } else { "with -s" };
        let flat = &load("openvaf_nested_limit_noise_flat.va", &noise_source(false), compact)?[0];
        // SAFETY: the name of a noise source is a C string of the library
        let names: Vec<&str> =
            flat.noise().iter().map(|source| unsafe { osdi_str(source.name) }).collect();
        assert_eq!(names, ["w", "f"], "flat noisy {mode}: the noise sources");
        for run in &RUNS {
            let mut states = [0.0; 2];
            let seen = evaluate(flat, run)?;
            for (i, (step, seen)) in steps(run).iter().zip(&seen).enumerate() {
                let power = noise_power(step, &mut states);
                assert!(
                    same_noise(&seen.noise, &power),
                    "flat noisy {mode}, run {run:?}, evaluation {i}: the noise is {:?}, not \
                     {power:?}",
                    seen.noise
                );
            }
        }
        let nested = &load("openvaf_nested_limit_noise.va", &noise_source(true), compact)?[0];
        wrong.extend(check_nested(nested, flat, &format!("noisy {mode}"))?);
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    Ok(())
}

/// A guard: the arguments of a function of the module that hold no call of `$limit` with
/// a function are computed only while the simulator limits, as before. A task in such an
/// argument does not run in an evaluation without limiting. `$limit` with a probe alone
/// is that probe: it keeps no state, and compiled in such an argument before.
pub fn plain_arguments() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }
    let module = |name: &str, argument: &str| {
        format!(
            "module {name}(a, b);\n    inout a, b;\n    electrical a, b;\n{SHOUT}{CAP}    real \
             vl;\n    analog begin\n        vl = $limit(V(a, b), cap, shout({argument}));\n        \
             I(a, b) <+ vl * vl;\n    end\nendmodule\n"
        )
    };
    let src = format!(
        "`include \"disciplines.vams\"\n{}{}",
        module("plain_arguments", "V(a, b)"),
        module("probe_alone", "$limit(V(a, b))")
    );
    for compact in [true, false] {
        let mode = if compact { "without -s" } else { "with -s" };
        let libs = load("openvaf_nested_limit_plain_arguments.va", &src, compact)?;
        for name in ["plain_arguments", "probe_alone"] {
            let desc = module_of(libs, name);
            assert_eq!(desc.num_states, 1, "{name} {mode}: states");
            for run in &RUNS {
                let seen = evaluate(desc, run)?;
                for (i, (step, seen)) in steps(run).iter().zip(&seen).enumerate() {
                    assert_eq!(
                        seen.shouts,
                        usize::from(step.limiting),
                        "{name} {mode}, run {run:?}, evaluation {i}: how often the task of the \
                         argument has run"
                    );
                }
            }
        }
    }
    Ok(())
}

/// A guard: the flat modules of all tests alone, which compiled before as well, are what
/// this file computes
pub fn two_statements() -> Result<()> {
    compare("flat_same_probe", &SAME_PROBE, false)?;
    compare("flat_other_probe", &OTHER_PROBE, false)?;
    compare("flat_user_function", &USER_FUNCTION, false)?;
    compare("flat_behind", &BEHIND, false)?;
    compare("flat_three_deep", &THREE_DEEP, false)?;
    compare("flat_two_in_one_call", &TWO_IN_ONE_CALL, false)?;
    compare("flat_other_branch", &OTHER_BRANCH, false)?;
    compare("flat_task", &TASK, false)?;
    compare("flat_reversed", &REVERSED, false)?;
    compare("flat_flow", &FLOW, false)?;
    compare("flat_flow_outside", &FLOW_OUTSIDE, false)?;
    compare("flat_two_calls_deep", &TWO_CALLS_DEEP, false)?;
    compare("flat_beside_task", &BESIDE_TASK, false)?;
    compare("flat_four_arguments", &FOUR_ARGUMENTS, false)
}

/// A guard: the first argument of `$limit` is a probe of a branch, and a call of `$limit`
/// there is an error as before
pub fn first_argument() -> Result<()> {
    const SRC: &str = r#"`include "disciplines.vams"
module first(a, b);
    inout a, b;
    electrical a, b;
    analog begin
        I(a, b) <+ $limit($limit(V(a, b), "pnjlim", 1.0, 1.0), "pnjlim", 1.0, 1.0);
    end
endmodule
"#;
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }
    let root_file =
        Utf8PathBuf::try_from(std::env::temp_dir())?.join("openvaf_nested_limit_first.va");
    std::fs::write(&root_file, SRC)?;
    for compact in [true, false] {
        assert!(!compiles(&root_file, compact), "compiled (compact: {compact})");
    }
    Ok(())
}
