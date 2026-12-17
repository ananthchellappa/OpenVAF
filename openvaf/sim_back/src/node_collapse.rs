use ahash::{AHashMap, AHashSet};
use bitset::HybridBitSet;
use hir::{BranchWrite, Node};
use hir_lower::{CallBackKind, CurrentKind, ParamKind, PlaceKind};
use stdx::{impl_debug_display, impl_idx_from};
use typed_index_collections::TiVec;
use typed_indexmap::TiSet;

use crate::context::Context;
use crate::dae::{DaeSystem, ResidualNatureKind, SimUnknown};
use crate::init::Initialization;
use crate::port_flow::PortFlows;
use crate::SimUnknownKind;

#[derive(PartialEq, Eq, PartialOrd, Ord, Clone, Copy, Hash)]
pub struct CollapsePair(u32);
impl_idx_from!(CollapsePair(u32));
impl_debug_display! {match CollapsePair{CollapsePair(id) => "collapse{id}";}}

pub struct NodeCollapse {
    pairs: TiSet<CollapsePair, (SimUnknown, Option<SimUnknown>)>,
    /// node pairs that are collapsed as a result of another node collapsing
    extra_pairs: TiVec<CollapsePair, HybridBitSet<CollapsePair>>,
    /// The pairs that are collapsed in every instance: the node of a net that is declared
    /// ground or that nothing is connected to, with the reference node
    always: Vec<CollapsePair>,
    /// The potentials of zero that have no pair: they stay branches, for the flow into a
    /// port (`I(<a>)`)
    kept: AHashSet<(SimUnknown, Option<SimUnknown>)>,
    /// The flows of branches that are sources of flow, each a pair with the reference node
    /// that a flag of the set-up collapses (`PlaceKind::CollapseFlow`)
    flows: AHashSet<SimUnknown>,
    /// The flows of branches that are a source or a potential of zero, beside another
    /// branch with a potential of zero, each with the pair of its two nets: a flag
    /// of the set-up collapses the flow where that pair is collapsed
    /// (`PlaceKind::CollapseFlow`)
    tie_flows: AHashMap<SimUnknown, CollapsePair>,
}

