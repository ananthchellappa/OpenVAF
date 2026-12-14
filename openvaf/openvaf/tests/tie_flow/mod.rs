//! The flow of a potential of zero: `V(a, n) <+ 0; ... I(a, n) ...`.
//!
//! A potential of zero is a source of potential, and the flow of a source of potential is
//! what the rest of the circuit sends through it: a branch with `V(a, n) <+ 0;` whose flow
//! is read is the ammeter of the language (the input of a source that a current controls).
//!
//! Where the simulator makes one node of the two nets, there is no branch that the flow
//! could be an unknown of, and the flow was read as zero. A potential of zero stays a
//! branch (a source of 0 V with its flow as an unknown) in an instance that reads the flow
//! of that branch: one whose statements reach a probe of it at the set-up, or can reach one
//! under a condition that depends on the solution. An instance that reaches none has the
//! one node, as before: `if (r > 0) V(a, n) <+ r * I(a, n); else V(a, n) <+ 0;` reads the
//! flow where it has the resistance, and is one node where it has none.
//!
//! Only the flow of the branch of the potential of zero is that: the unnamed branch between
//! two nets and a branch that is declared between them are two branches.
//!
//! Each module is compared with the module that reads the same flow in another way (the
//! flows that leave the net behind the potential of zero through its other branches), in
//! the circuit of `port_flow`: the potentials of the terminals at the operating point and
//! the density of the noise at each terminal, with r1 at zero and above, with one device
//! and with three in parallel, with `-s` and without. And the unknowns of the instance:
//! whether the nets of the potential of zero are one node, and how many flows of branches
//! are unknowns ([`read`]), and the pairs of nodes that the descriptor has for the simulator
//! ([`collapsible`]).
//!
//! The flow of a branch that is a source of flow, beside a potential of zero between the
//! same two nets, is what is contributed to it, with the one node as well. Its unknown was
//! taken away with the one node in every instance, and the flow read zero. It is taken away
//! in the instances that reach no probe of it.

use camino::Utf8PathBuf;
use mini_harness::Result;

use crate::compile_and_load_modules;
use crate::load::{osdi_str, OsdiDescriptor, OsdiNodePair};
use crate::port_flow::{against_twin, text, Compared};

struct Pair {
    what: &'static str,
    stmts: &'static str,
    /// the same with the flow read in another way
    twin: &'static str,
    /// the nets of the potential of zero
    nets: (&'static str, &'static str),
    /// whether they are one node in the instance, with r1 at 0 and with r1 at 2
    one_node: [bool; 2],
    /// how many flows of branches are unknowns of the instance, with r1 at 0 and at 2
    flows: [usize; 2],
}

/// The rest of each module: the net n1 with a conductance with noise to b and one to c,
/// and a conductance from a to c. What flows from a to n1 leaves n1 through the first two.
const REST: &str = "I(n1, b) <+ V(n1, b) / 2.0 + white_noise(1e-18, \"w\"); \
                    I(n1, c) <+ V(n1, c) / 8.0; I(a, c) <+ V(a, c) / 4.0;";

