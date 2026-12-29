use std::f64::consts;
use std::ffi::OsStr;
use std::path::Path;

use camino::{Utf8Path, Utf8PathBuf};
use expect_test::expect_file;
use float_cmp::assert_approx_eq;
use mini_harness::{harness, Result};
use openvaf::{CompilationDestination, CompilationTermination, LLVMCodeGenOptLevel};
use stdx::{ignore_dev_tests, openvaf_test_data, project_root};
use target::spec::Target;

use crate::load::{
    load_osdi_lib, osdi_str, record_log, take_log, EvalFlags, EvalRetFlags, OsdiDescriptor,
    OsdiInstance, LOG_LVL_WARN, MODULEFLAG_COMPACT, MODULEFLAG_FINAL_STEP, MODULEFLAG_HIDDEN_STATE,
    MODULEFLAG_INITIAL_STEP, MODULEFLAG_REACT_REF,
};
use crate::mock_sim::{MockSimulation, ALPHA};

mod arrays;
mod attr_instances;
mod based_numbers;
mod branch_direction;
mod conversions;
mod ddt;
mod ddx;
mod display;
mod escaped;
mod events;
mod expressions;
mod fatal_else;
mod fatal_paths;
mod file_tasks;
mod first_value;
mod flow_probe;
mod function_params;
mod functions;
mod genvar;
mod ground;
mod hier_paths;
mod initial_step;
mod instance_arrays;
mod instance_names;
mod instances;
mod jacobian_const;
mod jumps;
mod laplace;
mod load;
mod local_params;
mod locale;
mod loops;
mod lowering;
mod math;
mod mock_sim;
mod monitor;
mod nature_attrs;
mod natures;
mod nested_limit;
mod networks;
mod noise;
mod noise_table;
mod not_written;
mod output_vars;
mod param_dependence;
mod percent_m;
mod port_flow;
mod random;
mod react_ref;
mod real_fmt;
mod repeat;
mod root_name;
mod signal_flow;
mod siminit;
mod simparam;
mod simstr;
mod small_signal;
mod sscanf;
mod string_outputs;
mod strings;
mod switch;
mod swrite;
mod table_model;
mod tie_flow;
mod vector_branch;
mod zero_volt_loop;

fn absdelay_maxdelay_offset_test() -> Result<()> {
    const SRC: &str = r#"`include "constants.vams"
`include "disciplines.vams"

module absdelay_mix(A,B,C);
    inout A, B, C;
    electrical A,B,C;

    branch (A,B) br_a_b;
    branch (B,C) br_b_c;

    parameter real td = 1e-9 from [0:inf];
    parameter real tdmax = 2e-9 from [0:inf];

    analog begin
        I(br_a_b) <+ absdelay(V(br_a_b), td);
        I(br_b_c) <+ absdelay(V(br_b_c), td, tdmax);
    end
endmodule
"#;
    let root_file: Utf8PathBuf =
        Utf8PathBuf::try_from(std::env::temp_dir())?.join("openvaf_absdelay_maxdelay_test.va");
    std::fs::write(&root_file, SRC)?;
    let descr = compile_and_load(&root_file);
    println!("absdelay_count = {}", descr.absdelay_count);
    assert_eq!(descr.absdelay_count, 2);
    let slots =
        unsafe { std::slice::from_raw_parts(descr.absdelays, descr.absdelay_count as usize) };
    for (i, s) in slots.iter().enumerate() {
        println!(
            "slot {i}: y_node={} z_node={} td_offset={} maxdelay_offset={}",
            s.y_node, s.z_node, s.td_offset, s.maxdelay_offset
        );
    }
    let no_max = slots.iter().find(|s| s.maxdelay_offset == u32::MAX).unwrap();
    let has_max = slots.iter().find(|s| s.maxdelay_offset != u32::MAX).unwrap();
    assert_eq!(no_max.maxdelay_offset, u32::MAX, "2-arg slot must have maxdelay_offset == MAX");
    assert_ne!(has_max.maxdelay_offset, u32::MAX, "3-arg slot must have a real maxdelay_offset");
    assert_ne!(
        has_max.maxdelay_offset, has_max.td_offset,
        "maxdelay_offset must differ from td_offset"
    );
    Ok(())
}

fn compile_and_load(root_file: &Utf8Path) -> &'static OsdiDescriptor {
    let libs = compile_and_load_modules(root_file, true);
    assert_eq!(libs.len(), 1);
    &libs[0]
}

/// `compact` disables full Verilog-A (`-s`)
fn compile_and_load_modules(root_file: &Utf8Path, compact: bool) -> &'static [OsdiDescriptor] {
    compile_and_load_modules_with(&compile_opts(root_file, compact))
}

fn compile_and_load_modules_with(opts: &openvaf::Opts) -> &'static [OsdiDescriptor] {
    let res = openvaf::compile(opts).unwrap();
    let lib_file = match res {
        CompilationTermination::Compiled { lib_file } => lib_file,
        CompilationTermination::FatalDiagnostic => {
            panic!("openvaf: compilation of {} failed", opts.input);
        }
    };
    unsafe { load_osdi_lib(&lib_file).unwrap() }
}

/// Whether `root_file` compiles without errors (`compact` disables `-s`)
fn compiles(root_file: &Utf8Path, compact: bool) -> bool {
    let res = openvaf::compile(&compile_opts(root_file, compact)).unwrap();
    matches!(res, CompilationTermination::Compiled { .. })
}

/// What the compiler says when it refuses `root_file` before it reads the modules as one
/// (a port connection that cannot be made), `None` if it does not refuse it that way
fn refusal(root_file: &Utf8Path, compact: bool) -> Option<String> {
    openvaf::compile(&compile_opts(root_file, compact))
        .err()
        .filter(|err| err.downcast_ref::<openvaf::InstantiationError>().is_some())
        .map(|err| format!("{err:#}"))
}

/// What ONE compile of a file gave, for a helper that asks more than one thing of a row:
/// [`refusal`], [`compiles`] and [`compile_and_load_modules`] each compile the file for
/// themselves, so the three behind each other compile it three times. Each method here
/// gives what the function of its name gives, from the one compile of [`outcome`].
///
/// It lives as long as the call of the helper that made it and is not kept anywhere: a
/// test that compiles a file twice to hold the two libraries against each other still
/// compiles it twice.
struct Outcome {
    input: Utf8PathBuf,
    res: anyhow::Result<CompilationTermination>,
}

/// Compiles `root_file` once (`compact` disables `-s`)
fn outcome(root_file: &Utf8Path, compact: bool) -> Outcome {
    let opts = compile_opts(root_file, compact);
    let res = openvaf::compile(&opts);
    Outcome { input: opts.input, res }
}

impl Outcome {
    /// What [`refusal`] gives
    fn refusal(&self) -> Option<String> {
        self.res
            .as_ref()
            .err()
            .filter(|err| err.downcast_ref::<openvaf::InstantiationError>().is_some())
            .map(|err| format!("{err:#}"))
    }

    /// What [`compiles`] gives; it ends the test with the error of a compile that ends
    /// with one, as `compiles` does
    fn compiles(&self) -> bool {
        matches!(self.res.as_ref().unwrap(), CompilationTermination::Compiled { .. })
    }

    /// What [`compile_and_load_modules`] gives
    fn modules(&self) -> &'static [OsdiDescriptor] {
        match self.res.as_ref().unwrap() {
            CompilationTermination::Compiled { lib_file } => unsafe {
                load_osdi_lib(lib_file).unwrap()
            },
            CompilationTermination::FatalDiagnostic => {
                panic!("openvaf: compilation of {} failed", self.input);
            }
        }
    }
}

/// The library that [`compile_opts`] names for `root_file`
fn lib_file_of(root_file: &Utf8Path, compact: bool) -> Utf8PathBuf {
    // A library stays loaded until the test process exits, and Windows does not let the linker
    // overwrite a loaded library: the builds with and without -s go to different files.
    root_file.with_extension(if compact { "osdi" } else { "full.osdi" })
}

fn compile_opts(root_file: &Utf8Path, compact: bool) -> openvaf::Opts {
    let lib_file = lib_file_of(root_file, compact);
    openvaf::Opts {
        defines: Vec::new(),
        codegen_opts: Vec::new(),
        lints: Vec::new(),
        input: root_file.to_path_buf(),
        output: CompilationDestination::Path { lib_file },
        include: Vec::new(),
        opt_lvl: LLVMCodeGenOptLevel::LLVMCodeGenLevelAggressive,
        target: Target::host_target().expect(
            "Failed to determine host target. This architecture may not be supported by OpenVAF. \
             Supported targets include: x86_64-unknown-linux, aarch64-unknown-linux, riscv64-unknown-linux, etc."
        ),
        target_cpu: "native".to_owned(),
        dry_run: false,
        dump_mir: false,
        dump_unopt_mir: false,
        dump_ir: false,
        dump_unopt_ir: false,
        compact,
        dump_hs: false,
        ieee1364: false,
    }
}

// fn integration_test(dir: &str) -> Result {
//     let path: Utf8PathBuf = project_root().join("integration_tests").try_into().unwrap();
//     let name = dir.to_lowercase();
//     let main_file = path.join(dir).join(format!("{name}.va"));
//     let device = compile_and_load(&main_file);

//     Ok(())
// }

fn integration_test(dir: &Path) -> Result {
    let name = dir.file_name().unwrap().to_str().unwrap().to_lowercase();
    let main_file = dir.join(format!("{name}.va"));
    test_descriptor(&main_file)?;
    Ok(())
}

/// Test a single Verilog-A file directly (for VACASK models)
/// Uses "vacask_" prefix for snapshot names to avoid conflicts with OpenVAF models
fn vacask_test(file: &Path) -> Result {
    test_descriptor_with_prefix(file, "vacask_")?;
    Ok(())
}

/// Test a single Verilog-A file with SPICE naming prefix
fn vacask_spice_test(file: &Path) -> Result {
    test_descriptor_with_prefix(file, "vacask_spice_")?;
    Ok(())
}

/// Test a single Verilog-A file with simplified SPICE naming prefix
fn vacask_spice_sn_test(file: &Path) -> Result {
    test_descriptor_with_prefix(file, "vacask_spice_sn_")?;
    Ok(())
}

/// Filter to only include .va files
fn is_va_file(path: &Path) -> bool {
    path.extension() == Some(OsStr::new("va"))
}

/// Get path to VACASK devices directory
fn vacask_devices() -> std::path::PathBuf {
    project_root().join("external/vacask/devices")
}

fn test_descriptor(main_file: &Path) -> Result<&'static OsdiDescriptor> {
    test_descriptor_with_prefix(main_file, "")
}

fn test_descriptor_with_prefix(main_file: &Path, prefix: &str) -> Result<&'static OsdiDescriptor> {
    let main_file: &Utf8Path = main_file.try_into().unwrap();
    let name = main_file.file_stem().unwrap();
    let desc = compile_and_load(main_file);
    let expect = format!("{desc:?}");
    let test_dir = openvaf_test_data("osdi");
    expect_file![test_dir.join(format!("{prefix}{name}.snap"))].assert_eq(&expect);
    let default_model = desc.new_model();
    default_model.process_params()?;
    let mut instance = default_model.new_instance();
    instance.process_params(&default_model, desc.num_terminals, 300.0)?;
    Ok(desc)
}

macro_rules! assert_approx_eq {
    ($val: expr, $resist: expr, $react: expr) => {
        let (resist, react) = $val;
        let resist_ref: f64 = $resist;
        if (resist - resist_ref).abs() / resist.min(resist_ref) >= 0.01 {
            float_cmp::assert_approx_eq!(f64, resist, resist_ref, epsilon = 1e-10)
        }
        let react_ref: f64 = $react;
        if (react - react_ref).abs() / react.min(react_ref) >= 0.01 {
            float_cmp::assert_approx_eq!(f64, react, react_ref, epsilon = 1e-10)
        }
    };
}

fn test_limit() -> Result<()> {
    // skipping in CI for now as we don't have a toolchain there
    // currently
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    const KB: f64 = 1.3806488e-23;
    const Q: f64 = 1.602176565e-19;
    const VT: f64 = KB * 300.0 / Q;
    const IS: f64 = 1e-12;
    const CJ0: f64 = 10e-9;
    let vcrit = VT * f64::ln(VT / (consts::SQRT_2 * IS));
    let check_dae_equations = |sim: &MockSimulation, vd_lim, vd| {
        let id = |vd| IS * (f64::exp(vd / VT) - 1.0);
        let id_vd = |vd| IS / VT * f64::exp(vd / VT);
        let cj = |vd| CJ0 * vd;
        assert_approx_eq!(sim.read_jacobian("A", "A"), id_vd(vd_lim), CJ0);
        assert_approx_eq!(sim.read_jacobian("C", "C"), id_vd(vd_lim), CJ0);
        assert_approx_eq!(sim.read_jacobian("A", "C"), -id_vd(vd_lim), -CJ0);
        assert_approx_eq!(sim.read_jacobian("C", "A"), -id_vd(vd_lim), -CJ0);
        assert_approx_eq!(
            sim.read_residual("A"),
            id(vd_lim) - id_vd(vd_lim) * (vd_lim - vd),
            cj(vd_lim) - CJ0 * (vd_lim - vd)
        );
        assert_approx_eq!(
            sim.read_residual("C"),
            id_vd(vd_lim) * (vd_lim - vd) - id(vd_lim),
            CJ0 * (vd_lim - vd) - cj(vd_lim)
        );
    };

    let check_spice_equations = |sim: &MockSimulation, vd_lim, vd| {
        let id = |vd| IS * (f64::exp(vd / VT) - 1.0);
        let id_vd = |vd| IS / VT * f64::exp(vd / VT);
        let cj = |vd| CJ0 * vd;
        assert_approx_eq!(
            sim.read_residual("A"),
            id_vd(vd_lim) * vd_lim - id(vd_lim) + ALPHA * (CJ0 * vd_lim - cj(vd_lim)),
            0.0
        );
        assert_approx_eq!(
            sim.read_residual("C"),
            id_vd(vd_lim) * (vd_lim - vd) - id(vd_lim),
            CJ0 * (vd_lim - vd) - cj(vd_lim)
        );
        assert_approx_eq!(sim.read_jacobian("A", "A"), id_vd(vd_lim) + ALPHA * CJ0, 0.0);
        assert_approx_eq!(sim.read_jacobian("C", "C"), id_vd(vd_lim) + ALPHA * CJ0, 0.0);
        assert_approx_eq!(sim.read_jacobian("A", "C"), -id_vd(vd_lim) - ALPHA * CJ0, 0.0);
        assert_approx_eq!(sim.read_jacobian("C", "A"), -id_vd(vd_lim) - ALPHA * CJ0, 0.0);
    };

    // compile model and setup simulation
    let desc = test_descriptor(&openvaf_test_data("osdi").join("diode_lim.va"))?;
    let model = desc.new_model();
    model.set_real_param(1, IS);
    model.set_real_param(5, CJ0);
    model.process_params()?;
    let mut instance = model.new_instance();
    let mut sim = instance.mock_simulation(&model, desc.num_terminals, 300.0)?;

    instance.eval(&model, &mut sim, EvalFlags::INIT_LIM | EvalFlags::ENABLE_LIM);
    instance.load_dae(&model, &mut sim);
    check_dae_equations(&sim, vcrit, 0.0);
    sim.clear();
    instance.load_spice(&model, &mut sim);
    check_spice_equations(&sim, vcrit, 0.0);

    sim.next_iter();
    sim.set_voltage("A", 2.0 * vcrit);
    instance.eval(&model, &mut sim, EvalFlags::ENABLE_LIM);
    instance.load_dae(&model, &mut sim);
    check_dae_equations(&sim, 1.5 * vcrit, 2.0 * vcrit);
    sim.clear();
    instance.load_spice(&model, &mut sim);
    check_spice_equations(&sim, 1.5 * vcrit, 2.0 * vcrit);
    Ok(())
}

macro_rules! assert_approx_eq {
    ($val: expr, $expect: expr) => {
        let resist = $val;
        let resist_ref: f64 = $expect;
        if (resist - resist_ref).abs() / resist.min(resist_ref) >= 0.01 {
            float_cmp::assert_approx_eq!(f64, resist, resist_ref, epsilon = 1e-10)
        }
    };
}

fn test_noise() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    // skipping in CI for now as we don't have a toolchain there
    // currently
    const MFACTOR: f64 = 2.0;
    const PWR: f64 = 3.0;
    const EXP: f64 = 7.0;
    const V_AC: f64 = 13.0;

    // compile model and setup simulation
    let desc = test_descriptor(&openvaf_test_data("osdi").join("noise.va"))?;
    let model = desc.new_model();
    model.set_real_param(0, MFACTOR);
    model.set_real_param(1, PWR);
    model.set_real_param(2, EXP);
    model.process_params()?;
    let mut instance = model.new_instance();
    let mut sim = instance.mock_simulation(&model, desc.num_terminals, 300.0)?;

    sim.set_voltage("a", V_AC);
    instance.eval(&model, &mut sim, EvalFlags::empty());
    for freq in 1..10 {
        let freq = freq as f64;
        instance.load_noise(&model, &mut sim, freq);
        let white_noise1 = MFACTOR * PWR * V_AC;
        let white_noise2 = MFACTOR * PWR * PWR * V_AC;
        let flickr_noise1 = MFACTOR * V_AC * PWR * PWR / (freq.powf(EXP));
        let flickr_noise2 = MFACTOR * PWR * PWR / (freq.powf(EXP * V_AC));
        assert_approx_eq!(sim.read_noise(0), white_noise1);
        assert_approx_eq!(sim.read_noise(1), white_noise2);
        assert_approx_eq!(sim.read_noise(2), flickr_noise1);
        assert_approx_eq!(sim.read_noise(3), flickr_noise2);
    }
    Ok(())
}

// Enhancement-2: indirect branch assignment `V(out) : V(pin,nin) == 0` (ideal op-amp).
// The implicit equation must be `V(pin,nin) = 0`, independent of V(out), and V(out) must
// follow the implicit unknown through the voltage branch.
fn indirect_opamp_test() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    const SRC: &str = r#"`include "disciplines.vams"
module indirect_opamp(out, pin, nin);
    inout out, pin, nin;
    electrical out, pin, nin;
    analog
        V(out) : V(pin,nin) == 0;
endmodule
"#;
    let root_file: Utf8PathBuf =
        Utf8PathBuf::try_from(std::env::temp_dir())?.join("openvaf_indirect_opamp_test.va");
    std::fs::write(&root_file, SRC)?;
    let desc = compile_and_load(&root_file);
    let model = desc.new_model();
    model.process_params()?;
    let mut instance = model.new_instance();
    let mut sim = instance.mock_simulation(&model, desc.num_terminals, 300.0)?;
    const V_OUT: f64 = 0.7;
    const V_PIN: f64 = 1.3;
    const V_NIN: f64 = 0.2;
    const I_OUT: f64 = 2e-3;
    const V_IMPLICIT: f64 = 0.5;
    sim.set_voltage("out", V_OUT);
    sim.set_voltage("pin", V_PIN);
    sim.set_voltage("nin", V_NIN);
    sim.set_voltage("flow(out)", I_OUT);
    sim.set_voltage("implicit_equation_0", V_IMPLICIT);
    instance.eval(&model, &mut sim, EvalFlags::empty());
    instance.load_dae(&model, &mut sim);

    // KCL at out: the branch current flows out of the node
    assert_eq!(sim.read_residual("out"), (I_OUT, 0.0));
    assert_eq!(sim.read_residual("pin"), (0.0, 0.0));
    assert_eq!(sim.read_residual("nin"), (0.0, 0.0));
    // branch equation: V(out) follows the implicit unknown
    assert_approx_eq!(sim.read_residual("flow(out)").0, V_IMPLICIT - V_OUT);
    // implicit equation: V(pin,nin) - 0, independent of V(out)
    assert_approx_eq!(sim.read_residual("implicit_equation_0").0, V_PIN - V_NIN);

    assert_eq!(sim.read_jacobian("out", "flow(out)"), (1.0, 0.0));
    assert_eq!(sim.read_jacobian("flow(out)", "out"), (-1.0, 0.0));
    assert_eq!(sim.read_jacobian("flow(out)", "implicit_equation_0"), (1.0, 0.0));
    assert_eq!(sim.read_jacobian("implicit_equation_0", "pin"), (1.0, 0.0));
    assert_eq!(sim.read_jacobian("implicit_equation_0", "nin"), (-1.0, 0.0));
    // exactly the five entries above (index 0 is the ground placeholder)
    assert_eq!(sim.jacobian_info.len(), 6);
    Ok(())
}

