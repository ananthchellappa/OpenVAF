//! What a statement of `@(initial_step)` gives a variable from the parameters alone is known
//! at the set-up of the instance, with `-s` as without.
//!
//! "initial_step and final_step generate global events on the first and the last point in
//! an analysis respectively." and "If no analysis list is specified, the initial_step global
//! event is active during the solution of the first point (or initial DC analysis) of every
//! analysis." (Verilog-AMS 2023, 5.10.2)
//!
//! Compact models compute what depends on the parameters and the temperature in such a
//! statement, among it the switches that decide which nets are one node
//! (`if (rbodymod == 0) V(b, bi) <+ 0;`). Without `-s` the statement runs in every
//! evaluation, and what it computes from the parameters is known at the set-up. With `-s`
//! it ran at the event only: its variables were kept from one evaluation to the next, none
//! of them was known at the set-up, and each such potential of zero was a branch with a
//! flow of its own (BSIM4 in ngspice: 16 unknowns inside an instance in place of 2).
//!
//! A variable has the value that the statement gives it in every evaluation if
//! - the statement stands at the top of the analog block (it is reached in every
//!   evaluation) and has no analysis list,
//! - the value depends on nothing but what the set-up knows (parameters, the temperature
//!   ...), and
//! - nothing else assigns the variable: no other statement in front of it or behind it, and
//!   no other event.
//!
//! Then the value at the event and the value that was kept from it are the same in every
//! evaluation that follows the first point of an analysis, and the compiler computes it at
//! the set-up. The system tasks of the statement (`$strobe` ...) still run at the event
//! only, and every other variable of the statement changes at the event only, as before.
//!
//! Each case below is a module whose variable `m` decides whether `a` and `b` are one node
//! and whose variable `x` is the conductance at `c`. With `-s` the nodes, the pairs of
//! nodes that the simulator can make one node of and the entries of the matrix are those
//! without `-s` where `m` is known at the set-up, and there is no such pair where it is not
//! ([`structure`]). The values of `x` are those of the standard in a run of two analyses
//! ([`values`]). The system tasks of the statement run at its event and there only
//! ([`tasks`]).

use camino::Utf8PathBuf;
use mini_harness::Result;

use crate::compile_and_load_modules;
use crate::load::{
    osdi_str, record_log, take_log, EvalFlags, EvalRetFlags, OsdiDescriptor, OsdiNodePair,
};

struct Case {
    what: &'static str,
    /// the statements in front of the contributions
    stmts: &'static str,
    /// whether `m` is known at the set-up with `-s`
    m_at_setup: bool,
    /// `x` in each evaluation of [`SCRIPT`] with `-s`
    x: [f64; 7],
    /// whether `x` is that of the module without `-s` in every evaluation
    x_as_compact: bool,
}

/// The evaluations of each case: the flags, the potential of `d`, and whether the
/// evaluation is accepted. One before any analysis, then an analysis of three points with a
/// last point, one evaluation more, and a second analysis.
const SCRIPT: [(Step, f64, bool); 7] = [
    (Step::None, 1.0, false),
    (Step::Initial, 1.0, true),
    (Step::None, 3.0, true),
    (Step::Final, 3.0, true),
    (Step::None, 3.0, true),
    (Step::Initial, 3.0, true),
    (Step::None, 3.0, true),
];

#[derive(Clone, Copy)]
enum Step {
    None,
    Initial,
    Final,
}

