//! A potential of zero that a flow of zero opens again: `V(a, b) <+ 0; if (open) I(a, b) <+ 0;`.
//!
//! "contributing a flow to a branch which already has a value retained for the potential
//! results in the potential being discarded and the branch being converted to a flow
//! source." (Verilog-AMS 2023, 5.6.1.3) A flow of zero is the standard's own statement of an
//! open switch (`if (closed) V(p,n) <+ 0; else I(p,n) <+ 0;` in the same section), and
//! behind a potential of zero it is that as well: the branch is open where the statement
//! is reached, whether its condition is one of parameters or depends on the solution.
//!
//! Any other flow behind a potential of zero whose statement is reached at the set-up of the
//! instance is nothing, as before: the two nets are one node there, and models are written
//! for that (see `port_flow`, "A potential of zero and a flow on one branch").
//!
//! A potential of zero whose statement is not known to be reached at the set-up (it is under
//! a condition that depends on the solution, or on a variable that is kept from one
//! evaluation to the next, as a variable that an event statement assigns is with `-s`) is
//! the same: no simulator makes one node of the two nets, the branch is a source of 0 V
//! where the statement is reached, and a flow behind it is nothing but a flow of zero. The
//! BSIM4 of `integration_tests` has its choices from `@(initial_step)`, and the noise of its
//! series resistances behind `V(d, di) <+ 0.0;`. (Its statement stands at the top of the
//! analog block and computes from the parameters: those choices are known at the set-up,
//! see `initial_step`. The modules here have the statement under a condition, where it
//! runs at its event only.)
//!
//! Each module is compared with the module that says the same with `if` and `else`, in the
//! circuit of `port_flow`: the potentials of the terminals at the operating point and the
//! density of the noise at each terminal, with r1 at zero and above, with one device and
//! with three in parallel, with `-s` and without.

use camino::Utf8PathBuf;
use mini_harness::Result;

use crate::compile_and_load_modules;
use crate::load::{osdi_str, OsdiDescriptor};
use crate::port_flow::{against_twin, text, Compared};

struct Pair {
    what: &'static str,
    stmts: &'static str,
    /// the same with `if` and `else`
    plain: &'static str,
    /// the ports whose flow is in an equation of both
    exact: &'static [&'static str],
}

/// The rest of each module: the net n1 with a conductance with noise to b and one to c,
/// and a conductance from a to c. The potentials of zero are from a port to a net of the
/// module, between two such nets, or from one to the reference node: pairs that the
/// simulator of the tests makes one node, as every simulator does (two terminals are no
/// such pair for it).
const REST: &str = "I(n1, b) <+ V(n1, b) / 2.0 + white_noise(1e-18, \"w\"); \
                    I(n1, c) <+ V(n1, c) / 8.0; I(a, c) <+ V(a, c) / 4.0;";
/// With the flow into a in an equation: a potential of zero from a to b stays a branch
const REST_READ: &str = "I(b, c) <+ V(b, c) / 2.0 + white_noise(1e-18, \"w\"); \
                         I(a, c) <+ 0.5 * I(<a>) + V(a, c) / 4.0;";