// With full Verilog-A (`-s`) `@(initial_step)` / `@(final_step)` run their body only when the
// INITIAL_STEP / FINAL_STEP eval flag is set, and with a phase list only when one of the phases
// is the current analysis. With compact-model Verilog-A (no `-s`) the bodies run in every
// evaluation.
fn step_events_test() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    const SRC: &str = r#"`include "disciplines.vams"
module step_events(a, b, c, e, f, d);
    inout a, b, c, e, f, d;
    electrical a, b, c, e, f, d;
    real x_any, x_ph, x_keep, x_hold, x_fin;
    analog begin
        x_any = 1.0;
        x_ph = 1.0;
        x_fin = 1.0;
        @(initial_step)
            x_any = 2.0;
        @(initial_step("dc", "tran"))
            x_ph = 3.0;
        // a value of the set-up with -s: nothing else assigns it and it depends on
        // nothing that an evaluation changes (tests/initial_step)
        @(initial_step)
            x_keep = 5.0;
        // hidden state with -s: set only in the initial step
        @(initial_step)
            x_hold = 5.0 + $abstime;
        @(final_step("tran"))
            x_fin = 7.0;
        I(a, d) <+ x_any * V(a, d);
        I(b, d) <+ x_ph * V(b, d);
        I(c, d) <+ x_keep * V(c, d);
        I(f, d) <+ x_hold * V(f, d);
        I(e, d) <+ x_fin * V(e, d);
    end
endmodule
"#;
    // (flags, expected x_any, expected x_ph, expected x_fin)
    let cases = [
        (EvalFlags::empty(), 1.0, 1.0, 1.0),
        (EvalFlags::ANALYSIS_TRAN, 1.0, 1.0, 1.0),
        (EvalFlags::INITIAL_STEP, 2.0, 1.0, 1.0),
        (EvalFlags::INITIAL_STEP | EvalFlags::ANALYSIS_DC, 2.0, 3.0, 1.0),
        (EvalFlags::INITIAL_STEP | EvalFlags::ANALYSIS_TRAN, 2.0, 3.0, 1.0),
        (EvalFlags::INITIAL_STEP | EvalFlags::ANALYSIS_NOISE, 2.0, 1.0, 1.0),
        (EvalFlags::FINAL_STEP, 1.0, 1.0, 1.0),
        (EvalFlags::FINAL_STEP | EvalFlags::ANALYSIS_DC, 1.0, 1.0, 1.0),
        (EvalFlags::FINAL_STEP | EvalFlags::ANALYSIS_TRAN, 1.0, 1.0, 7.0),
    ];
    let tmp_dir = Utf8PathBuf::try_from(std::env::temp_dir())?;

    for compact in [false, true] {
        let root_file = tmp_dir.join(format!("openvaf_step_events_compact_{compact}_test.va"));
        std::fs::write(&root_file, SRC)?;
        let libs = compile_and_load_modules(&root_file, compact);
        assert_eq!(libs.len(), 1);
        let desc = &libs[0];
        // set regardless of -s: without it the simulator may still signal the steps
        let step_flags = MODULEFLAG_INITIAL_STEP | MODULEFLAG_FINAL_STEP;
        assert_eq!(desc.module_flags & step_flags, step_flags, "compact={compact}");
        let compact_flag = if compact { MODULEFLAG_COMPACT } else { 0 };
        assert_eq!(desc.module_flags & MODULEFLAG_COMPACT, compact_flag, "compact={compact}");
        let model = desc.new_model();
        model.process_params()?;
        let mut instance = model.new_instance();
        let mut sim = instance.mock_simulation(&model, desc.num_terminals, 300.0)?;
        let mut eval = |flags: EvalFlags| {
            sim.clear();
            instance.eval(&model, &mut sim, flags);
            instance.load_dae(&model, &mut sim);
            ["a", "b", "c", "f", "e"].map(|node| sim.read_jacobian(node, node))
        };

        if !compact {
            // the accepted state starts at the initializer (0) and is never accepted here
            for (flags, x_any, x_ph, x_fin) in cases {
                let x_hold = if flags.contains(EvalFlags::INITIAL_STEP) { 5.0 } else { 0.0 };
                let expected = [(x_any, 0.0), (x_ph, 0.0), (5.0, 0.0), (x_hold, 0.0), (x_fin, 0.0)];
                assert_eq!(eval(flags), expected, "-s, {flags:?}");
            }
            // the value set in the initial step persists once it is accepted
            eval(EvalFlags::INITIAL_STEP);
            instance.accept(&model, 0.0, 0.0);
            assert_eq!(eval(EvalFlags::ANALYSIS_TRAN)[3], (5.0, 0.0), "-s, x_hold accepted");
        } else {
            for (flags, ..) in cases {
                let expected = [(2.0, 0.0), (3.0, 0.0), (5.0, 0.0), (5.0, 0.0), (7.0, 0.0)];
                assert_eq!(eval(flags), expected, "no -s, {flags:?}");
            }
        }
    }
    Ok(())
}

// With full Verilog-A (`-s`) the output of each slew() call site is hidden state. If dt != 0
// and $abstime != 0 its change from the accepted output is limited to [neg_rate*dt,
// pos_rate*dt] and its derivative is zero while limited. Otherwise it follows the input.
fn slew_test() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    const SRC: &str = r#"`include "disciplines.vams"
module slew_test(a, b);
    inout a, b;
    electrical a, b;
    analog begin
        I(a) <+ slew(V(a), 1e3);
        I(b) <+ slew(V(b), 1e3, -2e3);
    end
endmodule
"#;
    let tmp_dir = Utf8PathBuf::try_from(std::env::temp_dir())?;
    let root_file = tmp_dir.join("openvaf_slew_test.va");
    std::fs::write(&root_file, SRC)?;
    let libs = compile_and_load_modules(&root_file, false);
    assert_eq!(libs.len(), 1);
    let desc = &libs[0];
    let model = desc.new_model();
    model.process_params()?;
    let mut instance = model.new_instance();
    let mut sim = instance.mock_simulation(&model, desc.num_terminals, 300.0)?;

    // (abstime, dt, V(a) = V(b), expected I(a), dI(a)/dV(a), expected I(b), dI(b)/dV(b))
    let steps = [
        // operating point: follows the input
        (0.0, 0.0, 1.0, 1.0, 1.0, 1.0, 1.0),
        // rising by at most 1e3 * 1e-4 = 0.1
        (1e-4, 1e-4, 2.0, 1.1, 0.0, 1.1, 0.0),
        (2e-4, 1e-4, 2.0, 1.2, 0.0, 1.2, 0.0),
        // within the limits: follows the input
        (3e-4, 1e-4, 1.25, 1.25, 1.0, 1.25, 1.0),
        // falling by at most 1e3 * 1e-4 = 0.1 (a) and 2e3 * 1e-4 = 0.2 (b)
        (4e-4, 1e-4, 0.0, 1.15, 0.0, 1.05, 0.0),
    ];
    for (abstime, dt, v, ia, ga, ib, gb) in steps {
        sim.abstime = abstime;
        sim.dt = dt;
        sim.set_voltage("a", v);
        sim.set_voltage("b", v);
        sim.clear();
        instance.eval(&model, &mut sim, EvalFlags::ANALYSIS_TRAN);
        instance.load_dae(&model, &mut sim);
        assert_approx_eq!(sim.read_residual("a").0, ia);
        assert_approx_eq!(sim.read_residual("b").0, ib);
        assert_eq!(sim.read_jacobian("a", "a").0, ga, "t={abstime}");
        assert_eq!(sim.read_jacobian("b", "b").0, gb, "t={abstime}");
        instance.accept(&model, abstime, dt);
    }
    Ok(())
}

// With full Verilog-A (`-s`) each last_crossing() call site keeps the times of the last
// rising/falling crossings (-1 if none) as hidden state. A crossing is detected if dt > 0 and
// the input changed its sign since the last accepted point (a zero has the sign of the last
// nonzero value). Its time is interpolated linearly.
fn last_crossing_test() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    const SRC: &str = r#"`include "disciplines.vams"
module last_crossing_test(a, r, f);
    inout a, r, f;
    electrical a, r, f;
    analog begin
        I(a) <+ last_crossing(V(a));
        I(r) <+ last_crossing(V(r), 1);
        I(f) <+ last_crossing(V(f), -1);
    end
endmodule
"#;
    let tmp_dir = Utf8PathBuf::try_from(std::env::temp_dir())?;
    let root_file = tmp_dir.join("openvaf_last_crossing_test.va");
    std::fs::write(&root_file, SRC)?;
    let libs = compile_and_load_modules(&root_file, false);
    assert_eq!(libs.len(), 1);
    let desc = &libs[0];
    let model = desc.new_model();
    model.process_params()?;
    let mut instance = model.new_instance();
    let mut sim = instance.mock_simulation(&model, desc.num_terminals, 300.0)?;

    // (abstime, dt, input, expected any, rising, falling crossing time)
    let steps = [
        // operating point: no crossings
        (0.0, 0.0, -1.0, -1.0, -1.0, -1.0),
        // rising from -1 to 1, crossing halfway
        (1e-4, 1e-4, 1.0, 0.5e-4, 0.5e-4, -1.0),
        // zero is not a crossing
        (2e-4, 1e-4, 0.0, 0.5e-4, 0.5e-4, -1.0),
        // falling from zero (last nonzero value positive), crossing at the last point
        (3e-4, 1e-4, -3.0, 2e-4, 0.5e-4, 2e-4),
        (4e-4, 1e-4, -1.0, 2e-4, 0.5e-4, 2e-4),
    ];
    for (abstime, dt, v, any, rising, falling) in steps {
        sim.abstime = abstime;
        sim.dt = dt;
        sim.set_voltage("a", v);
        sim.set_voltage("r", v);
        sim.set_voltage("f", v);
        sim.clear();
        instance.eval(&model, &mut sim, EvalFlags::ANALYSIS_TRAN);
        instance.load_dae(&model, &mut sim);
        assert_approx_eq!(sim.read_residual("a").0, any);
        assert_approx_eq!(sim.read_residual("r").0, rising);
        assert_approx_eq!(sim.read_residual("f").0, falling);
        instance.accept(&model, abstime, dt);
    }
    Ok(())
}

// With full Verilog-A (`-s`) the input of each transition() call site is hidden state. Eval
// stores $abstime + td, tr, tf, and time_tol for the simulator. If dt > 0 the output is read
// from the slot written by the simulator (derivative zero), otherwise it is the input. Accept
// clears tbegin (-1) if dt == 0 or the input did not change.
fn transition_test() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    const SRC: &str = r#"`include "disciplines.vams"
module transition_test(a, b, c, d);
    inout a, b, c, d;
    electrical a, b, c, d;
    parameter real td = 1e-6;
    parameter real tneg = -1e-6;
    analog begin
        I(a) <+ transition(V(a), td, 2e-6, 3e-6, 1e-9);
        // tf defaults to tr
        I(b) <+ transition(V(b), 0, 4e-6);
        I(c) <+ transition(V(c));
        // negative arguments are clamped to 0
        I(d) <+ transition(V(d), tneg, -2e-6, 2 * tneg, -1e-9);
    end
endmodule
"#;
    let tmp_dir = Utf8PathBuf::try_from(std::env::temp_dir())?;
    let root_file = tmp_dir.join("openvaf_transition_test.va");
    std::fs::write(&root_file, SRC)?;
    let libs = compile_and_load_modules(&root_file, false);
    assert_eq!(libs.len(), 1);
    let desc = &libs[0];
    assert_eq!(desc.transitions().len(), 4);
    let model = desc.new_model();
    model.process_params()?;
    let mut instance = model.new_instance();
    let mut sim = instance.mock_simulation(&model, desc.num_terminals, 300.0)?;
    let nodes = ["a", "b", "c", "d"];
    // (tbegin, tr, tf, time_tol) of every call site
    let slots = |instance: &OsdiInstance| {
        desc.transitions()
            .iter()
            .map(|t| {
                [t.tbegin_offset, t.tr_offset, t.tf_offset, t.time_tol_offset]
                    .map(|off| instance.read_f64(off))
            })
            .collect::<Vec<_>>()
    };
    let accepted = |instance: &OsdiInstance| -> Vec<f64> {
        desc.transitions().iter().map(|t| instance.read_f64(t.input_accepted_offset)).collect()
    };
    let pending = |instance: &OsdiInstance| -> Vec<f64> {
        desc.transitions().iter().map(|t| instance.read_f64(t.input_pending_offset)).collect()
    };

    // initialized by setup_instance: no transition posted
    assert_eq!(slots(&instance), vec![[-1.0, 0.0, 0.0, 0.0]; 4]);
    assert_eq!(accepted(&instance), vec![0.0; 4]);

    // (abstime, dt, input, output slots, expected output, derivative, tbegin after accept)
    let steps = [
        // operating point: follows the input, tbegin is cleared
        (0.0, 0.0, 1.0, [9.0; 4], [1.0; 4], 1.0, [-1.0; 4]),
        // input changed: output from the simulator, the transition stays posted
        (
            1e-6,
            1e-6,
            2.0,
            [1.25, 1.5, 1.75, 1.875],
            [1.25, 1.5, 1.75, 1.875],
            0.0,
            [2e-6, 1e-6, 1e-6, 1e-6],
        ),
        // input unchanged: tbegin is cleared
        (2e-6, 1e-6, 2.0, [1.5, 2.0, 2.0, 2.0], [1.5, 2.0, 2.0, 2.0], 0.0, [-1.0; 4]),
    ];
    for (abstime, dt, v, outputs, expected, deriv, tbegin) in steps {
        sim.abstime = abstime;
        sim.dt = dt;
        for (i, node) in nodes.iter().enumerate() {
            sim.set_voltage(node, v);
            instance.set_transition_output(i, outputs[i]);
        }
        sim.clear();
        instance.eval(&model, &mut sim, EvalFlags::ANALYSIS_TRAN);
        instance.load_dae(&model, &mut sim);
        for (i, node) in nodes.iter().enumerate() {
            assert_approx_eq!(sim.read_residual(node).0, expected[i]);
            assert_eq!(sim.read_jacobian(node, node).0, deriv, "t={abstime} {node}");
        }
        let expected_slots = vec![
            [abstime + 1e-6, 2e-6, 3e-6, 1e-9],
            [abstime, 4e-6, 4e-6, 0.0],
            [abstime, 0.0, 0.0, 0.0],
            [abstime, 0.0, 0.0, 0.0],
        ];
        assert_eq!(slots(&instance), expected_slots, "t={abstime} before accept");
        assert_eq!(pending(&instance), vec![v; 4], "t={abstime} before accept");
        instance.accept(&model, abstime, dt);
        let after: Vec<f64> = slots(&instance).iter().map(|s| s[0]).collect();
        assert_eq!(after, tbegin, "t={abstime} after accept");
        assert_eq!(accepted(&instance), vec![v; 4], "t={abstime}");
    }

    // without -s transition() is a passthrough (a new file, the library is loaded only once)
    let root_file = tmp_dir.join("openvaf_transition_compact_test.va");
    std::fs::write(&root_file, SRC)?;
    let libs = compile_and_load_modules(&root_file, true);
    let desc = &libs[0];
    assert!(desc.transitions().is_empty());
    let model = desc.new_model();
    model.process_params()?;
    let mut instance = model.new_instance();
    let mut sim = instance.mock_simulation(&model, desc.num_terminals, 300.0)?;
    sim.abstime = 1e-6;
    sim.dt = 1e-6;
    for node in nodes {
        sim.set_voltage(node, 2.0);
    }
    instance.eval(&model, &mut sim, EvalFlags::ANALYSIS_TRAN);
    instance.load_dae(&model, &mut sim);
    for node in nodes {
        assert_eq!(sim.read_residual(node).0, 2.0, "no -s, {node}");
        assert_eq!(sim.read_jacobian(node, node).0, 1.0, "no -s, {node}");
    }
    Ok(())
}

// "If neither rise_time nor fall_time are specified or are equal to zero (0.0), the rise and
// fall time default to the value defined by `default_transition." (Verilog-AMS 2023, 4.5.8)
// "For all transition filters which follow this directive and do not have rise time and fall
// time arguments specified, transition_time is used as the default rise and fall time values.
// If another `default_transition directive is encountered in the subsequent source
// description, the transition filters following the newly encountered directive derive their
// default rise and fall times from the transition time value of the newly encountered
// directive." "If a `default_transition directive is not used in the description,
// transition_time is controlled by the simulator." (10.3)
fn default_transition_test() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    const SRC: &str = r#"`include "disciplines.vams"
module dt_none(a);
    inout a;
    electrical a;
    analog I(a) <+ transition(V(a));
endmodule

`default_transition 10n
module dt_first(a, b, c, d, e, f);
    inout a, b, c, d, e, f;
    electrical a, b, c, d, e, f;
    parameter real zero = 0.0;
    parameter real tneg = -1e-6;
    parameter real tr = 0.0;
    analog begin
        I(a) <+ transition(V(a));
        I(b) <+ transition(V(b), 1u);
        // a rise time that is given is that of both
        I(c) <+ transition(V(c), 0, 4n);
        // both are zero
        I(d) <+ transition(V(d), 0, zero, zero);
        // a negative rise time is zero, the fall time is not: as they are written
        I(e) <+ transition(V(e), 0, tneg, 5n);
        // what a parameter decides
        I(f) <+ transition(V(f), 0, tr);
    end
endmodule

// the same module without the directive: every time is written
module dt_written(a, b, c, d, e, f);
    inout a, b, c, d, e, f;
    electrical a, b, c, d, e, f;
    parameter real tneg = -1e-6;
    parameter real tr = 0.0;
    analog begin
        I(a) <+ transition(V(a), 0, 10n, 10n);
        I(b) <+ transition(V(b), 1u, 10n);
        I(c) <+ transition(V(c), 0, 4n);
        I(d) <+ transition(V(d), 0, 10n, 10n);
        I(e) <+ transition(V(e), 0, tneg, 5n);
        I(f) <+ transition(V(f), 0, tr > 0 ? tr : 10n);
    end
endmodule

`define HALF 1.5e-9
`default_transition 2 * `HALF
module dt_second(a);
    inout a;
    electrical a;
    analog I(a) <+ transition(V(a));
endmodule

`default_transition 0
module dt_zero(a);
    inout a;
    electrical a;
    analog I(a) <+ transition(V(a));
endmodule
"#;
    let tmp_dir = Utf8PathBuf::try_from(std::env::temp_dir())?;
    let root_file = tmp_dir.join("openvaf_default_transition_test.va");
    std::fs::write(&root_file, SRC)?;
    let libs = compile_and_load_modules(&root_file, false);
    assert_eq!(libs.len(), 5);
    // (tbegin, tr, tf) of every transition() of a module, after one evaluation at 1 us
    let times = |name: &str, tr: Option<f64>| -> Result<Vec<[f64; 3]>> {
        let desc = libs
            .iter()
            .find(|desc| unsafe { osdi_str(desc.name) } == name)
            .unwrap_or_else(|| panic!("module {name} was compiled"));
        let model = desc.new_model();
        if let Some(tr) = tr {
            model.set_real_param(desc.param_id("tr"), tr);
        }
        model.process_params()?;
        let mut instance = model.new_instance();
        let mut sim = instance.mock_simulation(&model, desc.num_terminals, 300.0)?;
        sim.abstime = 1e-6;
        sim.dt = 1e-6;
        instance.eval(&model, &mut sim, EvalFlags::ANALYSIS_TRAN);
        Ok(desc
            .transitions()
            .iter()
            .map(|t| [t.tbegin_offset, t.tr_offset, t.tf_offset].map(|off| instance.read_f64(off)))
            .collect())
    };

    // no directive in front of the module: the simulator decides
    assert_eq!(times("dt_none", None)?, [[1e-6, 0.0, 0.0]]);
    // a literal 10n is 10 times 1e-9
    let (dt, t4, t5) = (10.0 * 1e-9, 4.0 * 1e-9, 5.0 * 1e-9);
    let first = [
        [1e-6, dt, dt],
        [1e-6 + 1e-6, dt, dt],
        [1e-6, t4, t4],
        [1e-6, dt, dt],
        [1e-6, 0.0, t5],
        [1e-6, dt, dt],
    ];
    assert_eq!(times("dt_first", None)?, first);
    assert_eq!(times("dt_written", None)?, first);
    // a parameter gives the rise time, or leaves it to the directive
    for tr in [2e-9, 1e-15, 1e3, 0.0, -1.0] {
        let own = if tr > 0.0 { tr } else { dt };
        let with_tr = times("dt_first", Some(tr))?;
        assert_eq!(with_tr[5], [1e-6, own, own], "tr={tr}");
        assert_eq!(with_tr[..5], first[..5], "tr={tr}");
        assert_eq!(times("dt_written", Some(tr))?, with_tr, "tr={tr}");
    }
    // the directive that immediately precedes the module, with the text of a macro
    assert_eq!(times("dt_second", None)?, [[1e-6, 2.0 * 1.5e-9, 2.0 * 1.5e-9]]);
    // a time of zero: as without the directive
    assert_eq!(times("dt_zero", None)?, [[1e-6, 0.0, 0.0]]);
    Ok(())
}

fn discontinuity_test() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    const SRC: &str = r#"`include "disciplines.vams"
module discontinuity_test(a, b);
    inout a, b;
    electrical a, b;
    parameter integer deg = -1;
    analog function real mylim;
        input vnew, vold, vmax;
        real vnew, vold, vmax;
        begin
            mylim = vnew;
            if (vnew > vmax) begin
                mylim = vmax;
                $discontinuity(-1);
            end
        end
    endfunction
    analog begin
        if (V(a, b) > 1)
            $discontinuity(2);
        // larger than the slot: ignored
        if (V(a, b) > 1)
            $discontinuity(4);
        if (V(a, b) > 2)
            $discontinuity;
        if (V(a, b) > 3)
            $discontinuity(deg);
        // ignored: negative and not inside $limit
        $discontinuity(-1);
        $discontinuity(-3);
        I(a, b) <+ $limit(V(a, b), mylim, 5.0);
    end
