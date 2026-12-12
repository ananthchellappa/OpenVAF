//! Arrays of variables (Verilog-AMS 2023, 3.2, 4.2.14, 5.7).
//!
//! "Arrays of integers can be declared using a range which defines the upper and lower
//! indices of the array. Both indices shall be constant expressions and shall evaluate to a
//! positive integer, a negative integer, or zero (0)." (3.2), with the examples
//! `integer a[1:64];` and `real gain_factor[1:30];`. An element is assigned and read as
//! `variable_identifier [ analog_expression ]` (Syntax 5-7).
//!
//! An array is taken apart when the module is compiled: every element is a variable of its
//! own. So a module with arrays and constant indices is the module with the elements
//! written out as single variables ([`declaration`]). An index that is only known at run
//! time selects among the elements ([`runtime_index`]); it and the assigned value are
//! computed before any element changes ([`evaluation_order`]). An array can be declared in
//! a named block and in an analog function, can hold strings and can have an element as an
//! output argument ([`scopes`]).
//!
//! Arrays of parameters (3.4.4): "It requires these arrays be initialized in their
//! definitions and allows overriding their values, as with other parameter types.", with the
//! example `parameter real poles[0:3] = '{ 1.0, 3.198, 4.554, 2.00 };`. In the module every
//! element is a parameter of its own; to the simulator the array is one parameter with as
//! many values as it has elements ([`parameters`]). An analog function reads the array
//! parameters of its module, a named block can declare one, and an alias names the array
//! ([`parameter_scopes`]).
//!
//! An array variable is assigned as a whole from an assignment pattern or from another
//! array of the same size (4.2.14, 5.7): `measurements = '{a,b,c};`, `A = B;`
//! ([`whole_assignment`]). In an assignment pattern a list of values can stand several
//! times: `'{ 5{0.0} }` ([`replication`]).
//!
//! What an array costs the compiler grows with the number of its elements, and an array
//! that is used with an index known only at run time has a limit of its own ([`large`]).
//!
//! An array can have more than one range (3.2: `integer flag_array[0:8][0:3];`, `real
//! vtable[0:16][0:7][0:64];`, and 3.4.8 for a parameter): an element has one index for each
//! range, and a pattern for the array is a pattern of patterns ([`multidim`]).

use camino::Utf8PathBuf;
use mini_harness::Result;

use crate::compile_and_load_modules;
use crate::load::{
    osdi_str, EvalFlags, OsdiDescriptor, PARA_KIND_INST, PARA_KIND_MASK, PARA_KIND_MODEL,
    PARA_TY_INT, PARA_TY_MASK, PARA_TY_REAL,
};
use crate::mock_sim::MockSimulation;

fn module(libs: &'static [OsdiDescriptor], name: &str) -> &'static OsdiDescriptor {
    libs.iter()
        .find(|desc| unsafe { osdi_str(desc.name) } == name)
        .unwrap_or_else(|| panic!("module {name} was compiled"))
}

/// The current from `a` to `b` and its derivative by the voltage at `a`, with `b` at 0.
fn current(desc: &'static OsdiDescriptor, params: &[(&str, i32)], v: f64) -> Result<(f64, f64)> {
    let model = desc.new_model();
    for &(name, val) in params {
        model.set_int_param(desc.param_id(name), val);
    }
    model.process_params()?;
    let mut instance = model.new_instance();
    let mut sim = instance.mock_simulation(&model, desc.num_terminals, 300.0)?;
    sim.set_voltage("a", v);
    sim.set_voltage("b", 0.0);
    instance.eval(&model, &mut sim, EvalFlags::ANALYSIS_DC);
    instance.load_dae(&model, &mut sim);
    Ok((sim.read_residual("a").0, sim.read_jacobian("a", "a").0))
}

fn close(val: f64, expected: f64) -> bool {
    (val - expected).abs() <= 1e-12 * expected.abs().max(1e-30)
}

// The declarations of the standard: a range behind the name, a range that descends, a
// negative bound, initial values, an array and a scalar in one declaration. With constant
// indices (a genvar is one) the module is its twin with single variables: same
// descriptor, same numbers bit for bit.
pub fn declaration() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    const SRC: &str = r#"`include "disciplines.vams"
module arr_decl(a, b);
    inout a, b;
    electrical a, b;
    parameter real g0 = 1m;
    real g[0:2] = '{1.0, 2.0, 4.0};
    real w[3:1];
    integer n[-1:1] = '{3, 5, 7}, k;
    genvar i;
    analog begin
        k = n[-1] + n[0];
        for (i = 1; i <= 3; i = i + 1)
            w[i] = g[i-1]*g0*i;
        w[2] = w[2] + n[1]*g0;
        I(a, b) <+ (w[1] + w[2] + w[3])*V(a, b) + k*g0*V(a, b)*V(a, b);
    end
endmodule

module arr_decl_ref(a, b);
    inout a, b;
    electrical a, b;
    parameter real g0 = 1m;
    real g_0 = 1.0, g_1 = 2.0, g_2 = 4.0;
    real w_3, w_2, w_1;
    integer n_m1 = 3, n_0 = 5, n_1 = 7, k;
    analog begin
        k = n_m1 + n_0;
        w_1 = g_0*g0*1;
        w_2 = g_1*g0*2;
        w_3 = g_2*g0*3;
        w_2 = w_2 + n_1*g0;
        I(a, b) <+ (w_1 + w_2 + w_3)*V(a, b) + k*g0*V(a, b)*V(a, b);
    end
endmodule
"#;
    let tmp_dir = Utf8PathBuf::try_from(std::env::temp_dir())?;
    for compact in [false, true] {
        let root_file = tmp_dir.join(format!("openvaf_arrays_decl_compact_{compact}_test.va"));
        std::fs::write(&root_file, SRC)?;
        let libs = compile_and_load_modules(&root_file, compact);
        assert_eq!(libs.len(), 2);
        let (arrays, twin) = (module(libs, "arr_decl"), module(libs, "arr_decl_ref"));
        assert_eq!(format!("{arrays:?}"), format!("{twin:?}"), "compact={compact}");
        assert_eq!(arrays.instance_size, twin.instance_size, "compact={compact}");
        assert_eq!(arrays.model_size, twin.model_size, "compact={compact}");
        for v in [0.5, -0.25, 3.0] {
            let (i, g) = current(arrays, &[], v)?;
            // w = 1 mS, 4 mS + 7 mS, 12 mS and k = 3 + 5
            assert!(close(i, 24e-3 * v + 8e-3 * v * v), "compact={compact} v={v}: {i:e}");
            assert!(close(g, 24e-3 + 16e-3 * v), "compact={compact} v={v}: {g:e}");
            let (i_twin, g_twin) = current(twin, &[], v)?;
            assert_eq!(i.to_bits(), i_twin.to_bits(), "compact={compact} v={v}");
            assert_eq!(g.to_bits(), g_twin.to_bits(), "compact={compact} v={v}");
        }
    }
    Ok(())
}

// An index that is known only when the module runs: the variable of a loop, a parameter,
// an expression. The derivative passes through the element. An index outside of the range
// writes nothing and reads 0 (what IEEE Std 1800 gives for a fixed-size array; the standard
// says that its array assignments "are a subset of the requirements of IEEE Std 1800").
pub fn runtime_index() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    const SRC: &str = r#"`include "disciplines.vams"
module arr_dyn(a, b);
    inout a, b;
    electrical a, b;
    parameter integer sel = 1 from [-2:6];
    real g[0:3];
    integer cnt[1:2];
    integer i;
    analog begin
        for (i = 0; i < 4; i = i + 1)
            g[i] = (i + 1)*1m*V(a, b);
        g[sel] = g[sel] + 0.5m*V(a, b)*V(a, b);
        cnt[1] = 0;
        cnt[2] = 0;
        cnt[(sel > 1) + 1] = 7;
        I(a, b) <+ g[0] + 2*g[1] + 3*g[2] + 4*g[3] + 10*g[sel] + cnt[1]*1u + cnt[2]*1n;
    end
endmodule

