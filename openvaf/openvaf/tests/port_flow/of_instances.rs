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
//!
//! The branch of a bus port ("A port branch is a vector branch if the port identifier is a
//! vector port.", 3.12.1) in a module that another module has an instance of:
//! [`instances_port_branches`].

use camino::{Utf8Path, Utf8PathBuf};
use mini_harness::Result;

use super::{against_twin, module, twin_of, Compared};
use crate::compile_and_load_modules;
use crate::load::{load_osdi_lib, osdi_str, OsdiDescriptor};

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

// a bus port: a conductance, a capacitance and noise between its bits, a conductance at
// the bit 1; into o a part of the flow into each bit
module sense_bus(d, o);
    inout [0:1] d;
    inout o;
    electrical [0:1] d;
    electrical o;
    analog begin
        I(d[0], d[1]) <+ 0.5 * V(d[0], d[1]) + white_noise(1e-18, "rs") + ddt(1e-3 * V(d[0], d[1]));
        I(d[1]) <+ 0.25 * V(d[1]);
        I(o) <+ 0.5 * I(<d[0]>) + 0.125 * I(<d[1]>);
    end
endmodule

// the same with the bit that a genvar selects
module sense_loop(d, o);
    inout [0:1] d;
    inout o;
    electrical [0:1] d;
    electrical o;
    genvar i;
    analog begin
        I(d[0], d[1]) <+ 0.5 * V(d[0], d[1]) + white_noise(1e-18, "rs") + ddt(1e-3 * V(d[0], d[1]));
        I(d[1]) <+ 0.25 * V(d[1]);
        for (i = 0; i < 2; i = i + 1)
            I(o) <+ (0.5 - 0.375 * i) * I(<d[i]>);
    end
endmodule

// one bit of three is read, of a range that falls
module sense_bit(d, o);
    inout [2:0] d;
    inout o;
    electrical [2:0] d;
    electrical o;
    analog begin
        I(d[2], d[0]) <+ 0.5 * V(d[2], d[0]) + white_noise(1e-18, "rs");
        I(d[1]) <+ 0.25 * V(d[1]);
        I(o) <+ 0.5 * I(<d[2]>);
    end
endmodule

// the same with an index that is a constant expression
module sense_expr(d, o);
    inout [2:0] d;
    inout o;
    electrical [2:0] d;
    electrical o;
    analog begin
        I(d[2], d[0]) <+ 0.5 * V(d[2], d[0]) + white_noise(1e-18, "rs");
        I(d[1]) <+ 0.25 * V(d[1]);
        I(o) <+ 0.5 * I(<d[3 - 1]>);
    end
endmodule

// its bus port is the bus port of an instance of sense_bus
module mid_bus(e, o);
    inout [0:1] e;
    inout o;
    electrical [0:1] e;
    electrical o;
    sense_bus x(e, o);
    analog I(e[0], e[1]) <+ V(e[0], e[1]) / 8.0;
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

