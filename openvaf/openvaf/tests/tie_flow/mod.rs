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
//!
//! The flow of a branch that is a source of potential, beside a potential of zero of another
//! branch between the same two nets, is what its equation gives with a potential of zero
//! across it: `V(a, n) <+ 0; V(br) <+ r * I(br) + e;` has `-e / r` in `I(br)`. Its unknown
//! was taken away with the one node as well, whichever branch the potential of zero belongs
//! to, and the flow read zero. It is taken away in the instances in which the branch itself
//! is the potential of zero ([`beside`], [`beside_pairs`]), also where two branches between
//! the same two nets can each be that ([`two_ties`], [`two_ties_pairs`]). Equations that
//! cannot hold (`V(a, n) <+ 0; V(br) <+ 5;`) keep the unknown ([`no_solution`]). A branch
//! with the reference node at both ends is such a branch as well ([`reference_node`]).
//!
//! A branch whose potential of zero is not known at the set-up, beside another branch with
//! a potential of zero: where it is reached and is all that the branch is, the flow of the
//! branch is zero on the one node ([`later`]). Where a source of potential is contributed
//! to the branch in the same evaluation, the branch is that source ([`later_source`],
//! [`later_source_solved`], [`later_source_instance`], and in more forms [`later_more`]). A
//! flow behind the potential of zero leaves it what the branch is ([`later_flow_behind`]).
//! One node through more than one potential of zero is a recorded limit ([`later_chain`]).
//!
//! Which of this an instance has is the state of the last call of its set-up: a simulator
//! calls the set-up again for another temperature or another value of a parameter, and may
//! keep what an earlier call has marked ([`setups`], in more modules and behind more calls
//! [`setups_more`], in the module of an instance and in two instances of one module
//! [`setups_instances`], and in the solved circuit [`setups_solved`]).

use camino::Utf8PathBuf;
use mini_harness::Result;
use stdx::iter::zip;

use crate::compile_and_load_modules;
use crate::ddt::{solve, Cx};
use crate::load::{osdi_str, EvalFlags, OsdiDescriptor, OsdiInstance, OsdiModel, OsdiNodePair};
use crate::mock_sim::MockSimulation;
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

/// A module with a source of potential beside a potential of zero, in the circuit of
/// `port_flow`, against the module with the flow written out
struct Beside {
    what: &'static str,
    stmts: &'static str,
    /// the same with the flow written out
    twin: &'static str,
    /// the nets of the potential of zero
    nets: (&'static str, &'static str),
    /// values of r1 and r2, each with whether the nets are one node in that instance, and
    /// with the flows of branches that are its unknowns, in the order of their names
    settings: &'static [Setting],
}

type Setting = (f64, f64, bool, &'static [&'static str]);

/// The declarations of these modules
const BESIDE_DECLS: &str = "branch (a, n1) br, tie, b1, b2; branch (n1, a) rb; \
                            branch (n1, n1) lp; branch (a, b) pb, pt; branch (a) ga; \
                            branch (n2) g1, g2;";

/// One instance, with the two nets as one node and the flow of `br` as an unknown
const ONE_NODE: &[Setting] = &[(0.0, 0.0, true, &["flow(br)"])];

// The flow of `V(br) <+ r * I(br) + e;` with a potential of zero across the branch is
// -e / r. Each module puts a multiple of it into the branch from b to c, which makes it
// 0.5 A or less there whatever its size is: the potentials of the terminals tell it from
// zero. The twin has the number.
const BESIDE: &[Beside] = &[
    // 2 kOhm and 2 mV: -1 uA
    Beside {
        what: "a source of potential beside the unnamed potential of zero",
        stmts: "V(a, n1) <+ 0.0; V(br) <+ 2e3 * I(br) + 2e-3; I(b, c) <+ 0.5e6 * I(br);",
        twin: "V(a, n1) <+ 0.0; I(b, c) <+ 0.5e6 * (-1e-6);",
        nets: ("a", "n1"),
        settings: ONE_NODE,
    },
    Beside {
        what: "beside the unnamed potential of zero in the other direction",
        stmts: "V(n1, a) <+ 0.0; V(br) <+ 2e3 * I(br) + 2e-3; I(b, c) <+ 0.5e6 * I(br);",
        twin: "V(n1, a) <+ 0.0; I(b, c) <+ 0.5e6 * (-1e-6);",
        nets: ("a", "n1"),
        settings: ONE_NODE,
    },
    Beside {
        what: "a source of potential that is declared in the other direction",
        stmts: "V(a, n1) <+ 0.0; V(rb) <+ 2e3 * I(rb) + 2e-3; I(b, c) <+ 0.5e6 * I(rb);",
        twin: "V(a, n1) <+ 0.0; I(b, c) <+ 0.5e6 * (-1e-6);",
        nets: ("a", "n1"),
        settings: &[(0.0, 0.0, true, &["flow(rb)"])],
    },
    // the flow of `tie` goes with the node
    Beside {
        what: "beside a declared branch with a potential of zero",
        stmts: "V(tie) <+ 0.0; V(br) <+ 2e3 * I(br) + 2e-3; I(b, c) <+ 0.5e6 * I(br);",
        twin: "V(tie) <+ 0.0; I(b, c) <+ 0.5e6 * (-1e-6);",
        nets: ("a", "n1"),
        settings: ONE_NODE,
    },
    Beside {
        what: "beside a branch that is declared in the other direction, with a potential of \
               zero",
        stmts: "V(rb) <+ 0.0; V(br) <+ 2e3 * I(br) + 2e-3; I(b, c) <+ 0.5e6 * I(br);",
        twin: "V(rb) <+ 0.0; I(b, c) <+ 0.5e6 * (-1e-6);",
        nets: ("a", "n1"),
        settings: ONE_NODE,
    },
    Beside {
        what: "the flow read first and the potential of zero last",
        stmts: "I(b, c) <+ 0.5e6 * I(br); V(br) <+ 2e3 * I(br) + 2e-3; V(a, n1) <+ 0.0;",
        twin: "I(b, c) <+ 0.5e6 * (-1e-6); V(a, n1) <+ 0.0;",
        nets: ("a", "n1"),
        settings: ONE_NODE,
    },
    // 1 mOhm and -3 V: 3 kA
    Beside {
        what: "a flow of 3 kA",
        stmts: "V(a, n1) <+ 0.0; V(br) <+ 1e-3 * I(br) - 3.0; I(b, c) <+ 1e-4 * I(br);",
        twin: "V(a, n1) <+ 0.0; I(b, c) <+ 1e-4 * 3e3;",
        nets: ("a", "n1"),
        settings: ONE_NODE,
    },
    // 1 GOhm and 5 uV: -5 fA
    Beside {
        what: "a flow of -5 fA",
        stmts: "V(a, n1) <+ 0.0; V(br) <+ 1e9 * I(br) + 5e-6; I(b, c) <+ 1e14 * I(br);",
        twin: "V(a, n1) <+ 0.0; I(b, c) <+ 1e14 * (-5e-15);",
        nets: ("a", "n1"),
        settings: ONE_NODE,
    },
    // 2 Ohm and -0.5 V: 0.25 A
    Beside {
        what: "a flow of 0.25 A",
        stmts: "V(a, n1) <+ 0.0; V(br) <+ 2.0 * I(br) - 0.5; I(b, c) <+ 0.5 * I(br);",
        twin: "V(a, n1) <+ 0.0; I(b, c) <+ 0.5 * 0.25;",
        nets: ("a", "n1"),
        settings: ONE_NODE,
    },
    // no flow, and the unknown is there
    Beside {
        what: "a resistance alone",
        stmts: "V(a, n1) <+ 0.0; V(br) <+ 2e3 * I(br); I(b, c) <+ 0.5e6 * I(br);",
        twin: "V(a, n1) <+ 0.0;",
        nets: ("a", "n1"),
        settings: ONE_NODE,
    },
    // 2 Ohm and 0.25 V: -0.125 A where the nets are one node. With the conductance between
    // them the source of potential has what is across it.
    Beside {
        what: "beside a potential of zero under a parameter",
        stmts: "if (r1 > 0.0) I(a, n1) <+ V(a, n1) / r1; else V(a, n1) <+ 0.0; \
                V(br) <+ 2.0 * I(br) + 0.25; I(b, c) <+ 0.5 * I(br);",
        twin: "if (r1 > 0.0) begin I(a, n1) <+ V(a, n1) / r1 + (V(a, n1) - 0.25) / 2.0; \
               I(b, c) <+ 0.5 * (V(a, n1) - 0.25) / 2.0; end \
               else begin V(a, n1) <+ 0.0; I(b, c) <+ 0.5 * (-0.125); end",
        nets: ("a", "n1"),
        settings: &[(0.0, 0.0, true, &["flow(br)"]), (2.0, 0.0, false, &["flow(br)"])],
    },
    Beside {
        what: "from a net of the module to the reference node",
        stmts: "V(n2) <+ 0.0; V(g1) <+ 2e3 * I(g1) + 2e-3; I(b, c) <+ 0.5e6 * I(g1); \
                I(a, n2) <+ V(a, n2) / 2.0;",
        twin: "V(n2) <+ 0.0; I(b, c) <+ 0.5e6 * (-1e-6); I(a, n2) <+ V(a, n2) / 2.0;",
        nets: ("n2", "gnd"),
        settings: &[(0.0, 0.0, true, &["flow(g1)"])],
    },
    Beside {
        what: "to the reference node, beside a declared branch with a potential of zero",
        stmts: "V(g2) <+ 0.0; V(g1) <+ 2e3 * I(g1) + 2e-3; I(b, c) <+ 0.5e6 * I(g1); \
                I(a, n2) <+ V(a, n2) / 2.0;",
        twin: "V(g2) <+ 0.0; I(b, c) <+ 0.5e6 * (-1e-6); I(a, n2) <+ V(a, n2) / 2.0;",
        nets: ("n2", "gnd"),
        settings: &[(0.0, 0.0, true, &["flow(g1)"])],
    },
    // The unnamed branch is a flow probe, with a potential of zero: one node where its
    // flow is not read. Where it is read the probe has what comes to n1 less the flow of
    // `br`.
    Beside {
        what: "beside a flow probe that is read under a parameter",
        stmts: "ia = 0.0; if (r1 > 0.0) ia = I(a, n1); V(br) <+ 2.0 * I(br) + 0.25; \
                I(b, c) <+ 0.5 * I(br) + 0.25 * ia;",
        twin: "V(a, n1) <+ 0.0; ia = 0.0; if (r1 > 0.0) ia = I(n1, b) + I(n1, c) + 0.125; \
               I(b, c) <+ 0.5 * (-0.125) + 0.25 * ia;",
        nets: ("a", "n1"),
        settings: &[
            (0.0, 0.0, true, &["flow(br)"]),
            (2.0, 0.0, false, &["flow(a,n1)", "flow(br)"]),
        ],
    },
    // the potential of zero stays a branch for its own flow in the instances that read it
    Beside {
        what: "beside a potential of zero whose flow is read as well",
        stmts: "V(tie) <+ 0.0; V(br) <+ 2.0 * I(br) + 0.25; \
                I(b, c) <+ 0.5 * I(br) + 0.25 * I(tie);",
        twin: "V(tie) <+ 0.0; \
               I(b, c) <+ 0.5 * (-0.125) + 0.25 * (I(n1, b) + I(n1, c) + 0.125);",
        nets: ("a", "n1"),
        settings: &[(0.0, 0.0, false, &["flow(br)", "flow(tie)"])],
    },
    Beside {
        what: "beside a potential of zero whose flow is read under a parameter",
        stmts: "V(tie) <+ 0.0; V(br) <+ 2.0 * I(br) + 0.25; I(b, c) <+ 0.5 * I(br); \
                if (r1 > 0.0) I(b, c) <+ 0.25 * I(tie);",
        twin: "V(tie) <+ 0.0; I(b, c) <+ 0.5 * (-0.125); \
               if (r1 > 0.0) I(b, c) <+ 0.25 * (I(n1, b) + I(n1, c) + 0.125);",
        nets: ("a", "n1"),
        settings: &[(0.0, 0.0, true, &["flow(br)"]), (2.0, 0.0, false, &["flow(br)", "flow(tie)"])],
    },
    // 4 Ohm and -1 V: 0.25 A
    Beside {
        what: "two sources of potential beside one potential of zero",
        stmts: "V(a, n1) <+ 0.0; V(br) <+ 2.0 * I(br) + 0.25; V(rb) <+ 4.0 * I(rb) - 1.0; \
                I(b, c) <+ 0.5 * I(br) + 0.5 * I(rb);",
        twin: "V(a, n1) <+ 0.0; I(b, c) <+ 0.5 * (-0.125) + 0.5 * 0.25;",
        nets: ("a", "n1"),
        settings: &[(0.0, 0.0, true, &["flow(br)", "flow(rb)"])],
    },
    // a source of flow of 0.125 A where it is no source of potential
    Beside {
        what: "a branch that is a source of potential or a source of flow",
        stmts: "V(a, n1) <+ 0.0; if (r1 > 0.0) V(br) <+ 2.0 * I(br) + 0.25; \
                else I(br) <+ V(br) / 8.0 + 0.125; I(b, c) <+ 0.5 * I(br);",
        twin: "V(a, n1) <+ 0.0; if (r1 > 0.0) I(b, c) <+ 0.5 * (-0.125); \
               else I(b, c) <+ 0.5 * 0.125;",
        nets: ("a", "n1"),
        settings: &[(0.0, 0.0, true, &["flow(br)"]), (2.0, 0.0, true, &["flow(br)"])],
    },
    Beside {
        what: "a source of potential with a time derivative",
        stmts: "V(a, n1) <+ 0.0; V(br) <+ 2.0 * I(br) + 0.25 + ddt(1e-3 * I(br)); \
                I(b, c) <+ 0.5 * I(br);",
        twin: "V(a, n1) <+ 0.0; I(b, c) <+ 0.5 * (-0.125);",
        nets: ("a", "n1"),
        settings: ONE_NODE,
    },
    // the noise of the potential is in the flow: half of it for each ohm, and a quarter of
    // its power from b to c
    Beside {
        what: "a source of potential with noise",
        stmts: "V(a, n1) <+ 0.0; V(br) <+ 2.0 * I(br) + 0.25 + white_noise(4e-18, \"vn\"); \
                I(b, c) <+ 0.5 * I(br);",
        twin: "V(a, n1) <+ 0.0; I(b, c) <+ 0.5 * (-0.125) + white_noise(0.25e-18, \"vn\");",
        nets: ("a", "n1"),
        settings: ONE_NODE,
    },
    // the flow is -0.125 A for each volt between a and c
    Beside {
        what: "a source of potential that another potential controls",
        stmts: "V(a, n1) <+ 0.0; V(br) <+ 2.0 * I(br) + 0.25 * V(a, c); \
                I(b, c) <+ 0.5 * I(br);",
        twin: "V(a, n1) <+ 0.0; I(b, c) <+ 0.5 * (-0.125 * V(a, c));",
        nets: ("a", "n1"),
        settings: ONE_NODE,
    },
    // As before: no potential of zero, and a branch from a net to itself, which has no
    // potential across it either
    Beside {
        what: "a source of potential without a potential of zero",
        stmts: "V(br) <+ 2.0 * I(br) + 0.25; I(b, c) <+ 0.5 * I(br);",
        twin: "I(a, n1) <+ (V(a, n1) - 0.25) / 2.0; I(b, c) <+ 0.5 * (V(a, n1) - 0.25) / 2.0;",
        nets: ("a", "n1"),
        settings: &[(0.0, 0.0, false, &["flow(br)"])],
    },
    Beside {
        what: "a source of potential from a net to itself",
        stmts: "V(lp) <+ 2e3 * I(lp) + 2e-3; I(b, c) <+ 0.5e6 * I(lp);",
        twin: "I(b, c) <+ 0.5e6 * (-1e-6);",
        nets: ("a", "n1"),
        settings: &[(0.0, 0.0, false, &["flow(lp)"])],
    },
];

// Two branches between the same two nets that are each a potential of zero under a
// parameter (r1 above zero for the first, r2 for the second) and a source of potential
// otherwise: 2 Ohm and 0.25 V, and 4 Ohm and -1 V. With one of them the potential of zero,
// the other one has -0.125 A, or 0.25 A. With both, the nets are one node and nothing is
// read. With neither, each has what is across it.
const TWO_TIES: &[Beside] = &[
    Beside {
        what: "two branches that are each a source of potential or a potential of zero",
        stmts: "if (r1 > 0.0) V(b1) <+ 0.0; \
                else begin V(b1) <+ 2.0 * I(b1) + 0.25; I(b, c) <+ 0.5 * I(b1); end \
                if (r2 > 0.0) V(b2) <+ 0.0; \
                else begin V(b2) <+ 4.0 * I(b2) - 1.0; I(b, c) <+ 0.25 * I(b2); end",
        twin: "if (r1 > 0.0 || r2 > 0.0) V(a, n1) <+ 0.0; \
               else I(a, n1) <+ (V(a, n1) - 0.25) / 2.0 + (V(a, n1) + 1.0) / 4.0; \
               if (r1 <= 0.0) I(b, c) <+ 0.5 * (r2 > 0.0 ? -0.125 : (V(a, n1) - 0.25) / 2.0); \
               if (r2 <= 0.0) I(b, c) <+ 0.25 * (r1 > 0.0 ? 0.25 : (V(a, n1) + 1.0) / 4.0);",
        nets: ("a", "n1"),
        settings: &[
            (0.0, 0.0, false, &["flow(b1)", "flow(b2)"]),
            (2.0, 0.0, true, &["flow(b2)"]),
            (0.0, 2.0, true, &["flow(b1)"]),
            (2.0, 2.0, true, &[]),
        ],
    },
    Beside {
        what: "the second of the two declared in the other direction",
        stmts: "if (r1 > 0.0) V(b1) <+ 0.0; \
                else begin V(b1) <+ 2.0 * I(b1) + 0.25; I(b, c) <+ 0.5 * I(b1); end \
                if (r2 > 0.0) V(rb) <+ 0.0; \
                else begin V(rb) <+ 4.0 * I(rb) - 1.0; I(b, c) <+ 0.25 * I(rb); end",
        twin: "if (r1 > 0.0 || r2 > 0.0) V(a, n1) <+ 0.0; \
               else begin I(a, n1) <+ (V(a, n1) - 0.25) / 2.0; \
               I(n1, a) <+ (V(n1, a) + 1.0) / 4.0; end \
               if (r1 <= 0.0) I(b, c) <+ 0.5 * (r2 > 0.0 ? -0.125 : (V(a, n1) - 0.25) / 2.0); \
               if (r2 <= 0.0) I(b, c) <+ 0.25 * (r1 > 0.0 ? 0.25 : (V(n1, a) + 1.0) / 4.0);",
        nets: ("a", "n1"),
        settings: &[
            (0.0, 0.0, false, &["flow(b1)", "flow(rb)"]),
            (2.0, 0.0, true, &["flow(rb)"]),
            (0.0, 2.0, true, &["flow(b1)"]),
            (2.0, 2.0, true, &[]),
        ],
    },
    Beside {
        what: "the first of the two the unnamed branch",
        stmts: "if (r1 > 0.0) V(a, n1) <+ 0.0; \
                else begin V(a, n1) <+ 2.0 * I(a, n1) + 0.25; I(b, c) <+ 0.5 * I(a, n1); end \
                if (r2 > 0.0) V(b2) <+ 0.0; \
                else begin V(b2) <+ 4.0 * I(b2) - 1.0; I(b, c) <+ 0.25 * I(b2); end",
        twin: "if (r1 > 0.0 || r2 > 0.0) V(b1) <+ 0.0; \
               else I(b1) <+ (V(b1) - 0.25) / 2.0 + (V(b1) + 1.0) / 4.0; \
               if (r1 <= 0.0) I(b, c) <+ 0.5 * (r2 > 0.0 ? -0.125 : (V(b1) - 0.25) / 2.0); \
               if (r2 <= 0.0) I(b, c) <+ 0.25 * (r1 > 0.0 ? 0.25 : (V(b1) + 1.0) / 4.0);",
        nets: ("a", "n1"),
        settings: &[
            (0.0, 0.0, false, &["flow(a,n1)", "flow(b2)"]),
            (2.0, 0.0, true, &["flow(b2)"]),
            (0.0, 2.0, true, &["flow(a,n1)"]),
            (2.0, 2.0, true, &[]),
        ],
    },
    Beside {
        what: "two such branches from a net of the module to the reference node",
        stmts: "if (r1 > 0.0) V(g1) <+ 0.0; \
                else begin V(g1) <+ 2.0 * I(g1) + 0.25; I(b, c) <+ 0.5 * I(g1); end \
                if (r2 > 0.0) V(g2) <+ 0.0; \
                else begin V(g2) <+ 4.0 * I(g2) - 1.0; I(b, c) <+ 0.25 * I(g2); end \
                I(a, n2) <+ V(a, n2) / 2.0;",
        twin: "if (r1 > 0.0 || r2 > 0.0) V(n2) <+ 0.0; \
               else I(n2) <+ (V(n2) - 0.25) / 2.0 + (V(n2) + 1.0) / 4.0; \
               if (r1 <= 0.0) I(b, c) <+ 0.5 * (r2 > 0.0 ? -0.125 : (V(n2) - 0.25) / 2.0); \
               if (r2 <= 0.0) I(b, c) <+ 0.25 * (r1 > 0.0 ? 0.25 : (V(n2) + 1.0) / 4.0); \
               I(a, n2) <+ V(a, n2) / 2.0;",
        nets: ("n2", "gnd"),
        settings: &[
            (0.0, 0.0, false, &["flow(g1)", "flow(g2)"]),
            (2.0, 0.0, true, &["flow(g2)"]),
            (0.0, 2.0, true, &["flow(g1)"]),
            (2.0, 2.0, true, &[]),
        ],
    },
    // a third branch that is a source of potential in every instance: 8 Ohm and 2 V,
    // -0.25 A where the nets are one node
    Beside {
        what: "two such branches and a source of potential beside them",
        stmts: "if (r1 > 0.0) V(b1) <+ 0.0; \
                else begin V(b1) <+ 2.0 * I(b1) + 0.25; I(b, c) <+ 0.5 * I(b1); end \
                if (r2 > 0.0) V(b2) <+ 0.0; \
                else begin V(b2) <+ 4.0 * I(b2) - 1.0; I(b, c) <+ 0.25 * I(b2); end \
                V(br) <+ 8.0 * I(br) + 2.0; I(b, c) <+ 0.125 * I(br);",
        twin: "if (r1 > 0.0 || r2 > 0.0) V(a, n1) <+ 0.0; \
               else I(a, n1) <+ (V(a, n1) - 0.25) / 2.0 + (V(a, n1) + 1.0) / 4.0 \
               + (V(a, n1) - 2.0) / 8.0; \
               if (r1 <= 0.0) I(b, c) <+ 0.5 * (r2 > 0.0 ? -0.125 : (V(a, n1) - 0.25) / 2.0); \
               if (r2 <= 0.0) I(b, c) <+ 0.25 * (r1 > 0.0 ? 0.25 : (V(a, n1) + 1.0) / 4.0); \
               I(b, c) <+ 0.125 * ((r1 > 0.0 || r2 > 0.0) ? -0.25 : (V(a, n1) - 2.0) / 8.0);",
        nets: ("a", "n1"),
        settings: &[
            (0.0, 0.0, false, &["flow(b1)", "flow(b2)", "flow(br)"]),
            (2.0, 0.0, true, &["flow(b2)", "flow(br)"]),
            (0.0, 2.0, true, &["flow(b1)", "flow(br)"]),
            (2.0, 2.0, true, &["flow(br)"]),
        ],
    },
    // The flow of the second one read in every instance: where it is the potential of zero
    // it stays a branch for that flow, which is what comes to n1 less the flow of the
    // first. Where both are a potential of zero, the hint of the first one makes the one
    // node, and the second one is a potential of zero there: its flow goes with the node.
    Beside {
        what: "two such branches, the flow of the second one read in every instance",
        stmts: "if (r1 > 0.0) V(b1) <+ 0.0; \
                else begin V(b1) <+ 2.0 * I(b1) + 0.25; I(b, c) <+ 0.5 * I(b1); end \
                if (r2 > 0.0) V(b2) <+ 0.0; else V(b2) <+ 4.0 * I(b2) - 1.0; \
                I(b, c) <+ 0.25 * I(b2);",
        twin: "if (r1 > 0.0 || r2 > 0.0) V(a, n1) <+ 0.0; \
               else I(a, n1) <+ (V(a, n1) - 0.25) / 2.0 + (V(a, n1) + 1.0) / 4.0; \
               if (r1 <= 0.0) I(b, c) <+ 0.5 * (r2 > 0.0 ? -0.125 : (V(a, n1) - 0.25) / 2.0); \
               if (r1 <= 0.0) I(b, c) <+ 0.25 * (r2 > 0.0 ? I(n1, b) + I(n1, c) + 0.125 \
               : (V(a, n1) + 1.0) / 4.0); \
               else if (r2 <= 0.0) I(b, c) <+ 0.25 * 0.25;",
        nets: ("a", "n1"),
        settings: &[
            (0.0, 0.0, false, &["flow(b1)", "flow(b2)"]),
            (2.0, 0.0, true, &["flow(b2)"]),
            (0.0, 2.0, false, &["flow(b1)", "flow(b2)"]),
            (2.0, 2.0, true, &[]),
        ],
    },
    // The potential of zero of the second one under a condition that depends on the
    // solution (V(a, c) is between 0 and 2 in this circuit: it holds with r2 at 0, and not
    // with r2 at 5). That is not known at the set-up, so the unknown of its flow stays in
    // every instance: where the first one is the potential of zero and the second one a
    // source of potential, it has 0.25 A. Where both are a potential of zero, the nets are
    // one node by the first one, and the flow of the second one is zero: its equation says
    // so there (see [`LATER`]).
    Beside {
        what: "two such branches, the potential of zero of the second one not known at the \
               set-up",
        stmts: "if (r1 > 0.0) V(b1) <+ 0.0; \
                else begin V(b1) <+ 2.0 * I(b1) + 0.25; I(b, c) <+ 0.5 * I(b1); end \
                if (V(a, c) > r2) V(b2) <+ 0.0; \
                else begin V(b2) <+ 4.0 * I(b2) - 1.0; I(b, c) <+ 0.25 * I(b2); end",
        twin: "if (r1 > 0.0 || r2 < 1.0) V(a, n1) <+ 0.0; \
               else I(a, n1) <+ (V(a, n1) - 0.25) / 2.0 + (V(a, n1) + 1.0) / 4.0; \
               if (r1 <= 0.0) I(b, c) <+ 0.5 * (r2 < 1.0 ? -0.125 : (V(a, n1) - 0.25) / 2.0); \
               if (r2 >= 1.0) I(b, c) <+ 0.25 * (r1 > 0.0 ? 0.25 : (V(a, n1) + 1.0) / 4.0);",
        nets: ("a", "n1"),
        settings: &[
            (0.0, 5.0, false, &["flow(b1)", "flow(b2)"]),
            (2.0, 5.0, true, &["flow(b2)"]),
            (0.0, 0.0, false, &["flow(b1)", "flow(b2)"]),
            (2.0, 0.0, true, &["flow(b2)"]),
        ],
    },
    // As before: the flows of both read in every instance, so each stays a branch where it
    // is the potential of zero, and no instance has the one node. (With both a potential
    // of zero the two are sources of 0 V side by side, and the equations of the two flows
    // are the same one: that setting is not held here.)
    Beside {
        what: "two such branches, the flows of both read in every instance",
        stmts: "if (r1 > 0.0) V(b1) <+ 0.0; else V(b1) <+ 2.0 * I(b1) + 0.25; \
                if (r2 > 0.0) V(b2) <+ 0.0; else V(b2) <+ 4.0 * I(b2) - 1.0; \
                I(b, c) <+ 0.5 * I(b1) + 0.25 * I(b2);",
        twin: "if (r1 > 0.0 || r2 > 0.0) V(a, n1) <+ 0.0; \
               else I(a, n1) <+ (V(a, n1) - 0.25) / 2.0 + (V(a, n1) + 1.0) / 4.0; \
               ia = I(n1, b) + I(n1, c); \
               I(b, c) <+ 0.5 * (r1 > 0.0 ? ia - 0.25 \
               : (r2 > 0.0 ? -0.125 : (V(a, n1) - 0.25) / 2.0)) \
               + 0.25 * (r2 > 0.0 ? ia + 0.125 : (r1 > 0.0 ? 0.25 : (V(a, n1) + 1.0) / 4.0));",
        nets: ("a", "n1"),
        settings: &[
            (0.0, 0.0, false, &["flow(b1)", "flow(b2)"]),
            (2.0, 0.0, false, &["flow(b1)", "flow(b2)"]),
            (0.0, 2.0, false, &["flow(b1)", "flow(b2)"]),
        ],
    },
];