module arr_dyn_ref(a, b);
    inout a, b;
    electrical a, b;
    parameter integer sel = 1 from [-2:6];
    real g0, g1, g2, g3, gs;
    integer c1, c2;
    analog begin
        g0 = 1*1m*V(a, b);
        g1 = 2*1m*V(a, b);
        g2 = 3*1m*V(a, b);
        g3 = 4*1m*V(a, b);
        if (sel == 0)
            g0 = g0 + 0.5m*V(a, b)*V(a, b);
        else if (sel == 1)
            g1 = g1 + 0.5m*V(a, b)*V(a, b);
        else if (sel == 2)
            g2 = g2 + 0.5m*V(a, b)*V(a, b);
        else if (sel == 3)
            g3 = g3 + 0.5m*V(a, b)*V(a, b);
        c1 = 0;
        c2 = 0;
        if (sel > 1)
            c2 = 7;
        else
            c1 = 7;
        gs = 0;
        if (sel == 0)
            gs = g0;
        else if (sel == 1)
            gs = g1;
        else if (sel == 2)
            gs = g2;
        else if (sel == 3)
            gs = g3;
        I(a, b) <+ g0 + 2*g1 + 3*g2 + 4*g3 + 10*gs + c1*1u + c2*1n;
    end
endmodule
"#;
    let tmp_dir = Utf8PathBuf::try_from(std::env::temp_dir())?;
    for compact in [false, true] {
        let root_file = tmp_dir.join(format!("openvaf_arrays_dyn_compact_{compact}_test.va"));
        std::fs::write(&root_file, SRC)?;
        let libs = compile_and_load_modules(&root_file, compact);
        assert_eq!(libs.len(), 2);
        let (arrays, twin) = (module(libs, "arr_dyn"), module(libs, "arr_dyn_ref"));
        for sel in -2..=6 {
            for v in [0.5, -0.25, 3.0] {
                let (i, g) = current(arrays, &[("sel", sel)], v)?;
                let s = f64::from(sel + 1);
                let (mut i_exp, mut g_exp) = (30e-3 * v, 30e-3);
                if (0..=3).contains(&sel) {
                    i_exp += s * 0.5e-3 * v * v + 10.0 * (s * 1e-3 * v + 0.5e-3 * v * v);
                    g_exp += s * 1e-3 * v + 10.0 * (s * 1e-3 + 1e-3 * v);
                }
                i_exp += if sel > 1 { 7e-9 } else { 7e-6 };
                let at = format!("compact={compact} sel={sel} v={v}");
                assert!(close(i, i_exp), "{at}: {i:e} for {i_exp:e}");
                assert!(close(g, g_exp), "{at}: {g:e} for {g_exp:e}");
                let (i_twin, g_twin) = current(twin, &[("sel", sel)], v)?;
                assert!(close(i, i_twin), "{at}: {i:e} and the twin's {i_twin:e}");
                assert!(close(g, g_twin), "{at}: {g:e} and the twin's {g_twin:e}");
            }
        }
    }
    Ok(())
}

// An assignment to an element computes the index and the value first and changes one
// element then: `n[n[0]] = 1` with `n[0]` 0 sets `n[0]` and not `n[1]` as well, and a pass
// of a loop reads what the pass before it wrote.
pub fn evaluation_order() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    const SRC: &str = r#"`include "disciplines.vams"
module arr_order(a, b);
    inout a, b;
    electrical a, b;
    parameter integer first = 0 from [0:2];
    integer n[0:2];
    real x[0:3];
    integer i;
    analog begin
        n[0] = first;
        n[1] = 2;
        n[2] = 0;
        n[n[0]] = 1;
        x[0] = V(a, b);
        for (i = 1; i < 4; i = i + 1)
            x[i] = x[i-1] + i*V(a, b);
        x[n[1]] = x[n[1]]*x[n[1] - 1];
        I(a, b) <+ 1m*(x[0] + x[1] + x[2] + x[3]) + 1u*(n[0] + 10*n[1] + 100*n[2]);
    end
endmodule
"#;
    let tmp_dir = Utf8PathBuf::try_from(std::env::temp_dir())?;
    for compact in [false, true] {
        let root_file = tmp_dir.join(format!("openvaf_arrays_order_compact_{compact}_test.va"));
        std::fs::write(&root_file, SRC)?;
        let libs = compile_and_load_modules(&root_file, compact);
        let desc = module(libs, "arr_order");
        // x = V, 2 V, 4 V, 7 V before the last assignment
        for (first, n, lin, quad) in
            [(0, 21e-6, 10e-3, 8e-3), (1, 11e-6, 12e-3, 2e-3), (2, 122e-6, 10e-3, 8e-3)]
        {
            for v in [0.5, -0.25, 3.0] {
                let (i, g) = current(desc, &[("first", first)], v)?;
                let at = format!("compact={compact} first={first} v={v}");
                let i_exp = lin * v + quad * v * v + n;
                assert!(close(i, i_exp), "{at}: {i:e} for {i_exp:e}");
                assert!(close(g, lin + 2.0 * quad * v), "{at}: {g:e}");
            }
        }
    }
    Ok(())
}

// An array of a named block, an array of an analog function that is indexed with an
// argument, an array of strings, and an element that is selected at run time as the output
// argument of a function: the index is that of the call, and the assignment of the
// statement comes after the function has written its output.
pub fn scopes() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    const SRC: &str = r#"`include "disciplines.vams"
module arr_scopes(a, b);
    inout a, b;
    electrical a, b;
    parameter integer sel = 0 from [0:2];
    real acc[0:2];
    string name[0:1] = '{"lo", "hi"};
    analog function real weight;
        input k;
        output twice;
        integer k;
        real twice;
        real w[1:3];
        begin
            w[1] = 1.0;
            w[2] = 10.0;
            w[3] = 100.0;
            twice = 2*w[k];
            weight = w[k];
        end
    endfunction
    analog begin
        begin : blk
            real tmp[0:1];
            tmp[0] = V(a, b);
            tmp[1] = 2*tmp[0];
            acc[0] = tmp[1];
        end
        acc[1] = weight(sel + 1, acc[sel]);
        acc[2] = (name[sel > 0] == "hi") ? 5.0 : 7.0;
        I(a, b) <+ 1m*(acc[0] + acc[1] + acc[2]);
    end
endmodule
"#;
    let tmp_dir = Utf8PathBuf::try_from(std::env::temp_dir())?;
    for compact in [false, true] {
        let root_file = tmp_dir.join(format!("openvaf_arrays_scopes_compact_{compact}_test.va"));
        std::fs::write(&root_file, SRC)?;
        let libs = compile_and_load_modules(&root_file, compact);
        let desc = module(libs, "arr_scopes");
        // sel = 0: the function writes acc[0] = 2, then acc[1] = 1; "lo"
        // sel = 1: the function writes acc[1] = 20, then acc[1] = 10; "hi"
        // sel = 2: the function writes acc[2] = 200, then acc[1] = 100, then acc[2] = 5
        for (sel, constant, slope) in [(0, 10e-3, 0.0), (1, 15e-3, 2e-3), (2, 105e-3, 2e-3)] {
            for v in [0.5, -0.25, 3.0] {
                let (i, g) = current(desc, &[("sel", sel)], v)?;
                let at = format!("compact={compact} sel={sel} v={v}");
                let i_exp: f64 = constant + slope * v;
                assert!(close(i, i_exp), "{at}: {i:e} for {i_exp:e}");
                assert!((g - slope).abs() <= 1e-15, "{at}: {g:e} for {slope:e}");
            }
        }
    }
    Ok(())
}

/// What a test sets of the parameters of `arr_par`. The values of an array are in the order
/// of its range, from the left bound to the right one.
#[derive(Clone, Copy, Default)]
struct ParValues {
    g: Option<[f64; 4]>,
    w: Option<[i32; 3]>,
    k_model: Option<[f64; 2]>,
    k_instance: Option<[f64; 2]>,
    sel: i32,
}