endmodule

// only -1 inside $limit sets the limiting flag
module discontinuity_lim_test(a, b);
    inout a, b;
    electrical a, b;
    analog function real lim_p1;
        input vnew, vold, vmax;
        real vnew, vold, vmax;
        begin
            lim_p1 = vnew;
            if (vnew > vmax)
                $discontinuity(1);
        end
    endfunction
    analog function real lim_m2;
        input vnew, vold, vmax;
        real vnew, vold, vmax;
        begin
            lim_m2 = vnew;
            if (vnew > vmax)
                $discontinuity(-2);
        end
    endfunction
    analog function real lim_m1;
        input vnew, vold, vmax;
        real vnew, vold, vmax;
        begin
            lim_m1 = vnew;
            if (vnew > vmax)
                $discontinuity(-1);
        end
    endfunction
    analog begin
        I(a, b) <+ $limit(V(a, b), lim_p1, 1.0) + $limit(V(a, b), lim_m2, 2.0)
            + $limit(V(a, b), lim_m1, 3.0);
    end
endmodule

// no slot: only negative constants, -1 inside $limit sets just the limiting flag
module no_discontinuity_test(a, b);
    inout a, b;
    electrical a, b;
    analog function real lim_m1;
        input vnew, vold, vmax;
        real vnew, vold, vmax;
        begin
            lim_m1 = vnew;
            if (vnew > vmax)
                $discontinuity(-1);
        end
    endfunction
    analog begin
        $discontinuity(-1);
        $discontinuity(-2 - 1);
        I(a, b) <+ $limit(V(a, b), lim_m1, 1.0);
    end
endmodule
"#;
    let tmp_dir = Utf8PathBuf::try_from(std::env::temp_dir())?;
    let root_file = tmp_dir.join("openvaf_discontinuity_test.va");
    std::fs::write(&root_file, SRC)?;
    let libs = compile_and_load_modules(&root_file, false);
    assert_eq!(libs.len(), 3);
    let find = |name: &str| libs.iter().find(|desc| unsafe { load::osdi_str(desc.name) } == name);

    // evaluates the steps (voltage, slot after eval, limited) in order
    let run = |name: &str, steps: &[(f64, i32, bool)]| -> Result<()> {
        let desc = find(name).unwrap();
        let offset = desc.discontinuity_offset;
        assert_ne!(offset, u32::MAX, "{name}");
        let model = desc.new_model();
        model.process_params()?;
        let mut instance = model.new_instance();
        let mut sim = instance.mock_simulation(&model, desc.num_terminals, 300.0)?;
        for &(v, slot, limited) in steps {
            sim.next_iter();
            sim.set_voltage("a", v);
            let ret = instance.eval(&model, &mut sim, EvalFlags::ENABLE_LIM);
            assert_eq!(instance.read_i32(offset), slot, "{name} V={v}");
            let lim = ret.contains(EvalRetFlags::EVAL_RET_FLAG_LIM);
            assert_eq!(lim, limited, "{name} V={v}");
        }
        Ok(())
    };
    // the last step checks that the slot is reset at every eval
    let steps = [
        (0.0, -1, false),
        (1.5, 2, false),
        (2.5, 0, false),
        (3.5, 0, false),
        (6.0, 0, true),
        (0.0, -1, false),
    ];
    run("discontinuity_test", &steps)?;
    let steps = [(0.0, -1, false), (1.5, 1, false), (2.5, 1, false), (3.5, 1, true)];
    run("discontinuity_lim_test", &steps)?;

    let desc = find("no_discontinuity_test").unwrap();
    assert_eq!(desc.discontinuity_offset, u32::MAX);
    let model = desc.new_model();
    model.process_params()?;
    let mut instance = model.new_instance();
    let mut sim = instance.mock_simulation(&model, desc.num_terminals, 300.0)?;
    for (v, limited) in [(0.0, false), (2.0, true)] {
        sim.next_iter();
        sim.set_voltage("a", v);
        let ret = instance.eval(&model, &mut sim, EvalFlags::ENABLE_LIM);
        assert_eq!(ret.contains(EvalRetFlags::EVAL_RET_FLAG_LIM), limited, "V={v}");
    }
    Ok(())
}

// Enhancement-3: vector ports. A 4-bit DAC with a bus port followed by a scalar port, in
// non-ANSI and ANSI style. The OSDI terminals must be `d[0] d[1] d[2] d[3] out` (simulators
// bind instance terminals by position) and the output must be computed from the right bits.
fn bus_port_dac_test() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    const NON_ANSI: &str = r#"`include "disciplines.vams"
module dac4(d, out);
    input [0:3] d;
    output out;
    electrical [0:3] d;
    electrical out;
    parameter real vref = 1.0;
    analog V(out) <+ vref * (V(d[0]) + 2*V(d[1]) + 4*V(d[2]) + 8*V(d[3])) / 16;
endmodule
"#;
    const ANSI: &str = r#"`include "disciplines.vams"
module dac4(input electrical [0:3] d, output electrical out);
    parameter real vref = 1.0;
    analog V(out) <+ vref * (V(d[0]) + 2*V(d[1]) + 4*V(d[2]) + 8*V(d[3])) / 16;
endmodule
"#;
    for (style, src) in [("non_ansi", NON_ANSI), ("ansi", ANSI)] {
        let root_file: Utf8PathBuf = Utf8PathBuf::try_from(std::env::temp_dir())?
            .join(format!("openvaf_bus_port_dac_{style}_test.va"));
        std::fs::write(&root_file, src)?;
        let desc = compile_and_load(&root_file);
        assert_eq!(desc.num_terminals, 5, "{style}");
        let model = desc.new_model();
        model.process_params()?;
        let mut instance = model.new_instance();
        let mut sim = instance.mock_simulation(&model, desc.num_terminals, 300.0)?;
        // terminals in port order followed by the internal unknown of the voltage source
        let nodes: Vec<_> = sim.nodes.iter().copied().collect();
        assert_eq!(nodes, ["gnd", "d[0]", "d[1]", "d[2]", "d[3]", "out", "flow(out)"], "{style}");

        // code = 1 + 4 + 8 = 13
        const V_OUT: f64 = 0.25;
        for (bit, v) in ["d[0]", "d[1]", "d[2]", "d[3]"].into_iter().zip([1.0, 0.0, 1.0, 1.0]) {
            sim.set_voltage(bit, v);
        }
        sim.set_voltage("out", V_OUT);
        instance.eval(&model, &mut sim, EvalFlags::empty());
        instance.load_dae(&model, &mut sim);

        assert_approx_eq!(sim.read_residual("flow(out)").0, 13.0 / 16.0 - V_OUT);
        // each bit is read from its own terminal with weight 2^i / 16
        for (i, bit) in ["d[0]", "d[1]", "d[2]", "d[3]"].into_iter().enumerate() {
            assert_eq!(sim.read_residual(bit), (0.0, 0.0), "{style}");
            assert_eq!(
                sim.read_jacobian("flow(out)", bit),
                ((1 << i) as f64 / 16.0, 0.0),
                "{style}: {bit}"
            );
        }
        assert_eq!(sim.read_jacobian("flow(out)", "out"), (-1.0, 0.0), "{style}");
        assert_eq!(sim.read_jacobian("out", "flow(out)"), (1.0, 0.0), "{style}");
    }
    Ok(())
}

// A string variable without an initial value starts as the empty string
// (Verilog-AMS 2023, 3.3: "If an initial value is not specified in the
// declaration, the variable is initialized to "", the empty string").
fn string_variable_default_test() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    const SRC: &str = r#"`include "disciplines.vams"
module strvar_unset(a, b);
    inout a, b;
    electrical a, b;
    string s;
    real g;
    analog begin
        g = (s == "") ? 1.0 : 2.0;
        I(a, b) <+ g * V(a, b);
    end
endmodule

module strvar_later(a, b);
    inout a, b;
    electrical a, b;
    string s;
    real g;
    analog begin
        g = (s == "") ? 1.0 : 2.0;
        s = "abc";
        g = g + ((s == "abc") ? 10.0 : 20.0);
        I(a, b) <+ g * V(a, b);
    end
endmodule
"#;
    let root_file: Utf8PathBuf = Utf8PathBuf::try_from(std::env::temp_dir())?
        .join("openvaf_string_variable_default_test.va");
    std::fs::write(&root_file, SRC)?;
    // with and without -s
    for compact in [true, false] {
        let libs = compile_and_load_modules(&root_file, compact);
        assert_eq!(libs.len(), 2);
        for (desc, g) in libs.iter().zip([1.0, 11.0]) {
            let model = desc.new_model();
            model.process_params()?;
            let mut instance = model.new_instance();
            let mut sim = instance.mock_simulation(&model, desc.num_terminals, 300.0)?;
            sim.set_voltage("a", 0.5);
            sim.set_voltage("b", 0.0);
            instance.eval(&model, &mut sim, EvalFlags::empty());
            instance.load_dae(&model, &mut sim);
            assert_approx_eq!(sim.read_residual("a").0, 0.5 * g);
            assert_eq!(sim.read_jacobian("a", "a"), (g, 0.0), "compact = {compact}");
        }
    }
    Ok(())
}

// Hierarchical slices must preserve individual bit identities all the way
// through OSDI code generation, not merely produce syntactically valid text.
fn hierarchy_bus_slices_test() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }
    const SRC: &str = r#"`include "disciplines.vams"
module weighted(p, out);
    input [0:1] p;
    output out;
    electrical [0:1] p;
    electrical out;
    analog V(out) <+ V(p[0]) + 10 * V(p[1]);
endmodule
module wrapper(a, forward, backward, reverse);
    input [0:3] a;
    output forward, backward, reverse;
    electrical [0:3] a;
    electrical forward, backward, reverse;
    weighted f(a[0:1], forward);
    weighted b(.p(a[2:3]), .out(backward));
    weighted r(a[3:2], reverse);
endmodule
module top(a, forward, backward, reverse);
    input [0:3] a;
    output forward, backward, reverse;
    electrical [0:3] a;
    electrical forward, backward, reverse;
    wrapper w(a, forward, backward, reverse);
endmodule
"#;
    let root_file =
        Utf8PathBuf::try_from(std::env::temp_dir())?.join("openvaf_hierarchy_bus_slices_test.va");
    std::fs::write(&root_file, SRC)?;
    let libs = compile_and_load_modules(&root_file, true);
    let desc = libs.iter().find(|desc| unsafe { load::osdi_str(desc.name) } == "top").unwrap();
    assert_eq!(desc.num_terminals, 7);
    let model = desc.new_model();
    model.process_params()?;
    let mut instance = model.new_instance();
    let mut sim = instance.mock_simulation(&model, desc.num_terminals, 300.0)?;
    for (i, value) in [1.0, 2.0, 3.0, 4.0].into_iter().enumerate() {
        sim.set_voltage(&format!("a[{i}]"), value);
    }
    instance.eval(&model, &mut sim, EvalFlags::empty());
    instance.load_dae(&model, &mut sim);
    for (out, expected, bit0, bit1) in [
        ("forward", 21.0, "a[0]", "a[1]"),
        ("backward", 43.0, "a[2]", "a[3]"),
        ("reverse", 34.0, "a[3]", "a[2]"),
    ] {
        let row = format!("flow({out})");
        assert_approx_eq!(sim.read_residual(&row).0, expected);
        assert_eq!(sim.read_jacobian(&row, bit0), (1.0, 0.0));
        assert_eq!(sim.read_jacobian(&row, bit1), (10.0, 0.0));
    }
    Ok(())
}

fn hierarchy_variable_width_slices_test() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }
    for width in [1, 3, 7, 17] {
        let terms: Vec<_> = (0..width).map(|i| format!("{} * V(p[{}])", i + 1, 8 + i)).collect();
        let src = format!(
            r#"`include "disciplines.vams"
module weighted(p, out);
    input [8:{}] p;
    output out;
    electrical [8:{}] p;
    electrical out;
    analog V(out) <+ {};
endmodule
module top(a, out);
    input [0:31] a;
    output out;
    electrical [0:31] a;
    electrical out;
    weighted w(.p(a[4:{}]), .out(out));
endmodule
"#,
            8 + width - 1,
            8 + width - 1,
            terms.join(" + "),
            4 + width - 1
        );
        let root_file = Utf8PathBuf::try_from(std::env::temp_dir())?
            .join(format!("openvaf_hierarchy_slice_width_{width}_test.va"));
        std::fs::write(&root_file, src)?;
        let libs = compile_and_load_modules(&root_file, true);
        let desc = libs.iter().find(|desc| unsafe { load::osdi_str(desc.name) } == "top").unwrap();
        assert_eq!(desc.num_terminals, 33);
        let model = desc.new_model();
        model.process_params()?;
        let mut instance = model.new_instance();
        let mut sim = instance.mock_simulation(&model, desc.num_terminals, 300.0)?;
        for i in 0..32 {
            sim.set_voltage(&format!("a[{i}]"), (i + 1) as f64);
        }
        instance.eval(&model, &mut sim, EvalFlags::empty());
        instance.load_dae(&model, &mut sim);
        // Child p[8+i] must read parent a[4+i], whose voltage is 5+i.
        let expected: f64 = (0..width).map(|i| ((i + 1) * (i + 5)) as f64).sum();
        assert_approx_eq!(sim.read_residual("flow(out)").0, expected);
        for i in 0..width {
            assert_eq!(
                sim.read_jacobian("flow(out)", &format!("a[{}]", 4 + i)),
                ((i + 1) as f64, 0.0)
            );
        }
    }
    Ok(())
}

/// The text of the module of [`integer_edges_test`]
const INTEGER_EDGES_SRC: &str = r#"`include "disciplines.vams"
module int_edges(a, b);
    inout a, b;
    electrical a, b;
    parameter integer big = 2147483647;
    parameter integer zero = 0;
    parameter integer m1 = -1;
    parameter integer two = 2;
    parameter integer s31 = 31;
    parameter integer s32 = 32;
    parameter integer s40 = 40;
    // constant expressions as the values of parameters and of a variable
    parameter integer p_div = 5 / 0;
    parameter integer p_add = 2147483647 + 1;
    parameter integer p_shl = 1 << 40;
    integer q = 1 << 32;
    integer mn, z, v;
    analog begin
        mn = -big - 1;
        // z is 0 and v is -1, which only the evaluation knows
        z = V(a, b) > 10.0;
        v = z - 1;
        // constants: the compiler works them out
        $strobe("c add: %d %d %d %d %d", 2147483647 + 1, -2147483647 - 2, 2147483647 * 2,
                -(-2147483647 - 1), abs(-2147483647 - 1));
        $strobe("c div: %d %d %d %d %d %d", 5 / 0, -5 / 0, 0 / 0, 5 % 0,
                (-2147483647 - 1) / -1, (-2147483647 - 1) % -1);
        $strobe("c trn: %d %d %d %d", 7 / 2, -7 / 2, -7 % 2, 7 % -2);
        $strobe("c shl: %d %d %d %d %d %d", 1 << 0, 1 << 31, 3 << 31, 1 << 32, 1 << 40, 1 << -1);
        $strobe("c shr: %d %d %d %d %d %d", -8 >> 0, -8 >> 1, -8 >> 31, -8 >> 32, -8 >> 40, -8 >> -1);
        $strobe("c par: %d %d %d %d", p_div, p_add, p_shl, q);
        // the same with parameters: the instance works them out when it is set up
        $strobe("p add: %d %d %d %d %d", big + 1, -big - 2, big * two, -mn, abs(mn));
        $strobe("p div: %d %d %d %d %d %d", 5 / zero, -5 / zero, zero / zero, 5 % zero,
                mn / m1, mn % m1);
        $strobe("p trn: %d %d %d %d", 7 / two, -7 / two, -7 % two, 7 % -two);
        $strobe("p shl: %d %d %d %d %d %d", 1 << zero, 1 << s31, 3 << s31, 1 << s32, 1 << s40,
                1 << m1);
        $strobe("p shr: %d %d %d %d %d %d", -8 >> zero, -8 >> 1, -8 >> s31, -8 >> s32, -8 >> s40,
                -8 >> m1);
        // and with values of the evaluation
        $strobe("v add: %d %d %d", big + (1 - z), (z - big) - 2, (big - z) * 2);
        $strobe("v div: %d %d %d %d %d %d", 5 / z, -5 / z, z / z, 5 % z, mn / v, mn % v);
        $strobe("v trn: %d %d %d %d", 7 / (z + 2), -7 / (z + 2), -7 % (z + 2), 7 % (v - 1));
        $strobe("v shl: %d %d %d %d", 1 << (z + 32), 1 << v, (z + 3) << (31 - z), 1 << (z + 40));
        $strobe("v shr: %d %d %d %d", -8 >> (z + 32), -8 >> v, (z - 8) >> (z + 1), -8 >> (z + 40));
        I(a, b) <+ V(a, b);
    end
endmodule
"#;

/// Integer arithmetic where C leaves the result open: an overflow, a division by zero and a
/// shift by 32 bits or more. The values are the same whether the compiler works the
/// expression out (constants), the set-up of the instance does (parameters) or the
/// evaluation does (a value that depends on a voltage):
///
/// * `+`, `-`, `*`, unary `-` and `abs` wrap around, as two's complement does;
/// * `/` and `%` by zero are 0, the smallest integer divided by -1 is itself (it wraps
///   around) and its remainder is 0;
/// * `<<` and `>>` shift zeros in ("fill the vacated bit positions with zeroes (0). The
///   right operand is always treated as an unsigned number", Verilog-AMS 2023, 4.2.11): a
///   shift by 32 or more, or by a negative count, leaves 0.
///
/// Before, a constant overflow, division by zero or shift by 32 or more stopped the
/// compiler (a panic in mir_opt/src/const_eval.rs; the first and the last in a debug build
/// only), and the division by zero of an evaluation stopped the simulator (SIGFPE).
fn integer_edges_test() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    let root_file: Utf8PathBuf =
        Utf8PathBuf::try_from(std::env::temp_dir())?.join("openvaf_integer_edges_test.va");
    std::fs::write(&root_file, INTEGER_EDGES_SRC)?;
    let add = "-2147483648 2147483647 -2";
    let div = "0 0 0 0 -2147483648 0";
    let trn = "3 -3 -1 1";
    let expected = [
        format!("c add: {add} -2147483648 -2147483648\n"),
        format!("c div: {div}\n"),
        format!("c trn: {trn}\n"),
        "c shl: 1 -2147483648 -2147483648 0 0 0\n".to_owned(),
        "c shr: -8 2147483644 1 0 0 0\n".to_owned(),
        "c par: 0 -2147483648 0 0\n".to_owned(),
        format!("p add: {add} -2147483648 -2147483648\n"),
        format!("p div: {div}\n"),
        format!("p trn: {trn}\n"),
        "p shl: 1 -2147483648 -2147483648 0 0 0\n".to_owned(),
        "p shr: -8 2147483644 1 0 0 0\n".to_owned(),
        format!("v add: {add}\n"),
        format!("v div: {div}\n"),
        format!("v trn: {trn}\n"),
        "v shl: 0 0 -2147483648 0\n".to_owned(),
        "v shr: 0 0 2147483644 0\n".to_owned(),
    ];
    // with and without -s
    for compact in [true, false] {
        let libs = compile_and_load_modules(&root_file, compact);
        assert_eq!(libs.len(), 1);
        let desc = &libs[0];
        record_log();
        let model = desc.new_model();
        model.process_params()?;
        let mut instance = model.new_instance();
        let mut sim = instance.mock_simulation(&model, desc.num_terminals, 300.0)?;
        sim.set_voltage("a", 1.0);
        sim.set_voltage("b", 0.0);
        let ret = instance.eval(&model, &mut sim, EvalFlags::ANALYSIS_DC);
        assert!(ret.is_empty(), "compact = {compact}: eval returned {ret:?}");
        let log = take_log();
        for msg in &expected {
            assert!(
                log.iter().any(|logged| &logged.msg == msg),
                "compact = {compact}: no message {msg:?} among {log:#?}"
            );
        }
        for logged in &log {
            assert!(expected.contains(&logged.msg), "compact = {compact}: unexpected {logged:?}");
        }
    }
    Ok(())
}