/// What the statements are, the pairs of nodes that the descriptor has for the simulator
/// (see [`COLLAPSIBLE`]), and for values of r1 and r2 those of them that the set-up of the
/// instance marks
type Marks = (&'static str, &'static str, &'static [&'static str], &'static [Marked]);

type Marked = (f64, f64, &'static [&'static str]);

// The flow of the source of potential has no pair: nothing takes its unknown away. Between
// two ports too, where a simulator that makes no node of two terminals has the pair of the
// two for the potential of zero, and no flow of the module that it could take for the flow
// of it.
const BESIDE_PAIRS: &[Marks] = &[
    (
        "a source of potential beside the unnamed potential of zero",
        "V(a, n1) <+ 0.0; V(br) <+ 2e3 * I(br) + 2e-3; I(b, c) <+ 0.5e6 * I(br);",
        &["(a, n1)", "(n2, gnd)"],
        &[(0.0, 0.0, &["(a, n1)", "(n2, gnd)"])],
    ),
    (
        "beside the unnamed potential of zero in the other direction",
        "V(n1, a) <+ 0.0; V(br) <+ 2e3 * I(br) + 2e-3; I(b, c) <+ 0.5e6 * I(br);",
        &["(n1, a)", "(n2, gnd)"],
        &[(0.0, 0.0, &["(n1, a)", "(n2, gnd)"])],
    ),
    (
        "beside a declared branch with a potential of zero",
        "V(tie) <+ 0.0; V(br) <+ 2e3 * I(br) + 2e-3; I(b, c) <+ 0.5e6 * I(br);",
        &["(a, n1)", "(n2, gnd)"],
        &[(0.0, 0.0, &["(a, n1)", "(n2, gnd)"])],
    ),
    (
        "between two ports, beside the unnamed potential of zero",
        "V(a, b) <+ 0.0; V(pb) <+ 2e3 * I(pb) + 2e-3; I(n1, c) <+ 0.5e6 * I(pb);",
        &["(a, b)", "(n2, gnd)"],
        &[(0.0, 0.0, &["(a, b)", "(n2, gnd)"])],
    ),
    (
        "between two ports, beside a declared branch with a potential of zero",
        "V(pt) <+ 0.0; V(pb) <+ 2e3 * I(pb) + 2e-3; I(n1, c) <+ 0.5e6 * I(pb);",
        &["(a, b)", "(n2, gnd)"],
        &[(0.0, 0.0, &["(a, b)", "(n2, gnd)"])],
    ),
    (
        "beside a potential of zero under a parameter",
        "if (r1 > 0.0) I(a, n1) <+ V(a, n1) / r1; else V(a, n1) <+ 0.0; \
         V(br) <+ 2.0 * I(br) + 0.25; I(b, c) <+ 0.5 * I(br);",
        &["(a, n1)", "(n2, gnd)"],
        &[(0.0, 0.0, &["(a, n1)", "(n2, gnd)"]), (2.0, 0.0, &["(n2, gnd)"])],
    ),
    (
        "from a net of the module to the reference node",
        "V(n2) <+ 0.0; V(g1) <+ 2e3 * I(g1) + 2e-3; I(b, c) <+ 0.5e6 * I(g1); \
         I(a, n2) <+ V(a, n2) / 2.0;",
        &["(n2, gnd)"],
        &[(0.0, 0.0, &["(n2, gnd)"])],
    ),
    (
        "from a port to the reference node",
        "V(a) <+ 0.0; V(ga) <+ 2e3 * I(ga) + 2e-3; I(b, c) <+ 0.5e6 * I(ga);",
        &["(a, gnd)", "(n2, gnd)"],
        &[(0.0, 0.0, &["(a, gnd)", "(n2, gnd)"])],
    ),
    // the flow probe has the pair of its own flow, for the instances that do not read it
    (
        "beside a flow probe that is read under a parameter",
        "ia = 0.0; if (r1 > 0.0) ia = I(a, n1); V(br) <+ 2.0 * I(br) + 0.25; \
         I(b, c) <+ 0.5 * I(br) + 0.25 * ia;",
        &["(a, n1)", "(flow(a,n1), gnd)", "(n2, gnd)"],
        &[(0.0, 0.0, &["(a, n1)", "(flow(a,n1), gnd)", "(n2, gnd)"]), (2.0, 0.0, &["(n2, gnd)"])],
    ),
    (
        "beside a potential of zero whose flow is read under a parameter",
        "V(tie) <+ 0.0; V(br) <+ 2.0 * I(br) + 0.25; I(b, c) <+ 0.5 * I(br); \
         if (r1 > 0.0) I(b, c) <+ 0.25 * I(tie);",
        &["(a, n1)", "(flow(tie), gnd)", "(n2, gnd)"],
        &[(0.0, 0.0, &["(a, n1)", "(flow(tie), gnd)", "(n2, gnd)"]), (2.0, 0.0, &["(n2, gnd)"])],
    ),
    (
        "a branch that is a source of potential or a source of flow",
        "V(a, n1) <+ 0.0; if (r1 > 0.0) V(br) <+ 2.0 * I(br) + 0.25; \
         else I(br) <+ V(br) / 8.0 + 0.125; I(b, c) <+ 0.5 * I(br);",
        &["(a, n1)", "(n2, gnd)"],
        &[(0.0, 0.0, &["(a, n1)", "(n2, gnd)"]), (2.0, 0.0, &["(a, n1)", "(n2, gnd)"])],
    ),
    // As before: the flow of a branch that is the potential of zero itself has its pair,
    // which is marked with the pair of the nets
    (
        "a resistance or a potential of zero",
        "if (r1 > 0.0) V(br) <+ r1 * I(br); else V(br) <+ 0.0;",
        &["(a, n1)", "(flow(br), gnd)", "(n2, gnd)"],
        &[(0.0, 0.0, &["(a, n1)", "(flow(br), gnd)", "(n2, gnd)"]), (2.0, 0.0, &["(n2, gnd)"])],
    ),
    (
        "a resistance or a potential of zero between two ports",
        "if (r1 > 0.0) V(pb) <+ r1 * I(pb); else V(pb) <+ 0.0;",
        &["(a, b)", "(flow(pb), gnd)", "(n2, gnd)"],
        &[(0.0, 0.0, &["(a, b)", "(flow(pb), gnd)", "(n2, gnd)"]), (2.0, 0.0, &["(n2, gnd)"])],
    ),
];

// The descriptor has the pair of each flow, as before. The set-up marks the pair of a flow
// where that branch is the potential of zero, and not where the other one is.
const TWO_TIES_PAIRS: &[Marks] = &[
    (
        "two branches that are each a source of potential or a potential of zero",
        "if (r1 > 0.0) V(b1) <+ 0.0; else V(b1) <+ 2.0 * I(b1) + 0.25; \
         if (r2 > 0.0) V(b2) <+ 0.0; else V(b2) <+ 4.0 * I(b2) - 1.0;",
        &["(a, n1)", "(flow(b1), gnd)", "(flow(b2), gnd)", "(n2, gnd)"],
        &[
            (0.0, 0.0, &["(n2, gnd)"]),
            (2.0, 0.0, &["(a, n1)", "(flow(b1), gnd)", "(n2, gnd)"]),
            (0.0, 2.0, &["(a, n1)", "(flow(b2), gnd)", "(n2, gnd)"]),
            (2.0, 2.0, &["(a, n1)", "(flow(b1), gnd)", "(flow(b2), gnd)", "(n2, gnd)"]),
        ],
    ),
    (
        "two such branches between two ports",
        "if (r1 > 0.0) V(pb) <+ 0.0; else V(pb) <+ 2.0 * I(pb) + 0.25; \
         if (r2 > 0.0) V(pt) <+ 0.0; else V(pt) <+ 4.0 * I(pt) - 1.0;",
        &["(a, b)", "(flow(pb), gnd)", "(flow(pt), gnd)", "(n2, gnd)"],
        &[
            (0.0, 0.0, &["(n2, gnd)"]),
            (2.0, 0.0, &["(a, b)", "(flow(pb), gnd)", "(n2, gnd)"]),
            (0.0, 2.0, &["(a, b)", "(flow(pt), gnd)", "(n2, gnd)"]),
            (2.0, 2.0, &["(a, b)", "(flow(pb), gnd)", "(flow(pt), gnd)", "(n2, gnd)"]),
        ],
    ),
    (
        "two such branches and a source of potential beside them",
        "if (r1 > 0.0) V(b1) <+ 0.0; else V(b1) <+ 2.0 * I(b1) + 0.25; \
         if (r2 > 0.0) V(b2) <+ 0.0; else V(b2) <+ 4.0 * I(b2) - 1.0; \
         V(br) <+ 8.0 * I(br) + 2.0;",
        &["(a, n1)", "(flow(b1), gnd)", "(flow(b2), gnd)", "(n2, gnd)"],
        &[
            (0.0, 0.0, &["(n2, gnd)"]),
            (2.0, 0.0, &["(a, n1)", "(flow(b1), gnd)", "(n2, gnd)"]),
            (0.0, 2.0, &["(a, n1)", "(flow(b2), gnd)", "(n2, gnd)"]),
            (2.0, 2.0, &["(a, n1)", "(flow(b1), gnd)", "(flow(b2), gnd)", "(n2, gnd)"]),
        ],
    ),
    // the pair of the flow of the second one is in the list and is marked in no instance
    (
        "two such branches, the potential of zero of the second one not known at the set-up",
        "if (r1 > 0.0) V(b1) <+ 0.0; else V(b1) <+ 2.0 * I(b1) + 0.25; \
         if (V(a, c) > r2) V(b2) <+ 0.0; else V(b2) <+ 4.0 * I(b2) - 1.0;",
        &["(a, n1)", "(flow(b1), gnd)", "(flow(b2), gnd)", "(n2, gnd)"],
        &[
            (0.0, 0.0, &["(n2, gnd)"]),
            (2.0, 0.0, &["(a, n1)", "(flow(b1), gnd)", "(n2, gnd)"]),
            (2.0, 5.0, &["(a, n1)", "(flow(b1), gnd)", "(n2, gnd)"]),
        ],
    ),
];

/// A branch whose potential of zero stands under a condition of the solution: the row of
/// its flow at given values of the unknowns
struct Later {
    what: &'static str,
    /// the statements, which a blank joins
    stmts: &'static [&'static str],
    /// the flow of that branch
    flow: &'static str,
    rows: &'static [LaterRow],
}

/// Values of r1 and r2, the flows of branches that are unknowns of that instance in the
/// order of their names, the residual of the row, and its derivatives that are not zero
type LaterRow = (f64, f64, &'static [&'static str], f64, &'static [(&'static str, f64)]);

/// The first of the two branches of most of these modules: a potential of zero with r1
/// above zero, 2 Ohm and 0.25 V otherwise
const FIRST: &str = "if (r1 > 0.0) V(b1) <+ 0.0; \
                     else begin V(b1) <+ 2.0 * I(b1) + 0.25; I(b, c) <+ 0.5 * I(b1); end";

/// The source of potential that the second one is where it is no potential of zero: 4 Ohm
/// and -1 V
const SECOND: &str = "else begin V(b2) <+ 4.0 * I(b2) - 1.0; I(b, c) <+ 0.25 * I(b2); end";

// The row of the flow of the second branch, with a at 0.5 V, b at 0.25 V, c at 0 V, n1 at
// 0.125 V, n2 at 0.0625 V, that flow at 0.75 A and every other flow at 1 A. The potential
// of zero of the branch holds with r2 at 0 (V(a, c) and I(a, c) are above it) and not with
// r2 at 5.
//
// Where it holds and the set-up has marked the pair of the two nets (the other branch is
// the potential of zero of this instance), the row is the flow itself: 0.75, and 1 for the
// flow. (It was the potential across the branch, which the one node has not: no residual
// and no derivative, an equation `0 = 0` for an unknown that no other row has.) Where the
// pair is not marked the row is the potential across the branch, as before: the flow is
// what the circuit sends through a source of 0 V. Where it does not hold the row is that
// of the source of potential: 4 * 0.75 - 1 less what is across the branch.
const LATER_ONE_NODE: &[LaterRow] = &[
    (2.0, 0.0, &["flow(b2)"], 0.75, &[("flow(b2)", 1.0)]),
    (2.0, 5.0, &["flow(b2)"], 2.0, &[("flow(b2)", 4.0)]),
    (0.0, 0.0, &["flow(b1)", "flow(b2)"], -0.375, &[("a", -1.0), ("n1", 1.0)]),
    (0.0, 5.0, &["flow(b1)", "flow(b2)"], 1.625, &[("a", -1.0), ("flow(b2)", 4.0), ("n1", 1.0)]),
];

/// One node in every instance
const LATER_ALWAYS: &[LaterRow] = &[
    (0.0, 0.0, &["flow(b2)"], 0.75, &[("flow(b2)", 1.0)]),
    (0.0, 5.0, &["flow(b2)"], 2.0, &[("flow(b2)", 4.0)]),
];

/// Two nodes in every instance: as before
const LATER_TWO_NODES: &[LaterRow] = &[
    (0.0, 0.0, &["flow(b2)"], -0.375, &[("a", -1.0), ("n1", 1.0)]),
    (0.0, 5.0, &["flow(b2)"], 1.625, &[("a", -1.0), ("flow(b2)", 4.0), ("n1", 1.0)]),
];

const LATER: &[Later] = &[
    Later {
        what: "the potential of zero of the second branch under a condition of a potential",
        stmts: &[FIRST, "if (V(a, c) > r2) V(b2) <+ 0.0;", SECOND],
        flow: "flow(b2)",
        rows: LATER_ONE_NODE,
    },
    Later {
        what: "that branch first in the source",
        stmts: &["if (V(a, c) > r2) V(b2) <+ 0.0;", SECOND, FIRST],
        flow: "flow(b2)",
        rows: LATER_ONE_NODE,
    },
    Later {
        what: "under a condition of a flow",
        stmts: &[FIRST, "if (I(a, c) > r2) V(b2) <+ 0.0;", SECOND],
        flow: "flow(b2)",
        rows: &[
            (2.0, 0.0, &["flow(a,c)", "flow(b2)"], 0.75, &[("flow(b2)", 1.0)]),
            (2.0, 5.0, &["flow(a,c)", "flow(b2)"], 2.0, &[("flow(b2)", 4.0)]),
            (0.0, 0.0, &["flow(a,c)", "flow(b1)", "flow(b2)"], -0.375, &[("a", -1.0), ("n1", 1.0)]),
            (
                0.0,
                5.0,
                &["flow(a,c)", "flow(b1)", "flow(b2)"],
                1.625,
                &[("a", -1.0), ("flow(b2)", 4.0), ("n1", 1.0)],
            ),
        ],
    },
    // from n1 to a: 0.375 V less across it
    Later {
        what: "that branch declared in the other direction",
        stmts: &[
            FIRST,
            "if (V(a, c) > r2) V(rb) <+ 0.0; \
             else begin V(rb) <+ 4.0 * I(rb) - 1.0; I(b, c) <+ 0.25 * I(rb); end",
        ],
        flow: "flow(rb)",
        rows: &[
            (2.0, 0.0, &["flow(rb)"], 0.75, &[("flow(rb)", 1.0)]),
            (2.0, 5.0, &["flow(rb)"], 2.0, &[("flow(rb)", 4.0)]),
            (0.0, 0.0, &["flow(b1)", "flow(rb)"], 0.375, &[("a", 1.0), ("n1", -1.0)]),
            (
                0.0,
                5.0,
                &["flow(b1)", "flow(rb)"],
                2.375,
                &[("a", 1.0), ("flow(rb)", 4.0), ("n1", -1.0)],
            ),
        ],
    },
    Later {
        what: "the first branch declared in the other direction",
        stmts: &[
            "if (r1 > 0.0) V(rb) <+ 0.0; \
             else begin V(rb) <+ 2.0 * I(rb) + 0.25; I(b, c) <+ 0.5 * I(rb); end \
             if (V(a, c) > r2) V(b2) <+ 0.0;",
            SECOND,
        ],
        flow: "flow(b2)",
        rows: &[
            (2.0, 0.0, &["flow(b2)"], 0.75, &[("flow(b2)", 1.0)]),
            (2.0, 5.0, &["flow(b2)"], 2.0, &[("flow(b2)", 4.0)]),
            (0.0, 0.0, &["flow(b2)", "flow(rb)"], -0.375, &[("a", -1.0), ("n1", 1.0)]),
            (
                0.0,
                5.0,
                &["flow(b2)", "flow(rb)"],
                1.625,
                &[("a", -1.0), ("flow(b2)", 4.0), ("n1", 1.0)],
            ),
        ],
    },
    Later {
        what: "beside a declared branch with a potential of zero in every instance",
        stmts: &["V(tie) <+ 0.0; if (V(a, c) > r2) V(b2) <+ 0.0;", SECOND],
        flow: "flow(b2)",
        rows: LATER_ALWAYS,
    },
    Later {
        what: "beside the unnamed potential of zero",
        stmts: &["V(a, n1) <+ 0.0; if (V(a, c) > r2) V(b2) <+ 0.0;", SECOND],
        flow: "flow(b2)",
        rows: LATER_ALWAYS,
    },
    Later {
        what: "beside the unnamed potential of zero in the other direction, which is last",
        stmts: &["if (V(a, c) > r2) V(b2) <+ 0.0;", SECOND, "V(n1, a) <+ 0.0;"],
        flow: "flow(b2)",
        rows: LATER_ALWAYS,
    },
    // n2 at 0.0625 V
    Later {
        what: "two such branches from a net of the module to the reference node",
        stmts: &["if (r1 > 0.0) V(g1) <+ 0.0; \
                 else begin V(g1) <+ 2.0 * I(g1) + 0.25; I(b, c) <+ 0.5 * I(g1); end \
                 if (V(a, c) > r2) V(g2) <+ 0.0; \
                 else begin V(g2) <+ 4.0 * I(g2) - 1.0; I(b, c) <+ 0.25 * I(g2); end \
                 I(a, n2) <+ V(a, n2) / 2.0;"],
        flow: "flow(g2)",
        rows: &[
            (2.0, 0.0, &["flow(g2)"], 0.75, &[("flow(g2)", 1.0)]),
            (2.0, 5.0, &["flow(g2)"], 2.0, &[("flow(g2)", 4.0)]),
            (0.0, 0.0, &["flow(g1)", "flow(g2)"], -0.0625, &[("n2", -1.0)]),
            (0.0, 5.0, &["flow(g1)", "flow(g2)"], 1.9375, &[("flow(g2)", 4.0), ("n2", -1.0)]),
        ],
    },
    // The harness makes no node of two terminals: a and b stay two unknowns, 0.25 V apart.
    // The set-up has marked their pair all the same, and the simulator joins them.
    Later {
        what: "two such branches between two ports",
        stmts: &["if (r1 > 0.0) V(pb) <+ 0.0; \
                 else begin V(pb) <+ 2.0 * I(pb) + 0.25; I(n1, c) <+ 0.5 * I(pb); end \
                 if (V(a, c) > r2) V(pt) <+ 0.0; \
                 else begin V(pt) <+ 4.0 * I(pt) - 1.0; I(n1, c) <+ 0.25 * I(pt); end"],
        flow: "flow(pt)",
        rows: &[
            (2.0, 0.0, &["flow(pt)"], 0.75, &[("flow(pt)", 1.0)]),
            (2.0, 5.0, &["flow(pt)"], 1.75, &[("a", -1.0), ("b", 1.0), ("flow(pt)", 4.0)]),
            (0.0, 0.0, &["flow(pb)", "flow(pt)"], -0.25, &[("a", -1.0), ("b", 1.0)]),
            (
                0.0,
                5.0,
                &["flow(pb)", "flow(pt)"],
                1.75,
                &[("a", -1.0), ("b", 1.0), ("flow(pt)", 4.0)],
            ),
        ],
    },
    // The hint of the first one is withdrawn where its flow is read: the set-up marks no
    // pair there, the first one stays a branch, and the row of the second one is the
    // potential across it, as before.
    Later {
        what: "beside a potential of zero whose flow is read in every instance",
        stmts: &[
            "V(tie) <+ 0.0; I(b, c) <+ 0.25 * I(tie); if (V(a, c) > r2) V(b2) <+ 0.0;",
            SECOND,
        ],
        flow: "flow(b2)",
        rows: &[
            (0.0, 0.0, &["flow(b2)", "flow(tie)"], -0.375, &[("a", -1.0), ("n1", 1.0)]),
            (
                0.0,
                5.0,
                &["flow(b2)", "flow(tie)"],
                1.625,
                &[("a", -1.0), ("flow(b2)", 4.0), ("n1", 1.0)],
            ),
        ],
    },
    Later {
        what: "beside a potential of zero whose flow is read under a parameter",
        stmts: &[
            "V(tie) <+ 0.0; if (r1 > 0.0) I(b, c) <+ 0.25 * I(tie); \
             if (V(a, c) > r2) V(b2) <+ 0.0;",
            SECOND,
        ],
        flow: "flow(b2)",
        rows: &[
            (0.0, 0.0, &["flow(b2)"], 0.75, &[("flow(b2)", 1.0)]),
            (0.0, 5.0, &["flow(b2)"], 2.0, &[("flow(b2)", 4.0)]),
            (2.0, 0.0, &["flow(b2)", "flow(tie)"], -0.375, &[("a", -1.0), ("n1", 1.0)]),
        ],
    },
    // a flow of zero behind the potential of zero opens the first one: no hint there
    Later {
        what: "beside a potential of zero that a flow of zero opens under a parameter",
        stmts: &[
            "V(tie) <+ 0.0; if (r1 > 0.0) I(tie) <+ 0.0; if (V(a, c) > r2) V(b2) <+ 0.0;",
            SECOND,
        ],
        flow: "flow(b2)",
        rows: &[
            (0.0, 0.0, &["flow(b2)"], 0.75, &[("flow(b2)", 1.0)]),
            (2.0, 0.0, &["flow(b2)"], -0.375, &[("a", -1.0), ("n1", 1.0)]),
        ],
    },
    // As before: no other potential of zero between the two nets, or none that is known at
    // the set-up. The nets are two nodes in every instance.
    Later {
        what: "a single branch with a potential of zero under a condition of the solution",
        stmts: &["if (V(a, c) > r2) V(b2) <+ 0.0;", SECOND],
        flow: "flow(b2)",
        rows: LATER_TWO_NODES,
    },
    Later {
        what: "two branches with a potential of zero under conditions of the solution",
        stmts: &[
            "if (V(a, c) > r1) V(b1) <+ 0.0; \
             else begin V(b1) <+ 2.0 * I(b1) + 0.25; I(b, c) <+ 0.5 * I(b1); end \
             if (V(a, c) > r2) V(b2) <+ 0.0;",
            SECOND,
        ],
        flow: "flow(b2)",
        rows: &[
            (0.0, 0.0, &["flow(b1)", "flow(b2)"], -0.375, &[("a", -1.0), ("n1", 1.0)]),
            (
                0.0,
                5.0,
                &["flow(b1)", "flow(b2)"],
                1.625,
                &[("a", -1.0), ("flow(b2)", 4.0), ("n1", 1.0)],
            ),
        ],
    },
];