impl ParValues {
    /// The current of `arr_par` from `a` to `b` and its derivative by the voltage at `a`
    fn expected(&self, v: f64) -> (f64, f64) {
        let g = self.g.unwrap_or([1e-3, 2e-3, 3e-3, 4e-3]);
        // w[2:0]: the first value is that of w[2]
        let w = self.w.unwrap_or([4, 2, 1]);
        let (w2, w1, w0) = (f64::from(w[0]), f64::from(w[1]), f64::from(w[2]));
        let k = self.k_instance.or(self.k_model).unwrap_or([1.0, 0.5]);
        let g_sel = if (0..=3).contains(&self.sel) { g[self.sel as usize] } else { 0.0 };
        let w_sel =
            if (0..=2).contains(&self.sel) { f64::from(w[2 - self.sel as usize]) } else { 0.0 };
        let (twice, half1) = (2.0 * g[1], 0.25);
        let slope = g[0]
            + 10.0 * g_sel
            + (w2 + 10.0 * w1 + 100.0 * w0 + 1000.0 * w_sel) * 1e-6
            + (k[0] + 3.0 * k[1]) * 1e-9
            + twice * half1;
        let given_g = if self.g.is_some() { 1e-6 } else { 0.0 };
        let given_k = if self.k_instance.is_some() || self.k_model.is_some() { 2e-6 } else { 0.0 };
        (slope * v + g[3] * v * v + given_g + given_k, slope + 2.0 * g[3] * v)
    }

    /// What the module gives: the current and its derivative as [`ParValues::expected`]
    fn current(&self, desc: &'static OsdiDescriptor, v: f64) -> Result<(f64, f64)> {
        let model = desc.new_model();
        if let Some(g) = self.g {
            model.set_real_array_param(desc.param_id("g"), &g);
        }
        if let Some(w) = self.w {
            model.set_int_array_param(desc.param_id("w"), &w);
        }
        if let Some(k) = self.k_model {
            model.set_real_array_param(desc.param_id("k"), &k);
        }
        model.set_int_param(desc.param_id("sel"), self.sel);
        model.process_params()?;
        let mut instance = model.new_instance();
        if let Some(k) = self.k_instance {
            instance.set_real_array_param(desc.param_id("k"), &k);
        }
        let mut sim = instance.mock_simulation(&model, desc.num_terminals, 300.0)?;
        sim.set_voltage("a", v);
        sim.set_voltage("b", 0.0);
        instance.eval(&model, &mut sim, EvalFlags::ANALYSIS_DC);
        instance.load_dae(&model, &mut sim);
        Ok((sim.read_residual("a").0, sim.read_jacobian("a", "a").0))
    }
}

// Arrays of parameters: real and integer, ascending and descending, of the model and of the
// instance, with a range of values that holds for every element, read with a constant index
// and with one that a parameter gives, in the default of another parameter, and as a
// localparam, which the simulator does not see (Verilog-AMS 2023, 3.4.5). Of the others the
// simulator sees one parameter per array, with the number of its elements
// (`len`); it sets all of them at once, in the order of the range, and the array is given
// then. A value outside of the range of values in any element is the error of the array.
pub fn parameters() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    const SRC: &str = r#"`include "disciplines.vams"
module arr_par(a, b);
    inout a, b;
    electrical a, b;
    parameter real g[0:3] = '{1m, 2m, 3m, 4m} from [0:1);
    parameter integer w[2:0] = '{4, 2, 1} exclude 3;
    (* type = "instance" *) parameter real k[1:2] = '{1.0, 0.5};
    parameter integer sel = 0 from [-2:6];
    parameter real twice = 2*g[1];
    localparam real half[0:1] = '{0.5, 0.25};
    real v;
    analog begin
        v = V(a, b);
        I(a, b) <+ g[0]*v + g[3]*v*v + 10*g[sel]*v
                 + (w[2] + 10*w[1] + 100*w[0] + 1000*w[sel])*1u*v
                 + (k[1] + 3*k[2])*1n*v
                 + twice*half[1]*v
                 + ($param_given(g) ? 1u : 0) + ($param_given(k) ? 2u : 0);
    end
endmodule
"#;
    let tmp_dir = Utf8PathBuf::try_from(std::env::temp_dir())?;
    for compact in [false, true] {
        let root_file = tmp_dir.join(format!("openvaf_arrays_par_compact_{compact}_test.va"));
        std::fs::write(&root_file, SRC)?;
        let libs = compile_and_load_modules(&root_file, compact);
        let desc = module(libs, "arr_par");

        // the descriptor: one parameter per array
        let params = desc.params();
        let names: Vec<_> = params.iter().map(|param| unsafe { osdi_str(*param.name) }).collect();
        assert!(
            names.iter().all(|name| !name.contains('[')),
            "an element is a parameter: {names:?}"
        );
        for (name, len, ty, kind) in [
            ("g", 4, PARA_TY_REAL, PARA_KIND_MODEL),
            ("w", 3, PARA_TY_INT, PARA_KIND_MODEL),
            ("k", 2, PARA_TY_REAL, PARA_KIND_INST),
            ("sel", 0, PARA_TY_INT, PARA_KIND_MODEL),
            ("twice", 0, PARA_TY_REAL, PARA_KIND_MODEL),
        ] {
            assert_eq!(names.iter().filter(|&&it| it == name).count(), 1, "{name} in {names:?}");
            let param = &params[desc.param_id(name) as usize];
            assert_eq!(param.len, len, "len of {name}");
            assert_eq!(param.flags & PARA_TY_MASK, ty, "type of {name}");
            assert_eq!(param.flags & PARA_KIND_MASK, kind, "kind of {name}");
        }
        assert!(!names.contains(&"half"), "a local parameter is in the descriptor: {names:?}");
        // the parameters of the instance come first
        let instance_params =
            params.iter().filter(|param| param.flags & PARA_KIND_MASK == PARA_KIND_INST).count();
        assert_eq!(desc.num_instance_params as usize, instance_params);
        assert!(desc.param_id("k") < desc.num_instance_params);

        // given flags and the values that the model holds
        let (id_g, id_k) = (desc.param_id("g"), desc.param_id("k"));
        let model = desc.new_model();
        assert!(!model.param_given(id_g) && !model.param_given(id_k));
        model.process_params()?;
        assert_eq!(model.real_array_param(id_g), [1e-3, 2e-3, 3e-3, 4e-3], "defaults of g");
        let instance = model.new_instance();
        assert!(!instance.param_given(id_k));
        instance.set_real_array_param(id_k, &[2.0, 3.0]);
        assert!(instance.param_given(id_k) && !model.param_given(id_k));
        model.set_real_array_param(id_g, &[0.5, 0.25, 0.125, 0.0625]);
        assert!(model.param_given(id_g) && !model.param_given(id_k));
        assert!(!model.param_given(desc.param_id("w")) && !model.param_given(desc.param_id("sel")));
        model.process_params()?;
        assert_eq!(model.real_array_param(id_g), [0.5, 0.25, 0.125, 0.0625], "g as set");

        // the values
        let sets = [
            ParValues::default(),
            ParValues { g: Some([5e-3, 6e-3, 7e-3, 8e-3]), ..Default::default() },
            ParValues { w: Some([7, 5, 9]), ..Default::default() },
            ParValues { k_model: Some([4.0, 2.0]), ..Default::default() },
            ParValues { k_instance: Some([8.0, 16.0]), ..Default::default() },
            ParValues {
                k_model: Some([4.0, 2.0]),
                k_instance: Some([8.0, 16.0]),
                ..Default::default()
            },
            ParValues {
                g: Some([0.0, 0.999, 0.5, 0.25]),
                w: Some([-1, 0, 100]),
                k_model: Some([1e3, -1e3]),
                k_instance: None,
                sel: 0,
            },
        ];
        for (n, set) in sets.iter().enumerate() {
            for sel in -2..=6 {
                let set = ParValues { sel, ..*set };
                for v in [0.5, -0.25, 3.0] {
                    let (i, di) = set.current(desc, v)?;
                    let (i_exp, di_exp) = set.expected(v);
                    let at = format!("compact={compact} set {n} sel={sel} v={v}");
                    assert!(close(i, i_exp), "{at}: {i:e} for {i_exp:e}");
                    assert!(close(di, di_exp), "{at}: derivative {di:e} for {di_exp:e}");
                }
            }
        }

        // the range of values holds for every element
        for (g, ok) in [
            ([0.0, 0.0, 0.0, 0.0], true),
            ([1.0, 0.0, 0.0, 0.0], false),
            ([0.0, 0.0, 0.0, 1.0], false),
            ([0.0, -1e-9, 0.0, 0.0], false),
        ] {
            let model = desc.new_model();
            model.set_real_array_param(id_g, &g);
            match model.process_params() {
                Ok(()) => assert!(ok, "compact={compact}: g = {g:?} was accepted"),
                Err(err) => {
                    assert!(!ok, "compact={compact}: g = {g:?} was refused: {err}");
                    let msg = err.to_string();
                    assert_eq!(msg, "value supplied for parameter 'g' is out of bounds");
                }
            }
        }
        for (w, ok) in [([4, 2, 1], true), ([3, 2, 1], false), ([4, 2, 3], false)] {
            let model = desc.new_model();
            model.set_int_array_param(desc.param_id("w"), &w);
            match model.process_params() {
                Ok(()) => assert!(ok, "compact={compact}: w = {w:?} was accepted"),
                Err(err) => {
                    assert!(!ok, "compact={compact}: w = {w:?} was refused: {err}");
                    let msg = err.to_string();
                    assert_eq!(msg, "value supplied for parameter 'w' is out of bounds");
                }
            }
        }
    }
    Ok(())
}

