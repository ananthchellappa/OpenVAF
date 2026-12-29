use mir::{Block, Function, InstructionData};
use mir_reader::parse_function;

use crate::branch_jumps::BranchJumps;

/// The numbers of the blocks whose branch takes its then destination when every branch
/// but those of `stay` becomes a jump, after a check that every path ends then
fn then_blocks(raw: &str, stay: &[u32]) -> Vec<u32> {
    let (func, _) = parse_function(raw).unwrap();
    let becomes_jump = |bb: Block, _| !stay.contains(&u32::from(bb));
    let jumps = BranchJumps::plan(&func, &becomes_jump);
    for bb in func.layout.blocks() {
        assert!(ends(&func, &becomes_jump, |bb| jumps.takes_then(bb), bb), "{bb} ends");
        assert!(jumps.ends(bb), "{bb} is known to end");
    }
    jumps.then_blocks().map(u32::from).collect()
}

/// Whether the path from `bb` along the jumps comes to a block without one
fn ends(
    func: &Function,
    becomes_jump: &dyn Fn(Block, mir::Inst) -> bool,
    take_then: impl Fn(Block) -> bool,
    mut bb: Block,
) -> bool {
    for _ in 0..=func.layout.num_blocks() {
        let Some(term) = func.layout.block_terminator(bb) else { return true };
        bb = match func.dfg.insts[term] {
            InstructionData::Jump { destination } => destination,
            InstructionData::Branch { then_dst, else_dst, .. } if becomes_jump(bb, term) => {
                if take_then(bb) {
                    then_dst
                } else {
                    else_dst
                }
            }
            _ => return true,
        }
    }
    false
}

#[test]
fn loop_with_a_branch_at_its_head() {
    // the else destinations lead to the head and out of the loop
    let raw = r##"
        function %f(v4, v5) {
        v6 = iconst 1
        block0:
            jmp block1
        block1:
            v7 = phi [v4, block0], [v9, block4]
            v8 = ilt v7, v5
            br v8, block2[loop], block5
        block2:
            v10 = ilt v7, v6
            br v10, block3, block4
        block3:
            jmp block5
        block4:
            v9 = iadd v7, v6
            jmp block1
        block5:
            v11 = iadd v4, v6
        }
    "##;
    assert_eq!(then_blocks(raw, &[]), Vec::<u32>::new());
}

#[test]
fn loop_left_by_a_break() {
    // while (1) begin if (c) break; ... end
    let raw = r##"
        function %f(v4, v5) {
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
            jmp block1
        block5:
            v10 = iadd v7, v6
        }
    "##;
    assert_eq!(then_blocks(raw, &[]), vec![2]);
    // the branch stays one: nothing to choose
    assert_eq!(then_blocks(raw, &[2]), Vec::<u32>::new());
}

#[test]
fn break_in_the_else() {
    // while (1) begin if (c) ...; else break; end
    let raw = r##"
        function %f(v4, v5) {
        v6 = iconst 1
        block0:
            jmp block1
        block1:
            v7 = phi [v4, block0], [v9, block3]
            v8 = ilt v7, v5
            br v8, block3, block4
        block3:
            v9 = iadd v7, v6
            jmp block1
        block4:
            jmp block5
        block5:
            v10 = iadd v7, v6
        }
    "##;
    assert_eq!(then_blocks(raw, &[]), Vec::<u32>::new());
}