const PAIRS: &[Pair] = &[
    Pair {
        what: "the flow of a potential of zero from a port to a net of the module",
        stmts: "V(a, n1) <+ 0.0; I(b, c) <+ 0.5 * I(a, n1);",
        twin: "V(a, n1) <+ 0.0; I(b, c) <+ 0.5 * (I(n1, b) + I(n1, c));",
        nets: ("a", "n1"),
        one_node: [false, false],
        flows: [1, 1],
    },
    Pair {
        what: "the flow in the other direction",
        stmts: "V(a, n1) <+ 0.0; I(b, c) <+ 0.5 * I(n1, a);",
        twin: "V(a, n1) <+ 0.0; I(b, c) <+ -0.5 * (I(n1, b) + I(n1, c));",
        nets: ("a", "n1"),
        one_node: [false, false],
        flows: [1, 1],
    },
    Pair {
        what: "the flow read in front of the potential of zero",
        stmts: "I(b, c) <+ 0.5 * I(a, n1); V(a, n1) <+ 0.0;",
        twin: "I(b, c) <+ 0.5 * (I(n1, b) + I(n1, c)); V(a, n1) <+ 0.0;",
        nets: ("a", "n1"),
        one_node: [false, false],
        flows: [1, 1],
    },
    Pair {
        what: "the flow in the other direction, read in front of the potential of zero",
        stmts: "I(b, c) <+ 0.5 * I(n1, a); V(a, n1) <+ 0.0;",
        twin: "I(b, c) <+ -0.5 * (I(n1, b) + I(n1, c)); V(a, n1) <+ 0.0;",
        nets: ("a", "n1"),
        one_node: [false, false],
        flows: [1, 1],
    },
    Pair {
        what: "the flow in a variable",
        stmts: "V(a, n1) <+ 0.0; ia = I(a, n1); I(b, c) <+ 0.5 * ia;",
        twin: "V(a, n1) <+ 0.0; ia = I(n1, b) + I(n1, c); I(b, c) <+ 0.5 * ia;",
        nets: ("a", "n1"),
        one_node: [false, false],
        flows: [1, 1],
    },
    // A probe is reached there whether its value is used or not: the instance has no hint,
    // and the branch has its equation (which is what it costs: two unknowns that nothing
    // reads)
    Pair {
        what: "the flow in a variable that nothing reads",
        stmts: "V(a, n1) <+ 0.0; unused = I(a, n1);",
        twin: "V(a, n1) <+ 0.0;",
        nets: ("a", "n1"),
        one_node: [false, false],
        flows: [1, 1],
    },
    Pair {
        what: "a conductance or a potential of zero, with the flow read",
        stmts: "if (r1 > 0.0) I(a, n1) <+ V(a, n1) / r1; else V(a, n1) <+ 0.0; \
                I(b, c) <+ 0.5 * I(a, n1);",
        twin: "if (r1 > 0.0) I(a, n1) <+ V(a, n1) / r1; else V(a, n1) <+ 0.0; \
               I(b, c) <+ 0.5 * (I(n1, b) + I(n1, c));",
        nets: ("a", "n1"),
        one_node: [false, false],
        flows: [1, 1],
    },
    Pair {
        what: "a resistance or a potential of zero, with the flow read",
        stmts: "if (r1 > 0.0) V(a, n1) <+ r1 * I(a, n1); else V(a, n1) <+ 0.0; \
                I(b, c) <+ 0.5 * I(a, n1);",
        twin: "if (r1 > 0.0) I(a, n1) <+ V(a, n1) / r1; else V(a, n1) <+ 0.0; \
               I(b, c) <+ 0.5 * (I(n1, b) + I(n1, c));",
        nets: ("a", "n1"),
        one_node: [false, false],
        flows: [1, 1],
    },
    // the flow is read where the branch has its resistance: one node where it has none
    Pair {
        what: "a resistance or a potential of zero",
        stmts: "if (r1 > 0.0) V(a, n1) <+ r1 * I(a, n1); else V(a, n1) <+ 0.0;",
        twin: "if (r1 > 0.0) I(a, n1) <+ V(a, n1) / r1; else V(a, n1) <+ 0.0;",
        nets: ("a", "n1"),
        one_node: [true, false],
        flows: [0, 1],
    },
    Pair {
        what: "a resistance or a potential of zero, the potential of zero first",
        stmts: "if (r1 <= 0.0) V(a, n1) <+ 0.0; else V(a, n1) <+ r1 * I(a, n1);",
        twin: "if (r1 > 0.0) I(a, n1) <+ V(a, n1) / r1; else V(a, n1) <+ 0.0;",
        nets: ("a", "n1"),
        one_node: [true, false],
        flows: [0, 1],
    },
    Pair {
        what: "the flow read under a parameter",
        stmts: "V(a, n1) <+ 0.0; if (r1 > 0.0) I(b, c) <+ 0.5 * I(a, n1);",
        twin: "V(a, n1) <+ 0.0; if (r1 > 0.0) I(b, c) <+ 0.5 * (I(n1, b) + I(n1, c));",
        nets: ("a", "n1"),
        one_node: [true, false],
        flows: [0, 1],
    },
    Pair {
        what: "the flow read under a parameter, in front of the potential of zero",
        stmts: "if (r1 > 0.0) I(b, c) <+ 0.5 * I(a, n1); V(a, n1) <+ 0.0;",
        twin: "if (r1 > 0.0) I(b, c) <+ 0.5 * (I(n1, b) + I(n1, c)); V(a, n1) <+ 0.0;",
        nets: ("a", "n1"),
        one_node: [true, false],
        flows: [0, 1],
    },
    // V(a, c) is between 0 and 2 in this circuit: read with r1 at 0
    Pair {
        what: "the flow read under a condition that depends on the solution",
        stmts: "V(a, n1) <+ 0.0; if (V(a, c) > r1) I(b, c) <+ 0.5 * I(a, n1);",
        twin: "V(a, n1) <+ 0.0; if (V(a, c) > r1) I(b, c) <+ 0.5 * (I(n1, b) + I(n1, c));",
        nets: ("a", "n1"),
        one_node: [false, false],
        flows: [1, 1],
    },
    Pair {
        what: "the flow read in a loop",
        stmts: "V(a, n1) <+ 0.0; ia = 0.0; for (k = 0; k < 2; k = k + 1) ia = ia + I(a, n1); \
                I(b, c) <+ 0.25 * ia;",
        twin: "V(a, n1) <+ 0.0; I(b, c) <+ 0.5 * (I(n1, b) + I(n1, c));",
        nets: ("a", "n1"),
        one_node: [false, false],
        flows: [1, 1],
    },
    // "contributing a flow to a branch which already has a value retained for the potential"
    // (Verilog-AMS 2023, 5.6.1.3): the nets of a potential of zero are one node and a flow
    // behind it is nothing (see `port_flow`), and the branch that stays is that
    Pair {
        what: "a flow behind the potential of zero, with the flow of the branch read",
        stmts: "V(a, n1) <+ 0.0; I(a, n1) <+ V(a, n1) / 8.0 + white_noise(1e-18, \"rs\"); \
                I(b, c) <+ 0.5 * I(a, n1);",
        twin: "V(a, n1) <+ 0.0; I(b, c) <+ 0.5 * (I(n1, b) + I(n1, c));",
        nets: ("a", "n1"),
        one_node: [false, false],
        flows: [1, 1],
    },
    Pair {
        what: "a conductance or a potential of zero with noise behind it, with the flow read",
        stmts: "if (r1 > 0.0) I(a, n1) <+ V(a, n1) / r1; else V(a, n1) <+ 0.0; \
                I(a, n1) <+ white_noise(1e-18, \"rs\"); I(b, c) <+ 0.5 * I(a, n1);",
        twin: "if (r1 > 0.0) I(a, n1) <+ V(a, n1) / r1 + white_noise(1e-18, \"rs\"); \
               else V(a, n1) <+ 0.0; I(b, c) <+ 0.5 * (I(n1, b) + I(n1, c));",
        nets: ("a", "n1"),
        one_node: [false, false],
        flows: [1, 1],
    },
    // a flow of zero opens the branch, as everywhere: the flow of the open branch is zero
    Pair {
        what: "a flow of zero behind the potential of zero, with the flow of the branch read",
        stmts: "V(a, n1) <+ 0.0; if (r1 > 0.0) I(a, n1) <+ 0.0; I(b, c) <+ 0.5 * I(a, n1);",
        twin: "if (r1 > 0.0) I(a, n1) <+ 0.0; else V(a, n1) <+ 0.0; \
               I(b, c) <+ 0.5 * (I(n1, b) + I(n1, c));",
        nets: ("a", "n1"),
        one_node: [false, false],
        flows: [1, 1],
    },
    Pair {
        what: "a branch that is declared",
        stmts: "V(br) <+ 0.0; I(b, c) <+ 0.5 * I(br);",
        twin: "V(br) <+ 0.0; I(b, c) <+ 0.5 * (I(n1, b) + I(n1, c));",
        nets: ("a", "n1"),
        one_node: [false, false],
        flows: [1, 1],
    },
    // two branches between a and n1: the flow of the one that is no potential of zero
    Pair {
        what: "the flow of the unnamed branch beside a declared branch with a potential of zero",
        stmts: "V(br) <+ 0.0; I(a, n1) <+ V(a, n1) / 8.0 + 0.125; I(b, c) <+ 0.5 * I(a, n1);",
        twin: "V(br) <+ 0.0; I(b, c) <+ 0.5 * 0.125;",
        nets: ("a", "n1"),
        one_node: [true, true],
        flows: [1, 1],
    },
    Pair {
        what: "the flow of a declared branch beside the unnamed branch with a potential of zero",
        stmts: "V(a, n1) <+ 0.0; I(br) <+ V(br) / 8.0 + 0.125; I(b, c) <+ 0.5 * I(br);",
        twin: "V(a, n1) <+ 0.0; I(b, c) <+ 0.5 * 0.125;",
        nets: ("a", "n1"),
        one_node: [true, true],
        flows: [1, 1],
    },
    // its unknown is taken away with the one node in an instance that reaches no probe of it
    Pair {
        what: "the flow of a branch beside a potential of zero, read under a parameter",
        stmts: "V(br) <+ 0.0; I(a, n1) <+ V(a, n1) / 8.0 + 0.125; \
                if (r1 > 0.0) I(b, c) <+ 0.5 * I(a, n1);",
        twin: "V(br) <+ 0.0; if (r1 > 0.0) I(b, c) <+ 0.5 * 0.125;",
        nets: ("a", "n1"),
        one_node: [true, true],
        flows: [0, 1],
    },
    Pair {
        what: "the flow of a branch beside a potential of zero, read in front of it under a \
               parameter",
        stmts: "if (r1 > 0.0) I(b, c) <+ 0.5 * I(br); I(br) <+ V(br) / 8.0 + 0.125; \
                V(a, n1) <+ 0.0;",
        twin: "V(a, n1) <+ 0.0; if (r1 > 0.0) I(b, c) <+ 0.5 * 0.125;",
        nets: ("a", "n1"),
        one_node: [true, true],
        flows: [0, 1],
    },
    Pair {
        what: "the flow of a branch that is declared in the other direction, beside a \
               potential of zero, read under a parameter",
        stmts: "V(a, n1) <+ 0.0; I(rb) <+ V(rb) / 8.0 + 0.125; \
                if (r1 > 0.0) I(b, c) <+ 0.5 * I(rb);",
        twin: "V(a, n1) <+ 0.0; if (r1 > 0.0) I(b, c) <+ 0.5 * 0.125;",
        nets: ("a", "n1"),
        one_node: [true, true],
        flows: [0, 1],
    },
    // not known at the set-up: the unknown stays
    Pair {
        what: "the flow of a branch beside a potential of zero, read under a condition that \
               depends on the solution",
        stmts: "V(br) <+ 0.0; I(a, n1) <+ V(a, n1) / 8.0 + 0.125; \
                if (V(a, c) > r1) I(b, c) <+ 0.5 * I(a, n1);",
        twin: "V(br) <+ 0.0; if (V(a, c) > r1) I(b, c) <+ 0.5 * 0.125;",
        nets: ("a", "n1"),
        one_node: [true, true],
        flows: [1, 1],
    },
    // the potential of zero under a parameter as well: one node where it holds
    Pair {
        what: "the flow of a branch beside a potential of zero under a parameter",
        stmts: "if (r1 > 0.0) I(br) <+ V(br) / r1; else V(br) <+ 0.0; \
                I(a, n1) <+ V(a, n1) / 8.0 + 0.125; I(b, c) <+ 0.5 * I(a, n1);",
        twin: "if (r1 > 0.0) I(br) <+ V(br) / r1; else V(br) <+ 0.0; \
               I(b, c) <+ 0.5 * (V(a, n1) / 8.0 + 0.125); I(a, n1) <+ V(a, n1) / 8.0 + 0.125;",
        nets: ("a", "n1"),
        one_node: [true, false],
        flows: [1, 1],
    },
    // the potential of zero stays a branch for its own flow: two nodes, and the flow of the
    // branch beside it is an unknown whether it is read or not
    Pair {
        what: "the flow of a potential of zero, and the flow of a branch beside it under a \
               parameter",
        stmts: "V(br) <+ 0.0; I(a, n1) <+ V(a, n1) / 8.0 + 0.125; I(b, c) <+ 0.5 * I(br); \
                if (r1 > 0.0) ia = I(a, n1);",
        twin: "V(br) <+ 0.0; I(b, c) <+ 0.5 * (I(n1, b) + I(n1, c) - 0.125);",
        nets: ("a", "n1"),
        one_node: [false, false],
        flows: [2, 2],
    },
    // each flow read where the other is not: with r1 above zero the potential of zero is a
    // branch, and the branch beside it has its flow as an unknown that nothing reads
    Pair {
        what: "the flow of a potential of zero under a parameter, and the flow of a branch \
               beside it where that is not read",
        stmts: "V(br) <+ 0.0; I(a, n1) <+ V(a, n1) / 8.0 + 0.125; \
                if (r1 > 0.0) I(b, c) <+ 0.5 * I(br); else ia = I(a, n1);",
        twin: "V(br) <+ 0.0; if (r1 > 0.0) I(b, c) <+ 0.5 * (I(n1, b) + I(n1, c) - 0.125);",
        nets: ("a", "n1"),
        one_node: [true, false],
        flows: [1, 2],
    },
    // A potential of zero between two ports stays a branch where the flow into one of them
    // is read (see `port_flow`): the simulator has no pair for it, and none for the flow
    // of the branch beside it. The flow into a is an unknown as well.
    Pair {
        what: "the flow of a branch beside a potential of zero that stays a branch for the \
               flow into a port",
        stmts: "ia = I(<a>); V(pb) <+ 0.0; I(a, b) <+ V(a, b) / 8.0 + 0.125; \
                if (r1 > 0.0) I(n1, c) <+ 0.5 * I(a, b);",
        twin: "ia = I(<a>); V(pb) <+ 0.0; if (r1 > 0.0) I(n1, c) <+ 0.5 * 0.125;",
        nets: ("a", "b"),
        one_node: [false, false],
        flows: [3, 3],
    },
    // The noise network of the BSIM4 of VACASK: branches from a net to the reference node,
    // a potential of zero there unless the network is used, and the flows read where it
    // is. What g1 sends into n2 leaves it through g2.
    Pair {
        what: "a network at a net that is at the reference node unless it is used",
        stmts: "if (r1 > 0.0) begin I(g1) <+ white_noise(1e-18, \"n\"); \
                I(b, c) <+ 0.5 * I(g2); end else V(n2) <+ 0.0; I(g2) <+ V(n2) / 4.0;",
        twin: "if (r1 > 0.0) I(b, c) <+ white_noise(0.25e-18, \"n\");",
        nets: ("n2", "gnd"),
        one_node: [true, false],
        flows: [0, 1],
    },
    // what flows from n1 to n2 leaves n2 to the reference node, less what comes from a
    Pair {
        what: "between two nets of the module",
        stmts: "V(n1, n2) <+ 0.0; I(a, n2) <+ V(a, n2) / 2.0; I(n2) <+ V(n2) / 8.0; \
                I(b, c) <+ 0.5 * I(n1, n2);",
        twin: "V(n1, n2) <+ 0.0; I(a, n2) <+ V(a, n2) / 2.0; I(n2) <+ V(n2) / 8.0; \
               I(b, c) <+ 0.5 * (I(n2) - I(a, n2));",
        nets: ("n1", "n2"),
        one_node: [false, false],
        flows: [1, 1],
    },
    Pair {
        what: "between two nets of the module, under a parameter",
        stmts: "if (r1 > 0.0) I(n1, n2) <+ V(n1, n2) / r1; else V(n1, n2) <+ 0.0; \
                I(a, n2) <+ V(a, n2) / 2.0; I(n2) <+ V(n2) / 8.0; I(b, c) <+ 0.5 * I(n1, n2);",
        twin: "if (r1 > 0.0) I(n1, n2) <+ V(n1, n2) / r1; else V(n1, n2) <+ 0.0; \
               I(a, n2) <+ V(a, n2) / 2.0; I(n2) <+ V(n2) / 8.0; \
               I(b, c) <+ 0.5 * (I(n2) - I(a, n2));",
        nets: ("n1", "n2"),
        one_node: [false, false],
        flows: [1, 1],
    },
    // what flows from n2 to the reference node comes from a
    Pair {
        what: "from a net of the module to the reference node",
        stmts: "V(n2) <+ 0.0; I(a, n2) <+ V(a, n2) / 2.0; I(b, c) <+ 0.5 * I(n2);",
        twin: "V(n2) <+ 0.0; I(a, n2) <+ V(a, n2) / 2.0; I(b, c) <+ 0.5 * I(a, n2);",
        nets: ("n2", "gnd"),
        one_node: [false, false],
        flows: [1, 1],
    },
    Pair {
        what: "from a net of the module to the reference node, read under a parameter",
        stmts: "V(n2) <+ 0.0; I(a, n2) <+ V(a, n2) / 2.0; \
                if (r1 > 0.0) I(b, c) <+ 0.5 * I(n2);",
        twin: "V(n2) <+ 0.0; I(a, n2) <+ V(a, n2) / 2.0; \
               if (r1 > 0.0) I(b, c) <+ 0.5 * I(a, n2);",
        nets: ("n2", "gnd"),
        one_node: [true, false],
        flows: [0, 1],
    },
    // two potentials of zero in a row: each has its flow
    Pair {
        what: "two potentials of zero in a row, the flow of each read",
        stmts: "V(a, n2) <+ 0.0; V(n2, n1) <+ 0.0; I(n2) <+ V(n2) / 8.0; \
                I(b, c) <+ 0.5 * I(a, n2) - 0.25 * I(n2, n1);",
        twin: "V(a, n2) <+ 0.0; V(n2, n1) <+ 0.0; I(n2) <+ V(n2) / 8.0; \
               I(b, c) <+ 0.5 * (I(n1, b) + I(n1, c) + I(n2)) - 0.25 * (I(n1, b) + I(n1, c));",
        nets: ("n1", "n2"),
        one_node: [false, false],
        flows: [2, 2],
    },
    Pair {
        what: "two potentials of zero in a row, the flow of the second one read",
        stmts: "V(a, n2) <+ 0.0; V(n2, n1) <+ 0.0; I(n2) <+ V(n2) / 8.0; \
                I(b, c) <+ 0.5 * I(n2, n1);",
        twin: "V(a, n2) <+ 0.0; V(n2, n1) <+ 0.0; I(n2) <+ V(n2) / 8.0; \
               I(b, c) <+ 0.5 * (I(n1, b) + I(n1, c));",
        nets: ("a", "n1"),
        one_node: [false, false],
        flows: [1, 1],
    },
];