// An analog function reads an array parameter of its module with an index that it computes,
// a named block declares an array parameter (which has local scope, Verilog-AMS 2023, 5.3.2:
// the descriptor does not have it, as it has no single parameter of a block), and an alias
// is a second name of the array for the simulator.
pub fn parameter_scopes() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    const SRC: &str = r#"`include "disciplines.vams"
module arr_par_use(a, b);
    inout a, b;
    electrical a, b;
    parameter real c[0:2] = '{1m, 2m, 3m};
    aliasparam coef = c;
    parameter integer n = 3 from [0:5];
    analog function real poly;
        input x;
        real x;
        integer i;
        begin
            poly = 0;
            for (i = n - 1; i >= 0; i = i - 1)
                poly = poly*x + c[i];
        end
    endfunction
    analog begin : blk
        parameter real p[1:0] = '{0.5, 0.25};
        I(a, b) <+ poly(V(a, b))*p[0] + p[1]*1u;
    end
endmodule
"#;
    let tmp_dir = Utf8PathBuf::try_from(std::env::temp_dir())?;
    for compact in [false, true] {
        let root_file = tmp_dir.join(format!("openvaf_arrays_par_use_compact_{compact}_test.va"));
        std::fs::write(&root_file, SRC)?;
        let libs = compile_and_load_modules(&root_file, compact);
        let desc = module(libs, "arr_par_use");

        // the descriptor: the array and its alias, not the array of the block
        let params = desc.params();
        let c = &params[desc.param_id("c") as usize];
        assert_eq!((c.len, c.num_alias), (3, 1));
        assert_eq!(unsafe { osdi_str(*c.name.add(1)) }, "coef");
        let names: Vec<_> = params.iter().map(|param| unsafe { osdi_str(*param.name) }).collect();
        assert!(!names.contains(&"p"), "the parameter of a block is in the descriptor: {names:?}");
        assert!(
            names.iter().all(|name| !name.contains('[')),
            "an element is a parameter: {names:?}"
        );

        // c as declared, then set; p is what its declaration says
        let p = [0.5, 0.25];
        for c in [[1e-3, 2e-3, 3e-3], [-2e-3, 0.5e-3, 7e-3]] {
            let set = c != [1e-3, 2e-3, 3e-3];
            // an index outside of the range reads 0: with n > 3 the sum has the same terms
            for n in 0..=5 {
                for v in [0.5, -0.25, 3.0] {
                    let model = desc.new_model();
                    if set {
                        model.set_real_array_param(desc.param_id("c"), &c);
                    }
                    model.set_int_param(desc.param_id("n"), n);
                    model.process_params()?;
                    let mut instance = model.new_instance();
                    let mut sim = instance.mock_simulation(&model, desc.num_terminals, 300.0)?;
                    sim.set_voltage("a", v);
                    sim.set_voltage("b", 0.0);
                    instance.eval(&model, &mut sim, EvalFlags::ANALYSIS_DC);
                    instance.load_dae(&model, &mut sim);
                    let (i, di) = (sim.read_residual("a").0, sim.read_jacobian("a", "a").0);

                    // p[1:0]: the first value is that of p[1]
                    let (p1, p0) = (p[0], p[1]);
                    let terms = (n as usize).min(3);
                    let poly: f64 = (0..terms).map(|k| c[k] * v.powi(k as i32)).sum();
                    let dpoly: f64 =
                        (1..terms).map(|k| k as f64 * c[k] * v.powi(k as i32 - 1)).sum();
                    let at = format!("compact={compact} set={set} n={n} v={v}");
                    let i_exp = poly * p0 + p1 * 1e-6;
                    assert!(
                        (i - i_exp).abs() <= 1e-12 * i_exp.abs().max(1e-9),
                        "{at}: {i:e} for {i_exp:e}"
                    );
                    let di_exp = dpoly * p0;
                    assert!(
                        (di - di_exp).abs() <= 1e-12 * di_exp.abs().max(1e-9),
                        "{at}: derivative {di:e} for {di_exp:e}"
                    );
                }
            }
        }
    }
    Ok(())
}

// The assignment of a whole array (Verilog-AMS 2023, 4.2.14 and 5.7): "The example below
// assigns the array measurements in the analog block using an assignment pattern composed of
// three variables; a,b,c." (`measurements = '{a,b,c};`), and `A = B; // ok. Compatible type
// and same size` for `int A[10:1]; int B[0:9];`. The elements are assigned by their place in
// the range, from the left bound to the right one, and every value is read before an element
// changes. With the elements written out as single variables the module is its twin.
pub fn whole_assignment() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    const SRC: &str = r#"`include "disciplines.vams"
module arr_assign(a, b);
    inout a, b;
    electrical a, b;
    parameter real g0 = 1m;
    real x[0:2], y[3:1], z[0:2], t;
    integer n[1:3], m[-1:1];
    analog begin
        // an expression for each element, converted as in an assignment to the element
        x = '{V(a, b), 2.0, 3};
        // by the place in the range: y[3] = x[0], y[2] = x[1], y[1] = x[2]
        y = x;
        t = y[3];
        // every value is read before an element changes: y is reversed
        y = '{y[1], y[2], y[3]};
        n = '{1.6, 2.4, -2.5};
        m = n;
        if (V(a, b) > 0)
            z = '{1.0, 2.0, 3.0};
        else
            z = x;
        I(a, b) <+ g0*(y[3] + 10*y[2] + 100*y[1]*V(a, b));
        I(a, b) <+ g0*(m[-1] + 10*m[0] + 100*m[1])*V(a, b)*V(a, b);
        I(a, b) <+ g0*(z[0] + 10*z[1] + 100*z[2])*pow(V(a, b), 3);
    end
endmodule

module arr_assign_ref(a, b);
    inout a, b;
    electrical a, b;
    parameter real g0 = 1m;
    real x_0, x_1, x_2, y_3, y_2, y_1, z_0, z_1, z_2, t;
    integer n_1, n_2, n_3, m_m1, m_0, m_1;
    analog begin
        x_0 = V(a, b);
        x_1 = 2.0;
        x_2 = 3;
        y_3 = x_0;
        y_2 = x_1;
        y_1 = x_2;
        t = y_3;
        y_3 = y_1;
        y_1 = t;
        n_1 = 1.6;
        n_2 = 2.4;
        n_3 = -2.5;
        m_m1 = n_1;
        m_0 = n_2;
        m_1 = n_3;
        if (V(a, b) > 0) begin
            z_0 = 1.0;
            z_1 = 2.0;
            z_2 = 3.0;
        end else begin
            z_0 = x_0;
            z_1 = x_1;
            z_2 = x_2;
        end
        I(a, b) <+ g0*(y_3 + 10*y_2 + 100*y_1*V(a, b));
        I(a, b) <+ g0*(m_m1 + 10*m_0 + 100*m_1)*V(a, b)*V(a, b);
        I(a, b) <+ g0*(z_0 + 10*z_1 + 100*z_2)*pow(V(a, b), 3);
    end
endmodule

