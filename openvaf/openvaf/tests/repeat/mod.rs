//! The repeat statement (Verilog-AMS 2023, 5.9.1).
//!
//! "repeat() executes a statement a fixed number of times. Evaluation of the expression
//! decides how many times a statement is executed." "The repeat and while expressions shall
//! be evaluated once before the execution of any statement in order to determine the number
//! of times, if any, the statements are executed."
//!
//! [`twins`] holds modules with a repeat statement against twins without one (`<name>_ref`:
//! the passes written out by hand, or a while loop with a counter of its own and a count
//! rounded by hand): every residual and every entry of the Jacobian, resistive and
//! reactive, with and without `-s`. The numbers worked out by hand stand next to them, and
//! every entry of the Jacobian is held against a finite difference of the residuals
//! ([`jacobian_is_difference`]), which needs neither a twin nor a number worked out by hand.

use camino::Utf8PathBuf;
use mini_harness::Result;

use crate::compile_and_load_modules;
use crate::load::{osdi_str, EvalFlags, OsdiDescriptor};

const SRC: &str = r#"`include "disciplines.vams"

// I = g V^3, the cube by three multiplications
module rp_cube(a, b);
    inout a, b;
    electrical a, b;
    parameter real g = 1m;
    real y;
    analog begin
        y = 1;
        repeat (3) y = y * V(a, b);
        I(a, b) <+ g * y;
    end
endmodule

module rp_cube_ref(a, b);
    inout a, b;
    electrical a, b;
    parameter real g = 1m;
    real y;
    analog begin
        y = 1;
        y = y * V(a, b);
        y = y * V(a, b);
        y = y * V(a, b);
        I(a, b) <+ g * y;
    end
endmodule

// six steps of Newton's method for x * x = V(a), from x = 1: I(b) = g sqrt(V(a))
module rp_newton(a, b);
    inout a, b;
    electrical a, b;
    parameter real g = 1m;
    real x;
    analog begin
        x = 1;
        repeat (6) x = x - (x * x - V(a)) / (2 * x);
        I(b) <+ g * x;
    end
endmodule

module rp_newton_ref(a, b);
    inout a, b;
    electrical a, b;
    parameter real g = 1m;
    real x;
    analog begin
        x = 1;
        x = x - (x * x - V(a)) / (2 * x);
        x = x - (x * x - V(a)) / (2 * x);
        x = x - (x * x - V(a)) / (2 * x);
        x = x - (x * x - V(a)) / (2 * x);
        x = x - (x * x - V(a)) / (2 * x);
        x = x - (x * x - V(a)) / (2 * x);
        I(b) <+ g * x;
    end
endmodule

// the count is a real parameter: a capacitor of (number of passes) * c
module rp_cap(a, b);
    inout a, b;
    electrical a, b;
    parameter real n = 2.5;
    parameter real c = 1n;
    real q;
    analog begin
        q = 0;
        repeat (n) q = q + c * V(a, b);
        I(a, b) <+ ddt(q);
    end
endmodule

module rp_cap_ref(a, b);
    inout a, b;
    electrical a, b;
    parameter real n = 2.5;
    parameter real c = 1n;
    real q, r;
    integer i, k;
    analog begin
        r = (n >= 0) ? floor(n + 0.5) : -floor(0.5 - n);
        k = r;
        q = 0;
        i = 0;
        while (i < k) begin
            q = q + c * V(a, b);
            i = i + 1;
        end
        I(a, b) <+ ddt(q);
    end
endmodule

// the count is a voltage: (number of passes) * g between a and b, nothing from the node n
module rp_cnt(a, b, n);
    inout a, b, n;
    electrical a, b, n;
    parameter real g = 1m;
    real x;
    analog begin
        x = 0;
        repeat (V(n)) x = x + V(a, b);
        I(a, b) <+ g * x;
    end
endmodule

