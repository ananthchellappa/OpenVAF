//! A real that does not fit in an integer.
//!
//! "Real numbers are converted to integers by rounding the real number to the nearest
//! integer, rather than by truncating it. Implicit conversion takes place when a real number
//! is assigned to an integer. If the fractional part of the real number is exactly 0.5, it
//! shall be rounded away from zero." (Verilog-AMS 2023, 4.2.1.1) An integer holds the values
//! from -2147483648 to 2147483647 (3.2); the standard has no sentence for a real beyond them.
//!
//! Here such a real is the nearest value that an integer holds, the largest one or the
//! smallest one, and a NaN is 0: for a constant, for a value that depends on a parameter and
//! for a value of the evaluation ([`out_of_range`]). Before, the compiler did that with a
//! constant, and a module gave what was left of the 64 bit result of the C library: `k =
//! 3.0e9;` was 2147483647, the same real in a parameter -1294967296, and -1e30 was 0.
//!
//! A real that fits is converted as before ([`every_real`]).

use std::fmt::Write;

use camino::Utf8PathBuf;
use mini_harness::Result;

use crate::compile_and_load_modules;
use crate::load::{record_log, take_log, EvalFlags};
use crate::networks::Rng;

/// The value of a real that is assigned to an integer
fn rounded(x: f64) -> i32 {
    // rounds half away from zero, and `as` stops at the largest and at the smallest
    // integer and makes 0 of a NaN
    x.round() as i32
}

/// The value of `$rtoi`
fn cut(x: f64) -> i32 {
    x.trunc() as i32
}

const REALS: [f64; 26] = [
    3.0e9,
    -3.0e9,
    2147483647.4,
    2147483647.5,
    2147483648.0,
    -2147483648.4,
    -2147483648.5,
    -2147483649.0,
    4294967299.0,
    -4294967293.0,
    1.0e10,
    1.0e30,
    -1.0e30,
    1.0e300,
    f64::INFINITY,
    f64::NEG_INFINITY,
    f64::NAN,
    // these fit
    2.5,
    -2.5,
    0.49999999999999994,
    -0.49999999999999994,
    2147483646.5,
    -2147483647.5,
    1000000000.5,
    2147483647.0,
    -2147483648.0,
];

/// `x` as an expression: `one` is an expression with the value 1, and `zero` has two of
/// them with the value 0 (the quotient of one expression by itself is 1 for the compiler)
fn expression(x: f64, one: &str, zero: [&str; 2]) -> String {
    let [zero, other] = zero;
    if x.is_nan() {
        format!("({zero} / {other})")
    } else if x.is_infinite() {
        format!("({}{one} / {zero})", if x < 0.0 { "-" } else { "" })
    } else {
        format!("({x:?} * {one})")
    }
}

