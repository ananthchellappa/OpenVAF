//! Analog user-defined functions (Verilog-AMS 2023, 4.7).
//!
//! "An analog user-defined function call is an operand within an expression." (4.7.3), so
//! a call can stand in an argument of another call, of the same function too: only a
//! function that calls itself is excluded ("shall not call itself directly or indirectly,
//! i.e., recursive functions are not permitted"). A call is compiled in place, and the
//! arguments of a function are the same places for every call of it: the values of all
//! arguments of a call are computed before one of them is put in its place
//! ([`nested_calls`]).
//!
//! "analog_function_type ::= integer | real | string" (Syntax 4-5): a function can have a
//! string as its value and as an argument of any direction ([`strings`]).

use camino::Utf8PathBuf;
use mini_harness::Result;

use crate::compile_and_load_modules;
use crate::load::{osdi_str, EvalFlags, OsdiDescriptor};

fn module(libs: &'static [OsdiDescriptor], name: &str) -> &'static OsdiDescriptor {
    libs.iter()
        .find(|desc| unsafe { osdi_str(desc.name) } == name)
        .unwrap_or_else(|| panic!("module {name} was compiled"))
}

/// [`current`] of a module whose integer parameters are set.
fn current_with(
    desc: &'static OsdiDescriptor,
    params: &[(&str, i32)],
    v: f64,
) -> Result<(f64, f64)> {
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
    let slope = sim.read_jacobian_entry("a", "a").map_or(0.0, |entry| entry.0);
    Ok((sim.read_residual("a").0, slope))
}

/// The current from `a` to `b` and its derivative by the voltage at `a`, with `b` at 0. A
/// module without an entry in the Jacobian has a current that does not depend on the
/// voltage.
fn current(desc: &'static OsdiDescriptor, v: f64) -> Result<(f64, f64)> {
    let model = desc.new_model();
    model.process_params()?;
    let mut instance = model.new_instance();
    let mut sim = instance.mock_simulation(&model, desc.num_terminals, 300.0)?;
    sim.set_voltage("a", v);
    sim.set_voltage("b", 0.0);
    instance.eval(&model, &mut sim, EvalFlags::ANALYSIS_DC);
    instance.load_dae(&model, &mut sim);
    let slope = sim.read_jacobian_entry("a", "a").map_or(0.0, |entry| entry.0);
    Ok((sim.read_residual("a").0, slope))
}

fn close(val: f64, expected: f64, tol: f64) -> bool {
    (val - expected).abs() <= tol * expected.abs().max(1.0)
}

/// The functions of [`nested_calls`]. None is symmetric in its arguments, so that an
/// argument that has the value of another call shows.
const NESTED_FUNCTIONS: &str = r#"
    analog function real sub;
        input x, y;
        real x, y;
        sub = x - y;
    endfunction
    analog function real wsum;
        input x, y, z;
        real x, y, z;
        wsum = x - 2.0*y + 0.25*z*x;
    endfunction
    analog function integer isub;
        input x, y;
        integer x, y;
        isub = x - 3*y;
    endfunction
    analog function real both;
        input x, y;
        output z;
        real x, y, z;
        begin
            z = x*y;
            both = x - y;
        end
    endfunction
    analog function real via;
        input x;
        real x;
        via = sub(x, 1.0);
    endfunction
    analog function real chain;
        input x, y;
        real x, y;
        chain = sub(x, sub(y, sub(x, y)));
    endfunction
    analog function real chain_ref;
        input x, y;
        real x, y;
        real t;
        begin
            t = sub(x, y);
            t = sub(y, t);
            chain_ref = sub(x, t);
        end
    endfunction
"#;

struct NestedCase {
    name: &'static str,
    /// Statements that give `r` its value from `v`, with calls in the arguments of calls.
    nested: &'static str,
    /// The same with every call of an argument assigned to a variable first.
    twin: &'static str,
    /// The value of `r` and its derivative by `v`.
    expected: fn(f64) -> (f64, f64),
}

fn sub(x: f64, y: f64) -> f64 {
    x - y
}

fn wsum(x: f64, y: f64, z: f64) -> f64 {
    x - 2.0 * y + 0.25 * z * x
}

const NESTED_CASES: &[NestedCase] = &[
    NestedCase {
        name: "second",
        nested: "r = sub(v, sub(3.0, v*v));",
        twin: "t1 = sub(3.0, v*v); r = sub(v, t1);",
        expected: |v| (sub(v, sub(3.0, v * v)), 1.0 + 2.0 * v),
    },
    NestedCase {
        name: "both",
        nested: "r = sub(sub(10.0, v), sub(2.0*v, 1.0));",
        twin: "t1 = sub(10.0, v); t2 = sub(2.0*v, 1.0); r = sub(t1, t2);",
        expected: |v| (sub(sub(10.0, v), sub(2.0 * v, 1.0)), -3.0),
    },
    NestedCase {
        name: "deep",
        nested: "r = sub(1.0, sub(2.0, sub(3.0, sub(4.0, v*v))));",
        twin: "t1 = sub(4.0, v*v); t2 = sub(3.0, t1); t3 = sub(2.0, t2); r = sub(1.0, t3);",
        expected: |v| (sub(1.0, sub(2.0, sub(3.0, sub(4.0, v * v)))), 2.0 * v),
    },
    NestedCase {
        name: "three",
        nested: "r = wsum(v, wsum(1.0, v, 2.0), wsum(v, 2.0, wsum(3.0, v, v)));",
        twin: "t1 = wsum(1.0, v, 2.0); t2 = wsum(3.0, v, v); t3 = wsum(v, 2.0, t2);
               r = wsum(v, t1, t3);",
        expected: |v| {
            (
                wsum(v, wsum(1.0, v, 2.0), wsum(v, 2.0, wsum(3.0, v, v))),
                4.0 + 0.875 * v - 0.234375 * v * v,
            )
        },
    },
    NestedCase {
        name: "integer",
        nested: "n1 = isub(7, isub(5, 2)); r = n1*v;",
        twin: "n1 = isub(5, 2); n1 = isub(7, n1); r = n1*v;",
        // 7 - 3*(5 - 3*2)
        expected: |v| (10.0 * v, 10.0),
    },
    NestedCase {
        name: "outputs",
        nested: "r = both(v, both(2.0, v, o2), o1); r = r + o1 + 3.0*o2;",
        twin: "t1 = both(2.0, v, o2); r = both(v, t1, o1); r = r + o1 + 3.0*o2;",
        // the inner call: o2 = 2*v, its value 2 - v; the outer one: o1 = v*(2 - v)
        expected: |v| ((v - (2.0 - v)) + v * (2.0 - v) + 3.0 * (2.0 * v), 10.0 - 2.0 * v),
    },
    NestedCase {
        name: "same_output",
        nested: "r = both(v, both(2.0, v, o1), o1); r = r + o1;",
        twin: "t1 = both(2.0, v, o1); r = both(v, t1, o1); r = r + o1;",
        // the outer call ends last: o1 = v*(2 - v)
        expected: |v| ((v - (2.0 - v)) + v * (2.0 - v), 4.0 - 2.0 * v),
    },
    NestedCase {
        name: "in_a_function",
        nested: "r = chain(v, 2.0);",
        twin: "r = chain_ref(v, 2.0);",
        expected: |v| (sub(v, sub(2.0, sub(v, 2.0))), 2.0),
    },
    // the function in the argument is another one, which calls the first
    NestedCase {
        name: "through_another",
        nested: "r = sub(v, via(2.0*v));",
        twin: "t1 = via(2.0*v); r = sub(v, t1);",
        expected: |v| (sub(v, sub(2.0 * v, 1.0)), -1.0),
    },
    NestedCase {
        name: "condition",
        nested: "r = (sub(v, sub(1.0, v)) > 0) ? sub(v, sub(1.0, 2.0*v)) : sub(2.0, sub(v, 1.0));",
        twin: "t1 = sub(1.0, v); t2 = sub(1.0, 2.0*v); t3 = sub(v, 1.0);
               r = (sub(v, t1) > 0) ? sub(v, t2) : sub(2.0, t3);",
        expected: |v| {
            if sub(v, sub(1.0, v)) > 0.0 {
                (sub(v, sub(1.0, 2.0 * v)), 3.0)
            } else {
                (sub(2.0, sub(v, 1.0)), -1.0)
            }
        },
    },
    NestedCase {
        name: "loop",
        nested: "r = 0; for (n1 = 0; n1 < 3; n1 = n1 + 1) r = sub(r, sub(n1, v));",
        twin: "r = 0; for (n1 = 0; n1 < 3; n1 = n1 + 1) begin t1 = sub(n1, v); r = sub(r, t1); end",
        expected: |v| {
            let mut r = 0.0;
            for n in 0..3 {
                r = sub(r, sub(f64::from(n), v));
            }
            (r, 3.0)
        },
    },
    // what does not depend on the order: the call of another function in an argument, and a
    // call of the same function in the first argument
    NestedCase {
        name: "other_function",
        nested: "r = sub(v, wsum(1.0, 2.0, v));",
        twin: "t1 = wsum(1.0, 2.0, v); r = sub(v, t1);",
        expected: |v| (sub(v, wsum(1.0, 2.0, v)), 0.75),
    },
    NestedCase {
        name: "first",
        nested: "r = sub(sub(v, 1.0), 2.0);",
        twin: "t1 = sub(v, 1.0); r = sub(t1, 2.0);",
        expected: |v| (sub(sub(v, 1.0), 2.0), 1.0),
    },
];

// A call in an argument of a call of the same function: `sub(10, sub(3, 1))` is 8. The
// arguments of the outer call that stand before it keep their values (they had those of
// the inner call: 3 - 2 = 1). Every case is a module and its twin, in which the value of
// every call that stands in an argument is assigned to a variable first: the same current
// and the same derivative, which are those of the definition.
pub fn nested_calls() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    let mut src = String::from("`include \"disciplines.vams\"\n");
    for case in NESTED_CASES {
        for (suffix, body) in [("", case.nested), ("_ref", case.twin)] {
            src += &format!(
                r#"
module fn_nest_{name}{suffix}(a, b);
    inout a, b;
    electrical a, b;
    real v, r, o1, o2, t1, t2, t3;
    integer n1;
{NESTED_FUNCTIONS}
    analog begin
        v = V(a, b);
        o1 = 0.0;
        o2 = 0.0;
        {body}
        I(a, b) <+ r;
    end
endmodule
"#,
                name = case.name,
            );
        }
    }
    let root_file: Utf8PathBuf =
        Utf8PathBuf::try_from(std::env::temp_dir())?.join("openvaf_functions_nested_calls.va");
    std::fs::write(&root_file, src)?;

    let mut failed = Vec::new();
    // with and without -s
    for compact in [true, false] {
        let libs = compile_and_load_modules(&root_file, compact);
        assert_eq!(libs.len(), 2 * NESTED_CASES.len());
        for case in NESTED_CASES {
            let nested = module(libs, &format!("fn_nest_{}", case.name));
            let twin = module(libs, &format!("fn_nest_{}_ref", case.name));
            for v in [-1.5, -0.25, 0.0, 0.3, 0.75, 2.0] {
                let (i, g) = current(nested, v)?;
                let (i_ref, g_ref) = current(twin, v)?;
                let (expected, slope) = (case.expected)(v);
                let what = format!("{}, compact = {compact}, V = {v}", case.name);
                if !close(i_ref, expected, 1e-12) || !close(g_ref, slope, 1e-9) {
                    failed.push(format!("{what}: the twin gives {i_ref} ({g_ref}), the definition {expected} ({slope})"));
                }
                if !close(i, expected, 1e-12) || !close(g, slope, 1e-9) {
                    failed.push(format!(
                        "{what}: {i} ({g}), the definition gives {expected} ({slope})"
                    ));
                }
                if !close(i, i_ref, 1e-12) || !close(g, g_ref, 1e-9) {
                    failed.push(format!("{what}: {i} ({g}), the twin gives {i_ref} ({g_ref})"));
                }
            }
        }
    }
    assert!(failed.is_empty(), "{} checks failed:\n{}", failed.len(), failed.join("\n"));
    Ok(())
}