/// `analysis()` with a list of names: "The analysis() function takes one or more string
/// arguments and returns one (1) if any argument matches the current analysis type."
/// (Verilog-AMS 2023, 4.6.1). Before, a second name was "invalid argument count: expected 1
/// arguments but found 2".
fn analysis_list_test() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    const SRC: &str = r#"`include "disciplines.vams"
module analysis_list(a, b);
    inout a, b;
    electrical a, b;
    parameter string name = "noise";
    analog begin
        $strobe("%d %d %d %d %d %d", analysis("ac"), analysis("ac", "noise"), analysis("dc", "tran"),
                analysis("tran", "ac", "static"), analysis("ic", "nodeset", name, "dc"),
                analysis("xy", "ac", "zz"));
        I(a, b) <+ V(a, b);
    end
endmodule
"#;
    let root_file: Utf8PathBuf =
        Utf8PathBuf::try_from(std::env::temp_dir())?.join("openvaf_analysis_list_test.va");
    std::fs::write(&root_file, SRC)?;
    // what the simulator tells and the six values
    let cases = [
        (EvalFlags::empty(), "0 0 0 0 0 0\n"),
        (EvalFlags::ANALYSIS_AC, "1 1 0 1 0 1\n"),
        (EvalFlags::ANALYSIS_NOISE, "0 1 0 0 1 0\n"),
        (EvalFlags::ANALYSIS_DC, "0 0 1 0 1 0\n"),
        (EvalFlags::ANALYSIS_TRAN, "0 0 1 1 0 0\n"),
        (EvalFlags::ANALYSIS_STATIC, "0 0 0 1 0 0\n"),
        (EvalFlags::ANALYSIS_IC, "0 0 0 0 1 0\n"),
        (EvalFlags::ANALYSIS_NODESET, "0 0 0 0 1 0\n"),
        (EvalFlags::ANALYSIS_AC | EvalFlags::ANALYSIS_STATIC, "1 1 0 1 0 1\n"),
        (EvalFlags::ANALYSIS_TRAN | EvalFlags::ANALYSIS_NOISE, "0 1 1 1 1 0\n"),
    ];
    // with and without -s
    for compact in [true, false] {
        let libs = compile_and_load_modules(&root_file, compact);
        assert_eq!(libs.len(), 1);
        let desc = &libs[0];
        let model = desc.new_model();
        model.process_params()?;
        let mut instance = model.new_instance();
        let mut sim = instance.mock_simulation(&model, desc.num_terminals, 300.0)?;
        sim.set_voltage("a", 1.0);
        sim.set_voltage("b", 0.0);
        for (flags, expected) in cases {
            record_log();
            sim.clear();
            let ret = instance.eval(&model, &mut sim, flags);
            assert!(ret.is_empty(), "compact = {compact}, {flags:?}: eval returned {ret:?}");
            let log = take_log();
            let texts: Vec<&str> = log.iter().map(|logged| logged.msg.as_str()).collect();
            assert_eq!(texts, [expected], "compact = {compact}, {flags:?}");
        }
    }
    Ok(())
}

/// `$clog2` takes one argument and "shall return the ceiling of the log base 2 of the
/// argument (the log rounded up to an integer value)" (Verilog-AMS 2023, 9.14, which refers
/// to IEEE Std 1364-2005 for the rest: the argument is taken as an unsigned value and
/// `$clog2(0)` is 0). `$rtoi` cuts the fraction of a real off, `$itor` is the real of an
/// integer (9.11). Each value as a constant, with parameters and with a value of the
/// evaluation.
///
/// Before, `$clog2(8)` was "invalid argument count: expected 2 arguments but found 1", and
/// `$clog2(8, 0)` was 4: one more than the logarithm for every power of two. `$rtoi` and
/// `$itor` were not known.
fn clog2_rtoi_itor_test() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    const SRC: &str = r#"`include "disciplines.vams"
module conv(a, b);
    inout a, b;
    electrical a, b;
    parameter integer p0 = 0;
    parameter integer p1 = 1;
    parameter integer p3 = 3;
    parameter integer p4 = 4;
    parameter integer p9 = 9;
    parameter integer big = 2147483647;
    parameter real r = 2.75;
    integer z;
    real y;
    analog begin
        // z is 0 and y is 0.25, which only the evaluation knows
        z = V(a, b) > 10.0;
        y = V(a, b) / 4.0;
        $strobe("c clog2: %d %d %d %d %d %d %d %d %d %d %d %d", $clog2(0), $clog2(1), $clog2(2),
                $clog2(3), $clog2(4), $clog2(5), $clog2(8), $clog2(9), $clog2(1024), $clog2(1025),
                $clog2(2147483647), $clog2(-1));
        $strobe("p clog2: %d %d %d %d %d %d %d %d %d %d %d %d", $clog2(p0), $clog2(p1), $clog2(p1 + 1),
                $clog2(p3), $clog2(p4), $clog2(p4 + 1), $clog2(2 * p4), $clog2(p9), $clog2(256 * p4),
                $clog2(256 * p4 + 1), $clog2(big), $clog2(-p1));
        $strobe("v clog2: %d %d %d %d %d %d %d %d %d %d %d %d", $clog2(z), $clog2(z + 1), $clog2(z + 2),
                $clog2(z + 3), $clog2(z + 4), $clog2(z + 5), $clog2(z + 8), $clog2(z + 9), $clog2(z + 1024),
                $clog2(z + 1025), $clog2(big - z), $clog2(z - 1));
        $strobe("c rtoi: %d %d %d %d %d %d %d %d  itor: %g %g", $rtoi(2.75), $rtoi(-2.75), $rtoi(0.5),
                $rtoi(-0.5), $rtoi(3.0), $rtoi(1e9 + 0.9), $rtoi(2147483647.5), $rtoi(-2147483648.5),
                $itor(3) / 2, $itor(-7) / 2);
        $strobe("p rtoi: %d %d %d %d %d %d %d %d  itor: %g %g", $rtoi(r), $rtoi(-r), $rtoi(r - 2.25),
                $rtoi(2.25 - r), $rtoi(r + 0.25), $rtoi(1e9 + r - 1.85), $rtoi(2147483644.75 + r),
                $rtoi(-2147483645.75 - r), $itor(p3) / 2, $itor(2 - p9) / 2);
        $strobe("v rtoi: %d %d %d %d %d %d %d %d  itor: %g %g", $rtoi(y + 2.5), $rtoi(-2.5 - y),
                $rtoi(y + 0.25), $rtoi(-0.25 - y), $rtoi(y + 2.75), $rtoi(1e9 + 0.65 + y),
                $rtoi(2147483647.25 + y), $rtoi(-2147483648.25 - y), $itor(z + 3) / 2, $itor(z - 7) / 2);
        I(a, b) <+ V(a, b);
    end
endmodule
"#;
    let root_file: Utf8PathBuf =
        Utf8PathBuf::try_from(std::env::temp_dir())?.join("openvaf_clog2_rtoi_itor_test.va");
    std::fs::write(&root_file, SRC)?;
    let clog2 = "0 0 1 2 2 3 3 4 10 11 31 32";
    // the last two are the largest and the smallest value that fit: the real is half a unit
    // beyond them
    let conv = "2 -2 0 0 3 1000000000 2147483647 -2147483648  itor: 1.5 -3.5";
    let expected = [
        format!("c clog2: {clog2}\n"),
        format!("p clog2: {clog2}\n"),
        format!("v clog2: {clog2}\n"),
        format!("c rtoi: {conv}\n"),
        format!("p rtoi: {conv}\n"),
        format!("v rtoi: {conv}\n"),
    ];
    // with and without -s
    for compact in [true, false] {
        let libs = compile_and_load_modules(&root_file, compact);
        assert_eq!(libs.len(), 1);
        let desc = &libs[0];
        record_log();
        let model = desc.new_model();
        model.process_params()?;
        let mut instance = model.new_instance();
        let mut sim = instance.mock_simulation(&model, desc.num_terminals, 300.0)?;
        sim.set_voltage("a", 1.0);
        sim.set_voltage("b", 0.0);
        let ret = instance.eval(&model, &mut sim, EvalFlags::ANALYSIS_DC);
        assert!(ret.is_empty(), "compact = {compact}: eval returned {ret:?}");
        let log = take_log();
        for msg in &expected {
            assert!(
                log.iter().any(|logged| &logged.msg == msg),
                "compact = {compact}: no message {msg:?} among {log:#?}"
            );
        }
        for logged in &log {
            assert!(expected.contains(&logged.msg), "compact = {compact}: unexpected {logged:?}");
        }
    }
    Ok(())
}

/// The time integral and its initial condition (Verilog-AMS 2023, 4.5.4 and 4.5.5).
///
/// A simulator may take the integral at the start of a transient from what the
/// module stores (the reactive residual of the implicit equation) when it is
/// evaluated for the initial condition. This must be the integral that the
/// module continues with.
fn idt_initial_condition_test() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    const SRC: &str = r#"`include "disciplines.vams"
module idt_test(in, rst, a, b, c);
    inout in, rst, a, b, c;
    electrical in, rst, a, b, c;
    analog begin
        I(a) <+ idt(V(in), 0.5);
        I(b) <+ idt(V(in), 0.25, V(rst));
        I(c) <+ idtmod(V(in), 0.25, 1.0, -0.5);
    end
endmodule
"#;
    const OUT: [&str; 3] = ["a", "b", "c"];
    const EQ: [&str; 3] = ["implicit_equation_0", "implicit_equation_1", "implicit_equation_2"];
    const IC: [f64; 3] = [0.5, 0.25, 0.25];
    const INTEGRAND: f64 = 2.0;

    let root_file: Utf8PathBuf =
        Utf8PathBuf::try_from(std::env::temp_dir())?.join("openvaf_idt_initial_condition_test.va");
    std::fs::write(&root_file, SRC)?;
    // with and without -s
    for compact in [true, false] {
        let libs = compile_and_load_modules(&root_file, compact);
        assert_eq!(libs.len(), 1);
        let desc = &libs[0];
        let model = desc.new_model();
        model.process_params()?;
        let mut instance = model.new_instance();
        let mut sim = instance.mock_simulation(&model, desc.num_terminals, 300.0)?;
        // the outputs and the residuals (resistive, reactive) of the three implicit equations
        let mut eval = |flags: EvalFlags, unknowns: [f64; 3], rst: f64| {
            sim.clear();
            sim.set_voltage("in", INTEGRAND);
            sim.set_voltage("rst", rst);
            for k in 0..3 {
                sim.set_voltage(OUT[k], 0.0);
                sim.set_voltage(EQ[k], unknowns[k]);
            }
            instance.eval(&model, &mut sim, flags);
            instance.load_dae(&model, &mut sim);
            let out = [0, 1, 2].map(|k| sim.read_residual(OUT[k]).0);
            let eq = [0, 1, 2].map(|k| sim.read_residual(EQ[k]));
            let slope = [0, 1, 2].map(|k| sim.read_jacobian(OUT[k], EQ[k]).0);
            (out, eq, slope)
        };
        let close = |x: f64, y: f64| (x - y).abs() < 1e-12;

        // The initial condition: the equations are linear in the unknowns with a slope of one.
        // The integral with a reset is held while the analysis does not integrate: its
        // output is the initial condition itself and not the unknown.
        let (_, eq, _) = eval(EvalFlags::ANALYSIS_IC, [0.0; 3], 0.0);
        let start = [0, 1, 2].map(|k| -eq[k].0);
        let (out, at_start, slope) = eval(EvalFlags::ANALYSIS_IC, start, 0.0);
        for k in 0..3 {
            assert!(close(at_start[k].0, 0.0), "compact = {compact}, {}: not solved", EQ[k]);
            assert!(
                close(out[k], IC[k]),
                "compact = {compact}, {}: {} for the initial condition, expected {}",
                OUT[k],
                out[k],
                IC[k]
            );
            let expected = if k == 1 { 0.0 } else { 1.0 };
            assert!(
                close(slope[k], expected),
                "compact = {compact}, {}: slope {}",
                OUT[k],
                slope[k]
            );
        }

        // The integration starts from the integral stored for the initial condition and
        // the outputs follow the integral, the circular integrator within [-0.5, 0.5).
        for advance in [0.0, 0.3, 1.7, -2.6] {
            let unknowns = [0, 1, 2].map(|k| start[k] + advance);
            let (out, eq, slope) = eval(EvalFlags::empty(), unknowns, 0.0);
            for k in 0..3 {
                assert!(
                    close(eq[k].0, -INTEGRAND),
                    "compact = {compact}, {} advanced by {advance}: resistive residual {}, \
                     expected the integrand",
                    EQ[k],
                    eq[k].0
                );
                assert!(
                    close(eq[k].1, at_start[k].1 + advance),
                    "compact = {compact}, {} advanced by {advance}: the stored integral is {}, \
                     the initial condition stored {}",
                    EQ[k],
                    eq[k].1,
                    at_start[k].1
                );
                let integral = IC[k] + advance;
                let expected = if k == 2 { integral - (integral + 0.5).floor() } else { integral };
                assert!(
                    close(out[k], expected),
                    "compact = {compact}, {} advanced by {advance}: {}, expected {expected}",
                    OUT[k],
                    out[k]
                );
                assert!(
                    close(slope[k], 1.0),
                    "compact = {compact}, {}: slope {}",
                    OUT[k],
                    slope[k]
                );
            }
        }

        // A reset returns the output to the initial condition. The unknown is not set
        // back: it is still what the module stores, and the integrator integrates 0 while
        // the reset is active. See idt_reset_test for what follows the reset.
        let advanced = [0, 1, 2].map(|k| start[k] + 1.7);
        let (out, in_reset, slope) = eval(EvalFlags::empty(), advanced, 1.0);
        assert!(close(out[1], IC[1]), "compact = {compact}: {} during the reset", out[1]);
        assert!(close(slope[1], 0.0), "compact = {compact}: slope {} during the reset", slope[1]);
        assert!(
            close(in_reset[1].0, 0.0) && close(in_reset[1].1, at_start[1].1 + 1.7),
            "compact = {compact}: the equation of the integral during a reset: {:?}",
            in_reset[1]
        );
        assert!(close(out[0], IC[0] + 1.7), "compact = {compact}: {} without a reset", out[0]);
    }
    Ok(())
}

/// The time integral with a reset, `idt(expr, ic, assert)` (Verilog-AMS 2023, 4.5.4):
/// "Returns the integral from t_a to t of x + c, where c is the value of ic at t_a, which
/// is the time when assert was last nonzero or t_0 if assert was never nonzero", and "idt()
/// returns the initial conditions during DC and IC analyses, and whenever assert is
/// nonzero".
///
/// The unknown of a call site is a running integral that a reset does not set back. The
/// call site keeps an offset as hidden state, with and without -s: an evaluation that is
/// held (the analysis does not integrate, or assert is not zero) returns ic, writes
/// unknown - ic and integrates 0; any other evaluation returns unknown - the offset of the
/// last accepted point and integrates the integrand. The integrand does not count while
/// a result is held. The module of test_data/osdi/idt_reset.va has every form of the call.
fn idt_reset_test() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    // the call sites in the order of the source: reset by an event, by a variable, a reset
    // of its own (rst2) and an initial condition that moves (V(c)), a tolerance, a nature,
    // two passes of a loop on a genvar
    const SITES: usize = 7;
    const OUT: [&str; SITES] = ["ev", "neg", "track", "tol", "nat", "g[0]", "g[1]"];
    const GAIN: [f64; SITES] = [1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 2.0];
    const TRACK: usize = 2;
    // reset by V(rst)
    const BY_RST: [usize; 5] = [1, 3, 4, 5, 6];
    const INTEGRAND: f64 = 2.0;
    let eq = |k: usize| format!("implicit_equation_{k}");
    let ic = |c: f64| [0.5, 0.25, c, 0.25, 0.25, 0.0, 0.1];

    let main_file = openvaf_test_data("osdi").join("idt_reset.va");
    // nodes, matrix entries and their flags: the same with and without -s
    let compact_desc = test_descriptor(&main_file)?;
    let full_file =
        Utf8PathBuf::try_from(std::env::temp_dir())?.join("openvaf_idt_reset_full_test.va");
    std::fs::write(&full_file, std::fs::read_to_string(&main_file)?)?;
    let full_desc = &compile_and_load_modules(&full_file, false)[0];
    assert_eq!(format!("{compact_desc:?}"), format!("{full_desc:?}"));

    for (compact, desc) in [(true, compact_desc), (false, full_desc)] {
        // the offsets are hidden state: accept() has to be called, in a compact model too
        assert_ne!(desc.module_flags & MODULEFLAG_HIDDEN_STATE, 0, "compact = {compact}");
        assert_eq!(desc.events().len(), 1, "compact = {compact}");
        // each of the seven unknowns has a reference, and no other node has one
        assert_ne!(desc.module_flags & MODULEFLAG_REACT_REF, 0, "compact = {compact}");
        let with_ref = desc.react_refs().iter().filter(|&&offset| offset != u32::MAX);
        assert_eq!(with_ref.count(), SITES, "compact = {compact}");
        let model = desc.new_model();
        model.process_params()?;
        let mut instance = model.new_instance();
        let mut sim = instance.mock_simulation(&model, desc.num_terminals, 300.0)?;
        let instance = instance;

        struct Point {
            flags: EvalFlags,
            unknowns: [f64; SITES],
            input: f64,
            c: f64,
            rst: f64,
            rst2: f64,
            fire: bool,
        }
        // the results, the residuals (resistive, reactive) of the equations of the integrals
        // and the derivatives of the results by their unknowns
        let mut eval = |point: &Point| {
            sim.clear();
            sim.set_voltage("in", point.input);
            sim.set_voltage("c", point.c);
            sim.set_voltage("rst", point.rst);
            sim.set_voltage("rst2", point.rst2);
            for k in 0..SITES {
                sim.set_voltage(OUT[k], 0.0);
                sim.set_voltage(&eq(k), point.unknowns[k]);
            }
            instance.set_event_trigger(0, i32::from(point.fire));
            instance.eval(&model, &mut sim, point.flags | EvalFlags::SCHEDULES_EVENTS);
            instance.load_dae(&model, &mut sim);
            let out: [f64; SITES] = std::array::from_fn(|k| sim.read_residual(OUT[k]).0);
            let res: [(f64, f64); SITES] = std::array::from_fn(|k| sim.read_residual(&eq(k)));
            let slope: [f64; SITES] = std::array::from_fn(|k| sim.read_jacobian(OUT[k], &eq(k)).0);
            // what the module stores for the node of an integral, with its reference, is
            // the result of the call in every evaluation: held or not, accepted or not
            for k in 0..SITES {
                let what = format!("compact = {compact}, {}", OUT[k]);
                react_ref::check_result(&instance, &eq(k), point.unknowns[k], out[k], &what);
            }
            (out, res, slope, sim.read_jacobian(OUT[TRACK], "c").0)
        };
        let close = |x: f64, y: f64| (x - y).abs() < 1e-12;
        let tran = |unknowns: [f64; SITES], c: f64, rst: f64, rst2: f64, fire: bool| Point {
            flags: EvalFlags::ANALYSIS_TRAN,
            unknowns,
            input: INTEGRAND,
            c,
            rst,
            rst2,
            fire,
        };
        // the unknowns after the integrals advanced by `time` times the integrand
        let advanced = |from: [f64; SITES], time: f64| -> [f64; SITES] {
            std::array::from_fn(|k| from[k] + GAIN[k] * INTEGRAND * time)
        };
        // what a result is: the initial condition `c` of the instant `since` and the integral
        // from there, or the initial condition itself (`since` is None: held)
        let check = |what: &str,
                     got: &([f64; SITES], [(f64, f64); SITES], [f64; SITES], f64),
                     unknowns: [f64; SITES],
                     expected: [(f64, Option<[f64; SITES]>); SITES]| {
            let (out, res, slope, _) = got;
            for k in 0..SITES {
                let (c, since) = expected[k];
                let (val, held) = match since {
                    Some(since) => (c + unknowns[k] - since[k], false),
                    None => (c, true),
                };
                assert!(
                    close(out[k], val),
                    "compact = {compact}, {what}, {}: {}, expected {val}",
                    OUT[k],
                    out[k]
                );
                // the result follows the unknown unless it is held
                assert!(
                    close(slope[k], if held { 0.0 } else { 1.0 }),
                    "compact = {compact}, {what}, {}: slope {}",
                    OUT[k],
                    slope[k]
                );
                // the equation is that of an integral, whatever the reset does: of the
                // integrand, and of 0 while the result is held
                let integrated = if held { 0.0 } else { GAIN[k] * INTEGRAND };
                assert!(
                    close(res[k].0, -integrated) && close(res[k].1, unknowns[k]),
                    "compact = {compact}, {what}, {}: the residuals are {:?}",
                    eq(k),
                    res[k]
                );
            }
        };

        // The initial condition: every result is held at ic. The equations are those of
        // idt(x, ic), linear in the unknowns: unknown - ic = 0.
        let ic0 = ic(0.7);
        let at_zero = Point {
            flags: EvalFlags::ANALYSIS_IC,
            unknowns: [0.0; SITES],
            input: INTEGRAND,
            c: 0.7,
            rst: 0.0,
            rst2: 0.0,
            fire: false,
        };
        let (_, res, ..) = eval(&at_zero);
        let start: [f64; SITES] = std::array::from_fn(|k| -res[k].0);
        let (out, res, slope, by_c) = eval(&Point { unknowns: start, ..at_zero });
        for k in 0..SITES {
            assert!(close(start[k], ic0[k]), "compact = {compact}, {}: {}", eq(k), start[k]);
            assert!(close(res[k].0, 0.0), "compact = {compact}, {}: not solved", eq(k));
            assert!(close(res[k].1, start[k]), "compact = {compact}, {}: {:?}", eq(k), res[k]);
            assert!(close(out[k], ic0[k]), "compact = {compact}, {}: {}", OUT[k], out[k]);
            assert!(close(slope[k], 0.0), "compact = {compact}, {}: slope {}", OUT[k], slope[k]);
        }
        assert!(close(by_c, 1.0), "compact = {compact}: the held result follows ic: {by_c}");
        instance.accept(&model, 0.0, 0.0);
        let from_start = |k: usize| (ic0[k], Some(start));
        let all_from_start: [_; SITES] = std::array::from_fn(from_start);

        // No reset: ic at the start + the integral. The initial condition is not looked at
        // again (V(c) is 3 now), and accepting a point that is not held changes nothing.
        for time in [0.0, 0.15, 0.85, -1.3] {
            let unknowns = advanced(start, time);
            let got = eval(&tran(unknowns, 3.0, 0.0, 0.0, false));
            check(&format!("no reset, {time} s"), &got, unknowns, all_from_start);
            assert!(close(got.3, 0.0), "compact = {compact}: ic counts without a reset");
            instance.accept(&model, time, 0.1);
        }

        // V(rst) resets five of the seven. The other two go on.
        let at_reset = advanced(start, 0.85);
        let mut in_reset = all_from_start;
        for k in BY_RST {
            in_reset[k] = (ic0[k], None);
        }
        let got = eval(&tran(at_reset, 3.0, 1.0, 0.0, false));
        check("reset", &got, at_reset, in_reset);
        // That point is not accepted (the simulator rejected it, or it was an iteration
        // on the way): the reset leaves no trace.
        let later = advanced(start, 1.05);
        let got = eval(&tran(later, 3.0, 0.0, 0.0, false));
        check("a reset that was not accepted", &got, later, all_from_start);
        // The integrand does not count while a result is held: with an integrand that is
        // not a number the held call sites are what they were, results and equations.
        let (out, res, slope, _) =
            eval(&Point { input: f64::NAN, ..tran(at_reset, 3.0, 1.0, 0.0, false) });
        for k in BY_RST {
            assert!(
                close(out[k], ic0[k]) && close(slope[k], 0.0),
                "compact = {compact}, held with an integrand that is not a number, {}: {}",
                OUT[k],
                out[k]
            );
            assert!(
                close(res[k].0, 0.0) && close(res[k].1, at_reset[k]),
                "compact = {compact}, held with an integrand that is not a number, {}: {:?}",
                eq(k),
                res[k]
            );
        }
        assert!(out[0].is_finite() && res[0].0.is_nan(), "compact = {compact}: {:?}", res[0]);
        // The same point, accepted: the results go on from ic at that point. Each call site
        // has an offset of its own: the two passes of the loop differ in gain and ic.
        let got = eval(&tran(at_reset, 3.0, 1.0, 0.0, false));
        check("reset", &got, at_reset, in_reset);
        instance.accept(&model, 0.85, 0.1);
        let mut after_reset = all_from_start;
        for k in BY_RST {
            after_reset[k] = (ic0[k], Some(at_reset));
        }
        for time in [1.05, 2.4] {
            let unknowns = advanced(start, time);
            let got = eval(&tran(unknowns, 3.0, 0.0, 0.0, false));
            check(&format!("after the reset, {time} s"), &got, unknowns, after_reset);
            instance.accept(&model, time, 0.1);
        }

        // A reset over several points with an initial condition that moves: the result
        // follows it, and what counts after the reset is the last accepted point.
        let mut held = after_reset;
        let mut at_hold = start;
        for (time, c) in [(2.5, 0.9), (2.6, 1.3)] {
            at_hold = advanced(start, time);
            held[TRACK] = (c, None);
            let got = eval(&tran(at_hold, c, 0.0, 1.0, false));
            check(&format!("held, {time} s"), &got, at_hold, held);
            assert!(close(got.3, 1.0), "compact = {compact}: the held result follows ic");
            instance.accept(&model, time, 0.1);
        }
        let rejected = advanced(start, 2.7);
        held[TRACK] = (5.0, None);
        let got = eval(&tran(rejected, 5.0, 0.0, 1.0, false));
        check("held, not accepted", &got, rejected, held);
        let mut after_hold = after_reset;
        after_hold[TRACK] = (1.3, Some(at_hold));
        let unknowns = advanced(start, 2.9);
        let got = eval(&tran(unknowns, 5.0, 0.0, 0.0, false));
        check("after the hold", &got, unknowns, after_hold);
        instance.accept(&model, 2.9, 0.1);

        // The reset by an event: the statement of the event runs in one evaluation, which
        // returns ic and writes the offset. Accepted, it resets every later evaluation.
        let at_event = advanced(start, 3.0);
        let mut in_event = after_hold;
        in_event[0] = (ic0[0], None);
        let got = eval(&tran(at_event, 5.0, 0.0, 0.0, true));
        check("the event", &got, at_event, in_event);
        instance.accept(&model, 3.0, 0.0);
        let mut after_event = after_hold;
        after_event[0] = (ic0[0], Some(at_event));
        let unknowns = advanced(start, 3.6);
        let got = eval(&tran(unknowns, 5.0, 0.0, 0.0, false));
        check("after the event", &got, unknowns, after_event);
        instance.accept(&model, 3.6, 0.1);

        // An analysis that does not integrate holds every result, whatever came before.
        let got = eval(&Point { unknowns, c: 0.6, ..at_zero });
        let now = ic(0.6);
        for k in 0..SITES {
            assert!(close(got.0[k], now[k]), "compact = {compact}, {}: {}", OUT[k], got.0[k]);
            assert!(close(got.2[k], 0.0), "compact = {compact}, {}: slope", OUT[k]);
            let (resist, react) = got.1[k];
            assert!(
                close(resist, unknowns[k] - now[k]) && close(react, unknowns[k]),
                "compact = {compact}, {}: {:?}",
                eq(k),
                got.1[k]
            );
        }
    }
    Ok(())
}