// from an array parameter, in an analog function, and strings
module arr_assign_par(a, b);
    inout a, b;
    electrical a, b;
    parameter real c[0:2] = '{1.0, 2.0, 4.0};
    parameter integer k[1:2] = '{3, 5};
    parameter string name = "hi";
    real x[2:0];
    integer n[0:1];
    string s[0:1], r[1:0];
    analog function real dot;
        input u, v, s;
        real u, v, s;
        real p[0:2], q[0:2];
        begin
            p = '{u, v, s};
            q = p;
            q = '{q[2], q[0], q[1]};
            p = c;
            dot = p[0]*q[0] + p[1]*q[1] + p[2]*q[2];
        end
    endfunction
    analog begin
        x = c;
        n = k;
        s = '{"lo", name};
        r = s;
        I(a, b) <+ (x[2] + 10*x[1] + 100*x[0] + 1000*n[0] + 10000*n[1])*1u*V(a, b);
        I(a, b) <+ dot(1.0, 2.0, V(a, b))*1m*V(a, b)*V(a, b);
        if (r[1] == "lo" && r[0] == "hi")
            I(a, b) <+ 7m*V(a, b);
    end
endmodule

// in the statement of an event: the elements are kept with -s
module arr_assign_ev(a, b);
    inout a, b;
    electrical a, b;
    real w[0:2];
    analog begin
        @(initial_step) w = '{0.5, 0.25, 0.125};
        @(cross(V(a, b) - 0.5)) w = '{w[2], w[0], w[1]};
        I(a, b) <+ (w[0] + 10*w[1] + 100*w[2])*V(a, b);
    end
endmodule
"#;
    let tmp_dir = Utf8PathBuf::try_from(std::env::temp_dir())?;
    for compact in [false, true] {
        let root_file = tmp_dir.join(format!("openvaf_arrays_assign_compact_{compact}_test.va"));
        std::fs::write(&root_file, SRC)?;
        let libs = compile_and_load_modules(&root_file, compact);
        assert_eq!(libs.len(), 4);

        let (arrays, twin) = (module(libs, "arr_assign"), module(libs, "arr_assign_ref"));
        assert_eq!(format!("{arrays:?}"), format!("{twin:?}"), "compact={compact}");
        assert_eq!(arrays.instance_size, twin.instance_size, "compact={compact}");
        assert_eq!(arrays.model_size, twin.model_size, "compact={compact}");
        for v in [0.5, -0.25, 3.0] {
            let (i, g) = current(arrays, &[], v)?;
            // y = (v, 2, 3) reversed, m = (2, 2, -3), z = (1, 2, 3) or (v, 2, 3)
            let (i_exp, g_exp) = if v > 0.0 {
                (23.0 - 178.0 * v * v + 321.0 * v.powi(3), -356.0 * v + 963.0 * v * v)
            } else {
                (
                    23.0 - 178.0 * v * v + 320.0 * v.powi(3) + v.powi(4),
                    -356.0 * v + 960.0 * v * v + 4.0 * v.powi(3),
                )
            };
            assert!(close(i, 1e-3 * i_exp), "compact={compact} v={v}: {i:e}");
            assert!(close(g, 1e-3 * g_exp), "compact={compact} v={v}: {g:e}");
            let (i_twin, g_twin) = current(twin, &[], v)?;
            assert_eq!(i.to_bits(), i_twin.to_bits(), "compact={compact} v={v}");
            assert_eq!(g.to_bits(), g_twin.to_bits(), "compact={compact} v={v}");
        }

        let par = module(libs, "arr_assign_par");
        for v in [0.5, -0.25, 3.0] {
            let (i, g) = current(par, &[], v)?;
            // x = (1, 2, 4) from x[2] down, n = (3, 5); p = (1, 2, 4), q = (v, 1, 2);
            // r = ("lo", "hi") from r[1] down
            let i_exp = 60421e-6 * v + (v + 10.0) * 1e-3 * v * v;
            let g_exp = 60421e-6 + (3.0 * v * v + 20.0 * v) * 1e-3;
            assert!(close(i, i_exp), "compact={compact} v={v}: {i:e} for {i_exp:e}");
            assert!(close(g, g_exp), "compact={compact} v={v}: {g:e} for {g_exp:e}");
        }

        let desc = module(libs, "arr_assign_ev");
        let events = desc.events();
        assert_eq!(events.len(), 1, "compact={compact}");
        let model = desc.new_model();
        model.process_params()?;
        let mut instance = model.new_instance();
        let mut sim = instance.mock_simulation(&model, desc.num_terminals, 300.0)?;
        let instance = instance;
        sim.set_voltage("a", 1.0);
        sim.set_voltage("b", 0.0);
        let eval = |sim: &mut MockSimulation, flags: EvalFlags, trigger: bool| {
            instance.set_event_trigger(0, i32::from(trigger));
            sim.clear();
            let flags = flags | EvalFlags::ANALYSIS_TRAN | EvalFlags::SCHEDULES_EVENTS;
            instance.eval(&model, sim, flags);
            instance.load_dae(&model, sim);
            sim.read_residual("a").0
        };
        // w = (0.5, 0.25, 0.125)
        assert_eq!(eval(&mut sim, EvalFlags::INITIAL_STEP, false), 15.5, "compact={compact}");
        instance.accept(&model, 0.0, 0.0);
        sim.abstime = 1e-9;
        sim.dt = 1e-9;
        assert_eq!(eval(&mut sim, EvalFlags::empty(), false), 15.5, "compact={compact}");
        // the event: w = (0.125, 0.5, 0.25), each element from the values before
        assert_eq!(eval(&mut sim, EvalFlags::empty(), true), 30.125, "compact={compact}");
        // a point that is not accepted leaves no trace
        assert_eq!(eval(&mut sim, EvalFlags::empty(), false), 15.5, "compact={compact}");
        if compact {
            continue;
        }
        eval(&mut sim, EvalFlags::empty(), true);
        instance.accept(&model, 1e-9, 1e-9);
        sim.abstime = 2e-9;
        assert_eq!(eval(&mut sim, EvalFlags::empty(), false), 30.125, "-s, kept");
        // once more: w = (0.25, 0.125, 0.5)
        assert_eq!(eval(&mut sim, EvalFlags::empty(), true), 51.5, "-s, second event");
    }
    Ok(())
}

// The replication in an assignment pattern (Verilog-AMS 2023, 4.2.14):
// "'{ constant_expression { expression { , expression } } }" (Syntax 4-2), with the example
// `parameter real data2[0:4] = '{ 5{0.0} };` "so that every element of data2 is assigned to
// 0.0". The list in the inner braces stands as many times as the count says; the module is
// its twin with every value written out. "When a replication expression is evaluated, the
// operands shall be evaluated exactly once" (4.2.13): an analog operator in a replicated
// value is one operator.
pub fn replication() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    const SRC: &str = r#"`include "disciplines.vams"
`define N 3
module arr_rep(a, b);
    inout a, b;
    electrical a, b;
    parameter real g0 = 1m;
    parameter real c[0:3] = '{4{0.5}};
    parameter integer k[0:5] = '{3{1, 2}};
    real x[0:3] = '{4{2.0}};
    integer n[5:0] = '{2{1, 2, 3}};
    real y[0:3], z[0:5], one[0:0];
    analog begin
        y = '{2{V(a, b), 3}};
        z = '{`N{1.0, 2}};
        one = '{(2 - 1){7.0}};
        I(a, b) <+ g0*(c[0] + c[1] + c[2] + c[3])*V(a, b);
        I(a, b) <+ g0*(k[0] + 10*k[1] + 100*k[4] + 1000*k[5])*V(a, b);
        I(a, b) <+ g0*(x[0] + x[3])*V(a, b);
        I(a, b) <+ g0*(n[5] + 10*n[4] + 100*n[3] + 1000*n[2] + 10000*n[0])*V(a, b);
        I(a, b) <+ g0*(y[0] + y[1] + y[2] + y[3] + one[0])*V(a, b);
        I(a, b) <+ g0*(z[0] + 10*z[1] + 100*z[4] + 1000*z[5])*V(a, b)*V(a, b);
    end
endmodule