// A function with a string as its value, as an input, as an output and as an inout
// argument. "This internal variable is initialized to zero (0) if the inherited type is
// numerical, or the empty string ("") if a string" (4.7.2.1), and so is an output argument
// (4.7.2.3): a function that does not assign its value gives "", and an output argument
// that is not assigned empties the variable of the call. An inout argument that is not
// assigned leaves it (4.7.2.4). The twin has the statements of the functions in place.
pub fn strings() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    const SRC: &str = r#"`include "disciplines.vams"
module fn_str(a, b);
    inout a, b;
    electrical a, b;
    parameter integer k = 0;
    string s, t, u;
    real g;
    integer n;
    analog function string pick;
        input k;
        integer k;
        begin
            pick = "lo";
            if (k > 0)
                pick = "hi";
        end
    endfunction
    analog function string unset;
        input k;
        integer k;
        integer j;
        j = k;
    endfunction
    analog function real weight;
        input name;
        string name;
        begin
            weight = 1.0;
            if (name == "hi")
                weight = 2.0;
            if (name == "")
                weight = 4.0;
        end
    endfunction
    analog function integer label;
        input k;
        output name;
        integer k;
        string name;
        begin
            label = k;
            if (k > 1)
                name = "top";
        end
    endfunction
    analog function integer raise;
        input k;
        inout name;
        integer k;
        string name;
        begin
            raise = 0;
            if (k > 1) begin
                name = "hi";
                raise = 1;
            end
        end
    endfunction
    analog begin
        s = pick(k);
        g = weight(s);
        g = g + 8.0*weight(unset(k));
        t = "old";
        n = label(k, t);
        g = g + 16.0*((t == "") ? 1.0 : 0.0) + 64.0*((t == "top") ? 1.0 : 0.0);
        u = "lo";
        n = n + raise(k, u);
        g = g + 128.0*weight(u) + 1024.0*n;
        g = g + 4096.0*weight(pick(k - 1));
        I(a, b) <+ 1m*g*V(a, b);
    end
