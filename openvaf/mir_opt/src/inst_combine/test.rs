use expect_test::{expect, Expect};
use mir::ControlFlowGraph;
use mir_reader::parse_function;

use crate::inst_combine;

fn check(src: &str, data_flow_result: Expect) {
    let (mut func, _) = parse_function(src).unwrap();
    let mut cfg = ControlFlowGraph::new();
    cfg.compute(&func);
    inst_combine(&mut func);
    data_flow_result.assert_eq(&func.to_debug_string());
}

#[test]
fn diode() {
    let raw = r#"
        function %bar(v10, v11, v12) {
            fn0 = const fn %ddx_v10(1) -> 1
            fn1 = const fn %ddx_v11(1) -> 1
            v3 = fconst 0.0
            v6 = fconst 0x1.0000000000000p0

        block0:
            v13 = fadd v11, v11
            v102 = fadd v6, v6
            v14 = fadd v11, v11
            v103 = fadd v6, v6
            v20 = fmul v12, v10
            v21 = fdiv v20, v14
            v104 = fmul v14, v14
            v105 = fmul v103, v20
            v106 = fdiv v105, v104
            v107 = fsub v3, v106
            v22 = exp v21
            v108 = fmul v107, v22
            v23 = fmul v13, v22
            v109 = fmul v102, v22
            v110 = fmul v108, v13
            v111 = fadd v109, v110
            v101 = optbarrier v111
        }
    "#;
    let expect = expect![[r#"
        function %bar(v10, v11, v12) {
            inst0 = const fn %ddx_v10(1) -> 1
            inst1 = const fn %ddx_v11(1) -> 1
            v3 = fconst 0.0

        block0:
            v13 = fadd v11, v11
            v14 = fadd v11, v11
            v20 = fmul v12, v10
            v21 = fdiv v20, v14
            v104 = fmul v14, v14
            v105 = fmul v11, v20
            v106 = fdiv v105, v104
            v107 = fsub v3, v106
            v22 = exp v21
            v108 = fmul v107, v22
            v23 = fmul v13, v22
            v109 = fmul v11, v22
            v110 = fmul v108, v13
            v111 = fadd v109, v110
            v101 = optbarrier v111
        }
    "#]];
    check(raw, expect)
}

/// `(2.0 + 2.0 * v10) * 0.5`: a sum times a factor is the sum of the two products, `1.0`
/// and `v10`. No value of the function is that sum, so that the instructions stay. The
/// product of the two was taken for it: `v10`.
#[test]
fn sum_times_factor() {
    let raw = r##"
        function %bar(v10) {
            v6 = fconst 0x1.0000000000000p0
            v11 = fconst 0x1.0000000000000p1
            v16 = fconst 0x1.0000000000000p-1
        block0:
            v20 = fmul v11, v10
            v21 = fadd v11, v20
            v22 = fmul v21, v16
            v100 = optbarrier v22
        }
    "##;
    let expect = expect![[r#"
        function %bar(v10) {
            v11 = fconst 0x1.0000000000000p1
            v16 = fconst 0x1.0000000000000p-1
        block0:
            v20 = fmul v11, v10
            v21 = fadd v11, v20
            v22 = fmul v21, v16
            v100 = optbarrier v22
        }
    "#]];
    check(raw, expect)
}

/// `(2.0 * v10 + 2.0 * (-v10)) * 0.5`: the two products are `v10` and `-v10`, and their sum
/// is a value that exists, zero
#[test]
fn sum_times_factor_simplifies() {
    let raw = r##"
        function %bar(v10) {
            v11 = fconst 0x1.0000000000000p1
            v16 = fconst 0x1.0000000000000p-1
        block0:
            v19 = fneg v10
            v20 = fmul v11, v10
            v21 = fmul v11, v19
            v23 = fadd v20, v21
            v24 = fmul v23, v16
            v100 = optbarrier v24
        }
    "##;
    let expect = expect![[r#"
        function %bar(v10) {
            v3 = fconst 0.0
            v11 = fconst 0x1.0000000000000p1
        block0:
            v19 = fneg v10
            v20 = fmul v11, v10
            v21 = fmul v11, v19
            v23 = fadd v20, v21
            v100 = optbarrier v3
        }
    "#]];
    check(raw, expect)
}

/// `sqrt(v10 * v10)` and `sqrt(pow(v10, 2.0))` are the size of `v10`, and not `v10`
#[test]
fn root_of_square() {
    let raw = r##"
        function %bar(v10) {
            v11 = fconst 0x1.0000000000000p1
        block0:
            v20 = fmul v10, v10
            v21 = sqrt v20
            v22 = pow v10, v11
            v23 = sqrt v22
            v24 = sqrt v10
            v25 = fmul v24, v24
            v100 = optbarrier v21
            v101 = optbarrier v23
            v102 = optbarrier v25
        }
    "##;
    let expect = expect![[r#"
        function %bar(v10) {
            v11 = fconst 0x1.0000000000000p1
        block0:
            v20 = fmul v10, v10
            v21 = sqrt v20
            v22 = pow v10, v11
            v23 = sqrt v22
            v24 = sqrt v10
            v100 = optbarrier v21
            v101 = optbarrier v23
            v102 = optbarrier v10
        }
    "#]];
    check(raw, expect)
}

/// A function of its inverse is the argument where the inverse is the inner one
/// (`sin(asin(x))`), and for the pairs in which the function has one value for one
/// argument (`asinh(sinh(x))`, `atanh(tanh(x))`, `ln(exp(x))`). `asin(sin(x))`,
/// `acos(cos(x))`, `atan(tan(x))` and `acosh(cosh(x))` are the argument on a part of the
/// domain only.
#[test]
fn function_of_inverse() {
    let raw = r##"
        function %bar(v10) {
        block0:
            v20 = sin v10
            v21 = asin v20
            v22 = cos v10
            v23 = acos v22
            v24 = tan v10
            v25 = atan v24
            v26 = cosh v10
            v27 = acosh v26
            v28 = sinh v10
            v29 = asinh v28
            v30 = tanh v10
            v31 = atanh v30
            v32 = exp v10
            v33 = ln v32
            v34 = asin v10
            v35 = sin v34
            v36 = acos v10
            v37 = cos v36
            v38 = atan v10
            v39 = tan v38
            v40 = acosh v10
            v41 = cosh v40
            v100 = optbarrier v21
            v101 = optbarrier v23
            v102 = optbarrier v25
            v103 = optbarrier v27
            v104 = optbarrier v29
            v105 = optbarrier v31
            v106 = optbarrier v33
            v107 = optbarrier v35
            v108 = optbarrier v37
            v109 = optbarrier v39
            v110 = optbarrier v41
        }
    "##;
    let expect = expect![[r#"
        function %bar(v10) {
        block0:
            v20 = sin v10
            v21 = asin v20
            v22 = cos v10
            v23 = acos v22
            v24 = tan v10
            v25 = atan v24
            v26 = cosh v10
            v27 = acosh v26
            v28 = sinh v10
            v30 = tanh v10
            v32 = exp v10
            v34 = asin v10
            v36 = acos v10
            v38 = atan v10
            v40 = acosh v10
            v100 = optbarrier v21
            v101 = optbarrier v23
            v102 = optbarrier v25
            v103 = optbarrier v27
            v104 = optbarrier v10
            v105 = optbarrier v10
            v106 = optbarrier v10
            v107 = optbarrier v10
            v108 = optbarrier v10
            v109 = optbarrier v10
            v110 = optbarrier v10
        }
    "#]];
    check(raw, expect)
}

/// `(v10 * v11) / v11` is `v10`, and `(v10 * v11) / v10` is `v11`
#[test]
fn product_by_divisor() {
    let raw = r##"
        function %bar(v10, v11) {
        block0:
            v20 = fmul v10, v11
            v21 = fdiv v20, v11
            v22 = fdiv v20, v10
            v100 = optbarrier v21
            v101 = optbarrier v22
        }
    "##;
    let expect = expect![[r#"
        function %bar(v10, v11) {
        block0:
            v20 = fmul v10, v11
            v100 = optbarrier v10
            v101 = optbarrier v11
        }
    "#]];
    check(raw, expect)
}
