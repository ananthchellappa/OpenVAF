//! Which destination a branch becomes a jump to.
//!
//! Two places turn a branch into a jump, because what stands between the branch and the
//! block that all of its paths meet in again is not there any more: the function that
//! sets an instance up has no branch that depends on the operating point (all of those
//! blocks only have instructions that depend on it), and a branch that nothing live
//! depends on is dead code (all of those blocks are dead). Which destination the jump
//! takes makes no difference to what is computed. It makes a difference to whether the
//! function ends.
//!
//! Both took the else destination. In a loop that leads to the head of the loop, whose
//! else destination is the block behind the loop. A loop whose condition is a constant has
//! no branch at its head and is left by a break statement:
//!
//! ```text
//! while (1) begin
//!     if (c) break;
//!     ...
//! end
//! ```
//!
//! There the else destination of `if (c)` leads around the loop to the same branch again.

use bitset::BitSet;
use mir::{Block, Function, Inst, InstructionData};

#[cfg(test)]
mod tests;

/// Which destination the branches that become jumps take, see [`BranchJumps::plan`]
pub struct BranchJumps {
    take_then: BitSet<Block>,
    ends: BitSet<Block>,
}

impl BranchJumps {
    /// Finds the blocks whose branch has to become a jump to its then destination, of the
    /// blocks for whose branch `becomes_jump` holds. The others take their else
    /// destination.
    ///
    /// A branch takes its else destination wherever the path along the jumps and the else
    /// destinations ends: in a block without a jump, or with a branch that stays one. Of
    /// the branches that are left, one whose then destination ends takes that, the paths
    /// that end are found again, and so on. Each block joins the blocks that end after the
    /// block it leads to, so that no path comes back to a block. A branch from which no
    /// path ends is in a loop that the function does not leave: it keeps its else
    /// destination.
    ///
    /// For a function without such a loop no branch takes its then destination.
    pub fn plan(func: &Function, becomes_jump: &dyn Fn(Block, Inst) -> bool) -> BranchJumps {
        let num_blocks = func.layout.num_blocks();
        let mut take_then: BitSet<Block> = BitSet::new_empty(num_blocks);
        // The blocks that lead to a block: by a jump, or as the else destination of a
        // branch that becomes a jump
        let mut by_else: Vec<Vec<Block>> = vec![Vec::new(); num_blocks];
        // The blocks with a branch that becomes a jump whose then destination the block is
        let mut by_then: Vec<Vec<Block>> = vec![Vec::new(); num_blocks];
        let mut ends: BitSet<Block> = BitSet::new_empty(num_blocks);
        let mut queue: Vec<Block> = Vec::new();
        for bb in func.layout.blocks() {
            let terminator = func.layout.block_terminator(bb);
            match terminator.map(|inst| (inst, &func.dfg.insts[inst])) {
                Some((_, &InstructionData::Jump { destination })) => {
                    by_else[usize::from(destination)].push(bb)
                }
                Some((inst, &InstructionData::Branch { then_dst, else_dst, .. }))
                    if becomes_jump(bb, inst) =>
                {
                    by_else[usize::from(else_dst)].push(bb);
                    if then_dst != else_dst {
                        by_then[usize::from(then_dst)].push(bb);
                    }
                }
                // the end of the function, or a branch that stays one
                _ => {
                    ends.insert(bb);
                    queue.push(bb);
                }
            }
        }

        // The branches whose then destination ends and that do not end themselves
        let mut waiting: Vec<Block> = Vec::new();
        loop {
            while let Some(dst) = queue.pop() {
                for &bb in &by_else[usize::from(dst)] {
                    if ends.insert(bb) {
                        queue.push(bb);
                    }
                }
                waiting.extend(by_then[usize::from(dst)].iter().filter(|&&bb| !ends.contains(bb)));
            }
            // one branch at a time: what leads to it may end along its else destination
            waiting.retain(|&bb| !ends.contains(bb));
            let Some(bb) = waiting.pop() else { break };
            ends.insert(bb);
            take_then.insert(bb);
            queue.push(bb);
        }
        BranchJumps { take_then, ends }
    }

    /// Whether the branch of `bb` becomes a jump to its then destination. If not, to its
    /// else destination.
    pub fn takes_then(&self, bb: Block) -> bool {
        self.take_then.contains(bb)
    }

    /// The blocks whose branch becomes a jump to its then destination
    pub fn then_blocks(&self) -> impl Iterator<Item = Block> + '_ {
        self.take_then.iter()
    }

    /// Whether the path from `bb` along the jumps comes to a block without a jump: the end
    /// of the function, or a branch that stays one. It does not from a loop that the
    /// function does not leave.
    pub fn ends(&self, bb: Block) -> bool {
        self.ends.contains(bb)
    }
}
