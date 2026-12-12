//! Jump statements (Verilog-AMS 2023, 5.11): `break;`, `continue;` and `return expr;`.
//!
//! "The continue and break statements can only be used in a loop. The continue statement
//! jumps to the end of the loop and executes the loop control if present. The break
//! statement jumps out of the loop." "The return statement can only be used from within an
//! analog user-defined function. In a function returning a value, the return statement
//! shall have an expression of the correct type."
//!
//! [`loops`] has `break` and `continue` in every kind of loop, in nested loops, behind
//! conditions and case arms, and with statements behind them that are never reached.
//! [`heads`] has loops that are only left by a jump: `while (1)`, and a `for` whose condition
//! is a constant. Such a loop has no branch at its head, which is where the compiler used to
//! see a loop when it divided the statements between the set-up of an instance and its
//! evaluation. [`newton`] leaves a loop on a value of the circuit and has the derivative of
//! what the loop worked out. [`functions`] returns from analog functions: from a condition,
//! from a loop, with a conversion of the value, and with output arguments. [`strings`] returns
//! a string. [`endless`] has loops that nothing leaves, which used to stop the compiler with a
//! panic: they are compiled where the lint `infinite_loop` is allowed and the module can
//! still come to its end, and a module that cannot is refused.

use camino::Utf8PathBuf;
use mini_harness::Result;

use crate::load::{osdi_str, record_log, take_log, EvalFlags, OsdiDescriptor};
use crate::{compile_and_load_modules, compiles};