module rp_cnt_ref(a, b, n);
    inout a, b, n;
    electrical a, b, n;
    parameter real g = 1m;
    real x, r;
    integer i, k;
    analog begin
        r = (V(n) >= 0) ? floor(V(n) + 0.5) : -floor(0.5 - V(n));
        k = r;
        x = 0;
        i = 0;
        while (i < k) begin
            x = x + V(a, b);
            i = i + 1;
        end
        I(a, b) <+ g * x;
    end
endmodule

// the count is evaluated once: the body adds to its variable, and its function (with an
// output argument and a counter of its calls) runs once. 2 passes; m = 2 + 2 * 5 = 12,
// calls = 1, y = 2 V(a, b) + 2: I = g (2 V + (2 V + 2) + 12 + 1)
module rp_once(a, b);
    inout a, b;
    electrical a, b;
    parameter real g = 1m;
    integer m, calls;
    real x, y;
    analog function integer same;
        input k, v;
        output twice;
        inout calls;
        integer k, calls;
        real v, twice;
        begin
            twice = 2 * v;
            calls = calls + 1;
            same = k;
        end
    endfunction
    analog begin
        m = 2;
        calls = 0;
        x = 0;
        y = 0;
        repeat (same(m, V(a, b), y, calls)) begin
            x = x + V(a, b);
            y = y + 1;
            m = m + 5;
        end
        I(a, b) <+ g * (x + y + m + calls);
    end
endmodule

module rp_once_ref(a, b);
    inout a, b;
    electrical a, b;
    parameter real g = 1m;
    integer m, calls, k;
    real x, y;
    analog function integer same;
        input k, v;
        output twice;
        inout calls;
        integer k, calls;
        real v, twice;
        begin
            twice = 2 * v;
            calls = calls + 1;
            same = k;
        end
    endfunction
    analog begin
        m = 2;
        calls = 0;
        x = 0;
        y = 0;
        k = same(m, V(a, b), y, calls);
        x = x + V(a, b);
        y = y + 1;
        m = m + 5;
        x = x + V(a, b);
        y = y + 1;
        m = m + 5;
        I(a, b) <+ g * (x + y + m + calls);
    end
endmodule

// nested, the inner count from a variable of the outer body, in an if, a case, a while and
// a for: 1 + 2 + 3 = 6 passes of V^2 in each of the four, I = g * 24 V^2
module rp_nest(a, b);
    inout a, b;
    electrical a, b;
    parameter real g = 1m;
    parameter integer sel = 1;
    integer i, k;
    real x;
    analog begin
        x = 0;
        k = 0;
        if (sel > 0)
            repeat (3) begin
                k = k + 1;
                repeat (k) x = x + V(a, b) * V(a, b);
            end
        case (sel)
            1: repeat (2) repeat (3) x = x + V(a, b) * V(a, b);
            default: ;
        endcase
        i = 0;
        while (i < 3) begin
            i = i + 1;
            repeat (i) x = x + V(a, b) * V(a, b);
        end
        for (i = 1; i < 4; i = i + 1)
            repeat (i) x = x + V(a, b) * V(a, b);
        I(a, b) <+ g * x;
    end
endmodule

module rp_nest_ref(a, b);
    inout a, b;
    electrical a, b;
    parameter real g = 1m;
    parameter integer sel = 1;
    integer i;
    real x;
    analog begin
        x = 0;
        i = 0;
        while (i < 24) begin
            x = x + V(a, b) * V(a, b);
            i = i + 1;
        end
        I(a, b) <+ g * x;
    end
endmodule

// in the arms of a case and in its default arm: 2, 4 or 7 passes, I = g (passes) V
module rp_case(a, b);
    inout a, b;
    electrical a, b;
    parameter real g = 1m;
    parameter real sel = 0;
    integer k;
    real x;
    analog begin
        x = 0;
        k = sel;
        case (k)
            0: repeat (2) x = x + V(a, b);
            1, 2: repeat (4) x = x + V(a, b);
            default: repeat (7) x = x + V(a, b);
        endcase
        I(a, b) <+ g * x;
    end