const CASES: &[Case] = &[
    Case {
        what: "from a parameter",
        stmts: "@(initial_step) begin m = sel; x = 3.0 * p; end",
        m_at_setup: true,
        x: [6.0; 7],
        x_as_compact: true,
    },
    Case {
        what: "from the temperature",
        stmts: "@(initial_step) begin m = sel; x = $temperature / 100.0; end",
        m_at_setup: true,
        x: [3.0; 7],
        x_as_compact: true,
    },
    Case {
        what: "in a block with a name and a variable of its own",
        stmts: "@(initial_step) begin : setup real half; half = p / 2.0; m = sel; \
                x = half + 4.0; end",
        m_at_setup: true,
        x: [5.0; 7],
        x_as_compact: true,
    },
    Case {
        what: "through conditions, a case statement and a loop",
        stmts: "@(initial_step) begin \
                    if (p > 1.0) t = 2.0; else t = 7.0; \
                    case (sel) 0: m = 0; 1: m = 1; default: m = 2; endcase \
                    x = 0.0; \
                    for (i = 0; i < 3; i = i + 1) x = x + t * i; \
                end",
        m_at_setup: true,
        x: [6.0; 7],
        x_as_compact: true,
    },
    Case {
        what: "through an analog function with an output argument",
        stmts: "@(initial_step) begin m = sel; y = twice(p, x); x = x + y; end",
        m_at_setup: true,
        x: [6.0; 7],
        x_as_compact: true,
    },
    Case {
        what: "with system tasks in the statement",
        stmts: "@(initial_step) begin m = sel; x = p; \
                if (p < 0.0) begin $strobe(\"p is %g\", p); $finish(0); end \
                $discontinuity(0); end",
        m_at_setup: true,
        x: [2.0; 7],
        x_as_compact: true,
    },
    // the statement is lowered once more for its system tasks, at the event: the values of
    // the loop are those of every evaluation all the same
    Case {
        what: "through a loop, with a system task in the statement",
        stmts: "@(initial_step) begin m = 0; for (i = 0; i < sel; i = i + 1) m = m + 1; \
                x = 0.0; for (i = 0; i < 4; i = i + 1) x = x + p; \
                $strobe(\"m is %d\", m); end",
        m_at_setup: true,
        x: [8.0; 7],
        x_as_compact: true,
    },
    Case {
        what: "with a message and $finish",
        stmts: "@(initial_step) begin m = sel; x = p; $strobe(\"the statement of istep ran\"); \
                $finish(0); end",
        m_at_setup: true,
        x: [2.0; 7],
        x_as_compact: true,
    },
    Case {
        what: "two statements, the second from the first",
        stmts: "@(initial_step) y = p; @(initial_step) begin m = sel; x = 2.0 * y; end",
        m_at_setup: true,
        x: [4.0; 7],
        x_as_compact: true,
    },
    Case {
        what: "a variable of the statement that is assigned again behind it",
        stmts: "@(initial_step) begin t = 2.0 * p; x = t + 1.0; m = sel; end t = V(d);",
        m_at_setup: true,
        x: [5.0; 7],
        x_as_compact: true,
    },
    // the value in front of the statement is the one that was kept
    Case {
        what: "read in front of the statement",
        stmts: "x = 2.0 * y; @(initial_step) begin m = sel; y = p; end",
        m_at_setup: true,
        x: [0.0, 0.0, 4.0, 4.0, 4.0, 4.0, 4.0],
        x_as_compact: false,
    },
    // x is counted up in every evaluation and starts again at each analysis
    Case {
        what: "assigned again by a statement behind it",
        stmts: "@(initial_step) begin m = sel; x = 0.0; end x = x + 1.0;",
        m_at_setup: true,
        x: [1.0, 1.0, 2.0, 3.0, 4.0, 1.0, 2.0],
        x_as_compact: false,
    },
    Case {
        what: "a count of the analyses",
        stmts: "@(initial_step) begin n = n + 1; m = sel; end x = n;",
        m_at_setup: true,
        x: [0.0, 1.0, 1.0, 1.0, 1.0, 2.0, 2.0],
        x_as_compact: false,
    },
    Case {
        what: "a potential sampled at the first point",
        stmts: "@(initial_step) begin x = V(d) + 1.0; m = sel; end",
        m_at_setup: true,
        x: [0.0, 2.0, 2.0, 2.0, 2.0, 4.0, 4.0],
        x_as_compact: false,
    },
    Case {
        what: "another event assigns the variable too",
        stmts: "@(initial_step) begin m = sel; x = 1.0; end @(final_step) x = 5.0;",
        m_at_setup: true,
        x: [0.0, 1.0, 1.0, 5.0, 5.0, 1.0, 1.0],
        x_as_compact: false,
    },
    Case {
        what: "two statements for one variable",
        stmts: "@(initial_step) begin m = sel; x = 1.0; end @(initial_step) x = x + p;",
        m_at_setup: true,
        x: [0.0, 3.0, 3.0, 3.0, 3.0, 3.0, 3.0],
        x_as_compact: false,
    },
    // y is 10 from the last point of the first analysis to the second analysis: x is not
    // twice that
    Case {
        what: "from a variable that another event assigns too",
        stmts: "@(initial_step) y = p; @(initial_step) begin x = 2.0 * y; m = sel; end \
                @(final_step) y = 10.0;",
        m_at_setup: true,
        x: [0.0, 4.0, 4.0, 4.0, 4.0, 4.0, 4.0],
        x_as_compact: false,
    },
    Case {
        what: "from a variable that is assigned in front of the statement",
        stmts: "y = V(d); @(initial_step) begin x = 2.0 * y; m = sel; end",
        m_at_setup: true,
        x: [0.0, 2.0, 2.0, 2.0, 2.0, 6.0, 6.0],
        x_as_compact: false,
    },
    // m is 1 only once the first analysis began: not known at the set-up
    Case {
        what: "assigned under a condition in the statement",
        stmts: "@(initial_step) begin if (p > 1.0) m = 1; x = p; end",
        m_at_setup: false,
        x: [2.0; 7],
        x_as_compact: true,
    },
    Case {
        what: "from its own value",
        stmts: "@(initial_step) begin m = m + sel; x = x + p; end",
        m_at_setup: false,
        x: [0.0, 2.0, 2.0, 2.0, 2.0, 4.0, 4.0],
        x_as_compact: false,
    },
    Case {
        what: "the statement under a condition",
        stmts: "if (sel == 0) begin @(initial_step) begin m = sel; x = p; end end",
        m_at_setup: false,
        x: [0.0, 2.0, 2.0, 2.0, 2.0, 2.0, 2.0],
        x_as_compact: false,
    },
    Case {
        what: "the statement in a loop",
        stmts: "for (i = 0; i < 2; i = i + 1) @(initial_step) begin m = sel; x = p + i; end",
        m_at_setup: false,
        x: [0.0, 3.0, 3.0, 3.0, 3.0, 3.0, 3.0],
        x_as_compact: false,
    },
    // the analysis of the script has no name: the statement never runs
    Case {
        what: "with an analysis list",
        stmts: "@(initial_step(\"dc\")) begin m = sel; x = p; end",
        m_at_setup: false,
        x: [0.0; 7],
        x_as_compact: false,
    },
    Case {
        what: "in a list with another event",
        stmts: "@(initial_step or final_step) begin m = sel; x = p; end",
        m_at_setup: false,
        x: [0.0, 2.0, 2.0, 2.0, 2.0, 2.0, 2.0],
        x_as_compact: false,
    },
    Case {
        what: "a statement that bounds the time step",
        stmts: "@(initial_step) begin m = sel; x = p; $bound_step(1e-3); end",
        m_at_setup: false,
        x: [0.0, 2.0, 2.0, 2.0, 2.0, 2.0, 2.0],
        x_as_compact: false,
    },
    Case {
        what: "a statement with the statement of another event in it",
        stmts: "@(initial_step) begin m = sel; x = p; @(final_step) y = 1.0; end",
        m_at_setup: false,
        x: [0.0, 2.0, 2.0, 2.0, 2.0, 2.0, 2.0],
        x_as_compact: false,
    },
    Case {
        what: "a statement that triggers a named event",
        stmts: "@(initial_step) begin m = sel; x = p; -> ev; end @(ev) y = 1.0;",
        m_at_setup: false,
        x: [0.0, 2.0, 2.0, 2.0, 2.0, 2.0, 2.0],
        x_as_compact: false,
    },
    // compiled with -s only: there is no such random number without it
    Case {
        what: "a statement with a random number",
        stmts: "@(initial_step) begin m = sel; x = p; i = $random(n); end",
        m_at_setup: false,
        x: [0.0, 2.0, 2.0, 2.0, 2.0, 2.0, 2.0],
        x_as_compact: false,
    },
    Case {
        what: "final_step",
        stmts: "@(final_step) begin m = sel; x = p; end",
        m_at_setup: false,
        x: [0.0, 0.0, 0.0, 2.0, 2.0, 2.0, 2.0],
        x_as_compact: false,
    },
];