#[test]
fn break_continue_break() {
    // while (1) begin if (c1) break; if (c2) continue; if (c3) break; end
    // block2: c1, block4: c2, block6: c3. Only the last branch can take its else
    // destination: it leads to the first one.
    let raw = r##"
        function %f(v4, v5) {
        v6 = iconst 1
        block0:
            jmp block1
        block1:
            v7 = phi [v4, block0], [v9, block5], [v9, block8]
            jmp block2
        block2:
            v9 = iadd v7, v6
            v8 = ige v9, v5
            br v8, block3, block4
        block3:
            jmp block9
        block4:
            v10 = ige v9, v6
            br v10, block5, block6
        block5:
            jmp block1
        block6:
            v11 = ige v9, v4
            br v11, block7, block8
        block7:
            jmp block9
        block8:
            jmp block1
        block9:
            v12 = iadd v4, v6
        }
    "##;
    let then = then_blocks(raw, &[]);
    assert_eq!(then.len(), 1, "{then:?}");
    assert!(then == [2] || then == [6], "{then:?}");
    // the first branch stays one: the others take their else destinations to it
    assert_eq!(then_blocks(raw, &[2]), Vec::<u32>::new());
    // the last branch stays one
    assert_eq!(then_blocks(raw, &[6]), Vec::<u32>::new());
    // the one in the middle stays one: its then destination is the way around the loop
    let then = then_blocks(raw, &[4]);
    assert_eq!(then, Vec::<u32>::new());
}

#[test]
fn break_behind_two_conditions() {
    // while (1) begin if (c1) begin if (c2) break; end ... end
    let raw = r##"
        function %f(v4, v5) {
        v6 = iconst 1
        block0:
            jmp block1
        block1:
            v7 = phi [v4, block0], [v9, block6]
            jmp block2
        block2:
            v8 = ige v7, v5
            br v8, block3, block6
        block3:
            v10 = ige v7, v6
            br v10, block4, block5
        block4:
            jmp block7
        block5:
            jmp block6
        block6:
            v9 = iadd v7, v6
            jmp block1
        block7:
            v11 = iadd v4, v6
        }
    "##;
    assert_eq!(then_blocks(raw, &[]), vec![2, 3]);
}

#[test]
fn loop_that_is_not_left() {
    // no path ends: the branch keeps its else destination
    let raw = r##"
        function %f(v4, v5) {
        v6 = iconst 1
        block0:
            jmp block1
        block1:
            v7 = phi [v4, block0], [v9, block2], [v9, block3]
            v9 = iadd v7, v6
            v8 = ige v9, v5
            br v8, block2, block3
        block2:
            jmp block1
        block3:
            jmp block1
        block4:
            v10 = iadd v4, v6
        }
    "##;
    let (func, _) = parse_function(raw).unwrap();
    let jumps = BranchJumps::plan(&func, &|_, _| true);
    assert_eq!(jumps.then_blocks().count(), 0);
    // the entry leads into the loop: only the last block ends
    let ends: Vec<u32> = func.layout.blocks().filter(|&bb| jumps.ends(bb)).map(u32::from).collect();
    assert_eq!(ends, vec![4]);
}

/// The block that the path from `bb` along the jumps comes to and stays in, if it does
fn end_of(
    func: &Function,
    becomes_jump: &dyn Fn(Block, mir::Inst) -> bool,
    jumps: &BranchJumps,
    mut bb: Block,
) -> Option<Block> {
    for _ in 0..=func.layout.num_blocks() {
        let Some(term) = func.layout.block_terminator(bb) else { return Some(bb) };
        bb = match func.dfg.insts[term] {
            InstructionData::Jump { destination } => destination,
            InstructionData::Branch { then_dst, else_dst, .. } if becomes_jump(bb, term) => {
                if jumps.takes_then(bb) {
                    then_dst
                } else {
                    else_dst
                }
            }
            _ => return Some(bb),
        }
    }
    None
}