/// One instance of `sense_bus` or `sense_loop` with the bits of its bus port at `d0` and
/// `d1` and its output at `o`, in a twin: `x` and `y` are the nets behind the sources of 0 V
/// in front of the two bits
#[rustfmt::skip]
macro_rules! sense_bus_twin {
    ($d0:literal, $d1:literal, $o:literal, $x:literal, $y:literal) => {
        concat!(
            "V(", $d0, ", ", $x, ") <+ zero; V(", $d1, ", ", $y, ") <+ zero; ",
            "I(", $x, ", ", $y, ") <+ 0.5 * V(", $x, ", ", $y, ") + white_noise(1e-18, \"rs\") \
             + ddt(1e-3 * V(", $x, ", ", $y, ")); ",
            "I(", $y, ") <+ 0.25 * V(", $y, "); ",
            "I(", $o, ") <+ 0.5 * I(", $d0, ", ", $x, ") + 0.125 * I(", $d1, ", ", $y, "); "
        )
    };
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
    // The flow into a bit of a bus port: "analog_port_reference ::= port_identifier |
    // port_identifier [ constant_expression ] | ..." (Syntax 5-3)
    Case {
        what: "the bits of a bus port at two ports",
        decls: "sense_bus x1({a, b}, c);",
        stmts: "",
        twin_decls: "electrical x, y;",
        twin_stmts: sense_bus_twin!("a", "b", "c", "x", "y"),
        reads: &[],
        unknowns: BUS_UNKNOWNS,
    },
    Case {
        what: "the bit that a genvar selects",
        decls: "sense_loop x1({a, b}, c);",
        stmts: "",
        twin_decls: "electrical x, y;",
        twin_stmts: sense_bus_twin!("a", "b", "c", "x", "y"),
        reads: &[],
        unknowns: BUS_UNKNOWNS,
    },
    Case {
        what: "a bus port at a bus of the module, against its order, with a genvar",
        decls: "electrical [1:0] w; sense_loop x1(w, c);",
        stmts: "I(a, w[1]) <+ V(a, w[1]) / 2.0; I(b, w[0]) <+ V(b, w[0]) / 4.0;",
        twin_decls: "electrical w1, w0, x, y;",
        twin_stmts: concat!(
            "I(a, w1) <+ V(a, w1) / 2.0; I(b, w0) <+ V(b, w0) / 4.0; ",
            sense_bus_twin!("w1", "w0", "c", "x", "y")
        ),
        reads: &[],
        unknowns: &[
            "a",
            "b",
            "c",
            "flow(x1__flow__d__0)",
            "flow(x1__flow__d__1)",
            "w[0]",
            "w[1]",
            "x1__d[0]",
            "x1__d[1]",
        ],
    },
    Case {
        what: "one bit of three is read",
        decls: "sense_bit x1({a, n1, b}, c);",
        stmts: "",
        twin_decls: "electrical x;",
        twin_stmts: "V(a, x) <+ zero; I(x, b) <+ 0.5 * V(x, b) + white_noise(1e-18, \"rs\"); \
                     I(n1) <+ 0.25 * V(n1); I(c) <+ 0.5 * I(a, x);",
        reads: &[],
        unknowns: &["a", "b", "c", "flow(x1__flow__d__2)", "n1", "x1__d[2]"],
    },
    // An index that is no integer literal has its value where the body is lowered: every
    // bit of the port is behind a branch then
    Case {
        what: "one bit of three is read, by a constant expression",
        decls: "sense_expr x1({a, n1, b}, c);",
        stmts: "",
        twin_decls: "electrical x;",
        twin_stmts: "V(a, x) <+ zero; I(x, b) <+ 0.5 * V(x, b) + white_noise(1e-18, \"rs\"); \
                     I(n1) <+ 0.25 * V(n1); I(c) <+ 0.5 * I(a, x);",
        reads: &[],
        unknowns: &["a", "b", "c", "flow(x1__flow__d__2)", "n1", "x1__d[2]"],
    },
    Case {
        what: "two instances with a bus port, and an array of them",
        decls: "sense_bus x1({a, n1}, c); sense_loop x2({n1, b}, c); sense_bus y[0:1]({a, b}, c);",
        stmts: "",
        twin_decls: "electrical x, y, x2, y2, x3, y3, x4, y4;",
        twin_stmts: concat!(
            sense_bus_twin!("a", "n1", "c", "x", "y"),
            sense_bus_twin!("n1", "b", "c", "x2", "y2"),
            sense_bus_twin!("a", "b", "c", "x3", "y3"),
            sense_bus_twin!("a", "b", "c", "x4", "y4")
        ),
        reads: &[],
        unknowns: &[
            "a",
            "b",
            "c",
            "flow(x1__flow__d__0)",
            "flow(x1__flow__d__1)",
            "flow(x2__flow__d__0)",
            "flow(x2__flow__d__1)",
            "flow(y_0__flow__d__0)",
            "flow(y_0__flow__d__1)",
            "flow(y_1__flow__d__0)",
            "flow(y_1__flow__d__1)",
            "n1",
            "x1__d[0]",
            "x1__d[1]",
            "x2__d[0]",
            "x2__d[1]",
            "y_0__d[0]",
            "y_0__d[1]",
            "y_1__d[0]",
            "y_1__d[1]",
        ],
    },
    Case {
        what: "a bus port that nothing is connected to",
        decls: "sense_loop x1(.o(c));",
        stmts: "I(a, b) <+ V(a, b) / 2.0;",
        twin_decls: "electrical x, y;",
        twin_stmts: "I(a, b) <+ V(a, b) / 2.0; \
                     I(x, y) <+ 0.5 * V(x, y) + white_noise(1e-18, \"rs\") + ddt(1e-3 * V(x, y)); \
                     I(y) <+ 0.25 * V(y);",
        reads: &[],
        unknowns: &["a", "b", "c", "x1__d[0]", "x1__d[1]"],
    },
    Case {
        what: "both bits at one net",
        decls: "sense_bus x1({a, a}, c);",
        stmts: "I(a, b) <+ V(a, b) / 2.0;",
        twin_decls: "electrical x, y;",
        twin_stmts: concat!("I(a, b) <+ V(a, b) / 2.0; ", sense_bus_twin!("a", "a", "c", "x", "y")),
        reads: &[],
        unknowns: BUS_UNKNOWNS,
    },
    Case {
        what: "the bus port of an instance in an instance",
        decls: "mid_bus y1({a, b}, c);",
        stmts: "",
        twin_decls: "electrical x, y;",
        twin_stmts: concat!(
            "I(a, b) <+ V(a, b) / 8.0; ",
            sense_bus_twin!("a", "b", "c", "x", "y")
        ),
        reads: &[],
        unknowns: &[
            "a",
            "b",
            "c",
            "flow(y1__x__flow__d__0)",
            "flow(y1__x__flow__d__1)",
            "y1__x__d[0]",
            "y1__x__d[1]",
        ],
    },
    // "In these cases, a new unnamed branch is created in the module containing the access
    // function call." (5.5.4): what the module contributes at the bit of an instance by a
    // path is no flow into that instance
    Case {
        what: "a flow that the module contributes at a bit of an instance, by a path",
        decls: "sense_bus x1({a, b}, n1);",
        stmts: "I(n1, c) <+ V(n1, c); I(x1.d[0], c) <+ V(x1.d[0], x1.d[1]) / 4.0;",
        twin_decls: "electrical x, y;",
        twin_stmts: concat!(
            "I(n1, c) <+ V(n1, c); I(a, c) <+ V(a, b) / 4.0; ",
            sense_bus_twin!("a", "b", "n1", "x", "y")
        ),
        reads: &[],
        unknowns: &[
            "a",
            "b",
            "c",
            "flow(x1__flow__d__0)",
            "flow(x1__flow__d__1)",
            "n1",
            "x1__d[0]",
            "x1__d[1]",
        ],
    },
    Case {
        what: "the flow into a port of the module and into the bit of an instance at it",
        decls: "sense_bus x1({a, b}, c);",
        stmts: "I(a, b) <+ V(a, b) / 4.0; I(c) <+ 0.125 * I(<a>);",
        twin_decls: "electrical x, y;",
        twin_stmts: concat!(
            "I(a, b) <+ V(a, b) / 4.0; I(c) <+ 0.125 * I(<a>); ",
            sense_bus_twin!("a", "b", "c", "x", "y")
        ),
        reads: &["a"],
        unknowns: &[
            "a",
            "b",
            "c",
            "flow(<a>)",
            "flow(x1__flow__d__0)",
            "flow(x1__flow__d__1)",
            // the noise of the instance is in the flow into a, which is in an equation
            "implicit_equation_0",
            "x1__d[0]",
            "x1__d[1]",
        ],
    },
];