const PAIRS: &[Pair] = &[
    Pair {
        what: "a flow of zero under a parameter",
        stmts: "V(a, n1) <+ 0.0; if (r1 > 0.0) I(a, n1) <+ 0.0;",
        plain: "if (r1 > 0.0) I(a, n1) <+ 0.0; else V(a, n1) <+ 0.0;",
        exact: &[],
    },
    // V(a, c) is between 0 and 2 in this circuit: open with r1 at 0, closed with r1 at 2
    Pair {
        what: "a flow of zero under a condition that depends on the solution",
        stmts: "V(a, n1) <+ 0.0; if (V(a, c) > r1) I(a, n1) <+ 0.0;",
        plain: "if (V(a, c) > r1) I(a, n1) <+ 0.0; else V(a, n1) <+ 0.0;",
        exact: &[],
    },
    Pair {
        what: "a potential of zero behind the flow of zero",
        stmts: "if (r1 > 0.0) I(a, n1) <+ 0.0; V(a, n1) <+ 0.0;",
        plain: "V(a, n1) <+ 0.0;",
        exact: &[],
    },
    Pair {
        what: "a potential of zero under a parameter behind the flow of zero",
        stmts: "V(a, n1) <+ 0.0; I(a, n1) <+ 0.0; if (r1 > 0.0) V(a, n1) <+ 0.0;",
        plain: "if (r1 > 0.0) V(a, n1) <+ 0.0; else I(a, n1) <+ 0.0;",
        exact: &[],
    },
    Pair {
        what: "between two nets of the module",
        stmts: "V(n1, n2) <+ 0.0; if (r1 > 0.0) I(n1, n2) <+ 0.0; \
                I(a, n2) <+ V(a, n2) / 2.0; I(n2) <+ V(n2) / 8.0;",
        plain: "if (r1 > 0.0) I(n1, n2) <+ 0.0; else V(n1, n2) <+ 0.0; \
                I(a, n2) <+ V(a, n2) / 2.0; I(n2) <+ V(n2) / 8.0;",
        exact: &[],
    },
    Pair {
        what: "from a net of the module to the reference node, under a condition that depends \
               on the solution",
        stmts: "V(n2) <+ 0.0; if (V(a, c) > r1) I(n2) <+ 0.0; I(a, n2) <+ V(a, n2) / 2.0;",
        plain: "if (V(a, c) > r1) I(n2) <+ 0.0; else V(n2) <+ 0.0; I(a, n2) <+ V(a, n2) / 2.0;",
        exact: &[],
    },
    Pair {
        what: "a branch that is declared",
        stmts: "V(br) <+ 0.0; if (r1 > 0.0) I(br) <+ 0.0;",
        plain: "if (r1 > 0.0) I(br) <+ 0.0; else V(br) <+ 0.0;",
        exact: &[],
    },
    // Noise behind the switch: nothing where the switch is closed, the flow of the branch
    // where it is open
    Pair {
        what: "noise behind the flow of zero under a parameter",
        stmts: "V(a, n1) <+ 0.0; if (r1 > 0.0) I(a, n1) <+ 0.0; \
                I(a, n1) <+ white_noise(1e-18, \"rs\");",
        plain: "if (r1 > 0.0) I(a, n1) <+ white_noise(1e-18, \"rs\"); else V(a, n1) <+ 0.0;",
        exact: &[],
    },
    Pair {
        what: "noise behind the flow of zero under a condition that depends on the solution",
        stmts: "V(a, n1) <+ 0.0; if (V(a, c) > r1) I(a, n1) <+ 0.0; \
                I(a, n1) <+ V(a, n1) / 8.0 + white_noise(1e-18, \"rs\");",
        plain: "if (V(a, c) > r1) I(a, n1) <+ V(a, n1) / 8.0 + white_noise(1e-18, \"rs\"); \
                else V(a, n1) <+ 0.0;",
        exact: &[],
    },
    // A flow that is not zero does not open it: the two nets are one node, as before
    Pair {
        what: "a flow that is not zero under a parameter",
        stmts: "V(a, n1) <+ 0.0; if (r1 > 0.0) I(a, n1) <+ V(a, n1) / 8.0;",
        plain: "V(a, n1) <+ 0.0;",
        exact: &[],
    },
    Pair {
        what: "a flow that is not zero under a condition that depends on the solution",
        stmts: "V(a, n1) <+ 0.0; if (V(a, c) > r1) I(a, n1) <+ V(a, n1) / 8.0;",
        plain: "V(a, n1) <+ 0.0;",
        exact: &[],
    },
];

