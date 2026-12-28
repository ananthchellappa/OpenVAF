//! Statements whose lowering makes blocks, by the value that the module computes.
//!
//! "If all comparisons fail, and the default item is given, then the default item statement
//! is executed" (Verilog-AMS 2023, 5.8.3). The statement of the default arm may be any
//! statement: an if, a loop, an assignment of an expression that chooses between values.
//! A case may stand in an analog function, and the function may be called in the condition
//! of a loop: the case then starts in the head of the loop, a block that has all its
//! predecessors only behind the body of the loop.

use camino::Utf8PathBuf;
use mini_harness::Result;

use crate::compile_and_load_modules;
use crate::load::{osdi_str, EvalFlags, OsdiDescriptor};

/// (module, the statement of the default arm, r at V(a, b) = 3 and at 4)
const DEFAULT_ARMS: [(&str, &str, f64, f64); 9] = [
    ("default_if", "if (v > 3.5) r = 4.0;", 0.0, 4.0),
    ("default_conditional", "r = (v > 3.5) ? 4.0 : 3.0;", 3.0, 4.0),
    ("default_abs", "r = abs(3.0 - 2.0 * v);", 3.0, 5.0),
    ("default_min", "r = min(v, 3.5);", 3.0, 3.5),
    ("default_for", "for (i = 0; i < n; i = i + 1) r = r + 1.0;", 3.0, 4.0),
    ("default_while", "begin i = 0; while (i < 2) begin r = r + v; i = i + 1; end end", 6.0, 8.0),
    ("default_call", "r = twice_above(v);", 3.0, 8.0),
    ("default_case", "case (n) 3: r = 3.0; default: if (v > 3.5) r = 4.0; endcase", 3.0, 4.0),
    // no block is made in the default arm
    ("default_plain", "r = 3.0;", 3.0, 3.0),
];

/// (name, the case of the function count(x, m), count at x = m = 0, 1, 2, 3 and 4)
const COUNTS: [(&str, &str, [f64; 5]); 5] = [
    ("values", "case (m) 0: count = 1; 1, 2: count = 2; endcase", [1.0, 2.0, 2.0, 0.0, 0.0]),
    ("default", "case (m) 0: count = 1; default: count = 2; endcase", [1.0, 2.0, 2.0, 2.0, 2.0]),
    (
        "default_only",
        "case (m) default: if (x > 2.5) count = 3; else count = 1; endcase",
        [1.0, 1.0, 1.0, 3.0, 3.0],
    ),
    // the arm makes no block: the last jump of the case stands in the head of the loop
    ("default_only_plain", "case (m) default: count = m + 1; endcase", [1.0, 2.0, 3.0, 4.0, 5.0]),
    (
        "default_if",
        "case (m) 0: count = 1; default: if (x > 2.5) count = 3; else count = 2; endcase",
        [1.0, 2.0, 2.0, 3.0, 3.0],
    ),
];

/// (name, a loop that adds 1 to r as often as count(v, n) says)
const LOOPS: [(&str, &str); 2] = [
    ("while", "begin i = 0; while (i < count(v, n)) begin r = r + 1.0; i = i + 1; end end"),
    ("for", "for (i = 0; i < count(v, n); i = i + 1) r = r + 1.0;"),
];

/// (module, the case of the function pick(x, n), what a pass of the loop adds to w1,
/// pick at each of INSTANCES)
const PICKS: [(&str, &str, &str, [f64; 4]); 5] = [
    (
        "wonlyc",
        "case (n) default: if (x > 0.5) pick = 2; else pick = 1; endcase",
        "1.0",
        [2.0, 1.0, 2.0, 2.0],
    ),
    ("wplainc", "case (n) 0: pick = 1; default: pick = 2; endcase", "1.0", [1.0, 2.0, 2.0, 2.0]),
    ("wnonec", "case (n) 0: pick = 1; 1, 2: pick = 2; endcase", "1.0", [1.0, 2.0, 0.0, 2.0]),
    (
        "wholec",
        "case (n) 0: pick = 1; default: if (x > 0.5) pick = 2; else pick = 3; endcase",
        "1.0",
        [1.0, 3.0, 2.0, 2.0],
    ),
    // the body of the loop depends on the voltage, its condition does not
    (
        "wholev",
        "case (n) 0: pick = 1; default: if (x > 0.5) pick = 2; else pick = 3; endcase",
        "w0",
        [1.0, 3.0, 2.0, 2.0],
    ),
];

/// The parameters (p, k) of the modules of PICKS
const INSTANCES: [(f64, i32); 4] = [(1.0, 0), (0.25, 1), (2.5, 3), (0.75, 2)];

pub fn case_default_arm() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    let mut src = String::from("`include \"disciplines.vams\"\n");
    let mut modules = Vec::new();
    for (name, default_arm, at_three, at_four) in DEFAULT_ARMS {
        src.push_str(&format!(
            r#"module {name}(a, b);
    inout a, b;
    electrical a, b;
    real v, r;
    integer n, i;
    analog function real twice_above;
        input x;
        real x;
        begin
            twice_above = x;
            if (x > 3.5) twice_above = 2.0 * x;
        end
    endfunction
    analog begin
        v = V(a, b);
        n = v;
        r = 0.0;
        case (n)
            0: r = 1.0;
            1, 2: r = 2.0;
            default: {default_arm}
        endcase
        I(a, b) <+ r;
    end
endmodule
"#
        ));
        modules.push((name.to_owned(), [1.0, 2.0, 2.0, at_three, at_four]));
    }
    check_residuals("case_default_arm", &src, &modules)
}

