//! Output variables (Verilog-AMS 2023, 3.2.1).
//!
//! "The standard attributes for descriptions and units, described in 2.9.2, have a special
//! meaning for variables declared at module scope. Module scope variables with a description
//! or units attribute, or both, shall be known as output variables, and Verilog-AMS
//! simulators shall provide access to their values." "Units and descriptions specified for
//! block-level variables shall be ignored by the simulator, but can be used for documentation
//! purposes."
//!
//! So a variable of a named block is none of the output variables of the descriptor, whatever
//! its attributes are, and it is a variable like any other: the module with the attributes
//! and the module without them give the same values, with `-s` and without ([`blocks`]).

use camino::Utf8PathBuf;
use mini_harness::Result;

use crate::compile_and_load_modules;
use crate::load::{
    osdi_str, EvalFlags, OsdiDescriptor, PARA_KIND_MASK, PARA_KIND_OPVAR, PARA_TY_INT,
    PARA_TY_MASK, PARA_TY_REAL,
};

/// `ov` with attributes on the variables of its blocks, `ov_plain` without them
fn src() -> String {
    const MODULE: &str = r#"
module NAME(a, b);
    inout a, b;
    electrical a, b;
    (* desc = "of the module", units = "A" *) real y;
    (* units = "1" *) integer passes;
    real s;
    analog begin
        y = 2.0 * V(a, b);
        s = 0.0;
        begin : one
            ATTR_ONE real y;
            ATTR_ONLY real only_here;
            y = 3.0 * V(a, b);
            only_here = 5.0;
            s = s + y + only_here;
        end
        begin : two
            ATTR_TWO real y;
            y = 7.0 * V(a, b);
            begin : deep
                ATTR_DEEP integer n;
                n = 11;
                s = s + n;
            end
            s = s + y;
        end
        // what a variable keeps from one evaluation to the next
        begin : keeps
            ATTR_COUNT integer count;
            ATTR_PEAK real peak;
            count = count + 1;
            if (V(a, b) > peak)
                peak = V(a, b);
            passes = count;
            s = s + 100.0 * count + 1000.0 * peak;
        end
        I(a, b) <+ s + y;
    end
endmodule
"#;
    const ATTRS: [(&str, &str); 6] = [
        ("ATTR_ONE", r#"(* desc = "of block one", units = "V" *)"#),
        ("ATTR_ONLY", r#"(* units = "V" *)"#),
        ("ATTR_TWO", r#"(* desc = "of block two" *)"#),
        ("ATTR_DEEP", r#"(* desc = "of a block in a block" *)"#),
        ("ATTR_COUNT", r#"(* desc = "passes of this instance" *)"#),
        ("ATTR_PEAK", r#"(* desc = "largest voltage so far", units = "V" *)"#),
    ];
    let mut with = MODULE.replace("NAME", "ov");
    let mut without = MODULE.replace("NAME", "ov_plain");
    for (mark, attr) in ATTRS {
        with = with.replace(mark, attr);
        without = without.replace(mark, "");
    }
    format!("`include \"disciplines.vams\"\n{with}{without}")
}

fn module(libs: &'static [OsdiDescriptor], name: &str) -> &'static OsdiDescriptor {
    libs.iter()
        .find(|desc| unsafe { osdi_str(desc.name) } == name)
        .unwrap_or_else(|| panic!("module {name} was compiled"))
}

/// What one evaluation of a module gives: the current, the output variables `y` and `passes`
#[derive(Debug, Clone, Copy, PartialEq)]
struct Point {
    current: f64,
    y: f64,
    passes: i32,
}

/// Evaluates an instance of `desc` at each of `voltages` and accepts each of them
fn run(desc: &'static OsdiDescriptor, voltages: &[f64]) -> Result<Vec<Point>> {
    let model = desc.new_model();
    model.process_params()?;
    let mut instance = model.new_instance();
    let mut sim = instance.mock_simulation(&model, desc.num_terminals, 300.0)?;
    let instance = instance;
    let mut points = Vec::new();
    for (k, &v) in voltages.iter().enumerate() {
        sim.abstime = k as f64 * 1e-9;
        sim.dt = if k == 0 { 0.0 } else { 1e-9 };
        sim.clear();
        sim.set_voltage("a", v);
        sim.set_voltage("b", 0.0);
        let first = if k == 0 { EvalFlags::INITIAL_STEP } else { EvalFlags::empty() };
        let flags = first | EvalFlags::ANALYSIS_TRAN | EvalFlags::CALC_OP;
        // a point that the simulator does not accept, as an iteration has many
        instance.eval(&model, &mut sim, flags);
        sim.clear();
        instance.eval(&model, &mut sim, flags);
        instance.load_dae(&model, &mut sim);
        points.push(Point {
            current: sim.read_residual("a").0,
            y: instance.real_opvar(&model, desc.opvar_id("y")),
            passes: instance.int_opvar(&model, desc.opvar_id("passes")),
        });
        instance.accept(&model, sim.abstime, sim.dt);
    }
    Ok(points)
}

/// What the standard gives for `voltages`. With `-s` a variable keeps its value from the
/// last accepted evaluation; without it every evaluation starts from the initial values.
fn expected(voltages: &[f64], keeps: bool) -> Vec<Point> {
    let (mut count, mut peak) = (0, 0.0f64);
    let mut points = Vec::new();
    for &v in voltages {
        if !keeps {
            (count, peak) = (0, 0.0);
        }
        count += 1;
        if v > peak {
            peak = v;
        }
        let s = 3.0 * v + 5.0 + 11.0 + 7.0 * v + 100.0 * f64::from(count) + 1000.0 * peak;
        points.push(Point { current: s + 2.0 * v, y: 2.0 * v, passes: count });
    }
    points
}

pub fn blocks() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    let sweeps: [&[f64]; 4] = [
        &[1.0],
        &[0.5, 2.0, 1.0, -3.0, 2.0, 2.5],
        &[-1.0, -2.0, 0.0, 1e-3, 1e3, 1e-6],
        &[0.25; 40],
    ];
    for compact in [true, false] {
        let root_file = Utf8PathBuf::try_from(std::env::temp_dir())?
            .join(format!("openvaf_output_vars_blocks_{compact}.va"));
        std::fs::write(&root_file, src())?;
        let libs = compile_and_load_modules(&root_file, compact);

        for name in ["ov", "ov_plain"] {
            let desc = module(libs, name);
            // the output variables are those of the module, each once
            let opvars: Vec<_> = desc
                .opvars()
                .iter()
                .map(|opvar| unsafe {
                    (
                        osdi_str(*opvar.name),
                        osdi_str(opvar.description),
                        osdi_str(opvar.units),
                        opvar.flags & PARA_TY_MASK,
                        opvar.flags & PARA_KIND_MASK,
                    )
                })
                .collect();
            let expected_opvars = [
                ("y", "of the module", "A", PARA_TY_REAL, PARA_KIND_OPVAR),
                ("passes", "", "1", PARA_TY_INT, PARA_KIND_OPVAR),
            ];
            assert_eq!(opvars, expected_opvars, "compact={compact}: output variables of {name}");
        }

        for (n, voltages) in sweeps.iter().enumerate() {
            let with = run(module(libs, "ov"), voltages)?;
            let without = run(module(libs, "ov_plain"), voltages)?;
            // the attributes of the variables of a block change nothing
            assert_eq!(with, without, "compact={compact} sweep {n}: ov and ov_plain");
            let exp = expected(voltages, !compact);
            for (k, (point, exp)) in with.iter().zip(&exp).enumerate() {
                let close = (point.current - exp.current).abs() <= 1e-12 * exp.current.abs();
                assert!(
                    close && point.y == exp.y && point.passes == exp.passes,
                    "compact={compact} sweep {n} point {k}: {point:?} for {exp:?}"
                );
            }
        }
    }
    Ok(())
}