/// Each module against its twin for each of its settings, with one device and with three
/// in parallel, with `-s` and without: what differs. `tag` tells the files of one test
/// from those of another.
fn beside_differences(cases: &[Beside], decls: &str, tag: &str) -> Result<Differences> {
    let mut differences: Vec<String> = Vec::new();
    let mut by_case: Vec<(&str, usize)> = Vec::new();
    for (k, case) in cases.iter().enumerate() {
        let before = differences.len();
        for compact in [true, false] {
            let tmp_dir = Utf8PathBuf::try_from(std::env::temp_dir())?;
            let descriptor = |kind: &str, stmts: &str| -> Result<&'static OsdiDescriptor> {
                let root_file =
                    tmp_dir.join(format!("openvaf_tie_flow_{tag}_{kind}_{compact}_{k}.va"));
                std::fs::write(&root_file, text(decls, &format!("{stmts} {REST}")))?;
                let libs = compile_and_load_modules(&root_file, compact);
                Ok(libs.iter().find(|desc| unsafe { osdi_str(desc.name) } == "pf").unwrap())
            };
            let module = descriptor("module", case.stmts)?;
            let reference = descriptor("twin", case.twin)?;
            for &(r1, r2, one_node, flows) in case.settings {
                for mfactor in [1.0, 3.0] {
                    let at = format!(
                        "compact={compact} r1={r1} r2={r2} $mfactor={mfactor} {}: {}",
                        case.what, case.stmts
                    );
                    match against_twin(module, reference, (r1, r2, mfactor), &[], &at)? {
                        Compared::Done { unknowns, differences: wrong } => {
                            differences.extend(wrong);
                            if unknowns.is_empty() {
                                continue;
                            }
                            let gone =
                                |net: &str| net != "gnd" && !unknowns.iter().any(|it| *it == net);
                            let found = gone(case.nets.0) || gone(case.nets.1);
                            if found != one_node {
                                let (hi, lo) = case.nets;
                                differences.push(format!(
                                    "{at}: {hi} and {lo} are {} (the unknowns: {unknowns:?})",
                                    if found { "one node" } else { "two nodes" }
                                ));
                            }
                            let mut found: Vec<&str> = unknowns
                                .iter()
                                .copied()
                                .filter(|it| it.starts_with("flow("))
                                .collect();
                            found.sort_unstable();
                            if found != flows {
                                differences.push(format!(
                                    "{at}: the flows {found:?} are unknowns, expected {flows:?}"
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
            by_case.push((case.what, differences.len() - before));
        }
    }
    Ok((differences, by_case))
}

/// The pairs of the descriptor of each module, and those that the set-up of an instance
/// marks for each of its settings, with `-s` and without: what differs
fn pairs_differences(cases: &[Marks], decls: &str, tag: &str) -> Result<Differences> {
    let mut differences: Vec<String> = Vec::new();
    let mut by_case: Vec<(&str, usize)> = Vec::new();
    for (k, (what, stmts, expected, settings)) in cases.iter().enumerate() {
        let before = differences.len();
        for compact in [true, false] {
            let tmp_dir = Utf8PathBuf::try_from(std::env::temp_dir())?;
            let root_file = tmp_dir.join(format!("openvaf_tie_flow_{tag}_pairs_{compact}_{k}.va"));
            std::fs::write(&root_file, text(decls, &format!("{stmts} {REST}")))?;
            let libs = compile_and_load_modules(&root_file, compact);
            let desc = libs.iter().find(|desc| unsafe { osdi_str(desc.name) } == "pf").unwrap();
            let names: Vec<&str> =
                desc.nodes().iter().map(|node| unsafe { osdi_str(node.name) }).collect();
            let name = |&OsdiNodePair { node_1, node_2 }: &OsdiNodePair| {
                let lo = if node_2 == u32::MAX { "gnd" } else { names[node_2 as usize] };
                format!("({}, {lo})", names[node_1 as usize])
            };
            let mut found: Vec<String> = desc.collapsible().iter().map(name).collect();
            found.sort_unstable();
            if found != *expected {
                differences.push(format!(
                    "compact={compact} {what}: {stmts}: the pairs are {found:?}, expected \
                     {expected:?}"
                ));
            }
            for &(r1, r2, marked) in *settings {
                let model = desc.new_model();
                model.set_real_param(desc.param_id("r1"), r1);
                model.set_real_param(desc.param_id("r2"), r2);
                model.process_params()?;
                let mut instance = model.new_instance();
                instance.process_params(&model, desc.num_terminals, 300.0)?;
                let on = desc.collapsible().iter().zip(instance.collapsed());
                let mut found: Vec<String> =
                    on.filter(|(_, on)| **on).map(|(pair, _)| name(pair)).collect();
                found.sort_unstable();
                if found != *marked {
                    differences.push(format!(
                        "compact={compact} r1={r1} r2={r2} {what}: {stmts}: the pairs \
                         {found:?} are marked, expected {marked:?}"
                    ));
                }
            }
        }
        if differences.len() > before {
            by_case.push((*what, differences.len() - before));
        }
    }
    Ok((differences, by_case))
}

/// What differs, and how much of it for each module that has a difference
type Differences = (Vec<String>, Vec<(&'static str, usize)>);

fn no_differences((differences, by_case): Differences) -> Result<()> {
    assert!(
        differences.is_empty(),
        "{} differences ({}), the first of them:\n{}",
        differences.len(),
        by_case
            .iter()
            .map(|(what, count)| format!("{count} of \"{what}\""))
            .collect::<Vec<_>>()
            .join(", "),
        differences[..differences.len().min(40)].join("\n")
    );
    Ok(())
}

/// A source of potential beside a potential of zero of another branch
pub fn beside() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }
    no_differences(beside_differences(BESIDE, BESIDE_DECLS, "beside")?)
}

pub fn beside_pairs() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }
    no_differences(pairs_differences(BESIDE_PAIRS, BESIDE_DECLS, "beside")?)
}

/// Two branches between the same two nets that can each be the potential of zero
pub fn two_ties() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }
    no_differences(beside_differences(TWO_TIES, BESIDE_DECLS, "two")?)
}

pub fn two_ties_pairs() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }
    no_differences(pairs_differences(TWO_TIES_PAIRS, BESIDE_DECLS, "two")?)
}

/// The row of the flow of each module at the values of its rows, with `-s` and without:
/// what differs. `leaves`: the modules that `decls` has instances of. `tag` tells the files
/// of one test from those of another.
fn later_differences(cases: &[Later], leaves: &str, decls: &str, tag: &str) -> Result<Differences> {
    let mut differences: Vec<String> = Vec::new();
    let mut by_case: Vec<(&str, usize)> = Vec::new();
    for (k, case) in cases.iter().enumerate() {
        let before = differences.len();
        let stmts = case.stmts.join(" ");
        for compact in [true, false] {
            let tmp_dir = Utf8PathBuf::try_from(std::env::temp_dir())?;
            let root_file = tmp_dir.join(format!("openvaf_tie_flow_{tag}_{compact}_{k}.va"));
            let module = text(decls, &format!("{stmts} {REST}"));
            std::fs::write(&root_file, format!("{module}{leaves}"))?;
            let libs = compile_and_load_modules(&root_file, compact);
            let desc = libs.iter().find(|desc| unsafe { osdi_str(desc.name) } == "pf").unwrap();
            for &(r1, r2, flows, residual, derivatives) in case.rows {
                let at = format!("compact={compact} r1={r1} r2={r2} {}: {stmts}", case.what);
                let model = desc.new_model();
                model.set_real_param(desc.param_id("r1"), r1);
                model.set_real_param(desc.param_id("r2"), r2);
                model.process_params()?;
                let mut instance = model.new_instance();
                let mut sim = instance.mock_simulation(&model, desc.num_terminals, 300.0)?;
                let unknowns: Vec<&'static str> =
                    sim.nodes.iter().copied().filter(|node| *node != "gnd").collect();
                let mut found: Vec<&str> =
                    unknowns.iter().copied().filter(|it| it.starts_with("flow(")).collect();
                found.sort_unstable();
                if found != flows {
                    differences.push(format!(
                        "{at}: the flows {found:?} are unknowns, expected {flows:?}"
                    ));
                    continue;
                }
                for &unknown in &unknowns {
                    let value = match unknown {
                        "a" => 0.5,
                        "b" => 0.25,
                        "c" => 0.0,
                        "n1" => 0.125,
                        "n2" => 0.0625,
                        flow if flow == case.flow => 0.75,
                        _ => 1.0,
                    };
                    sim.set_voltage(unknown, value);
                }
                let flags = EvalFlags::ANALYSIS_DC | EvalFlags::CALC_OP | EvalFlags::INITIAL_STEP;
                instance.eval(&model, &mut sim, flags);
                instance.load_dae(&model, &mut sim);
                let found = sim.read_residual(case.flow).0;
                if (found - residual).abs() > 1e-12 {
                    differences.push(format!(
                        "{at}: the residual of the row of {} is {found}, expected {residual}",
                        case.flow
                    ));
                }
                for &unknown in &unknowns {
                    let found = sim.read_jacobian_entry(case.flow, unknown).map_or(0.0, |it| it.0);
                    let expected =
                        derivatives.iter().find(|it| it.0 == unknown).map_or(0.0, |it| it.1);
                    if (found - expected).abs() > 1e-12 {
                        differences.push(format!(
                            "{at}: the derivative of the row of {} by {unknown} is {found}, \
                             expected {expected}",
                            case.flow
                        ));
                    }
                }
            }
        }
        if differences.len() > before {
            by_case.push((case.what, differences.len() - before));
        }
    }
    Ok((differences, by_case))
}

/// A branch that is a potential of zero under a condition of the solution, beside another
/// branch with a potential of zero: the row of its flow (see [`LATER_ONE_NODE`])
pub fn later() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }
    no_differences(later_differences(LATER, "", BESIDE_DECLS, "later")?)
}

/// The source of potential that the second branch is in the modules of [`LATER_SOURCE`]:
/// 4 Ohm and -1 V, 0.25 A with no potential across it
const SOURCE: &str = "V(b2) <+ 4.0 * I(b2) - 1.0;";

/// The potential of zero of that branch, under a condition of the solution: reached with r2
/// at 0, and not with r2 at 5
const ZERO: &str = "if (V(a, c) > r2) V(b2) <+ 0.0;";

/// The flow of that branch read
const READ: &str = "I(b, c) <+ 0.25 * I(b2);";

// A branch with a source of potential and, under a condition of the solution, a potential
// of zero: "multiple contributions to the same potential branch or same flow branch will be
// additive" (Verilog-AMS 2023, 5.6.1.3), and a potential of zero adds nothing. The branch
// is the source in an evaluation that reaches both, in either order, as it is where the
// nets are two nodes: its row is 4 * 0.75 - 1 less what is across the branch, with r2 at 0
// as with r2 at 5. (With the pair of the nets marked the row was the flow itself wherever
// the potential of zero was reached: 0 A on one node, where two nodes had the source.)
const SOURCE_ROWS: &[LaterRow] = &[
    (2.0, 0.0, &["flow(b2)"], 2.0, &[("flow(b2)", 4.0)]),
    (2.0, 5.0, &["flow(b2)"], 2.0, &[("flow(b2)", 4.0)]),
    (0.0, 0.0, &["flow(b1)", "flow(b2)"], 1.625, &[("a", -1.0), ("flow(b2)", 4.0), ("n1", 1.0)]),
    (0.0, 5.0, &["flow(b1)", "flow(b2)"], 1.625, &[("a", -1.0), ("flow(b2)", 4.0), ("n1", 1.0)]),
];

/// One node in every instance
const SOURCE_ROWS_ALWAYS: &[LaterRow] = &[
    (0.0, 0.0, &["flow(b2)"], 2.0, &[("flow(b2)", 4.0)]),
    (0.0, 5.0, &["flow(b2)"], 2.0, &[("flow(b2)", 4.0)]),
];

const LATER_SOURCE: &[Later] = &[
    Later {
        what: "a source of potential, and behind it a potential of zero under a condition of \
               the solution",
        stmts: &[FIRST, SOURCE, ZERO, READ],
        flow: "flow(b2)",
        rows: SOURCE_ROWS,
    },
    Later {
        what: "the potential of zero in front of the source",
        stmts: &[FIRST, ZERO, SOURCE, READ],
        flow: "flow(b2)",
        rows: SOURCE_ROWS,
    },
    Later {
        what: "that branch first in the source text",
        stmts: &[SOURCE, ZERO, READ, FIRST],
        flow: "flow(b2)",
        rows: SOURCE_ROWS,
    },
    // from n1 to a: 0.375 V less across it
    Later {
        what: "that branch declared in the other direction",
        stmts: &[
            FIRST,
            "V(rb) <+ 4.0 * I(rb) - 1.0; if (V(a, c) > r2) V(rb) <+ 0.0; \
             I(b, c) <+ 0.25 * I(rb);",
        ],
        flow: "flow(rb)",
        rows: &[
            (2.0, 0.0, &["flow(rb)"], 2.0, &[("flow(rb)", 4.0)]),
            (2.0, 5.0, &["flow(rb)"], 2.0, &[("flow(rb)", 4.0)]),
            (
                0.0,
                0.0,
                &["flow(b1)", "flow(rb)"],
                2.375,
                &[("a", 1.0), ("flow(rb)", 4.0), ("n1", -1.0)],
            ),
            (
                0.0,
                5.0,
                &["flow(b1)", "flow(rb)"],
                2.375,
                &[("a", 1.0), ("flow(rb)", 4.0), ("n1", -1.0)],
            ),
        ],
    },
    Later {
        what: "the first branch declared in the other direction",
        stmts: &[
            "if (r1 > 0.0) V(rb) <+ 0.0; \
             else begin V(rb) <+ 2.0 * I(rb) + 0.25; I(b, c) <+ 0.5 * I(rb); end",
            SOURCE,
            ZERO,
            READ,
        ],
        flow: "flow(b2)",
        rows: &[
            (2.0, 0.0, &["flow(b2)"], 2.0, &[("flow(b2)", 4.0)]),
            (2.0, 5.0, &["flow(b2)"], 2.0, &[("flow(b2)", 4.0)]),
            (
                0.0,
                0.0,
                &["flow(b2)", "flow(rb)"],
                1.625,
                &[("a", -1.0), ("flow(b2)", 4.0), ("n1", 1.0)],
            ),
            (
                0.0,
                5.0,
                &["flow(b2)", "flow(rb)"],
                1.625,
                &[("a", -1.0), ("flow(b2)", 4.0), ("n1", 1.0)],
            ),
        ],
    },
    Later {
        what: "beside a declared branch with a potential of zero in every instance",
        stmts: &["V(tie) <+ 0.0;", SOURCE, ZERO, READ],
        flow: "flow(b2)",
        rows: SOURCE_ROWS_ALWAYS,
    },
    Later {
        what: "beside the unnamed potential of zero, the potential of zero of the branch first",
        stmts: &["V(a, n1) <+ 0.0;", ZERO, SOURCE, READ],
        flow: "flow(b2)",
        rows: SOURCE_ROWS_ALWAYS,
    },
    Later {
        what: "beside the unnamed potential of zero in the other direction, which is last",
        stmts: &[SOURCE, ZERO, READ, "V(n1, a) <+ 0.0;"],
        flow: "flow(b2)",
        rows: SOURCE_ROWS_ALWAYS,
    },
    // n2 at 0.0625 V
    Later {
        what: "two such branches from a net of the module to the reference node",
        stmts: &["if (r1 > 0.0) V(g1) <+ 0.0; \
                 else begin V(g1) <+ 2.0 * I(g1) + 0.25; I(b, c) <+ 0.5 * I(g1); end \
                 V(g2) <+ 4.0 * I(g2) - 1.0; if (V(a, c) > r2) V(g2) <+ 0.0; \
                 I(b, c) <+ 0.25 * I(g2); I(a, n2) <+ V(a, n2) / 2.0;"],
        flow: "flow(g2)",
        rows: &[
            (2.0, 0.0, &["flow(g2)"], 2.0, &[("flow(g2)", 4.0)]),
            (2.0, 5.0, &["flow(g2)"], 2.0, &[("flow(g2)", 4.0)]),
            (0.0, 0.0, &["flow(g1)", "flow(g2)"], 1.9375, &[("flow(g2)", 4.0), ("n2", -1.0)]),
            (0.0, 5.0, &["flow(g1)", "flow(g2)"], 1.9375, &[("flow(g2)", 4.0), ("n2", -1.0)]),
        ],
    },
    // The harness makes no node of two terminals: a and b stay two unknowns, 0.25 V apart,
    // with the pair marked or not. The row is that of the source in each of the four.
    Later {
        what: "two such branches between two ports",
        stmts: &["if (r1 > 0.0) V(pb) <+ 0.0; \
                 else begin V(pb) <+ 2.0 * I(pb) + 0.25; I(n1, c) <+ 0.5 * I(pb); end \
                 V(pt) <+ 4.0 * I(pt) - 1.0; if (V(a, c) > r2) V(pt) <+ 0.0; \
                 I(n1, c) <+ 0.25 * I(pt);"],
        flow: "flow(pt)",
        rows: &[
            (2.0, 0.0, &["flow(pt)"], 1.75, &[("a", -1.0), ("b", 1.0), ("flow(pt)", 4.0)]),
            (2.0, 5.0, &["flow(pt)"], 1.75, &[("a", -1.0), ("b", 1.0), ("flow(pt)", 4.0)]),
            (
                0.0,
                0.0,
                &["flow(pb)", "flow(pt)"],
                1.75,
                &[("a", -1.0), ("b", 1.0), ("flow(pt)", 4.0)],
            ),
            (
                0.0,
                5.0,
                &["flow(pb)", "flow(pt)"],
                1.75,
                &[("a", -1.0), ("b", 1.0), ("flow(pt)", 4.0)],
            ),
        ],
    },
    // The source under a condition of the solution of its own: reached with r1 at 0, and
    // not with r1 at 5. Both reached, or the source alone: the source. The potential of
    // zero alone: all that the branch is, and its flow is zero on the one node (the row is
    // the flow itself, see [`LATER_ONE_NODE`]). Neither: "If a branch is not contributed
    // to, directly or indirectly, for any particular iteration, and it is not a branch
    // probe, it shall be treated as a flow source with a value of 0." (5.6.1.3), as before:
    // nothing less the flow.
    Later {
        what: "the source under a condition of the solution of its own",
        stmts: &["V(tie) <+ 0.0; if (V(a, c) > r1) V(b2) <+ 4.0 * I(b2) - 1.0;", ZERO, READ],
        flow: "flow(b2)",
        rows: &[
            (0.0, 0.0, &["flow(b2)"], 2.0, &[("flow(b2)", 4.0)]),
            (0.0, 5.0, &["flow(b2)"], 2.0, &[("flow(b2)", 4.0)]),
            (5.0, 0.0, &["flow(b2)"], 0.75, &[("flow(b2)", 1.0)]),
            (5.0, 5.0, &["flow(b2)"], -0.75, &[("flow(b2)", -1.0)]),
        ],
    },
    Later {
        what: "the source under a condition of its own, behind the potential of zero",
        stmts: &["V(tie) <+ 0.0;", ZERO, "if (V(a, c) > r1) V(b2) <+ 4.0 * I(b2) - 1.0;", READ],
        flow: "flow(b2)",
        rows: &[
            (0.0, 0.0, &["flow(b2)"], 2.0, &[("flow(b2)", 4.0)]),
            (0.0, 5.0, &["flow(b2)"], 2.0, &[("flow(b2)", 4.0)]),
            (5.0, 0.0, &["flow(b2)"], 0.75, &[("flow(b2)", 1.0)]),
            (5.0, 5.0, &["flow(b2)"], -0.75, &[("flow(b2)", -1.0)]),
        ],
    },
    // the first branch a potential of zero with r1 above zero; the source reached with r1
    // at 2 and below, and not with r1 at 7
    Later {
        what: "the source under a condition of its own, the first branch under a parameter",
        stmts: &[FIRST, "if (V(a, c) > r1 - 2.0) V(b2) <+ 4.0 * I(b2) - 1.0;", ZERO, READ],
        flow: "flow(b2)",
        rows: &[
            (2.0, 0.0, &["flow(b2)"], 2.0, &[("flow(b2)", 4.0)]),
            (2.0, 5.0, &["flow(b2)"], 2.0, &[("flow(b2)", 4.0)]),
            (7.0, 0.0, &["flow(b2)"], 0.75, &[("flow(b2)", 1.0)]),
            (7.0, 5.0, &["flow(b2)"], -0.75, &[("flow(b2)", -1.0)]),
            (
                0.0,
                0.0,
                &["flow(b1)", "flow(b2)"],
                1.625,
                &[("a", -1.0), ("flow(b2)", 4.0), ("n1", 1.0)],
            ),
            (
                0.0,
                5.0,
                &["flow(b1)", "flow(b2)"],
                1.625,
                &[("a", -1.0), ("flow(b2)", 4.0), ("n1", 1.0)],
            ),
        ],
    },
    // "contributing a flow to a branch which already has a value retained for the potential
    // results in the potential being discarded" (5.6.1.3): the potential of zero behind the
    // flow is all that the branch is at the end, and its flow is zero on the one node.
    // Where it is not reached the branch is the source of flow: 4 Ohm beside -0.25 A, with
    // no potential across it.
    Later {
        what: "a flow between the source of potential and the potential of zero",
        stmts: &["V(tie) <+ 0.0;", SOURCE, "I(b2) <+ V(b2) / 4.0 - 0.25;", ZERO, READ],
        flow: "flow(b2)",
        rows: &[
            (0.0, 0.0, &["flow(b2)"], 0.75, &[("flow(b2)", 1.0)]),
            (0.0, 5.0, &["flow(b2)"], -1.0, &[("flow(b2)", -1.0)]),
        ],
    },
    // Equations that cannot hold, in both evaluations (see [`no_solution`]): the row is
    // 5 V less what is across the branch, which is nothing on the one node, and the flow is
    // in no equation. (Where the potential of zero was reached the row was the flow
    // itself, and the module had 0 A without a word.)
    Later {
        what: "a source of 5 V, and behind it a potential of zero under a condition of the \
               solution",
        stmts: &["V(tie) <+ 0.0; V(b2) <+ 5.0;", ZERO, READ],
        flow: "flow(b2)",
        rows: &[(0.0, 0.0, &["flow(b2)"], 5.0, &[]), (0.0, 5.0, &["flow(b2)"], 5.0, &[])],
    },
    // A resistance of r1: with 47 Ohm the row is 47 * 0.75, and the flow that solves it is
    // zero. With none the branch is a source of 0 V in both evaluations, beside the
    // potential of zero of the other branch: two branches without a resistance between one
    // node, the flow through each is not determined, and the row is `0 = 0`.
    Later {
        what: "a resistance, and behind it a potential of zero under a condition of the \
               solution",
        stmts: &["V(tie) <+ 0.0; V(b2) <+ r1 * I(b2);", ZERO, READ],
        flow: "flow(b2)",
        rows: &[
            (47.0, 0.0, &["flow(b2)"], 35.25, &[("flow(b2)", 47.0)]),
            (47.0, 5.0, &["flow(b2)"], 35.25, &[("flow(b2)", 47.0)]),
            (0.0, 0.0, &["flow(b2)"], 0.0, &[]),
            (0.0, 5.0, &["flow(b2)"], 0.0, &[]),
        ],
    },
];