pub fn case_in_loop_condition() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    let mut src = String::from("`include \"disciplines.vams\"\n");
    let mut modules = Vec::new();
    for (loop_name, loop_stmt) in LOOPS {
        for (count_name, count_case, counts) in COUNTS {
            let name = format!("{loop_name}_{count_name}");
            src.push_str(&format!(
                r#"module {name}(a, b);
    inout a, b;
    electrical a, b;
    real v, r;
    integer n, i;
    analog function integer count;
        input x, m;
        real x;
        integer m;
        begin
            count = 0;
            {count_case}
        end
    endfunction
    analog begin
        v = V(a, b);
        n = v;
        r = 0.0;
        {loop_stmt}
        I(a, b) <+ r;
    end
endmodule
"#
            ));
            modules.push((name, counts));
        }
    }
    check_residuals("case_in_loop_condition", &src, &modules)
}

/// The count of the loop is one of the parameters alone: pick(p, k), with V(a, b) = 1.
pub fn case_in_loop_of_parameters() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    let mut src = String::from("`include \"disciplines.vams\"\n");
    for (name, pick_case, pass, _) in PICKS {
        src.push_str(&format!(
            r#"module {name}(a, b);
    inout a, b;
    electrical a, b;
    parameter real p = 1.0;
    parameter integer k = 0;
    real w0, w1;
    integer i0;
    analog function integer pick;
        input x, n;
        real x;
        integer n;
        begin
            pick = 0;
            {pick_case}
        end
    endfunction
    analog begin
        w0 = 2.0 * V(a, b);
        w1 = 0.0;
        i0 = 0;
        while (i0 < pick(p, k)) begin
            w1 = w1 + {pass};
            i0 = i0 + 1;
        end
        I(a, b) <+ 1m * (w0 + w1);
    end
endmodule
"#
        ));
    }
    let tmp_dir = Utf8PathBuf::try_from(std::env::temp_dir())?;
    let mut differences: Vec<String> = Vec::new();
    for compact in [false, true] {
        let root_file = tmp_dir.join(format!("openvaf_case_in_loop_of_parameters_{compact}.va"));
        std::fs::write(&root_file, &src)?;
        let libs = compile_and_load_modules(&root_file, compact);
        assert_eq!(libs.len(), PICKS.len());
        for (name, _, pass, picks) in PICKS {
            let desc: &'static OsdiDescriptor = libs
                .iter()
                .find(|desc| unsafe { osdi_str(desc.name) } == name)
                .unwrap_or_else(|| panic!("module {name} was compiled"));
            // w0 is 2 at 1 V
            let per_pass = if pass == "w0" { 2.0 } else { 1.0 };
            for ((p, k), pick) in INSTANCES.into_iter().zip(picks) {
                let model = desc.new_model();
                model.set_real_param(desc.param_id("p"), p);
                model.set_int_param(desc.param_id("k"), k);
                model.process_params()?;
                let mut instance = model.new_instance();
                let mut sim = instance.mock_simulation(&model, desc.num_terminals, 300.0)?;
                sim.set_voltage("a", 1.0);
                sim.set_voltage("b", 0.0);
                instance.eval(&model, &mut sim, EvalFlags::ANALYSIS_DC);
                instance.load_dae(&model, &mut sim);
                let i = sim.read_residual("a").0;
                let expected = 1e-3 * (2.0 + per_pass * pick);
                if (i - expected).abs() > 1e-15 {
                    differences.push(format!(
                        "compact={compact} {name} p={p} k={k}: {i}, {expected} is right"
                    ));
                }
            }
        }
    }
    assert!(
        differences.is_empty(),
        "{} differences:\n{}",
        differences.len(),
        differences.join("\n")
    );
    Ok(())
}

/// Compiles `src` with and without -s and compares the residual at node a of each module
/// at V(a, b) = 0, 1, 2, 3 and 4 with the five values given for it.
fn check_residuals(test: &str, src: &str, modules: &[(String, [f64; 5])]) -> Result<()> {
    let tmp_dir = Utf8PathBuf::try_from(std::env::temp_dir())?;
    let mut differences: Vec<String> = Vec::new();
    for compact in [false, true] {
        let root_file = tmp_dir.join(format!("openvaf_{test}_compact_{compact}_test.va"));
        std::fs::write(&root_file, src)?;
        let libs = compile_and_load_modules(&root_file, compact);
        assert_eq!(libs.len(), modules.len());
        for (name, expected) in modules {
            let desc: &'static OsdiDescriptor = libs
                .iter()
                .find(|desc| unsafe { osdi_str(desc.name) } == name.as_str())
                .unwrap_or_else(|| panic!("module {name} was compiled"));
            for (v, expected) in expected.iter().enumerate() {
                let model = desc.new_model();
                model.process_params()?;
                let mut instance = model.new_instance();
                let mut sim = instance.mock_simulation(&model, desc.num_terminals, 300.0)?;
                sim.set_voltage("a", v as f64);
                sim.set_voltage("b", 0.0);
                instance.eval(&model, &mut sim, EvalFlags::ANALYSIS_DC);
                instance.load_dae(&model, &mut sim);
                let r = sim.read_residual("a").0;
                if (r - expected).abs() > 1e-12 {
                    differences
                        .push(format!("compact={compact} {name} v={v}: {r}, {expected} is right"));
                }
            }
        }
    }
    assert!(
        differences.is_empty(),
        "{} differences:\n{}",
        differences.len(),
        differences.join("\n")
    );
    Ok(())
}
