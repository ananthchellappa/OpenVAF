//! The order in which [`Postorder`](super::Postorder) gives the blocks. The code
//! generation builds the blocks of a function in the reverse of it, so the bytes of a
//! library follow from it.

use crate::builder::InstBuilder;
use crate::cursor::{Cursor, FuncCursor};
use crate::{Block, ControlFlowGraph, Function};

/// How a block of [`function`] ends
#[derive(Clone, Copy)]
enum End {
    Jump(usize),
    /// The block that is entered when the condition holds, and the other one
    Branch(usize, usize),
    Exit,
}

use End::*;

/// A function with one block for each element of `ends`; block 0 is entered first
fn function(ends: &[End]) -> Function {
    let mut func = Function::new();
    let blocks: Vec<Block> = ends.iter().map(|_| func.layout.append_new_block()).collect();
    let cond = func.dfg.make_param(0u32.into());
    let mut cursor = FuncCursor::new(&mut func);
    for (&block, &end) in blocks.iter().zip(ends) {
        cursor.goto_bottom(block);
        match end {
            Jump(to) => cursor.ins().jump(blocks[to]),
            Branch(then_dst, else_dst) => cursor.ins().br(cond, blocks[then_dst], blocks[else_dst]),
            Exit => cursor.ins().exit(),
        };
    }
    func
}

/// The numbers of the blocks of `function(ends)` in postorder
fn postorder(ends: &[End]) -> Vec<usize> {
    let func = function(ends);
    let cfg = ControlFlowGraph::with_function(&func);
    cfg.postorder(&func).map(usize::from).collect()
}

/// The walk as it was before it became a loop: it calls itself for each successor
fn recursive_walk(
    cfg: &ControlFlowGraph,
    bb: Block,
    visited: &mut [bool],
    result: &mut Vec<Block>,
) {
    if std::mem::replace(&mut visited[usize::from(bb)], true) {
        return;
    }
    for succ in cfg.successors(bb).iter() {
        recursive_walk(cfg, succ, visited, result);
    }
    result.push(bb);
}

/// A graph of `blocks` blocks with the edges `edges`, in their order
fn graph(blocks: usize, edges: &[(usize, usize)]) -> ControlFlowGraph {
    let mut cfg = ControlFlowGraph::new();
    cfg.ensure_bb(Block::from(blocks - 1));
    for &(from, to) in edges {
        cfg.add_edge(Block::from(from), Block::from(to));
    }
    cfg
}

/// Numbers that look random and are the same in every run
struct Random(u64);

impl Random {
    /// A number below `bound`
    fn below(&mut self, bound: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % bound as u64) as usize
    }
}

/// The orders of four small functions as the walk that called itself gave them, and
/// that walk beside the loop on 4,000 graphs with loops, with blocks that are their own
/// successors, with blocks that cannot be reached and with no, one and two successors
#[test]
fn postorder_is_the_order_of_the_recursive_walk() {
    // a diamond: the side that is entered when the condition does not hold comes first
    assert_eq!(postorder(&[Branch(1, 2), Jump(3), Jump(3), Exit]), [3, 2, 1, 0]);
    // a loop: block 1 is its head, block 2 its body, block 3 follows it
    assert_eq!(postorder(&[Jump(1), Branch(2, 3), Jump(1), Exit]), [3, 2, 1, 0]);
    // a loop (head 2, body 3) in the body of a loop (head 1, last block 4); 5 follows
    assert_eq!(
        postorder(&[Jump(1), Branch(2, 5), Branch(3, 4), Jump(2), Jump(1), Exit]),
        [5, 4, 3, 2, 1, 0]
    );
    // a block that is its own successor
    assert_eq!(postorder(&[Branch(0, 1), Exit]), [1, 0]);
    assert_eq!(postorder(&[Jump(0)]), [0]);
    // a block that cannot be reached is not in the order
    assert_eq!(postorder(&[Jump(2), Jump(2), Exit]), [2, 0]);
    // the order of the successors of a block is that of its edges
    assert_eq!(graph(3, &[(0, 1), (0, 2)]).postorder_from(0usize.into()).count(), 3);
    let order = |edges| -> Vec<usize> {
        graph(3, edges).postorder_from(0usize.into()).map(usize::from).collect()
    };
    assert_eq!(order(&[(0, 1), (0, 2)]), [1, 2, 0]);
    assert_eq!(order(&[(0, 2), (0, 1)]), [2, 1, 0]);

    let mut random = Random(0x9e37_79b9_7f4a_7c15);
    let (mut with_loop, mut not_reached) = (0, 0);
    for _ in 0..4000 {
        let blocks = 1 + random.below(24);
        let mut edges = Vec::new();
        for from in 0..blocks {
            // no successor in one of eight blocks, one in three, two in four
            let successors = [0, 1, 1, 1, 2, 2, 2, 2][random.below(8)];
            for _ in 0..successors {
                edges.push((from, random.below(blocks)));
            }
        }
        let cfg = graph(blocks, &edges);
        for root in [0, random.below(blocks)] {
            let root = Block::from(root);
            let mut visited = vec![false; blocks];
            let mut expected = Vec::new();
            recursive_walk(&cfg, root, &mut visited, &mut expected);
            let found: Vec<Block> = cfg.postorder_from(root).collect();
            assert_eq!(found, expected, "{blocks} blocks, edges {edges:?}, from {root}");
            assert_eq!(found.last(), Some(&root));

            // what the graphs are like: counted, so that the test says what it has seen
            let place = |bb: &Block| found.iter().position(|it| it == bb);
            let back_edge = edges.iter().any(|&(from, to)| {
                matches!((place(&from.into()), place(&to.into())), (Some(from), Some(to)) if from <= to)
            });
            with_loop += usize::from(back_edge);
            not_reached += usize::from(found.len() < blocks);
        }
    }
    assert!(with_loop > 1000 && not_reached > 1000, "{with_loop} {not_reached}");
}

/// A million blocks in a row. The walk that called itself needed a frame of the stack
/// for each block on a path: some ten thousand `if` statements in a row, compiled without
/// optimisation, filled the stack of the thread that generates the code.
///
/// The walk runs in the program of these unit tests. With a walk that calls itself this
/// test does not fail: the system ends the whole program with "has overflowed its
/// stack", which names the cause, and the other unit tests of that run have no result.
/// That is accepted for one unit test of a library function; the tests that run the
/// compiler run it as a process of its own.
#[test]
fn postorder_of_a_chain_of_a_million_blocks() {
    const BLOCKS: usize = 1_000_000;
    let mut cfg = ControlFlowGraph::new();
    cfg.ensure_bb(Block::from(BLOCKS - 1));
    for bb in 1..BLOCKS {
        cfg.add_edge(Block::from(bb - 1), Block::from(bb));
    }
    let order: Vec<Block> = cfg.postorder_from(Block::from(0usize)).collect();
    assert_eq!(order.len(), BLOCKS);
    assert!(order.iter().rev().enumerate().all(|(place, &bb)| usize::from(bb) == place));
    let reverse: Vec<Block> = cfg.reverse_postorder_from(Block::from(0usize)).collect();
    assert!(reverse.iter().enumerate().all(|(place, &bb)| usize::from(bb) == place));
}
