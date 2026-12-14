//! The flow into a port: `I(<a>)`.
//!
//! "The port access function accesses the flow into a port of a module. The name of the
//! access function is derived from the flow nature of the discipline of the port. However
//! (<>) is used to delimit the port name, e.g., I(<a>) accesses the current through module
//! port a." (Verilog-AMS 2023, 5.4.3) "A port branch is a special type of branch used to
//! access the flow into a port of a module (see 5.4.3). It is a branch between the upper and
//! lower connections of the port." (3.12.1)
//!
//! The flow into a port is what leaves the node of the port through the branches of the
//! module. The module has the resistive part of that and its charge, and the simulator alone
//! has what the charge is in time: the flow is an unknown of the simulation, and its equation
//! says that it is the row of the node of the port.
//!
//! A potential of zero between the port and a net of the module (`V(a, n) <+ 0;`, most of
//! the time under a parameter: a series resistance of zero) makes the two nets one node in
//! an instance that has it, and what leaves that node through the module is the sum of the
//! two rows. Which instance has the potential of zero is known at its set-up only. The
//! equation has the rows of all the nets that such potentials can make one node with the
//! port: a net of the module is connected to nothing else, so its row is zero at the solution
//! of an instance where it is a node of its own, and adds nothing. That is so for a group of
//! such nets that are one node without the port as well.
//!
//! It is not so for the reference node and not for another port: what flows from the port
//! into either is known outside the module only. A potential of zero that would make the
//! port or a net of its group one node with one of them stays a branch (a source of 0 V with
//! its flow as an unknown), and the simulator is not told to make one node of its nets.

use ahash::AHashSet;
use hir::{CompilationDB, Module, Node};
use hir_lower::CallBackKind;

#[derive(Default)]
pub(crate) struct PortFlows {
    /// Each port whose flow is read, with the nets whose rows are its flow: the port first,
    /// then the nets of the module that a potential of zero can make one node with it
    pub groups: Vec<(Node, Vec<Node>)>,
    /// The potentials of zero that stay branches, as their collapse hints have them
    kept: AHashSet<(Node, Option<Node>)>,
}

impl PortFlows {
    /// `read` says whether the flow into a port is read. The ports are taken in the order of
    /// the module, and the potentials of zero in the order of their statements.
    pub fn new<'a>(
        db: &CompilationDB,
        module: Module,
        callbacks: impl Iterator<Item = &'a CallBackKind>,
        read: impl Fn(Node) -> bool,
    ) -> PortFlows {
        let ports = module.ports(db);
        let read: Vec<Node> = ports.iter().copied().filter(|&port| read(port)).collect();
        if read.is_empty() {
            return PortFlows::default();
        }
        let ties: Vec<(Node, Option<Node>)> = callbacks
            .filter_map(|kind| match *kind {
                CallBackKind::CollapseHint(hi, lo) => Some((hi, lo)),
                _ => None,
            })
            .collect();
        // the reference node is `None`
        let net = |node: Node| (!node.is_gnd(db)).then_some(node);

        let mut kept = AHashSet::new();
        let mut groups = Vec::with_capacity(read.len());
        for port in read {
            let mut group = vec![port];
            let mut next = 0;
            while let Some(&node) = group.get(next) {
                next += 1;
                for &(hi, lo) in &ties {
                    if kept.contains(&(hi, lo)) {
                        continue;
                    }
                    let (hi_net, lo_net) = (net(hi), lo.and_then(net));
                    let other = if hi_net == Some(node) {
                        lo_net
                    } else if lo_net == Some(node) {
                        hi_net
                    } else {
                        continue;
                    };
                    match other {
                        Some(other) if group.contains(&other) => (),
                        Some(other) if !ports.contains(&other) => group.push(other),
                        // the reference node, or another port
                        _ => {
                            kept.insert((hi, lo));
                        }
                    }
                }
            }
            groups.push((port, group));
        }
        PortFlows { groups, kept }
    }

    /// Whether the potential of zero with this collapse hint stays a branch
    pub fn keeps(&self, hi: Node, lo: Option<Node>) -> bool {
        self.kept.contains(&(hi, lo))
    }

    /// Whether a potential of zero between these two nets stays a branch, in whichever order
    /// its statement has them
    pub fn keeps_between(&self, db: &CompilationDB, hi: Node, lo: Option<Node>) -> bool {
        if self.kept.is_empty() {
            return false;
        }
        let net = |node: Node| (!node.is_gnd(db)).then_some(node);
        let (hi, lo) = (net(hi), lo.and_then(net));
        self.kept.iter().any(|&(kept_hi, kept_lo)| {
            let kept = (net(kept_hi), kept_lo.and_then(net));
            kept == (hi, lo) || kept == (lo, hi)
        })
    }
}
