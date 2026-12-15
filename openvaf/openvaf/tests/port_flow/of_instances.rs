//! The flow into a port of an instance: `I(<p>)` in a module that another module has an
//! instance of.
//!
//! "The port access function accesses the flow into a port of a module." (Verilog-AMS 2023,
//! 5.4.3) For an instance that is what its branches take from the net that the port is
//! connected to. The instances of a module are flattened into it, where those branches
//! stand at that net beside the others of the module: so the port of an instance whose flow
//! is read is a net of the instance, a branch with a potential of zero ties it to the net
//! that it is connected to, and the flow into the port is the flow of that branch.
//!
//! Each case is `pf(a, b, c)` with instances, in the circuit of the tests of the flow into
//! a port, against a twin that is written without instances: the statements of each
//! instance with a source of 0 V in front of each port whose flow is read (its potential
//! is a parameter, so that it is a source with a flow whatever the compiler does with a
//! potential of zero), and the flow of that source in the place of the flow into the port.
//! Compared: the potentials of the terminals at the operating point and the density of the
//! noise at each terminal at three frequencies, with `-s` and without, with one device and
//! with three in parallel.

use camino::Utf8PathBuf;
use mini_harness::Result;

use super::{against_twin, module, twin_of, Compared};
use crate::compile_and_load_modules;
use crate::load::{osdi_str, OsdiDescriptor};

/// The modules that the cases have instances of
const LEAVES: &str = r#"
// a conductance, a capacitance and noise from p to n; into o half of the flow into p
module sense(p, n, o);
    inout p, n, o;
    electrical p, n, o;
    parameter real g = 0.5;
    analog begin
        I(p, n) <+ g * V(p, n) + white_noise(1e-18, "rs") + ddt(1e-3 * V(p, n));
        I(o) <+ 0.5 * I(<p>);
    end
endmodule

// the same by the flow that leaves through n, which is what enters at p
module sense_n(p, n, o);
    inout p, n, o;
    electrical p, n, o;
    analog begin
        I(p, n) <+ 0.5 * V(p, n) + white_noise(1e-18, "rs") + ddt(1e-3 * V(p, n));
        I(o) <+ -0.5 * I(<n>);
    end
endmodule

// the same with branches that are declared for the port, under two names
module sense_b(p, n, o);
    inout p, n, o;
    electrical p, n, o;
    branch (<p>) pb, pc;
    analog begin
        I(p, n) <+ 0.5 * V(p, n) + white_noise(1e-18, "rs") + ddt(1e-3 * V(p, n));
        I(o) <+ 0.25 * I(pb) + 0.25 * I(pc);
    end
endmodule

// a potential between o and n of twice the flow into p
module sense_v(p, n, o);
    inout p, n, o;
    electrical p, n, o;
    analog begin
        I(p, n) <+ 0.5 * V(p, n) + white_noise(1e-18, "rs");
        V(o, n) <+ 2.0 * I(<p>);
    end
endmodule

// a port q that nothing is connected to: no flow enters there
module sense_q(p, n, o, q);
    inout p, n, o, q;
    electrical p, n, o, q;
    branch (<q>) qb;
    analog begin
        I(p, n) <+ 0.5 * V(p, n) + white_noise(1e-18, "rs");
        I(q, n) <+ 4.0 * V(q, n);
        I(o) <+ 0.5 * I(<p>) + 3.0 * I(<q>) + 5.0 * I(qb);
    end
endmodule

// an instance of sense behind a conductance; into o a quarter of the flow into its own n
module mid(p, n, o);
    inout p, n, o;
    electrical p, n, o;
    electrical m;
    sense x(p, m, o);
    analog begin
        I(m, n) <+ V(m, n) / 3.0 + white_noise(2e-18, "rm");
        I(o) <+ 0.25 * I(<n>);
    end
endmodule

// the port p of this module and the port p of its instance are both read
module chain(p, n, o);
    inout p, n, o;
    electrical p, n, o;
    sense x(p, n, o);
    analog begin
        I(p, n) <+ V(p, n) / 8.0;
        I(o) <+ 0.125 * I(<p>);
    end
endmodule

// its port q is the port p of an instance of sense
module outer(p, n, o, q);
    inout p, n, o, q;
    electrical p, n, o, q;
    sense x(q, n, o);
    analog I(p, n) <+ V(p, n) / 2.0;
endmodule

// a thermal port: into o a quarter of the heat that enters at t
module heat(t, o);
    inout t, o;
    thermal t;
    electrical o;
    analog begin
        Pwr(t) <+ Temp(t) / 2.0 + white_noise(1e-18, "rt");
        I(o) <+ 0.25 * Pwr(<t>);
    end
endmodule
"#;