/// The unknowns of `pf` with one instance `x1` of `sense_bus` or `sense_loop`
const BUS_UNKNOWNS: &[&str] =
    &["a", "b", "c", "flow(x1__flow__d__0)", "flow(x1__flow__d__1)", "x1__d[0]", "x1__d[1]"];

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

/// The modules of [`LEAVES`] that have a bus port, with the branch of that port in the place
/// of the port access function: `branch (<d>) pd;` declares one port branch for each bit,
/// from 0 at the leftmost bit as the port is declared, or by the range on its name, and
/// `I(pd[k])` is the flow into that bit.
const BRANCH_LEAVES: &str = r#"
// the flow into each bit by an integer
module sense_bus(d, o);
    inout [0:1] d;
    inout o;
    electrical [0:1] d;
    electrical o;
    branch (<d>) pd;
    analog begin
        I(d[0], d[1]) <+ 0.5 * V(d[0], d[1]) + white_noise(1e-18, "rs") + ddt(1e-3 * V(d[0], d[1]));
        I(d[1]) <+ 0.25 * V(d[1]);
        I(o) <+ 0.5 * I(pd[0]) + 0.125 * I(pd[1]);
    end
endmodule

// by a genvar, with a range on the name of the branch: pd[3] is the bit d[0]
module sense_loop(d, o);
    inout [0:1] d;
    inout o;
    electrical [0:1] d;
    electrical o;
    genvar i;
    branch (<d>) pd[3:4];
    analog begin
        I(d[0], d[1]) <+ 0.5 * V(d[0], d[1]) + white_noise(1e-18, "rs") + ddt(1e-3 * V(d[0], d[1]));
        I(d[1]) <+ 0.25 * V(d[1]);
        for (i = 0; i < 2; i = i + 1)
            I(o) <+ (0.5 - 0.375 * i) * I(pd[i + 3]);
    end