fn text(stmts: &str) -> String {
    format!(
        r#"`include "disciplines.vams"
module istep(a, b, c, d);
    inout a, b, c, d;
    electrical a, b, c, d;
    parameter real p = 2.0;
    parameter integer sel = 0;
    real x, y, t;
    integer m, n, i;
    event ev;

    analog function real twice;
        input v;
        output o;
        real v, o;
        begin
            o = 2.0 * v;
            twice = v;
        end
    endfunction

    analog begin
        {stmts}
        if (m == 0)
            V(a, b) <+ 0.0;
        else
            I(a, b) <+ V(a, b) / 4.0;
        I(c) <+ x * V(c);
        I(d) <+ V(d) / 8.0;
    end
endmodule
"#
    )
}

fn descriptor(compact: bool, k: usize) -> Result<&'static OsdiDescriptor> {
    let tmp_dir = Utf8PathBuf::try_from(std::env::temp_dir())?;
    let root_file = tmp_dir.join(format!("openvaf_initial_step_{compact}_{k}.va"));
    std::fs::write(&root_file, text(CASES[k].stmts))?;
    let libs = compile_and_load_modules(&root_file, compact);
    assert_eq!(libs.len(), 1);
    Ok(&libs[0])
}

/// The names of the nodes, the pairs and the entries of the matrix of a descriptor
fn nodes_pairs_entries(desc: &OsdiDescriptor) -> (Vec<&'static str>, Vec<String>, Vec<String>) {
    let names: Vec<&str> = desc.nodes().iter().map(|node| unsafe { osdi_str(node.name) }).collect();
    let name = |node: u32| if node == u32::MAX { "gnd" } else { names[node as usize] };
    let mut pairs: Vec<String> = desc
        .collapsible()
        .iter()
        .map(|&OsdiNodePair { node_1, node_2 }| format!("({}, {})", name(node_1), name(node_2)))
        .collect();
    pairs.sort_unstable();
    let mut entries: Vec<String> = desc
        .matrix_entries()
        .iter()
        .map(|entry| format!("({}, {})", name(entry.nodes.node_1), name(entry.nodes.node_2)))
        .collect();
    entries.sort_unstable();
    (names, pairs, entries)
}