fn module(libs: &'static [OsdiDescriptor], name: &str) -> &'static OsdiDescriptor {
    libs.iter()
        .find(|desc| unsafe { osdi_str(desc.name) } == name)
        .unwrap_or_else(|| panic!("module {name} was compiled"))
}

fn close(val: f64, expected: f64) -> bool {
    (val - expected).abs() <= 1e-12 * expected.abs().max(1e-30)
}

/// The current from `a` to `b` and its derivative by the voltage at `a`, with `b` at 0.
fn current(
    desc: &'static OsdiDescriptor,
    int_params: &[(&str, i32)],
    real_params: &[(&str, f64)],
    v: f64,
) -> Result<(f64, f64)> {
    let model = desc.new_model();
    for &(name, val) in int_params {
        model.set_int_param(desc.param_id(name), val);
    }
    for &(name, val) in real_params {
        model.set_real_param(desc.param_id(name), val);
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

const LOOPS: &str = r#"`include "disciplines.vams"
module jmp_loops(a, b);
    inout a, b;
    electrical a, b;
    parameter integer n = 4;
    parameter integer sel = 0;
    integer i, j, k;
    real s, x;
    analog begin
        x = V(a, b);
        s = 0;
        i = 0; j = 0; k = 0;
        case (sel)
            // a while loop that only a break ends
            0: while (1) begin
                   if (i >= n) break;
                   s = s + x * i;
                   i = i + 1;
               end
            // continue in a for loop runs the step of the loop
            1: for (i = 0; i < 10; i = i + 1) begin
                   if (i % 2) continue;
                   s = s + i * x;
               end
            // continue in a while loop goes to its condition
            2: while (i < 10) begin
                   i = i + 1;
                   if (i <= n) continue;
                   s = s + i * x;
               end
            // continue and break in a repeat loop: a pass that continue ends is counted
            3: repeat (10) begin
                   k = k + 1;
                   if (k == 3) continue;
                   if (k > n) break;
                   s = s + k * x;
               end
            // a jump belongs to the loop around it: the outer loop goes on
            4: for (i = 0; i < 4; i = i + 1) begin
                   for (j = 0; j < 4; j = j + 1) begin
                       if (j > i) break;
                       if (j == 1) continue;
                       s = s + (10 * i + j) * x;
                   end
                   s = s + 1000 * x;
               end
            // what stands behind a jump is never reached
            5: for (i = 0; i < 10; i = i + 1) begin
                   if (i == n) begin
                       break;
                       s = s + 1e6;
                   end
                   s = s + x;
                   continue;
                   s = s + 1e9;
               end
            // a jump in an arm of a case and behind an else
            6: for (i = 0; i < 10; i = i + 1) begin
                   case (i)
                       1, 3: continue;
                       7: break;
                       default: s = s + i * x;
                   endcase
                   if (i < n) s = s + 100 * x; else continue;
                   s = s + 1000 * x;
               end
            // a break as the whole body: the loop makes no pass to its end
            7: begin
                   while (1) break;
                   repeat (5) break;
                   for (i = 0; i < 3; i = i + 1) continue;
                   s = (i + 1) * x;
               end
            // no jump: the loops as they were
            default: for (i = 0; i < n; i = i + 1) s = s + i * x;
        endcase
        I(a, b) <+ s;
    end
endmodule
"#;

/// What `jmp_loops` gives for `x` = 1: the sum that the loop of `sel` leaves
fn loops_expected(sel: i32, n: i32) -> f64 {
    let mut s = 0.0;
    match sel {
        0 => {
            let mut i = 0;
            loop {
                if i >= n {
                    break;
                }
                s += f64::from(i);
                i += 1;
            }
        }
        1 => {
            for i in 0..10 {
                if i % 2 != 0 {
                    continue;
                }
                s += f64::from(i);
            }
        }
        2 => {
            let mut i = 0;
            while i < 10 {
                i += 1;
                if i <= n {
                    continue;
                }
                s += f64::from(i);
            }
        }
        3 => {
            let mut k = 0;
            for _ in 0..10 {
                k += 1;
                if k == 3 {
                    continue;
                }
                if k > n {
                    break;
                }
                s += f64::from(k);
            }
        }
        4 => {
            for i in 0..4 {
                for j in 0..4 {
                    if j > i {
                        break;
                    }
                    if j == 1 {
                        continue;
                    }
                    s += f64::from(10 * i + j);
                }
                s += 1000.0;
            }
        }
        5 => {
            for i in 0..10 {
                if i == n {
                    break;
                }
                s += 1.0;
            }
        }
        6 => {
            for i in 0..10 {
                match i {
                    1 | 3 => continue,
                    7 => break,
                    _ => s += f64::from(i),
                }
                if i < n {
                    s += 100.0;
                } else {
                    continue;
                }
                s += 1000.0;
            }
        }
        7 => s = 4.0,
        _ => s = (0..n.max(0)).map(f64::from).sum(),
    }
    s
}

pub fn loops() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    for compact in [true, false] {
        let root_file = Utf8PathBuf::try_from(std::env::temp_dir())?
            .join(format!("openvaf_jumps_loops_{compact}.va"));
        std::fs::write(&root_file, LOOPS)?;
        let libs = compile_and_load_modules(&root_file, compact);
        let desc = module(libs, "jmp_loops");
        for sel in 0..=8 {
            for n in [-1, 0, 1, 2, 3, 4, 5, 9, 10, 11, 1000] {
                // a while loop that only a break ends makes n passes: keep them few
                if n == 1000 && sel != 0 {
                    continue;
                }
                for v in [1.0, -0.25, 3.0] {
                    let (i, di) = current(desc, &[("sel", sel), ("n", n)], &[], v)?;
                    let slope = loops_expected(sel, n);
                    let at = format!("compact={compact} sel={sel} n={n} v={v}");
                    assert!(close(i, slope * v), "{at}: {i:e} for {:e}", slope * v);
                    assert!(close(di, slope), "{at}: derivative {di:e} for {slope:e}");
                }
            }
        }
    }
    Ok(())
}

const HEADS: &str = r#"`include "disciplines.vams"
module jmp_heads(a, b);
    inout a, b;
    electrical a, b;
    parameter integer n = 4;
    parameter integer sel = 0;
    parameter real lim = 2.5;
    integer i, j, k;
    real s, x;
    analog begin
        x = V(a, b);
        s = 0;
        i = 0; j = 0; k = 0;
        case (sel)
            // two ways out: one on a parameter, one on the voltage
            0: while (1) begin
                   if (i >= n) break;
                   if (x * i > lim) break;
                   s = s + x * i;
                   i = i + 1;
               end
            // a break, a continue and a break
            1: while (1) begin
                   i = i + 1;
                   if (i > 20) break;
                   if (i % 2) continue;
                   if (i > n) break;
                   s = s + x * i;
               end
            // a for loop whose condition is a constant
            2: for (i = 0; 1; i = i + 1) begin
                   if (i >= n) break;
                   s = s + x * i;
               end
            // the break behind two conditions
            3: while (1) begin
                   if (i >= 2) begin
                       if (i >= n) break;
                   end
                   s = s + x * i;
                   i = i + 1;
               end
            // the break in the else
            4: while (1) begin
                   if (i < n) begin
                       s = s + x * i;
                       i = i + 1;
                   end else
                       break;
               end
            // such a loop in such a loop
            5: while (1) begin
                   j = 0;
                   while (1) begin
                       if (j >= i) break;
                       s = s + x;
                       j = j + 1;
                   end
                   i = i + 1;
                   if (i > n) break;
               end
            // nothing in the loop depends on the voltage
            6: begin
                   while (1) begin
                       if (i >= n) break;
                       k = k + i;
                       i = i + 1;
                   end
                   s = k * x;
               end
            // the loop is only left on the voltage, and what it leaves is a count
            7: begin
                   while (1) begin
                       if (x * i >= lim || i >= 50) break;
                       i = i + 1;
                   end
                   s = i * x;
               end
            // the loop leaves nothing that is used
            8: begin
                   while (1) begin
                       if (j >= n) break;
                       j = j + 1;
                   end
                   s = 2 * x;
               end
            // in a for loop, and left on the voltage or on the counter of that loop
            9: for (i = 0; i < n && i < 30; i = i + 1) begin
                   j = 0;
                   while (1) begin
                       if (x * j >= lim) break;
                       if (j >= i) break;
                       j = j + 1;
                   end
                   s = s + j * x;
               end
            // a parameter as the condition: this loop has a branch at its head
            default: while (sel) begin
                   if (i >= n) break;
                   s = s + x * i;
                   i = i + 1;
               end
        endcase
        I(a, b) <+ s;
    end
endmodule
"#;

/// What `jmp_heads` gives and its derivative by `x`
fn heads_expected(sel: i32, n: i32, lim: f64, x: f64) -> (f64, f64) {
    let (mut s, mut ds) = (0.0, 0.0);
    let mut i = 0;
    match sel {
        0 => loop {
            if i >= n || x * f64::from(i) > lim {
                break;
            }
            s += x * f64::from(i);
            ds += f64::from(i);
            i += 1;
        },
        1 => loop {
            i += 1;
            if i > 20 {
                break;
            }
            if i % 2 != 0 {
                continue;
            }
            if i > n {
                break;
            }
            s += x * f64::from(i);
            ds += f64::from(i);
        },
        3 => loop {
            if i >= 2 && i >= n {
                break;
            }
            s += x * f64::from(i);
            ds += f64::from(i);
            i += 1;
        },
        5 => loop {
            for _ in 0..i {
                s += x;
                ds += 1.0;
            }
            i += 1;
            if i > n {
                break;
            }
        },
        6 => {
            ds = (0..n.max(0)).map(f64::from).sum();
            s = ds * x;
        }
        7 => {
            while !(x * f64::from(i) >= lim || i >= 50) {
                i += 1;
            }
            s = f64::from(i) * x;
            ds = f64::from(i);
        }
        8 => (s, ds) = (2.0 * x, 2.0),
        9 => {
            for i in 0..n.clamp(0, 30) {
                let mut j = 0;
                while !(x * f64::from(j) >= lim || j >= i) {
                    j += 1;
                }
                s += f64::from(j) * x;
                ds += f64::from(j);
            }
        }
        _ => {
            for i in 0..n.max(0) {
                s += x * f64::from(i);
                ds += f64::from(i);
            }
        }
    }
    (s, ds)
}

pub fn heads() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    for compact in [true, false] {
        let root_file = Utf8PathBuf::try_from(std::env::temp_dir())?
            .join(format!("openvaf_jumps_heads_{compact}.va"));
        std::fs::write(&root_file, HEADS)?;
        let libs = compile_and_load_modules(&root_file, compact);
        let desc = module(libs, "jmp_heads");
        for sel in 0..=10 {
            for n in [-1, 0, 1, 2, 3, 4, 5, 9, 10, 11, 1000] {
                for lim in [2.5, 0.0, 1e3] {
                    for v in [1.0, -0.25, 3.0, 1e-3, 40.0] {
                        let (i, di) = current(desc, &[("sel", sel), ("n", n)], &[("lim", lim)], v)?;
                        let (s, ds) = heads_expected(sel, n, lim, v);
                        let at = format!("compact={compact} sel={sel} n={n} lim={lim} v={v}");
                        assert!(close(i, s), "{at}: {i:e} for {s:e}");
                        assert!(close(di, ds), "{at}: derivative {di:e} for {ds:e}");
                    }
                }
            }
        }
    }
    Ok(())
}

const NEWTON: &str = r#"`include "disciplines.vams"
module jmp_newton(a, b);
    inout a, b;
    electrical a, b;
    parameter real tol = 1e-12 from (0:1);
    parameter integer most = 100 from [1:inf);
    real y, d, v;
    integer passes;
    analog begin
        v = V(a, b);
        // the square root of v by Newton's method: the loop is left when a step is small
        y = v > 1 ? v : 1;
        passes = 0;
        repeat (most) begin
            passes = passes + 1;
            d = (y * y - v) / (2 * y);
            y = y - d;
            if (abs(d) <= tol * y) break;
        end
        I(a, b) <+ y + 1000 * passes;
    end
endmodule
"#;

pub fn newton() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    for compact in [true, false] {
        let root_file = Utf8PathBuf::try_from(std::env::temp_dir())?
            .join(format!("openvaf_jumps_newton_{compact}.va"));
        std::fs::write(&root_file, NEWTON)?;
        let libs = compile_and_load_modules(&root_file, compact);
        let desc = module(libs, "jmp_newton");
        for tol in [1e-3, 1e-6, 1e-9, 1e-12, 1e-15] {
            for most in [1, 2, 5, 100, 100_000] {
                for v in [1e-6, 0.01, 0.5, 1.0, 2.0, 1e3, 1e9] {
                    let (i, di) = current(desc, &[("most", most)], &[("tol", tol)], v)?;
                    // the same loop
                    let mut y: f64 = if v > 1.0 { v } else { 1.0 };
                    let mut dy = if v > 1.0 { 1.0 } else { 0.0 };
                    let mut passes = 0;
                    for _ in 0..most {
                        passes += 1;
                        let d = (y * y - v) / (2.0 * y);
                        // d of d by v, with y a function of v
                        let dd =
                            (2.0 * y * dy - 1.0) / (2.0 * y) - (y * y - v) * dy / (2.0 * y * y);
                        y -= d;
                        dy -= dd;
                        if d.abs() <= tol * y {
                            break;
                        }
                    }
                    let at = format!("compact={compact} tol={tol} most={most} v={v}");
                    let i_exp = y + 1000.0 * f64::from(passes);
                    assert!(close(i, i_exp), "{at}: {i:e} for {i_exp:e}");
                    assert!(
                        (di - dy).abs() <= 1e-9 * dy.abs().max(1e-30),
                        "{at}: derivative {di:e} for {dy:e}"
                    );
                    if most == 100_000 && tol >= 1e-12 {
                        assert!(passes < 60, "{at}: the loop was left after {passes} passes");
                        // a last step of at most tol * y leaves an error of its square
                        let bound = (tol * tol + 8.0 * f64::EPSILON) * v.sqrt();
                        assert!((y - v.sqrt()).abs() <= bound, "{at}: {y:e}");
                    }
                }
            }
        }
    }
    Ok(())
}

