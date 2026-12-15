use expect_test::{expect, Expect};
use mir::{ControlFlowGraph, Function, Value};
use mir_reader::parse_function;

use crate::sparse_conditional_constant_propagation;

fn check(src: &str, data_flow_result: Expect) {
    let (mut func, _) = parse_function(src).unwrap();
    let mut cfg = ControlFlowGraph::new();
    cfg.compute(&func);
    sparse_conditional_constant_propagation(&mut func, &cfg);
    data_flow_result.assert_eq(&func.to_debug_string());
}

/// Every use that a value lists is an operand that reads this value, and belongs to an
/// instruction of the layout
fn check_use_lists(func: &Function) {
    for val in 0..func.dfg.num_values() {
        let val: Value = val.into();
        for use_ in func.dfg.uses(val) {
            let (inst, pos) = func.dfg.use_to_operand(use_);
            assert_eq!(
                func.dfg.use_to_value(use_),
                val,
                "{val} lists operand {pos} of {inst}, which reads another value"
            );
            assert!(
                func.layout.inst_block(inst).is_some(),
                "{val} lists operand {pos} of {inst}, which is not in the layout"
            );
        }
    }
}

/// A block that is never reached may end in a branch on a value that lives on, such as a
/// parameter. The pass turns the condition of such a branch into `false`. The use lists must
/// follow: otherwise the parameter goes on listing the branch after the block is removed, and
/// a pass that walks the uses of the parameter reaches an instruction that no longer exists
/// (`if (0) y = idt(x);` stopped the compiler that way).
#[test]
pub fn dead_branch_on_param() {
    let raw = r##"
        function %bar(v20, v21) {
        block0:
            br v1, block1, block3
        block1:
            br v20, block2, block3
        block2:
            jmp block3
        block3:
            v22 = bnot v20
            v23 = imul v21, v21
        }
    "##;

    let (mut func, _) = parse_function(raw).unwrap();
    let mut cfg = ControlFlowGraph::new();
    cfg.compute(&func);
    let dead_branch = func.layout.last_inst(func.layout.blocks().nth(1).unwrap()).unwrap();
    assert_eq!(func.dfg.uses(20u32.into()).count(), 2);

    sparse_conditional_constant_propagation(&mut func, &cfg);
    check_use_lists(&func);

    // what the removal of the dead block does
    func.dfg.zap_inst(dead_branch);
    func.layout.remove_inst(dead_branch);
    check_use_lists(&func);
    assert_eq!(func.dfg.uses(20u32.into()).count(), 1);
}

/// The same with the dead branch as the first, the last and the only use of the parameter:
/// the place in the list decides which links a wrong removal breaks
#[test]
pub fn dead_branch_on_param_any_place() {
    const BLOCKS: [&str; 3] = [
        "block1:\n br v20, block2, block3\n block2:\n jmp block3\n block3:\n v22 = bnot v20\n",
        "block1:\n v22 = bnot v20\n br v1, block2, block3\n block2:\n br v20, block3, block3\n \
         block3:\n v23 = bnot v20\n",
        "block1:\n br v20, block2, block3\n block2:\n jmp block3\n block3:\n v22 = bnot v2\n",
    ];
    for (k, blocks) in BLOCKS.iter().enumerate() {
        let raw = format!("function %bar(v20) {{\n block0:\n br v1, block1, block3\n {blocks} }}");
        let (mut func, _) = parse_function(&raw).unwrap();
        let mut cfg = ControlFlowGraph::new();
        cfg.compute(&func);
        let before = func.dfg.uses(20u32.into()).count();

        sparse_conditional_constant_propagation(&mut func, &cfg);
        check_use_lists(&func);

        let dead: Vec<_> = func
            .layout
            .blocks()
            .filter_map(|bb| func.layout.last_inst(bb))
            .filter(
                |inst| matches!(func.dfg.as_branch(*inst), Some((cond, ..)) if cond == mir::FALSE),
            )
            .collect();
        for inst in dead {
            func.dfg.zap_inst(inst);
            func.layout.remove_inst(inst);
        }
        check_use_lists(&func);
        assert!(func.dfg.uses(20u32.into()).count() < before, "case {k}");
    }
}