/// The declarations of the modules: the branches that the statements name
const DECLS: &str = "branch (a, n1) br; branch (n1, a) rb; branch (a, b) pb; branch (a) ga; \
                     branch (n2) g1; branch (n2) g2; integer k; real unused;";

/// What the statements are, and the pairs of nodes that the simulator can make one node of,
/// as the descriptor has them (a flow with the reference node: its unknown is taken away).
/// The net n2 has no branch in most of the modules, and is at the reference node there.
const COLLAPSIBLE: &[(&str, &str, &[&str])] = &[
    (
        "the flow of a potential of zero, read in every instance",
        "V(a, n1) <+ 0.0; I(b, c) <+ 0.5 * I(a, n1);",
        &["(n2, gnd)"],
    ),
    (
        "the flow of a potential of zero, read under a parameter",
        "V(a, n1) <+ 0.0; if (r1 > 0.0) I(b, c) <+ 0.5 * I(a, n1);",
        &["(a, n1)", "(flow(a,n1), gnd)", "(n2, gnd)"],
    ),
    (
        "the flow of a potential of zero, read under a condition that depends on the solution",
        "V(a, n1) <+ 0.0; if (V(a, c) > r1) I(b, c) <+ 0.5 * I(a, n1);",
        &["(n2, gnd)"],
    ),
    (
        "the flow of a branch beside a potential of zero, read under a parameter",
        "V(br) <+ 0.0; I(a, n1) <+ V(a, n1) / 8.0 + 0.125; \
         if (r1 > 0.0) I(b, c) <+ 0.5 * I(a, n1);",
        &["(a, n1)", "(flow(a,n1), gnd)", "(n2, gnd)"],
    ),
    (
        "the flow of a branch beside a potential of zero, read in every instance",
        "V(br) <+ 0.0; I(a, n1) <+ V(a, n1) / 8.0 + 0.125; I(b, c) <+ 0.5 * I(a, n1);",
        &["(a, n1)", "(n2, gnd)"],
    ),
    (
        "the flow of a branch beside a potential of zero, read under a condition that depends \
         on the solution",
        "V(br) <+ 0.0; I(a, n1) <+ V(a, n1) / 8.0 + 0.125; \
         if (V(a, c) > r1) I(b, c) <+ 0.5 * I(a, n1);",
        &["(a, n1)", "(n2, gnd)"],
    ),
    (
        "the flow of a branch beside a potential of zero from a net of the module to the \
         reference node",
        "V(g1) <+ 0.0; I(g2) <+ V(g2) / 8.0 + 0.125; if (r1 > 0.0) I(b, c) <+ 0.5 * I(g2); \
         I(a, n2) <+ V(a, n2) / 2.0;",
        &["(flow(g2), gnd)", "(n2, gnd)"],
    ),
    // A simulator that makes no node of two terminals takes a node of the module that is
    // the flow of a branch between them, and that is the reference node while the pair is
    // on, for the flow of the potential of zero: the flow of a source of flow is no such
    // node
    (
        "the flow of a branch beside a potential of zero between two ports",
        "V(pb) <+ 0.0; I(a, b) <+ V(a, b) / 8.0 + 0.125; \
         if (r1 > 0.0) I(n1, c) <+ 0.5 * I(a, b);",
        &["(a, b)", "(n2, gnd)"],
    ),
    (
        "the flow of a branch beside a potential of zero from a port to the reference node",
        "V(ga) <+ 0.0; I(a) <+ V(a) / 8.0 + 0.125; if (r1 > 0.0) I(b, c) <+ 0.5 * I(a);",
        &["(a, gnd)", "(n2, gnd)"],
    ),
    // the flow of the potential of zero itself is such a node
    (
        "the flow of a potential of zero between two ports, read under a parameter",
        "V(a, b) <+ 0.0; if (r1 > 0.0) I(n1, c) <+ 0.5 * I(a, b);",
        &["(a, b)", "(flow(a,b), gnd)", "(n2, gnd)"],
    ),
];

