use bitset::{BitSet, SparseBitMatrix};
use mir::{Block, ControlFlowGraph, Function, Inst, InstructionData, Value, ValueDef};

use crate::BranchJumps;

#[cfg(test)]
mod tests;

pub type PostDominanceFrontiers = SparseBitMatrix<Block, Block>;

pub fn aggressive_dead_code_elimination(
    func: &mut Function,
    cfg: &mut ControlFlowGraph,
    is_live: &dyn Fn(Value, &Function) -> bool,
    pdom_frontiers: &PostDominanceFrontiers,
) {
    aggressive_dead_code_elimination_with_param_edges(func, cfg, is_live, &|_| None, pdom_frontiers)
}

/// Like `aggressive_dead_code_elimination`, but when a parameter becomes live,
/// `param_edge` may name another value that must then be kept alive as well.
pub fn aggressive_dead_code_elimination_with_param_edges(
    func: &mut Function,
    cfg: &mut ControlFlowGraph,
    is_live: &dyn Fn(Value, &Function) -> bool,
    param_edge: &dyn Fn(Value) -> Option<Value>,
    pdom_frontiers: &PostDominanceFrontiers,
) {
    let mut live_blocks = BitSet::new_empty(func.layout.num_blocks());
    live_blocks.insert(func.layout.entry_block().unwrap());
    let mut adce = AggressiveDeadCode {
        pdom_frontiers,
        param_edge,
        live_insts: BitSet::new_empty(func.dfg.num_insts()),
        live_blocks,
        live_predecessors: BitSet::new_empty(func.layout.num_blocks()),
        live_control_flow: BitSet::new_empty(func.layout.num_blocks()),
        inst_work_list: Vec::new(),
        bb_work_list: Vec::with_capacity(64),
        func,
        cfg,
    };

    for inst in func.dfg.insts.iter() {
        if func.layout.inst_block(inst).is_some()
            && (func.dfg.has_sideeffects(inst, false)
                || func.dfg.inst_results(inst).iter().any(|val| is_live(*val, func)))
        {
            adce.mark_inst_live(inst);
        }
    }

    adce.solve();

    let dead_instructions = {
        adce.live_insts.inverse();
        adce.live_insts
    };

    let dead_blocks = {
        adce.live_blocks.inverse();
        adce.live_blocks
    };

    for inst in dead_instructions.iter() {
        func.dfg.zap_inst(inst);
        if func.layout.inst_block(inst).is_some() && !func.dfg.insts[inst].is_terminator() {
            func.layout.remove_inst(inst);
        }
    }

    // The branch of a dead block becomes a jump to its else destination, to its then
    // destination where the else destination leads back to the branch or to the block of
    // a `$fatal` that is dead, of which only the `exit` is left (see BranchJumps)
    let jumps = BranchJumps::plan(func, &|_, term| dead_instructions.contains(term));
    for bb in dead_blocks.iter() {
        if let Some(term) = func.layout.last_inst(bb) {
            if let InstructionData::Branch { then_dst, else_dst, .. } = func.dfg.insts[term] {
                let destination = if jumps.takes_then(bb) { then_dst } else { else_dst };
                func.dfg.insts[term] = InstructionData::Jump { destination };
                cfg.recompute_block(func, bb);
            }
        }
    }

    // A dead branch of a block that is not dead has lost its condition. It stays a branch:
    // nothing live depends on which way it goes, so that its destinations lead to the same
    // block through dead blocks, and the simplification of the control flow graph makes
    // one jump of that. It cannot where one destination leads into a loop that is never
    // left (`if (c) while (1) ;`): there the branch becomes the jump to the other one.
    let live_blocks: Vec<Block> =
        func.layout.blocks().filter(|&bb| !dead_blocks.contains(bb)).collect();
    for bb in live_blocks {
        let Some(term) = func.layout.last_inst(bb) else { continue };
        if !dead_instructions.contains(term) {
            continue;
        }
        if let InstructionData::Branch { then_dst, else_dst, .. } = func.dfg.insts[term] {
            let destination = match (jumps.ends(then_dst), jumps.ends(else_dst)) {
                (true, false) => then_dst,
                (false, true) => else_dst,
                _ => continue,
            };
            func.dfg.insts[term] = InstructionData::Jump { destination };
            cfg.recompute_block(func, bb);
        }
    }
}

struct AggressiveDeadCode<'a> {
    pdom_frontiers: &'a PostDominanceFrontiers,
    param_edge: &'a dyn Fn(Value) -> Option<Value>,
    live_insts: BitSet<Inst>,
    live_blocks: BitSet<Block>,
    live_predecessors: BitSet<Block>,
    live_control_flow: BitSet<Block>,
    inst_work_list: Vec<Inst>,
    bb_work_list: Vec<Block>,
    func: &'a Function,
    cfg: &'a ControlFlowGraph,
}

impl AggressiveDeadCode<'_> {
    pub fn solve(&mut self) {
        loop {
            while let Some(inst) = self.inst_work_list.pop() {
                for arg in self.func.dfg.instr_args(inst) {
                    match self.func.dfg.value_def(*arg) {
                        ValueDef::Result(def, _) => {
                            self.mark_inst_live(def);
                        }
                        ValueDef::Param(_) => {
                            if let Some(next) = (self.param_edge)(*arg) {
                                if let ValueDef::Result(def, _) = self.func.dfg.value_def(next) {
                                    self.mark_inst_live(def);
                                }
                            }
                        }
                        _ => (),
                    }
                }
            }

            while let Some(bb) = self.bb_work_list.pop() {
                if let Some(row) = self.pdom_frontiers.row(bb) {
                    for dep in row.iter() {
                        self.mark_term_live(dep)
                    }
                }
            }

            if self.inst_work_list.is_empty() {
                break;
            }
        }
    }

    fn mark_inst_live(&mut self, inst: Inst) -> bool {
        if self.live_insts.insert(inst) {
            self.inst_work_list.push(inst);

            let bb = self.func.layout.inst_block(inst).unwrap();
            self.mark_bb_live(bb);

            if matches!(self.func.dfg.insts[inst], InstructionData::PhiNode(_)) {
                let bb = self.func.layout.inst_block(inst).unwrap();
                if self.live_predecessors.insert(bb) {
                    for pred in self.cfg.pred_iter(bb) {
                        if self.live_control_flow.insert(pred) {
                            self.bb_work_list.push(pred)
                        }
                    }
                }
            }

            true
        } else {
            false
        }
    }

    fn mark_bb_live(&mut self, bb: Block) {
        if self.live_blocks.insert(bb) {
            if self.live_control_flow.insert(bb) {
                self.bb_work_list.push(bb);
            }

            if let Some(term) = self.func.layout.last_inst(bb) {
                if matches!(self.func.dfg.insts[term], InstructionData::Jump { .. }) {
                    self.live_insts.insert(term);
                    // no need to insert into the work list etc. for trivial jumps
                }
            }
        }
    }

    fn mark_term_live(&mut self, bb: Block) {
        if let Some(term) = self.func.layout.last_inst(bb) {
            if let InstructionData::Branch { then_dst, else_dst, .. } = self.func.dfg.insts[term] {
                if self.mark_inst_live(term) {
                    self.mark_bb_live(then_dst);
                    self.mark_bb_live(else_dst);
                }
            }
        }
    }
}