/// For a function with blocks that end with `exit`, the block of a `$fatal`: the numbers
/// of the blocks whose branch takes its then destination when every branch but those of
/// `stay` becomes a jump. Every block ends: from each of the blocks `to_the_end` the path
/// along the jumps comes to a block that does not end with `exit`, and from every other
/// block to one that does.
fn then_blocks_beside_exit(raw: &str, stay: &[u32], to_the_end: &[u32]) -> Vec<u32> {
    let (func, _) = parse_function(raw).unwrap();
    let becomes_jump = |bb: Block, _| !stay.contains(&u32::from(bb));
    let jumps = BranchJumps::plan(&func, &becomes_jump);
    for bb in func.layout.blocks() {
        assert!(jumps.ends(bb), "{bb} is known to end");
        let end = end_of(&func, &becomes_jump, &jumps, bb).unwrap_or_else(|| panic!("{bb} ends"));
        let exits = func
            .layout
            .block_terminator(end)
            .is_some_and(|term| matches!(func.dfg.insts[term], InstructionData::Exit));
        assert_eq!(!exits, to_the_end.contains(&u32::from(bb)), "{bb} comes to {end}");
    }
    jumps.then_blocks().map(u32::from).collect()
}

#[test]
fn exit_in_the_else() {
    // if (ok) ...; else $fatal(...);
    let raw = r##"
        function %f(v4, v5) {
        v6 = iconst 1
        block0:
            v7 = ilt v4, v5
            br v7, block1, block2
        block1:
            jmp block3
        block2:
            exit
        block3:
            v8 = iadd v4, v6
        }
    "##;
    // the else destination is the block of the task: the branch takes the other one
    assert_eq!(then_blocks_beside_exit(raw, &[], &[0, 1, 3]), vec![0]);
    // the branch stays one: nothing to choose
    assert_eq!(then_blocks_beside_exit(raw, &[0], &[0, 1, 3]), Vec::<u32>::new());
}

#[test]
fn exit_in_the_then() {
    // if (!ok) $fatal(...); else ...;
    let raw = r##"
        function %f(v4, v5) {
        v6 = iconst 1
        block0:
            v7 = ilt v4, v5
            br v7, block1, block2
        block1:
            exit
        block2:
            jmp block3
        block3:
            v8 = iadd v4, v6
        }
    "##;
    assert_eq!(then_blocks_beside_exit(raw, &[], &[0, 2, 3]), Vec::<u32>::new());
}

#[test]
fn exit_behind_an_if() {
    // if (c) ...; else ...; if (ok) ...; else $fatal(...);
    let raw = r##"
        function %f(v4, v5) {
        v6 = iconst 1
        block0:
            v7 = ilt v4, v5
            br v7, block1, block2
        block1:
            jmp block3
        block2:
            jmp block3
        block3:
            v8 = ilt v5, v4
            br v8, block4, block5
        block4:
            jmp block6
        block5:
            exit
        block6:
            v9 = iadd v4, v6
        }
    "##;
    assert_eq!(then_blocks_beside_exit(raw, &[], &[0, 1, 2, 3, 4, 6]), vec![3]);
    assert_eq!(then_blocks_beside_exit(raw, &[0], &[0, 1, 2, 3, 4, 6]), vec![3]);
}

#[test]
fn exit_behind_a_jump() {
    let raw = r##"
        function %f(v4, v5) {
        v6 = iconst 1
        block0:
            v7 = ilt v4, v5
            br v7, block1, block2
        block1:
            jmp block4
        block2:
            jmp block3
        block3:
            exit
        block4:
            v8 = iadd v4, v6
        }
    "##;
    assert_eq!(then_blocks_beside_exit(raw, &[], &[0, 1, 4]), vec![0]);
}

#[test]
fn exit_in_both_arms() {
    // if (c) $fatal(...); else $fatal(...); no path ends: the branch keeps its else
    // destination
    let raw = r##"
        function %f(v4, v5) {
        v6 = iconst 1
        block0:
            v7 = ilt v4, v5
            br v7, block1, block2
        block1:
            exit
        block2:
            exit
        block3:
            v8 = iadd v4, v6
        }
    "##;
    assert_eq!(then_blocks_beside_exit(raw, &[], &[3]), Vec::<u32>::new());
}

