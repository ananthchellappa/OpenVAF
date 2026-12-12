//! A loop runs where its statements do.
//!
//! What does not depend on the operating point is computed once, when an instance is set
//! up, and its values are kept for the evaluations. A loop cannot be divided like that: its
//! counter has a value for each pass, and one kept value is the last of them. So a loop
//! with a statement that depends on the operating point runs in the evaluation as a whole.
//!
//! The compiler saw that where a value that the loop carries from pass to pass depended on
//! the operating point: a sum, a contribution. A loop whose statements only print such a
//! value, or test it, was left to the set-up, and the evaluation had the last value of its
//! condition, which is false: the statements were never run. [`prints`] counts the lines
//! of such loops.

use camino::Utf8PathBuf;
use mini_harness::Result;

use crate::compile_and_load_modules;
use crate::load::{osdi_str, record_log, take_log, EvalFlags, OsdiDescriptor};

const PRINTS: &str = r#"`include "disciplines.vams"
module loop_prints(a, b);
    inout a, b;
    electrical a, b;
    parameter integer n = 3;
    parameter integer sel = 0;
    integer i, j;
    real x, t, u;
    analog begin
        x = V(a, b);
        i = 0;
        u = 0;
        case (sel)
            // the print is the only statement of the loop that depends on the voltage
            0: for (i = 0; i < n; i = i + 1)
                   $strobe("p0 %d %g", i, x);
            // a value of the pass and the voltage that is only tested
            1: for (i = 0; i < n; i = i + 1) begin
                   t = x * i;
                   if (t > 0.5)
                       $strobe("p1 %d %g", i, t);
               end
            // in the inner one of two loops
            2: for (i = 0; i < n; i = i + 1)
                   for (j = 0; j <= i; j = j + 1)
                       $strobe("p2 %d %d %g", i, j, x);
            // a while loop and a repeat loop
            3: begin
                   while (i < n) begin
                       $strobe("p3 %d %g", i, x);
                       i = i + 1;
                   end
                   repeat (n)
                       $strobe("p3 r %g", x);
               end
            // control: the loop carries a value that depends on the voltage
            default: for (i = 0; i < n; i = i + 1) begin
                   $strobe("p4 %d %g", i, x);
                   u = u + x;
               end
        endcase
        I(a, b) <+ x + u;
    end
endmodule
"#;

fn module(libs: &'static [OsdiDescriptor], name: &str) -> &'static OsdiDescriptor {
    libs.iter()
        .find(|desc| unsafe { osdi_str(desc.name) } == name)
        .unwrap_or_else(|| panic!("module {name} was compiled"))
}

/// The lines that `loop_prints` prints in one evaluation. The values are chosen so that
/// `%g` prints them as Rust does.
fn prints_expected(sel: i32, n: i32, x: f64) -> Vec<String> {
    let mut lines = Vec::new();
    match sel {
        0 => lines.extend((0..n).map(|i| format!("p0 {i} {x}"))),
        1 => {
            for i in 0..n {
                let t = x * f64::from(i);
                if t > 0.5 {
                    lines.push(format!("p1 {i} {t}"));
                }
            }
        }
        2 => {
            for i in 0..n {
                lines.extend((0..=i).map(|j| format!("p2 {i} {j} {x}")));
            }
        }
        3 => {
            lines.extend((0..n).map(|i| format!("p3 {i} {x}")));
            lines.extend((0..n).map(|_| format!("p3 r {x}")));
        }
        _ => lines.extend((0..n).map(|i| format!("p4 {i} {x}"))),
    }
    lines
}

pub fn prints() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    for compact in [true, false] {
        let root_file = Utf8PathBuf::try_from(std::env::temp_dir())?
            .join(format!("openvaf_loops_prints_{compact}.va"));
        std::fs::write(&root_file, PRINTS)?;
        let libs = compile_and_load_modules(&root_file, compact);
        let desc = module(libs, "loop_prints");
        for sel in 0..=4 {
            for n in [0, 1, 2, 3, 10, 40, 1000] {
                // the inner loop makes n * (n + 1) / 2 passes
                if sel == 2 && n == 1000 {
                    continue;
                }
                for v in [1.0, 0.25, -2.0, 3.0] {
                    let model = desc.new_model();
                    model.set_int_param(desc.param_id("sel"), sel);
                    model.set_int_param(desc.param_id("n"), n);
                    model.process_params()?;
                    let mut instance = model.new_instance();
                    let mut sim = instance.mock_simulation(&model, desc.num_terminals, 300.0)?;
                    sim.set_voltage("a", v);
                    sim.set_voltage("b", 0.0);
                    // the lines of two evaluations: each of them prints
                    for pass in 0..2 {
                        record_log();
                        instance.eval(&model, &mut sim, EvalFlags::ANALYSIS_DC);
                        let log = take_log();
                        let lines: Vec<&str> = log
                            .iter()
                            .map(|msg| msg.msg.trim_end())
                            .filter(|msg| msg.starts_with(&format!("p{sel} ")))
                            .collect();
                        let expected = prints_expected(sel, n, v);
                        let at = format!("compact={compact} sel={sel} n={n} v={v} pass={pass}");
                        assert_eq!(lines.len(), expected.len(), "{at}: the number of lines");
                        assert!(lines.iter().eq(expected.iter()), "{at}: {lines:?}");
                    }
                }
            }
        }
    }
    Ok(())
}
