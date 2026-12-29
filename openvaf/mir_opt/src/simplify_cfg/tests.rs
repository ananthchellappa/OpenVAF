use expect_test::{expect, Expect};
use mir::builder::InstBuilder;
use mir::cursor::{Cursor, FuncCursor};
use mir::ControlFlowGraph;
use mir_reader::parse_function;

use crate::simplify_cfg;

fn expect_test(raw: &str, expect: Expect) {
    let (mut func, _) = parse_function(raw).unwrap();
    let mut cfg = ControlFlowGraph::new();
    cfg.compute(&func);
    simplify_cfg(&mut func, &mut cfg);

    expect.assert_eq(&func.to_debug_string())
}

#[test]
pub fn goto_chain() {
    let raw = r##"
        function %bar(v4, v8, v9, v10) {
        v5 = iconst 42
        v6 = iconst 23
        block0:
            v7 = iadd v5, v8
            jmp block1
        block1:
            v12 = ilt v7, v10
            br v12, block2, block6
        block2:
            v13 = isub v7, v10
            jmp block3
        block3:
            jmp block4
        block4:
            jmp block5
        block5:
            jmp block6
        block6:
            v14 = phi [v12, block1], [v13, block5]
            v15 = phi [v12, block1], [v12, block5]
            v16 = phi [v12, block1], [v13, block5]
            v17 = imul v16, v15
        }
    "##;

    let expect = expect![[r#"
        function %bar(v4, v8, v9, v10) {
            v5 = iconst 42
        block0:
            v7 = iadd v5, v8
            v12 = ilt v7, v10
            br v12, block2, block6

        block2:
            v13 = isub v7, v10
            jmp block6

        block6:
            v14 = phi [v12, block0], [v13, block2]
            v17 = imul v14, v12
        }
    "#]];

    expect_test(raw, expect)
}

#[test]
pub fn chained_trivial_phi() {
    let raw = r##"
        function %bar(v4) {
        v5 = iconst 42
        v6 = iconst 23
        block0:
            br v4, block1, block5

        block1:
            br v4, block2, block3

        block2:
            jmp block4

        block3:
            jmp block4

        block4:
            v7 = phi [v5, block2], [v6, block3]
            jmp block6


        block5:
            jmp block6

        block6:
            v8 = phi [v5, block5], [v7, block4]

        }
    "##;

    let expect = expect![[r#"
        function %bar(v4) {
            v5 = iconst 42
            v6 = iconst 23
        block0:
            br v4, block1, block6

        block1:
            br v4, block6, block3

        block3:
            jmp block6

        block6:
            v8 = phi [v5, block0], [v5, block1], [v6, block3]
        }
    "#]];

    expect_test(raw, expect)
}

#[test]
pub fn const_terminator() {
    let raw = r##"
        function %bar(v4) {
        v5 = iconst 42
        v6 = iconst 23
        block0:
            br v4, block1, block5

        block1:
            br v1, block2, block3

        block2:
            jmp block4

        block3:
            jmp block4

        block4:
            v7 = phi [v5, block2], [v6, block3]
            jmp block6


        block5:
            jmp block6

        block6:
            v8 = phi [v5, block5], [v7, block4]
            v9 = imul v8, v8

        }
    "##;

    let expect = expect![[r#"
        function %bar(v4) {
            v5 = iconst 42
            v6 = iconst 23
        block0:
            br v4, block6, block5

        block5:
            jmp block6

        block6:
            v8 = phi [v6, block0], [v5, block5]
            v9 = imul v8, v8
        }
    "#]];

    expect_test(raw, expect)
}

#[test]
pub fn duplicate_phis_set() {
    let raw = r##"
        function %bar(v4) {
        v5 = iconst 42
        v6 = iconst 23
        block0:
            br v4, block1, block2
        block1:
            jmp block3
        block2:
            jmp block3
        block3:
            v7 = phi [v5, block1], [v6, block2]
            v8 = phi [v6, block1], [v5, block2]
        block4:
            v9 = imul v7, v8
        }
    "##;
    let (mut func, _) = parse_function(raw).unwrap();
    let mut cursor = FuncCursor::new(&mut func).at_first_insertion_point(3u32.into());

    // equivalent to v7
    for _ in 0..32 {
        cursor.ins().phi(&[(1u32.into(), 5u32.into()), (2u32.into(), 6u32.into())]);
    }

    // different insert direction but logically equivalent
    for _ in 0..32 {
        cursor.ins().phi(&[(2u32.into(), 6u32.into()), (1u32.into(), 5u32.into())]);
    }

    // equivalent to v8
    for _ in 0..32 {
        cursor.ins().phi(&[(2u32.into(), 5u32.into()), (1u32.into(), 6u32.into())]);
    }

    // different insert direction but logically equivalent
    for _ in 0..32 {
        cursor.ins().phi(&[(1u32.into(), 6u32.into()), (2u32.into(), 5u32.into())]);
    }

    cursor.next_inst();
    cursor.next_inst();
    cursor.ins().jump(4u32.into());

    let mut cfg = ControlFlowGraph::new();
    cfg.compute(&func);
    simplify_cfg(&mut func, &mut cfg);

    let expect = expect![[r#"
        function %bar(v4) {
            v5 = iconst 42
            v6 = iconst 23
        block0:
            br v4, block3, block2

        block2:
            jmp block3

        block3:
            v16 = phi [v5, block0], [v6, block2]
            v80 = phi [v6, block0], [v5, block2]
            v9 = imul v16, v80
        }
    "#]];
    expect.assert_eq(&func.to_debug_string())
}

/// A function whose last block has `classes * copies` phis, of which each `copies` have
/// the same edges, and a use of every phi.
fn many_phis(classes: usize, copies: usize) -> String {
    let params: Vec<String> = (0..2 * classes).map(|i| format!("v{}", 10 + i)).collect();
    let mut raw = format!("function %many_phis(v9, {}) {{\n", params.join(", "));
    raw += "block0:\n    br v9, block1, block2\nblock1:\n    jmp block3\nblock2:\n    jmp block3\nblock3:\n";
    let num_phis = classes * copies;
    for phi in 0..num_phis {
        let class = phi % classes;
        raw += &format!(
            "    v{} = phi [v{}, block1], [v{}, block2]\n",
            100_000 + phi,
            10 + 2 * class,
            11 + 2 * class
        );
    }
    for phi in 0..num_phis {
        raw += &format!("    v{} = iadd v{}, v9\n", 200_000 + phi, 100_000 + phi);
    }
    raw + "}\n"
}

/// The phis of a block with many phis that have the edges of an earlier one are removed by
/// hash and not by comparing each with each other one (which took the square of their
/// number: 51 s to compile a module that assigns 2048 variables in the statement of an
/// event). What is left is what the comparison of each with each leaves: the first phi of
/// every set of edges, used in the place of the others.
#[test]
pub fn duplicate_phis_of_a_large_block() {
    for (classes, copies) in [(300, 1), (100, 3), (7, 150), (1, 400)] {
        let raw = many_phis(classes, copies);
        let simplify = |large: bool| {
            let (mut func, _) = parse_function(&raw).unwrap();
            let mut cfg = ControlFlowGraph::new();
            cfg.compute(&func);
            let bb = func.layout.blocks().last().unwrap();
            let mut simplify = super::SimplifyCfg {
                cfg: &mut cfg,
                merge_phis: true,
                vals_changed: bitset::BitSet::new_empty(func.layout.num_blocks()),
                func: &mut func,
                local_changed: false,
            };
            if large {
                simplify.simplify_duplicates_phis_large(bb);
            } else {
                simplify.simplify_duplicates_phis_naive(bb);
            }
            assert_eq!(simplify.local_changed, copies > 1);
            let num_phis = func
                .layout
                .block_insts(bb)
                .filter(|&inst| matches!(func.dfg.insts[inst], mir::InstructionData::PhiNode(_)))
                .count();
            (func.to_debug_string(), num_phis)
        };
        let (naive, num_naive) = simplify(false);
        let (large, num_large) = simplify(true);
        assert_eq!(num_naive, classes);
        assert_eq!(num_large, classes);
        assert_eq!(naive, large, "{classes} sets of edges, {copies} phis of each");

        // more than MAX_PHIS_NAIVE phis: the pass as a whole takes the same way
        assert!(classes * copies > super::MAX_PHIS_NAIVE);
        let (mut func, _) = parse_function(&raw).unwrap();
        let mut cfg = ControlFlowGraph::new();
        cfg.compute(&func);
        simplify_cfg(&mut func, &mut cfg);
        let num_phis = func
            .layout
            .blocks()
            .flat_map(|bb| func.layout.block_insts(bb))
            .filter(|&inst| matches!(func.dfg.insts[inst], mir::InstructionData::PhiNode(_)))
            .count();
        assert_eq!(num_phis, classes);
    }
}

/// A branch with a destination that is nothing but `exit`, the block of a `$fatal` that
/// the set-up has run, becomes the jump to the other destination, and the condition is
/// no operand of the block any more: its list of uses is empty. Before, the jump was
/// written over the branch, and the condition kept a use by an instruction that has no
/// operands: the validation of the function read an operand that is not there ("index
/// out of bounds: the len is 0 but the index is 0").
#[test]
pub fn branch_into_an_empty_exit() {
    for (then_dst, else_dst) in [("block1", "block2"), ("block2", "block1")] {
        let raw = format!(
            r##"
            function %f(v4, v5) {{
            block0:
                v6 = ilt v4, v5
                br v6, {then_dst}, {else_dst}
            block1:
                exit
            block2:
                v7 = iadd v4, v5
            }}
        "##
        );
        let (mut func, _) = parse_function(&raw).unwrap();
        let mut cfg = ControlFlowGraph::new();
        cfg.compute(&func);
        simplify_cfg(&mut func, &mut cfg);
        let uses = func.dfg.uses(mir::Value::from(6u32)).count();
        assert_eq!(uses, 0, "the uses of the condition:\n{func:?}");
        assert!(func.validate());
    }
}
