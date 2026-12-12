use bitset::HybridBitSet;
use hir::BranchWrite;
use hir_lower::{CallBackKind, PlaceKind};
use stdx::{impl_debug_display, impl_idx_from};
use typed_index_collections::TiVec;
use typed_indexmap::TiSet;

use crate::context::Context;
use crate::dae::{DaeSystem, SimUnknown};
use crate::init::Initialization;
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
    /// ground, with the reference node
    always: Vec<CollapsePair>,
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
        for kind in init.intern.callbacks.iter() {
            if let CallBackKind::CollapseHint(hi, lo) = *kind {
                let hi = dae_system.unknowns.unwrap_index(&SimUnknownKind::KirchoffLaw(hi));
                let lo =
                    lo.map(|lo| dae_system.unknowns.unwrap_index(&SimUnknownKind::KirchoffLaw(lo)));
                pairs.insert((hi, lo));
            }
        }
        // "Each ground declaration is associated with an already declared net of continuous
        // discipline. The node associated with the net will be the global reference node in
        // the circuit." (Verilog-AMS 2023, 3.6.4) No potential is read from the node of such
        // a net (it is zero), so its column of the matrix is empty: the node is collapsed
        // into the reference node, and the simulator has no unknown for it. A port is a
        // terminal, which the simulator connects, and is left as it is.
        let mut always = Vec::new();
        for node in ctx.module.module.internal_nodes(ctx.db) {
            if !node.is_gnd(ctx.db) {
                continue;
            }
            if let Some(node) = dae_system.unknowns.index(&SimUnknownKind::KirchoffLaw(node)) {
                always.push(pairs.ensure((node, None)).0);
            }
        }
        let mut extra_pairs = TiVec::from(vec![HybridBitSet::default(); pairs.len()]);
        for (unknown, &kind) in dae_system.unknowns.iter_enumerated() {
            if let SimUnknownKind::Current(kind) = kind {
                let (hi, lo) = if let Ok(branch) = BranchWrite::try_from(kind) {
                    branch.nodes(ctx.db)
                } else {
                    continue;
                };
                let lo =
                    lo.map(|lo| dae_system.unknowns.unwrap_index(&SimUnknownKind::KirchoffLaw(lo)));
                let hi = dae_system.unknowns.unwrap_index(&SimUnknownKind::KirchoffLaw(hi));
                let source_pair: Option<CollapsePair> = pairs.index(&(hi, lo)).or_else(|| {
                    let lo = lo?;
                    pairs.index(&(lo, Some(hi)))
                });
                if let Some(source_pair) = source_pair {
                    // careful, if we insert extra derivatives for currents then we need to
                    // check that we are not overwriting that list here
                    let pair = pairs.ensure((unknown, None)).0;
                    extra_pairs[source_pair].insert(pair, pairs.len());
                }
            }
        }
        NodeCollapse { pairs, extra_pairs, always }
    }

    /// The pairs that are collapsed in every instance, whatever its parameters are: the
    /// node of a net that is declared ground, with the reference node
    pub fn always(&self) -> impl Iterator<Item = CollapsePair> + '_ {
        self.always.iter().copied()
    }

    /// indicates that a collapse hint was provided, `f` is called
    /// for each pair of nodes that should be collapsed together
    pub fn hint(&self, hi: SimUnknown, lo: Option<SimUnknown>, mut f: impl FnMut(CollapsePair)) {
        let pair = self.pairs.unwrap_index(&(hi, lo));
        f(pair);
        for extra_pair in self.extra_pairs[pair].iter() {
            f(extra_pair)
        }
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