/// A branch that is a source of potential and, under a condition of the solution, a
/// potential of zero as well, beside another branch with a potential of zero: the row of
/// its flow (see [`SOURCE_ROWS`])
pub fn later_source() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }
    no_differences(later_differences(LATER_SOURCE, "", BESIDE_DECLS, "source")?)
}

/// The twin of two branches between a and n1 where the first is 2 Ohm and 0.25 V or, with
/// r1 above zero, a potential of zero, and the second is 4 Ohm and -1 V in every instance:
/// 0.25 A on the one node
const SOURCE_TWIN: &str = "if (r1 > 0.0) begin V(a, n1) <+ 0.0; I(b, c) <+ 0.25 * 0.25; end \
                           else begin \
                           I(a, n1) <+ (V(a, n1) - 0.25) / 2.0 + (V(a, n1) + 1.0) / 4.0; \
                           I(b, c) <+ 0.5 * (V(a, n1) - 0.25) / 2.0 \
                           + 0.25 * (V(a, n1) + 1.0) / 4.0; end";

/// The instances of such a module: two nodes or one, the potential of zero of the second
/// branch not reached (r2 at 5) or reached (r2 at 0)
const SOURCE_SETTINGS: &[Setting] = &[
    (0.0, 5.0, false, &["flow(b1)", "flow(b2)"]),
    (2.0, 5.0, true, &["flow(b2)"]),
    (0.0, 0.0, false, &["flow(b1)", "flow(b2)"]),
    (2.0, 0.0, true, &["flow(b2)"]),
];

// The modules of [`LATER_SOURCE`] in the circuit, against the module with the flow written
// out: 0.25 A in the second branch wherever its source is reached on the one node, with or
// without its potential of zero. V(a, c) is between 0 and 2 in this circuit.
const LATER_SOURCE_SOLVED: &[Beside] = &[
    Beside {
        what: "a source of potential, and behind it a potential of zero under a condition of \
               the solution",
        stmts: "if (r1 > 0.0) V(b1) <+ 0.0; \
                else begin V(b1) <+ 2.0 * I(b1) + 0.25; I(b, c) <+ 0.5 * I(b1); end \
                V(b2) <+ 4.0 * I(b2) - 1.0; if (V(a, c) > r2) V(b2) <+ 0.0; \
                I(b, c) <+ 0.25 * I(b2);",
        twin: SOURCE_TWIN,
        nets: ("a", "n1"),
        settings: SOURCE_SETTINGS,
    },
    Beside {
        what: "the potential of zero in front of the source",
        stmts: "if (r1 > 0.0) V(b1) <+ 0.0; \
                else begin V(b1) <+ 2.0 * I(b1) + 0.25; I(b, c) <+ 0.5 * I(b1); end \
                if (V(a, c) > r2) V(b2) <+ 0.0; V(b2) <+ 4.0 * I(b2) - 1.0; \
                I(b, c) <+ 0.25 * I(b2);",
        twin: SOURCE_TWIN,
        nets: ("a", "n1"),
        settings: SOURCE_SETTINGS,
    },
    Beside {
        what: "that branch declared in the other direction",
        stmts: "if (r1 > 0.0) V(b1) <+ 0.0; \
                else begin V(b1) <+ 2.0 * I(b1) + 0.25; I(b, c) <+ 0.5 * I(b1); end \
                V(rb) <+ 4.0 * I(rb) - 1.0; if (V(a, c) > r2) V(rb) <+ 0.0; \
                I(b, c) <+ 0.25 * I(rb);",
        twin: "if (r1 > 0.0) begin V(a, n1) <+ 0.0; I(b, c) <+ 0.25 * 0.25; end \
               else begin I(a, n1) <+ (V(a, n1) - 0.25) / 2.0; \
               I(n1, a) <+ (V(n1, a) + 1.0) / 4.0; \
               I(b, c) <+ 0.5 * (V(a, n1) - 0.25) / 2.0 + 0.25 * (V(n1, a) + 1.0) / 4.0; end",
        nets: ("a", "n1"),
        settings: &[
            (0.0, 5.0, false, &["flow(b1)", "flow(rb)"]),
            (2.0, 5.0, true, &["flow(rb)"]),
            (0.0, 0.0, false, &["flow(b1)", "flow(rb)"]),
            (2.0, 0.0, true, &["flow(rb)"]),
        ],
    },
    Beside {
        what: "beside the unnamed potential of zero in the other direction",
        stmts: "V(n1, a) <+ 0.0; if (V(a, c) > r2) V(b2) <+ 0.0; V(b2) <+ 4.0 * I(b2) - 1.0; \
                I(b, c) <+ 0.25 * I(b2);",
        twin: "V(n1, a) <+ 0.0; I(b, c) <+ 0.25 * 0.25;",
        nets: ("a", "n1"),
        settings: &[(0.0, 5.0, true, &["flow(b2)"]), (0.0, 0.0, true, &["flow(b2)"])],
    },
    Beside {
        what: "two such branches from a net of the module to the reference node",
        stmts: "if (r1 > 0.0) V(g1) <+ 0.0; \
                else begin V(g1) <+ 2.0 * I(g1) + 0.25; I(b, c) <+ 0.5 * I(g1); end \
                V(g2) <+ 4.0 * I(g2) - 1.0; if (V(a, c) > r2) V(g2) <+ 0.0; \
                I(b, c) <+ 0.25 * I(g2); I(a, n2) <+ V(a, n2) / 2.0;",
        twin: "if (r1 > 0.0) begin V(n2) <+ 0.0; I(b, c) <+ 0.25 * 0.25; end \
               else begin I(n2) <+ (V(n2) - 0.25) / 2.0 + (V(n2) + 1.0) / 4.0; \
               I(b, c) <+ 0.5 * (V(n2) - 0.25) / 2.0 + 0.25 * (V(n2) + 1.0) / 4.0; end \
               I(a, n2) <+ V(a, n2) / 2.0;",
        nets: ("n2", "gnd"),
        settings: &[
            (0.0, 5.0, false, &["flow(g1)", "flow(g2)"]),
            (2.0, 5.0, true, &["flow(g2)"]),
            (0.0, 0.0, false, &["flow(g1)", "flow(g2)"]),
            (2.0, 0.0, true, &["flow(g2)"]),
        ],
    },
    // The source reached with r1 at 0, and not with r1 at 5: 0.25 A with it, whether the
    // potential of zero is reached or not, and nothing without it.
    Beside {
        what: "the source under a condition of the solution of its own",
        stmts: "V(tie) <+ 0.0; if (V(a, c) > r1) V(b2) <+ 4.0 * I(b2) - 1.0; \
                if (V(a, c) > r2) V(b2) <+ 0.0; I(b, c) <+ 0.25 * I(b2);",
        twin: "V(tie) <+ 0.0; if (r1 < 1.0) I(b, c) <+ 0.25 * 0.25;",
        nets: ("a", "n1"),
        settings: &[
            (0.0, 0.0, true, &["flow(b2)"]),
            (0.0, 5.0, true, &["flow(b2)"]),
            (5.0, 0.0, true, &["flow(b2)"]),
            (5.0, 5.0, true, &["flow(b2)"]),
        ],
    },
    // the source reached with r1 at 2 and below, and not with r1 at 7
    Beside {
        what: "the source under a condition of its own, the first branch under a parameter",
        stmts: "if (r1 > 0.0) V(b1) <+ 0.0; \
                else begin V(b1) <+ 2.0 * I(b1) + 0.25; I(b, c) <+ 0.5 * I(b1); end \
                if (V(a, c) > r1 - 2.0) V(b2) <+ 4.0 * I(b2) - 1.0; \
                if (V(a, c) > r2) V(b2) <+ 0.0; I(b, c) <+ 0.25 * I(b2);",
        twin: "if (r1 > 0.0) begin V(a, n1) <+ 0.0; \
               if (r1 < 5.0) I(b, c) <+ 0.25 * 0.25; end \
               else begin \
               I(a, n1) <+ (V(a, n1) - 0.25) / 2.0 + (V(a, n1) + 1.0) / 4.0; \
               I(b, c) <+ 0.5 * (V(a, n1) - 0.25) / 2.0 \
               + 0.25 * (V(a, n1) + 1.0) / 4.0; end",
        nets: ("a", "n1"),
        settings: &[
            (0.0, 5.0, false, &["flow(b1)", "flow(b2)"]),
            (0.0, 0.0, false, &["flow(b1)", "flow(b2)"]),
            (2.0, 5.0, true, &["flow(b2)"]),
            (2.0, 0.0, true, &["flow(b2)"]),
            (7.0, 5.0, true, &["flow(b2)"]),
            (7.0, 0.0, true, &["flow(b2)"]),
        ],
    },
    // the potential of zero behind the flow is all that the branch is: nothing; without it
    // the source of flow has -0.25 A
    Beside {
        what: "a flow between the source of potential and the potential of zero",
        stmts: "V(tie) <+ 0.0; V(b2) <+ 4.0 * I(b2) - 1.0; I(b2) <+ V(b2) / 4.0 - 0.25; \
                if (V(a, c) > r2) V(b2) <+ 0.0; I(b, c) <+ 0.25 * I(b2);",
        twin: "V(tie) <+ 0.0; if (r2 >= 1.0) I(b, c) <+ 0.25 * (-0.25);",
        nets: ("a", "n1"),
        settings: &[(0.0, 0.0, true, &["flow(b2)"]), (0.0, 5.0, true, &["flow(b2)"])],
    },
    Beside {
        what: "a resistance, and behind it a potential of zero under a condition of the \
               solution",
        stmts: "V(tie) <+ 0.0; V(b2) <+ 47.0 * I(b2); if (V(a, c) > r2) V(b2) <+ 0.0; \
                I(b, c) <+ 0.25 * I(b2);",
        twin: "V(tie) <+ 0.0;",
        nets: ("a", "n1"),
        settings: &[(0.0, 0.0, true, &["flow(b2)"]), (0.0, 5.0, true, &["flow(b2)"])],
    },
];

/// The modules of [`later_source`] in the circuit: the flow of the branch
pub fn later_source_solved() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }
    no_differences(beside_differences(LATER_SOURCE_SOLVED, BESIDE_DECLS, "source")?)
}

/// A module with such a branch, which [`INSTANCES`] has two instances of: the source of
/// [`SOURCE`], its potential of zero where the potential from p to k is above `at`, and a
/// quarter of its flow from o to k
const SOURCE_LEAF: &str = "
module tf_leaf(p, q, o, k);
    inout p, q, o, k;
    electrical p, q, o, k;
    parameter real at = 0.0;
    branch (p, q) b2;
    analog begin
        V(b2) <+ 4.0 * I(b2) - 1.0;
        if (V(p, k) > at) V(b2) <+ 0.0;
        I(o, k) <+ 0.25 * I(b2);
    end
endmodule
";

/// Two instances between a and n1: `x1` reaches its potential of zero in this circuit, and
/// `x2` does not
const INSTANCES: &str = "tf_leaf x1(a, n1, b, c); tf_leaf #(.at(5.0)) x2(a, n1, b, c);";

/// The rows of the branch of an instance, with the first branch (of the module that has
/// the instances) a potential of zero or not: those of [`SOURCE_ROWS`]
macro_rules! instance_rows {
    ($flow:literal) => {
        &[
            (2.0, 0.0, &["flow(x1__b2)", "flow(x2__b2)"], 2.0, &[($flow, 4.0)]),
            (
                0.0,
                0.0,
                &["flow(b1)", "flow(x1__b2)", "flow(x2__b2)"],
                1.625,
                &[("a", -1.0), ($flow, 4.0), ("n1", 1.0)],
            ),
        ]
    };
}

/// Such a branch as a branch of an instance, beside a potential of zero of the module that
/// has the instance: the row of its flow, and the module in the circuit against the module
/// with the flows written out (0.25 A in each of the two on the one node)
pub fn later_source_instance() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    let cases = [
        Later {
            what: "an instance that reaches its potential of zero",
            stmts: &[FIRST],
            flow: "flow(x1__b2)",
            rows: instance_rows!("flow(x1__b2)"),
        },
        Later {
            what: "an instance that does not reach its potential of zero",
            stmts: &[FIRST],
            flow: "flow(x2__b2)",
            rows: instance_rows!("flow(x2__b2)"),
        },
    ];
    let decls = format!("{BESIDE_DECLS} {INSTANCES}");
    let (mut differences, mut by_case) =
        later_differences(&cases, SOURCE_LEAF, &decls, "source_inst")?;

    let twin = "if (r1 > 0.0) begin V(a, n1) <+ 0.0; I(b, c) <+ 2.0 * 0.25 * 0.25; end \
                else begin \
                I(a, n1) <+ (V(a, n1) - 0.25) / 2.0 + 2.0 * (V(a, n1) + 1.0) / 4.0; \
                I(b, c) <+ 0.5 * (V(a, n1) - 0.25) / 2.0 \
                + 2.0 * 0.25 * (V(a, n1) + 1.0) / 4.0; end";
    let before = differences.len();
    for compact in [true, false] {
        let tmp_dir = Utf8PathBuf::try_from(std::env::temp_dir())?;
        let descriptor = |kind: &str, text: String| -> Result<&'static OsdiDescriptor> {
            let root_file =
                tmp_dir.join(format!("openvaf_tie_flow_source_inst_{kind}_{compact}.va"));
            std::fs::write(&root_file, text)?;
            let libs = compile_and_load_modules(&root_file, compact);
            Ok(libs.iter().find(|desc| unsafe { osdi_str(desc.name) } == "pf").unwrap())
        };
        let module = text(&decls, &format!("{FIRST} {REST}"));
        let module = descriptor("module", format!("{module}{SOURCE_LEAF}"))?;
        let reference = descriptor("twin", text(BESIDE_DECLS, &format!("{twin} {REST}")))?;
        for (r1, flows) in [(0.0, 3), (2.0, 2)] {
            for mfactor in [1.0, 3.0] {
                let at = format!("compact={compact} r1={r1} $mfactor={mfactor} {INSTANCES}");
                match against_twin(module, reference, (r1, 0.0, mfactor), &[], &at)? {
                    Compared::Done { unknowns, differences: wrong } => {
                        differences.extend(wrong);
                        let found = unknowns.iter().filter(|it| it.starts_with("flow(")).count();
                        if !unknowns.is_empty() && found != flows {
                            differences.push(format!(
                                "{at}: {found} flows are unknowns, expected {flows}: \
                                 {unknowns:?}"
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
        by_case.push(("the instances in the circuit", differences.len() - before));
    }
    no_differences((differences, by_case))
}

/// A recorded limit, which is not what the module means: two nets that are one node
/// through two potentials of zero in a row (a and n2, n2 and n1), and between them a branch
/// that reaches its own potential of zero under a condition of the solution. The pair of a
/// and n1 is no pair of the descriptor, so no set-up marks it, and the evaluation does not
/// know the one node: the row of the flow is the potential across the branch, which the
/// one node has not (no residual and no derivative, `0 = 0`), where the flow is zero and
/// the row should be the flow itself (0.75, and 1 by the flow, as in [`LATER_ONE_NODE`]).
/// The compiler of d6a432af has the same row. This test fails when that is cured: then
/// the rows are those of [`LATER_ALWAYS`].
pub fn later_chain() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    let cases = [Later {
        what: "one node through two potentials of zero in a row",
        stmts: &["V(a, n2) <+ 0.0; V(n2, n1) <+ 0.0; if (V(a, c) > r2) V(b2) <+ 0.0;", SECOND],
        flow: "flow(b2)",
        rows: &[
            (0.0, 0.0, &["flow(b2)"], 0.0, &[]),
            (0.0, 5.0, &["flow(b2)"], 2.0, &[("flow(b2)", 4.0)]),
        ],
    }];
    no_differences(later_differences(&cases, "", BESIDE_DECLS, "chain")?)
}

// Two branches between the same two nets that are each a potential of zero under a
// parameter (r1 above zero for the first, r2 for the second) and a source of FLOW otherwise,
// whose flow is read there: 8 Ohm beside 0.125 A, and 4 Ohm beside -0.25 A. With one of them
// the potential of zero, the other one is a source of flow beside a potential of zero: its
// flow is what is contributed to it, 0.125 A or -0.25 A. (Its unknown was taken away with
// the one node, whichever branch the potential of zero belongs to, and the flow read zero.)
// With both, the nets are one node and nothing is read. With neither, each has what is
// across it.
const TIE_OR_FLOW: &[Beside] = &[
    Beside {
        what: "two branches that are each a source of flow or a potential of zero",
        stmts: "if (r1 > 0.0) V(b1) <+ 0.0; \
                else begin I(b1) <+ V(b1) / 8.0 + 0.125; I(b, c) <+ 0.5 * I(b1); end \
                if (r2 > 0.0) V(b2) <+ 0.0; \
                else begin I(b2) <+ V(b2) / 4.0 - 0.25; I(b, c) <+ 0.25 * I(b2); end",
        twin: "if (r1 > 0.0 || r2 > 0.0) V(a, n1) <+ 0.0; \
               else I(a, n1) <+ V(a, n1) / 8.0 + 0.125 + V(a, n1) / 4.0 - 0.25; \
               if (r1 <= 0.0) I(b, c) <+ 0.5 * (r2 > 0.0 ? 0.125 : V(a, n1) / 8.0 + 0.125); \
               if (r2 <= 0.0) I(b, c) <+ 0.25 * (r1 > 0.0 ? -0.25 : V(a, n1) / 4.0 - 0.25);",
        nets: ("a", "n1"),
        settings: &[
            (0.0, 0.0, false, &["flow(b1)", "flow(b2)"]),
            (2.0, 0.0, true, &["flow(b2)"]),
            (0.0, 2.0, true, &["flow(b1)"]),
            (2.0, 2.0, true, &[]),
        ],
    },
    Beside {
        what: "the second of the two declared in the other direction",
        stmts: "if (r1 > 0.0) V(b1) <+ 0.0; \
                else begin I(b1) <+ V(b1) / 8.0 + 0.125; I(b, c) <+ 0.5 * I(b1); end \
                if (r2 > 0.0) V(rb) <+ 0.0; \
                else begin I(rb) <+ V(rb) / 4.0 - 0.25; I(b, c) <+ 0.25 * I(rb); end",
        twin: "if (r1 > 0.0 || r2 > 0.0) V(a, n1) <+ 0.0; \
               else begin I(a, n1) <+ V(a, n1) / 8.0 + 0.125; \
               I(n1, a) <+ V(n1, a) / 4.0 - 0.25; end \
               if (r1 <= 0.0) I(b, c) <+ 0.5 * (r2 > 0.0 ? 0.125 : V(a, n1) / 8.0 + 0.125); \
               if (r2 <= 0.0) I(b, c) <+ 0.25 * (r1 > 0.0 ? -0.25 : V(n1, a) / 4.0 - 0.25);",
        nets: ("a", "n1"),
        settings: &[
            (0.0, 0.0, false, &["flow(b1)", "flow(rb)"]),
            (2.0, 0.0, true, &["flow(rb)"]),
            (0.0, 2.0, true, &["flow(b1)"]),
            (2.0, 2.0, true, &[]),
        ],
    },
    Beside {
        what: "two such branches from a net of the module to the reference node",
        stmts: "if (r1 > 0.0) V(g1) <+ 0.0; \
                else begin I(g1) <+ V(g1) / 8.0 + 0.125; I(b, c) <+ 0.5 * I(g1); end \
                if (r2 > 0.0) V(g2) <+ 0.0; \
                else begin I(g2) <+ V(g2) / 4.0 - 0.25; I(b, c) <+ 0.25 * I(g2); end \
                I(a, n2) <+ V(a, n2) / 2.0;",
        twin: "if (r1 > 0.0 || r2 > 0.0) V(n2) <+ 0.0; \
               else I(n2) <+ V(n2) / 8.0 + 0.125 + V(n2) / 4.0 - 0.25; \
               if (r1 <= 0.0) I(b, c) <+ 0.5 * (r2 > 0.0 ? 0.125 : V(n2) / 8.0 + 0.125); \
               if (r2 <= 0.0) I(b, c) <+ 0.25 * (r1 > 0.0 ? -0.25 : V(n2) / 4.0 - 0.25); \
               I(a, n2) <+ V(a, n2) / 2.0;",
        nets: ("n2", "gnd"),
        settings: &[
            (0.0, 0.0, false, &["flow(g1)", "flow(g2)"]),
            (2.0, 0.0, true, &["flow(g2)"]),
            (0.0, 2.0, true, &["flow(g1)"]),
            (2.0, 2.0, true, &[]),
        ],
    },
    // the potential of zero of the other branch in every instance
    Beside {
        what: "such a branch beside the unnamed potential of zero",
        stmts: "V(a, n1) <+ 0.0; if (r2 > 0.0) V(b2) <+ 0.0; \
                else begin I(b2) <+ V(b2) / 4.0 - 0.25; I(b, c) <+ 0.25 * I(b2); end",
        twin: "V(a, n1) <+ 0.0; if (r2 <= 0.0) I(b, c) <+ 0.25 * (-0.25);",
        nets: ("a", "n1"),
        settings: &[(0.0, 0.0, true, &["flow(b2)"]), (0.0, 2.0, true, &[])],
    },
    // the first one a conductance whose flow nothing reads: no unknown, as before
    Beside {
        what: "such a branch beside a conductance or a potential of zero",
        stmts: "if (r1 > 0.0) V(b1) <+ 0.0; else I(b1) <+ V(b1) / 8.0; \
                if (r2 > 0.0) V(b2) <+ 0.0; \
                else begin I(b2) <+ V(b2) / 4.0 - 0.25; I(b, c) <+ 0.25 * I(b2); end",
        twin: "if (r1 > 0.0 || r2 > 0.0) V(a, n1) <+ 0.0; \
               else I(a, n1) <+ V(a, n1) / 8.0 + V(a, n1) / 4.0 - 0.25; \
               if (r2 <= 0.0) I(b, c) <+ 0.25 * (r1 > 0.0 ? -0.25 : V(a, n1) / 4.0 - 0.25);",
        nets: ("a", "n1"),
        settings: &[
            (0.0, 0.0, false, &["flow(b2)"]),
            (2.0, 0.0, true, &["flow(b2)"]),
            (0.0, 2.0, true, &[]),
            (2.0, 2.0, true, &[]),
        ],
    },
    // The potential of zero of the second one under a condition of the solution (it holds
    // with r2 at 0, and not with r2 at 5): the unknown of its flow stays in every instance.
    // It has -0.25 A where it is the source of flow beside the potential of zero of the
    // first one, and nothing where both are a potential of zero (see [`LATER`]).
    Beside {
        what: "two such branches, the potential of zero of the second one not known at the \
               set-up",
        stmts: "if (r1 > 0.0) V(b1) <+ 0.0; \
                else begin I(b1) <+ V(b1) / 8.0 + 0.125; I(b, c) <+ 0.5 * I(b1); end \
                if (V(a, c) > r2) V(b2) <+ 0.0; \
                else begin I(b2) <+ V(b2) / 4.0 - 0.25; I(b, c) <+ 0.25 * I(b2); end",
        twin: "if (r1 > 0.0 || r2 < 1.0) V(a, n1) <+ 0.0; \
               else I(a, n1) <+ V(a, n1) / 8.0 + 0.125 + V(a, n1) / 4.0 - 0.25; \
               if (r1 <= 0.0) I(b, c) <+ 0.5 * (r2 < 1.0 ? 0.125 : V(a, n1) / 8.0 + 0.125); \
               if (r2 >= 1.0) I(b, c) <+ 0.25 * (r1 > 0.0 ? -0.25 : V(a, n1) / 4.0 - 0.25);",
        nets: ("a", "n1"),
        settings: &[
            (0.0, 5.0, false, &["flow(b1)", "flow(b2)"]),
            (2.0, 5.0, true, &["flow(b2)"]),
            (0.0, 0.0, false, &["flow(b1)", "flow(b2)"]),
            (2.0, 0.0, true, &["flow(b2)"]),
        ],
    },
];

// The descriptor has the pair of each flow, as before. The set-up marks the pair of a flow
// where that branch is the potential of zero, and not where the other one is.
const TIE_OR_FLOW_PAIRS: &[Marks] = &[
    (
        "two branches that are each a source of flow or a potential of zero",
        "if (r1 > 0.0) V(b1) <+ 0.0; \
         else begin I(b1) <+ V(b1) / 8.0 + 0.125; I(b, c) <+ 0.5 * I(b1); end \
         if (r2 > 0.0) V(b2) <+ 0.0; \
         else begin I(b2) <+ V(b2) / 4.0 - 0.25; I(b, c) <+ 0.25 * I(b2); end",
        &["(a, n1)", "(flow(b1), gnd)", "(flow(b2), gnd)", "(n2, gnd)"],
        &[
            (0.0, 0.0, &["(n2, gnd)"]),
            (2.0, 0.0, &["(a, n1)", "(flow(b1), gnd)", "(n2, gnd)"]),
            (0.0, 2.0, &["(a, n1)", "(flow(b2), gnd)", "(n2, gnd)"]),
            (2.0, 2.0, &["(a, n1)", "(flow(b1), gnd)", "(flow(b2), gnd)", "(n2, gnd)"]),
        ],
    ),
    (
        "two such branches between two ports",
        "if (r1 > 0.0) V(pb) <+ 0.0; \
         else begin I(pb) <+ V(pb) / 8.0 + 0.125; I(n1, c) <+ 0.5 * I(pb); end \
         if (r2 > 0.0) V(pt) <+ 0.0; \
         else begin I(pt) <+ V(pt) / 4.0 - 0.25; I(n1, c) <+ 0.25 * I(pt); end",
        &["(a, b)", "(flow(pb), gnd)", "(flow(pt), gnd)", "(n2, gnd)"],
        &[
            (0.0, 0.0, &["(n2, gnd)"]),
            (2.0, 0.0, &["(a, b)", "(flow(pb), gnd)", "(n2, gnd)"]),
            (0.0, 2.0, &["(a, b)", "(flow(pt), gnd)", "(n2, gnd)"]),
            (2.0, 2.0, &["(a, b)", "(flow(pb), gnd)", "(flow(pt), gnd)", "(n2, gnd)"]),
        ],
    ),
    (
        "such a branch beside the unnamed potential of zero",
        "V(a, n1) <+ 0.0; if (r2 > 0.0) V(b2) <+ 0.0; \
         else begin I(b2) <+ V(b2) / 4.0 - 0.25; I(b, c) <+ 0.25 * I(b2); end",
        &["(a, n1)", "(flow(b2), gnd)", "(n2, gnd)"],
        &[
            (0.0, 0.0, &["(a, n1)", "(n2, gnd)"]),
            (0.0, 2.0, &["(a, n1)", "(flow(b2), gnd)", "(n2, gnd)"]),
        ],
    ),
    // As before: such a branch alone between its nets, and two that are a conductance
    // whose flow nothing reads where they are no potential of zero (no flow is an unknown)
    (
        "a source of flow or a potential of zero, its flow read",
        "if (r1 > 0.0) V(b1) <+ 0.0; \
         else begin I(b1) <+ V(b1) / 8.0 + 0.125; I(b, c) <+ 0.5 * I(b1); end",
        &["(a, n1)", "(flow(b1), gnd)", "(n2, gnd)"],
        &[(0.0, 0.0, &["(n2, gnd)"]), (2.0, 0.0, &["(a, n1)", "(flow(b1), gnd)", "(n2, gnd)"])],
    ),
    (
        "two branches that are each a conductance or a potential of zero",
        "if (r1 > 0.0) V(b1) <+ 0.0; else I(b1) <+ V(b1) / 8.0; \
         if (r2 > 0.0) V(b2) <+ 0.0; else I(b2) <+ V(b2) / 4.0;",
        &["(a, n1)", "(n2, gnd)"],
        &[
            (0.0, 0.0, &["(n2, gnd)"]),
            (2.0, 0.0, &["(a, n1)", "(n2, gnd)"]),
            (2.0, 2.0, &["(a, n1)", "(n2, gnd)"]),
        ],
    ),
];

/// Two branches between the same two nets that can each be the potential of zero, and are
/// a source of flow otherwise
pub fn tie_or_flow() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }
    no_differences(beside_differences(TIE_OR_FLOW, BESIDE_DECLS, "flows")?)
}

pub fn tie_or_flow_pairs() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }
    no_differences(pairs_differences(TIE_OR_FLOW_PAIRS, BESIDE_DECLS, "flows")?)
}