const FUNCTIONS: &str = r#"`include "disciplines.vams"
module jmp_fun(a, b);
    inout a, b;
    electrical a, b;
    parameter real lo = -1.0;
    parameter real hi = 2.0;
    parameter integer sel = 0;

    // a return behind a condition, and the name of the function for the last value
    analog function real clip;
        input x, lo, hi;
        real x, lo, hi;
        begin
            if (x < lo) return lo;
            if (x > hi) return hi;
            clip = x;
        end
    endfunction

    // a return out of a loop
    analog function integer root_up;
        input x;
        real x;
        integer i;
        begin
            for (i = 0; i < 100; i = i + 1)
                if (i * i >= x) return i;
            root_up = -1;
        end
    endfunction

    // the value of a return is converted as that of an assignment is
    analog function integer rounded;
        input x;
        real x;
        begin
            return x;
            rounded = 77;
        end
    endfunction

    analog function real as_real;
        input k;
        integer k;
        begin
            return k / 2;
        end
    endfunction

    // an output argument has what the function left in it at its return
    analog function real divide;
        input x, y;
        output rest;
        real x, y, rest;
        begin
            rest = -1;
            if (y == 0) return 0;
            rest = x - y * floor(x / y);
            return floor(x / y);
            rest = -2;
        end
    endfunction

    // a return in a loop in a loop, a break and a continue in a function
    analog function real walk;
        input x, limit;
        real x;
        integer limit;
        integer i, j;
        real s;
        begin
            s = 0;
            for (i = 0; i < 5; i = i + 1) begin
                j = 0;
                while (1) begin
                    j = j + 1;
                    if (j > 3) break;
                    if (j == 2) continue;
                    s = s + x;
                    if (s > limit) return -s;
                end
            end
            return s;
        end
    endfunction

    real r, v;
    analog begin
        v = V(a, b);
        r = 0;
        case (sel)
            0: I(a, b) <+ clip(v, lo, hi);
            1: I(a, b) <+ root_up(v);
            2: I(a, b) <+ rounded(v);
            3: I(a, b) <+ as_real(7) + as_real(-7) * 10;
            4: I(a, b) <+ divide(v, lo, r) + 100 * r;
            5: I(a, b) <+ walk(v, 4);
            // a function with a return in an argument of a function with a return
            default: I(a, b) <+ clip(clip(v, 0.0, 1.0) * 3, lo, hi) + root_up(clip(v, 0.0, 50.0));
        endcase
    end