/// A module that prints the integer of each of `REALS`, as it is assigned, as `$rtoi` has
/// it and as the argument of a function: one line each for constants (`c`), for values
/// that depend on a parameter (`p`) and for values of the evaluation (`v`). Two more lines
/// have the default values of integer parameters: two constants, and six that depend on
/// another parameter.
fn source() -> String {
    let mut text = String::from(
        r#"`include "disciplines.vams"
module fit(a, b);
    inout a, b;
    electrical a, b;
    parameter real one = 1.0;
    parameter real zero = 0.0;
    parameter real none = 0.0;
    parameter integer pbig = 3.0e9;
    parameter integer psmall = -1.0e30;
    parameter real far = 3.0e9;
    parameter integer dbig = far;
    parameter integer dsmall = -far;
    parameter integer dhalf = 2147483647.5 * one;
    parameter integer dinf = one / zero;
    parameter integer dnan = zero / none;
    parameter integer dfits = 2.5 * one;
    real y;
"#,
    );
    for form in ["c", "p", "v"] {
        for k in 0..REALS.len() {
            writeln!(text, "    integer {form}{k};").unwrap();
        }
    }
    text.push_str(
        "    analog function integer same;\n        input n;\n        integer n;\n        same = n;\n    \
         endfunction\n    analog begin\n        y = V(a, b);\n",
    );
    let forms = [
        ("c", "1.0", ["0.0", "0.0"]),
        ("p", "one", ["zero", "none"]),
        ("v", "y", ["(y - y)", "(y - one)"]),
    ];
    for (form, one, zero) in forms {
        for (k, x) in REALS.iter().enumerate() {
            writeln!(text, "        {form}{k} = {};", expression(*x, one, zero)).unwrap();
        }
        let format = vec!["%d"; REALS.len()].join(" ");
        let list = |call: &dyn Fn(usize) -> String| {
            (0..REALS.len()).map(call).collect::<Vec<_>>().join(", ")
        };
        let assigned = list(&|k| format!("{form}{k}"));
        let rtoi = list(&|k| format!("$rtoi({})", expression(REALS[k], one, zero)));
        let argument = list(&|k| format!("same({})", expression(REALS[k], one, zero)));
        writeln!(text, "        $strobe(\"{form} assigned: {format}\", {assigned});").unwrap();
        writeln!(text, "        $strobe(\"{form} rtoi: {format}\", {rtoi});").unwrap();
        writeln!(text, "        $strobe(\"{form} argument: {format}\", {argument});").unwrap();
    }
    text.push_str(
        "        $strobe(\"parameters: %d %d\", pbig, psmall);\n        \
         $strobe(\"defaults: %d %d %d %d %d %d\", dbig, dsmall, dhalf, dinf, dnan, dfits);\n        \
         I(a, b) <+ V(a, b);\n    end\nendmodule\n",
    );
    text
}