endmodule

module rp_case_ref(a, b);
    inout a, b;
    electrical a, b;
    parameter real g = 1m;
    parameter real sel = 0;
    real x;
    analog begin
        if (sel == 0)
            x = 2 * V(a, b);
        else if (sel == 1 || sel == 2)
            x = 4 * V(a, b);
        else
            x = 7 * V(a, b);
        I(a, b) <+ g * x;
    end
endmodule

// in an analog function that is called with two counts: I = g (V^4 + V^2)
module rp_fn(a, b);
    inout a, b;
    electrical a, b;
    parameter real g = 1m;
    analog function real pw;
        input x, n;
        real x;
        integer n;
        begin
            pw = 1;
            repeat (n) pw = pw * x;
        end
    endfunction
    analog I(a, b) <+ g * (pw(V(a, b), 4) + pw(V(a, b), 2));
endmodule

module rp_fn_ref(a, b);
    inout a, b;
    electrical a, b;
    parameter real g = 1m;
    real v;
    analog begin
        v = V(a, b);
        I(a, b) <+ g * (1 * v * v * v * v + 1 * v * v);
    end
endmodule

// in an analog initial block: k = 2^(passes), I = g k V
module rp_init(a, b);
    inout a, b;
    electrical a, b;
    parameter real g = 1m;
    parameter real n = 3;
    real k;
    analog initial begin
        k = 1;
        repeat (n) k = 2 * k;
    end
    analog I(a, b) <+ g * k * V(a, b);
endmodule

module rp_init_ref(a, b);
    inout a, b;
    electrical a, b;
    parameter real g = 1m;
    parameter real n = 3;
    real k, r;
    integer i, m;
    analog initial begin
        r = (n >= 0) ? floor(n + 0.5) : -floor(0.5 - n);
        m = r;
        k = 1;
        i = 0;
        while (i < m) begin
            k = 2 * k;
            i = i + 1;
        end
    end
    analog I(a, b) <+ g * k * V(a, b);
endmodule

// the count calls a function that holds a repeat statement of its own (1 + 2 + ... + n),
// and the body changes the argument of that call: tri(3) = 6 passes, k = 3 + 6 = 9,
// I = g (6 V + 9)
module rp_fncount(a, b);
    inout a, b;
    electrical a, b;
    parameter real g = 1m;
    integer k;
    real x;
    analog function integer tri;
        input n;
        integer n;
        integer i;
        begin
            tri = 0;
            i = 0;
            repeat (n) begin
                i = i + 1;
                tri = tri + i;
            end
        end
    endfunction
    analog begin
        k = 3;
        x = 0;
        repeat (tri(k)) begin
            x = x + V(a, b);
            k = k + 1;
        end
        I(a, b) <+ g * (x + k);
    end
endmodule

module rp_fncount_ref(a, b);
    inout a, b;
    electrical a, b;
    parameter real g = 1m;
    analog I(a, b) <+ g * (6 * V(a, b) + 9);
endmodule

// one in the other, one count a voltage and the other a parameter, both ways round, and
// three deep. With t = passes(V(n)) * passes(m): I = g (t p V + t p V^2 + 2 t V)
module rp_mixed(a, b, n);
    inout a, b, n;
    electrical a, b, n;
    parameter real g = 1m;
    parameter real m = 3;
    parameter real p = 0.25;
    real x1, x2, x3;
    analog begin
        x1 = 0;
        x2 = 0;
        x3 = 0;
        repeat (V(n)) repeat (m) x1 = x1 + p * V(a, b);
        repeat (m) repeat (V(n)) x2 = x2 + p * V(a, b) * V(a, b);
        repeat (V(n)) repeat (m) repeat (2) x3 = x3 + V(a, b);
        I(a, b) <+ g * (x1 + x2 + x3);
    end
endmodule