/// Equations that cannot hold: the nets of `br` are one node, and its equation says that
/// the potential across it is 5 V, or what another potential makes it. The flow of `br` is
/// in no equation that could tell it. Such a module is not refused, and the unknown of the
/// flow stays: the simulator finds that its equations have no solution. Only that the
/// unknown is there is held here, with the pairs of the descriptor.
pub fn no_solution() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    let cases = [
        "V(a, n1) <+ 0.0; V(br) <+ 5.0; I(b, c) <+ 0.5 * I(br);",
        "V(a, n1) <+ 0.0; V(br) <+ 5.0;",
        "V(a, n1) <+ 0.0; V(br) <+ 2e3 * V(c); I(b, c) <+ 0.5 * I(br);",
        "V(tie) <+ 0.0; V(br) <+ 5.0; I(b, c) <+ 0.5 * I(br);",
    ];
    let mut differences: Vec<String> = Vec::new();
    let mut by_case: Vec<(&str, usize)> = Vec::new();
    for (k, stmts) in cases.iter().enumerate() {
        let before = differences.len();
        for compact in [true, false] {
            let tmp_dir = Utf8PathBuf::try_from(std::env::temp_dir())?;
            let root_file = tmp_dir.join(format!("openvaf_tie_flow_unsolved_{compact}_{k}.va"));
            std::fs::write(&root_file, text(BESIDE_DECLS, &format!("{stmts} {REST}")))?;
            let libs = compile_and_load_modules(&root_file, compact);
            let desc = libs.iter().find(|desc| unsafe { osdi_str(desc.name) } == "pf").unwrap();
            let model = desc.new_model();
            model.process_params()?;
            let mut instance = model.new_instance();
            let sim = instance.mock_simulation(&model, desc.num_terminals, 300.0)?;
            let mut unknowns: Vec<&str> =
                sim.nodes.iter().copied().filter(|node| *node != "gnd").collect();
            unknowns.sort_unstable();
            if unknowns != ["a", "b", "c", "flow(br)"] {
                differences
                    .push(format!("compact={compact} {stmts}: the unknowns are {unknowns:?}"));
            }
        }
        if differences.len() > before {
            by_case.push((*stmts, differences.len() - before));
        }
    }
    no_differences((differences, by_case))
}

/// The declarations of the modules of [`reference_node`]: two nets that are declared ground
const GROUND_DECLS: &str = "electrical g0, g9; ground g0; ground g9; branch (g0) bg; \
                            branch (g0, g9) bgg; branch (g0, g0) bg0;";

// A declared branch with the reference node at both ends: from a net that is declared
// ground, between two such nets, from such a net to itself. A source of potential there has
// no potential across it, as one from a net to itself has none ([`BESIDE`]): -e / r.
const AT_THE_REFERENCE: &[Beside] = &[
    Beside {
        what: "a declared branch from a net that is declared ground",
        stmts: "V(bg) <+ 2e3 * I(bg) + 2e-3; I(b, c) <+ 0.5e6 * I(bg);",
        twin: "I(b, c) <+ 0.5e6 * (-1e-6);",
        nets: ("a", "n1"),
        settings: &[(0.0, 0.0, false, &["flow(bg)"])],
    },
    Beside {
        what: "a branch between two nets that are declared ground",
        stmts: "V(bgg) <+ 1e-3 * I(bgg) - 3.0; I(b, c) <+ 1e-4 * I(bgg);",
        twin: "I(b, c) <+ 1e-4 * 3e3;",
        nets: ("a", "n1"),
        settings: &[(0.0, 0.0, false, &["flow(bgg)"])],
    },
    Beside {
        what: "a branch from a net that is declared ground to itself",
        stmts: "V(bg0) <+ 1e9 * I(bg0) + 5e-6; I(b, c) <+ 1e14 * I(bg0);",
        twin: "I(b, c) <+ 1e14 * (-5e-15);",
        nets: ("a", "n1"),
        settings: &[(0.0, 0.0, false, &["flow(bg0)"])],
    },
    // As before: what is contributed to the unnamed branch there is in no equation, and a
    // probe of its flow is zero (no unknown is the flow from the reference node to itself).
    // So is a flow that is contributed to a declared branch there, and a potential of zero.
    Beside {
        what: "the unnamed branch from a net that is declared ground",
        stmts: "V(g0) <+ 2.0 * I(g0) + 0.25; I(b, c) <+ 0.5 * I(g0);",
        twin: "",
        nets: ("a", "n1"),
        settings: &[(0.0, 0.0, false, &[])],
    },
    Beside {
        what: "a flow and a potential of zero on declared branches at the reference node",
        stmts: "I(bg) <+ 0.125; V(bgg) <+ 0.0; I(b, c) <+ 0.5 * I(bg) + 0.5 * I(bgg);",
        twin: "",
        nets: ("a", "n1"),
        settings: &[(0.0, 0.0, false, &[])],
    },
];

// the nets that are declared ground are at the reference node, and no flow has a pair
const AT_THE_REFERENCE_PAIRS: &[Marks] = &[
    (
        "a declared branch from a net that is declared ground",
        "V(bg) <+ 2e3 * I(bg) + 2e-3; I(b, c) <+ 0.5e6 * I(bg);",
        &["(g0, gnd)", "(g9, gnd)", "(n2, gnd)"],
        &[(0.0, 0.0, &["(g0, gnd)", "(g9, gnd)", "(n2, gnd)"])],
    ),
    (
        "a branch between two nets that are declared ground",
        "V(bgg) <+ 1e-3 * I(bgg) - 3.0; I(b, c) <+ 1e-4 * I(bgg);",
        &["(g0, gnd)", "(g9, gnd)", "(n2, gnd)"],
        &[(0.0, 0.0, &["(g0, gnd)", "(g9, gnd)", "(n2, gnd)"])],
    ),
];

/// A source of potential with the reference node at both ends
pub fn reference_node() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }
    let (mut differences, mut by_case) =
        beside_differences(AT_THE_REFERENCE, GROUND_DECLS, "reference")?;
    let pairs = pairs_differences(AT_THE_REFERENCE_PAIRS, GROUND_DECLS, "reference")?;
    differences.extend(pairs.0);
    by_case.extend(pairs.1);
    no_differences((differences, by_case))
}

/// A module with two branches between the same two nets, and an instance of it that is set
/// up several times, as a simulator does for another temperature or another value of a
/// parameter
struct Setups {
    what: &'static str,
    /// the name of the module, the two nets of its branches `b1` and `b2`, its parameters,
    /// and the statements of the two branches
    name: &'static str,
    nets: &'static str,
    decls: &'static str,
    stmts: &'static str,
    /// two states of an instance
    states: [State; 2],
}

/// A state of an instance, and what a call of its set-up in that state leaves
struct State {
    name: &'static str,
    temperature: f64,
    /// the integer parameters of the instance
    params: &'static [(&'static str, i32)],
    /// the pairs that the call marks, in the order of their names
    marks: &'static [&'static str],
    rows: &'static [SetupRow],
}

/// A flow, the potential of c, the residual of the row of that flow and its derivatives that
/// are not zero
type SetupRow = (&'static str, f64, f64, &'static [(&'static str, f64)]);

/// What the caller does with the array `collapsed` of an instance around a call of its
/// set-up
#[derive(Clone, Copy, Debug, PartialEq)]
enum Caller {
    /// nothing: the array is as the calls before have left it
    Keeps,
    /// clears it before the call, and joins what it held to what the call has set
    Joins,
    /// clears it before each call
    Clears,
}

/// The two branches of the review's module: the first one a potential of zero where `$tie`
/// holds, 2 kOhm and 2 mV otherwise; the second one a potential of zero where c is above
/// 0.5 V, 47 Ohm and 1 kV otherwise
macro_rules! switched {
    ($tie:literal) => {
        concat!(
            "if (",
            $tie,
            ") V(b1) <+ 0; else begin V(b1) <+ 2k*I(b1) + 2m; I(c) <+ 3*I(b1); end \
             if (V(c) > 0.5) V(b2) <+ 0; else begin V(b2) <+ 47*I(b2) + 1k; I(c) <+ 5*I(b2); end"
        )
    };
}

// The row of the flow of the second branch, with a at 1 V, n at 0.4 V, b at 0.2 V and every
// flow at 0.3 A, in an instance whose nodes are those of the last call of its set-up.
//
// Where that call has marked the pair of the two nets (the first branch is the potential of
// zero now), a and n are one node: with c at 0.25 V the branch is its source, 47 * 0.3 + 1000
// with nothing across it, and with c at 0.75 V it is a potential of zero on one node, and
// the row is the flow itself.
const TIE_ON: &[SetupRow] = &[
    ("flow(b2)", 0.25, 1014.1, &[("flow(b2)", 47.0)]),
    ("flow(b2)", 0.75, 0.3, &[("flow(b2)", 1.0)]),
];

// Where that call has not marked it, a and n are two nodes with 0.6 V between them: the
// source less that, and with c at 0.75 V a source of 0 V between two nodes, whatever a call
// before has marked. (The row was the flow itself there where the array of the instance
// still held the mark of an earlier call: the evaluation read the array, which is the
// simulator's.)
const TIE_OFF: &[SetupRow] = &[
    ("flow(b2)", 0.25, 1013.5, &[("a", -1.0), ("flow(b2)", 47.0), ("n", 1.0)]),
    ("flow(b2)", 0.75, -0.6, &[("a", -1.0), ("n", 1.0)]),
];

/// The same with the branches from n to a: -0.6 V across them
const TIE_OFF_REVERSED: &[SetupRow] = &[
    ("flow(b2)", 0.25, 1014.7, &[("a", 1.0), ("flow(b2)", 47.0), ("n", -1.0)]),
    ("flow(b2)", 0.75, 0.6, &[("a", 1.0), ("n", -1.0)]),
];

const SETUPS: &[Setups] = &[
    Setups {
        what: "the potential of zero of the first branch above 320 K",
        name: "n9_hi",
        nets: "a, n",
        decls: "",
        stmts: switched!("$temperature > 320"),
        states: [
            State {
                name: "on",
                temperature: 340.15,
                params: &[],
                marks: &["(a, n)", "(flow(b1), gnd)"],
                rows: TIE_ON,
            },
            State { name: "off", temperature: 300.15, params: &[], marks: &[], rows: TIE_OFF },
        ],
    },
    Setups {
        what: "the potential of zero of the first branch below 320 K",
        name: "n9_lo",
        nets: "a, n",
        decls: "",
        stmts: switched!("$temperature < 320"),
        states: [
            State {
                name: "on",
                temperature: 300.15,
                params: &[],
                marks: &["(a, n)", "(flow(b1), gnd)"],
                rows: TIE_ON,
            },
            State { name: "off", temperature: 340.15, params: &[], marks: &[], rows: TIE_OFF },
        ],
    },
    Setups {
        what: "the potential of zero of the first branch by a parameter of the instance",
        name: "n9_par",
        nets: "a, n",
        decls: "(* type = \"instance\" *) parameter integer on = 0;",
        stmts: switched!("on > 0"),
        states: [
            State {
                name: "on",
                temperature: 300.15,
                params: &[("on", 1)],
                marks: &["(a, n)", "(flow(b1), gnd)"],
                rows: TIE_ON,
            },
            State {
                name: "off",
                temperature: 300.15,
                params: &[("on", 0)],
                marks: &[],
                rows: TIE_OFF,
            },
        ],
    },
    Setups {
        what: "the two branches from n to a",
        name: "n9_rev",
        nets: "n, a",
        decls: "",
        stmts: switched!("$temperature > 320"),
        states: [
            State {
                name: "on",
                temperature: 340.15,
                params: &[],
                marks: &["(flow(b1), gnd)", "(n, a)"],
                rows: TIE_ON,
            },
            State {
                name: "off",
                temperature: 300.15,
                params: &[],
                marks: &[],
                rows: TIE_OFF_REVERSED,
            },
        ],
    },
    // No branch under a condition of the solution: what the exit of the set-up asks of the
    // pair of the two nets. In the first state the second branch is the potential of zero
    // and the first one its source beside it, 2000 * 0.3 + 0.002 with nothing across it. In
    // the second state the first branch is a potential of zero whose flow is read: it stays
    // a branch between two nodes, the flow of a source of 0 V, and that call marks nothing.
    // (Its flow was taken away there where the array still held the pair of the nets from an
    // earlier call: the exit copied that entry.)
    Setups {
        what: "a potential of zero whose flow is read, behind a set-up with the one node",
        name: "n9_read",
        nets: "a, n",
        decls: "(* type = \"instance\" *) parameter integer p1 = 0; \
                (* type = \"instance\" *) parameter integer p2 = 0; \
                (* type = \"instance\" *) parameter integer q = 0;",
        stmts: "if (p1 > 0) V(b1) <+ 0; else V(b1) <+ 2k*I(b1) + 2m; \
                if (q > 0) I(c) <+ 3*I(b1); \
                if (p2 > 0) V(b2) <+ 0; else begin V(b2) <+ 47*I(b2) + 1k; I(c) <+ 5*I(b2); end",
        states: [
            State {
                name: "the second branch the potential of zero",
                temperature: 300.15,
                params: &[("p1", 0), ("p2", 1), ("q", 0)],
                marks: &["(a, n)", "(flow(b2), gnd)"],
                rows: &[
                    ("flow(b1)", 0.25, 600.002, &[("flow(b1)", 2000.0)]),
                    ("flow(b1)", 0.75, 600.002, &[("flow(b1)", 2000.0)]),
                ],
            },
            State {
                name: "the first branch a potential of zero whose flow is read",
                temperature: 300.15,
                params: &[("p1", 1), ("p2", 0), ("q", 1)],
                marks: &[],
                rows: &[
                    ("flow(b1)", 0.25, -0.6, &[("a", -1.0), ("n", 1.0)]),
                    ("flow(b2)", 0.25, 1013.5, &[("a", -1.0), ("flow(b2)", 47.0), ("n", 1.0)]),
                    ("flow(b1)", 0.75, -0.6, &[("a", -1.0), ("n", 1.0)]),
                    ("flow(b2)", 0.75, 1013.5, &[("a", -1.0), ("flow(b2)", 47.0), ("n", 1.0)]),
                ],
            },
        ],
    },
];

/// The states of the calls of the set-up of one instance, one after the other
const CALLS: &[&[usize]] = &[&[0, 1], &[1, 0], &[0, 1, 0]];

/// What the caller that keeps the array has in an entry that an earlier call has set: not
/// zero, and not what the set-up stores
const KEPT: u8 = 2;

/// The state of an instance is that of the last call of its set-up: a simulator calls the
/// set-up of an instance again for another temperature or another value of a parameter, and
/// the array `collapsed` of the instance is the simulator's, which may keep in it what an
/// earlier call has set. Each call marks the pairs of its own state and clears no entry,
/// and the rows of the evaluation behind it are those of that state, with the nodes that
/// the call says: for each module of [`SETUPS`], each order of [`CALLS`] and each
/// [`Caller`], with `-s` and without.
pub fn setups() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    let mut differences: Vec<String> = Vec::new();
    let mut by_case: Vec<(&str, usize)> = Vec::new();
    for case in SETUPS {
        let before = differences.len();
        for compact in [true, false] {
            let tmp_dir = Utf8PathBuf::try_from(std::env::temp_dir())?;
            let root_file =
                tmp_dir.join(format!("openvaf_tie_flow_setups_{compact}_{}.va", case.name));
            let Setups { name, nets, decls, stmts, .. } = case;
            let module = format!(
                "`include \"disciplines.vams\"\nmodule {name}(a, b, c);\n    inout a, b, c;\n    \
                 electrical a, b, c;\n    electrical n;\n    branch ({nets}) b1;\n    \
                 branch ({nets}) b2;\n    {decls}\n    analog begin\n        {stmts}\n        \
                 I(n, b) <+ 1m*V(n, b);\n    end\nendmodule\n"
            );
            std::fs::write(&root_file, module)?;
            let libs = compile_and_load_modules(&root_file, compact);
            let desc =
                libs.iter().find(|desc| unsafe { osdi_str(desc.name) } == case.name).unwrap();
            let names: Vec<&str> =
                desc.nodes().iter().map(|node| unsafe { osdi_str(node.name) }).collect();
            let pair = |&OsdiNodePair { node_1, node_2 }: &OsdiNodePair| {
                let lo = if node_2 == u32::MAX { "gnd" } else { names[node_2 as usize] };
                format!("({}, {lo})", names[node_1 as usize])
            };
            for calls in CALLS {
                for caller in [Caller::Keeps, Caller::Joins, Caller::Clears] {
                    let model = desc.new_model();
                    model.process_params()?;
                    let instance = model.new_instance();
                    for (call, &state) in calls.iter().enumerate() {
                        let state = &case.states[state];
                        let at = format!(
                            "compact={compact} {name} ({}), the caller {caller:?}, the calls \
                             {:?}, behind call {} ({})",
                            case.what,
                            calls.iter().map(|&it| case.states[it].name).collect::<Vec<_>>(),
                            call + 1,
                            state.name
                        );
                        for &(param, val) in state.params {
                            instance.set_int_param(desc.param_id(param), val);
                        }
                        let marks = instance.collapsed_marks();
                        let held: Vec<bool> = marks.iter().map(|mark| mark.get() != 0).collect();
                        for mark in marks {
                            let kept = caller == Caller::Keeps && mark.get() != 0;
                            mark.set(if kept { KEPT } else { 0 });
                        }
                        let given: Vec<u8> = marks.iter().map(|mark| mark.get()).collect();
                        instance.setup_again(
                            &model,
                            desc.num_terminals,
                            state.temperature,
                            call == 0,
                        )?;
                        // what this call has written: 1 where it marks a pair
                        let set: Vec<bool> = zip(&given, marks)
                            .map(|(&given, mark)| mark.get() != 0 && mark.get() != given)
                            .collect();
                        if zip(&given, marks).any(|(&given, mark)| given != 0 && mark.get() == 0) {
                            differences.push(format!("{at}: the call has cleared an entry"));
                        }
                        let mut found: Vec<String> = zip(desc.collapsible(), &set)
                            .filter(|(_, set)| **set)
                            .map(|(nodes, _)| pair(nodes))
                            .collect();
                        found.sort_unstable();
                        if found != state.marks {
                            differences.push(format!(
                                "{at}: the call has set the pairs {found:?}, expected {:?}",
                                state.marks
                            ));
                        }
                        // the nodes of the instance as this call says them
                        for (mark, &set) in zip(marks, &set) {
                            mark.set(set.into());
                        }
                        let internal_nodes = instance.collapse_nodes(desc.num_terminals);
                        let mut sim = instance.mock_nodes(desc.num_terminals, internal_nodes);
                        // and the array as the caller has it behind the call
                        for ((mark, &set), &held) in zip(zip(marks, &set), &held) {
                            mark.set((set || (caller != Caller::Clears && held)).into());
                        }
                        let unknowns: Vec<&'static str> =
                            sim.nodes.iter().copied().filter(|node| *node != "gnd").collect();
                        for &(flow, c, residual, derivatives) in state.rows {
                            if !unknowns.contains(&flow) {
                                differences.push(format!(
                                    "{at}: {flow} is no unknown (the unknowns: {unknowns:?})"
                                ));
                                continue;
                            }
                            sim.clear();
                            for &unknown in &unknowns {
                                let value = match unknown {
                                    "a" => 1.0,
                                    "b" => 0.2,
                                    "c" => c,
                                    "n" => 0.4,
                                    _ => 0.3,
                                };
                                sim.set_voltage(unknown, value);
                            }
                            let flags = EvalFlags::ANALYSIS_DC | EvalFlags::CALC_OP;
                            instance.eval(&model, &mut sim, flags);
                            instance.load_dae(&model, &mut sim);
                            let found = sim.read_residual(flow).0;
                            if (found - residual).abs() > 1e-9 {
                                differences.push(format!(
                                    "{at}: with c at {c} V the residual of the row of {flow} is \
                                     {found}, expected {residual}"
                                ));
                            }
                            for &unknown in &unknowns {
                                let found =
                                    sim.read_jacobian_entry(flow, unknown).map_or(0.0, |it| it.0);
                                let expected = derivatives
                                    .iter()
                                    .find(|it| it.0 == unknown)
                                    .map_or(0.0, |it| it.1);
                                if (found - expected).abs() > 1e-9 {
                                    differences.push(format!(
                                        "{at}: with c at {c} V the derivative of the row of \
                                         {flow} by {unknown} is {found}, expected {expected}"
                                    ));
                                }
                            }
                        }
                    }
                }
            }
        }
        if differences.len() > before {
            by_case.push((case.what, differences.len() - before));
        }
    }
    no_differences((differences, by_case))
}

/// A module with the terminals a, b and c, and an instance of it that a simulator sets up
/// again and again: the states of the instance, and orders of them
struct Switched {
    what: &'static str,
    name: &'static str,
    /// the declarations and the statements of the module, and the modules that it has
    /// instances of
    decls: &'static str,
    stmts: &'static str,
    leaves: &'static str,
    states: &'static [Switch],
    /// orders of calls of the set-up of one instance: the states of the calls
    calls: &'static [&'static [usize]],
}

/// A state of an instance, and what a call of its set-up in that state leaves
struct Switch {
    name: &'static str,
    temperature: f64,
    /// the integer parameters of the model, and those of the instance
    model: &'static [(&'static str, i32)],
    instance: &'static [(&'static str, i32)],
    /// the pairs that the call marks, in the order of their names
    marks: &'static [&'static str],
    /// the unknowns of the instance behind the call, in the order of their names
    unknowns: &'static [&'static str],
    rows: &'static [SetupRow],
}