/// The same switches where the flow into a port is read, and the potential of zero stays a
/// branch
const PAIRS_READ: &[Pair] = &[
    Pair {
        what: "a flow of zero under a parameter, with the flow into the port read",
        stmts: "V(a, b) <+ 0.0; if (r1 > 0.0) I(a, b) <+ 0.0;",
        plain: "if (r1 > 0.0) I(a, b) <+ 0.0; else V(a, b) <+ 0.0;",
        exact: &["a"],
    },
    Pair {
        what: "a flow of zero under a condition that depends on the solution, with the flow \
               into the port read",
        stmts: "V(a, b) <+ 0.0; if (V(a, c) > r1) I(a, b) <+ 0.0;",
        plain: "if (V(a, c) > r1) I(a, b) <+ 0.0; else V(a, b) <+ 0.0;",
        exact: &["a"],
    },
    Pair {
        what: "noise behind the flow of zero under a condition that depends on the solution, \
               with the flow into the port read",
        stmts: "V(a, b) <+ 0.0; if (V(a, c) > r1) I(a, b) <+ 0.0; \
                I(a, b) <+ V(a, b) / 8.0 + white_noise(1e-18, \"rs\");",
        plain: "if (V(a, c) > r1) I(a, b) <+ V(a, b) / 8.0 + white_noise(1e-18, \"rs\"); \
                else V(a, b) <+ 0.0;",
        exact: &["a"],
    },
    Pair {
        what: "a flow that is not zero under a parameter, with the flow into the port read",
        stmts: "V(a, b) <+ 0.0; if (r1 > 0.0) I(a, b) <+ V(a, b) / 8.0;",
        plain: "V(a, b) <+ 0.0;",
        exact: &["a"],
    },
];