/// A real that does not fit is the largest or the smallest integer, and a NaN is 0
pub fn out_of_range() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    let root_file =
        Utf8PathBuf::try_from(std::env::temp_dir())?.join("openvaf_conversions_out_of_range.va");
    std::fs::write(&root_file, source())?;
    let line = |values: &dyn Fn(f64) -> i32| {
        REALS.iter().map(|x| values(*x).to_string()).collect::<Vec<_>>().join(" ")
    };
    let mut expected = vec![
        "parameters: 2147483647 -2147483648\n".to_owned(),
        // the default values that depend on another parameter: the set-up works them out
        "defaults: 2147483647 -2147483648 2147483647 2147483647 0 3\n".to_owned(),
    ];
    for form in ["c", "p", "v"] {
        expected.push(format!("{form} assigned: {}\n", line(&rounded)));
        expected.push(format!("{form} rtoi: {}\n", line(&cut)));
        expected.push(format!("{form} argument: {}\n", line(&rounded)));
    }

    let mut wrong = Vec::new();
    for compact in [true, false] {
        let libs = compile_and_load_modules(&root_file, compact);
        let desc = &libs[0];
        record_log();
        let model = desc.new_model();
        model.process_params()?;
        let mut instance = model.new_instance();
        let mut sim = instance.mock_simulation(&model, desc.num_terminals, 300.0)?;
        sim.set_voltage("a", 1.0);
        sim.set_voltage("b", 0.0);
        let ret = instance.eval(&model, &mut sim, EvalFlags::ANALYSIS_DC);
        assert!(ret.is_empty(), "compact={compact}: eval returned {ret:?}");
        let log = take_log();
        assert_eq!(log.len(), expected.len(), "compact={compact}: {log:#?}");
        for line in &expected {
            let (head, values) = line.trim_end().split_once(": ").unwrap();
            let found = log.iter().find_map(|logged| logged.msg.trim_end().strip_prefix(head));
            let found = found.unwrap_or_else(|| panic!("compact={compact}: no line {head}"));
            let found: Vec<&str> = found.trim_start_matches(": ").split(' ').collect();
            for (k, value) in values.split(' ').enumerate() {
                if found.get(k) != Some(&value) {
                    // the lines of the parameters have their own values
                    let of = if head.contains(' ') {
                        format!("{:?}", REALS[k])
                    } else {
                        format!("value {k}")
                    };
                    wrong.push(format!(
                        "compact={compact} {head}: {of} is {}, expected {value}",
                        found.get(k).unwrap_or(&"nothing")
                    ));
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{} differences:\n{}", wrong.len(), wrong.join("\n"));
    Ok(())
}

/// The integer of a voltage and its `$rtoi`, for 40000 reals: around every edge, at the
/// halves, and with every pattern of 64 bits (infinities, NaNs, the smallest and the largest
/// reals). `CONVERSION_REALS=n` in the environment takes n reals.
pub fn every_real() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    const SRC: &str = r#"`include "disciplines.vams"
module conv(a, b, c);
    inout a, b, c;
    electrical a, b, c;
    integer k;
    analog begin
        k = V(a);
        I(b) <+ k;
        I(c) <+ $rtoi(V(a));
    end
endmodule
"#;
    let root_file =
        Utf8PathBuf::try_from(std::env::temp_dir())?.join("openvaf_conversions_every_real.va");
    std::fs::write(&root_file, SRC)?;
    let count =
        std::env::var("CONVERSION_REALS").ok().and_then(|it| it.parse().ok()).unwrap_or(40000);

    let mut rng = Rng::new(7);
    let mut reals = Vec::with_capacity(count);
    const EDGES: [f64; 8] =
        [0.0, 1.0, 2147483647.0, 2147483648.0, -2147483648.0, -2147483649.0, 4294967296.0, 1e15];
    for k in 0..count {
        let bits = rng.next();
        let fraction = (bits >> 11) as f64 / (1u64 << 53) as f64;
        reals.push(match k % 5 {
            // any pattern of 64 bits
            0 => f64::from_bits(bits),
            // a real in the range of an integer and a little beyond it
            1 => (fraction - 0.5) * 4.4e9,
            // a half, and the reals next to it
            2 => {
                let half = ((fraction - 0.5) * 4.4e9).trunc() + 0.5;
                [half, f64::from_bits(half.to_bits() + 1), f64::from_bits(half.to_bits() - 1)]
                    [rng.below(3)]
            }
            // around an edge, by steps of a quarter and by single bits
            3 => EDGES[rng.below(EDGES.len())] + (rng.below(17) as f64 - 8.0) * 0.25,
            _ => {
                let edge = EDGES[rng.below(EDGES.len())];
                let bits = edge.to_bits() as i64 + rng.below(9) as i64 - 4;
                f64::from_bits(bits.max(0) as u64) * if rng.chance(2) { -1.0 } else { 1.0 }
            }
        });
    }

    let mut wrong = Vec::new();
    for compact in [true, false] {
        let libs = compile_and_load_modules(&root_file, compact);
        let desc = &libs[0];
        let model = desc.new_model();
        model.process_params()?;
        let mut instance = model.new_instance();
        let mut sim = instance.mock_simulation(&model, desc.num_terminals, 300.0)?;
        sim.set_voltage("b", 0.0);
        sim.set_voltage("c", 0.0);
        for x in &reals {
            sim.clear();
            sim.set_voltage("a", *x);
            instance.eval(&model, &mut sim, EvalFlags::ANALYSIS_DC);
            instance.load_dae(&model, &mut sim);
            let found = (sim.read_residual("b").0, sim.read_residual("c").0);
            let expected = (rounded(*x) as f64, cut(*x) as f64);
            if found != expected && wrong.len() < 40 {
                wrong.push(format!(
                    "compact={compact}: {x:?} ({:#018x}) is {found:?}, expected {expected:?}",
                    x.to_bits()
                ));
            }
        }
    }
    assert!(wrong.is_empty(), "the first {} differences:\n{}", wrong.len(), wrong.join("\n"));
    Ok(())
}