struct Case {
    what: &'static str,
    /// the instances of `pf`, and its other declarations
    decls: &'static str,
    stmts: &'static str,
    /// the twin: declarations and statements without instances
    twin_decls: &'static str,
    twin_stmts: &'static str,
    /// the ports of `pf` itself whose flow it reads
    reads: &'static [&'static str],
    /// the unknowns of an instance of `pf`, in the order of their names
    unknowns: &'static [&'static str],
}

/// One instance of `sense` between `p` and `n` with its output at `o`, in a twin: `x` is
/// the net behind the source of 0 V in front of its port p
#[rustfmt::skip]
macro_rules! sense_twin {
    ($p:literal, $n:literal, $o:literal, $x:literal, $g:literal) => {
        concat!(
            "V(", $p, ", ", $x, ") <+ zero; ",
            "I(", $x, ", ", $n, ") <+ ", $g, " * V(", $x, ", ", $n, ") + white_noise(1e-18, \"rs\") \
             + ddt(1e-3 * V(", $x, ", ", $n, ")); ",
            "I(", $o, ") <+ 0.5 * I(", $p, ", ", $x, "); "
        )
    };
}

const CASES: &[Case] = &[
    Case {
        what: "one instance between two ports",
        decls: "sense x1(a, b, c);",
        stmts: "",
        twin_decls: "electrical x;",
        twin_stmts: sense_twin!("a", "b", "c", "x", "0.5"),
        reads: &[],
        unknowns: &["a", "b", "c", "flow(x1__flow__p)", "x1__p"],
    },
    Case {
        what: "two instances of one module in series, one with a parameter",
        decls: "sense x1(a, n1, c); sense #(.g(2.0)) x2(n1, b, c);",
        stmts: "",
        twin_decls: "electrical x, y;",
        twin_stmts: concat!(
            sense_twin!("a", "n1", "c", "x", "0.5"),
            sense_twin!("n1", "b", "c", "y", "2.0")
        ),
        reads: &[],
        unknowns: &["a", "b", "c", "flow(x1__flow__p)", "flow(x2__flow__p)", "n1", "x1__p", "x2__p"],
    },
    Case {
        what: "a port at a net of the module, the other at the reference node",
        decls: "electrical gnd; ground gnd; sense x1(n1, gnd, c);",
        stmts: "I(a, n1) <+ V(a, n1) / 2.0; I(b) <+ V(b) / 4.0;",
        twin_decls: "electrical x;",
        twin_stmts: concat!(
            "I(a, n1) <+ V(a, n1) / 2.0; I(b) <+ V(b) / 4.0; ",
            "V(n1, x) <+ zero; I(x) <+ 0.5 * V(x) + white_noise(1e-18, \"rs\") + ddt(1e-3 * V(x)); ",
            "I(c) <+ 0.5 * I(n1, x);"
        ),
        reads: &[],
        unknowns: &["a", "b", "c", "flow(x1__flow__p)", "n1", "x1__p"],
    },
    Case {
        what: "the flow that leaves through the other port",
        decls: "sense_n x1(a, b, c);",
        stmts: "",
        twin_decls: "electrical x;",
        twin_stmts: "V(b, x) <+ zero; \
                     I(a, x) <+ 0.5 * V(a, x) + white_noise(1e-18, \"rs\") + ddt(1e-3 * V(a, x)); \
                     I(c) <+ -0.5 * I(b, x);",
        reads: &[],
        unknowns: &["a", "b", "c", "flow(x1__flow__n)", "x1__n"],
    },
    Case {
        what: "branches that are declared for the port, under two names",
        decls: "sense_b x1(a, b, c);",
        stmts: "",
        twin_decls: "electrical x;",
        twin_stmts: sense_twin!("a", "b", "c", "x", "0.5"),
        reads: &[],
        unknowns: &["a", "b", "c", "flow(x1__flow__p)", "x1__p"],
    },
    Case {
        what: "the flow into the port in a potential",
        decls: "sense_v x1(a, b, n1);",
        stmts: "I(n1, c) <+ V(n1, c) / 2.0;",
        twin_decls: "electrical x;",
        twin_stmts: "I(n1, c) <+ V(n1, c) / 2.0; V(a, x) <+ zero; \
                     I(x, b) <+ 0.5 * V(x, b) + white_noise(1e-18, \"rs\"); \
                     V(n1, b) <+ 2.0 * I(a, x);",
        reads: &[],
        unknowns: &["a", "b", "c", "flow(n1,b)", "flow(x1__flow__p)", "n1", "x1__p"],
    },
    Case {
        what: "a port that is left open: no flow enters there",
        decls: "sense_q x1(a, b, c);",
        stmts: "",
        twin_decls: "electrical x, q;",
        twin_stmts: "V(a, x) <+ zero; I(x, b) <+ 0.5 * V(x, b) + white_noise(1e-18, \"rs\"); \
                     I(q, b) <+ 4.0 * V(q, b); I(c) <+ 0.5 * I(a, x);",
        reads: &[],
        unknowns: &["a", "b", "c", "flow(x1__flow__p)", "x1__open__q", "x1__p"],
    },
    Case {
        what: "an instance in an instance, each with a port that is read",
        decls: "mid y1(a, b, c);",
        stmts: "",
        twin_decls: "electrical x, m, yn;",
        twin_stmts: concat!(
            sense_twin!("a", "m", "c", "x", "0.5"),
            "V(b, yn) <+ zero; I(m, yn) <+ V(m, yn) / 3.0 + white_noise(2e-18, \"rm\"); ",
            "I(c) <+ 0.25 * I(b, yn);"
        ),
        reads: &[],
        unknowns: &["a", "b", "c", "flow(y1__flow__n)", "flow(y1__x__flow__p)", "y1__m", "y1__n", "y1__x__p"],
    },
    Case {
        what: "a port that is read, connected to a port of an instance that is read",
        decls: "chain y1(a, b, c);",
        stmts: "",
        twin_decls: "electrical x, yp;",
        twin_stmts: concat!(
            "V(a, yp) <+ zero; I(yp, b) <+ V(yp, b) / 8.0; I(c) <+ 0.125 * I(a, yp); ",
            sense_twin!("yp", "b", "c", "x", "0.5")
        ),
        reads: &[],
        unknowns: &["a", "b", "c", "flow(y1__flow__p)", "flow(y1__x__flow__p)", "y1__p", "y1__x__p"],
    },
    Case {
        what: "an array of instances",
        decls: "sense x[0:1](a, b, c);",
        stmts: "",
        twin_decls: "electrical x, y;",
        twin_stmts: concat!(
            sense_twin!("a", "b", "c", "x", "0.5"),
            sense_twin!("a", "b", "c", "y", "0.5")
        ),
        reads: &[],
        unknowns: &["a", "b", "c", "flow(x_0__flow__p)", "flow(x_1__flow__p)", "x_0__p", "x_1__p"],
    },
    Case {
        what: "the module reads the flow into its port, where an instance reads its own",
        decls: "sense x1(a, b, n1);",
        stmts: "I(a, c) <+ V(a, c) / 8.0; I(n1, c) <+ V(n1, c); I(c) <+ 0.125 * I(<a>);",
        twin_decls: "electrical x;",
        twin_stmts: concat!(
            "I(a, c) <+ V(a, c) / 8.0; I(n1, c) <+ V(n1, c); I(c) <+ 0.125 * I(<a>); ",
            sense_twin!("a", "b", "n1", "x", "0.5")
        ),
        reads: &["a"],
        unknowns: &["a", "b", "c", "flow(<a>)", "flow(x1__flow__p)", "implicit_equation_0", "n1", "x1__p"],
    },
    Case {
        what: "the port whose flow is read at a net that is declared ground",
        decls: "electrical gnd; ground gnd; sense x1(gnd, b, c);",
        stmts: "I(a, b) <+ V(a, b) / 2.0;",
        twin_decls: "electrical gnd, x; ground gnd;",
        twin_stmts: concat!(
            "I(a, b) <+ V(a, b) / 2.0; ",
            sense_twin!("gnd", "b", "c", "x", "0.5")
        ),
        reads: &[],
        unknowns: &["a", "b", "c", "flow(x1__flow__p)", "x1__p"],
    },
    // The noise of the instance flows around through its two ports. In the twin the source
    // of 0 V is a branch that is declared: the unnamed branch between a and x is the one
    // that the conductance is at.
    Case {
        what: "both ports at one net",
        decls: "sense x1(a, a, c);",
        stmts: "I(a, b) <+ V(a, b) / 2.0;",
        twin_decls: "electrical x; branch (a, x) source;",
        twin_stmts: "I(a, b) <+ V(a, b) / 2.0; V(source) <+ zero; \
                     I(x, a) <+ 0.5 * V(x, a) + white_noise(1e-18, \"rs\") + ddt(1e-3 * V(x, a)); \
                     I(c) <+ 0.5 * I(source);",
        reads: &[],
        unknowns: &["a", "b", "c", "flow(x1__flow__p)", "x1__p"],
    },
    Case {
        what: "a port of the module of the instance, left open, at a port that is read",
        decls: "outer y1(a, b, c);",
        stmts: "",
        twin_decls: "electrical q, x;",
        twin_stmts: concat!(
            "I(a, b) <+ V(a, b) / 2.0; ",
            sense_twin!("q", "b", "c", "x", "0.5")
        ),
        reads: &[],
        unknowns: &["a", "b", "c", "flow(y1__x__flow__p)", "y1__open__q", "y1__x__p"],
    },
    Case {
        what: "a thermal port",
        decls: "thermal th; heat x1(th, c);",
        stmts: "Pwr(th) <+ (Temp(th) - V(a, b)) / 3.0;",
        twin_decls: "thermal th, x;",
        twin_stmts: "Pwr(th) <+ (Temp(th) - V(a, b)) / 3.0; Temp(th, x) <+ zero; \
                     Pwr(x) <+ Temp(x) / 2.0 + white_noise(1e-18, \"rt\"); \
                     I(c) <+ 0.25 * Pwr(th, x);",
        reads: &[],
        unknowns: &["a", "b", "c", "flow(x1__flow__t)", "th", "x1__t"],
    },
    // "a new unnamed branch is created in the module containing the access function call"
    // (Verilog-AMS 2023, 5.5.4): what it carries does not enter the instance at its port
    Case {
        what: "a branch of the module at the port of its instance, by a path",
        decls: "sense x1(a, b, c);",
        stmts: "I(x1.p, b) <+ V(x1.p, x1.n) / 4.0;",
        twin_decls: "electrical x;",
        twin_stmts: concat!(
            "I(a, b) <+ V(a, b) / 4.0; ",
            sense_twin!("a", "b", "c", "x", "0.5")
        ),
        reads: &[],
        unknowns: &["a", "b", "c", "flow(x1__flow__p)", "x1__p"],
    },
    // "Potential and flow access for named and unnamed branches (including port branches)
    // can be done hierarchically." (6.7.1)
    Case {
        what: "the branch that an instance declares for its port, by a path",
        decls: "sense_b x1(a, b, n1);",
        stmts: "I(n1, c) <+ V(n1, c); I(c) <+ 0.125 * I(x1.pb);",
        twin_decls: "electrical x;",
        twin_stmts: concat!(
            "I(n1, c) <+ V(n1, c); I(c) <+ 0.125 * I(a, x); ",
            sense_twin!("a", "b", "n1", "x", "0.5")
        ),
        reads: &[],
        unknowns: &["a", "b", "c", "flow(x1__flow__p)", "n1", "x1__p"],
    },
];