/// The pairs of the descriptor
pub fn collapsible() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    let mut differences: Vec<String> = Vec::new();
    for (k, (what, stmts, expected)) in COLLAPSIBLE.iter().enumerate() {
        for compact in [true, false] {
            let tmp_dir = Utf8PathBuf::try_from(std::env::temp_dir())?;
            let root_file = tmp_dir.join(format!("openvaf_tie_flow_pairs_{compact}_{k}.va"));
            std::fs::write(&root_file, text(DECLS, &format!("{stmts} {REST}")))?;
            let libs = compile_and_load_modules(&root_file, compact);
            let desc = libs.iter().find(|desc| unsafe { osdi_str(desc.name) } == "pf").unwrap();
            let names: Vec<&str> =
                desc.nodes().iter().map(|node| unsafe { osdi_str(node.name) }).collect();
            let mut found: Vec<String> = desc
                .collapsible()
                .iter()
                .map(|&OsdiNodePair { node_1, node_2 }| {
                    let lo = if node_2 == u32::MAX { "gnd" } else { names[node_2 as usize] };
                    format!("({}, {lo})", names[node_1 as usize])
                })
                .collect();
            found.sort_unstable();
            if found != *expected {
                differences.push(format!(
                    "compact={compact} {what}: {stmts}: the pairs are {found:?}, expected \
                     {expected:?}"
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

pub fn read() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    let mut differences: Vec<String> = Vec::new();
    let mut by_pair: Vec<(&str, usize)> = Vec::new();
    for (k, pair) in PAIRS.iter().enumerate() {
        let before = differences.len();
        for compact in [true, false] {
            let tmp_dir = Utf8PathBuf::try_from(std::env::temp_dir())?;
            let descriptor = |kind: &str, stmts: &str| -> Result<&'static OsdiDescriptor> {
                let root_file = tmp_dir.join(format!("openvaf_tie_flow_{kind}_{compact}_{k}.va"));
                std::fs::write(&root_file, text(DECLS, &format!("{stmts} {REST}")))?;
                let libs = compile_and_load_modules(&root_file, compact);
                Ok(libs.iter().find(|desc| unsafe { osdi_str(desc.name) } == "pf").unwrap())
            };
            let module = descriptor("module", pair.stmts)?;
            let reference = descriptor("twin", pair.twin)?;
            let expected = [0.0, 2.0].into_iter().zip(pair.one_node).zip(pair.flows);
            for ((r1, one_node), flows) in expected {
                for mfactor in [1.0, 3.0] {
                    let at = format!(
                        "compact={compact} r1={r1} $mfactor={mfactor} {}: {}",
                        pair.what, pair.stmts
                    );
                    match against_twin(module, reference, (r1, 0.0, mfactor), &[], &at)? {
                        Compared::Done { unknowns, differences: wrong } => {
                            differences.extend(wrong);
                            if unknowns.is_empty() {
                                continue;
                            }
                            let gone =
                                |net: &str| net != "gnd" && !unknowns.iter().any(|it| *it == net);
                            let found = gone(pair.nets.0) || gone(pair.nets.1);
                            if found != one_node {
                                let (hi, lo) = pair.nets;
                                differences.push(format!(
                                    "{at}: {hi} and {lo} are {} (the unknowns: {unknowns:?})",
                                    if found { "one node" } else { "two nodes" }
                                ));
                            }
                            let found =
                                unknowns.iter().filter(|it| it.starts_with("flow(")).count();
                            if found != flows {
                                differences.push(format!(
                                    "{at}: {found} flows are unknowns, expected {flows} (the \
                                     unknowns: {unknowns:?})"
                                ));
                            }
                        }
                        Compared::NoOperatingPoint => {
                            differences.push(format!("{at}: the circuit has no operating point"))
                        }
                    }
                }
            }
        }
        if differences.len() > before {
            by_pair.push((pair.what, differences.len() - before));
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
        differences[..differences.len().min(40)].join("\n")
    );
    Ok(())
}