impl NodeCollapse {
    pub(super) fn new(
        init: &Initialization,
        dae_system: &DaeSystem,
        ctx: &Context,
    ) -> NodeCollapse {
        let mut pairs = TiSet::with_capacity(32);
        for (&kind, _) in &init.intern.outputs {
            if let PlaceKind::CollapseImplicitEquation(eq) = kind {
                let eq = dae_system.unknowns.unwrap_index(&SimUnknownKind::Implicit(eq));
                pairs.insert((eq, None));
            }
        }
        // The potentials of zero that stay branches, for the flow into a port: those that
        // the equations were built with. The flow into a port that is read is an unknown.
        let port_flows =
            PortFlows::new(ctx.db, ctx.module.module, ctx.intern.callbacks.iter(), |port| {
                let flow = SimUnknownKind::Current(CurrentKind::Port(port));
                dae_system.unknowns.contains(&flow)
            });
        let mut kept = AHashSet::new();
        // the nets that a potential of zero ties to another net (or to the reference node)
        let mut tied: AHashSet<SimUnknown> = AHashSet::new();
        let mut hints = Vec::new();
        for kind in init.intern.callbacks.iter() {
            if let CallBackKind::CollapseHint(hi_net, lo_net) = *kind {
                let hi = dae_system.unknowns.unwrap_index(&SimUnknownKind::KirchoffLaw(hi_net));
                let lo = lo_net
                    .map(|lo| dae_system.unknowns.unwrap_index(&SimUnknownKind::KirchoffLaw(lo)));
                if port_flows.keeps(hi_net, lo_net) {
                    kept.insert((hi, lo));
                    continue;
                }
                tied.insert(hi);
                tied.extend(lo);
                hints.push((hi, lo));
            }
        }
        // A net that is tied to another net has its pair with the reference node behind the
        // pairs of two nets.
        //
        // A simulator may collapse the pairs one after the other in the order of this list,
        // each time giving the one node the name of the other (ngspice does). With
        // `V(n1) <+ 0; V(n1, n2) <+ 0;` in the order of the statements, n1 is the reference
        // node when its pair with n2 comes. A simulator that takes the reference node for a
        // node like the others at that point gives n1 the node of n2 again, and n2 is not at
        // the reference node: ngspice solved such a module with n1 and n2 as an unknown, and
        // read the last node of the instance from beyond the list of its nodes. With the
        // pairs of two nets first, the nets are one node when that node is made the
        // reference node, in whatever order the statements are and whichever of them a
        // parameter switches off. The pair of a net that is tied to no other net stays where
        // its statement is: the order of the pairs of a module without such a net is as it
        // was.
        //
        // `V(n1, n2) <+ 0;` and `V(n2, n1) <+ 0;` are one pair: the second one says what the
        // first one says already, which the same simulator does not expect either.
        let mut tied_to_a_net: AHashSet<SimUnknown> = AHashSet::new();
        for &(hi, lo) in &hints {
            if let Some(lo) = lo {
                tied_to_a_net.insert(hi);
                tied_to_a_net.insert(lo);
            }
        }
        for &(hi, lo) in &hints {
            match lo {
                Some(lo) => {
                    if !pairs.contains(&(lo, Some(hi))) {
                        pairs.insert((hi, Some(lo)));
                    }
                }
                None if !tied_to_a_net.contains(&hi) => {
                    pairs.insert((hi, None));
                }
                None => (),
            }
        }
        for &(hi, lo) in &hints {
            if lo.is_none() && tied_to_a_net.contains(&hi) {
                pairs.insert((hi, None));
            }
        }
        // "Each ground declaration is associated with an already declared net of continuous
        // discipline. The node associated with the net will be the global reference node in
        // the circuit." (Verilog-AMS 2023, 3.6.4) No potential is read from the node of such
        // a net (it is zero), so its column of the matrix is empty: the node is collapsed
        // into the reference node, and the simulator has no unknown for it.
        //
        // A port that is declared ground is such a net as well ("Any net of continuous
        // discipline can be declared to be ground.", 1.3.1.1), and what the simulator
        // connects to it is on the same node: the terminal and the reference node are a
        // pair that is collapsed in every instance, which is the tie that `V(port) <+ 0;`
        // is. How a tie at a terminal is carried out is the simulator's.
        //
        // A net that nothing is connected to is in no equation either: no contribution and
        // no noise source has it, no potential of zero ties it to another net, and its
        // potential is read nowhere. Its row and its column of the matrix are empty, and no
        // simulator can solve for it. What its potential is, nothing can tell: its node is
        // collapsed into the reference node as well. A net whose potential is read stays an
        // unknown, also where nothing drives it. A net that a potential of zero ties to
        // another net is that net: collapsed into the reference node, it would take the
        // other net with it.
        let mut in_equation = tied;
        for entry in dae_system.jacobian.iter() {
            in_equation.insert(entry.row);
            in_equation.insert(entry.col);
        }
        for source in &dae_system.noise_sources {
            in_equation.insert(source.hi);
            in_equation.extend(source.lo);
        }
        let mut read: AHashSet<Node> = AHashSet::new();
        for (_, &kind, _) in ctx.intern.live_params(&ctx.func.dfg) {
            if let ParamKind::Voltage { hi, lo } = kind {
                read.insert(hi);
                read.extend(lo);
            }
        }
        let mut always = Vec::new();
        for node in ctx.module.module.internal_nodes(ctx.db) {
            let Some(unknown) = dae_system.unknowns.index(&SimUnknownKind::KirchoffLaw(node))
            else {
                continue;
            };
            let in_no_equation = dae_system.residual[unknown].is_trivial()
                && !in_equation.contains(&unknown)
                && !read.contains(&node);
            if node.is_gnd(ctx.db) || in_no_equation {
                always.push(pairs.ensure((unknown, None)).0);
            }
        }
        // a port that nothing is connected to stays a terminal like the others
        for node in ctx.module.module.ports(ctx.db) {
            if !node.is_gnd(ctx.db) {
                continue;
            }
            if let Some(unknown) = dae_system.unknowns.index(&SimUnknownKind::KirchoffLaw(node)) {
                always.push(pairs.ensure((unknown, None)).0);
            }
        }
        let mut extra_pairs = TiVec::from(vec![HybridBitSet::default(); pairs.len()]);
        let mut flows: AHashSet<SimUnknown> = AHashSet::new();
        let mut tie_flows: AHashMap<SimUnknown, CollapsePair> = AHashMap::new();
        let ports = ctx.module.module.ports(ctx.db);
        for (unknown, &kind) in dae_system.unknowns.iter_enumerated() {
            if let SimUnknownKind::Current(kind) = kind {
                let Ok(branch) = BranchWrite::try_from(kind) else { continue };
                let (hi, lo) = branch.nodes(ctx.db);
                // a net of the module: no port, and not the reference node
                let own_net = |node: Node| !node.is_gnd(ctx.db) && !ports.contains(&node);
                let has_own_net = own_net(hi) || lo.is_some_and(own_net);
                let lo =
                    lo.map(|lo| dae_system.unknowns.unwrap_index(&SimUnknownKind::KirchoffLaw(lo)));
                let hi = dae_system.unknowns.unwrap_index(&SimUnknownKind::KirchoffLaw(hi));
                let source_pair: Option<CollapsePair> = pairs.index(&(hi, lo)).or_else(|| {
                    let lo = lo?;
                    pairs.index(&(lo, Some(hi)))
                });
                let Some(source_pair) = source_pair else { continue };
                // The flow of a branch between two nets that are one node has no equation
                // where the branch itself is the potential of zero: its equation says that
                // the potential is what the one node has already. The unknown of such a
                // flow is taken away with the one node (below).
                //
                // A branch beside the potential of zero, with none of its own, has its
                // equation with the one node as well, with a potential of zero across it.
                //
                // The flow of a branch that is a source of flow in every instance is what
                // is contributed to the branch. Such a branch is beside the potential of
                // zero that makes the one node: a branch with a potential of zero of its
                // own whose flow is read is a source of potential where that is reached.
                // Its unknown is taken away with the one node in the instances that reach
                // no probe of its flow (`PlaceKind::CollapseFlow`, a flag of the set-up),
                // and in none where that is not known at the set-up.
                //
                // Between two ports, or a port and the reference node, it is never taken
                // away. A simulator that makes no node of two terminals has a branch of its
                // own for a potential of zero between them, or the module's: a node of the
                // module that is the flow of a branch between the two terminals and that
                // the module says is the reference node while the pair is on is the flow
                // of that potential of zero for it, with the module's equation as the
                // branch (ngspice: `tie_of_flow()` in `osdisetup.c`). The descriptor does
                // not say which branch a flow belongs to, and the equation of a source of
                // flow is no potential of zero: the two terminals had the source of flow
                // between them and nothing else.
                let own_tie = ctx.intern.ties.contains(&branch);
                let flag = PlaceKind::CollapseFlow(branch);
                if dae_system.residual[unknown].nature_kind == ResidualNatureKind::Flow {
                    if has_own_net && !own_tie && init.intern.outputs.contains_key(&flag) {
                        pairs.ensure((unknown, None));
                        flows.insert(unknown);
                    }
                    continue;
                }
                // The flow of a branch that is a source of potential, or a source of
                // potential in one instance and of flow in another, is what its equation
                // gives: `V(a, b) <+ 0; V(br) <+ r * I(br) + e;` has -e / r in `I(br)`.
                // Its unknown stays in every instance, with or without the one node. (It
                // was taken away with the one node whichever branch the potential of zero
                // belongs to: the pair was found by the two nets alone, and the flow read
                // zero.) Where the equation does not tell the flow (`V(br) <+ 5;` on one
                // node), the equations of the module have no solution, and the simulator
                // says so.
                if !own_tie {
                    continue;
                }
                // A branch with a potential of zero of its own that a potential which is
                // not the literal zero is contributed to somewhere in the module, or
                // whose flow is read somewhere in the module (it read zero where the
                // other branch made the one node), whatever else is contributed to it,
                // beside another branch with a potential of zero between the same two
                // nets: the nets are one node by the hint of either, and the flow of this
                // one goes with them where the branch itself is the potential of zero
                // (the flag `PlaceKind::CollapseFlow`) and that call of the set-up has
                // marked the pair of the nets (its word of the pair, not the array).
                // Where the flag is not known at the set-up, the unknown stays, and its
                // pair is never marked: the row of the flow is the flow itself only in
                // an evaluation in which the flag holds, the last set-up of the instance
                // has marked the pair of the nets, and no source of potential is
                // contributed to the branch (`no_flow_on_one_node` of the equations).
                if ctx.intern.outputs.contains_key(&flag) {
                    pairs.ensure((unknown, None));
                    if init.intern.outputs.contains_key(&flag) {
                        tie_flows.insert(unknown, source_pair);
                    }
                    continue;
                }
                // careful, if we insert extra derivatives for currents then we need to
                // check that we are not overwriting that list here
                let pair = pairs.ensure((unknown, None)).0;
                extra_pairs[source_pair].insert(pair, pairs.len());
            }
        }
        // a pair of a flow has no pairs that go with it
        while extra_pairs.len() < pairs.len() {
            extra_pairs.push(HybridBitSet::default());
        }
        NodeCollapse { pairs, extra_pairs, always, kept, flows, tie_flows }
    }