endmodule

// one bit of three is read, of a range that falls: the element 0 is the leftmost bit, d[2];
// the branch has two names
module sense_bit(d, o);
    inout [2:0] d;
    inout o;
    electrical [2:0] d;
    electrical o;
    branch (<d>) pd, pe;
    analog begin
        I(d[2], d[0]) <+ 0.5 * V(d[2], d[0]) + white_noise(1e-18, "rs");
        I(d[1]) <+ 0.25 * V(d[1]);
        I(o) <+ 0.25 * I(pd[0]) + 0.25 * I(pe[0]);
    end
endmodule

// the same with an index that is a constant expression, and a range on the name: pd[7] is d[2]
module sense_expr(d, o);
    inout [2:0] d;
    inout o;
    electrical [2:0] d;
    electrical o;
    branch (<d>) pd[7:5];
    analog begin
        I(d[2], d[0]) <+ 0.5 * V(d[2], d[0]) + white_noise(1e-18, "rs");
        I(d[1]) <+ 0.25 * V(d[1]);
        I(o) <+ 0.5 * I(pd[8 - 1]);
    end
endmodule

// its bus port is the bus port of an instance of sense_bus
module mid_bus(e, o);
    inout [0:1] e;
    inout o;
    electrical [0:1] e;
    electrical o;
    sense_bus x(e, o);
    analog I(e[0], e[1]) <+ V(e[0], e[1]) / 8.0;
endmodule

// the branch of the bus port is declared, and the module reads no element of it: a
// conductance, a capacitance and noise between the bits, a conductance from the bit 1 to o
module quiet_bus(d, o);
    inout [0:1] d;
    inout o;
    electrical [0:1] d;
    electrical o;
    branch (<d>) pd;
    analog begin
        I(d[0], d[1]) <+ 0.5 * V(d[0], d[1]) + white_noise(1e-18, "rs") + ddt(1e-3 * V(d[0], d[1]));
        I(d[1], o) <+ 0.25 * V(d[1], o);
    end
endmodule

// three bits of a range that falls, and a range on the name of the branch: pd[7] is d[2]
// and pd[5] is d[0]; the module reads pd[7], and no other element
module half_bus(d, o);
    inout [2:0] d;
    inout o;
    electrical [2:0] d;
    electrical o;
    branch (<d>) pd[7:5];
    analog begin
        I(d[2], d[0]) <+ 0.5 * V(d[2], d[0]) + white_noise(1e-18, "rs");
        I(d[1]) <+ 0.25 * V(d[1]);
        I(o) <+ 0.5 * I(pd[7]);
    end
endmodule

// its bus port is the bus port of an instance of quiet_bus, of which it reads the element 1
// by a path
module quiet_mid(e, o);
    inout [0:1] e;
    inout o;
    electrical [0:1] e;
    electrical o;
    quiet_bus x(e, o);
    analog begin
        I(e[0], e[1]) <+ V(e[0], e[1]) / 8.0;
        I(o) <+ 0.125 * I(x.pd[1]);
    end
endmodule
"#;

/// One instance of `quiet_bus` with the bits of its bus port at `d0` and `d1` and its port
/// `o` at `o`, in a twin, where a path reads the element 0 only: `x` is the net behind the
/// source of 0 V in front of the bit 0
#[rustfmt::skip]
macro_rules! quiet_twin_0 {
    ($d0:literal, $d1:literal, $o:literal, $x:literal) => {
        concat!(
            "V(", $d0, ", ", $x, ") <+ zero; ",
            "I(", $x, ", ", $d1, ") <+ 0.5 * V(", $x, ", ", $d1, ") + white_noise(1e-18, \"rs\") \
             + ddt(1e-3 * V(", $x, ", ", $d1, ")); ",
            "I(", $d1, ", ", $o, ") <+ 0.25 * V(", $d1, ", ", $o, "); "
        )
    };
}