/// A potential of zero that is not known at the set-up, and flows behind it. `s` is a
/// variable of an `@(initial_step)` under a condition: what a parameter gives without
/// `-s`, and a variable that is kept with `-s` (at the top of the analog block such a
/// statement gives a value of the set-up, see `initial_step`).
const LATER: &[Pair] = &[
    Pair {
        what: "noise behind a potential of zero under a variable that is kept",
        stmts: "if (1) @(initial_step) s = r1 > 0.0; \
                if (s) I(a, n1) <+ V(a, n1) / r1; else V(a, n1) <+ 0.0; \
                I(a, n1) <+ white_noise(1e-18, \"rs\");",
        plain: "if (r1 > 0.0) I(a, n1) <+ V(a, n1) / r1 + white_noise(1e-18, \"rs\"); \
                else V(a, n1) <+ 0.0;",
        exact: &[],
    },
    // as the BSIM4 has it
    Pair {
        what: "noise in the other direction behind a potential of zero under a variable that \
               is kept",
        stmts: "if (1) @(initial_step) s = r1 > 0.0; \
                if (s) I(a, n1) <+ V(a, n1) / r1; else V(a, n1) <+ 0.0; \
                I(n1, a) <+ white_noise(1e-18, \"rs\");",
        plain: "if (r1 > 0.0) I(a, n1) <+ V(a, n1) / r1 + white_noise(1e-18, \"rs\"); \
                else V(a, n1) <+ 0.0;",
        exact: &[],
    },
    Pair {
        what: "a conductance and a capacitance behind a potential of zero under a variable \
               that is kept",
        stmts: "if (1) @(initial_step) s = r1 > 0.0; \
                if (s) I(a, n1) <+ V(a, n1) / r1; else V(a, n1) <+ 0.0; \
                I(a, n1) <+ V(a, n1) / 8.0 + ddt(2.0 * V(a, n1));",
        plain: "if (r1 > 0.0) I(a, n1) <+ V(a, n1) / r1 + V(a, n1) / 8.0 + ddt(2.0 * V(a, n1)); \
                else V(a, n1) <+ 0.0;",
        exact: &[],
    },
    Pair {
        what: "a potential of zero without `else` under a variable that is kept",
        stmts: "if (1) @(initial_step) s = r1 > 0.0; if (!s) V(a, n1) <+ 0.0; \
                I(a, n1) <+ V(a, n1) / 8.0 + white_noise(1e-18, \"rs\");",
        plain: "if (r1 > 0.0) I(a, n1) <+ V(a, n1) / 8.0 + white_noise(1e-18, \"rs\"); \
                else V(a, n1) <+ 0.0;",
        exact: &[],
    },
    // V(a, c) is between 0 and 2 in this circuit: closed with r1 at 0
    Pair {
        what: "flows behind a potential of zero under a condition that depends on the solution",
        stmts: "if (V(a, c) > r1) V(a, n1) <+ 0.0; else I(a, n1) <+ V(a, n1) / 2.0; \
                I(a, n1) <+ V(a, n1) / 8.0 + white_noise(1e-18, \"rs\");",
        plain: "if (V(a, c) > r1) V(a, n1) <+ 0.0; \
                else I(a, n1) <+ V(a, n1) / 2.0 + V(a, n1) / 8.0 + white_noise(1e-18, \"rs\");",
        exact: &[],
    },
    Pair {
        what: "between two nets of the module, under a variable that is kept",
        stmts: "if (1) @(initial_step) s = r1 > 0.0; \
                if (s) I(n1, n2) <+ V(n1, n2) / r1; else V(n1, n2) <+ 0.0; \
                I(n2, n1) <+ white_noise(1e-18, \"rs\"); \
                I(a, n2) <+ V(a, n2) / 2.0; I(n2) <+ V(n2) / 8.0;",
        plain: "if (r1 > 0.0) I(n1, n2) <+ V(n1, n2) / r1 + white_noise(1e-18, \"rs\"); \
                else V(n1, n2) <+ 0.0; \
                I(a, n2) <+ V(a, n2) / 2.0; I(n2) <+ V(n2) / 8.0;",
        exact: &[],
    },
    Pair {
        what: "from a net of the module to the reference node, under a variable that is kept",
        stmts:
            "if (1) @(initial_step) s = r1 > 0.0; if (s) I(n2) <+ V(n2) / r1; else V(n2) <+ 0.0; \
                I(n2) <+ white_noise(1e-18, \"rs\"); I(a, n2) <+ V(a, n2) / 2.0;",
        plain: "if (r1 > 0.0) I(n2) <+ V(n2) / r1 + white_noise(1e-18, \"rs\"); \
                else V(n2) <+ 0.0; I(a, n2) <+ V(a, n2) / 2.0;",
        exact: &[],
    },
    Pair {
        what: "a branch that is declared, under a variable that is kept",
        stmts:
            "if (1) @(initial_step) s = r1 > 0.0; if (s) I(br) <+ V(br) / r1; else V(br) <+ 0.0; \
                I(br) <+ white_noise(1e-18, \"rs\");",
        plain: "if (r1 > 0.0) I(br) <+ V(br) / r1 + white_noise(1e-18, \"rs\"); \
                else V(br) <+ 0.0;",
        exact: &[],
    },
    // a flow of zero opens it, as everywhere
    Pair {
        what: "a flow of zero and noise behind a potential of zero, each under a variable that \
               is kept",
        stmts: "if (1) @(initial_step) begin s = r1 > 0.0; t = r1 > 1.0; end \
                if (!s) V(a, n1) <+ 0.0; if (t) I(a, n1) <+ 0.0; \
                I(a, n1) <+ white_noise(1e-18, \"rs\");",
        plain: "if (r1 > 0.0) I(a, n1) <+ white_noise(1e-18, \"rs\"); else V(a, n1) <+ 0.0;",
        exact: &[],
    },
];