endmodule
"#;

pub fn functions() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    let clip = |x: f64, lo: f64, hi: f64| {
        if x < lo {
            lo
        } else if x > hi {
            hi
        } else {
            x
        }
    };
    let root_up = |x: f64| (0..100).find(|&i| f64::from(i * i) >= x).unwrap_or(-1);
    // a real that is assigned to an integer is rounded, a half away from zero
    let rounded = |x: f64| x.round();
    let walk = |x: f64, limit: f64| {
        let mut s = 0.0;
        for _ in 0..5 {
            let mut j = 0;
            loop {
                j += 1;
                if j > 3 {
                    break;
                }
                if j == 2 {
                    continue;
                }
                s += x;
                if s > limit {
                    return -s;
                }
            }
        }
        s
    };

    for compact in [true, false] {
        let root_file = Utf8PathBuf::try_from(std::env::temp_dir())?
            .join(format!("openvaf_jumps_fun_{compact}.va"));
        std::fs::write(&root_file, FUNCTIONS)?;
        let libs = compile_and_load_modules(&root_file, compact);
        let desc = module(libs, "jmp_fun");
        for (lo, hi) in [(-1.0, 2.0), (0.5, 0.75), (0.0, 0.0), (3.0, 1e9)] {
            for v in [-5.0, -1.0, -0.2, 0.0, 0.3, 0.6, 1.0, 2.0, 2.5, 16.0, 17.0, 1e4, 1e6] {
                for sel in 0..=6 {
                    let (i, _) = current(desc, &[("sel", sel)], &[("lo", lo), ("hi", hi)], v)?;
                    let i_exp = match sel {
                        0 => clip(v, lo, hi),
                        1 => f64::from(root_up(v)),
                        2 => rounded(v),
                        // 7 / 2 and -7 / 2 as integers
                        3 => 3.0 + -3.0 * 10.0,
                        4 => {
                            if lo == 0.0 {
                                0.0 + 100.0 * -1.0
                            } else {
                                let q = (v / lo).floor();
                                q + 100.0 * (v - lo * q)
                            }
                        }
                        5 => walk(v, 4.0),
                        _ => {
                            clip(clip(v, 0.0, 1.0) * 3.0, lo, hi)
                                + f64::from(root_up(clip(v, 0.0, 50.0)))
                        }
                    };
                    let at = format!("compact={compact} sel={sel} lo={lo} hi={hi} v={v}");
                    assert!(close(i, i_exp), "{at}: {i:e} for {i_exp:e}");
                }
            }
        }
    }
    Ok(())
}

