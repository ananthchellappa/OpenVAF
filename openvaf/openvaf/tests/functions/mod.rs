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
//!
//! An argument can be an array (4.7.1, example 3): the call gives it an array variable, an
//! array parameter or an assignment pattern of its size ([`array_arguments`]).
//!
//! "The argument expressions are assigned to the declared inputs, outputs, and inouts in the
//! order of their declaration." (4.7.3), and "Implicit conversion takes place when a real
//! number is assigned to an integer." (4.2.1.1): a real value for an integer input is
//! rounded, as it is where it is assigned to an integer variable
//! ([`argument_conversion`]).

use std::panic::{catch_unwind, AssertUnwindSafe};

use camino::Utf8PathBuf;
use mini_harness::Result;

use crate::load::{osdi_str, EvalFlags, OsdiDescriptor};
use crate::{compile_and_load_modules, compiles};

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

// Arguments that are arrays (4.7.1): "inout [0:1]a; input [0:1]b; real a[0:1], b[0:1];",
// called as `arrayadd(x,'{y,z})` (4.7.3), after which "the vector variable x" has the
// values "x[0] = 8 and x[1] = 16". Inside the function the argument is an array variable of
// the function; the call copies the values of its array in and, for an `output` or `inout`
// argument, out ("copy in" and "copy out", 4.7.2.4).
//
// One module with every form: the example of the standard, input arrays with the range in
// the declaration only (one descending), an array variable, an array parameter and
// assignment patterns (with a conversion, with a replication, with a call of the same
// function as a value) as what the call gives, an output array into an array, into a
// pattern of variables and into a pattern with an element that an index selects, integer
// and string elements, an inout array that the function leaves as it is, an argument that
// is given on to another function and assigned as a whole. The twin has single variables
// and single arguments.
pub fn array_arguments() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    const SRC: &str = r#"`include "disciplines.vams"
module fn_arr(a, b);
    inout a, b;
    electrical a, b;
    parameter real c[0:2] = '{1.0, -2.0, 0.5};
    parameter integer k = 1;
    real x[0:1], u[0:2], w[1:3], q[0:2];
    integer m[0:3];
    string names[0:1];
    real v, y, z, r, dummy, p0, p1, p2;
    integer n;

    analog function real arrayadd;
        inout [0:1]a;
        input [0:1]b;
        real a[0:1], b[0:1];
        integer i;
        begin
            for(i = 0; i < 2; i = i + 1) begin
                a[i] = a[i] + b[i];
            end
        end
    endfunction

    analog function real dot;
        input x, y;
        real x[3:1], y[1:3];
        integer i;
        begin
            dot = 0;
            for (i = 1; i <= 3; i = i + 1)
                dot = dot + x[i]*y[i]*i;
        end
    endfunction

    analog function integer spread;
        input x;
        output parts;
        real x;
        real parts[0:2];
        begin
            parts[0] = x;
            parts[2] = x*x;
            spread = 3;
        end
    endfunction

    analog function integer isum;
        input a;
        integer a[0:3];
        isum = a[0] + 2*a[1] + 4*a[2] + 8*a[3];
    endfunction

    analog function integer find;
        input names, key;
        string names[0:1];
        string key;
        begin
            find = -1;
            if (names[0] == key)
                find = 0;
            if (names[1] == key)
                find = 1;
        end
    endfunction

    analog function real maybe;
        input k;
        inout a;
        integer k;
        real a[0:2];
        begin
            maybe = a[0] + a[1] + a[2];
            if (k > 1)
                a[1] = 10*a[1];
        end
    endfunction

    analog function real norm;
        input a;
        output twice;
        real a[0:2], twice[0:2];
        real t[1:3];
        begin
            t = a;
            twice = '{2*a[0], 2*a[1], 2*a[2]};
            norm = dot(a, t);
        end
    endfunction

    analog begin
        v = V(a, b);
        x[0] = 5; x[1] = 10;
        y = 3; z = 6;
        dummy = arrayadd(x,'{y,z});
        r = x[0] + 2*x[1] + dummy;

        u = '{v, 2.0, 3.0};
        w = '{1.0, v, v*v};
        r = r + dot(u, w);
        r = r + dot('{v, 2, 3.5}, w);
        r = r + dot(c, u);
        r = r + dot('{3{v}}, c);
        r = r + dot('{dot(u, w), 1.0, 2.0}, w);

        q = '{9.0, 9.0, 9.0};
        n = spread(v, q);
        r = r + n + q[0] + 10*q[1] + 100*q[2];
        p0 = 9.0; p1 = 9.0; p2 = 9.0;
        n = spread(2*v, '{p0, p1, p2});
        r = r + p0 + 10*p1 + 100*p2;
        q = '{9.0, 9.0, 9.0};
        p1 = 9.0;
        n = spread(v, '{q[k], p1, q[0]});
        r = r + q[0] + 10*q[1] + 100*q[2] + 1000*p1;

        r = r + isum('{1.4, 2.5, -2.5, k});
        m = '{1, 2, 3, 4};
        r = r + isum(m);

        names = '{"lo", "hi"};
        r = r + 1000*find(names, "hi") + 100*find('{"a", "b"}, "a") + 10*find(names, "none");

        u = '{v, 2.0, 3.0};
        r = r + maybe(k, u);
        r = r + u[1];

        r = r + norm(u, q);
        r = r + q[0] + q[1] + q[2];
        I(a, b) <+ 1m*r;
    end
endmodule

module fn_arr_ref(a, b);
    inout a, b;
    electrical a, b;
    parameter real c0 = 1.0;
    parameter real c1 = -2.0;
    parameter real c2 = 0.5;
    parameter integer k = 1;
    real x0, x1, u0, u1, u2, w1, w2, w3, q0, q1, q2, d;
    real v, y, z, r, dummy, p0, p1, p2;
    integer n;

    analog function real dot;
        input x3, x2, x1, y1, y2, y3;
        real x3, x2, x1, y1, y2, y3;
        dot = x1*y1*1 + x2*y2*2 + x3*y3*3;
    endfunction

    analog function integer isum;
        input a0, a1, a2, a3;
        integer a0, a1, a2, a3;
        isum = a0 + 2*a1 + 4*a2 + 8*a3;
    endfunction

    analog begin
        v = V(a, b);
        x0 = 5; x1 = 10;
        y = 3; z = 6;
        x0 = x0 + y;
        x1 = x1 + z;
        dummy = 0;
        r = x0 + 2*x1 + dummy;

        u0 = v; u1 = 2.0; u2 = 3.0;
        w1 = 1.0; w2 = v; w3 = v*v;
        r = r + dot(u0, u1, u2, w1, w2, w3);
        r = r + dot(v, 2, 3.5, w1, w2, w3);
        r = r + dot(c0, c1, c2, u0, u1, u2);
        r = r + dot(v, v, v, c0, c1, c2);
        d = dot(u0, u1, u2, w1, w2, w3);
        r = r + dot(d, 1.0, 2.0, w1, w2, w3);

        q0 = v; q1 = 0; q2 = v*v;
        n = 3;
        r = r + n + q0 + 10*q1 + 100*q2;
        p0 = 2*v; p1 = 0; p2 = (2*v)*(2*v);
        r = r + p0 + 10*p1 + 100*p2;
        q0 = 9.0; q1 = 9.0; q2 = 9.0;
        if (k == 1)
            q1 = v;
        else
            q2 = v;
        p1 = 0;
        q0 = v*v;
        r = r + q0 + 10*q1 + 100*q2 + 1000*p1;

        r = r + isum(1, 3, -3, k);
        r = r + isum(1, 2, 3, 4);

        r = r + 1000*1 + 100*0 + 10*(-1);

        u0 = v; u1 = 2.0; u2 = 3.0;
        r = r + (u0 + u1 + u2);
        if (k > 1)
            u1 = 10*u1;
        r = r + u1;

        r = r + dot(u0, u1, u2, u0, u1, u2);
        q0 = 2*u0; q1 = 2*u1; q2 = 2*u2;
        r = r + q0 + q1 + q2;
        I(a, b) <+ 1m*r;
    end
endmodule
"#;
    let root_file: Utf8PathBuf =
        Utf8PathBuf::try_from(std::env::temp_dir())?.join("openvaf_functions_array_arguments.va");
    std::fs::write(&root_file, SRC)?;

    // what the definitions give for r, statement by statement
    let expected = |v: f64, k: i32| {
        let u1 = if k > 1 { 20.0 } else { 2.0 };
        let d = 3.0 + 4.0 * v + 3.0 * v * v * v;
        let k = f64::from(k);
        // the example of the standard: x = {8, 16}
        8.0 + 2.0 * 16.0
            // dot(X, Y) = X3*Y1 + 2*X2*Y2 + 3*X1*Y3 for the values in the order of the call
            + d
            + (3.5 + 4.0 * v + 3.0 * v * v * v)
            + (0.5 * v + 1.0)
            + (-1.5 * v)
            + (2.0 + 2.0 * v + 3.0 * d * v * v)
            // spread: {x, 0, x*x}
            + (3.0 + v + 100.0 * v * v)
            + (2.0 * v + 400.0 * v * v)
            + if k == 1.0 { v * v + 10.0 * v + 900.0 } else { v * v + 90.0 + 100.0 * v }
            // isum: 1.4, 2.5, -2.5 become 1, 3, -3
            + (-5.0 + 8.0 * k)
            + 49.0
            // find: 1, 0, -1
            + 990.0
            // maybe, and what it leaves in u[1]
            + (v + 5.0)
            + u1
            // norm = 4*a0*a2 + 2*a1*a1 with a = {v, u1, 3}, and twice
            + (12.0 * v + 2.0 * u1 * u1)
            + (2.0 * v + 2.0 * u1 + 6.0)
    };

    // with and without -s
    for compact in [true, false] {
        let libs = compile_and_load_modules(&root_file, compact);
        assert_eq!(libs.len(), 2);
        let (module, twin) = (module(libs, "fn_arr"), module(libs, "fn_arr_ref"));
        for k in [1, 2] {
            for v in [-1.5, -0.25, 0.3, 2.0] {
                let (i, slope) = current_with(module, &[("k", k)], v)?;
                let (i_ref, slope_ref) = current_with(twin, &[("k", k)], v)?;
                let r = expected(v, k);
                let h = 1e-6;
                let dr = (expected(v + h, k) - expected(v - h, k)) / (2.0 * h);
                let what = format!("compact = {compact}, k = {k}, V = {v}");
                assert!(
                    close(i_ref, 1e-3 * r, 1e-12) && close(slope_ref, 1e-3 * dr, 1e-6),
                    "{what}: the twin gives {i_ref} ({slope_ref}), the definition {} ({})",
                    1e-3 * r,
                    1e-3 * dr
                );
                assert!(
                    close(i, 1e-3 * r, 1e-12) && close(slope, 1e-3 * dr, 1e-6),
                    "{what}: {i} ({slope}), the definition gives {} ({})",
                    1e-3 * r,
                    1e-3 * dr
                );
                assert!(
                    close(i, i_ref, 1e-12) && close(slope, slope_ref, 1e-12),
                    "{what}: {i} ({slope}), the twin gives {i_ref} ({slope_ref})"
                );
            }
        }
    }
    Ok(())
}

/// `fa(a, b)` with the statements that give `y` its value: 1 mS times `y` from a to b
fn conversion_src(stmts: &str) -> String {
    format!(
        r#"`include "disciplines.vams"
module fa(a, b);
    inout a, b;
    electrical a, b;
    parameter real r = 2.5;
    parameter integer n = 3;
    (* desc = "y" *) real y;
    integer k0;
    real x0;
    analog function real twice;
        input k;
        integer k;
        twice = 2.0 * k;
    endfunction
    analog function integer mix;
        input i, x, j;
        integer i, j;
        real x;
        mix = 100 * i + 10 * j + x;
    endfunction
    analog function real geom;
        input l;
        output area;
        real l, area;
        begin
            area = l * l;
            geom = 2 * l;
        end
    endfunction
    analog function real count;
        input l;
        inout c;
        real l;
        integer c;
        begin
            c = c + 1;
            count = l;
        end
    endfunction
    analog begin
        k0 = 7;
        x0 = 0.0;
        {stmts}
        I(a, b) <+ 1m * y * V(a, b);
    end
endmodule
"#
    )
}

/// A real value for an integer input of an analog function is rounded: "If the fractional
/// part of the real number is exactly 0.5, it shall be rounded away from zero." (4.2.1.1)
///
/// Before, it was an error (`type mismatch: expected integer value but found real value`).
pub fn argument_conversion() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    // A value that an integer holds, `None` otherwise: what such a real becomes is not
    // defined by the standard (see `Verilog-A.md`, "Integer arithmetic at the edges").
    let int = |x: f64| (x.round().abs() <= 2147483647.0).then(|| x.round());
    // `twice` of a real, and what the function `mix` returns for three equal values
    let twice = move |x: f64| int(x).map(|k| 2.0 * k);
    let mix = move |x: f64| int(x).filter(|k| k.abs() < 1e6).map(|k| (110.0 * k + x).round());
    // the values of r that are tried, with n and the voltage of a
    let sets: [(f64, i32, f64); 12] = [
        (2.5, 3, 0.75),
        (-2.5, 5, 0.5),
        (2.4, 4, 0.49),
        (0.5, 3, -0.5),
        (-0.5, 7, 1.5),
        (0.49999, 2, 123456.7),
        (1e6 + 0.5, 3, -0.49),
        (2147483646.6, 1, 2.5),
        (-2147483647.4, 9, -2.5),
        (3.0, 6, 1e-9),
        (1e-300, -3, -1e-9),
        (-7.5, -8, 0.0),
    ];
    type Value = Box<dyn Fn(f64, i32, f64) -> Option<f64>>;
    // the statements and the value of y
    let cases: Vec<(&str, Value)> = vec![
        // a parameter, literals, a voltage and expressions of them
        ("y = twice(r);", Box::new(move |r, _, _| twice(r))),
        ("y = twice(3.5) + twice(-2.5) + twice(2) + twice(0.4);", Box::new(|_, _, _| Some(6.0))),
        ("y = twice(V(a, b));", Box::new(move |_, _, v| twice(v))),
        ("y = twice(r * V(a, b));", Box::new(move |r, _, v| twice(r * v))),
        // an integer division is one, and a real one is rounded
        (
            "y = twice(n / 2) + twice(n / 2.0);",
            Box::new(move |_, n, _| Some(f64::from(2 * (n / 2)) + twice(f64::from(n) / 2.0)?)),
        ),
        ("y = twice(k0 / 2.0);", Box::new(|_, _, _| Some(8.0))),
        (
            "y = twice(r > 2 ? r : n);",
            Box::new(move |r, n, _| twice(if r > 2.0 { r } else { f64::from(n) })),
        ),
        // two integer arguments and a real one between them
        ("y = mix(r, r, r);", Box::new(move |r, _, _| mix(r))),
        ("y = mix(V(a, b), V(a, b), V(a, b));", Box::new(move |_, _, v| mix(v))),
        // the value of a call for an argument
        (
            "y = twice(twice(0.6)) + twice(twice(r) / 4);",
            Box::new(move |r, _, _| Some(4.0 + twice(twice(r)? / 4.0)?)),
        ),
        // through a variable: the same rounding
        ("k0 = r; y = twice(r) - 2.0 * k0;", Box::new(move |r, _, _| twice(r).map(|_| 0.0))),
        // as before: an integer, a condition, the value of an integer function
        (
            "y = twice(n) + twice(V(a, b) > 0.5);",
            Box::new(|_, n, v| Some(f64::from(2 * n) + if v > 0.5 { 2.0 } else { 0.0 })),
        ),
        ("y = twice(mix(1, 0.4, 2));", Box::new(|_, _, _| Some(240.0))),
        ("y = geom(r, x0) + x0;", Box::new(|r, _, _| Some(2.0 * r + r * r))),
        ("y = count(r, k0) + k0;", Box::new(|r, _, _| Some(r + 8.0))),
    ];
    // what is no number, and a variable of another type for an output or an inout argument
    // ("the second two arguments must be real identifiers because they match up with the
    // function outputs", 4.7.3)
    let wrong =
        ["y = twice(\"abc\");", "y = geom(r, k0);", "y = count(r, x0);", "y = geom(r, 2.0);"];

    let mut differences: Vec<String> = Vec::new();
    for compact in [true, false] {
        for (k, (stmts, value)) in cases.iter().enumerate() {
            let root_file = Utf8PathBuf::try_from(std::env::temp_dir())?
                .join(format!("openvaf_functions_argument_conversion_{compact}_{k}.va"));
            std::fs::write(&root_file, conversion_src(stmts))?;
            let compiled =
                catch_unwind(AssertUnwindSafe(|| compile_and_load_modules(&root_file, compact)));
            let Ok(libs) = compiled else {
                differences.push(format!("compact={compact} {stmts}: does not compile"));
                continue;
            };
            let desc = module(libs, "fa");
            let mut compared = 0;
            for &(r, n, v) in &sets {
                let Some(y_exp) = value(r, n, v) else { continue };
                compared += 1;
                let model = desc.new_model();
                model.set_real_param(desc.param_id("r"), r);
                model.set_int_param(desc.param_id("n"), n);
                model.process_params()?;
                let mut instance = model.new_instance();
                let mut sim = instance.mock_simulation(&model, desc.num_terminals, 300.0)?;
                sim.set_voltage("a", v);
                sim.set_voltage("b", 0.0);
                instance.eval(&model, &mut sim, EvalFlags::ANALYSIS_DC | EvalFlags::CALC_OP);
                instance.load_dae(&model, &mut sim);
                let y = instance.real_opvar(&model, desc.opvar_id("y"));
                let i = sim.read_residual("a").0;
                // what is rounded has no slope: the conductance is 1 mS times y
                let slope = sim.read_jacobian_entry("a", "a").map_or(0.0, |entry| entry.0);
                let what = format!("compact={compact} {stmts} r={r:e} n={n} v={v:e}");
                if y != y_exp {
                    differences.push(format!("{what}: y is {y:e}, expected {y_exp:e}"));
                } else if !close(i, 1e-3 * y_exp * v, 1e-12) {
                    differences.push(format!("{what}: {i:e} A, expected {:e} A", 1e-3 * y_exp * v));
                } else if !close(slope, 1e-3 * y_exp, 1e-12) {
                    differences.push(format!(
                        "{what}: the slope is {slope:e} S, expected {:e} S",
                        1e-3 * y_exp
                    ));
                }
            }
            assert!(compared >= 8, "{stmts}: {compared} sets compared");
        }
        for (k, stmts) in wrong.iter().enumerate() {
            let root_file = Utf8PathBuf::try_from(std::env::temp_dir())?
                .join(format!("openvaf_functions_argument_conversion_errors_{compact}_{k}.va"));
            std::fs::write(&root_file, conversion_src(stmts))?;
            if compiles(&root_file, compact) {
                differences.push(format!("compact={compact} {stmts}: compiles"));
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