/// What a call marks where the first of two branches from a to n is the potential of zero,
/// the unknowns behind that call, and those behind a call that marks nothing
const MARKS_ON: &[&str] = &["(a, n)", "(flow(b1), gnd)"];
const UNKNOWNS_ON: &[&str] = &["a", "b", "c", "flow(b2)"];
const UNKNOWNS_OFF: &[&str] = &["a", "b", "c", "flow(b1)", "flow(b2)", "n"];

// The rows of [`TIE_OFF`], and the row of the first branch, which is its source there:
// 2000 * 0.3 + 0.002 less the 0.6 V between a and n
const ROWS_OFF: &[SetupRow] = &[
    ("flow(b1)", 0.25, 599.402, &[("a", -1.0), ("flow(b1)", 2000.0), ("n", 1.0)]),
    ("flow(b1)", 0.75, 599.402, &[("a", -1.0), ("flow(b1)", 2000.0), ("n", 1.0)]),
    ("flow(b2)", 0.25, 1013.5, &[("a", -1.0), ("flow(b2)", 47.0), ("n", 1.0)]),
    ("flow(b2)", 0.75, -0.6, &[("a", -1.0), ("n", 1.0)]),
];

/// The two states of the branches of [`switched`] from a to n: the first branch the
/// potential of zero (above 320 K), and its source
const ON: Switch = Switch {
    name: "on",
    temperature: 340.15,
    model: &[],
    instance: &[],
    marks: MARKS_ON,
    unknowns: UNKNOWNS_ON,
    rows: TIE_ON,
};
const OFF: Switch = Switch {
    name: "off",
    temperature: 300.15,
    model: &[],
    instance: &[],
    marks: &[],
    unknowns: UNKNOWNS_OFF,
    rows: ROWS_OFF,
};

/// Orders of two states (the first one with the potential of zero): each after the other,
/// and six calls with a state that comes again
const TWO_STATES: &[&[usize]] = &[&[0, 1], &[1, 0], &[0, 1, 0, 0, 1, 1], &[1, 0, 1, 1, 0, 0]];

/// Orders of the four states of two switches: neither, the first, the second, both
const FOUR_STATES: &[&[usize]] =
    &[&[0, 1, 2, 3], &[3, 2, 1, 0], &[1, 0, 1, 1, 0, 0], &[2, 1, 3, 0, 2, 2, 1, 1]];

/// The same two branches in a module that an instance is of, with the parameter of the
/// instance for the first one
const LEAF: &str = concat!(
    "module s9_leaf(a, b, c);\n    inout a, b, c;\n    electrical a, b, c;\n    \
     parameter integer sw = 0;\n    branch (a, b) b1;\n    branch (a, b) b2;\n    \
     analog begin\n        ",
    switched!("sw == 1"),
    "\n    end\nendmodule\n"
);

// The rows are those of `setups`: a at 1 V, n at 0.4 V, b at 0.2 V, a net m at 0.05 V and
// every flow at 0.3 A, in an instance whose nodes are those of the last call of its set-up.
// A source of potential `V <+ r * I + e` has the row r * 0.3 + e less what is across the
// branch, a potential of zero between two nodes has less what is across it, and one between
// two nets that the last call has made one node has the flow itself. A source of flow
// `I <+ g * V + j` whose flow is an unknown has g times what is across the branch and j,
// less the flow.
/// The module of `setups` with the potential of zero of the first branch by a parameter of
/// the model
const BY_MODEL: Switched = Switched {
    what: "the potential of zero of the first branch by a parameter of the model",
    name: "s9_model",
    decls: "electrical n; branch (a, n) b1; branch (a, n) b2; parameter integer sw = 0;",
    stmts: concat!(switched!("sw == 1"), " I(n, b) <+ 1m*V(n, b);"),
    leaves: "",
    states: &[
        Switch { temperature: 300.15, model: &[("sw", 1)], ..ON },
        Switch { model: &[("sw", 0)], ..OFF },
    ],
    calls: TWO_STATES,
};

// The source of the second branch is contributed in every evaluation, 330 Ohm and
// -0.66 V: the branch is that source with c at 0.75 V as well, 330 * 0.3 - 0.66.
const WITH_SOURCE: Switched = Switched {
    what: "a source of potential and a potential of zero on the second branch",
    name: "s9_source",
    decls: "electrical n; branch (a, n) b1; branch (a, n) b2;",
    stmts: "if ($temperature > 320) V(b1) <+ 0; \
            else begin V(b1) <+ 2k*I(b1) + 2m; I(c) <+ 3*I(b1); end \
            V(b2) <+ 330*I(b2) - 0.66; if (V(c) > 0.5) V(b2) <+ 0; I(c) <+ 5*I(b2); \
            I(n, b) <+ 1m*V(n, b);",
    leaves: "",
    states: &[
        Switch {
            rows: &[
                ("flow(b2)", 0.25, 98.34, &[("flow(b2)", 330.0)]),
                ("flow(b2)", 0.75, 98.34, &[("flow(b2)", 330.0)]),
            ],
            ..ON
        },
        Switch {
            rows: &[
                ("flow(b1)", 0.25, 599.402, &[("a", -1.0), ("flow(b1)", 2000.0), ("n", 1.0)]),
                ("flow(b1)", 0.75, 599.402, &[("a", -1.0), ("flow(b1)", 2000.0), ("n", 1.0)]),
                ("flow(b2)", 0.25, 97.74, &[("a", -1.0), ("flow(b2)", 330.0), ("n", 1.0)]),
                ("flow(b2)", 0.75, 97.74, &[("a", -1.0), ("flow(b2)", 330.0), ("n", 1.0)]),
            ],
            ..OFF
        },
    ],
    calls: TWO_STATES,
};

// Each branch a potential of zero or a source of flow whose flow is read: 1 mS beside
// 5 uA, and 2 mS beside 7 uA. Beside the potential of zero of the other one a branch has
// what is contributed to it, and where both are one there is no flow.
const TWO_FLOWS: Switched = Switched {
    what: "two branches that are each a source of flow or a potential of zero",
    name: "s9_flows",
    decls: "electrical n; branch (a, n) b1; branch (a, n) b2; \
            (* type = \"instance\" *) parameter integer p2 = 0;",
    stmts: "if ($temperature > 320) V(b1) <+ 0; \
            else begin I(b1) <+ 1m*V(b1) + 5u; I(c) <+ 3*I(b1); end \
            if (p2 == 1) V(b2) <+ 0; else begin I(b2) <+ 2m*V(b2) + 7u; I(c) <+ 5*I(b2); end \
            I(n, b) <+ 1m*V(n, b);",
    leaves: "",
    states: &[
        Switch {
            name: "neither",
            instance: &[("p2", 0)],
            rows: &[
                ("flow(b1)", 0.25, -0.299395, &[("a", 1e-3), ("flow(b1)", -1.0), ("n", -1e-3)]),
                ("flow(b1)", 0.75, -0.299395, &[("a", 1e-3), ("flow(b1)", -1.0), ("n", -1e-3)]),
                ("flow(b2)", 0.25, -0.298793, &[("a", 2e-3), ("flow(b2)", -1.0), ("n", -2e-3)]),
                ("flow(b2)", 0.75, -0.298793, &[("a", 2e-3), ("flow(b2)", -1.0), ("n", -2e-3)]),
            ],
            ..OFF
        },
        Switch {
            name: "first",
            instance: &[("p2", 0)],
            rows: &[
                ("flow(b2)", 0.25, -0.299993, &[("flow(b2)", -1.0)]),
                ("flow(b2)", 0.75, -0.299993, &[("flow(b2)", -1.0)]),
            ],
            ..ON
        },
        Switch {
            name: "second",
            temperature: 300.15,
            instance: &[("p2", 1)],
            marks: &["(a, n)", "(flow(b2), gnd)"],
            unknowns: &["a", "b", "c", "flow(b1)"],
            rows: &[
                ("flow(b1)", 0.25, -0.299995, &[("flow(b1)", -1.0)]),
                ("flow(b1)", 0.75, -0.299995, &[("flow(b1)", -1.0)]),
            ],
            ..ON
        },
        Switch {
            name: "both",
            instance: &[("p2", 1)],
            marks: &["(a, n)", "(flow(b1), gnd)", "(flow(b2), gnd)"],
            unknowns: &["a", "b", "c"],
            rows: &[],
            ..ON
        },
    ],
    calls: FOUR_STATES,
};

const SETUPS_MORE: &[Switched] = &[
    BY_MODEL,
    Switched {
        what: "the potential of zero of the first branch between 310 K and 330 K",
        name: "s9_window",
        decls: "electrical n; branch (a, n) b1; branch (a, n) b2;",
        stmts: concat!(
            switched!("$temperature > 310 && $temperature < 330"),
            " I(n, b) <+ 1m*V(n, b);"
        ),
        leaves: "",
        states: &[
            Switch { name: "low", ..OFF },
            Switch { name: "mid", temperature: 320.15, ..ON },
            Switch { name: "high", temperature: 340.15, ..OFF },
        ],
        calls: &[&[0, 1, 2], &[2, 1, 0], &[1, 0, 1, 1, 2, 2], &[0, 1, 1, 2, 0, 1, 2, 2]],
    },
    // The third branch has 3 kOhm and 6 mV where it is no potential of zero: 900.006 with
    // nothing across it. Above 330 K the flows of both go with the one node.
    Switched {
        what: "two branches that are the potential of zero above 320 K and above 330 K",
        name: "s9_two",
        decls: "electrical n; branch (a, n) b1; branch (a, n) b2; branch (a, n) b3;",
        stmts: concat!(
            switched!("$temperature > 320"),
            " if ($temperature > 330) V(b3) <+ 0; \
             else begin V(b3) <+ 3k*I(b3) + 6m; I(c) <+ 7*I(b3); end I(n, b) <+ 1m*V(n, b);"
        ),
        leaves: "",
        states: &[
            Switch {
                name: "none",
                marks: &[],
                unknowns: &["a", "b", "c", "flow(b1)", "flow(b2)", "flow(b3)", "n"],
                rows: &[
                    ("flow(b1)", 0.25, 599.402, &[("a", -1.0), ("flow(b1)", 2000.0), ("n", 1.0)]),
                    ("flow(b1)", 0.75, 599.402, &[("a", -1.0), ("flow(b1)", 2000.0), ("n", 1.0)]),
                    ("flow(b2)", 0.25, 1013.5, &[("a", -1.0), ("flow(b2)", 47.0), ("n", 1.0)]),
                    ("flow(b2)", 0.75, -0.6, &[("a", -1.0), ("n", 1.0)]),
                    ("flow(b3)", 0.25, 899.406, &[("a", -1.0), ("flow(b3)", 3000.0), ("n", 1.0)]),
                    ("flow(b3)", 0.75, 899.406, &[("a", -1.0), ("flow(b3)", 3000.0), ("n", 1.0)]),
                ],
                ..OFF
            },
            Switch {
                name: "first",
                temperature: 325.15,
                unknowns: &["a", "b", "c", "flow(b2)", "flow(b3)"],
                rows: &[
                    ("flow(b2)", 0.25, 1014.1, &[("flow(b2)", 47.0)]),
                    ("flow(b2)", 0.75, 0.3, &[("flow(b2)", 1.0)]),
                    ("flow(b3)", 0.25, 900.006, &[("flow(b3)", 3000.0)]),
                    ("flow(b3)", 0.75, 900.006, &[("flow(b3)", 3000.0)]),
                ],
                ..ON
            },
            Switch { name: "both", marks: &["(a, n)", "(flow(b1), gnd)", "(flow(b3), gnd)"], ..ON },
        ],
        calls: &[&[0, 1, 2], &[2, 1, 0], &[1, 0, 1, 1, 2, 2, 0, 0], &[2, 0, 2, 1]],
    },
    // The third branch has no potential of zero of its own: 1 kOhm and 4 mV, 300.004 with
    // nothing across it, in every state.
    Switched {
        what: "a third branch between the two nets, a source of potential",
        name: "s9_three",
        decls: "electrical n; branch (a, n) b1; branch (a, n) b2; branch (a, n) b3;",
        stmts: concat!(
            switched!("$temperature > 320"),
            " V(b3) <+ 1k*I(b3) + 4m; I(c) <+ 7*I(b3); I(n, b) <+ 1m*V(n, b);"
        ),
        leaves: "",
        states: &[
            Switch {
                unknowns: &["a", "b", "c", "flow(b2)", "flow(b3)"],
                rows: &[
                    ("flow(b2)", 0.25, 1014.1, &[("flow(b2)", 47.0)]),
                    ("flow(b2)", 0.75, 0.3, &[("flow(b2)", 1.0)]),
                    ("flow(b3)", 0.25, 300.004, &[("flow(b3)", 1000.0)]),
                    ("flow(b3)", 0.75, 300.004, &[("flow(b3)", 1000.0)]),
                ],
                ..ON
            },
            Switch {
                unknowns: &["a", "b", "c", "flow(b1)", "flow(b2)", "flow(b3)", "n"],
                rows: &[
                    ("flow(b1)", 0.25, 599.402, &[("a", -1.0), ("flow(b1)", 2000.0), ("n", 1.0)]),
                    ("flow(b1)", 0.75, 599.402, &[("a", -1.0), ("flow(b1)", 2000.0), ("n", 1.0)]),
                    ("flow(b2)", 0.25, 1013.5, &[("a", -1.0), ("flow(b2)", 47.0), ("n", 1.0)]),
                    ("flow(b2)", 0.75, -0.6, &[("a", -1.0), ("n", 1.0)]),
                    ("flow(b3)", 0.25, 299.404, &[("a", -1.0), ("flow(b3)", 1000.0), ("n", 1.0)]),
                    ("flow(b3)", 0.75, 299.404, &[("a", -1.0), ("flow(b3)", 1000.0), ("n", 1.0)]),
                ],
                ..OFF
            },
        ],
        calls: TWO_STATES,
    },
    Switched {
        what: "the unnamed branch as the potential of zero",
        name: "s9_unnamed",
        decls: "electrical n; branch (a, n) b2;",
        stmts: "if ($temperature > 320) V(a, n) <+ 0; \
                else begin V(a, n) <+ 2k*I(a, n) + 2m; I(c) <+ 3*I(a, n); end \
                if (V(c) > 0.5) V(b2) <+ 0; \
                else begin V(b2) <+ 47*I(b2) + 1k; I(c) <+ 5*I(b2); end I(n, b) <+ 1m*V(n, b);",
        leaves: "",
        states: &[
            Switch { marks: &["(a, n)", "(flow(a,n), gnd)"], ..ON },
            Switch {
                unknowns: &["a", "b", "c", "flow(a,n)", "flow(b2)", "n"],
                rows: &[
                    ("flow(a,n)", 0.25, 599.402, &[("a", -1.0), ("flow(a,n)", 2000.0), ("n", 1.0)]),
                    ("flow(a,n)", 0.75, 599.402, &[("a", -1.0), ("flow(a,n)", 2000.0), ("n", 1.0)]),
                    ("flow(b2)", 0.25, 1013.5, &[("a", -1.0), ("flow(b2)", 47.0), ("n", 1.0)]),
                    ("flow(b2)", 0.75, -0.6, &[("a", -1.0), ("n", 1.0)]),
                ],
                ..OFF
            },
        ],
        calls: TWO_STATES,
    },
    // No net of the module: the mock makes no node of two terminals, and a and b stay two
    // nodes with 0.8 V between them where the call has marked their pair. The row of the
    // second branch is the flow itself there with c at 0.75 V, as the word of the set-up
    // says, and its source less the 0.8 V with c at 0.25 V.
    Switched {
        what: "the two branches between two terminals",
        name: "s9_terminals",
        decls: "branch (a, b) b1; branch (a, b) b2;",
        stmts: switched!("$temperature > 320"),
        leaves: "",
        states: &[
            Switch {
                marks: &["(a, b)", "(flow(b1), gnd)"],
                rows: &[
                    ("flow(b2)", 0.25, 1013.3, &[("a", -1.0), ("b", 1.0), ("flow(b2)", 47.0)]),
                    ("flow(b2)", 0.75, 0.3, &[("flow(b2)", 1.0)]),
                ],
                ..ON
            },
            Switch {
                unknowns: &["a", "b", "c", "flow(b1)", "flow(b2)"],
                rows: &[
                    ("flow(b1)", 0.25, 599.202, &[("a", -1.0), ("b", 1.0), ("flow(b1)", 2000.0)]),
                    ("flow(b1)", 0.75, 599.202, &[("a", -1.0), ("b", 1.0), ("flow(b1)", 2000.0)]),
                    ("flow(b2)", 0.25, 1013.3, &[("a", -1.0), ("b", 1.0), ("flow(b2)", 47.0)]),
                    ("flow(b2)", 0.75, -0.8, &[("a", -1.0), ("b", 1.0)]),
                ],
                ..OFF
            },
        ],
        calls: TWO_STATES,
    },
    WITH_SOURCE,
    TWO_FLOWS,
    // A flow behind the potential of zero of the second branch: with c at 0.75 V the
    // potential of zero is what the branch is, and with c at 0.25 V the source of flow, 2 mS
    // beside 7 uA (see `later_flow_behind`).
    Switched {
        what: "a flow behind the potential of zero of the second branch",
        name: "s9_behind",
        decls: "electrical n; branch (a, n) b1; branch (a, n) b2;",
        stmts: "if ($temperature > 320) V(b1) <+ 0; \
                else begin V(b1) <+ 2k*I(b1) + 2m; I(c) <+ 3*I(b1); end \
                V(b2) <+ 330*I(b2) - 0.66; if (V(c) > 0.5) V(b2) <+ 0; \
                I(b2) <+ 2m*V(b2) + 7u; I(c) <+ 5*I(b2); I(n, b) <+ 1m*V(n, b);",
        leaves: "",
        states: &[
            Switch {
                rows: &[
                    ("flow(b2)", 0.25, -0.299993, &[("flow(b2)", -1.0)]),
                    ("flow(b2)", 0.75, 0.3, &[("flow(b2)", 1.0)]),
                ],
                ..ON
            },
            Switch {
                rows: &[
                    ("flow(b1)", 0.25, 599.402, &[("a", -1.0), ("flow(b1)", 2000.0), ("n", 1.0)]),
                    ("flow(b1)", 0.75, 599.402, &[("a", -1.0), ("flow(b1)", 2000.0), ("n", 1.0)]),
                    ("flow(b2)", 0.25, -0.298793, &[("a", 2e-3), ("flow(b2)", -1.0), ("n", -2e-3)]),
                    ("flow(b2)", 0.75, -0.6, &[("a", -1.0), ("n", 1.0)]),
                ],
                ..OFF
            },
        ],
        calls: TWO_STATES,
    },
    // Two pairs of nets, each with a word of the set-up: the branches b1 and b2 from a to
    // n, and b3 (a potential of zero by a parameter of the instance, 3 kOhm and 6 mV
    // otherwise) and b4 (a potential of zero with c above 0.5 V, 100 Ohm and 2 V otherwise)
    // from n to m. Between n and m are 0.35 V, and 0.95 V where n is one node with a. The
    // row of b4 follows the word of n and m, and that of b2 the word of a and n.
    Switched {
        what: "two pairs of nets, each with two such branches",
        name: "s9_pairs",
        decls: "electrical n, m; branch (a, n) b1; branch (a, n) b2; branch (n, m) b3; \
                branch (n, m) b4; (* type = \"instance\" *) parameter integer p2 = 0;",
        stmts: concat!(
            switched!("$temperature > 320"),
            " if (p2 == 1) V(b3) <+ 0; else begin V(b3) <+ 3k*I(b3) + 6m; I(c) <+ 7*I(b3); end \
             if (V(c) > 0.5) V(b4) <+ 0; else begin V(b4) <+ 100*I(b4) + 2; I(c) <+ 11*I(b4); end \
             I(m, b) <+ 1m*V(m, b);"
        ),
        leaves: "",
        states: &[
            Switch {
                name: "neither",
                instance: &[("p2", 0)],
                unknowns: &[
                    "a", "b", "c", "flow(b1)", "flow(b2)", "flow(b3)", "flow(b4)", "m", "n",
                ],
                rows: &[
                    ("flow(b1)", 0.25, 599.402, &[("a", -1.0), ("flow(b1)", 2000.0), ("n", 1.0)]),
                    ("flow(b1)", 0.75, 599.402, &[("a", -1.0), ("flow(b1)", 2000.0), ("n", 1.0)]),
                    ("flow(b2)", 0.25, 1013.5, &[("a", -1.0), ("flow(b2)", 47.0), ("n", 1.0)]),
                    ("flow(b2)", 0.75, -0.6, &[("a", -1.0), ("n", 1.0)]),
                    ("flow(b3)", 0.25, 899.656, &[("flow(b3)", 3000.0), ("m", 1.0), ("n", -1.0)]),
                    ("flow(b3)", 0.75, 899.656, &[("flow(b3)", 3000.0), ("m", 1.0), ("n", -1.0)]),
                    ("flow(b4)", 0.25, 31.65, &[("flow(b4)", 100.0), ("m", 1.0), ("n", -1.0)]),
                    ("flow(b4)", 0.75, -0.35, &[("m", 1.0), ("n", -1.0)]),
                ],
                ..OFF
            },
            Switch {
                name: "first",
                instance: &[("p2", 0)],
                unknowns: &["a", "b", "c", "flow(b2)", "flow(b3)", "flow(b4)", "m"],
                rows: &[
                    ("flow(b2)", 0.25, 1014.1, &[("flow(b2)", 47.0)]),
                    ("flow(b2)", 0.75, 0.3, &[("flow(b2)", 1.0)]),
                    ("flow(b3)", 0.25, 899.056, &[("a", -1.0), ("flow(b3)", 3000.0), ("m", 1.0)]),
                    ("flow(b3)", 0.75, 899.056, &[("a", -1.0), ("flow(b3)", 3000.0), ("m", 1.0)]),
                    ("flow(b4)", 0.25, 31.05, &[("a", -1.0), ("flow(b4)", 100.0), ("m", 1.0)]),
                    ("flow(b4)", 0.75, -0.95, &[("a", -1.0), ("m", 1.0)]),
                ],
                ..ON
            },
            Switch {
                name: "second",
                instance: &[("p2", 1)],
                marks: &["(flow(b3), gnd)", "(n, m)"],
                unknowns: &["a", "b", "c", "flow(b1)", "flow(b2)", "flow(b4)", "n"],
                rows: &[
                    ("flow(b1)", 0.25, 599.402, &[("a", -1.0), ("flow(b1)", 2000.0), ("n", 1.0)]),
                    ("flow(b1)", 0.75, 599.402, &[("a", -1.0), ("flow(b1)", 2000.0), ("n", 1.0)]),
                    ("flow(b2)", 0.25, 1013.5, &[("a", -1.0), ("flow(b2)", 47.0), ("n", 1.0)]),
                    ("flow(b2)", 0.75, -0.6, &[("a", -1.0), ("n", 1.0)]),
                    ("flow(b4)", 0.25, 32.0, &[("flow(b4)", 100.0)]),
                    ("flow(b4)", 0.75, 0.3, &[("flow(b4)", 1.0)]),
                ],
                ..OFF
            },
            Switch {
                name: "both",
                instance: &[("p2", 1)],
                marks: &["(a, n)", "(flow(b1), gnd)", "(flow(b3), gnd)", "(n, m)"],
                unknowns: &["a", "b", "c", "flow(b2)", "flow(b4)"],
                rows: &[
                    ("flow(b2)", 0.25, 1014.1, &[("flow(b2)", 47.0)]),
                    ("flow(b2)", 0.75, 0.3, &[("flow(b2)", 1.0)]),
                    ("flow(b4)", 0.25, 32.0, &[("flow(b4)", 100.0)]),
                    ("flow(b4)", 0.75, 0.3, &[("flow(b4)", 1.0)]),
                ],
                ..ON
            },
        ],
        calls: FOUR_STATES,
    },
    // The two branches from n to the reference node, with n at 0.4 V
    Switched {
        what: "the two branches from a net to the reference node",
        name: "s9_reference",
        decls: "electrical n; branch (n) b1; branch (n) b2;",
        stmts: concat!(
            switched!("$temperature > 320"),
            " I(a, n) <+ 1m*V(a, n); I(n, b) <+ 1m*V(n, b);"
        ),
        leaves: "",
        states: &[
            Switch { marks: &["(flow(b1), gnd)", "(n, gnd)"], ..ON },
            Switch {
                rows: &[
                    ("flow(b1)", 0.25, 599.602, &[("flow(b1)", 2000.0), ("n", -1.0)]),
                    ("flow(b1)", 0.75, 599.602, &[("flow(b1)", 2000.0), ("n", -1.0)]),
                    ("flow(b2)", 0.25, 1013.7, &[("flow(b2)", 47.0), ("n", -1.0)]),
                    ("flow(b2)", 0.75, -0.4, &[("n", -1.0)]),
                ],
                ..OFF
            },
        ],
        calls: TWO_STATES,
    },
    // The word of the set-up lies behind the triggers of the events and the samples of the
    // tables of an instance. The event and the table change what flows at c, and no row of
    // a flow.
    Switched {
        what: "the two branches in a module with an event and a table",
        name: "s9_mix",
        decls: "electrical n; branch (a, n) b1; branch (a, n) b2; real held; \
                parameter real xs[0:2] = '{0.0, 1.0, 2.0}; \
                parameter real ys[0:2] = '{0.0, 1.0, 2.0};",
        stmts: concat!(
            "@(cross(V(c) - 0.6, +1)) held = V(c); I(c) <+ 1n*held; \
             I(c) <+ 1u*$table_model(V(c), xs, ys, \"1L\"); ",
            switched!("$temperature > 320"),
            " I(n, b) <+ 1m*V(n, b);"
        ),
        leaves: "",
        states: &[ON, OFF],
        calls: TWO_STATES,
    },
];