    /// The pairs that are collapsed in every instance, whatever its parameters are: the
    /// node of a net that is declared ground or that nothing is connected to, with the
    /// reference node
    pub fn always(&self) -> impl Iterator<Item = CollapsePair> + '_ {
        self.always.iter().copied()
    }

    /// indicates that a collapse hint was provided, `f` is called
    /// for each pair of nodes that should be collapsed together: for none, where the
    /// potential of zero stays a branch
    pub fn hint(&self, hi: SimUnknown, lo: Option<SimUnknown>, mut f: impl FnMut(CollapsePair)) {
        if self.kept.contains(&(hi, lo)) {
            return;
        }
        let pair = self.nets_pair(hi, lo).expect("every collapse hint has its pair");
        f(pair);
        for extra_pair in self.extra_pairs[pair].iter() {
            f(extra_pair)
        }
    }

    /// The pair of two nets, or of a net and the reference node, where a potential of zero
    /// can make one node of them: two nets are one pair, in whichever order a statement has
    /// them
    pub fn nets_pair(&self, hi: SimUnknown, lo: Option<SimUnknown>) -> Option<CollapsePair> {
        self.pairs.index(&(hi, lo)).or_else(|| self.pairs.index(&(lo?, Some(hi))))
    }

    /// The pair of the flow of a branch that a flag of the set-up collapses
    /// (`PlaceKind::CollapseFlow`), where the flow has one
    pub fn flow(&self, flow: SimUnknown) -> Option<CollapsePair> {
        self.flows.contains(&flow).then(|| self.pairs.unwrap_index(&(flow, None)))
    }

    /// The pair of the flow of a branch that a flag of the set-up collapses where the pair
    /// of its two nets is collapsed, and that pair (`PlaceKind::CollapseFlow`)
    pub fn tie_flow(&self, flow: SimUnknown) -> Option<(CollapsePair, CollapsePair)> {
        let nets = *self.tie_flows.get(&flow)?;
        Some((self.pairs.unwrap_index(&(flow, None)), nets))
    }

    /// Returns an iterator that yields all possible combination of
    /// nodes that could be collapsed into a single node. If the second
    /// node is `None` that indicates that the first node is collapsed with
    /// ground/the global reference node.
    pub fn pairs(
        &self,
    ) -> impl Iterator<Item = (CollapsePair, SimUnknown, Option<SimUnknown>)> + '_ {
        self.pairs.iter_enumerated().map(|(i, &(node1, node2))| (i, node1, node2))
    }

    /// Return the number of possible possible combinations of
    /// nodes that can be collapsed into each other (see `pairs`)
    pub fn num_pairs(&self) -> u32 {
        self.pairs.len() as u32
    }
}