/// The same where the flow into a port is read
const LATER_READ: &[Pair] = &[
    Pair {
        what: "noise behind a potential of zero under a variable that is kept, with the flow \
               into the port read",
        stmts: "if (1) @(initial_step) s = r1 > 0.0; \
                if (s) I(a, b) <+ V(a, b) / r1; else V(a, b) <+ 0.0; \
                I(b, a) <+ white_noise(1e-18, \"rs\");",
        plain: "if (r1 > 0.0) I(a, b) <+ V(a, b) / r1 + white_noise(1e-18, \"rs\"); \
                else V(a, b) <+ 0.0;",
        exact: &["a"],
    },
    Pair {
        what: "flows behind a potential of zero under a condition that depends on the \
               solution, with the flow into the port read",
        stmts: "if (V(a, c) > r1) V(a, b) <+ 0.0; else I(a, b) <+ V(a, b) / 2.0; \
                I(a, b) <+ V(a, b) / 8.0 + white_noise(1e-18, \"rs\");",
        plain: "if (V(a, c) > r1) V(a, b) <+ 0.0; \
                else I(a, b) <+ V(a, b) / 2.0 + V(a, b) / 8.0 + white_noise(1e-18, \"rs\");",
        exact: &["a"],
    },
];

pub fn opens() -> Result<()> {
    against_plain("opens", &[(false, PAIRS), (true, PAIRS_READ)])
}

pub fn later() -> Result<()> {
    against_plain("later", &[(false, LATER), (true, LATER_READ)])
}

fn against_plain(tag: &str, sets: &[(bool, &[Pair])]) -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    let mut differences: Vec<String> = Vec::new();
    let mut by_pair: Vec<(&str, usize)> = Vec::new();
    for &(read, pairs) in sets {
        let rest = if read { REST_READ } else { REST };
        for (k, pair) in pairs.iter().enumerate() {
            let before = differences.len();
            for compact in [true, false] {
                let tmp_dir = Utf8PathBuf::try_from(std::env::temp_dir())?;
                let descriptor = |kind: &str, stmts: &str| -> Result<&'static OsdiDescriptor> {
                    let root_file = tmp_dir
                        .join(format!("openvaf_switch_{tag}_{kind}_{read}_{compact}_{k}.va"));
                    std::fs::write(
                        &root_file,
                        text("branch (a, n1) br; integer s, t;", &format!("{stmts} {rest}")),
                    )?;
                    let libs = compile_and_load_modules(&root_file, compact);
                    Ok(libs.iter().find(|desc| unsafe { osdi_str(desc.name) } == "pf").unwrap())
                };
                let module = descriptor("module", pair.stmts)?;
                let reference = descriptor("plain", pair.plain)?;
                // a potential of zero under a variable that is kept is not known at the
                // set-up: the twin, which has the parameter, has a pair of nodes for it
                // (not where the flow into the port is read: there it stays a branch in the
                // twin as well)
                if !compact && !read && pair.stmts.contains("@(initial_step)") {
                    assert!(
                        module.collapsible().len() < reference.collapsible().len(),
                        "{}: {}: with -s the module has {} pairs of nodes for the set-up and \
                         its twin {}",
                        pair.what,
                        pair.stmts,
                        module.collapsible().len(),
                        reference.collapsible().len()
                    );
                }
                for r1 in [0.0, 2.0] {
                    for mfactor in [1.0, 3.0] {
                        let at = format!(
                            "compact={compact} r1={r1} $mfactor={mfactor} {}: {}",
                            pair.what, pair.stmts
                        );
                        match against_twin(module, reference, (r1, 0.0, mfactor), pair.exact, &at)?
                        {
                            Compared::Done { differences: wrong, .. } => differences.extend(wrong),
                            Compared::NoOperatingPoint => differences
                                .push(format!("{at}: the circuit has no operating point")),
                        }
                    }
                }
            }
            if differences.len() > before {
                by_pair.push((pair.what, differences.len() - before));
            }
        }
    }
    assert!(
        differences.is_empty(),
        "{} differences ({}), the first of them:\n{}",
        differences.len(),
        by_pair
            .iter()
            .map(|(what, count)| format!("{count} of \"{what}\""))
            .collect::<Vec<_>>()
            .join(", "),
        differences[..differences.len().min(12)].join("\n")
    );
    Ok(())
}