/// The module of `case`, with `-s` or without. `tag` tells the files of one test from those
/// of another.
fn switched_descriptor(
    case: &Switched,
    tag: &str,
    compact: bool,
) -> Result<&'static OsdiDescriptor> {
    let tmp_dir = Utf8PathBuf::try_from(std::env::temp_dir())?;
    let root_file = tmp_dir.join(format!("openvaf_tie_flow_{tag}_{compact}_{}.va", case.name));
    let Switched { name, decls, stmts, leaves, .. } = case;
    let module = format!(
        "`include \"disciplines.vams\"\n{leaves}module {name}(a, b, c);\n    inout a, b, c;\n    \
         electrical a, b, c;\n    {decls}\n    analog begin\n        {stmts}\n    end\n\
         endmodule\n"
    );
    std::fs::write(&root_file, module)?;
    let libs = compile_and_load_modules(&root_file, compact);
    Ok(libs.iter().find(|desc| unsafe { osdi_str(desc.name) } == case.name).unwrap())
}

/// One call of the set-up of `instance` in the state `state`, by a caller that does with
/// the array of the instance what `caller` says: the simulation of the instance with the
/// nodes that this call says. What the call has marked and the unknowns that it leaves are
/// those of the state, and it has cleared no entry: what differs goes to `differences`.
fn set_up(
    model: &OsdiModel,
    instance: &OsdiInstance,
    state: &Switch,
    caller: Caller,
    first: bool,
    at: &str,
    differences: &mut Vec<String>,
) -> Result<MockSimulation> {
    let desc = instance.descriptor;
    for &(param, val) in state.model {
        model.set_int_param(desc.param_id(param), val);
    }
    model.process_params()?;
    for &(param, val) in state.instance {
        instance.set_int_param(desc.param_id(param), val);
    }
    let marks = instance.collapsed_marks();
    let held: Vec<bool> = marks.iter().map(|mark| mark.get() != 0).collect();
    for mark in marks {
        let kept = caller == Caller::Keeps && mark.get() != 0;
        mark.set(if kept { KEPT } else { 0 });
    }
    let given: Vec<u8> = marks.iter().map(|mark| mark.get()).collect();
    instance.setup_again(model, desc.num_terminals, state.temperature, first)?;
    // what this call has written: 1 where it marks a pair
    let set: Vec<bool> =
        zip(&given, marks).map(|(&given, mark)| mark.get() != 0 && mark.get() != given).collect();
    if zip(&given, marks).any(|(&given, mark)| given != 0 && mark.get() == 0) {
        differences.push(format!("{at}: the call has cleared an entry"));
    }
    let names: Vec<&str> = desc.nodes().iter().map(|node| unsafe { osdi_str(node.name) }).collect();
    let pair = |&OsdiNodePair { node_1, node_2 }: &OsdiNodePair| {
        let lo = if node_2 == u32::MAX { "gnd" } else { names[node_2 as usize] };
        format!("({}, {lo})", names[node_1 as usize])
    };
    let mut found: Vec<String> = zip(desc.collapsible(), &set)
        .filter(|(_, set)| **set)
        .map(|(nodes, _)| pair(nodes))
        .collect();
    found.sort_unstable();
    if found != state.marks {
        differences.push(format!(
            "{at}: the call has set the pairs {found:?}, expected {:?}",
            state.marks
        ));
    }
    // the nodes of the instance as this call says them
    for (mark, &set) in zip(marks, &set) {
        mark.set(set.into());
    }
    let internal_nodes = instance.collapse_nodes(desc.num_terminals);
    let sim = instance.mock_nodes(desc.num_terminals, internal_nodes);
    // and the array as the caller has it behind the call
    for ((mark, &set), &held) in zip(zip(marks, &set), &held) {
        mark.set((set || (caller != Caller::Clears && held)).into());
    }
    let mut unknowns: Vec<&str> = sim.nodes.iter().copied().filter(|node| *node != "gnd").collect();
    unknowns.sort_unstable();
    if unknowns != state.unknowns {
        differences
            .push(format!("{at}: the unknowns are {unknowns:?}, expected {:?}", state.unknowns));
    }
    Ok(sim)
}

/// The rows `rows` of the simulation `sim` of `instance`, at the values of `setups` and
/// with a net m at 0.05 V: what differs goes to `differences`. In a module with events each
/// row twice, with their triggers written 0 and written 1 as a simulator writes them in
/// front of an evaluation.
fn rows_differences(
    model: &OsdiModel,
    instance: &OsdiInstance,
    sim: &mut MockSimulation,
    rows: &[SetupRow],
    at: &str,
    differences: &mut Vec<String>,
) {
    let unknowns: Vec<&'static str> =
        sim.nodes.iter().copied().filter(|node| *node != "gnd").collect();
    let events = instance.descriptor.events().len();
    for &(flow, c, residual, derivatives) in rows {
        if !unknowns.contains(&flow) {
            differences.push(format!("{at}: {flow} is no unknown (the unknowns: {unknowns:?})"));
            continue;
        }
        for trigger in 0..=i32::from(events > 0) {
            let at = if trigger == 0 { at.to_owned() } else { format!("{at}, the events raised") };
            for event in 0..events {
                instance.set_event_trigger(event, trigger);
            }
            sim.clear();
            for &unknown in &unknowns {
                let value = match unknown {
                    "a" => 1.0,
                    "b" => 0.2,
                    "c" => c,
                    "n" => 0.4,
                    "m" => 0.05,
                    _ => 0.3,
                };
                sim.set_voltage(unknown, value);
            }
            // a simulator that writes the triggers says that it schedules the events
            let mut flags = EvalFlags::ANALYSIS_DC | EvalFlags::CALC_OP;
            if events > 0 {
                flags |= EvalFlags::SCHEDULES_EVENTS;
            }
            instance.eval(model, sim, flags);
            instance.load_dae(model, sim);
            let found = sim.read_residual(flow).0;
            if (found - residual).abs() > 1e-9 {
                differences.push(format!(
                    "{at}: with c at {c} V the residual of the row of {flow} is {found}, \
                     expected {residual}"
                ));
            }
            for &unknown in &unknowns {
                let found = sim.read_jacobian_entry(flow, unknown).map_or(0.0, |it| it.0);
                let expected = derivatives.iter().find(|it| it.0 == unknown).map_or(0.0, |it| it.1);
                if (found - expected).abs() > 1e-9 {
                    differences.push(format!(
                        "{at}: with c at {c} V the derivative of the row of {flow} by {unknown} \
                         is {found}, expected {expected}"
                    ));
                }
            }
        }
    }
}

/// One instance of each module of `cases`, set up in the states of each order of its calls
/// by each [`Caller`], with `-s` and without: the marks, the unknowns and the rows behind
/// every call are those of the state of that call. What differs.
fn switched_differences(cases: &[Switched], tag: &str) -> Result<Differences> {
    let mut differences: Vec<String> = Vec::new();
    let mut by_case: Vec<(&str, usize)> = Vec::new();
    for case in cases {
        let before = differences.len();
        for compact in [true, false] {
            let desc = switched_descriptor(case, tag, compact)?;
            for calls in case.calls {
                for caller in [Caller::Keeps, Caller::Joins, Caller::Clears] {
                    let model = desc.new_model();
                    let instance = model.new_instance();
                    for (call, &state) in calls.iter().enumerate() {
                        let state = &case.states[state];
                        let at = format!(
                            "compact={compact} {} ({}), the caller {caller:?}, the calls {:?}, \
                             behind call {} ({})",
                            case.name,
                            case.what,
                            calls.iter().map(|&it| case.states[it].name).collect::<Vec<_>>(),
                            call + 1,
                            state.name
                        );
                        let first = call == 0;
                        let mut sim =
                            set_up(&model, &instance, state, caller, first, &at, &mut differences)?;
                        let rows = state.rows;
                        rows_differences(&model, &instance, &mut sim, rows, &at, &mut differences);
                    }
                }
            }
        }
        if differences.len() > before {
            by_case.push((case.what, differences.len() - before));
        }
    }
    Ok((differences, by_case))
}

/// The state of an instance is that of the last call of its set-up ([`setups`]), in more
/// modules and behind more calls: the potential of zero of the first branch by a parameter
/// of the model and inside a window of the temperature, two and three branches beside the
/// one under a condition of the solution, the unnamed branch, two terminals, a source and
/// a flow on the second branch, branches that are a source of flow or a potential of zero,
/// two pairs of nets with a word each, the pair of a net and the reference node, and the
/// word behind the trigger of an event and the samples of a table; in orders of up to eight
/// calls in which a state comes again.
pub fn setups_more() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }
    no_differences(switched_differences(SETUPS_MORE, "setups_more")?)
}

/// The module of `setups` with the potential of zero of the first branch by a parameter of
/// the instance, and above 320 K
const BY_PARAMETER: Switched = Switched {
    what: "the potential of zero of the first branch by a parameter of the instance",
    name: "n9_par",
    decls: "electrical n; branch (a, n) b1; branch (a, n) b2; \
            (* type = \"instance\" *) parameter integer on = 0;",
    stmts: concat!(switched!("on > 0"), " I(n, b) <+ 1m*V(n, b);"),
    leaves: "",
    states: &[
        Switch { temperature: 300.15, instance: &[("on", 1)], ..ON },
        Switch { instance: &[("on", 0)], ..OFF },
    ],
    calls: &[&[0, 1], &[1, 0], &[0, 1, 0]],
};
const BY_TEMPERATURE: Switched = Switched {
    what: "the potential of zero of the first branch above 320 K",
    name: "n9_hi",
    decls: "electrical n; branch (a, n) b1; branch (a, n) b2;",
    stmts: concat!(switched!("$temperature > 320"), " I(n, b) <+ 1m*V(n, b);"),
    leaves: "",
    states: &[ON, OFF],
    calls: &[&[0, 1], &[1, 0], &[0, 1, 0]],
};

/// The module of `setups` as the module of an instance, with the parameter of the instance
/// passed down
const INSIDE: Switched = Switched {
    what: "the two branches in the module of an instance",
    name: "s9_inst",
    decls: "electrical n; (* type = \"instance\" *) parameter integer sw = 0; \
            s9_leaf #(.sw(sw)) x1(a, n, c);",
    stmts: "I(n, b) <+ 1m*V(n, b);",
    leaves: LEAF,
    states: &[
        Switch {
            temperature: 300.15,
            instance: &[("sw", 1)],
            marks: &["(a, n)", "(flow(x1__b1), gnd)"],
            unknowns: &["a", "b", "c", "flow(x1__b2)"],
            rows: &[
                ("flow(x1__b2)", 0.25, 1014.1, &[("flow(x1__b2)", 47.0)]),
                ("flow(x1__b2)", 0.75, 0.3, &[("flow(x1__b2)", 1.0)]),
            ],
            ..ON
        },
        Switch {
            instance: &[("sw", 0)],
            unknowns: &["a", "b", "c", "flow(x1__b1)", "flow(x1__b2)", "n"],
            rows: &[
                (
                    "flow(x1__b1)",
                    0.25,
                    599.402,
                    &[("a", -1.0), ("flow(x1__b1)", 2000.0), ("n", 1.0)],
                ),
                (
                    "flow(x1__b1)",
                    0.75,
                    599.402,
                    &[("a", -1.0), ("flow(x1__b1)", 2000.0), ("n", 1.0)],
                ),
                ("flow(x1__b2)", 0.25, 1013.5, &[("a", -1.0), ("flow(x1__b2)", 47.0), ("n", 1.0)]),
                ("flow(x1__b2)", 0.75, -0.6, &[("a", -1.0), ("n", 1.0)]),
            ],
            ..OFF
        },
    ],
    calls: TWO_STATES,
};

/// The calls of the set-ups of two instances of one module: which instance, and its state
const TWO_INSTANCES: &[(usize, usize)] =
    &[(0, 0), (1, 1), (0, 1), (1, 0), (1, 1), (0, 0), (0, 0), (1, 0), (0, 1), (1, 1)];

/// The word of the set-up is that of the instance. The module of `setups` as the module of
/// an instance inside another module, its potential of zero by a parameter that is passed
/// down: the marks, the unknowns and the rows as in [`setups_more`]. And two instances of
/// one module, each set up in a state of its own, by a caller that keeps the arrays and by
/// one that clears them: behind every call the rows of both are those of the last call of
/// each, so that the set-up of one changes nothing of the other.
pub fn setups_instances() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    let (mut differences, mut by_case) = switched_differences(&[INSIDE], "setups_inst")?;

    for case in [&BY_PARAMETER, &BY_TEMPERATURE] {
        let before = differences.len();
        for compact in [true, false] {
            let desc = switched_descriptor(case, "setups_two", compact)?;
            for caller in [Caller::Keeps, Caller::Clears] {
                let model = desc.new_model();
                let instances = [model.new_instance(), model.new_instance()];
                // the state of the last call of each, and its simulation
                let mut last: [Option<(usize, MockSimulation)>; 2] = [None, None];
                for (step, &(which, state)) in TWO_INSTANCES.iter().enumerate() {
                    let at = format!(
                        "compact={compact} {} ({}), two instances, the caller {caller:?}, behind \
                         call {} (instance {} {})",
                        case.name,
                        case.what,
                        step + 1,
                        which + 1,
                        case.states[state].name
                    );
                    let first = last[which].is_none();
                    let instance = &instances[which];
                    let state_of = &case.states[state];
                    let sim =
                        set_up(&model, instance, state_of, caller, first, &at, &mut differences)?;
                    last[which] = Some((state, sim));
                    for (instance, last) in zip(&instances, &mut last) {
                        let Some((state, sim)) = last else { continue };
                        let state = &case.states[*state];
                        let at = format!("{at}: the instance that was set up {} last", state.name);
                        rows_differences(&model, instance, sim, state.rows, &at, &mut differences);
                    }
                }
            }
        }
        if differences.len() > before {
            by_case.push((case.what, differences.len() - before));
        }
    }
    no_differences((differences, by_case))
}

/// The circuit around an instance, solved from zero by Newton steps on the rows of `sim`:
/// a is held at 1 V and c at `c`, and 1 kOhm leads from b to the reference node. The
/// unknowns of the instance and their values, or what is wrong with the equations.
fn solved_circuit(
    model: &OsdiModel,
    instance: &OsdiInstance,
    sim: &mut MockSimulation,
    c: f64,
) -> std::result::Result<Vec<(&'static str, f64)>, String> {
    let nodes: Vec<&'static str> =
        sim.nodes.iter().copied().filter(|node| *node != "gnd").collect();
    let free: Vec<usize> = (0..nodes.len()).filter(|&i| !matches!(nodes[i], "a" | "c")).collect();
    let mut values: Vec<f64> = nodes
        .iter()
        .map(|&node| match node {
            "a" => 1.0,
            "c" => c,
            _ => 0.0,
        })
        .collect();
    let outside = |node: &str| if node == "b" { 1e-3 } else { 0.0 };
    for _ in 0..20 {
        sim.clear();
        for (node, value) in zip(&nodes, &values) {
            sim.set_voltage(node, *value);
        }
        instance.eval(model, sim, EvalFlags::ANALYSIS_DC | EvalFlags::CALC_OP);
        instance.load_dae(model, sim);
        let rhs: Vec<Cx> = free
            .iter()
            .map(|&i| Cx(-sim.read_residual(nodes[i]).0 - outside(nodes[i]) * values[i], 0.0))
            .collect();
        let matrix: Vec<Vec<Cx>> = free
            .iter()
            .map(|&i| {
                free.iter()
                    .map(|&j| {
                        let entry =
                            sim.read_jacobian_entry(nodes[i], nodes[j]).map_or(0.0, |it| it.0);
                        Cx(if i == j { entry + outside(nodes[i]) } else { entry }, 0.0)
                    })
                    .collect()
            })
            .collect();
        let Some(step) = solve(matrix, rhs) else {
            return Err(format!("the matrix of {nodes:?} has no inverse"));
        };
        let mut moved: f64 = 0.0;
        for (&i, step) in zip(&free, step) {
            values[i] += step.0;
            moved = moved.max(step.0.abs() / (1.0 + values[i].abs()));
        }
        if moved < 1e-12 {
            return Ok(zip(nodes, values).collect());
        }
    }
    Err(format!("the equations of {nodes:?} were not solved in 20 steps"))
}

/// A module in the circuit, orders of its states, and the values of the unknowns other
/// than a and c in a state with c at a potential
struct Solved {
    case: &'static Switched,
    calls: &'static [&'static [usize]],
    values: &'static [(usize, f64, &'static [(&'static str, f64)])],
}

// The two branches of `setups` in the circuit. With the one node b is at half of the 1 V
// (1 kOhm inside the module and 1 kOhm outside), and the second branch has -1000 / 47 A
// with c at 0.25 V and nothing with c at 0.75 V. With two nodes and c at 0.25 V the two
// sources are in parallel between a and n in front of the 2 kOhm: the potential across
// them is (1 / 2k + 2m / 2k + 1k / 47) / (1 / 2k + 1 / 2k + 1 / 47), 955.132327603 V. With
// c at 0.75 V the second branch is a source of 0 V between two nodes: the first has
// -2m / 2k, and the second the 0.5 mA of the 2 kOhm less that.
const SOLVED_SETUPS: &[(usize, f64, &[(&str, f64)])] = &[
    (0, 0.25, &[("b", 0.5), ("flow(b2)", -1000.0 / 47.0)]),
    (0, 0.75, &[("b", 0.5), ("flow(b2)", 0.0)]),
    (
        1,
        0.25,
        &[
            ("b", -477.066163801),
            ("flow(b1)", 0.477565163801),
            ("flow(b2)", -0.954631327603),
            ("n", -954.132327603),
        ],
    ),
    (1, 0.75, &[("b", 0.5), ("flow(b1)", -1e-6), ("flow(b2)", 5.01e-4), ("n", 1.0)]),
];

const SOLVED: &[Solved] = &[
    Solved { case: &BY_TEMPERATURE, calls: &[&[0, 1], &[1, 0], &[0, 1, 0]], values: SOLVED_SETUPS },
    Solved { case: &BY_MODEL, calls: &[&[0, 1], &[1, 0], &[0, 1, 0]], values: SOLVED_SETUPS },
    // The source of 330 Ohm and -0.66 V at both potentials of c: 2 mA on the one node, and
    // between two nodes (1 / 2k + 2m / 2k - 0.66 / 330) / (1 / 2k + 1 / 2k + 1 / 330),
    // -0.371932330827 V, across the two sources.
    Solved {
        case: &WITH_SOURCE,
        calls: &[&[0, 1], &[1, 0], &[0, 1, 0]],
        values: &[
            (0, 0.25, &[("b", 0.5), ("flow(b2)", 0.66 / 330.0)]),
            (0, 0.75, &[("b", 0.5), ("flow(b2)", 0.66 / 330.0)]),
            (
                1,
                0.25,
                &[
                    ("b", 0.685966165414),
                    ("flow(b1)", -0.000186966165414),
                    ("flow(b2)", 0.000872932330827),
                    ("n", 1.37193233083),
                ],
            ),
            (
                1,
                0.75,
                &[
                    ("b", 0.685966165414),
                    ("flow(b1)", -0.000186966165414),
                    ("flow(b2)", 0.000872932330827),
                    ("n", 1.37193233083),
                ],
            ),
        ],
    },
    // The two sources of flow: beside the potential of zero of the other one each has its
    // 5 uA or 7 uA, and between two nodes (1 / 2k - 5u - 7u) / (1 / 2k + 1m + 2m),
    // 0.139428571429 V, are across both.
    Solved {
        case: &TWO_FLOWS,
        calls: &[&[1, 0], &[0, 1], &[1, 0, 1], &[2, 1], &[3, 0, 3], &[0, 3, 2]],
        values: &[
            (
                0,
                0.25,
                &[
                    ("b", 0.430285714286),
                    ("flow(b1)", 0.000144428571429),
                    ("flow(b2)", 0.000285857142857),
                    ("n", 0.860571428571),
                ],
            ),
            (
                0,
                0.75,
                &[
                    ("b", 0.430285714286),
                    ("flow(b1)", 0.000144428571429),
                    ("flow(b2)", 0.000285857142857),
                    ("n", 0.860571428571),
                ],
            ),
            (1, 0.25, &[("b", 0.5), ("flow(b2)", 7e-6)]),
            (1, 0.75, &[("b", 0.5), ("flow(b2)", 7e-6)]),
            (2, 0.25, &[("b", 0.5), ("flow(b1)", 5e-6)]),
            (2, 0.75, &[("b", 0.5), ("flow(b1)", 5e-6)]),
            (3, 0.25, &[("b", 0.5)]),
            (3, 0.75, &[("b", 0.5)]),
        ],
    },
];

/// The solution of the circuit behind a set-up that was called before in another state is
/// that of an instance which is set up once in that state: for each module of [`SOLVED`]
/// and each order of its states, by a caller that keeps the array, with `-s` and without,
/// with c at 0.25 V and at 0.75 V, every unknown against the fresh instance, and against
/// the values of the state.
pub fn setups_solved() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    let mut differences: Vec<String> = Vec::new();
    let mut by_case: Vec<(&str, usize)> = Vec::new();
    for Solved { case, calls, values } in SOLVED {
        let before = differences.len();
        for compact in [true, false] {
            let desc = switched_descriptor(case, "setups_solved", compact)?;
            for calls in *calls {
                let model = desc.new_model();
                let instance = model.new_instance();
                for (call, &state) in calls.iter().enumerate() {
                    let at = format!(
                        "compact={compact} {} ({}), the calls {:?}, behind call {} ({})",
                        case.name,
                        case.what,
                        calls.iter().map(|&it| case.states[it].name).collect::<Vec<_>>(),
                        call + 1,
                        case.states[state].name
                    );
                    let state_of = &case.states[state];
                    let (caller, first) = (Caller::Keeps, call == 0);
                    let mut sim =
                        set_up(&model, &instance, state_of, caller, first, &at, &mut differences)?;
                    let fresh_model = desc.new_model();
                    let fresh = fresh_model.new_instance();
                    let fresh_at = format!("{at}: the fresh instance");
                    let mut fresh_sim = set_up(
                        &fresh_model,
                        &fresh,
                        state_of,
                        caller,
                        true,
                        &fresh_at,
                        &mut differences,
                    )?;
                    for c in [0.25, 0.75] {
                        let found = solved_circuit(&model, &instance, &mut sim, c);
                        let expected = solved_circuit(&fresh_model, &fresh, &mut fresh_sim, c);
                        let (found, expected) = match (found, expected) {
                            (Ok(found), Ok(expected)) => (found, expected),
                            (Err(wrong), _) => {
                                differences.push(format!("{at}: with c at {c} V: {wrong}"));
                                continue;
                            }
                            (_, Err(wrong)) => {
                                differences.push(format!("{fresh_at}: with c at {c} V: {wrong}"));
                                continue;
                            }
                        };
                        let same = found.len() == expected.len()
                            && zip(&found, &expected).all(|(found, expected)| {
                                found.0 == expected.0
                                    && (found.1 - expected.1).abs()
                                        <= 1e-12 * (1.0 + expected.1.abs())
                            });
                        if !same {
                            differences.push(format!(
                                "{at}: with c at {c} V the circuit is at {found:?}, and at \
                                 {expected:?} with a fresh instance"
                            ));
                        }
                        let by_hand = values.iter().find(|it| it.0 == state && it.1 == c);
                        let Some(&(_, _, by_hand)) = by_hand else {
                            differences.push(format!("{at}: no values for c at {c} V"));
                            continue;
                        };
                        let mut found: Vec<(&str, f64)> = found
                            .into_iter()
                            .filter(|(unknown, _)| !matches!(*unknown, "a" | "c"))
                            .collect();
                        found.sort_unstable_by_key(|it| it.0);
                        let same = found.len() == by_hand.len()
                            && zip(&found, by_hand).all(|(found, expected)| {
                                found.0 == expected.0
                                    && (found.1 - expected.1).abs()
                                        <= 1e-9 * expected.1.abs() + 1e-12
                            });
                        if !same {
                            differences.push(format!(
                                "{at}: with c at {c} V the circuit is at {found:?}, expected \
                                 {by_hand:?}"
                            ));
                        }
                    }
                }
            }
        }
        if differences.len() > before {
            by_case.push((case.what, differences.len() - before));
        }
    }
    no_differences((differences, by_case))
}

