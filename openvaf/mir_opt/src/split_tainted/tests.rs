use bitset::BitSet;
use mir::{Block, ControlFlowGraph, DominatorTree, Function, Inst, Value};
use mir_reader::parse_function;

use crate::split_tainted::{loop_block_map, propagate_taint};

/// The loops of a function as sorted lists of block numbers, the header first
fn loops(raw: &str) -> Vec<(u32, Vec<u32>)> {
    let (func, _) = parse_function(raw).unwrap();
    let mut cfg = ControlFlowGraph::new();
    cfg.compute(&func);
    let (loop_blocks_map, header_map) = loop_block_map(&func, &cfg);
    let mut res: Vec<(u32, Vec<u32>)> = loop_blocks_map
        .iter()
        .map(|(&header, blocks)| {
            for bb in blocks {
                assert_eq!(header_map[bb], header, "{bb} is in the loop of {header}");
            }
            assert_eq!(blocks[0], header, "the header is the first block");
            let mut blocks: Vec<u32> = blocks.iter().map(|&bb| u32::from(bb)).collect();
            blocks.sort_unstable();
            (u32::from(header), blocks)
        })
        .collect();
    assert_eq!(header_map.len(), res.iter().map(|(_, blocks)| blocks.len()).sum::<usize>());
    res.sort_unstable();
    res
}

/// The numbers of the blocks that have an instruction that depends on one of `seeds`
fn tainted_blocks(raw: &str, seeds: &[u32]) -> Vec<(u32, usize, usize)> {
    let (func, _) = parse_function(raw).unwrap();
    let mut cfg = ControlFlowGraph::new();
    cfg.compute(&func);
    let mut dom_tree = DominatorTree::default();
    dom_tree.compute(&func, &cfg, true, true, false);
    let mut tainted: BitSet<Inst> = BitSet::new_empty(func.dfg.num_insts());
    propagate_taint(
        &func,
        &dom_tree,
        &cfg,
        seeds.iter().map(|&val| Value::from(val)),
        &mut tainted,
    );
    block_counts(&func, &tainted)
}

/// For every block its number, how many of its instructions are tainted and how many it has
fn block_counts(func: &Function, tainted: &BitSet<Inst>) -> Vec<(u32, usize, usize)> {
    func.layout
        .blocks()
        .map(|bb: Block| {
            let all = func.layout.block_insts(bb).count();
            let hit = func.layout.block_insts(bb).filter(|&inst| tainted.contains(inst)).count();
            (u32::from(bb), hit, all)
        })
        .collect()
}

#[test]
fn no_loop() {
    let raw = r##"
        function %f(v4, v5) {
        block0:
            v6 = ilt v4, v5
            br v6, block1, block2
        block1:
            jmp block3
        block2:
            jmp block3
        block3:
            v7 = phi [v4, block1], [v5, block2]
        }
    "##;
    assert_eq!(loops(raw), vec![]);
}

#[test]
fn loop_left_at_its_head() {
    let raw = r##"
        function %f(v4, v5) {
        v6 = iconst 1
        block0:
            jmp block1
        block1:
            v7 = phi [v4, block0], [v9, block2]
            v8 = ilt v7, v5
            br v8, block2[loop], block3
        block2:
            v9 = iadd v7, v6
            jmp block1
        block3:
            v10 = iadd v7, v6
        }
    "##;
    assert_eq!(loops(raw), vec![(1, vec![1, 2])]);
}

// `while (1) begin if (i >= n) break; i = i + 1; end`: the branch of the head is folded to a
// jump, block3 is the break
const LEFT_BY_BREAK: &str = r##"
    function %f(v4, v5, v20) {
    v6 = iconst 1
    block0:
        jmp block1
    block1:
        v7 = phi [v4, block0], [v9, block4]
        jmp block2
    block2:
        v8 = ige v7, v5
        br v8, block3, block4
    block3:
        jmp block5
    block4:
        v9 = iadd v7, v6
        v21 = ifcast v7
        v22 = fmul v21, v20
        v23 = sqrt v22
        jmp block1
    block5:
        v10 = iadd v7, v6
    }
"##;

#[test]
fn loop_left_by_a_break() {
    assert_eq!(loops(LEFT_BY_BREAK), vec![(1, vec![1, 2, 4])]);
}

#[test]
fn loop_in_a_loop_is_one() {
    let raw = r##"
        function %f(v4, v5) {
        v6 = iconst 1
        block0:
            jmp block1
        block1:
            v7 = phi [v4, block0], [v12, block5]
            v8 = ilt v7, v5
            br v8, block2[loop], block6
        block2:
            jmp block3
        block3:
            v9 = phi [v4, block2], [v11, block4]
            v10 = ilt v9, v5
            br v10, block4[loop], block5
        block4:
            v11 = iadd v9, v6
            jmp block3
        block5:
            v12 = iadd v7, v6
            jmp block1
        block6:
            v13 = iadd v7, v6
        }
    "##;
    assert_eq!(loops(raw), vec![(1, vec![1, 2, 3, 4, 5])]);
}

#[test]
fn loops_one_after_the_other() {
    let raw = r##"
        function %f(v4, v5) {
        v6 = iconst 1
        block0:
            jmp block1
        block1:
            v7 = phi [v4, block0], [v9, block2]
            v8 = ilt v7, v5
            br v8, block2[loop], block3
        block2:
            v9 = iadd v7, v6
            jmp block1
        block3:
            jmp block4
        block4:
            v10 = phi [v4, block3], [v12, block4]
            v12 = iadd v10, v6
            v11 = ilt v12, v5
            br v11, block4, block5
        block5:
            v13 = iadd v10, v6
        }
    "##;
    // block4 leads to itself
    assert_eq!(loops(raw), vec![(1, vec![1, 2]), (4, vec![4])]);
}

#[test]
fn blocks_that_are_not_reached() {
    let raw = r##"
        function %f(v4, v5) {
        v6 = iconst 1
        block0:
            jmp block3
        block1:
            v7 = phi [v4, block2], [v4, block2]
            jmp block2
        block2:
            jmp block1
        block3:
            v10 = iadd v4, v6
        }
    "##;
    assert_eq!(loops(raw), vec![]);
}

// A loop has to run where one of its statements does: its counter has a value for each pass.
// v20 is only used by instructions of block4 that nothing in the loop depends on.
#[test]
fn taint_in_the_body_taints_the_loop() {
    let blocks = tainted_blocks(LEFT_BY_BREAK, &[20]);
    // block0 only has its jump, which is not in the loop. block3 is the only way out of the
    // loop, so that nothing decides whether it runs. block5 uses the counter of the loop.
    assert_eq!(blocks, vec![(0, 0, 1), (1, 2, 2), (2, 2, 2), (3, 0, 1), (4, 5, 5), (5, 1, 1)]);
}

#[test]
fn taint_behind_the_loop_does_not() {
    let raw = r##"
        function %f(v4, v5, v20) {
        v6 = iconst 1
        block0:
            jmp block1
        block1:
            v7 = phi [v4, block0], [v9, block2]
            v8 = ilt v7, v5
            br v8, block2[loop], block3
        block2:
            v9 = iadd v7, v6
            jmp block1
        block3:
            v21 = ifcast v7
            v22 = fmul v21, v20
        }
    "##;
    assert_eq!(tainted_blocks(raw, &[20]), vec![(0, 0, 1), (1, 0, 3), (2, 0, 2), (3, 1, 2)]);
}