/// The same where a path reads the element 1 only: `y` is the net behind the source of 0 V
/// in front of the bit 1
#[rustfmt::skip]
macro_rules! quiet_twin_1 {
    ($d0:literal, $d1:literal, $o:literal, $y:literal) => {
        concat!(
            "V(", $d1, ", ", $y, ") <+ zero; ",
            "I(", $d0, ", ", $y, ") <+ 0.5 * V(", $d0, ", ", $y, ") + white_noise(1e-18, \"rs\") \
             + ddt(1e-3 * V(", $d0, ", ", $y, ")); ",
            "I(", $y, ", ", $o, ") <+ 0.25 * V(", $y, ", ", $o, "); "
        )
    };
}

/// The same where both elements are read: a source of 0 V in front of each bit
#[rustfmt::skip]
macro_rules! quiet_twin_both {
    ($d0:literal, $d1:literal, $o:literal, $x:literal, $y:literal) => {
        concat!(
            "V(", $d0, ", ", $x, ") <+ zero; V(", $d1, ", ", $y, ") <+ zero; ",
            "I(", $x, ", ", $y, ") <+ 0.5 * V(", $x, ", ", $y, ") + white_noise(1e-18, \"rs\") \
             + ddt(1e-3 * V(", $x, ", ", $y, ")); ",
            "I(", $y, ", ", $o, ") <+ 0.25 * V(", $y, ", ", $o, "); "
        )
    };
}