module rp_mixed_ref(a, b, n);
    inout a, b, n;
    electrical a, b, n;
    parameter real g = 1m;
    parameter real m = 3;
    parameter real p = 0.25;
    real rn, rm, t;
    analog begin
        rn = (V(n) >= 0) ? floor(V(n) + 0.5) : 0;
        rm = (m >= 0) ? floor(m + 0.5) : 0;
        t = rn * rm;
        I(a, b) <+ g * (t * p * V(a, b) + t * p * V(a, b) * V(a, b) + 2 * t * V(a, b));
    end
endmodule

// ddx() of a variable that the loop changes, in the loop and behind it: x = V(a)^k behind
// k passes, so y = 1 + 2 V(a) + 3 V(a)^2 from the loop and 3 V(a)^2 behind it
module rp_ddx(a, b);
    inout a, b;
    electrical a, b;
    parameter real g = 1m;
    real x, y;
    analog begin
        x = 1;
        y = 0;
        repeat (3) begin
            x = x * V(a);
            y = y + ddx(x, V(a));
        end
        y = y + ddx(x, V(a));
        I(a, b) <+ g * y;
    end
endmodule

module rp_ddx_ref(a, b);
    inout a, b;
    electrical a, b;
    parameter real g = 1m;
    real v;
    analog begin
        v = V(a);
        I(a, b) <+ g * (1 + 2 * v + 3 * v * v + 3 * v * v);
    end
endmodule
"#;

const G: f64 = 1e-3;
const C: f64 = 1e-9;
const P: f64 = 0.25;
/// The step of the finite difference: a power of two, so that V + H is exact
const H: f64 = 1.0 / 512.0;

/// A residual or an entry of the Jacobian: its name, the resistive and the reactive part
type Numbers = Vec<(String, f64, f64)>;