endmodule

module fn_str_ref(a, b);
    inout a, b;
    electrical a, b;
    parameter integer k = 0;
    string s, t, u;
    real g, w;
    integer n;
    analog begin
        s = "lo";
        if (k > 0)
            s = "hi";
        g = 1.0;
        if (s == "hi")
            g = 2.0;
        g = g + 8.0*4.0;
        t = "";
        n = k;
        if (k > 1)
            t = "top";
        g = g + 16.0*((t == "") ? 1.0 : 0.0) + 64.0*((t == "top") ? 1.0 : 0.0);
        u = "lo";
        if (k > 1) begin
            u = "hi";
            n = n + 1;
        end
        w = 1.0;
        if (u == "hi")
            w = 2.0;
        g = g + 128.0*w + 1024.0*n;
        s = "lo";
        if (k - 1 > 0)
            s = "hi";
        w = 1.0;
        if (s == "hi")
            w = 2.0;
        g = g + 4096.0*w;
        I(a, b) <+ 1m*g*V(a, b);
    end
endmodule
"#;
    let root_file: Utf8PathBuf =
        Utf8PathBuf::try_from(std::env::temp_dir())?.join("openvaf_functions_strings.va");
    std::fs::write(&root_file, SRC)?;

    // k, and what the definitions give for g:
    //   0: "lo" 1, unset 32, t emptied 16, u kept 128, n = 0, pick(-1) "lo" 4096
    //   1: "hi" 2, unset 32, t emptied 16, u kept 128, n = 1 1024, pick(0) "lo" 4096
    //   2: "hi" 2, unset 32, t "top" 64, u "hi" 256, n = 3 3072, pick(1) "hi" 8192
    let expected = [(0, 4273.0), (1, 5298.0), (2, 11618.0)];
    // with and without -s
    for compact in [true, false] {
        let libs = compile_and_load_modules(&root_file, compact);
        assert_eq!(libs.len(), 2);
        let (module, twin) = (module(libs, "fn_str"), module(libs, "fn_str_ref"));
        for (k, g) in expected {
            for v in [-0.5, 0.25, 2.0] {
                let (i, slope) = current_with(module, &[("k", k)], v)?;
                let (i_ref, slope_ref) = current_with(twin, &[("k", k)], v)?;
                let what = format!("compact = {compact}, k = {k}, V = {v}");
                assert!(
                    close(i_ref, 1e-3 * g * v, 1e-12) && close(slope_ref, 1e-3 * g, 1e-12),
                    "{what}: the twin gives {i_ref} ({slope_ref}), the definition g = {g}"
                );
                assert!(
                    close(i, 1e-3 * g * v, 1e-12) && close(slope, 1e-3 * g, 1e-12),
                    "{what}: {i} ({slope}), the definition gives g = {g}"
                );
            }
        }
    }
    Ok(())
}
