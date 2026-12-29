use bitset::SparseBitMatrix;
use mir::{Block, ControlFlowGraph, DominatorTree, Function, InstructionData, Value};
use mir_reader::parse_function;

use crate::{aggressive_dead_code_elimination, simplify_cfg};

/// `raw` with all removed that the values `live` do not need, and its control flow graph
fn eliminate(raw: &str, live: &[u32]) -> (Function, ControlFlowGraph) {
    let (mut func, _) = parse_function(raw).unwrap();
    let mut cfg = ControlFlowGraph::new();
    cfg.compute(&func);
    let mut dom_tree = DominatorTree::default();
    dom_tree.compute(&func, &cfg, true, true, false);
    let mut control_dep = SparseBitMatrix::new_square(0);
    dom_tree.compute_postdom_frontiers(&cfg, &mut control_dep);
    let live: Vec<Value> = live.iter().map(|&val| Value::from(val)).collect();
    aggressive_dead_code_elimination(
        &mut func,
        &mut cfg,
        &|val, _| live.contains(&val),
        &control_dep,
    );
    (func, cfg)
}

/// Whether the block `bb` of `func` ends with the jump to the block `to`
fn jumps_to(func: &Function, bb: u32, to: u32) -> bool {
    let term = func.layout.last_inst(Block::from(bb)).unwrap();
    matches!(func.dfg.insts[term], InstructionData::Jump { destination } if destination == Block::from(to))
}

/// Whether the last block of `func` is reached from its first one, and no block that is
/// reached ends with `exit`
fn comes_to_its_end(func: &Function, cfg: &ControlFlowGraph) -> bool {
    let reached: Vec<Block> = cfg.postorder(func).collect();
    let exits = |bb: &Block| {
        let term = func.layout.last_inst(*bb);
        term.is_some_and(|term| matches!(func.dfg.insts[term], InstructionData::Exit))
    };
    reached.iter().any(|&bb| Some(bb) == func.layout.last_block()) && !reached.iter().any(exits)
}

/// The evaluation of
///
/// ```text
/// if (pol == 1) sgn = 1.0; else sgn = -1.0;
/// if (r > 0.0) g = 1.0 / r; else $fatal(0, "r must be positive");
/// I(a, b) <+ sgn * g * V(a, b);
/// ```
///
/// once the set-up has the two variables and the task: nothing of the two statements is
/// left but their branches, and block5 is the empty block of the task. The branch of
/// block3, a block that is dead, became the jump to its else destination, the block of
/// the task: the evaluation ended there, and nothing led to the block of the result.
#[test]
fn dead_branch_in_front_of_an_exit() {
    let raw = r##"
        function %f(v4, v5, v6) {
        v3 = iconst 0
        block0:
            v10 = ieq v4, v3
            br v10, block1, block2
        block1:
            jmp block3
        block2:
            jmp block3
        block3:
            v7 = ilt v3, v5
            br v7, block4, block5
        block4:
            jmp block6
        block5:
            exit
        block6:
            v8 = imul v6, v6
        }
    "##;
    let (mut func, mut cfg) = eliminate(raw, &[8]);
    assert!(jumps_to(&func, 3, 4), "block3 jumps to the block that leads to the end:\n{func:?}");
    simplify_cfg(&mut func, &mut cfg);
    assert!(comes_to_its_end(&func, &cfg), "{func:?}");
    assert!(func.validate());
}

/// The same with the task in the first arm, which worked: the else destination leads to
/// the end.
#[test]
fn dead_branch_with_an_exit_in_the_then() {
    let raw = r##"
        function %f(v4, v5, v6) {
        v3 = iconst 0
        block0:
            v10 = ieq v4, v3
            br v10, block1, block2
        block1:
            jmp block3
        block2:
            jmp block3
        block3:
            v7 = ilt v3, v5
            br v7, block4, block5
        block4:
            exit
        block5:
            jmp block6
        block6:
            v8 = imul v6, v6
        }
    "##;
    let (mut func, mut cfg) = eliminate(raw, &[8]);
    assert!(jumps_to(&func, 3, 5), "{func:?}");
    simplify_cfg(&mut func, &mut cfg);
    assert!(comes_to_its_end(&func, &cfg), "{func:?}");
    assert!(func.validate());
}

/// The evaluation of a `case` item with the check behind `min()`:
///
/// ```text
/// g = 0.0;
/// case (kind)
///     0: begin
///         t = min(r, 2.0);
///         if (r > 0.0) g = t * V(a, b); else $fatal(0, "r must be positive");
///     end
/// endcase
/// ```
///
/// The branch of block0 selects the item and is live: block5, which works out `g`, and
/// the phi of block7 need it. The branch of block4 is the check, in a dead block behind
/// the two arms of `min()`. As a jump to the block of the task it made the whole item
/// lead to that block and nowhere else, and the simplification of the control flow graph
/// then took the item for a block that is never reached: the branch of block0 became the
/// jump around the item.
#[test]
fn dead_branch_in_front_of_an_exit_in_an_item() {
    let raw = r##"
        function %f(v4, v5, v6, v7) {
        v3 = iconst 0
        block0:
            v8 = ieq v4, v3
            br v8, block1, block7
        block1:
            v9 = ilt v5, v6
            br v9, block2, block3
        block2:
            jmp block4
        block3:
            jmp block4
        block4:
            v10 = ilt v3, v5
            br v10, block5, block6
        block5:
            v11 = imul v6, v7
            jmp block7
        block6:
            exit
        block7:
            v12 = phi [v3, block0], [v11, block5]
            v13 = iadd v12, v12
        }
    "##;
    let (mut func, mut cfg) = eliminate(raw, &[13]);
    assert!(jumps_to(&func, 4, 5), "block4 jumps to the block that works out v11:\n{func:?}");
    simplify_cfg(&mut func, &mut cfg);
    let entry = func.layout.entry_block().unwrap();
    let term = func.layout.last_inst(entry).unwrap();
    assert!(
        matches!(func.dfg.insts[term], InstructionData::Branch { cond, .. } if cond == Value::from(8u32)),
        "the item is still selected:\n{func:?}"
    );
    assert!(comes_to_its_end(&func, &cfg), "{func:?}");
    assert!(func.validate());
}

/// The check in the first block of the function, or in the destination of a branch that
/// is live: the block is not dead, and its dead branch is the jump to the destination
/// that leads to the end, whichever arm the task is in.
#[test]
fn dead_branch_of_a_live_block_in_front_of_an_exit() {
    for (then_dst, else_dst) in [("block1", "block2"), ("block2", "block1")] {
        let raw = format!(
            r##"
            function %f(v4, v5, v6) {{
            v3 = iconst 0
            block0:
                v7 = ilt v3, v5
                br v7, {then_dst}, {else_dst}
            block1:
                jmp block3
            block2:
                exit
            block3:
                v8 = imul v6, v6
            }}
        "##
        );
        let (mut func, mut cfg) = eliminate(&raw, &[8]);
        simplify_cfg(&mut func, &mut cfg);
        assert!(comes_to_its_end(&func, &cfg), "{func:?}");
        assert!(func.validate());
    }
}