module arr_rep_ref(a, b);
    inout a, b;
    electrical a, b;
    parameter real g0 = 1m;
    parameter real c[0:3] = '{0.5, 0.5, 0.5, 0.5};
    parameter integer k[0:5] = '{1, 2, 1, 2, 1, 2};
    real x[0:3] = '{2.0, 2.0, 2.0, 2.0};
    integer n[5:0] = '{1, 2, 3, 1, 2, 3};
    real y[0:3], z[0:5], one[0:0];
    analog begin
        y = '{V(a, b), 3, V(a, b), 3};
        z = '{1.0, 2, 1.0, 2, 1.0, 2};
        one = '{7.0};
        I(a, b) <+ g0*(c[0] + c[1] + c[2] + c[3])*V(a, b);
        I(a, b) <+ g0*(k[0] + 10*k[1] + 100*k[4] + 1000*k[5])*V(a, b);
        I(a, b) <+ g0*(x[0] + x[3])*V(a, b);
        I(a, b) <+ g0*(n[5] + 10*n[4] + 100*n[3] + 1000*n[2] + 10000*n[0])*V(a, b);
        I(a, b) <+ g0*(y[0] + y[1] + y[2] + y[3] + one[0])*V(a, b);
        I(a, b) <+ g0*(z[0] + 10*z[1] + 100*z[4] + 1000*z[5])*V(a, b)*V(a, b);
    end
endmodule

// a replicated value is evaluated once: one ddt, and the coefficients of a filter
module arr_rep_op(a, b);
    inout a, b;
    electrical a, b;
    real w[0:2];
    analog begin
        w = '{3{ddt(1n*V(a, b))}};
        I(a, b) <+ w[2];
        I(a, b) <+ 1m*laplace_nd(V(a, b), '{2{1.0}}, '{3{1.0}});
    end
endmodule

module arr_rep_op_ref(a, b);
    inout a, b;
    electrical a, b;
    real w[0:2], t;
    analog begin
        t = ddt(1n*V(a, b));
        w = '{t, t, t};
        I(a, b) <+ w[2];
        I(a, b) <+ 1m*laplace_nd(V(a, b), '{1.0, 1.0}, '{1.0, 1.0, 1.0});
    end
endmodule
"#;
    let tmp_dir = Utf8PathBuf::try_from(std::env::temp_dir())?;
    for compact in [false, true] {
        let root_file = tmp_dir.join(format!("openvaf_arrays_rep_compact_{compact}_test.va"));
        std::fs::write(&root_file, SRC)?;
        let libs = compile_and_load_modules(&root_file, compact);
        assert_eq!(libs.len(), 4);

        let (rep, twin) = (module(libs, "arr_rep"), module(libs, "arr_rep_ref"));
        assert_eq!(format!("{rep:?}"), format!("{twin:?}"), "compact={compact}");
        assert_eq!(rep.instance_size, twin.instance_size, "compact={compact}");
        assert_eq!(rep.model_size, twin.model_size, "compact={compact}");
        for v in [0.5, -0.25, 3.0] {
            let (i, g) = current(rep, &[], v)?;
            // c: 2, k: 2121, x: 4, n: 31321, y and one: 2 v + 6 + 7, z: 2121 v
            let i_exp = 1e-3 * ((2.0 + 2121.0 + 4.0 + 31321.0 + 13.0) * v + 2123.0 * v * v);
            let g_exp = 1e-3 * (33461.0 + 4246.0 * v);
            assert!(close(i, i_exp), "compact={compact} v={v}: {i:e} for {i_exp:e}");
            assert!(close(g, g_exp), "compact={compact} v={v}: {g:e} for {g_exp:e}");
            let (i_twin, g_twin) = current(twin, &[], v)?;
            assert_eq!(i.to_bits(), i_twin.to_bits(), "compact={compact} v={v}");
            assert_eq!(g.to_bits(), g_twin.to_bits(), "compact={compact} v={v}");
        }

        // one operator for the three values: the module is its twin with a single ddt
        let (op, twin) = (module(libs, "arr_rep_op"), module(libs, "arr_rep_op_ref"));
        assert_eq!(format!("{op:?}"), format!("{twin:?}"), "compact={compact}");
        assert_eq!(op.instance_size, twin.instance_size, "compact={compact}");
        let charge = |desc: &'static OsdiDescriptor, v: f64| -> Result<(f64, f64, f64)> {
            let model = desc.new_model();
            model.process_params()?;
            let mut instance = model.new_instance();
            let mut sim = instance.mock_simulation(&model, desc.num_terminals, 300.0)?;
            sim.set_voltage("a", v);
            sim.set_voltage("b", 0.0);
            instance.eval(&model, &mut sim, EvalFlags::ANALYSIS_DC);
            instance.load_dae(&model, &mut sim);
            let (resist, react) = sim.read_residual("a");
            Ok((resist, react, sim.read_jacobian("a", "a").1))
        };
        for v in [0.5, -0.25] {
            let (i, q, c) = charge(op, v)?;
            assert!(close(q, 1e-9 * v), "compact={compact} v={v}: charge {q:e}");
            assert!(close(c, 1e-9), "compact={compact} v={v}: capacitance {c:e}");
            let (i_twin, q_twin, c_twin) = charge(twin, v)?;
            assert_eq!(i.to_bits(), i_twin.to_bits(), "compact={compact} v={v}");
            assert_eq!(q.to_bits(), q_twin.to_bits(), "compact={compact} v={v}");
            assert_eq!(c.to_bits(), c_twin.to_bits(), "compact={compact} v={v}");
        }
    }
    Ok(())
}

// Arrays of 200 elements that loops assign and read with their variable, in both
// directions, and an array of 5000 elements that is used as a whole, with constant indices
// and with a genvar (an array of more than 2048 elements takes no other index:
// test_data/ui/array_limit_errors.va).
//
// Before the lookup of a variable went past the search for an element
// (`FunctionBuilder::declare_bypass`) the MIR of such a module grew with the square of the
// number of elements; sim_back has the test of that (`array_runtime_index_is_linear`).
pub fn large() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    const SRC: &str = r#"`include "disciplines.vams"
module arr_large(a, b);
    inout a, b;
    electrical a, b;
    parameter integer sel = 0;
    real x[0:199];
    real y[1:200];
    real wide[0:4999];
    integer i;
    real s;
    genvar g;
    analog begin
        for (i = 0; i < 200; i = i + 1)
            x[i] = (i + 1)*V(a, b);
        for (i = 200; i >= 1; i = i - 1)
            y[i] = 2*x[i - 1];
        s = 0;
        for (i = 0; i < 200; i = i + 1)
            s = s + x[i] + y[200 - i];
        wide = '{5000{V(a, b)}};
        wide[4999] = 3*V(a, b);
        for (g = 0; g < 4; g = g + 1)
            wide[1250*g] = wide[1250*g + 1] + g*V(a, b);
        s = s + wide[0] + wide[1250] + wide[2500] + wide[3750] + wide[4999] + wide[1234];
        I(a, b) <+ 1n*(s + 1000*x[sel] + 1000*y[sel]);
    end
endmodule
"#;
    let tmp_dir = Utf8PathBuf::try_from(std::env::temp_dir())?;
    for compact in [false, true] {
        let root_file = tmp_dir.join(format!("openvaf_arrays_large_compact_{compact}_test.va"));
        std::fs::write(&root_file, SRC)?;
        let libs = compile_and_load_modules(&root_file, compact);
        assert_eq!(libs.len(), 1);
        let arrays = module(libs, "arr_large");
        // x[k] = (k + 1) V, y[k] = 2 x[k - 1] = 2 k V: the sums are 20100 V and 40200 V. Of
        // wide the elements 0, 1250, 2500, 3750 are 1 V, 2 V, 3 V, 4 V, the last is 3 V
        // and every other one is 1 V.
        let sum = 20100.0 + 40200.0 + (1.0 + 2.0 + 3.0 + 4.0 + 3.0 + 1.0);
        for sel in [-1, 0, 1, 77, 199, 200, 201] {
            let x_sel = if (0..=199).contains(&sel) { f64::from(sel + 1) } else { 0.0 };
            let y_sel = if (1..=200).contains(&sel) { f64::from(2 * sel) } else { 0.0 };
            let g_exp = 1e-9 * (sum + 1000.0 * x_sel + 1000.0 * y_sel);
            for v in [0.5, -0.25, 3.0] {
                let (i, g) = current(arrays, &[("sel", sel)], v)?;
                let at = format!("compact={compact} sel={sel} v={v}");
                assert!(close(i, g_exp * v), "{at}: {i:e} for {:e}", g_exp * v);
                assert!(close(g, g_exp), "{at}: {g:e} for {g_exp:e}");
            }
        }
    }
    Ok(())
}