#[test]
fn exit_of_two_checks() {
    // if (ok1) ...; else $fatal(...); if (ok2) ...; else $fatal(...);
    let raw = r##"
        function %f(v4, v5) {
        v6 = iconst 1
        block0:
            v7 = ilt v4, v5
            br v7, block1, block2
        block1:
            v8 = ilt v5, v4
            br v8, block3, block4
        block2:
            exit
        block3:
            jmp block5
        block4:
            exit
        block5:
            v9 = iadd v4, v6
        }
    "##;
    assert_eq!(then_blocks_beside_exit(raw, &[], &[0, 1, 3, 5]), vec![0, 1]);
    // the first check stays a branch
    assert_eq!(then_blocks_beside_exit(raw, &[0], &[0, 1, 3, 5]), vec![1]);
}

#[test]
fn exit_in_a_loop() {
    // for (...) begin if (ok) ...; else $fatal(...); end
    let raw = r##"
        function %f(v4, v5) {
        v6 = iconst 1
        block0:
            jmp block1
        block1:
            v7 = phi [v4, block0], [v9, block4]
            v8 = ilt v7, v5
            br v8, block2[loop], block5
        block2:
            v10 = ilt v7, v6
            br v10, block4, block3
        block3:
            exit
        block4:
            v9 = iadd v7, v6
            jmp block1
        block5:
            v11 = iadd v4, v6
        }
    "##;
    assert_eq!(then_blocks_beside_exit(raw, &[], &[0, 1, 2, 4, 5]), vec![2]);
}

#[test]
fn exit_in_a_loop_left_by_a_break() {
    // while (1) begin if (c) break; if (ok) ...; else $fatal(...); end
    let raw = r##"
        function %f(v4, v5) {
        v6 = iconst 1
        block0:
            jmp block1
        block1:
            v7 = phi [v4, block0], [v9, block5]
            jmp block2
        block2:
            v8 = ige v7, v5
            br v8, block3, block4
        block3:
            jmp block7
        block4:
            v10 = ilt v7, v6
            br v10, block5, block6
        block5:
            v9 = iadd v7, v6
            jmp block1
        block6:
            exit
        block7:
            v11 = iadd v4, v6
        }
    "##;
    assert_eq!(then_blocks_beside_exit(raw, &[], &[0, 1, 2, 3, 4, 5, 7]), vec![2, 4]);
}

#[test]
fn exit_of_a_task_that_runs() {
    // if (ok) ...; else $fatal(...); with the task still in its block: the function runs
    // it, and its block is an end like the end of the function
    let raw = r##"
        function %f(v4, v5) {
        v6 = iconst 1
        block0:
            v7 = ilt v4, v5
            br v7, block1, block2
        block1:
            jmp block3
        block2:
            v9 = iadd v4, v5
            exit
        block3:
            v8 = iadd v4, v6
        }
    "##;
    assert_eq!(then_blocks_beside_exit(raw, &[], &[1, 3]), Vec::<u32>::new());
}

#[test]
fn exit_of_a_task_that_is_not_kept() {
    // if (ok) ...; else $fatal(...); where the operating point decides the check: the
    // set-up of the instance gets the `exit` of the task and nothing else of its block
    let raw = r##"
        function %f(v4, v5) {
        v6 = iconst 1
        block0:
            v7 = ilt v4, v5
            br v7, block1, block2
        block1:
            jmp block3
        block2:
            v9 = iadd v4, v5
            exit
        block3:
            v8 = iadd v4, v6
        }
    "##;
    let (func, _) = parse_function(raw).unwrap();
    let task = Block::from(2u32);
    let plan = |is_kept: &dyn Fn(mir::Inst) -> bool| {
        let jumps = BranchJumps::plan_for(&func, &|_, _| true, is_kept);
        assert!(func.layout.blocks().all(|bb| jumps.ends(bb)));
        jumps.then_blocks().map(u32::from).collect::<Vec<_>>()
    };
    assert_eq!(plan(&|inst| func.layout.inst_block(inst) != Some(task)), vec![0]);
    // the function runs the task: its block is an end
    assert_eq!(plan(&|_| true), Vec::<u32>::new());
}