fn text(case: &Case) -> String {
    format!(
        "`include \"disciplines.vams\"\n{LEAVES}\n{}",
        module("pf", case.decls, &format!("{} ;", case.stmts))
    )
}

/// The twin: no instances; a source of 0 V in front of each port of `pf` that it reads, as
/// the twins of the tests of noise have it
fn twin(case: &Case) -> String {
    // `twin_of` declares the parameter `zero` of the sources
    let (decls, stmts) = if case.reads.is_empty() {
        let decls = format!("parameter real zero = 0.0; {}", case.twin_decls);
        (decls, case.twin_stmts.to_owned())
    } else {
        twin_of(case.twin_decls, case.twin_stmts, case.reads)
    };
    format!("`include \"disciplines.vams\"\n{}", module("pf", &decls, &stmts))
}

pub fn instances() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    let mut differences: Vec<String> = Vec::new();
    for compact in [true, false] {
        for (k, case) in CASES.iter().enumerate() {
            let tmp_dir = Utf8PathBuf::try_from(std::env::temp_dir())?;
            let descriptor = |kind: &str, text: String| -> Result<&'static OsdiDescriptor> {
                let root_file =
                    tmp_dir.join(format!("openvaf_port_flow_instances_{kind}_{compact}_{k}.va"));
                std::fs::write(&root_file, text)?;
                let libs = compile_and_load_modules(&root_file, compact);
                Ok(libs.iter().find(|desc| unsafe { osdi_str(desc.name) } == "pf").unwrap())
            };
            let module = descriptor("module", text(case))?;
            let reference = descriptor("twin", twin(case))?;
            for mfactor in [1.0, 3.0] {
                let at =
                    format!("compact={compact} $mfactor={mfactor} {}: {}", case.what, case.decls);
                let compared =
                    against_twin(module, reference, (0.0, 0.0, mfactor), case.reads, &at)?;
                let Compared::Done { unknowns: mut found, differences: wrong } = compared else {
                    differences.push(format!("{at}: the circuit has no operating point"));
                    continue;
                };
                differences.extend(wrong);
                found.sort_unstable();
                if found != case.unknowns {
                    differences.push(format!(
                        "{at}: the unknowns of the instance are {found:?}, expected {:?}",
                        case.unknowns
                    ));
                }
            }
        }
    }
    assert!(
        differences.is_empty(),
        "{} differences, the first of them:\n{}",
        differences.len(),
        differences[..differences.len().min(40)].join("\n")
    );
    Ok(())
}