/// The flow of an element of the branch of a bus port of an instance, read by a path from
/// the module that has the instance (`I(x1.pd[1])`): "Potential and flow access for named
/// and unnamed branches (including port branches) can be done hierarchically." (6.7.1) The
/// instances are those of [`BRANCH_LEAVES`]; in the twin the flow is that of the source of
/// 0 V in front of the bit.
///
/// The cases from "only a path reads" on have instances of `quiet_bus`, `half_bus` and
/// `quiet_mid`, which do not read the element that the path reads. The path counts as a
/// read of it: that bit is behind a branch, and no other bit is but those that the module
/// of the instance reads itself. (Before, such a path was refused.)
const BRANCH_PATH_CASES: &[Case] = &[
    Case {
        what: "an element of the branch of a bus port of an instance, by a path",
        decls: "sense_bus x1({a, b}, n1);",
        stmts: "I(n1, c) <+ V(n1, c); I(c) <+ 0.125 * I(x1.pd[1]);",
        twin_decls: "electrical x, y;",
        twin_stmts: concat!(
            "I(n1, c) <+ V(n1, c); I(c) <+ 0.125 * I(b, y); ",
            sense_bus_twin!("a", "b", "n1", "x", "y")
        ),
        reads: &[],
        unknowns: &[
            "a",
            "b",
            "c",
            "flow(x1__flow__d__0)",
            "flow(x1__flow__d__1)",
            "n1",
            "x1__d[0]",
            "x1__d[1]",
        ],
    },
    Case {
        what: "an element by a path, with a range on the name of the branch",
        decls: "sense_expr x1({a, n1, b}, n2);",
        stmts: "I(n2, c) <+ V(n2, c); I(c) <+ 0.25 * I(x1.pd[7]);",
        twin_decls: "electrical x;",
        twin_stmts: "I(n2, c) <+ V(n2, c); I(c) <+ 0.25 * I(a, x); V(a, x) <+ zero; \
                     I(x, b) <+ 0.5 * V(x, b) + white_noise(1e-18, \"rs\"); \
                     I(n1) <+ 0.25 * V(n1); I(n2) <+ 0.5 * I(a, x);",
        reads: &[],
        unknowns: &["a", "b", "c", "flow(x1__flow__d__2)", "n1", "n2", "x1__d[2]"],
    },
    Case {
        what: "an element of the branch of an instance in an instance, by a path",
        decls: "mid_bus y1({a, b}, n1);",
        stmts: "I(n1, c) <+ V(n1, c); I(c) <+ 0.125 * I(y1.x.pd[0]);",
        twin_decls: "electrical x, y;",
        twin_stmts: concat!(
            "I(n1, c) <+ V(n1, c); I(c) <+ 0.125 * I(a, x); I(a, b) <+ V(a, b) / 8.0; ",
            sense_bus_twin!("a", "b", "n1", "x", "y")
        ),
        reads: &[],
        unknowns: &[
            "a",
            "b",
            "c",
            "flow(y1__x__flow__d__0)",
            "flow(y1__x__flow__d__1)",
            "n1",
            "y1__x__d[0]",
            "y1__x__d[1]",
        ],
    },
    Case {
        what: "an element of the branch of an element of an array of instances, by a path",
        decls: "sense_bus y[0:1]({a, b}, n1);",
        stmts: "I(n1, c) <+ V(n1, c); I(c) <+ 0.125 * I(y[1].pd[0]);",
        twin_decls: "electrical x, y, x2, y2;",
        twin_stmts: concat!(
            "I(n1, c) <+ V(n1, c); I(c) <+ 0.125 * I(a, x2); ",
            sense_bus_twin!("a", "b", "n1", "x", "y"),
            sense_bus_twin!("a", "b", "n1", "x2", "y2")
        ),
        reads: &[],
        unknowns: &[
            "a",
            "b",
            "c",
            "flow(y_0__flow__d__0)",
            "flow(y_0__flow__d__1)",
            "flow(y_1__flow__d__0)",
            "flow(y_1__flow__d__1)",
            "n1",
            "y_0__d[0]",
            "y_0__d[1]",
            "y_1__d[0]",
            "y_1__d[1]",
        ],
    },
    Case {
        what: "only a path reads an element: the module of the instance reads none",
        decls: "quiet_bus x1({a, b}, n1);",
        stmts: "I(n1, c) <+ V(n1, c); I(c) <+ 0.5 * I(x1.pd[0]);",
        twin_decls: "electrical x;",
        twin_stmts: concat!(
            "I(n1, c) <+ V(n1, c); I(c) <+ 0.5 * I(a, x); ",
            quiet_twin_0!("a", "b", "n1", "x")
        ),
        reads: &[],
        unknowns: &["a", "b", "c", "flow(x1__flow__d__0)", "n1", "x1__d[0]"],
    },
    Case {
        what: "only paths read: both elements, one of them twice, behind the name of the module",
        decls: "quiet_bus x1({a, b}, n1);",
        stmts: "I(n1, c) <+ V(n1, c); \
                I(c) <+ 0.5 * I(x1.pd[0]) + 0.125 * I(x1 . pd [ 1 ]) + 0.25 * I(pf.x1.pd[1]);",
        twin_decls: "electrical x, y;",
        twin_stmts: concat!(
            "I(n1, c) <+ V(n1, c); I(c) <+ 0.5 * I(a, x) + 0.125 * I(b, y) + 0.25 * I(b, y); ",
            quiet_twin_both!("a", "b", "n1", "x", "y")
        ),
        reads: &[],
        unknowns: &[
            "a",
            "b",
            "c",
            "flow(x1__flow__d__0)",
            "flow(x1__flow__d__1)",
            "n1",
            "x1__d[0]",
            "x1__d[1]",
        ],
    },
    Case {
        what: "the module reads one element and only a path another, with a range on the name",
        decls: "half_bus x1({a, n1, b}, n2);",
        stmts: "I(n2, c) <+ V(n2, c); I(c) <+ 0.25 * I(x1.pd[5]);",
        twin_decls: "electrical x, y;",
        twin_stmts: "I(n2, c) <+ V(n2, c); I(c) <+ 0.25 * I(b, y); V(a, x) <+ zero; \
                     V(b, y) <+ zero; I(x, y) <+ 0.5 * V(x, y) + white_noise(1e-18, \"rs\"); \
                     I(n1) <+ 0.25 * V(n1); I(n2) <+ 0.5 * I(a, x);",
        reads: &[],
        unknowns: &[
            "a",
            "b",
            "c",
            "flow(x1__flow__d__0)",
            "flow(x1__flow__d__2)",
            "n1",
            "n2",
            "x1__d[0]",
            "x1__d[2]",
        ],
    },
    Case {
        what: "only paths read, through two levels: the module in between and the one around it",
        decls: "quiet_mid y1({a, b}, n1);",
        stmts: "I(n1, c) <+ V(n1, c); I(c) <+ 0.5 * I(y1.x.pd[0]);",
        twin_decls: "electrical x, y;",
        twin_stmts: concat!(
            "I(n1, c) <+ V(n1, c); I(c) <+ 0.5 * I(a, x); I(a, b) <+ V(a, b) / 8.0; \
             I(n1) <+ 0.125 * I(b, y); ",
            quiet_twin_both!("a", "b", "n1", "x", "y")
        ),
        reads: &[],
        unknowns: &[
            "a",
            "b",
            "c",
            "flow(y1__x__flow__d__0)",
            "flow(y1__x__flow__d__1)",
            "n1",
            "y1__x__d[0]",
            "y1__x__d[1]",
        ],
    },
    Case {
        what: "only a path reads an element of one instance of an array",
        decls: "quiet_bus y[0:1]({a, b}, n1);",
        stmts: "I(n1, c) <+ V(n1, c); I(c) <+ 0.5 * I(y[1].pd[1]);",
        twin_decls: "electrical y2;",
        twin_stmts: concat!(
            "I(n1, c) <+ V(n1, c); I(c) <+ 0.5 * I(b, y2); \
             I(a, b) <+ 0.5 * V(a, b) + white_noise(1e-18, \"rs\") + ddt(1e-3 * V(a, b)); \
             I(b, n1) <+ 0.25 * V(b, n1); ",
            quiet_twin_1!("a", "b", "n1", "y2")
        ),
        reads: &[],
        unknowns: &["a", "b", "c", "flow(y_1__flow__d__1)", "n1", "y_1__d[1]"],
    },
    Case {
        what: "only a path reads, the port at a bus of the module",
        decls: "electrical [0:1] w; quiet_bus x1(w, n1);",
        stmts: "I(a, w[0]) <+ 2.0 * V(a, w[0]); I(w[1], b) <+ 4.0 * V(w[1], b); \
                I(n1, c) <+ V(n1, c); I(c) <+ 0.5 * I(x1.pd[1]);",
        twin_decls: "electrical [0:1] w; electrical y;",
        twin_stmts: concat!(
            "I(a, w[0]) <+ 2.0 * V(a, w[0]); I(w[1], b) <+ 4.0 * V(w[1], b); \
             I(n1, c) <+ V(n1, c); I(c) <+ 0.5 * I(w[1], y); ",
            quiet_twin_1!("w[0]", "w[1]", "n1", "y")
        ),
        reads: &[],
        unknowns: &["a", "b", "c", "flow(x1__flow__d__1)", "n1", "w[0]", "w[1]", "x1__d[1]"],
    },
    Case {
        what: "only a path reads, the port at a part that is written against its bus",
        decls: "electrical [0:1] w; quiet_bus x1(w[1:0], n1);",
        stmts: "I(a, w[1]) <+ 2.0 * V(a, w[1]); I(w[0], b) <+ 4.0 * V(w[0], b); \
                I(n1, c) <+ V(n1, c); I(c) <+ 0.5 * I(x1.pd[0]);",
        twin_decls: "electrical [0:1] w; electrical x;",
        twin_stmts: concat!(
            "I(a, w[1]) <+ 2.0 * V(a, w[1]); I(w[0], b) <+ 4.0 * V(w[0], b); \
             I(n1, c) <+ V(n1, c); I(c) <+ 0.5 * I(w[1], x); ",
            quiet_twin_0!("w[1]", "w[0]", "n1", "x")
        ),
        reads: &[],
        unknowns: &["a", "b", "c", "flow(x1__flow__d__0)", "n1", "w[0]", "w[1]", "x1__d[0]"],
    },
    Case {
        what: "only a path reads, one net at both bits",
        decls: "quiet_bus x1({a, a}, n1);",
        stmts: "I(n1, c) <+ V(n1, c); I(n1, b) <+ V(n1, b); I(c) <+ 0.5 * I(x1.pd[1]);",
        // the source of 0 V has a name: the conductance of the instance is beside it
        twin_decls: "electrical y; branch (a, y) src;",
        twin_stmts: "I(n1, c) <+ V(n1, c); I(n1, b) <+ V(n1, b); I(c) <+ 0.5 * I(src); \
                     V(src) <+ zero; \
                     I(a, y) <+ 0.5 * V(a, y) + white_noise(1e-18, \"rs\") + ddt(1e-3 * V(a, y)); \
                     I(y, n1) <+ 0.25 * V(y, n1);",
        reads: &[],
        unknowns: &["a", "b", "c", "flow(x1__flow__d__1)", "n1", "x1__d[1]"],
    },
];