/// A flow behind the potential of zero of a branch does not discard it: "contributing a
/// flow to a branch which already has a value retained for the potential results in the
/// potential being discarded and the branch being converted to a flow source" (Verilog-AMS
/// 2023, 5.6.1.3) holds for the source of potential in front of it, and the potential of
/// zero stays what the branch is, as on the one node that the simulator makes where it is
/// known at the set-up. `V(b2) <+ 4.0 * I(b2) - 1.0; if (V(a, c) > r2) V(b2) <+ 0.0;
/// I(b2) <+ 2.0 * V(b2) + 0.125;` beside the first branch:
///
/// - the potential of zero reached (r2 at 0), one node (r1 at 2): it is all that the branch
///   is, and the row is the flow itself, 0.75 and 1 by the flow: nothing flows;
/// - reached, two nodes (r1 at 0): a source of 0 V, the row is the potential across the
///   branch, -0.375;
/// - not reached (r2 at 5): the flow has discarded the source of potential, and the branch
///   is the source of flow, 2 S beside 0.125 A: what is contributed less the flow, 0.125 -
///   0.75 on the one node and 2 * 0.375 more between two.
///
/// The rows, and the module in the circuit against the module with the flows written out.
pub fn later_flow_behind() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    let rows = [Later {
        what: "a flow behind the potential of zero of a branch with a source of potential",
        stmts: &[FIRST, SOURCE, ZERO, "I(b2) <+ 2.0 * V(b2) + 0.125;", READ],
        flow: "flow(b2)",
        rows: &[
            (2.0, 0.0, &["flow(b2)"], 0.75, &[("flow(b2)", 1.0)]),
            (2.0, 5.0, &["flow(b2)"], -0.625, &[("flow(b2)", -1.0)]),
            (0.0, 0.0, &["flow(b1)", "flow(b2)"], -0.375, &[("a", -1.0), ("n1", 1.0)]),
            (
                0.0,
                5.0,
                &["flow(b1)", "flow(b2)"],
                0.125,
                &[("a", 2.0), ("flow(b2)", -1.0), ("n1", -2.0)],
            ),
        ],
    }];
    // In the twin a source of 0 V between two nodes is the potential of zero whose flow is
    // read: what flows through it less the -0.125 A of the first branch.
    let solved = [Beside {
        what: "a flow behind the potential of zero, in the circuit",
        stmts: "if (r1 > 0.0) V(b1) <+ 0.0; \
                else begin V(b1) <+ 2.0 * I(b1) + 0.25; I(b, c) <+ 0.5 * I(b1); end \
                V(b2) <+ 4.0 * I(b2) - 1.0; if (V(a, c) > r2) V(b2) <+ 0.0; \
                I(b2) <+ 2.0 * V(b2) + 0.125; I(b, c) <+ 0.25 * I(b2);",
        twin: "if (r1 > 0.0) begin V(a, n1) <+ 0.0; \
               if (r2 >= 1.0) I(b, c) <+ 0.25 * 0.125; end \
               else if (r2 >= 1.0) begin \
               I(a, n1) <+ (V(a, n1) - 0.25) / 2.0 + 2.0 * V(a, n1) + 0.125; \
               I(b, c) <+ 0.5 * (V(a, n1) - 0.25) / 2.0 + 0.25 * (2.0 * V(a, n1) + 0.125); end \
               else begin V(a, n1) <+ 0.0; \
               I(b, c) <+ 0.5 * (-0.125) + 0.25 * (I(a, n1) + 0.125); end",
        nets: ("a", "n1"),
        settings: &[
            (2.0, 0.0, true, &["flow(b2)"]),
            (2.0, 5.0, true, &["flow(b2)"]),
            (0.0, 0.0, false, &["flow(b1)", "flow(b2)"]),
            (0.0, 5.0, false, &["flow(b1)", "flow(b2)"]),
        ],
    }];
    let (mut differences, mut by_case) = later_differences(&rows, "", BESIDE_DECLS, "behind")?;
    let solved = beside_differences(&solved, BESIDE_DECLS, "behind")?;
    differences.extend(solved.0);
    by_case.extend(solved.1);
    no_differences((differences, by_case))
}

/// The rows of [`SOURCE_ROWS`] for the unnamed branch from a to n1
const UNNAMED_ROWS: &[LaterRow] = &[
    (2.0, 0.0, &["flow(a,n1)"], 2.0, &[("flow(a,n1)", 4.0)]),
    (2.0, 5.0, &["flow(a,n1)"], 2.0, &[("flow(a,n1)", 4.0)]),
    (
        0.0,
        0.0,
        &["flow(a,n1)", "flow(b1)"],
        1.625,
        &[("a", -1.0), ("flow(a,n1)", 4.0), ("n1", 1.0)],
    ),
    (
        0.0,
        5.0,
        &["flow(a,n1)", "flow(b1)"],
        1.625,
        &[("a", -1.0), ("flow(a,n1)", 4.0), ("n1", 1.0)],
    ),
];

// More forms of a source of potential on a branch with a potential of zero under a
// condition of the solution, beside the first branch: the branch is its source wherever the
// source is reached ([`SOURCE_ROWS`]), however the contributions are written.
const LATER_MORE: &[Later] = &[
    // 1 Ohm, and 3 Ohm and -1 V: 4 Ohm and -1 V
    Later {
        what: "three contributions to the branch, the potential of zero between two sources",
        stmts: &[FIRST, "V(b2) <+ 1.0 * I(b2);", ZERO, "V(b2) <+ 3.0 * I(b2) - 1.0;", READ],
        flow: "flow(b2)",
        rows: SOURCE_ROWS,
    },
    // twice 2 Ohm and -0.5 V; the second potential of zero is reached with r2 at 0 as well
    // (b is at 0.25 V)
    Later {
        what: "four contributions to the branch, two potentials of zero and two sources",
        stmts: &[
            FIRST,
            ZERO,
            "V(b2) <+ 2.0 * I(b2) - 0.5; if (V(b, c) > r2) V(b2) <+ 0.0; \
             V(b2) <+ 2.0 * I(b2) - 0.5;",
            READ,
        ],
        flow: "flow(b2)",
        rows: SOURCE_ROWS,
    },
    // r2 at 0: the source and behind it its potential of zero; at 5: the potential of zero
    // first; at 7: the potential of zero or else the source. The potential of zero is
    // reached in each of the three. With r2 at 7 it is all that the branch is: the row is
    // the flow itself on the one node, and the potential across the branch between two.
    Later {
        what: "the potential of zero inside a case statement",
        stmts: &[
            FIRST,
            "kd = r2 > 6.0 ? 2 : (r2 > 1.0 ? 1 : 0); \
             case (kd) \
             0: begin V(b2) <+ 4.0 * I(b2) - 1.0; if (V(a, c) > r2) V(b2) <+ 0.0; end \
             1: begin if (V(a, c) > r2 - 5.0) V(b2) <+ 0.0; V(b2) <+ 4.0 * I(b2) - 1.0; end \
             default: begin if (V(a, c) > r2 - 7.0) V(b2) <+ 0.0; \
             else V(b2) <+ 4.0 * I(b2) - 1.0; end \
             endcase",
            READ,
        ],
        flow: "flow(b2)",
        rows: &[
            (2.0, 0.0, &["flow(b2)"], 2.0, &[("flow(b2)", 4.0)]),
            (2.0, 5.0, &["flow(b2)"], 2.0, &[("flow(b2)", 4.0)]),
            (2.0, 7.0, &["flow(b2)"], 0.75, &[("flow(b2)", 1.0)]),
            (
                0.0,
                0.0,
                &["flow(b1)", "flow(b2)"],
                1.625,
                &[("a", -1.0), ("flow(b2)", 4.0), ("n1", 1.0)],
            ),
            (
                0.0,
                5.0,
                &["flow(b1)", "flow(b2)"],
                1.625,
                &[("a", -1.0), ("flow(b2)", 4.0), ("n1", 1.0)],
            ),
            (0.0, 7.0, &["flow(b1)", "flow(b2)"], -0.375, &[("a", -1.0), ("n1", 1.0)]),
        ],
    },
    Later {
        what: "the potential of zero inside a for loop",
        stmts: &[
            FIRST,
            "for (i = 0; i < 3; i = i + 1) if (V(a, c) > r2) V(b2) <+ 0.0;",
            SOURCE,
            READ,
        ],
        flow: "flow(b2)",
        rows: SOURCE_ROWS,
    },
    // two passes of 2 Ohm and -0.5 V
    Later {
        what: "the source inside a for loop, and behind it the potential of zero",
        stmts: &[FIRST, "for (i = 0; i < 2; i = i + 1) V(b2) <+ 2.0 * I(b2) - 0.5;", ZERO, READ],
        flow: "flow(b2)",
        rows: SOURCE_ROWS,
    },
    // 2 * 0.75 + 4 * 0.75 * 0.75 - 0.75 is 3, and its derivative by the flow 2 + 8 * 0.75
    Later {
        what: "a source of potential that is not linear in the flow",
        stmts: &[FIRST, "V(b2) <+ 2.0 * I(b2) + 4.0 * I(b2) * I(b2) - 0.75;", ZERO, READ],
        flow: "flow(b2)",
        rows: &[
            (2.0, 0.0, &["flow(b2)"], 3.0, &[("flow(b2)", 8.0)]),
            (2.0, 5.0, &["flow(b2)"], 3.0, &[("flow(b2)", 8.0)]),
            (
                0.0,
                0.0,
                &["flow(b1)", "flow(b2)"],
                2.625,
                &[("a", -1.0), ("flow(b2)", 8.0), ("n1", 1.0)],
            ),
            (
                0.0,
                5.0,
                &["flow(b1)", "flow(b2)"],
                2.625,
                &[("a", -1.0), ("flow(b2)", 8.0), ("n1", 1.0)],
            ),
        ],
    },
    Later {
        what: "the unnamed branch, its potential of zero written in the other direction",
        stmts: &[
            FIRST,
            "V(a, n1) <+ 4.0 * I(a, n1) - 1.0; if (V(a, c) > r2) V(n1, a) <+ 0.0; \
             I(b, c) <+ 0.25 * I(a, n1);",
        ],
        flow: "flow(a,n1)",
        rows: UNNAMED_ROWS,
    },
    // The unnamed branch has the direction of its first contribution, from a to n1. The
    // source is written from n1 to a, 4 Ohm and -1 V there: from a to n1 that is 4 Ohm and
    // 1 V, 4 * 0.75 + 1 less what is across the branch.
    Later {
        what: "the unnamed branch, its potential of zero first and its source written in \
               the other direction",
        stmts: &[
            FIRST,
            "if (V(a, c) > r2) V(a, n1) <+ 0.0; V(n1, a) <+ 4.0 * I(n1, a) - 1.0; \
             I(b, c) <+ 0.25 * I(n1, a);",
        ],
        flow: "flow(a,n1)",
        rows: &[
            (2.0, 0.0, &["flow(a,n1)"], 4.0, &[("flow(a,n1)", 4.0)]),
            (2.0, 5.0, &["flow(a,n1)"], 4.0, &[("flow(a,n1)", 4.0)]),
            (
                0.0,
                0.0,
                &["flow(a,n1)", "flow(b1)"],
                3.625,
                &[("a", -1.0), ("flow(a,n1)", 4.0), ("n1", 1.0)],
            ),
            (
                0.0,
                5.0,
                &["flow(a,n1)", "flow(b1)"],
                3.625,
                &[("a", -1.0), ("flow(a,n1)", 4.0), ("n1", 1.0)],
            ),
        ],
    },
];

/// The settings of [`SOURCE_SETTINGS`] for the unnamed branch from a to n1
const UNNAMED_SETTINGS: &[Setting] = &[
    (0.0, 5.0, false, &["flow(a,n1)", "flow(b1)"]),
    (2.0, 5.0, true, &["flow(a,n1)"]),
    (0.0, 0.0, false, &["flow(a,n1)", "flow(b1)"]),
    (2.0, 0.0, true, &["flow(a,n1)"]),
];

// The modules of [`LATER_MORE`] in the circuit, against the module with the flow written
// out: 0.25 A on the one node wherever the source is reached ([`SOURCE_TWIN`]).
const LATER_MORE_SOLVED: &[Beside] = &[
    Beside {
        what: "three contributions to the branch, in the circuit",
        stmts: "if (r1 > 0.0) V(b1) <+ 0.0; \
                else begin V(b1) <+ 2.0 * I(b1) + 0.25; I(b, c) <+ 0.5 * I(b1); end \
                V(b2) <+ 1.0 * I(b2); if (V(a, c) > r2) V(b2) <+ 0.0; \
                V(b2) <+ 3.0 * I(b2) - 1.0; I(b, c) <+ 0.25 * I(b2);",
        twin: SOURCE_TWIN,
        nets: ("a", "n1"),
        settings: SOURCE_SETTINGS,
    },
    Beside {
        what: "four contributions to the branch, in the circuit",
        stmts: "if (r1 > 0.0) V(b1) <+ 0.0; \
                else begin V(b1) <+ 2.0 * I(b1) + 0.25; I(b, c) <+ 0.5 * I(b1); end \
                if (V(a, c) > r2) V(b2) <+ 0.0; V(b2) <+ 2.0 * I(b2) - 0.5; \
                if (V(b, c) > r2) V(b2) <+ 0.0; V(b2) <+ 2.0 * I(b2) - 0.5; \
                I(b, c) <+ 0.25 * I(b2);",
        twin: SOURCE_TWIN,
        nets: ("a", "n1"),
        settings: SOURCE_SETTINGS,
    },
    // with r2 at 7 the potential of zero is all that the branch is on the one node: nothing
    Beside {
        what: "the potential of zero inside a case statement, in the circuit",
        stmts: "if (r1 > 0.0) V(b1) <+ 0.0; \
                else begin V(b1) <+ 2.0 * I(b1) + 0.25; I(b, c) <+ 0.5 * I(b1); end \
                kd = r2 > 6.0 ? 2 : (r2 > 1.0 ? 1 : 0); \
                case (kd) \
                0: begin V(b2) <+ 4.0 * I(b2) - 1.0; if (V(a, c) > r2) V(b2) <+ 0.0; end \
                1: begin if (V(a, c) > r2 - 5.0) V(b2) <+ 0.0; V(b2) <+ 4.0 * I(b2) - 1.0; end \
                default: begin if (V(a, c) > r2 - 7.0) V(b2) <+ 0.0; \
                else V(b2) <+ 4.0 * I(b2) - 1.0; end \
                endcase \
                I(b, c) <+ 0.25 * I(b2);",
        twin: "if (r1 > 0.0) begin V(a, n1) <+ 0.0; \
               if (r2 < 6.0) I(b, c) <+ 0.25 * 0.25; end \
               else begin \
               I(a, n1) <+ (V(a, n1) - 0.25) / 2.0 + (V(a, n1) + 1.0) / 4.0; \
               I(b, c) <+ 0.5 * (V(a, n1) - 0.25) / 2.0 \
               + 0.25 * (V(a, n1) + 1.0) / 4.0; end",
        nets: ("a", "n1"),
        settings: &[
            (0.0, 5.0, false, &["flow(b1)", "flow(b2)"]),
            (2.0, 5.0, true, &["flow(b2)"]),
            (0.0, 0.0, false, &["flow(b1)", "flow(b2)"]),
            (2.0, 0.0, true, &["flow(b2)"]),
            (2.0, 7.0, true, &["flow(b2)"]),
        ],
    },
    Beside {
        what: "the potential of zero inside a for loop, in the circuit",
        stmts: "if (r1 > 0.0) V(b1) <+ 0.0; \
                else begin V(b1) <+ 2.0 * I(b1) + 0.25; I(b, c) <+ 0.5 * I(b1); end \
                for (i = 0; i < 3; i = i + 1) if (V(a, c) > r2) V(b2) <+ 0.0; \
                V(b2) <+ 4.0 * I(b2) - 1.0; I(b, c) <+ 0.25 * I(b2);",
        twin: SOURCE_TWIN,
        nets: ("a", "n1"),
        settings: SOURCE_SETTINGS,
    },
    Beside {
        what: "the source inside a for loop, in the circuit",
        stmts: "if (r1 > 0.0) V(b1) <+ 0.0; \
                else begin V(b1) <+ 2.0 * I(b1) + 0.25; I(b, c) <+ 0.5 * I(b1); end \
                for (i = 0; i < 2; i = i + 1) V(b2) <+ 2.0 * I(b2) - 0.5; \
                if (V(a, c) > r2) V(b2) <+ 0.0; I(b, c) <+ 0.25 * I(b2);",
        twin: SOURCE_TWIN,
        nets: ("a", "n1"),
        settings: SOURCE_SETTINGS,
    },
    // 0 = 2 * i + 4 * i * i - 0.75 has 0.25 A (and -0.75 A, which an iteration that begins
    // without a flow does not reach); with v across the branch the flow is
    // (2 * sqrt(1 + v) - 1) / 4
    Beside {
        what: "a source of potential that is not linear in the flow, in the circuit",
        stmts: "if (r1 > 0.0) V(b1) <+ 0.0; \
                else begin V(b1) <+ 2.0 * I(b1) + 0.25; I(b, c) <+ 0.5 * I(b1); end \
                V(b2) <+ 2.0 * I(b2) + 4.0 * I(b2) * I(b2) - 0.75; \
                if (V(a, c) > r2) V(b2) <+ 0.0; I(b, c) <+ 0.25 * I(b2);",
        twin: "if (r1 > 0.0) begin V(a, n1) <+ 0.0; I(b, c) <+ 0.25 * 0.25; end \
               else begin \
               I(a, n1) <+ (V(a, n1) - 0.25) / 2.0 \
               + (2.0 * sqrt(1.0 + V(a, n1)) - 1.0) / 4.0; \
               I(b, c) <+ 0.5 * (V(a, n1) - 0.25) / 2.0 \
               + 0.25 * (2.0 * sqrt(1.0 + V(a, n1)) - 1.0) / 4.0; end",
        nets: ("a", "n1"),
        settings: SOURCE_SETTINGS,
    },
    Beside {
        what: "the unnamed branch, its potential of zero written in the other direction, in \
               the circuit",
        stmts: "if (r1 > 0.0) V(b1) <+ 0.0; \
                else begin V(b1) <+ 2.0 * I(b1) + 0.25; I(b, c) <+ 0.5 * I(b1); end \
                V(a, n1) <+ 4.0 * I(a, n1) - 1.0; if (V(a, c) > r2) V(n1, a) <+ 0.0; \
                I(b, c) <+ 0.25 * I(a, n1);",
        twin: SOURCE_TWIN,
        nets: ("a", "n1"),
        settings: UNNAMED_SETTINGS,
    },
    // 0.25 A from n1 to a
    Beside {
        what: "the unnamed branch, its source written in the other direction, in the circuit",
        stmts: "if (r1 > 0.0) V(b1) <+ 0.0; \
                else begin V(b1) <+ 2.0 * I(b1) + 0.25; I(b, c) <+ 0.5 * I(b1); end \
                if (V(a, c) > r2) V(a, n1) <+ 0.0; V(n1, a) <+ 4.0 * I(n1, a) - 1.0; \
                I(b, c) <+ 0.25 * I(n1, a);",
        twin: "if (r1 > 0.0) begin V(a, n1) <+ 0.0; I(b, c) <+ 0.25 * 0.25; end \
               else begin \
               I(a, n1) <+ (V(a, n1) - 0.25) / 2.0 - (1.0 - V(a, n1)) / 4.0; \
               I(b, c) <+ 0.5 * (V(a, n1) - 0.25) / 2.0 + 0.25 * (1.0 - V(a, n1)) / 4.0; end",
        nets: ("a", "n1"),
        settings: UNNAMED_SETTINGS,
    },
];

/// More forms of a branch that is a source of potential and, under a condition of the
/// solution, a potential of zero as well: three and four contributions, the potential of
/// zero inside a `case` statement and inside a `for` loop, a source that is not linear in
/// the flow, and the unnamed branch written in either direction. The rows
/// ([`LATER_MORE`]), and each module in the circuit ([`LATER_MORE_SOLVED`]).
pub fn later_more() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }
    // a loop variable and the choice of the `case` statement
    let decls = format!("{BESIDE_DECLS} integer i, kd;");
    let (mut differences, mut by_case) = later_differences(LATER_MORE, "", &decls, "more")?;
    let solved = beside_differences(LATER_MORE_SOLVED, &decls, "more")?;
    differences.extend(solved.0);
    by_case.extend(solved.1);
    no_differences((differences, by_case))
}