const STRINGS: &str = r#"`include "disciplines.vams"
module jmp_strings(a, b);
    inout a, b;
    electrical a, b;

    // "The return statement shall override any value assigned to the function name." (4.7.2.2)
    analog function string pick;
        input k;
        integer k;
        begin
            pick = "first";
            if (k > 0) return "pos";
            if (k < 0) return "neg";
            pick = "zero";
        end
    endfunction

    // a real value is rounded for an integer function, a half away from zero
    analog function integer near;
        input x;
        real x;
        begin
            return x;
        end
    endfunction

    integer k;
    analog begin
        k = V(a, b) > 0.5 ? 2 : -2;
        $strobe("js %s %s %s %d %d %d %d", pick(k), pick(-k), pick(0), near(2.5), near(-2.5), near(0.49), near(3.5));
        I(a, b) <+ V(a, b);
    end
endmodule
"#;

pub fn strings() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    for compact in [true, false] {
        let root_file = Utf8PathBuf::try_from(std::env::temp_dir())?
            .join(format!("openvaf_jumps_strings_{compact}.va"));
        std::fs::write(&root_file, STRINGS)?;
        let libs = compile_and_load_modules(&root_file, compact);
        let desc = module(libs, "jmp_strings");
        for (v, expected) in [(1.0, "js pos neg zero 3 -3 0 4"), (0.0, "js neg pos zero 3 -3 0 4")]
        {
            let model = desc.new_model();
            model.process_params()?;
            let mut instance = model.new_instance();
            let mut sim = instance.mock_simulation(&model, desc.num_terminals, 300.0)?;
            sim.set_voltage("a", v);
            sim.set_voltage("b", 0.0);
            record_log();
            instance.eval(&model, &mut sim, EvalFlags::ANALYSIS_DC);
            let log = take_log();
            let lines: Vec<&str> = log
                .iter()
                .map(|msg| msg.msg.trim_end())
                .filter(|msg| msg.starts_with("js "))
                .collect();
            assert_eq!(lines, [expected], "compact={compact} v={v}");
        }
    }
    Ok(())
}