// More than one range: `real m[0:1][0:2];` (3.2), `parameter real c[0:2][0:2] = '{'{...},
// ...};` (3.4.8). The elements stand in the order of the patterns: the last index runs
// first. The twin has arrays with one range and the positions computed by hand, with what
// an index outside of its range does written out: it reads 0 and assigns nothing, for each
// range on its own, so that `m[0][3]` is not `m[1][0]`.
pub fn multidim() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    const SRC: &str = r#"`include "disciplines.vams"
module arr_md(a, b);
    inout a, b;
    electrical a, b;
    parameter integer k = 0 from [-3:5];
    parameter integer j = 0 from [-3:5];
    parameter real c[0:1][0:2] = '{'{1m, 2m, 3m}, '{4m, 5m, 6m}};
    parameter integer w[1:0][-1:0] = '{'{8, 4}, '{2, 1}};
    real m[0:1][0:2];
    real q[2:1][-1:1] = '{'{1.0, 2.0, 3.0}, '{4.0, 5.0, 6.0}};
    real z[0:1][0:2] = '{2{'{3{0.5}}}};
    real h[0:1][0:2] = '{'{3{1.5}}, '{1.0, 2.0, 3.0}};
    real t[0:1][0:1][0:2];
    real u[0:1][0:2];
    real y[0:1][0:2];
    integer n[1:2][1:2];
    string s[0:1][0:1] = '{'{"a", "bb"}, '{"ccc", "dddd"}};
    real v, acc;
    integer ii, jj, kk;

    analog function real trace;
        input x;
        real x[0:1][0:1];
        trace = x[0][0] + x[1][1];
    endfunction

    analog function real scale;
        inout x;
        input f;
        real x[0:1][0:2];
        real f;
        integer r, cc;
        begin
            for (r = 0; r < 2; r = r + 1)
                for (cc = 0; cc < 3; cc = cc + 1)
                    x[r][cc] = f*x[r][cc];
            scale = x[1][2];
        end
    endfunction

    analog begin
        v = V(a, b);
        // constant indices
        m[0][0] = v; m[0][1] = 2*v; m[0][2] = v*v;
        m[1][0] = 3*v; m[1][1] = 1 + v; m[1][2] = exp(v/4);
        acc = m[0][0] + 10*m[0][1] + 100*m[0][2] + 1e3*m[1][0] + 1e4*m[1][1] + 1e5*m[1][2];
        // a range that descends, a negative bound, initial values, a replication
        acc = acc + q[2][-1] + 2*q[2][0] + 3*q[2][1] + 4*q[1][-1] + 5*q[1][0] + 6*q[1][1]
              + z[0][0] + z[1][2] + h[0][2] + 7*h[1][1];
        // indices that are known when the module runs: both, the first, the second
        acc = acc + 1e-1*m[k][j] + 1e-2*m[k][1] + 1e-3*m[1][j] + 1e-4*q[k][j] + 1e-2*c[k][j]
              + 1e-6*w[k][j] + c[1][2]*v + w[0][-1];
        // ... as a destination, and an element that is read and assigned
        u = '{'{v, 2.0, 3.0}, '{4.0, 5.0, 6.0*v}};
        u[k][j] = 100*v;
        u[k][0] = u[k][0] + 1;
        u[0][j] = u[0][j] - v;
        for (ii = 0; ii < 2; ii = ii + 1)
            for (jj = 0; jj < 3; jj = jj + 1)
                acc = acc + (ii + 2*jj + 1)*u[ii][jj];
        // three ranges
        for (ii = 0; ii < 2; ii = ii + 1)
            for (jj = 0; jj < 2; jj = jj + 1)
                for (kk = 0; kk < 3; kk = kk + 1)
                    t[ii][jj][kk] = (ii + 1)*(jj + 2)*(kk + 3)*v;
        acc = acc + t[1][0][2] + t[0][1][1] + t[k][j][1] + t[1][k][j];
        // whole arrays: another array, a pattern whose value stands six times
        m = u;
        acc = acc + m[1][2] + m[0][0];
        y = '{2{'{3{v*v}}}};
        acc = acc + y[0][1] + y[1][2];
        // integers and strings
        n = '{'{1, 2}, '{3, 4}};
        n[k][j] = 7;
        acc = acc + 1e-7*(n[1][1] + 10*n[1][2] + 100*n[2][1] + 1000*n[2][2]);
        if (s[k][j] == "ccc")
            acc = acc + 1e-3;
        if (s[0][1] == "bb")
            acc = acc + 2e-3;
        // in a named block
        begin : blk
            real g[0:1][0:1];
            g = '{'{1.0, v}, '{v, 2.0}};
            acc = acc + g[0][1]*g[1][0] + g[k][j] + trace(g);
        end
        // as arguments of analog functions
        acc = acc + trace('{'{v, 2.0}, '{3.0, 4*v}});
        acc = acc + scale(u, 2.0);
        acc = acc + u[0][0] + u[1][1];
        I(a, b) <+ acc*1e-3;
    end
endmodule

module arr_md_ref(a, b);
    inout a, b;
    electrical a, b;
    parameter integer k = 0 from [-3:5];
    parameter integer j = 0 from [-3:5];
    parameter real c[0:5] = '{1m, 2m, 3m, 4m, 5m, 6m};
    parameter integer w[0:3] = '{8, 4, 2, 1};
    real m[0:5];
    real q[0:5] = '{1.0, 2.0, 3.0, 4.0, 5.0, 6.0};
    real z[0:5] = '{6{0.5}};
    real h[0:5] = '{1.5, 1.5, 1.5, 1.0, 2.0, 3.0};
    real t[0:11];
    real u[0:5];
    real y[0:5];
    integer n[0:3];
    string s[0:3] = '{"a", "bb", "ccc", "dddd"};
    real v, acc;
    integer ii, jj, kk, p23, p22, pq, pw, pn, pk, pj;

    analog function real trace;
        input x;
        real x[0:3];
        trace = x[0] + x[3];
    endfunction

    analog function real scale;
        inout x;
        input f;
        real x[0:5];
        real f;
        integer r;
        begin
            for (r = 0; r < 6; r = r + 1)
                x[r] = f*x[r];
            scale = x[5];
        end
    endfunction

    analog begin
        v = V(a, b);
        // the place that k and j select in an array with the ranges ..., -1 for none
        p23 = (k >= 0 && k <= 1 && j >= 0 && j <= 2) ? 3*k + j : -1;            // [0:1][0:2]
        p22 = (k >= 0 && k <= 1 && j >= 0 && j <= 1) ? 2*k + j : -1;            // [0:1][0:1]
        pq = (k >= 1 && k <= 2 && j >= -1 && j <= 1) ? 3*(2 - k) + j + 1 : -1;  // [2:1][-1:1]
        pw = (k >= 0 && k <= 1 && j >= -1 && j <= 0) ? 2*(1 - k) + j + 1 : -1;  // [1:0][-1:0]
        pn = (k >= 1 && k <= 2 && j >= 1 && j <= 2) ? 2*(k - 1) + j - 1 : -1;   // [1:2][1:2]
        pk = (k >= 0 && k <= 1) ? 3*k : -1;                                     // [k][0]
        pj = (j >= 0 && j <= 2) ? j : -1;                                       // [0][j]
        m[0] = v; m[1] = 2*v; m[2] = v*v;
        m[3] = 3*v; m[4] = 1 + v; m[5] = exp(v/4);
        acc = m[0] + 10*m[1] + 100*m[2] + 1e3*m[3] + 1e4*m[4] + 1e5*m[5];
        acc = acc + q[0] + 2*q[1] + 3*q[2] + 4*q[3] + 5*q[4] + 6*q[5]
              + z[0] + z[5] + h[2] + 7*h[4];
        acc = acc + 1e-1*m[p23] + 1e-2*m[(k >= 0 && k <= 1) ? 3*k + 1 : -1]
              + 1e-3*m[(j >= 0 && j <= 2) ? 3 + j : -1] + 1e-4*q[pq] + 1e-2*c[p23]
              + 1e-6*w[pw] + c[5]*v + w[2];
        u = '{v, 2.0, 3.0, 4.0, 5.0, 6.0*v};
        u[p23] = 100*v;
        u[pk] = u[pk] + 1;
        u[pj] = u[pj] - v;
        for (ii = 0; ii < 2; ii = ii + 1)
            for (jj = 0; jj < 3; jj = jj + 1)
                acc = acc + (ii + 2*jj + 1)*u[3*ii + jj];
        for (ii = 0; ii < 2; ii = ii + 1)
            for (jj = 0; jj < 2; jj = jj + 1)
                for (kk = 0; kk < 3; kk = kk + 1)
                    t[6*ii + 3*jj + kk] = (ii + 1)*(jj + 2)*(kk + 3)*v;
        acc = acc + t[8] + t[4] + t[(p22 >= 0) ? 6*k + 3*j + 1 : -1]
              + t[(p23 >= 0) ? 6 + 3*k + j : -1];
        m = u;
        acc = acc + m[5] + m[0];
        y = '{6{v*v}};
        acc = acc + y[1] + y[5];
        n = '{1, 2, 3, 4};
        n[pn] = 7;
        acc = acc + 1e-7*(n[0] + 10*n[1] + 100*n[2] + 1000*n[3]);
        if (s[p22] == "ccc")
            acc = acc + 1e-3;
        if (s[1] == "bb")
            acc = acc + 2e-3;
        begin : blk
            real g[0:3];
            g = '{1.0, v, v, 2.0};
            acc = acc + g[1]*g[2] + g[p22] + trace(g);
        end
        acc = acc + trace('{v, 2.0, 3.0, 4*v});
        acc = acc + scale(u, 2.0);
        acc = acc + u[0] + u[4];
        I(a, b) <+ acc*1e-3;
    end
endmodule

module arr_md_sel(a, b);
    inout a, b;
    electrical a, b;
    parameter integer k = 0 from [-3:5];
    parameter integer j = 0 from [-3:5];
    parameter real c[0:1][0:2] = '{'{1m, 2m, 3m}, '{4m, 5m, 6m}} from [0:1);
    parameter integer w[1:0][-1:0] = '{'{8, 4}, '{2, 1}};
    real q[2:1][-1:1] = '{'{1.0, 2.0, 3.0}, '{4.0, 5.0, 6.0}};
    real h[0:1][0:2] = '{'{3{1.5}}, '{1.0, 2.0, 3.0}};
    analog begin
        I(a, b) <+ (q[k][j] + 10*h[k][j] + 1e3*c[k][j] + 100*w[k][j])*V(a, b);
    end
endmodule
"#;
    // what `arr_md_sel` selects, by the indices as they are declared
    let q = |k: i32, j: i32| -> f64 {
        match (k, j) {
            (2, -1) => 1.0,
            (2, 0) => 2.0,
            (2, 1) => 3.0,
            (1, -1) => 4.0,
            (1, 0) => 5.0,
            (1, 1) => 6.0,
            _ => 0.0,
        }
    };
    let h = |k: i32, j: i32| -> f64 {
        match (k, j) {
            (0, 0..=2) => 1.5,
            (1, 0) => 1.0,
            (1, 1) => 2.0,
            (1, 2) => 3.0,
            _ => 0.0,
        }
    };
    // the values of a parameter as the simulator gives them: the last index runs first
    let c = |vals: &[f64; 6], k: i32, j: i32| -> f64 {
        match (k, j) {
            (0..=1, 0..=2) => vals[(3 * k + j) as usize],
            _ => 0.0,
        }
    };
    let w = |vals: &[i32; 4], k: i32, j: i32| -> f64 {
        match (k, j) {
            (1, -1) => f64::from(vals[0]),
            (1, 0) => f64::from(vals[1]),
            (0, -1) => f64::from(vals[2]),
            (0, 0) => f64::from(vals[3]),
            _ => 0.0,
        }
    };

    let tmp_dir = Utf8PathBuf::try_from(std::env::temp_dir())?;
    for compact in [false, true] {
        let root_file = tmp_dir.join(format!("openvaf_arrays_multidim_compact_{compact}_test.va"));
        std::fs::write(&root_file, SRC)?;
        let libs = compile_and_load_modules(&root_file, compact);
        let (desc, twin, sel) =
            (module(libs, "arr_md"), module(libs, "arr_md_ref"), module(libs, "arr_md_sel"));

        for k in -1..=3 {
            for j in -2..=3 {
                for v in [0.5, -0.25, 3.0, 1e-3] {
                    let (i, di) = current(desc, &[("k", k), ("j", j)], v)?;
                    let (i_ref, di_ref) = current(twin, &[("k", k), ("j", j)], v)?;
                    let at = format!("compact={compact} k={k} j={j} v={v}");
                    assert!(i_ref != 0.0 && di_ref != 0.0, "{at}: the twin gives {i_ref:e}");
                    assert!(close(i, i_ref), "{at}: {i:e} for {i_ref:e}");
                    assert!(close(di, di_ref), "{at}: derivative {di:e} for {di_ref:e}");
                }
            }
        }

        // to the simulator an array parameter is one parameter with a value for each
        // element, whatever its ranges are
        let params = sel.params();
        let names: Vec<_> = params.iter().map(|param| unsafe { osdi_str(*param.name) }).collect();
        assert!(names.iter().all(|name| !name.contains('[')), "an element: {names:?}");
        let (id_c, id_w) = (sel.param_id("c"), sel.param_id("w"));
        for (id, len, ty) in [(id_c, 6, PARA_TY_REAL), (id_w, 4, PARA_TY_INT)] {
            let param = &params[id as usize];
            assert_eq!(param.len, len, "len of {}", names[id as usize]);
            assert_eq!(param.flags & PARA_TY_MASK, ty, "type of {}", names[id as usize]);
        }

        let sets: [(Option<[f64; 6]>, Option<[i32; 4]>); 3] = [
            (None, None),
            (Some([0.125, 0.25, 0.375, 0.5, 0.625, 0.75]), None),
            (Some([0.0, 0.9, 0.0, 0.3, 0.0, 0.1]), Some([-5, 70, 900, 11000])),
        ];
        for (n, (c_vals, w_vals)) in sets.iter().enumerate() {
            for k in -1..=3 {
                for j in -2..=3 {
                    let model = sel.new_model();
                    model.set_int_param(sel.param_id("k"), k);
                    model.set_int_param(sel.param_id("j"), j);
                    if let Some(vals) = c_vals {
                        model.set_real_array_param(id_c, vals);
                    }
                    if let Some(vals) = w_vals {
                        model.set_int_array_param(id_w, vals);
                    }
                    model.process_params()?;
                    let mut instance = model.new_instance();
                    let mut sim = instance.mock_simulation(&model, sel.num_terminals, 300.0)?;
                    let v = 0.75;
                    sim.set_voltage("a", v);
                    sim.set_voltage("b", 0.0);
                    instance.eval(&model, &mut sim, EvalFlags::ANALYSIS_DC);
                    instance.load_dae(&model, &mut sim);
                    let (i, di) = (sim.read_residual("a").0, sim.read_jacobian_entry("a", "a"));
                    let c_vals = c_vals.unwrap_or([1e-3, 2e-3, 3e-3, 4e-3, 5e-3, 6e-3]);
                    let w_vals = w_vals.unwrap_or([8, 4, 2, 1]);
                    let g = q(k, j)
                        + 10.0 * h(k, j)
                        + 1e3 * c(&c_vals, k, j)
                        + 100.0 * w(&w_vals, k, j);
                    let at = format!("compact={compact} set {n} k={k} j={j}");
                    assert!(close(i, g * v), "{at}: {i:e} for {:e}", g * v);
                    let di = di.map_or(0.0, |entry| entry.0);
                    assert!(close(di, g), "{at}: derivative {di:e} for {g:e}");
                }
            }
        }

        // the range of values holds for every element
        for (vals, ok) in [
            ([0.0, 0.0, 0.0, 0.0, 0.0, 0.0], true),
            ([0.0, 0.0, 0.0, 0.0, 0.0, 1.0], false),
            ([0.0, -1e-9, 0.0, 0.0, 0.0, 0.0], false),
        ] {
            let model = sel.new_model();
            model.set_real_array_param(id_c, &vals);
            match model.process_params() {
                Ok(()) => assert!(ok, "compact={compact}: c = {vals:?} was accepted"),
                Err(err) => {
                    assert!(!ok, "compact={compact}: c = {vals:?} was refused: {err}");
                    let msg = err.to_string();
                    assert_eq!(msg, "value supplied for parameter 'c' is out of bounds");
                }
            }
        }
    }
    Ok(())
}