/// What a module with an idt() that has a reset reports to a simulator that does not call
/// accept()
fn accept_not_called_msg(module: &str) -> String {
    format!(
        "module '{module}': this simulator does not call accept(), so the module keeps nothing \
         from one time point to the next; idt(expr, ic, assert) goes on from the value it had \
         before the reset when a reset ends\n"
    )
}

/// The offset of `idt(expr, ic, assert)` is kept by accept(), with and without -s. A
/// simulator that never calls it loses a reset when the reset ends: the result goes on
/// from the value it had before the reset. The module cannot repair that, and it says so: the
/// second time that it is evaluated at a time later than every time before, with no
/// accept() in between, it reports once per module, as a warning through osdi_log that
/// names the module. A simulator that calls accept() for every accepted time point gets
/// no report, whatever it rejects (a rejected point is tried again at an earlier time).
/// A module without a reset keeps nothing and never reports.
fn idt_reset_accept_test() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    const SRC: &str = r#"`include "disciplines.vams"
module with_reset(in, rst, out);
    inout in, rst, out;
    electrical in, rst, out;
    analog I(out) <+ idt(V(in), 0.25, V(rst));
endmodule

module without_reset(in, rst, out);
    inout in, rst, out;
    electrical in, rst, out;
    analog I(out) <+ idt(V(in), 0.25) + 0.0 * V(rst);
endmodule
"#;
    const IC: f64 = 0.25;
    const INTEGRAND: f64 = 2.0;
    const STEP: f64 = 0.01;
    const POINTS: usize = 200;
    // the reset is active at these points
    const RESET: std::ops::RangeInclusive<usize> = 50..=60;
    let close = |x: f64, y: f64| (x - y).abs() < 1e-12;
    // what the test gives the unknown of the implicit equation at a time: the integral
    // without a reset (the results do not depend on how the unknown got there)
    let integral = |time: f64| IC + INTEGRAND * time;

    let tmp_dir = Utf8PathBuf::try_from(std::env::temp_dir())?;
    // one file for each mode: the report is given once for as long as a library is loaded
    for compact in [true, false] {
        let root_file = tmp_dir.join(format!("openvaf_idt_reset_accept_{compact}_test.va"));
        std::fs::write(&root_file, SRC)?;
        let libs = compile_and_load_modules(&root_file, compact);
        let desc =
            |name: &str| libs.iter().find(|desc| unsafe { osdi_str(desc.name) } == name).unwrap();
        let with_reset = desc("with_reset");
        let without_reset = desc("without_reset");
        assert_ne!(with_reset.module_flags & MODULEFLAG_HIDDEN_STATE, 0, "compact = {compact}");
        assert_eq!(without_reset.module_flags & MODULEFLAG_HIDDEN_STATE, 0, "compact = {compact}");
        // only the integral with a reset has a reference
        assert_ne!(with_reset.module_flags & MODULEFLAG_REACT_REF, 0, "compact = {compact}");
        assert_eq!(without_reset.module_flags & MODULEFLAG_REACT_REF, 0, "compact = {compact}");
        assert!(without_reset.react_ref_off.is_null(), "compact = {compact}");

        // the result of one evaluation at `time`, at which the integral has its exact value
        let point = |instance: &OsdiInstance,
                     model: &load::OsdiModel,
                     sim: &mut MockSimulation,
                     time: f64,
                     rst: bool| {
            sim.clear();
            sim.abstime = time;
            sim.dt = if time == 0.0 { 0.0 } else { STEP };
            sim.set_voltage("in", INTEGRAND);
            sim.set_voltage("rst", f64::from(u8::from(rst)));
            sim.set_voltage("out", 0.0);
            sim.set_voltage("implicit_equation_0", integral(time));
            let flags = if time == 0.0 { EvalFlags::ANALYSIS_IC } else { EvalFlags::ANALYSIS_TRAN };
            instance.eval(model, sim, flags);
            instance.load_dae(model, sim);
            let out = sim.read_residual("out").0;
            // with the reference, what the module stores is the result: with accept() and
            // without it
            if instance.descriptor.module_flags & MODULEFLAG_REACT_REF != 0 {
                let what = format!("compact = {compact}, {time} s");
                let node = "implicit_equation_0";
                react_ref::check_result(instance, node, integral(time), out, &what);
            }
            out
        };

        // A simulator that calls accept(): no report, and the reset is kept.
        let model = with_reset.new_model();
        model.process_params()?;
        let mut instance = model.new_instance();
        let mut sim = instance.mock_simulation(&model, with_reset.num_terminals, 300.0)?;
        record_log();
        // two transients one after the other: the time starts again, and the evaluation
        // for the initial condition, which is held, takes the offset back to 0
        for run in 0..2 {
            let out = point(&instance, &model, &mut sim, 0.0, false);
            assert!(close(out, IC), "compact = {compact}, run {run}: {out} at the start");
            instance.accept(&model, 0.0, 0.0);
            // the integral at the last accepted point of the reset, if there was one
            let mut reset_at = None;
            for k in 1..=POINTS {
                let time = k as f64 * STEP;
                let rst = RESET.contains(&k);
                if k % 7 == 0 {
                    // a point that the simulator rejects: tried too far, then again earlier
                    point(&instance, &model, &mut sim, time + 5.0 * STEP, !rst);
                    point(&instance, &model, &mut sim, time + 0.5 * STEP, !rst);
                }
                // two iterations, then the point is accepted
                point(&instance, &model, &mut sim, time, rst);
                let out = point(&instance, &model, &mut sim, time, rst);
                instance.accept(&model, time, STEP);
                if rst {
                    reset_at = Some(integral(time));
                }
                let expected = match reset_at {
                    _ if rst => IC,
                    Some(reset_at) => IC + integral(time) - reset_at,
                    None => integral(time),
                };
                assert!(
                    close(out, expected),
                    "compact = {compact}, run {run}, point {k}: {out}, expected {expected}"
                );
            }
        }
        let log = take_log();
        assert!(log.is_empty(), "compact = {compact}, with accept(): {log:?}");

        // A simulator that does not call accept(): one report, at the second new time. The
        // reset is lost when it ends.
        let mut instance = model.new_instance();
        let mut sim = instance.mock_simulation(&model, with_reset.num_terminals, 300.0)?;
        record_log();
        point(&instance, &model, &mut sim, 0.0, false);
        // iterations at the first time point, and a rejected one: one new time
        for time in [STEP, STEP, 0.5 * STEP, 0.5 * STEP, 0.25 * STEP] {
            point(&instance, &model, &mut sim, time, false);
        }
        let log = take_log();
        assert!(log.is_empty(), "compact = {compact}, one new time: {log:?}");
        record_log();
        for k in 2..=POINTS {
            let time = k as f64 * STEP;
            let rst = RESET.contains(&k);
            let out = point(&instance, &model, &mut sim, time, rst);
            let expected = if rst { IC } else { integral(time) };
            assert!(
                close(out, expected),
                "compact = {compact}, without accept(), point {k}: {out}, expected {expected}"
            );
        }
        // another instance of the module: it has reported, once per module
        let mut other = model.new_instance();
        let mut other_sim = other.mock_simulation(&model, with_reset.num_terminals, 300.0)?;
        for k in 0..=POINTS {
            point(&other, &model, &mut other_sim, k as f64 * STEP, false);
        }
        let log = take_log();
        assert_eq!(log.len(), 1, "compact = {compact}, without accept(): {log:?}");
        assert_eq!(log[0].lvl, LOG_LVL_WARN, "compact = {compact}");
        assert_eq!(log[0].handle, "foo", "compact = {compact}");
        assert_eq!(log[0].msg, accept_not_called_msg("with_reset"), "compact = {compact}");
        assert!(log[0].msg.contains("does not call accept()"));

        // A module without a reset keeps nothing: no report without accept().
        let model = without_reset.new_model();
        model.process_params()?;
        let mut instance = model.new_instance();
        let mut sim = instance.mock_simulation(&model, without_reset.num_terminals, 300.0)?;
        record_log();
        for k in 0..=POINTS {
            let time = k as f64 * STEP;
            let out = point(&instance, &model, &mut sim, time, RESET.contains(&k));
            assert!(close(out, integral(time)), "compact = {compact}, no reset, point {k}: {out}");
        }
        let log = take_log();
        assert!(log.is_empty(), "compact = {compact}, without a reset: {log:?}");
    }
    Ok(())
}

/// An analog operator written inside an argument of `idt(expr, ic, assert)` (Verilog-AMS
/// 2023, 4.5.15: "It is important to ensure that all analog operators are evaluated every
/// iteration of a simulation to ensure that the internal state is maintained").
///
/// The reset form needs `expr` only while the result is not held, `ic` only while it is held
/// and `assert` only while the analysis integrates. An argument with an analog operator in
/// it is evaluated in every evaluation all the same: the module is then the one with the
/// operator assigned to a variable first. Each module here has such a twin (`*_v`), and the
/// two give the same result and the same residuals of every equation at every point. What
/// the equation of an operator gets does not depend on whether the result is held.
fn idt_reset_operator_test() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    const SRC: &str = r#"`include "disciplines.vams"
// inside expr: a time derivative
module x_ddt(in, c, rst, out);
    inout in, c, rst, out;
    electrical in, c, rst, out;
    analog I(out) <+ idt(ddt(V(in)), 0.25, V(rst)) + 0.0 * V(c);
endmodule
module x_ddt_v(in, c, rst, out);
    inout in, c, rst, out;
    electrical in, c, rst, out;
    real y;
    analog begin
        y = ddt(V(in));
        I(out) <+ idt(y, 0.25, V(rst)) + 0.0 * V(c);
    end
endmodule

// inside expr: another integrator with a reset
module x_idt(in, c, rst, out);
    inout in, c, rst, out;
    electrical in, c, rst, out;
    analog I(out) <+ idt(3.0 * idt(V(in), 0.5, V(c)), 0.25, V(rst));
endmodule
module x_idt_v(in, c, rst, out);
    inout in, c, rst, out;
    electrical in, c, rst, out;
    real y;
    analog begin
        y = idt(V(in), 0.5, V(c));
        I(out) <+ idt(3.0 * y, 0.25, V(rst));
    end
endmodule

// inside expr: a circular integrator
module x_mod(in, c, rst, out);
    inout in, c, rst, out;
    electrical in, c, rst, out;
    analog I(out) <+ idt(idtmod(V(in), 0.1, 1.0), 0.25, V(rst)) + 0.0 * V(c);
endmodule
module x_mod_v(in, c, rst, out);
    inout in, c, rst, out;
    electrical in, c, rst, out;
    real y;
    analog begin
        y = idtmod(V(in), 0.1, 1.0);
        I(out) <+ idt(y, 0.25, V(rst)) + 0.0 * V(c);
    end
endmodule

// inside expr: a Laplace filter
module x_lap(in, c, rst, out);
    inout in, c, rst, out;
    electrical in, c, rst, out;
    analog I(out) <+ idt(laplace_nd(V(in), '{1.0}, '{1.0, 2.0}), 0.25, V(rst)) + 0.0 * V(c);
endmodule
module x_lap_v(in, c, rst, out);
    inout in, c, rst, out;
    electrical in, c, rst, out;
    real y;
    analog begin
        y = laplace_nd(V(in), '{1.0}, '{1.0, 2.0});
        I(out) <+ idt(y, 0.25, V(rst)) + 0.0 * V(c);
    end
endmodule

// inside ic
module c_idt(in, c, rst, out);
    inout in, c, rst, out;
    electrical in, c, rst, out;
    analog I(out) <+ idt(V(in), idt(2.0 * V(in), 0.1, V(c)), V(rst));
endmodule
module c_idt_v(in, c, rst, out);
    inout in, c, rst, out;
    electrical in, c, rst, out;
    real y;
    analog begin
        y = idt(2.0 * V(in), 0.1, V(c));
        I(out) <+ idt(V(in), y, V(rst));
    end
endmodule

// inside assert
module a_idt(in, c, rst, out);
    inout in, c, rst, out;
    electrical in, c, rst, out;
    analog I(out) <+ idt(V(in), 0.25, idt(V(c), 0.0) + V(rst) > 0.5);
endmodule
module a_idt_v(in, c, rst, out);
    inout in, c, rst, out;
    electrical in, c, rst, out;
    real y;
    analog begin
        y = idt(V(c), 0.0);
        I(out) <+ idt(V(in), 0.25, y + V(rst) > 0.5);
    end
endmodule
"#;
    // hidden state: with -s only
    const SRC_STATE: &str = r#"`include "disciplines.vams"
module s_sl(sw, rst, out);
    inout sw, rst, out;
    electrical sw, rst, out;
    analog I(out) <+ idt(slew(V(sw), 1e3), 0.25, V(rst));
endmodule
module s_tr(sw, rst, out);
    inout sw, rst, out;
    electrical sw, rst, out;
    analog I(out) <+ idt(transition(V(sw), 0, 4e-4), 0.25, V(rst));