fn module(libs: &'static [OsdiDescriptor], name: &str) -> &'static OsdiDescriptor {
    libs.iter()
        .find(|desc| unsafe { osdi_str(desc.name) } == name)
        .unwrap_or_else(|| panic!("module {name} was compiled"))
}

/// Every residual and every entry of the Jacobian of `desc` at the voltages `v`, with the
/// real parameters `params`
fn numbers(
    desc: &'static OsdiDescriptor,
    params: &[(&str, f64)],
    v: &[(&str, f64)],
) -> Result<Numbers> {
    let model = desc.new_model();
    for &(name, val) in params {
        model.set_real_param(desc.param_id(name), val);
    }
    model.process_params()?;
    let mut instance = model.new_instance();
    let mut sim = instance.mock_simulation(&model, desc.num_terminals, 300.0)?;
    for &(node, v) in v {
        sim.set_voltage(node, v);
    }
    instance.eval(&model, &mut sim, EvalFlags::ANALYSIS_TRAN);
    instance.load_dae(&model, &mut sim);
    let nodes: Vec<&str> = sim.nodes.iter().copied().collect();
    let mut res = Vec::new();
    for node in &nodes[1..] {
        let (resist, react) = sim.read_residual(node);
        res.push(((*node).to_owned(), resist, react));
    }
    for &(hi, lo) in &sim.jacobian_info {
        if hi == 0 || lo == 0 {
            continue;
        }
        let (hi, lo) = (nodes[hi as usize], nodes[lo as usize]);
        let (resist, react) = sim.read_jacobian(hi, lo);
        res.push((format!("({hi}, {lo})"), resist, react));
    }
    Ok(res)
}

fn close(val: f64, expected: f64) -> bool {
    (val - expected).abs() <= 1e-12 * expected.abs().max(1e-30)
}

/// The numbers of the module with a repeat statement are those of its twin. An entry that
/// only one of the two has is zero (a derivative that is zero everywhere).
fn same(what: &str, loops: &Numbers, twin: &Numbers) {
    let get = |numbers: &Numbers, name: &str| {
        numbers.iter().find(|(n, ..)| n == name).map_or((0.0, 0.0), |&(_, r, c)| (r, c))
    };
    for (name, ..) in loops.iter().chain(twin) {
        let ((r1, c1), (r2, c2)) = (get(loops, name), get(twin, name));
        assert!(
            close(r1, r2) && close(c1, c2),
            "{what} {name}: ({r1:e}, {c1:e}) with repeat, ({r2:e}, {c2:e}) in the twin"
        );
    }
}

/// The Jacobian against the residuals, without a twin: the derivative of every residual by
/// the voltage of every node of `wrt` is the entry of the Jacobian, resistive and reactive.
/// The derivative is the five-point difference of the residuals at V - 2 h, V - h, V + h
/// and V + 2 h, which is exact for a polynomial of degree four. An entry that the module
/// does not have is zero.
fn jacobian_is_difference(
    what: &str,
    desc: &'static OsdiDescriptor,
    params: &[(&str, f64)],
    v: &[(&str, f64)],
    wrt: &[&str],
) -> Result<()> {
    let at = numbers(desc, params, v)?;
    let residuals: Vec<&str> =
        at.iter().map(|(name, ..)| name.as_str()).filter(|name| !name.starts_with('(')).collect();
    for &node in wrt {
        let mut shifted = Vec::new();
        for k in [-2.0, -1.0, 1.0, 2.0] {
            let v: Vec<_> =
                v.iter().map(|&(n, x)| (n, if n == node { x + k * H } else { x })).collect();
            shifted.push(numbers(desc, params, &v)?);
        }
        for &row in &residuals {
            let get = |numbers: &Numbers, name: &str| {
                numbers.iter().find(|(n, ..)| n == name).map_or((0.0, 0.0), |&(_, r, c)| (r, c))
            };
            let f: Vec<(f64, f64)> = shifted.iter().map(|numbers| get(numbers, row)).collect();
            let entry = get(&at, &format!("({row}, {node})"));
            let parts: [(&str, f64, [f64; 4]); 2] = [
                ("resistive", entry.0, [f[0].0, f[1].0, f[2].0, f[3].0]),
                ("reactive", entry.1, [f[0].1, f[1].1, f[2].1, f[3].1]),
            ];
            for (part, jacobian, [m2, m1, p1, p2]) in parts {
                let difference = (m2 - 8.0 * m1 + 8.0 * p1 - p2) / (12.0 * H);
                // the rounding of the residuals, divided by the step
                let floor = 1e-11 * [m2, m1, p1, p2].iter().fold(0.0f64, |m, x| m.max(x.abs()));
                assert!(
                    (jacobian - difference).abs()
                        <= 2e-8 * jacobian.abs().max(difference.abs()) + floor,
                    "{what}: the {part} entry ({row}, {node}) is {jacobian:e}, the difference \
                     of the residuals {difference:e}"
                );
            }
        }
    }
    Ok(())
}

/// The entry `name` of `numbers` is (`resist`, `react`)
fn is(what: &str, numbers: &Numbers, name: &str, resist: f64, react: f64) {
    let &(_, r, c) = numbers
        .iter()
        .find(|(n, ..)| n == name)
        .unwrap_or_else(|| panic!("{what}: there is an entry {name}"));
    assert!(
        close(r, resist) && close(c, react),
        "{what} {name}: ({r:e}, {c:e}), expected ({resist:e}, {react:e})"
    );
}

/// The number of passes of `repeat (n)`: n as an integer (to the nearest, a half away from
/// zero: 4.2.1.1), no pass for zero or a negative count
fn passes(n: f64) -> f64 {
    if n > 0.0 {
        (n + 0.5).floor()
    } else {
        0.0
    }
}

pub fn twins() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    let tmp_dir = Utf8PathBuf::try_from(std::env::temp_dir())?;
    for compact in [false, true] {
        let root_file = tmp_dir.join(format!("openvaf_repeat_compact_{compact}_test.va"));
        std::fs::write(&root_file, SRC)?;
        let libs = compile_and_load_modules(&root_file, compact);
        assert_eq!(libs.len(), 24);
        let pair = |name: &str, params: &[(&str, f64)], v: &[(&str, f64)]| -> Result<Numbers> {
            let what = format!("compact={compact} {name} {params:?} {v:?}");
            let loops = numbers(module(libs, name), params, v)?;
            let twin = numbers(module(libs, &format!("{name}_ref")), params, v)?;
            same(&what, &loops, &twin);
            // by the voltages of the body; a voltage that is the count has no derivative
            jacobian_is_difference(&what, module(libs, name), params, v, &["a", "b"])?;
            Ok(loops)
        };

        for (va, vb) in [(0.8125, 0.0), (1.75, 0.5), (-0.25, 0.375)] {
            let v = va - vb;
            let at = [("a", va), ("b", vb)];
            let what = format!("compact={compact} V(a) = {va}, V(b) = {vb}:");

            // I = g V^3 and its derivative 3 g V^2
            let n = pair("rp_cube", &[], &at)?;
            is(&format!("{what} rp_cube"), &n, "a", G * v * v * v, 0.0);
            is(&format!("{what} rp_cube"), &n, "b", -G * v * v * v, 0.0);
            is(&format!("{what} rp_cube"), &n, "(a, a)", 3.0 * G * v * v, 0.0);
            is(&format!("{what} rp_cube"), &n, "(a, b)", -3.0 * G * v * v, 0.0);
            is(&format!("{what} rp_cube"), &n, "(b, a)", -3.0 * G * v * v, 0.0);
            is(&format!("{what} rp_cube"), &n, "(b, b)", 3.0 * G * v * v, 0.0);

            // the count is a parameter: the charge passes * c * V and the capacitance
            for count in [2.5, 2.4, 3.5, 0.5, 0.49, 1.0, 7.0, 0.0, -0.5, -3.0, 1000.0] {
                let k = passes(count);
                let n = pair("rp_cap", &[("n", count)], &at)?;
                let what = format!("{what} rp_cap n = {count}");
                is(&what, &n, "a", 0.0, k * C * v);
                is(&what, &n, "b", 0.0, -k * C * v);
                if let Some(&(_, resist, react)) = n.iter().find(|(name, ..)| name == "(a, a)") {
                    assert!(resist == 0.0 && close(react, k * C), "{what} (a, a): {react:e}");
                } else {
                    panic!("{what}: there is an entry (a, a)");
                }
            }

            // the count is evaluated once: 2 passes, 12, 1 call, 2 V + 2
            let n = pair("rp_once", &[], &at)?;
            is(
                &format!("{what} rp_once"),
                &n,
                "a",
                G * (2.0 * v + (2.0 * v + 2.0) + 12.0 + 1.0),
                0.0,
            );
            is(&format!("{what} rp_once"), &n, "(a, a)", 4.0 * G, 0.0);

            // 24 passes of V^2 and the derivative 48 V
            let n = pair("rp_nest", &[], &at)?;
            is(&format!("{what} rp_nest"), &n, "a", 24.0 * G * v * v, 0.0);
            is(&format!("{what} rp_nest"), &n, "(a, a)", 48.0 * G * v, 0.0);
            is(&format!("{what} rp_nest"), &n, "(a, b)", -48.0 * G * v, 0.0);

            // in the arms of a case: passes * g * V and the derivative passes * g
            for (sel, k) in [(0.0, 2.0), (1.0, 4.0), (2.0, 4.0), (3.0, 7.0), (-1.0, 7.0)] {
                let n = pair("rp_case", &[("sel", sel)], &at)?;
                let what = format!("{what} rp_case sel = {sel}");
                is(&what, &n, "a", k * G * v, 0.0);
                is(&what, &n, "(a, a)", k * G, 0.0);
                is(&what, &n, "(a, b)", -k * G, 0.0);
            }

            // V^4 + V^2 and the derivative 4 V^3 + 2 V
            let n = pair("rp_fn", &[], &at)?;
            is(&format!("{what} rp_fn"), &n, "a", G * (v.powi(4) + v * v), 0.0);
            is(&format!("{what} rp_fn"), &n, "(a, a)", G * (4.0 * v.powi(3) + 2.0 * v), 0.0);

            // in an analog initial block: 2^passes
            for (count, k) in [(3.0, 8.0), (0.0, 1.0), (2.5, 8.0), (1.4, 2.0), (-1.0, 1.0)] {
                let n = pair("rp_init", &[("n", count)], &at)?;
                let what = format!("{what} rp_init n = {count}");
                is(&what, &n, "a", k * G * v, 0.0);
                is(&what, &n, "(a, a)", k * G, 0.0);
                is(&what, &n, "(a, b)", -k * G, 0.0);
            }

            // a function with a repeat statement in the count: 6 passes, k = 9 behind them
            let n = pair("rp_fncount", &[], &at)?;
            is(&format!("{what} rp_fncount"), &n, "a", G * (6.0 * v + 9.0), 0.0);
            is(&format!("{what} rp_fncount"), &n, "(a, a)", 6.0 * G, 0.0);

            // one count a voltage, the other a parameter: t = passes(V(n)) * passes(m)
            for (count, m) in [(2.0, 3.0), (2.5, 1.5), (0.4, 3.0), (3.2, 0.0), (-1.0, 2.0)] {
                let t = passes(count) * passes(m);
                let n = pair("rp_mixed", &[("m", m)], &[("a", va), ("b", vb), ("n", count)])?;
                let what = format!("{what} rp_mixed V(n) = {count}, m = {m}");
                is(&what, &n, "a", G * (t * P * v + t * P * v * v + 2.0 * t * v), 0.0);
                is(&what, &n, "(a, a)", G * (t * P + 2.0 * t * P * v + 2.0 * t), 0.0);
                for &(ref name, resist, react) in &n {
                    if name == "n" || name.ends_with(", n)") || name.starts_with("(n,") {
                        assert!(resist == 0.0 && react == 0.0, "{what} {name}: {resist:e}");
                    }
                }
            }

            // ddx() in the loop and behind it: 1 + 2 V(a) + 6 V(a)^2 and its derivative
            let n = pair("rp_ddx", &[], &at)?;
            is(&format!("{what} rp_ddx"), &n, "a", G * (1.0 + 2.0 * va + 6.0 * va * va), 0.0);
            is(&format!("{what} rp_ddx"), &n, "(a, a)", G * (2.0 + 12.0 * va), 0.0);

            // the count is a voltage: passes * g * V, the derivative passes * g, nothing by V(n)
            for count in [3.2, 2.5, 2.4999, 1.0, 0.5, 0.4, 0.0, -0.5, -2.0] {
                let k = passes(count);
                let n = pair("rp_cnt", &[], &[("a", va), ("b", vb), ("n", count)])?;
                let what = format!("{what} rp_cnt V(n) = {count}");
                is(&what, &n, "a", k * G * v, 0.0);
                is(&what, &n, "b", -k * G * v, 0.0);
                is(&what, &n, "(a, a)", k * G, 0.0);
                is(&what, &n, "(b, a)", -k * G, 0.0);
                for &(ref name, resist, react) in &n {
                    if name == "n" || name.ends_with(", n)") || name.starts_with("(n,") {
                        assert!(resist == 0.0 && react == 0.0, "{what} {name}: {resist:e}");
                    }
                }
            }
        }

        // the square root and its derivative (the voltage is positive)
        for va in [0.8125, 1.75, 0.3125, 3.5] {
            let n = pair("rp_newton", &[], &[("a", va), ("b", 0.25)])?;
            let what = format!("compact={compact} rp_newton V(a) = {va}");
            is(&what, &n, "b", G * va.sqrt(), 0.0);
            is(&what, &n, "(b, a)", G * 0.5 / va.sqrt(), 0.0);
        }
    }
    Ok(())
}