/// The file of a case with the modules of [`BRANCH_LEAVES`]
fn branch_text(case: &Case) -> String {
    format!(
        "`include \"disciplines.vams\"\n{BRANCH_LEAVES}\n{}",
        module("pf", case.decls, &format!("{} ;", case.stmts))
    )
}

/// The module `pf` of a file, or what the compiler says where it writes no library
fn compiled(
    root_file: &Utf8Path,
    compact: bool,
) -> std::result::Result<&'static OsdiDescriptor, String> {
    let lib_file = match openvaf::compile(&crate::compile_opts(root_file, compact)) {
        Ok(openvaf::CompilationTermination::Compiled { lib_file }) => lib_file,
        Ok(openvaf::CompilationTermination::FatalDiagnostic) => {
            return Err("does not compile".to_owned())
        }
        Err(error) => {
            let said = format!("{error:#}");
            return Err(format!("is refused: {}", said.lines().next().unwrap_or_default()));
        }
    };
    let libs = unsafe { load_osdi_lib(&lib_file).unwrap() };
    Ok(libs.iter().find(|desc| unsafe { osdi_str(desc.name) } == "pf").unwrap())
}

// The branch of a bus port in a module that another module has an instance of: `I(pd[k])`
// is the flow into that bit of the port of the instance, which is what `I(<d[i]>)` is
// there. (Before, the instantiation was refused: the branch of a bus port is a vector
// branch, and "a vector branch is not supported in an instance".)
//
// Every case of [`CASES`] with a bus port, with the modules of [`BRANCH_LEAVES`] in the
// place of those of [`LEAVES`]: against the twin of the case, which is written without
// instances, with a source of 0 V in front of each bit, and against the module of the case
// itself, whose instances read the flow with the port access function. Then the cases of
// [`BRANCH_PATH_CASES`], which read an element by a path, against their twins: an element
// that the module of the instance reads as well, and one that only the path reads. Compared
// as in [`instances`], and the unknowns of the module are those of the case: a bit is
// behind a branch where the port access function has it behind one.
pub fn instances_port_branches() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    let bus_leaves = ["sense_bus", "sense_loop", "sense_bit", "sense_expr", "mid_bus"];
    let with_bus_port = |case: &&Case| bus_leaves.iter().any(|leaf| case.decls.contains(leaf));
    let of_cases: Vec<&Case> = CASES.iter().filter(with_bus_port).collect();
    assert_eq!(of_cases.len(), 11);
    let cases: Vec<(&Case, bool)> = of_cases
        .into_iter()
        .map(|case| (case, true))
        .chain(BRANCH_PATH_CASES.iter().map(|case| (case, false)))
        .collect();

    let mut differences: Vec<String> = Vec::new();
    for compact in [true, false] {
        for (k, &(case, with_access)) in cases.iter().enumerate() {
            let tmp_dir = Utf8PathBuf::try_from(std::env::temp_dir())?;
            let descriptor = |kind: &str, text: String| {
                let root_file = tmp_dir
                    .join(format!("openvaf_port_flow_port_branches_{kind}_{compact}_{k}.va"));
                std::fs::write(&root_file, text)?;
                Result::<_>::Ok(compiled(&root_file, compact))
            };
            let at = format!("compact={compact} {}: {}", case.what, case.decls);
            // the references first: they compile whatever the branch of a bus port does
            let mut references = vec![("the twin", descriptor("twin", twin(case))?)];
            if with_access {
                references.push(("the port access function", descriptor("access", text(case))?));
            }
            let module = match descriptor("module", branch_text(case))? {
                Ok(module) => module,
                Err(said) => {
                    differences.push(format!("{at}: {said}"));
                    continue;
                }
            };
            for (which, reference) in references {
                let reference = match reference {
                    Ok(reference) => reference,
                    Err(said) => {
                        differences.push(format!("{at}: {which} {said}"));
                        continue;
                    }
                };
                for mfactor in [1.0, 3.0] {
                    let at = format!("{at} $mfactor={mfactor}, against {which}");
                    let compared =
                        against_twin(module, reference, (0.0, 0.0, mfactor), case.reads, &at)?;
                    let Compared::Done { unknowns: mut found, differences: wrong } = compared
                    else {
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
    }
    assert!(
        differences.is_empty(),
        "{} differences, the first of them:\n{}",
        differences.len(),
        differences[..differences.len().min(40)].join("\n")
    );
    Ok(())
}