endmodule
"#;
    // The operator's equations come before the one of the integral in the twin when the
    // operator makes its equation where it stands (idt, idtmod, laplace_nd), and behind it
    // in both modules when it gets one later (ddt).
    // The last number is how many nodes have a reference of their stored quantity: the
    // integrals with a reset and the circular integrator.
    const PAIRS: [(&str, bool, usize); 6] = [
        ("x_ddt", false, 1),
        ("x_idt", true, 2),
        ("x_mod", true, 2),
        ("x_lap", true, 1),
        ("c_idt", true, 2),
        ("a_idt", true, 1),
    ];
    let close = |x: f64, y: f64| (x - y).abs() < 1e-12;
    let eq = |k: usize| format!("implicit_equation_{k}");
    let tmp_dir = Utf8PathBuf::try_from(std::env::temp_dir())?;

    for compact in [true, false] {
        let root_file = tmp_dir.join(format!("openvaf_idt_reset_operator_{compact}_test.va"));
        std::fs::write(&root_file, SRC)?;
        let libs = compile_and_load_modules(&root_file, compact);
        let desc =
            |name: &str| libs.iter().find(|desc| unsafe { osdi_str(desc.name) } == name).unwrap();

        for (name, rotated, refs) in PAIRS {
            let descs = [desc(name), desc(&format!("{name}_v"))];
            for desc in descs {
                let with_ref = desc.react_refs().iter().filter(|&&offset| offset != u32::MAX);
                assert_eq!(with_ref.count(), refs, "compact = {compact}, {name}");
            }
            let models = descs.map(|desc| desc.new_model());
            for model in &models {
                model.process_params()?;
            }
            let mut instances = [models[0].new_instance(), models[1].new_instance()];
            let mut sims = [
                instances[0].mock_simulation(&models[0], descs[0].num_terminals, 300.0)?,
                instances[1].mock_simulation(&models[1], descs[1].num_terminals, 300.0)?,
            ];
            let unknowns = sims[0].nodes.iter().filter(|n| n.starts_with("implicit_equation_"));
            let num_eq = unknowns.count();
            assert!(num_eq >= 2, "compact = {compact}, {name}: {num_eq} equations");
            assert_eq!(sims[0].nodes.len(), sims[1].nodes.len(), "compact = {compact}, {name}");
            // equation k of the module is equation twin(k) of the twin
            let twin = |k: usize| if rotated { (k + num_eq - 1) % num_eq } else { k };

            // (analysis, V(in), V(c), V(rst)): the initial condition, the integration, a reset
            // over two points during which the inputs of the operators move, and the
            // integration again
            let points = [
                (EvalFlags::ANALYSIS_IC, 2.0, 0.0, 0.0),
                (EvalFlags::ANALYSIS_TRAN, 2.0, 0.0, 0.0),
                (EvalFlags::ANALYSIS_TRAN, 3.0, 0.0, 1.0),
                (EvalFlags::ANALYSIS_TRAN, -1.5, 1.0, 1.0),
                (EvalFlags::ANALYSIS_TRAN, 0.5, 1.0, 0.0),
                (EvalFlags::ANALYSIS_TRAN, 0.7, 0.0, 0.0),
            ];
            // the residuals (resistive, reactive) of the equations of the operator, per point
            let mut operator = Vec::new();
            for (i, &(flags, input, c, rst)) in points.iter().enumerate() {
                let value = |k: usize| 0.3 + 0.2 * k as f64 + 0.1 * i as f64;
                let mut got = Vec::new();
                for (which, sim) in sims.iter_mut().enumerate() {
                    sim.clear();
                    sim.abstime = 0.1 * i as f64;
                    sim.dt = if i == 0 { 0.0 } else { 0.1 };
                    sim.set_voltage("in", input);
                    sim.set_voltage("c", c);
                    sim.set_voltage("rst", rst);
                    sim.set_voltage("out", 0.0);
                    let index = |k: usize| if which == 1 { twin(k) } else { k };
                    for k in 0..num_eq {
                        sim.set_voltage(&eq(index(k)), value(k));
                    }
                    instances[which].eval(&models[which], sim, flags);
                    instances[which].load_dae(&models[which], sim);
                    let mut res = vec![sim.read_residual("out")];
                    // The integral is the first equation of the module. What is stored for
                    // its node is, with the reference, the result.
                    let what = format!("compact = {compact}, {name}, module {which}, point {i}");
                    let node = eq(index(0));
                    react_ref::check_result(&instances[which], &node, value(0), res[0].0, &what);
                    res.extend((0..num_eq).map(|k| sim.read_residual(&eq(index(k)))));
                    got.push(res);
                    instances[which].accept(&models[which], sim.abstime, sim.dt);
                }
                for (k, (inside, variable)) in got[0].iter().zip(&got[1]).enumerate() {
                    assert!(
                        close(inside.0, variable.0) && close(inside.1, variable.1),
                        "compact = {compact}, {name}, point {i}, {}: {inside:?} with the operator \
                         inside the argument, {variable:?} with a variable",
                        if k == 0 { "the result".to_owned() } else { eq(k - 1) }
                    );
                }
                operator.push(got[0][2..].to_vec());
            }
            if name == "x_ddt" {
                // The derivative is that of V(in) at every point of the transient, held or
                // not: what its equation stores has the size of V(in).
                for (i, &(_, input, ..)) in points.iter().enumerate().skip(1) {
                    let stored = operator[i][0].1;
                    assert!(
                        close(stored.abs(), f64::abs(input)),
                        "compact = {compact}, point {i}: the equation of ddt stores {stored} for \
                         V(in) = {input}"
                    );
                }
            }
        }
    }

    // slew() and transition() keep their state through a reset
    let root_file = tmp_dir.join("openvaf_idt_reset_operator_state_test.va");
    std::fs::write(&root_file, SRC_STATE)?;
    let libs = compile_and_load_modules(&root_file, false);
    let desc =
        |name: &str| libs.iter().find(|desc| unsafe { osdi_str(desc.name) } == name).unwrap();
    // (abstime, V(sw), V(rst)): the operating point, a reset of two points during which the
    // input of the operator rises, and the first point behind it
    let steps = [(0.0, 1.0, 0.0), (1e-4, 2.0, 1.0), (2e-4, 2.0, 1.0), (3e-4, 2.0, 0.0)];

    // slew: 1e3 V/s, 0.1 V per step, from the operating point on and also while the result
    // is held. The integrand behind the reset is where the slew has got to.
    let slew = desc("s_sl");
    let model = slew.new_model();
    model.process_params()?;
    let mut instance = model.new_instance();
    let mut sim = instance.mock_simulation(&model, slew.num_terminals, 300.0)?;
    let mut integrand = Vec::new();
    for (abstime, sw, rst) in steps {
        sim.clear();
        sim.abstime = abstime;
        sim.dt = if abstime == 0.0 { 0.0 } else { 1e-4 };
        sim.set_voltage("sw", sw);
        sim.set_voltage("rst", rst);
        sim.set_voltage("out", 0.0);
        sim.set_voltage("implicit_equation_0", 0.25);
        let flags = if abstime == 0.0 { EvalFlags::ANALYSIS_IC } else { EvalFlags::ANALYSIS_TRAN };
        instance.eval(&model, &mut sim, flags);
        instance.load_dae(&model, &mut sim);
        integrand.push(-sim.read_residual("implicit_equation_0").0);
        instance.accept(&model, abstime, sim.dt);
    }
    assert!(close(integrand[0], 0.0), "slew, the operating point: {integrand:?}");
    assert!(close(integrand[1], 0.0) && close(integrand[2], 0.0), "slew, held: {integrand:?}");
    assert!(close(integrand[3], 1.3), "slew behind the reset: {integrand:?}, expected 1.3");

    // transition: the change of its input during the reset is posted for the simulator and
    // kept by accept()
    let transition = desc("s_tr");
    assert_eq!(transition.transitions().len(), 1);
    let slot = &transition.transitions()[0];
    let model = transition.new_model();
    model.process_params()?;
    let mut instance = model.new_instance();
    let mut sim = instance.mock_simulation(&model, transition.num_terminals, 300.0)?;
    for (abstime, sw, rst) in steps {
        sim.clear();
        sim.abstime = abstime;
        sim.dt = if abstime == 0.0 { 0.0 } else { 1e-4 };
        sim.set_voltage("sw", sw);
        sim.set_voltage("rst", rst);
        sim.set_voltage("out", 0.0);
        sim.set_voltage("implicit_equation_0", 0.25);
        instance.set_transition_output(0, 1.25);
        let flags = if abstime == 0.0 { EvalFlags::ANALYSIS_IC } else { EvalFlags::ANALYSIS_TRAN };
        instance.eval(&model, &mut sim, flags);
        instance.load_dae(&model, &mut sim);
        assert_eq!(instance.read_f64(slot.tbegin_offset), abstime, "transition, t = {abstime}");
        assert_eq!(instance.read_f64(slot.input_pending_offset), sw, "transition, t = {abstime}");
        instance.accept(&model, abstime, sim.dt);
        assert_eq!(instance.read_f64(slot.input_accepted_offset), sw, "transition, t = {abstime}");
    }
    Ok(())
}

/// A function that passes the type check and that cannot be compiled into
/// equations ends the compilation with an error, with and without -s.
fn unsupported_in_equations_test() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    const CALLS: [&str; 2] = [r#"V(a, b) <+ ac_stim("ac", 2.0, 0.5);"#, r#"x = ac_stim();"#];
    for (k, call) in CALLS.iter().enumerate() {
        let src = format!(
            "`include \"disciplines.vams\"\nmodule test(a, b);\n    inout a, b;\n    \
             electrical a, b;\n    real x;\n    analog begin\n        x = 0.0;\n        \
             {call}\n        I(a, b) <+ (1e-3 + x) * V(a, b);\n    end\nendmodule\n"
        );
        let root_file: Utf8PathBuf = Utf8PathBuf::try_from(std::env::temp_dir())?
            .join(format!("openvaf_unsupported_in_equations_test_{k}.va"));
        std::fs::write(&root_file, src)?;
        for compact in [true, false] {
            assert!(!compiles(&root_file, compact), "compact = {compact}: {call} compiled");
        }
    }
    Ok(())
}