const ENDLESS: &str = r#"`include "disciplines.vams"
module jmp_endless(a, b);
    inout a, b;
    electrical a, b;
    parameter integer never = 0;
    real s;
    integer i;
    analog begin
        s = V(a, b);
        i = 0;
        // the loops are not reached: never is 0
        if (never == 1) begin
            (* openvaf_allow = "infinite_loop" *) while (1) s = s + V(a, b);
        end
        if (never == 2) begin
            (* openvaf_allow = "infinite_loop" *) while (1) ;
        end
        if (never == 3) begin
            (* openvaf_allow = "infinite_loop" *) for (i = 0; 1; i = i + 1) begin
                if (V(a, b) > i) continue;
                s = s + 1;
            end
        end
        // a condition that is always true and that the compiler does not see as such
        if (never == 4) begin
            while (never == 4) i = i + 1;
        end
        I(a, b) <+ s;
    end
endmodule
"#;

pub fn endless() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    for compact in [true, false] {
        let root_file = Utf8PathBuf::try_from(std::env::temp_dir())?
            .join(format!("openvaf_jumps_endless_{compact}.va"));
        std::fs::write(&root_file, ENDLESS)?;
        let libs = compile_and_load_modules(&root_file, compact);
        let desc = module(libs, "jmp_endless");
        for v in [1.0, -0.25, 3.0] {
            let (i, di) = current(desc, &[], &[], v)?;
            assert!(close(i, v), "compact={compact} v={v}: {i:e}");
            assert!(close(di, 1.0), "compact={compact} v={v}: derivative {di:e}");
        }

        // The analog block of these never ends. The lint does not see the loop, or is
        // allowed: the module is refused all the same.
        for (name, stmt) in NEVER_ENDS {
            let root_file = Utf8PathBuf::try_from(std::env::temp_dir())?
                .join(format!("openvaf_jumps_never_{name}_{compact}.va"));
            std::fs::write(&root_file, NEVER_ENDS_MODULE.replace("STATEMENT", stmt))?;
            assert!(!compiles(&root_file, compact), "compact={compact} {name}: {stmt}");
        }
    }
    Ok(())
}

const NEVER_ENDS_MODULE: &str = r#"`include "disciplines.vams"
module jmp_never(a, b);
    inout a, b;
    electrical a, b;
    real s;
    integer i;

    analog function real stuck;
        input x;
        real x;
        begin
            stuck = x;
            while (1 == 1) stuck = stuck + 1;
        end
    endfunction

    analog begin
        s = V(a, b);
        i = 0;
        STATEMENT
        I(a, b) <+ s;
    end
endmodule
"#;

const NEVER_ENDS: [(&str, &str); 6] = [
    ("comparison", "while (1 == 1) s = s + 1;"),
    ("negation", "while (!0) begin if (V(a, b) > 5) s = s + 1; end"),
    ("variable", "i = 1; while (i) s = s + V(a, b);"),
    ("allowed", r#"(* openvaf_allow = "infinite_loop" *) while (1) ;"#),
    ("allowed_sum", r#"(* openvaf_allow = "infinite_loop" *) while (1) s = s + V(a, b);"#),
    ("function", "s = stuck(V(a, b));"),
];