/// With `-s` the module has the nodes, pairs and entries that it has without where `m` is
/// known at the set-up, and `a` and `b` are no pair where it is not
pub fn structure() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    let mut differences: Vec<String> = Vec::new();
    for (k, case) in CASES.iter().enumerate() {
        let full = nodes_pairs_entries(descriptor(false, k)?);
        if case.m_at_setup {
            let mut compact = nodes_pairs_entries(descriptor(true, k)?);
            assert_eq!(compact.1, ["(a, b)"], "without -s, {}: {}", case.what, case.stmts);
            // where x is another one without -s, the entries of c are not compared (an x
            // of 0 there is no entry)
            let mut full = full;
            if !case.x_as_compact {
                for entries in [&mut full.2, &mut compact.2] {
                    entries.retain(|entry| !entry.starts_with("(c, "));
                }
            }
            if full != compact {
                differences.push(format!(
                    "{}: {}: with -s the nodes, pairs and entries are\n    {full:?}\n  and \
                     without\n    {compact:?}",
                    case.what, case.stmts
                ));
            }
        } else if !full.1.is_empty() {
            differences.push(format!(
                "{}: {}: with -s the pairs are {:?}, and m is not known at the set-up",
                case.what, case.stmts, full.1
            ));
        }
    }
    assert!(
        differences.is_empty(),
        "{} differences:\n{}",
        differences.len(),
        differences.join("\n")
    );
    Ok(())
}

/// `x` in each evaluation of the script
fn run(desc: &'static OsdiDescriptor, temperatures: [f64; 2]) -> Result<[f64; 7]> {
    let model = desc.new_model();
    model.process_params()?;
    let mut instance = model.new_instance();
    let mut sim = instance.mock_simulation(&model, desc.num_terminals, temperatures[0])?;
    let mut found = [0.0; 7];
    for (at, (step, v_d, accept)) in SCRIPT.into_iter().enumerate() {
        // the second analysis is at the second temperature: a set-up, then the first point
        if at == 5 && temperatures[1] != temperatures[0] {
            instance.process_params(&model, desc.num_terminals, temperatures[1])?;
        }
        let flags = match step {
            Step::None => EvalFlags::empty(),
            Step::Initial => EvalFlags::INITIAL_STEP,
            Step::Final => EvalFlags::FINAL_STEP,
        };
        sim.clear();
        sim.set_voltage("d", v_d);
        instance.eval(&model, &mut sim, flags);
        instance.load_dae(&model, &mut sim);
        // no entry where x is the constant 0
        found[at] = sim.read_jacobian_entry("c", "c").map_or(0.0, |entry| entry.0);
        if accept {
            instance.accept(&model, at as f64, 1.0);
        }
    }
    Ok(found)
}

