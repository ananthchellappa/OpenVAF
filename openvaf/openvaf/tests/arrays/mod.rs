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

use camino::Utf8PathBuf;
use mini_harness::Result;

use crate::compile_and_load_modules;
use crate::load::{osdi_str, EvalFlags, OsdiDescriptor};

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