/// A statement that is never reached changes nothing of the equations: the module with it
/// has the unknowns, the matrix entries and the delays of the module without it. What such
/// a statement still leaves is storage, flags and the entry of an event (`Left` below).
///
/// Two defects are covered. Such a statement stopped the compiler when it holds a branch on
/// a flag of the simulator that the compiler writes itself: `idt` and `idtmod` (the flag
/// that enables integration), `$limit`, and with `-s` `@(initial_step)` and `@(final_step)`.
/// And an operator with an unknown of its own (`idt`, `idtmod`, `laplace_*`, `absdelay`)
/// kept that unknown without an equation, an empty row and column of the matrix: ngspice
/// reported a singular matrix for a delay, and for an integrator before a live one it
/// returned a wrong integral without a message.
fn dead_code_test() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    // What a statement that is never reached may still leave: nothing of the equations and
    // of the events, only storage and flags, which the description of the module takes from
    // the source
    #[derive(Clone, Copy, PartialEq, Debug)]
    enum Left {
        Nothing,
        /// bytes of the instance that nothing uses
        Storage,
        /// a flag of the module: the simulator signals a step that no statement waits for
        Flag,
        /// both, for the stored values of an `idt` with a reset, and with `-s` for those of
        /// `transition`, `slew` and `last_crossing`
        StorageAndFlag,
        /// a state of `$limit`
        State,
    }
    use Left::*;

    // the statements that run, the statement that never runs, and what it leaves
    const CASES: [(&str, &str, Left); 46] = [
        ("", "if (0) y = idt(V(a, b), 0);", Nothing),
        ("", "if (0) y = idt(V(a, b));", Nothing),
        ("", "if (0) y = idt(1.0);", Nothing),
        ("", "if (0) y = idtmod(V(a, b), 0, 1);", Nothing),
        ("", "if (0) begin y = idt(V(a, b), 0, V(a, b) > 0.5); end", StorageAndFlag),
        ("x = 1;", "if (1) x = 1; else y = idt(V(a, b), 0);", Nothing),
        ("x = 1;", "if (2 > 1) x = 1; else y = idtmod(V(a, b), 0, 1);", Nothing),
        ("x = 1;", "case (1) 0: y = idt(V(a, b), 0); default: x = 1; endcase", Nothing),
        ("x = idt(V(a, b), 0);", "if (0) y = idt(V(a, b), 0);", Nothing),
        ("x = idt(V(a, b), 0);", "if (0) y = idtmod(V(a, b), 0, 1);", Nothing),
        ("", "if (0) y = $limit(V(a, b), \"pnjlim\", 0.025, 0.6);", State),
        (
            "x = $limit(V(a, b), \"pnjlim\", 0.025, 0.6);",
            "if (0) y = $limit(V(a, b), \"pnjlim\", 0.025, 0.6);",
            // the two share the state of the branch
            Nothing,
        ),
        ("", "if (0) begin @(initial_step) y = 1; end", Flag),
        ("", "if (0) begin @(final_step) y = 1; end", Flag),
        ("@(initial_step) x = 1;", "if (0) begin @(initial_step) y = 1; end", Nothing),
        ("@(cross(V(a, b) - 0.5, +1)) x = 1;", "if (0) begin @(initial_step) y = 1; end", Flag),
        ("", "if (0) y = laplace_nd(V(a, b), {1}, {1, 1});", Nothing),
        ("x = idt(V(a, b), 0);", "if (0) y = laplace_nd(V(a, b), {1}, {1, 1});", Nothing),
        (
            "x = laplace_nd(V(a, b), {1}, {1, 1});",
            "if (0) y = laplace_zp(V(a, b), {-1, 0}, {-2, 0});",
            Nothing,
        ),
        ("", "if (0) y = absdelay(V(a, b), 1e-9);", Storage),
        ("x = idt(V(a, b), 0);", "if (0) y = absdelay(V(a, b), 1e-9);", Storage),
        ("x = absdelay(V(a, b), 1e-9);", "if (0) y = absdelay(V(a, b), 2e-9);", Storage),
        (
            "x = absdelay(V(a, b), 1e-9, 2e-9);",
            "if (0) y = absdelay(V(a, b), 2e-9, 3e-9);",
            Storage,
        ),
        ("x = absdelay(V(a, b), 1e-9);", "if (0) y = idt(absdelay(V(a, b), 2e-9), 0);", Storage),
        // an event control: no entry of the events table, no slot of the instance
        ("", "if (0) begin @(cross(V(a, b) - 0.5, +1)) y = 1; end", Nothing),
        (
            "@(cross(V(a, b) - 0.5, +1)) x = 1;",
            "if (0) begin @(cross(V(a, b) - 0.3, -1)) y = 1; end",
            Nothing,
        ),
        ("", "if (0) begin @(timer(1e-9)) y = 1; end", Nothing),
        ("", "if (0) begin @(above(V(a, b) - 0.5)) y = 1; end", Nothing),
        ("", "if (0) begin @(absdelta(V(a, b), 0.1)) y = 1; end", Nothing),
        ("@(timer(1e-9, 2e-9)) x = 1;", "if (0) begin @(above(V(a, b) - 0.5)) y = 1; end", Nothing),
        (
            "@(cross(V(a, b) - 0.5, +1) or above(V(a, b) - 0.7)) x = 1;",
            "if (0) begin @(timer(1e-9) or absdelta(V(a, b), 0.1)) y = 1; end",
            Nothing,
        ),
        ("x = 1;", "if (1) x = 1; else begin @(cross(V(a, b) - 0.5, +1)) y = 1; end", Nothing),
        ("x = 1;", "case (1) 0: begin @(timer(1e-9)) y = 1; end default: x = 1; endcase", Nothing),
        (
            "if (p > 0.5) begin @(cross(V(a, b) - 0.5, +1)) x = 1; end",
            "if (0) begin @(cross(V(a, b) - 0.5, +1)) y = 1; end",
            Nothing,
        ),
        // the global event of the list leaves its flag, the monitored one nothing
        ("", "if (0) begin @(initial_step or cross(V(a, b) - 0.5, +1)) y = 1; end", Flag),
        // a named event: nothing waits for it, whether a statement triggers it or not
        ("", "if (0) begin @(ev) y = 1; end", Nothing),
        ("@(timer(1e-9)) -> ev;", "if (0) begin @(ev) y = 1; end", Nothing),
        ("@(ev) x = 1;", "if (0) begin @(ev) y = 1; end", Nothing),
        ("@(ev) x = 1;", "if (0) begin @(timer(1e-9)) -> ev; end", Nothing),
        (
            "@(ev) x = 1; @(timer(1e-9)) -> ev;",
            "if (0) begin @(ev2 or ev) begin y = 1; -> ev2; end end",
            Nothing,
        ),
        (
            "@(cross(V(a, b) - 0.5, +1)) -> ev; @(ev) x = 1;",
            "if (0) begin @(ev) y = 1; end",
            Nothing,
        ),
        ("", "if (0) y = transition(V(a, b) > 0.5 ? 1.0 : 0.0, 0, 1e-9);", Nothing),
        ("", "if (0) y = slew(V(a, b), 1e6);", Nothing),
        ("", "if (0) y = last_crossing(V(a, b) - 0.5, +1);", Nothing),
        ("", "if (0) y = ddt(V(a, b));", Nothing),
        ("x = ddt(V(a, b));", "if (0) y = ddt(2 * V(a, b));", Nothing),
    ];
    let dir = Utf8PathBuf::try_from(std::env::temp_dir())?;
    let mut failures = Vec::new();
    for (k, (live, dead, left)) in CASES.iter().enumerate() {
        // the file without the dead statement is the same in both orders: its facts are
        // kept here, without `-s` and with it, and it is compiled once in each
        let mut without_of: [Option<(Vec<u32>, [u32; 3])>; 2] = [None, None];
        // the dead statement after the live ones, and before them: its place in the lists
        // of the compiler differs
        for (order, body) in [format!("{live}\n        {dead}"), format!("{dead}\n        {live}")]
            .iter()
            .enumerate()
        {
            for compact in [true, false] {
                // the equations and the events of the module, and its storage and flags
                let facts = |name: &str, body: &str| -> Result<(Vec<u32>, [u32; 3])> {
                    let src = format!(
                        "`include \"disciplines.vams\"\nmodule test(a, b);\n    inout a, b;\n    \
                         electrical a, b;\n    parameter real p = 1.0;\n    event ev, ev2;\n    \
                         real x, y;\n    analog begin\n        x = 0.0;\n        y = 0.0;\n        \
                         {body}\n        I(a, b) <+ (1e-3 + x + y) * V(a, b);\n    end\nendmodule\n"
                    );
                    let root_file = dir.join(format!("openvaf_dead_code_test_{k}_{name}.va"));
                    std::fs::write(&root_file, src)?;
                    let desc = &compile_and_load_modules(&root_file, compact)[0];
                    let mut equations = vec![
                        desc.num_nodes,
                        desc.num_terminals,
                        desc.num_jacobian_entries,
                        desc.num_resistive_jacobian_entries,
                        desc.num_reactive_jacobian_entries,
                        desc.num_params,
                        desc.num_opvars,
                        desc.num_inputs,
                        desc.num_collapsible,
                        desc.model_size,
                        desc.absdelay_count,
                    ];
                    // the events table, with the place of the slots of every entry
                    for event in desc.events() {
                        equations.extend([
                            event.kind,
                            event.num_args,
                            event.args_given,
                            event.args_offset,
                            event.trigger_offset,
                        ]);
                    }
                    Ok((equations, [desc.instance_size, desc.module_flags, desc.num_states]))
                };
                let (with, rest) = facts(&format!("with_{order}"), body)?;
                let kept = &mut without_of[usize::from(compact)];
                let (without, rest0) = match kept {
                    Some(known) => known.clone(),
                    None => kept.insert(facts("without", live)?).clone(),
                };
                let [size, flags, states] = rest;
                let [size0, flags0, states0] = rest0;
                let storage = size > size0;
                let flag = flags != flags0 && flags & flags0 == flags0;
                let state = states > states0;
                let found = match (storage, flag, state) {
                    _ if size < size0 || states < states0 || flags & flags0 != flags0 => None,
                    (false, false, false) => Some(Nothing),
                    (true, false, false) => Some(Storage),
                    (false, true, false) => Some(Flag),
                    (true, true, false) => Some(StorageAndFlag),
                    (false, false, true) => Some(State),
                    _ => None,
                };
                // with `-s` an operator that keeps values from one time point to the next
                // has its storage and the flags for it also where it is never reached
                let keeps = ["transition(", "slew(", "last_crossing("];
                let left = if !compact && keeps.iter().any(|operator| dead.contains(operator)) {
                    StorageAndFlag
                } else {
                    *left
                };
                if with != without || found != Some(left) {
                    failures.push(format!(
                        "compact = {compact}, order {order}: {dead} changes the module of: \
                         {live}\n    with    {with:?} {rest:?}\n    without {without:?} \
                         {rest0:?}\n    left {found:?}, expected {left:?}"
                    ));
                }
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    Ok(())
}

/// The values of a string parameter are given by a list, `from '{"a", "b"}` or
/// `exclude '{"a", "b"}` (Verilog-AMS 2023, 3.4.2). Every string of the list counts.
fn string_param_range_test() -> Result<()> {
    let src = r#"`include "disciplines.vams"
module string_range(p, n);
    inout p, n;
    electrical p, n;
    parameter string one = "only" from '{ "only" };
    parameter string from3 = "aa" from '{ "aa", "bb", "cc" };
    parameter string excl2 = "zz" exclude '{ "aa", "bb" };
    parameter string both = "aa" from '{ "aa", "bb", "cc" } exclude '{ "bb" };
    analog I(p, n) <+ 1e-3 * V(p, n);
endmodule
"#;
    let tmp_dir = Utf8PathBuf::try_from(std::env::temp_dir())?;
    let cases: [(&str, &'static std::ffi::CStr, bool); 13] = [
        ("one", c"only", true),
        ("one", c"other", false),
        ("from3", c"aa", true),
        ("from3", c"bb", true),
        ("from3", c"cc", true),
        ("from3", c"dd", false),
        ("excl2", c"aa", false),
        ("excl2", c"bb", false),
        ("excl2", c"cc", true),
        ("both", c"aa", true),
        ("both", c"bb", false),
        ("both", c"cc", true),
        ("both", c"dd", false),
    ];
    for compact in [true, false] {
        // A file of its own for each pass: a library loaded from the same path again is the
        // one already loaded.
        let root_file =
            tmp_dir.join(format!("openvaf_string_param_range_compact_{compact}_test.va"));
        std::fs::write(&root_file, src)?;
        let desc = &compile_and_load_modules(&root_file, compact)[0];
        for (name, val, allowed) in cases {
            let model = desc.new_model();
            model.set_str_param(desc.param_id(name), val);
            let res = model.process_params();
            assert_eq!(
                res.is_ok(),
                allowed,
                "{name} = {val:?} (compact: {compact}) is {}: {res:?}",
                if allowed { "allowed" } else { "not allowed" }
            );
        }
    }
    Ok(())
}

harness! {
    // TODO: run this in CI, somehow this test is flakey tough regarding the linker invocation (and really slow)
    Test::from_dir("integration", &integration_test, &ignore_dev_tests, &project_root().join("integration_tests")),
    // VACASK basic device models
    Test::from_dir_filtered("vacask", &vacask_test, &is_va_file, &ignore_dev_tests, &vacask_devices()),
    // VACASK SPICE models
    Test::from_dir_filtered("vacask_spice", &vacask_spice_test, &is_va_file, &ignore_dev_tests, &vacask_devices().join("spice")),
    // VACASK simplified SPICE models
    Test::from_dir_filtered("vacask_spice_sn", &vacask_spice_sn_test, &is_va_file, &ignore_dev_tests, &vacask_devices().join("spice/sn")),
    [
        Test::new("$limit", &test_limit),
        Test::new("noise", &test_noise),
        Test::new("absdelay_maxdelay_offset", &absdelay_maxdelay_offset_test),
        Test::new("unsupported_in_equations", &unsupported_in_equations_test),
        Test::new("dead_code", &dead_code_test),
        Test::new("idt_initial_condition", &idt_initial_condition_test),
        Test::new("idt_reset", &idt_reset_test),
        Test::new("idt_reset_accept", &idt_reset_accept_test),
        Test::new("idt_reset_operator", &idt_reset_operator_test),
        Test::new("react_ref_descriptor", &react_ref::descriptor),
        Test::new("react_ref_same_evaluation", &react_ref::same_evaluation),
        Test::new("react_ref_circular", &react_ref::circular),
        Test::new("react_ref_conditional", &react_ref::conditional),
        Test::new("react_ref_always", &react_ref::always),
        Test::new("string_param_range", &string_param_range_test),
        Test::new("indirect_opamp", &indirect_opamp_test),
        Test::new("step_events", &step_events_test),
        Test::new("bitwise_negation", &math::bitwise_negation),
        Test::new("shift_right_constant", &math::shift_right_constant),
        Test::new("shift_out_of_range", &math::shift_out_of_range),
        Test::new("integer_edges", &integer_edges_test),
        Test::new("analysis_list", &analysis_list_test),
        Test::new("clog2", &math::clog2),
        Test::new("clog2_rtoi_itor", &clog2_rtoi_itor_test),
        Test::new("conversions_out_of_range", &conversions::out_of_range),
        Test::new("conversions_every_real", &conversions::every_real),
        Test::new("ceil_hypot", &math::ceil_hypot),
        Test::new("expm1_ln1p", &math::expm1_ln1p),
        Test::new("atan2_derivative", &math::atan2_derivative),
        Test::new("real_modulus_derivative", &math::real_modulus_derivative),
        Test::new("slew", &slew_test),
        Test::new("last_crossing", &last_crossing_test),
        Test::new("transition", &transition_test),
        Test::new("default_transition", &default_transition_test),
        Test::new("events_description", &events::description),
        Test::new("events_scheduling", &events::scheduling),
        Test::new("events_null_arguments", &events::null_arguments),
        Test::new("events_null_arguments_scheduling", &events::null_arguments_scheduling),
        Test::new("events_named", &events::named),
        Test::new("events_named_scheduling", &events::named_scheduling),
        Test::new("events_named_time_step", &events::named_time_step),
        Test::new("events_kept_arguments", &events::kept_arguments),
        Test::new("events_not_scheduled", &events::not_scheduled),
        Test::new("events_not_scheduled_threads", &events::not_scheduled_threads),
        Test::new("events_never_reached", &events::never_reached),
        Test::new("ddt_value_used_twice", &ddt::value_used_twice),
        Test::new("ddt_of_an_operator", &ddt::of_an_operator),
        Test::new("ddt_of_any_size", &ddt::of_any_size),
        Test::new("functions_nested_calls", &functions::nested_calls),
        Test::new("functions_strings", &functions::strings),
        Test::new("functions_array_arguments", &functions::array_arguments),
        Test::new("functions_argument_conversion", &functions::argument_conversion),
        Test::new("strings_conditional", &strings::conditional),
        Test::new("strings_ordering", &strings::ordering),
        Test::new("strings_nul_in_a_literal", &strings::nul_in_a_literal),
        Test::new("ddx_potentials", &ddx::potentials),
        Test::new("ddx_statements", &ddx::statements),
        Test::new("ddx_higher_orders", &ddx::higher_orders),
        Test::new("ddx_unknowns", &ddx::unknowns),
        Test::new("ddx_integer_arguments", &ddx::integer_arguments),
        Test::new("branch_direction_unnamed", &branch_direction::unnamed),
        Test::new("jumps_loops", &jumps::loops),
        Test::new("jumps_heads", &jumps::heads),
        Test::new("jumps_newton", &jumps::newton),
        Test::new("jumps_functions", &jumps::functions),
        Test::new("jumps_strings", &jumps::strings),
        Test::new("jumps_endless", &jumps::endless),
        Test::new("loops_prints", &loops::prints),
        Test::new("case_default_arm", &lowering::case_default_arm),
        Test::new("case_in_loop_condition", &lowering::case_in_loop_condition),
        Test::new("case_in_loop_of_parameters", &lowering::case_in_loop_of_parameters),
        Test::new("output_vars_blocks", &output_vars::blocks),
        Test::new("escaped_at_ports", &escaped::at_ports),
        Test::new("escaped_nets", &escaped::nets),
        Test::new("escaped_other_names", &escaped::other_names),
        Test::new("ground_nets", &ground::nets),
        Test::new("ground_unconnected", &ground::unconnected),
        Test::new("ground_ties", &ground::ties),
        Test::new("ground_ports", &ground::ports),
        Test::new("small_signal_flow_from_another_node", &small_signal::flow_from_another_node),
        Test::new("small_signal_product_at_a_node_at_zero", &small_signal::product_at_a_node_at_zero),
        Test::new("small_signal_charge_at_a_node_at_zero", &small_signal::charge_at_a_node_at_zero),
        Test::new("networks_linear", &networks::linear),
        Test::new("networks_flow_probes", &networks::flow_probes),
        Test::new("networks_port_flows", &networks::port_flows),
        Test::new("port_flow_into_a_port", &port_flow::into_a_port),
        Test::new("port_flow_noise", &port_flow::noise),
        Test::new("port_flow_noise_generated", &port_flow::noise_generated),
        Test::new("port_flow_ties", &port_flow::ties),
        Test::new("port_flow_ties_generated", &port_flow::ties_generated),
        Test::new("port_flow_instances", &port_flow::instances),
        Test::new("port_flow_instances_port_branches", &port_flow::instances_port_branches),
        Test::new("port_flow_bus_ports", &port_flow::bus_ports),
        Test::new("switch_opens", &switch::opens),
        Test::new("switch_later", &switch::later),
        Test::new("zero_volt_loop_in_a_loop", &zero_volt_loop::in_a_loop),
        Test::new("zero_volt_loop_flow_read", &zero_volt_loop::flow_read),
        Test::new("zero_volt_loop_controls", &zero_volt_loop::controls),
        Test::new("zero_volt_loop_left_as_before", &zero_volt_loop::left_as_before),
        Test::new("zero_volt_loop_terms", &zero_volt_loop::terms),
        Test::new("tie_flow_read", &tie_flow::read),
        Test::new("tie_flow_collapsible", &tie_flow::collapsible),
        Test::new("tie_flow_beside", &tie_flow::beside),
        Test::new("tie_flow_beside_pairs", &tie_flow::beside_pairs),
        Test::new("tie_flow_two_ties", &tie_flow::two_ties),
        Test::new("tie_flow_two_ties_pairs", &tie_flow::two_ties_pairs),
        Test::new("tie_flow_later", &tie_flow::later),
        Test::new("tie_flow_later_source", &tie_flow::later_source),
        Test::new("tie_flow_later_source_solved", &tie_flow::later_source_solved),
        Test::new("tie_flow_later_source_instance", &tie_flow::later_source_instance),
        Test::new("tie_flow_later_chain", &tie_flow::later_chain),
        Test::new("tie_flow_later_flow_behind", &tie_flow::later_flow_behind),
        Test::new("tie_flow_later_more", &tie_flow::later_more),
        Test::new("tie_flow_setups", &tie_flow::setups),
        Test::new("tie_flow_setups_more", &tie_flow::setups_more),
        Test::new("tie_flow_setups_instances", &tie_flow::setups_instances),
        Test::new("tie_flow_setups_solved", &tie_flow::setups_solved),
        Test::new("tie_flow_tie_or_flow", &tie_flow::tie_or_flow),
        Test::new("tie_flow_tie_or_flow_pairs", &tie_flow::tie_or_flow_pairs),
        Test::new("tie_flow_no_solution", &tie_flow::no_solution),
        Test::new("tie_flow_reference_node", &tie_flow::reference_node),
        Test::new("flow_probe_read", &flow_probe::read),
        Test::new("flow_probe_pairs", &flow_probe::pairs),
        Test::new("initial_step_structure", &initial_step::structure),
        Test::new("initial_step_values", &initial_step::values),
        Test::new("initial_step_tasks", &initial_step::tasks),
        Test::new("initial_step_follows_setup", &initial_step::follows_setup),
        Test::new("noise_generated", &noise::generated),
        Test::new("noise_readers", &noise::readers_of_noise),
        Test::new("noise_readers_generated", &noise::readers_generated),
        Test::new("noise_switch_branches", &noise::switch_branches),
        Test::new("simparam_default", &simparam::default),
        Test::new("expressions_rewritten", &expressions::rewritten),
        Test::new("expressions_generated", &expressions::generated),
        Test::new("expressions_in_a_loop", &expressions::in_a_loop),
        Test::new("signal_flow_potential_only_nets", &signal_flow::potential_only_nets),
        Test::new("signal_flow_other_natures", &signal_flow::other_natures),
        Test::new("signal_flow_own_flow_is_refused", &signal_flow::own_flow_is_refused),
        Test::new("not_written_folder_read_only", &not_written::folder_read_only),
        Test::new("not_written_one_object_file", &not_written::one_object_file),
        Test::new("instances_ports", &instances::ports),
        Test::new("instances_port_errors", &instances::port_errors),
        Test::new("instances_concatenations", &instances::concatenations),
        Test::new("instances_not_a_net", &instances::not_a_net),
        Test::new("instances_sizes", &instances::sizes),
        Test::new("instances_implicit_nets", &instances::implicit_nets),
        Test::new("instances_detection", &instances::detection),
        Test::new("instances_parameter_lists", &instances::parameter_lists),
        Test::new("hier_paths_twins", &hier_paths::twins),
        Test::new("hier_paths_blocks", &hier_paths::blocks),
        Test::new("hier_paths_refused", &hier_paths::refused),
        Test::new("hier_paths_generated", &hier_paths::generated),
        Test::new("hier_paths_long_and_wide", &hier_paths::long_and_wide),
        Test::new("hier_paths_arrays", &hier_paths::arrays),
        Test::new("hier_paths_refused_arrays", &hier_paths::refused_arrays),
        Test::new("hier_paths_generated_arrays", &hier_paths::generated_arrays),
        Test::new("hier_paths_long_and_wide_arrays", &hier_paths::long_and_wide_arrays),
        Test::new("hier_paths_vector_branches", &hier_paths::vector_branches),
        Test::new("hier_paths_vector_branches_refused", &hier_paths::vector_branches_refused),
        Test::new("instance_names_scopes", &instance_names::scopes),
        Test::new("instance_names_attributes", &instance_names::attributes),
        Test::new("instance_names_collisions", &instance_names::collisions),
        Test::new("instance_names_generated", &instance_names::generated),
        Test::new("instance_arrays_names", &instance_arrays::names),
        Test::new("instance_arrays_sizes", &instance_arrays::sizes),
        Test::new("instance_arrays_reading", &instance_arrays::reading),
        Test::new("instance_arrays_values", &instance_arrays::values),
        Test::new("instance_arrays_paths", &instance_arrays::paths),
        Test::new("instance_arrays_names_above", &instance_arrays::names_above),
        Test::new("instance_arrays_refused", &instance_arrays::refused),
        Test::new("instance_arrays_parentheses", &instance_arrays::parentheses),
        Test::new("instance_arrays_more", &instance_arrays::more),
        Test::new("instance_arrays_element_names", &instance_arrays::element_names),
        Test::new("instance_arrays_scope_names", &instance_arrays::scope_names),
        Test::new("instance_arrays_block_names", &instance_arrays::block_names),
        Test::new("instance_arrays_inner_names", &instance_arrays::inner_names),
        Test::new("instance_arrays_held_back", &instance_arrays::held_back),
        Test::new("instance_arrays_hidden_ports", &instance_arrays::hidden_ports),
        Test::new("instance_arrays_written_words", &instance_arrays::written_words),
        Test::new("instance_arrays_inner_names_more", &instance_arrays::inner_names_more),
        Test::new("instance_arrays_hidden_ports_more", &instance_arrays::hidden_ports_more),
        Test::new("instance_arrays_made_names", &instance_arrays::made_names),
        Test::new("instance_arrays_no_marks", &instance_arrays::no_marks),
        Test::new("instance_arrays_alias_given", &instance_arrays::alias_given),
        Test::new("instance_arrays_names_in_every_place", &instance_arrays::names_in_every_place),
        Test::new("instance_arrays_paths_into_blocks", &instance_arrays::paths_into_blocks),
        Test::new("instance_arrays_paths_behind_root", &instance_arrays::paths_behind_root),
        Test::new("instance_arrays_bus_bits_by_path", &instance_arrays::bus_bits_by_path),
        Test::new(
            "instance_arrays_bus_bits_named_as_module",
            &instance_arrays::bus_bits_named_as_module
        ),
        Test::new(
            "instance_arrays_bus_bits_named_as_module_more",
            &instance_arrays::bus_bits_named_as_module_more
        ),
        Test::new("instance_arrays_controls", &instance_arrays::controls),
        Test::new("param_dependence_follows", &param_dependence::follows),
        Test::new("param_dependence_range", &param_dependence::range),
        Test::new("param_dependence_access_real", &param_dependence::access_real),
        Test::new("param_dependence_access_given", &param_dependence::access_given),
        Test::new("param_dependence_access_range", &param_dependence::access_range),
        Test::new("param_dependence_access_integer", &param_dependence::access_integer),
        Test::new("param_dependence_access_arrays", &param_dependence::access_arrays),
        Test::new("param_dependence_access_strings", &param_dependence::access_strings),
        Test::new("param_dependence_access_mfactor", &param_dependence::access_mfactor),
        Test::new("param_dependence_access_others", &param_dependence::access_others),
        Test::new("param_dependence_access_null_instance", &param_dependence::access_null_instance),
        Test::new("param_const_accepted", &param_dependence::const_accepted),
        Test::new("param_const_refused", &param_dependence::const_refused),
        Test::new("param_const_reported_at", &param_dependence::const_reported_at),
        Test::new("param_const_function_refused", &param_dependence::const_function_refused),
        Test::new("param_const_function_accepted", &param_dependence::const_function_accepted),
        Test::new("param_const_noarg", &param_dependence::const_noarg),
        Test::new("param_const_array_refused", &param_dependence::const_array_refused),
        Test::new("param_const_array_accepted", &param_dependence::const_array_accepted),
        Test::new("param_const_function_reported_at", &param_dependence::const_function_reported_at),
        Test::new("param_dependence_follows_function", &param_dependence::follows_function),
        Test::new("param_dependence_follows_function_more", &param_dependence::follows_function_more),
        Test::new("param_dependence_follows_function_variable", &param_dependence::follows_function_variable),
        Test::new("param_const_function_variable", &param_dependence::const_function_variable),
        Test::new("param_const_function_loop", &param_dependence::const_function_loop),
        Test::new("param_const_function_fatal", &param_dependence::const_function_fatal),
        Test::new("param_const_function_fatal_places", &param_dependence::const_function_fatal_places),
        Test::new("param_const_function_fatal_review", &param_dependence::const_function_fatal_review),
        Test::new("param_const_function_fatal_stops", &param_dependence::const_function_fatal_stops),
        Test::new("param_const_function_fatal_default", &param_dependence::const_function_fatal_default),
        Test::new("param_const_function_fatal_local", &param_dependence::const_function_fatal_local),
        Test::new("param_const_function_tasks", &param_dependence::const_function_tasks),
        Test::new("param_const_function_init", &param_dependence::const_function_init),
        Test::new("param_const_function_given", &param_dependence::const_function_given),
        Test::new("param_const_function_stopped", &param_dependence::const_function_stopped),
        Test::new("local_params_hidden", &local_params::hidden),
        Test::new("local_params_out_of_range", &local_params::out_of_range),
        Test::new("local_params_by_order", &local_params::by_order),
        Test::new("fatal_paths_every_path_compiles", &fatal_paths::every_path_compiles),
        Test::new("fatal_paths_every_path_in_evaluation", &fatal_paths::every_path_in_evaluation),
        Test::new("fatal_paths_text_with_value", &fatal_paths::text_with_value),
        Test::new("fatal_paths_without_arguments", &fatal_paths::without_arguments),
        Test::new("fatal_else_parameter_check", &fatal_else::parameter_check),
        Test::new("fatal_else_two_tasks", &fatal_else::two_tasks),
        Test::new("fatal_else_in_an_item", &fatal_else::in_an_item),
        Test::new("fatal_else_nested", &fatal_else::nested),
        Test::new("fatal_else_in_a_loop", &fatal_else::in_a_loop),
        Test::new("fatal_else_in_a_function", &fatal_else::in_a_function),
        Test::new("fatal_else_task_taken", &fatal_else::task_taken),
        Test::new("fatal_else_on_a_potential", &fatal_else::on_a_potential),
        Test::new("fatal_else_under_a_potential", &fatal_else::under_a_potential),
        Test::new("arrays_declaration", &arrays::declaration),
        Test::new("arrays_runtime_index", &arrays::runtime_index),
        Test::new("arrays_evaluation_order", &arrays::evaluation_order),
        Test::new("arrays_scopes", &arrays::scopes),
        Test::new("arrays_parameters", &arrays::parameters),
        Test::new("arrays_parameter_scopes", &arrays::parameter_scopes),
        Test::new("arrays_whole_assignment", &arrays::whole_assignment),
        Test::new("arrays_replication", &arrays::replication),
        Test::new("arrays_large", &arrays::large),
        Test::new("arrays_multidim", &arrays::multidim),
        Test::new("genvar_analog_operator", &genvar::analog_operator),
        Test::new("genvar_event_functions", &genvar::event_functions),
        Test::new("genvar_macro_width", &genvar::macro_width),
        Test::new("genvar_instance", &genvar::instance),
        Test::new("repeat_twins", &repeat::twins),
        Test::new("discontinuity", &discontinuity_test),
        Test::new("nested_limit_same_probe", &nested_limit::nested_same_probe),
        Test::new("nested_limit_other_probe", &nested_limit::nested_other_probe),
        Test::new("nested_limit_in_user_function", &nested_limit::nested_in_user_function),
        Test::new("nested_limit_discontinuity", &nested_limit::discontinuity_behind_the_inner_call),
        Test::new("nested_limit_three_deep", &nested_limit::three_deep),
        Test::new("nested_limit_two_in_one_call", &nested_limit::two_in_one_call),
        Test::new("nested_limit_two_statements", &nested_limit::two_statements),
        Test::new("nested_limit_first_argument", &nested_limit::first_argument),
        Test::new("nested_limit_other_branch", &nested_limit::other_branch),
        Test::new("nested_limit_task_in_argument", &nested_limit::task_in_argument),
        Test::new("nested_limit_noise_in_argument", &nested_limit::noise_in_argument),
        Test::new("nested_limit_reversed_probe", &nested_limit::reversed_probe),
        Test::new("nested_limit_flow_probe", &nested_limit::flow_probe),
        Test::new("nested_limit_plain_arguments", &nested_limit::plain_arguments),
        Test::new("nested_limit_flow_outside", &nested_limit::flow_outside),
        Test::new("nested_limit_two_calls_deep", &nested_limit::two_calls_deep),
        Test::new("nested_limit_task_beside_argument", &nested_limit::task_beside_argument),
        Test::new(
            "nested_limit_operator_beside_argument",
            &nested_limit::operator_beside_argument,
        ),
        Test::new("nested_limit_four_arguments", &nested_limit::four_arguments),
        Test::new("nested_limit_dropped_call", &nested_limit::dropped_call),
        Test::new(
            "nested_limit_dropped_call_beside_output",
            &nested_limit::dropped_call_beside_output,
        ),
        Test::new(
            "nested_limit_dropped_by_other_functions",
            &nested_limit::dropped_by_other_functions,
        ),
        Test::new("display_formats", &display::formats),
        Test::new("display_widths", &display::widths),
        Test::new("display_file_and_line", &display::file_and_line),
        Test::new("natures", &natures::tables_test),
        Test::new("random", &random::generators),
        Test::new("random_errors", &random::errors),
        Test::new("random_zero_voltage", &random::zero_voltage),
        Test::new("random_ieee1364", &random::ieee1364),
        Test::new("random_dist_uniform", &random::dist_uniform),
        Test::new("random_dist_normal", &random::dist_normal),
        Test::new("random_dist_other", &random::dist_other),
        Test::new("random_rdist_uniform", &random::rdist_uniform),
        Test::new("random_rdist_normal", &random::rdist_normal),
        Test::new("random_rdist_other", &random::rdist_other),
        Test::new("random_param_range", &random::param_range),
        Test::new("random_param_range_functions", &random::param_range_functions),
        Test::new("bus_port_dac", &bus_port_dac_test),
        Test::new("string_variable_default", &string_variable_default_test),
        Test::new("string_outputs_empty_after_setup", &string_outputs::empty_after_setup),
        Test::new(
            "string_outputs_empty_after_setup_without_new_hidden_state",
            &string_outputs::empty_after_setup_without_new_hidden_state,
        ),
        Test::new(
            "string_outputs_empty_after_fatal_in_first_evaluation",
            &string_outputs::empty_after_fatal_in_first_evaluation,
        ),
        Test::new(
            "string_outputs_empty_after_fatal_in_the_setup",
            &string_outputs::empty_after_fatal_in_the_setup,
        ),
        Test::new(
            "string_outputs_text_stays_after_a_later_setup",
            &string_outputs::text_stays_after_a_later_setup,
        ),
        Test::new("string_outputs_text_of_an_evaluation", &string_outputs::text_of_an_evaluation),
        Test::new("string_outputs_constant_and_parameter", &string_outputs::constant_and_parameter),
        Test::new("hierarchy_bus_slices", &hierarchy_bus_slices_test),
        Test::new("hierarchy_variable_width_slices", &hierarchy_variable_width_slices_test),
        Test::new("jacobian_const", &jacobian_const::flags_test),
        Test::new("laplace_nd", &laplace::nd),
        Test::new("laplace_nd_array_vars", &laplace::nd_array_vars),
        Test::new("laplace_nd_array_params", &laplace::nd_array_params),
        Test::new("laplace_zp_array_params", &laplace::zp_array_params),
        Test::new("laplace_nd_int_coeffs", &laplace::nd_int_coeffs),
        Test::new("laplace_zp_int_roots", &laplace::zp_int_roots),
        Test::new("laplace_zp_real", &laplace::zp_real),
        Test::new("laplace_zp_complex", &laplace::zp_complex),
        Test::new("laplace_zp_origin_zero", &laplace::zp_origin_zero),
        Test::new("laplace_np", &laplace::np),
        Test::new("laplace_zd", &laplace::zd),
        Test::new("laplace_zp_param_roots", &laplace::zp_param_roots),
        Test::new("laplace_zp_param_origin", &laplace::zp_param_origin),
        Test::new("laplace_nd_more_zeros", &laplace::nd_more_zeros),
        Test::new("laplace_nd_more_zeros_2", &laplace::nd_more_zeros_2),
        Test::new("laplace_zd_no_poles", &laplace::zd_no_poles),
        Test::new("laplace_nd_zero_top", &laplace::nd_zero_top),
        Test::new("laplace_nd_zero_top_den", &laplace::nd_zero_top_den),
        Test::new("laplace_zp_null_zeros", &laplace::zp_null_zeros),
        Test::new("laplace_zd_null_zeros", &laplace::zd_null_zeros),
        Test::new("table_model_one_input", &table_model::one_input),
        Test::new("table_model_error_ends", &table_model::error_ends),
        Test::new("table_model_two_inputs", &table_model::two_inputs),
        Test::new("table_model_three_inputs", &table_model::three_inputs),
        Test::new("table_model_data_sources", &table_model::data_sources),
        Test::new("table_model_captured_once", &table_model::captured_once),
        Test::new("table_model_samples_of_the_setup", &table_model::samples_of_the_setup),
        Test::new("table_model_derivatives", &table_model::derivatives_of_derivatives),
        Test::new("table_model_inputs_of_the_setup", &table_model::inputs_of_the_setup),
        Test::new("table_model_bad_samples", &table_model::bad_samples),
        Test::new("table_model_bad_samples_stay", &table_model::bad_samples_stay),
        Test::new("table_model_one_instance", &table_model::one_instance),
        Test::new("table_model_third_derivative", &table_model::third_derivative),
        Test::new("table_model_no_numbers", &table_model::inputs_that_are_no_numbers),
        Test::new("table_model_sizes", &table_model::sizes),
        Test::new("table_model_message", &table_model::the_call_in_a_message),
        Test::new("table_model_message_numbers", &table_model::the_numbers_in_a_message),
        Test::new("table_file_one_input", &table_model::files::one_input),
        Test::new("table_file_text", &table_model::files::text_of_a_file),
        Test::new("table_file_standard", &table_model::files::the_example_of_the_standard),
        Test::new("table_file_columns", &table_model::files::columns),
        Test::new("table_file_splines", &table_model::files::splines_through_isolines),
        Test::new("table_file_parameter", &table_model::files::name_from_a_parameter),
        Test::new("table_file_captured_once", &table_model::files::captured_once),
        Test::new("table_file_read_once", &table_model::files::read_once_for_a_setup),
        Test::new("table_file_bad_files", &table_model::files::bad_files),
        Test::new("table_file_setup", &table_model::files::look_ups_of_the_setup),
        Test::new("table_file_at_once", &table_model::files::instances_at_once),
        Test::new("table_file_sizes", &table_model::files::sizes),
        Test::new("table_file_quadratic", &table_model::files::quadratic),
        Test::new("table_quadratic_one_input", &table_model::quadratic::one_input),
        Test::new("table_quadratic_ends", &table_model::quadratic::ends_and_no_numbers),
        Test::new("table_quadratic_inputs", &table_model::quadratic::several_inputs),
        Test::new("table_quadratic_derivatives", &table_model::quadratic::derivatives),
        Test::new("table_quadratic_mirror", &table_model::quadratic::in_a_mirror),
        Test::new("table_quadratic_sizes", &table_model::quadratic::sizes),
        Test::new("noise_table_values", &noise_table::values),
        Test::new("noise_table_standard", &noise_table::standard),
        Test::new("noise_table_data_sources", &noise_table::data_sources),
        Test::new("noise_table_twins", &noise_table::twins),
        Test::new("noise_table_one_instance", &noise_table::one_instance),
        Test::new("noise_table_files", &noise_table::files),
        Test::new("noise_table_bad_tables", &noise_table::bad_tables),
        Test::new("noise_table_not_compiled", &noise_table::not_compiled),
        Test::new("noise_table_other_analyses", &noise_table::other_analyses),
        Test::new("noise_table_descriptor", &noise_table::descriptor),
        Test::new("noise_table_sizes", &noise_table::sizes),
        Test::new("vector_branch_flow_contributions", &vector_branch::flow_contributions),
        Test::new("vector_branch_standard_example", &vector_branch::standard_example),
        Test::new("vector_branch_scalar_and_ground", &vector_branch::scalar_and_ground),
        Test::new("vector_branch_potential_contributions", &vector_branch::potential_contributions),
        Test::new("vector_branch_beside_an_instance", &vector_branch::beside_an_instance),
        Test::new("vector_branch_ranges_and_names", &vector_branch::ranges_and_names),
        Test::new("vector_branch_switch_and_noise", &vector_branch::switch_and_noise),
        Test::new("vector_branch_not_supported", &vector_branch::not_supported),
        Test::new("vector_branch_refused_in_an_instance", &vector_branch::refused_in_an_instance),
        Test::new("vector_branch_in_an_instance", &vector_branch::in_an_instance),
        Test::new("vector_branch_in_an_instance_tied", &vector_branch::in_an_instance_tied),
        Test::new("vector_branch_in_an_instance_sizes", &vector_branch::in_an_instance_sizes),
        Test::new("vector_branch_potential_in_an_instance", &vector_branch::potential_in_an_instance),
        Test::new("vector_branch_in_an_instance_across_a_tie", &vector_branch::in_an_instance_across_a_tie),
        Test::new("vector_branch_net_named_refused", &vector_branch::net_named_refused),
        Test::new("vector_branch_port_branch_element_by_a_path", &vector_branch::port_branch_element_by_a_path),
        Test::new("vector_branch_part_and_named_range", &vector_branch::part_and_named_range),
        Test::new("vector_branch_part_bounds_by_operators", &vector_branch::part_bounds_by_operators),
        Test::new("vector_branch_part_bounds_at_a_port", &vector_branch::part_bounds_at_a_port),
        Test::new("vector_branch_bit_index_at_a_port", &vector_branch::bit_index_at_a_port),
        Test::new("vector_branch_bit_index_at_a_port_of_a_loop", &vector_branch::bit_index_at_a_port_of_a_loop),
        Test::new("vector_branch_replication_constant_by_operators", &vector_branch::replication_constant_by_operators),
        Test::new("vector_branch_declaration_forms", &vector_branch::declaration_forms),
        Test::new("vector_branch_port_branch_of_a_bus_port", &vector_branch::port_branch_of_a_bus_port),
        Test::new("vector_branch_mfactor", &vector_branch::mfactor),
        Test::new("vector_branch_ddt", &vector_branch::ddt_on_an_element),
        Test::new("vector_branch_potential_of_zero", &vector_branch::potential_of_zero),
        Test::new("vector_branch_noise_in_an_instance", &vector_branch::noise_in_an_instance),
        Test::new("root_name_items", &root_name::items),
        Test::new("root_name_instances", &root_name::instances),
        Test::new("root_name_many", &root_name::many),
        Test::new("root_name_refused", &root_name::refused),
        Test::new("root_name_controls", &root_name::controls),
        Test::new("first_value_loops", &first_value::loops),
        Test::new("first_value_function_variables", &first_value::function_variables),
        Test::new("first_value_conditions", &first_value::conditions),
        Test::new("first_value_analog_block_calls", &first_value::analog_block_calls),
        Test::new("first_value_many", &first_value::many),
        Test::new("first_value_instances", &first_value::instances),
        Test::new("first_value_controls", &first_value::controls),
        Test::new("first_value_refused", &first_value::refused),
        Test::new("function_params_values", &function_params::values),
        Test::new("function_params_scope", &function_params::scope),
        Test::new("function_params_called_from", &function_params::called_from),
        Test::new("function_params_many", &function_params::many),
        Test::new("function_params_instances", &function_params::instances),
        Test::new("function_params_out_of_range", &function_params::out_of_range),
        Test::new("function_params_refused", &function_params::refused),
        Test::new("function_params_controls", &function_params::controls),
        Test::new("nature_attrs_values", &nature_attrs::values),
        Test::new("nature_attrs_nets", &nature_attrs::nets),
        Test::new("nature_attrs_places", &nature_attrs::places),
        Test::new("nature_attrs_many", &nature_attrs::many),
        Test::new("nature_attrs_instances", &nature_attrs::instances),
        Test::new("nature_attrs_controls", &nature_attrs::controls),
        Test::new("nature_attrs_refused", &nature_attrs::refused),
        Test::new("attr_instances_places", &attr_instances::places),
        Test::new("attr_instances_many", &attr_instances::many),
        Test::new("attr_instances_instances", &attr_instances::instances),
        Test::new("attr_instances_standard", &attr_instances::standard),
        Test::new("attr_instances_controls", &attr_instances::controls),
        Test::new("based_numbers_values", &based_numbers::values),
        Test::new("based_numbers_places", &based_numbers::places),
        Test::new("based_numbers_many", &based_numbers::many),
        Test::new("based_numbers_instances", &based_numbers::instances),
        Test::new("based_numbers_standard", &based_numbers::standard),
        Test::new("based_numbers_controls", &based_numbers::controls),
        Test::new("based_numbers_refused", &based_numbers::refused),
        Test::new("based_numbers_bus_bits", &based_numbers::bus_bits),
        Test::new("based_numbers_bus_paths", &based_numbers::bus_paths),
        Test::new("based_numbers_conditional", &based_numbers::conditional),
        Test::new("based_numbers_minus_of_the_least", &based_numbers::minus_of_the_least),
        Test::new("file_tasks_hisim_form", &file_tasks::hisim_form),
        Test::new("file_tasks_kinds", &file_tasks::kinds),
        Test::new("file_tasks_formats", &file_tasks::formats),
        Test::new("file_tasks_types", &file_tasks::types),
        Test::new("file_tasks_names", &file_tasks::names),
        Test::new("file_tasks_events", &file_tasks::events),
        Test::new("file_tasks_descriptors", &file_tasks::descriptors),
        Test::new("file_tasks_places", &file_tasks::places),
        Test::new("file_tasks_counts", &file_tasks::counts),
        Test::new("file_tasks_entries_unset", &file_tasks::entries_unset),
        Test::new("file_tasks_symbols", &file_tasks::symbols),
        Test::new("file_tasks_handles", &file_tasks::handles),
        Test::new("percent_m_names", &percent_m::names),
        Test::new("percent_m_escaped", &percent_m::escaped),
        Test::new("percent_m_instances", &percent_m::instances),
        Test::new("percent_m_file_tasks", &percent_m::file_tasks),
        Test::new("percent_m_setup", &percent_m::setup),
        Test::new("percent_m_defaults", &percent_m::defaults),
        Test::new("percent_m_no_paras", &percent_m::no_paras),
        Test::new("percent_m_places", &percent_m::places),
        Test::new("percent_m_beside_simparam_str", &percent_m::beside_simparam_str),
        Test::new("percent_m_counts", &percent_m::counts),
        Test::new("percent_m_kinds", &percent_m::kinds),
        Test::new("percent_m_among_conversions", &percent_m::among_conversions),
        Test::new("percent_m_width_refused", &percent_m::width_refused),
        Test::new("percent_m_levels_examples", &percent_m::levels::examples),
        Test::new("percent_m_levels_blocks", &percent_m::levels::blocks),
        Test::new("percent_m_levels_functions", &percent_m::levels::functions),
        Test::new("percent_m_levels_defaults", &percent_m::levels::defaults),
        Test::new("percent_m_levels_instances", &percent_m::levels::instances),
        Test::new("percent_m_levels_user_names", &percent_m::levels::user_names),
        Test::new("percent_m_levels_escaped", &percent_m::levels::escaped),
        Test::new("percent_m_levels_counts", &percent_m::levels::counts),
        Test::new("percent_m_levels_directives", &percent_m::levels::directives),
        Test::new("percent_m_levels_renamed", &percent_m::levels::renamed),
        Test::new("percent_m_levels_twins", &percent_m::levels::twins),
        Test::new("monitor_values", &monitor::values),
        Test::new("monitor_values_unset", &monitor::values_unset),
        Test::new("monitor_lists", &monitor::lists),
        Test::new("monitor_lists_unset", &monitor::lists_unset),
        Test::new("monitor_time", &monitor::time),
        Test::new("monitor_time_unset", &monitor::time_unset),
        Test::new("monitor_bits", &monitor::bits),
        Test::new("monitor_bits_unset", &monitor::bits_unset),
        Test::new("monitor_sites", &monitor::sites),
        Test::new("monitor_sites_unset", &monitor::sites_unset),
        Test::new("monitor_sites_again", &monitor::sites_again),
        Test::new("monitor_events", &monitor::events),
        Test::new("monitor_events_unset", &monitor::events_unset),
        Test::new("monitor_constants", &monitor::constants),
        Test::new("monitor_mixed", &monitor::mixed),
        Test::new("monitor_mixed_unset", &monitor::mixed_unset),
        Test::new("monitor_beside", &monitor::beside),
        Test::new("monitor_beside_unset", &monitor::beside_unset),
        Test::new("monitor_twins", &monitor::twins),
        Test::new("monitor_twins_unset", &monitor::twins_unset),
        Test::new("monitor_counts", &monitor::counts),
        Test::new("monitor_counts_unset", &monitor::counts_unset),
        Test::new("monitor_handles", &monitor::handles),
        Test::new("monitor_handles_unset", &monitor::handles_unset),
        Test::new("monitor_entries", &monitor::entries),
        Test::new("monitor_entries_unset", &monitor::entries_unset),
        Test::new("monitor_symbols", &monitor::symbols),
        Test::new("monitor_sweep", &monitor::sweep),
        Test::new("monitor_sweep_unset", &monitor::sweep_unset),
        Test::new("swrite_formats", &swrite::formats),
        Test::new("swrite_texts", &swrite::texts),
        Test::new("swrite_lengths", &swrite::lengths),
        Test::new("swrite_values", &swrite::values),
        Test::new("swrite_destinations", &swrite::destinations),
        Test::new("swrite_places", &swrite::places),
        Test::new("swrite_ownership", &swrite::ownership),
        Test::new("swrite_state", &swrite::state),
        Test::new("swrite_threads", &swrite::threads),
        Test::new("swrite_unread", &swrite::unread),
        Test::new("swrite_file_name", &swrite::file_name),
        Test::new("swrite_nulls", &swrite::nulls),
        Test::new("swrite_owners", &swrite::owners),
        Test::new("sscanf_table", &sscanf::table),
        Test::new("sscanf_numbers", &sscanf::numbers),
        Test::new("sscanf_numbers_slow", &sscanf::numbers_slow),
        Test::new("sscanf_destinations", &sscanf::destinations),
        Test::new("sscanf_places", &sscanf::places),
        Test::new("sscanf_kept", &sscanf::kept),
        Test::new("sscanf_order", &sscanf::order),
        Test::new("sscanf_lengths", &sscanf::lengths),
        Test::new("sscanf_owners", &sscanf::owners),
        Test::new("sscanf_threads", &sscanf::threads),
        Test::new("sscanf_unread", &sscanf::unread),
        Test::new("sscanf_locale", &sscanf::locale),
        Test::new("sscanf_supply", &sscanf::supply),
        Test::new("locale_table_read", &locale::table_read),
        Test::new("locale_table_forms", &locale::table_forms),
        Test::new("locale_display", &locale::display),
        Test::new("locale_round_trip", &locale::round_trip),
        Test::new("locale_round_trip_slow", &locale::round_trip_slow),
        Test::new("locale_table_message", &locale::table_message),
        Test::new("fmt_edges", &real_fmt::edges),
        Test::new("fmt_differential", &real_fmt::differential),
        Test::new("fmt_differential_slow", &real_fmt::differential_slow),
        Test::new("fmt_threads", &real_fmt::threads),
        Test::new("fmt_unread", &real_fmt::unread),
        Test::new("siminit_default", &siminit::default),
        Test::new("siminit_setup_value", &siminit::setup_value),
        Test::new("siminit_event_kept", &siminit::event_kept),
        Test::new("siminit_str", &siminit::string),
        Test::new("siminit_swrite", &siminit::swrite),
        Test::new("siminit_first_value", &siminit::first_value),
        Test::new("siminit_not_merged", &siminit::not_merged),
        Test::new("siminit_first_value_not_merged", &siminit::first_value_not_merged),
        Test::new("siminit_param_twin", &siminit::param_twin),
        Test::new("siminit_not_kept", &siminit::not_kept),
        Test::new("siminit_compact_same", &siminit::compact_same),
        Test::new("siminit_unknown", &siminit::unknown),
        Test::new("siminit_display", &siminit::display),
        Test::new("siminit_again", &siminit::again),
        Test::new("siminit_places", &siminit::places),
        Test::new("siminit_q1_sources", &siminit::q1_sources),
        Test::new("siminit_two_modules", &siminit::two_modules),
        Test::new("siminit_table", &siminit::table),
        Test::new("siminit_table_of_setup", &siminit::table_of_setup),
        Test::new("siminit_setup_text", &siminit::setup_text),
        Test::new("siminit_no_initial_value", &siminit::no_initial_value),
        Test::new("siminit_block_value", &siminit::block_value),
        Test::new("simstr_places", &simstr::places),
        Test::new("simstr_long", &simstr::long),
        Test::new("simstr_different", &simstr::different),
        Test::new("simstr_repeated", &simstr::repeated),
        Test::new("simstr_million", &simstr::million),
        Test::new("simstr_threads", &simstr::threads),
        Test::new("simstr_two_modules", &simstr::two_modules),
        Test::new("simstr_below", &simstr::below),
        Test::new("simstr_as_before", &simstr::as_before),
        Test::new("simstr_shared", &simstr::shared),
        Test::new("simstr_alternate", &simstr::alternate),
        Test::new("simstr_in_place", &simstr::in_place),
        Test::new("simstr_threads_shared", &simstr::threads_shared),
        Test::new("simstr_same_place", &simstr::same_place),
        Test::new("simstr_rotation", &simstr::rotation),
        Test::new("simstr_threads_index", &simstr::threads_index),
        Test::new("simstr_no_memory", &simstr::no_memory),
        Test::new("simstr_lengths", &simstr::lengths),
        Test::new("simstr_null_text", &simstr::null_text)
    ]
}