#[test]
pub fn const_phi() {
    let raw = r##"
        function %bar(v20) {
        block0:
            v21 = imul v4, v20
            v22 = ieq v4, v21
            br v22, block1, block2
        block1:
            v23 = iadd v5, v5
            jmp block3
        block2:
            v24 = isub v5, v5
            jmp block3
        block3:
            v25 = phi [v23, block1], [v24, block2]
            v26 = imul v25, v20
        }
    "##;

    let expect = expect![[r#"
        function %bar(v20) {
            // v2 = bconst true
            v27 = iconst 2
        block0:
            br v2, block1, block2

        block1:
            jmp block3

        block2:
            jmp block3

        block3:
            v26 = imul v27, v20
        }
    "#]];

    check(raw, expect)
}

/// `expm1`/`ln1p` must be const folded rather than hitting the `unreachable!` arm
/// in `eval_unary`.
#[test]
pub fn const_expm1_ln1p() {
    let raw = r##"
        function %bar(v20) {
            v30 = fconst 0x1.0000000000000p0
        block0:
            v21 = expm1 v30
            v22 = ln1p v30
            v23 = fadd v21, v22
            v24 = fmul v23, v20
        }
    "##;

    let expect = expect![[r#"
        function %bar(v20) {
            v32 = fconst 0x1.34a9b4ad2e5e5p1
        block0:
            v24 = fmul v32, v20
        }
    "#]];

    check(raw, expect)
}

/// `ln1p` exists precisely because `ln(1+x)` loses all precision for small `x`.
/// Const folding must keep that property: with x = 1e-16 the `ln1p` result stays
/// 1e-16 while the naive `ln(1+x)` in the same function folds to 0.
#[test]
pub fn const_ln1p_precision() {
    let raw = r##"
        function %bar(v20) {
            v30 = fconst 0x1.cd2b297d889bcp-54
            v31 = fconst 0x1.0000000000000p0
        block0:
            v21 = ln1p v30
            v32 = fadd v31, v30
            v33 = ln v32
            v22 = fmul v21, v20
            v23 = fmul v33, v20
        }
    "##;

    let expect = expect![[r#"
        function %bar(v20) {
            v30 = fconst 0x1.cd2b297d889bcp-54
        block0:
            v22 = fmul v30, v20
        }
    "#]];

    check(raw, expect)
}

#[test]
pub fn no_const_backward_edge() {
    let raw = r##"
        function %bar(v20) {
            v30 = iconst 20
        block0:
            jmp block1
        block1:
            v21 = phi [v4, block0], [v23, block2]
            v22 = ilt v21, v30
            br v22, block2, block3
        block2:
            v23 = iadd v21, v5
            jmp block1
        block3:
            v24 = imul v22, v20
        }
    "##;

    let expect = expect![[r#"
        function %bar(v20) {
            v4 = iconst 0
            v5 = iconst 1
            v30 = iconst 20
        block0:
            jmp block1

        block1:
            v21 = phi [v4, block0], [v23, block2]
            v22 = ilt v21, v30
            br v22, block2, block3

        block2:
            v23 = iadd v21, v5
            jmp block1

        block3:
            v24 = imul v22, v20
        }
    "#]];

    check(raw, expect)
}

#[test]
pub fn const_backward_edge() {
    let raw = r##"
        function %bar(v20) {
            v30 = iconst 20
        block0:
            jmp block1
        block1:
            v21 = phi [v30, block0], [v23, block2]
            v22 = ilt v21, v30
            br v22, block2, block3
        block2:
            v23 = iadd v21, v5
            jmp block1
        block3:
            v24 = imul v21, v20
        }
    "##;

    let expect = expect![[r#"
        function %bar(v20) {
            // v1 = bconst false
            v30 = iconst 20
        block0:
            jmp block1

        block1:
            br v1, block2, block3

        block2:
            jmp block1

        block3:
            v24 = imul v30, v20
        }
    "#]];

    check(raw, expect)
}

/// The derivative of `0.5 * (sinh(2.0 * v28) + v17)` by `v28`: the sum of `2.0 * cosh(...)`
/// and the zero of the other term, times 0.5. A sum times a factor is the sum of the two
/// products (`simplify::expand_add_over_mul`). Their product was taken for it, which is zero
/// here: the value was a constant zero, and the matrix had no entry for `v28`.
#[test]
pub fn sum_with_zero_times_factor() {
    let raw = r##"
        function %bar(v17, v28, v30) {
            v3 = fconst 0.0
            v11 = fconst 0x1.0000000000000p1
            v16 = fconst 0x1.0000000000000p-1
        block0:
            v21 = fmul v11, v28
            v36 = cosh v21
            v37 = fmul v11, v36
            v39 = fadd v37, v3
            v41 = fmul v39, v16
            v43 = fadd v3, v41
            v62 = fmul v30, v43
            v49 = optbarrier v62
        }
    "##;

    let expect = expect![[r#"
        function %bar(v17, v28, v30) {
            v3 = fconst 0.0
            v11 = fconst 0x1.0000000000000p1
            v16 = fconst 0x1.0000000000000p-1
        block0:
            v21 = fmul v11, v28
            v36 = cosh v21
            v37 = fmul v11, v36
            v39 = fadd v37, v3
            v41 = fmul v39, v16
            v43 = fadd v3, v41
            v62 = fmul v30, v43
            v49 = optbarrier v62
        }
    "#]];

    check(raw, expect)
}

/// The pass cannot tell the order of two string constants: a string constant is its number
/// in the table of literals, and the pass has no table. The result is a value of the compiled
/// module, so the comparison and the phi that reads it stay. When the result counted as a
/// value that is never computed, the phi became its other operand, `v12`.
#[test]
pub fn order_of_two_string_constants() {
    let raw = r##"
        function %bar(v20) {
            v10 = sconst "abc"
            v11 = sconst "var"
            v12 = fconst 0x1.8000000000000p1
        block0:
            br v20, block1, block2
        block1:
            v21 = slt v10, v11
            v22 = bfcast v21
            jmp block3
        block2:
            jmp block3
        block3:
            v23 = phi [v22, block1], [v12, block2]
            v24 = optbarrier v23
        }
    "##;

    let expect = expect![[r#"
        function %bar(v20) {
            v10 = sconst "<DUMMY>"
            v11 = sconst "<DUMMY>"
            v12 = fconst 0x1.8000000000000p1
        block0:
            br v20, block1, block2

        block1:
            v21 = slt v10, v11
            v22 = bfcast v21
            jmp block3

        block2:
            jmp block3

        block3:
            v23 = phi [v22, block1], [v12, block2]
            v24 = optbarrier v23
        }
    "#]];

    check(raw, expect)
}

/// The same holds for the other three comparisons, and equality still folds: `seq` and `sne`
/// of two constants are known from their numbers.
#[test]
pub fn order_and_equality_of_string_constants() {
    let raw = r##"
        function %bar() {
            v10 = sconst "abc"
            v11 = sconst "var"
        block0:
            v21 = sgt v10, v11
            v22 = sge v10, v11
            v23 = sle v10, v10
            v24 = seq v10, v11
            v25 = sne v10, v11
            v26 = seq v10, v10
            v31 = optbarrier v21
            v32 = optbarrier v22
            v33 = optbarrier v23
            v34 = optbarrier v24
            v35 = optbarrier v25
            v36 = optbarrier v26
        }
    "##;

    let expect = expect![[r#"
        function %bar() {
            // v1 = bconst false
            // v2 = bconst true
            v10 = sconst "<DUMMY>"
            v11 = sconst "<DUMMY>"
        block0:
            v21 = sgt v10, v11
            v22 = sge v10, v11
            v23 = sle v10, v10
            v31 = optbarrier v21
            v32 = optbarrier v22
            v33 = optbarrier v23
            v34 = optbarrier v1
            v35 = optbarrier v2
            v36 = optbarrier v2
        }
    "#]];

    check(raw, expect)
}