/// The values of `x` with `-s`, and against the module without `-s`
pub fn values() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    let mut differences: Vec<String> = Vec::new();
    for (k, case) in CASES.iter().enumerate() {
        let full = run(descriptor(false, k)?, [300.0; 2])?;
        if full != case.x {
            differences.push(format!(
                "{}: {}: with -s x is {full:?}, expected {:?}",
                case.what, case.stmts, case.x
            ));
        }
        if case.x_as_compact {
            let compact = run(descriptor(true, k)?, [300.0; 2])?;
            if full != compact {
                differences.push(format!(
                    "{}: {}: with -s x is {full:?} and without {compact:?}",
                    case.what, case.stmts
                ));
            }
        }
    }
    assert!(
        differences.is_empty(),
        "{} differences:\n{}",
        differences.len(),
        differences.join("\n")
    );
    Ok(())
}

/// With `-s` the system tasks of a statement of the set-up run at its event and there
/// only, also where the set-up knows every variable that the statement assigns. (Without
/// `-s` a system task whose arguments the set-up knows runs at the set-up.)
pub fn tasks() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    let k = CASES.iter().position(|case| case.what == "with a message and $finish").unwrap();
    let desc = descriptor(false, k)?;
    let model = desc.new_model();
    model.process_params()?;
    let mut instance = model.new_instance();
    let mut sim = instance.mock_simulation(&model, desc.num_terminals, 300.0)?;
    for (at, (step, v_d, accept)) in SCRIPT.into_iter().enumerate() {
        let flags = match step {
            Step::None => EvalFlags::empty(),
            Step::Initial => EvalFlags::INITIAL_STEP,
            Step::Final => EvalFlags::FINAL_STEP,
        };
        sim.clear();
        sim.set_voltage("d", v_d);
        record_log();
        let ret = instance.eval(&model, &mut sim, flags);
        let said = take_log()
            .iter()
            .filter(|logged| logged.msg.contains("the statement of istep ran"))
            .count();
        let runs = matches!(step, Step::Initial);
        assert_eq!(
            ret.contains(EvalRetFlags::EVAL_RET_FLAG_FINISH),
            runs,
            "evaluation {at}: $finish"
        );
        assert_eq!(said, usize::from(runs), "evaluation {at}: the message");
        if accept {
            instance.accept(&model, at as f64, 1.0);
        }
    }
    Ok(())
}

/// A value of the set-up follows the set-up: a second analysis at another temperature has
/// the value of that temperature from its first point on, and so has a point of an analysis
/// whose temperature changes without a first point (a sweep of the temperature), where a
/// statement that ran at the event alone would keep the value of the first point.
pub fn follows_setup() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    let k = CASES.iter().position(|case| case.what == "from the temperature").unwrap();
    for compact in [true, false] {
        let desc = descriptor(compact, k)?;
        let found = run(desc, [300.0, 400.0])?;
        assert_eq!(found, [3.0, 3.0, 3.0, 3.0, 3.0, 4.0, 4.0], "compact={compact}");

        // a new set-up between two points of one analysis
        let model = desc.new_model();
        model.process_params()?;
        let mut instance = model.new_instance();
        let mut sim = instance.mock_simulation(&model, desc.num_terminals, 300.0)?;
        let mut eval = |instance: &crate::load::OsdiInstance, flags: EvalFlags| {
            sim.clear();
            instance.eval(&model, &mut sim, flags);
            instance.load_dae(&model, &mut sim);
            instance.accept(&model, 0.0, 0.0);
            sim.read_jacobian("c", "c").0
        };
        assert_eq!(eval(&instance, EvalFlags::INITIAL_STEP), 3.0, "compact={compact}");
        instance.process_params(&model, desc.num_terminals, 350.0)?;
        assert_eq!(eval(&instance, EvalFlags::empty()), 3.5, "compact={compact}");
    }
    Ok(())
}
