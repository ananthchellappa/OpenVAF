//! The flow into a bit of a bus port: `I(<t[1]>)`.
//!
//! "port_probe_function_call ::= nature_access_function ( < analog_port_reference > )" with
//! "analog_port_reference ::= port_identifier | port_identifier [ constant_expression ] |
//! hierarchical_port_identifier | hierarchical_port_identifier [ constant_expression ]"
//! (Verilog-AMS 2023, Syntax 5-3).
//!
//! Each case of the flow into a port (`into_a_port`) that declares no branch for a port is
//! written with one bus port `t` in the place of the terminals: `t[0]` for `a`, `t[1]` for
//! `b` and `t[2]` for `c`. Beside them are cases of their own for the index (a constant
//! expression, a macro, a genvar of a loop) and for the range of the bus (one that falls,
//! one that starts below zero), each with the same statements for the terminals a, b and c.
//! The module with the bus is in the circuit of `into_a_port`, with its checks: the flow
//! into each bit that is read against what the conductance in front of that terminal
//! delivers, at the operating point and for small signals. And it is compared with the
//! module that has the three terminals: the unknowns by name, their values at the operating
//! point, every entry of the matrix there and the variables ia, ib and ic.

use mini_harness::Result;

use super::{flows_in_the_circuit, InCircuit, Point, CASES};

/// A case of its own: `pf` with the bus port `bus` of this range, and the same with the
/// terminals a, b and c
struct BusCase {
    what: &'static str,
    bus: &'static str,
    range: &'static str,
    decls: &'static str,
    stmts: &'static str,
    /// the statements with the terminals a, b and c in the place of the bits
    scalar_decls: &'static str,
    scalar_stmts: &'static str,
    reads: &'static [&'static str],
    unknowns: &'static [&'static str],
}

const ALL: &[&str] = &["a", "b", "c", "flow(<a>)", "flow(<b>)", "flow(<c>)"];

const BUS_CASES: &[BusCase] = &[
    BusCase {
        what: "the index is a constant expression, a macro, and has blanks and a comment",
        bus: "t",
        range: "[0:2]",
        decls: "",
        stmts: "I(t[0], t[1]) <+ V(t[0], t[1]) / 2.0; I(t[1], t[2]) <+ V(t[1], t[2]) / 4.0; \
                ia = I(<t[2 - 2]>); ib = I(< t [ `TOP / 2 ] >); ic = I(<t[/* the last */ `TOP]>);",
        scalar_decls: "",
        scalar_stmts: "I(a, b) <+ V(a, b) / 2.0; I(b, c) <+ V(b, c) / 4.0; \
                       ia = I(<a>); ib = I(<b>); ic = I(<c>);",
        reads: &["a", "b", "c"],
        unknowns: ALL,
    },
    BusCase {
        what: "a range that falls",
        bus: "u",
        range: "[2:0]",
        decls: "",
        stmts: "I(u[2], u[0]) <+ V(u[2], u[0]) / 2.0; I(u[1]) <+ V(u[1]) / 8.0; \
                ia = I(<u[0]>); I(u[1], u[0]) <+ 0.25 * I(<u[2]>); ic = I(<u[2]>);",
        scalar_decls: "",
        scalar_stmts: "I(c, a) <+ V(c, a) / 2.0; I(b) <+ V(b) / 8.0; \
                       ia = I(<a>); I(b, a) <+ 0.25 * I(<c>); ic = I(<c>);",
        reads: &["a", "c"],
        unknowns: &["a", "b", "c", "flow(<a>)", "flow(<c>)"],
    },
    BusCase {
        what: "a range that starts below zero",
        bus: "v",
        range: "[-1:1]",
        decls: "",
        stmts: "I(v[-1], v[1]) <+ V(v[-1], v[1]) / 2.0 + ddt(0.5 * V(v[-1], v[1])); \
                V(v[0], v[1]) <+ 3.0 * I(<v[-1]>); ia = I(<v[1 - 2]>); ib = I(<v[0]>);",
        scalar_decls: "",
        scalar_stmts: "I(a, c) <+ V(a, c) / 2.0 + ddt(0.5 * V(a, c)); \
                       V(b, c) <+ 3.0 * I(<a>); ia = I(<a>); ib = I(<b>);",
        reads: &["a", "b"],
        unknowns: &["a", "b", "c", "flow(<a>)", "flow(<b>)", "flow(b,c)"],
    },
    BusCase {
        what: "a genvar selects the bit",
        bus: "t",
        range: "[0:2]",
        decls: "genvar i; real x;",
        stmts: "x = 0.0; \
                for (i = 0; i < 2; i = i + 1) begin \
                    I(t[i], t[i + 1]) <+ V(t[i], t[i + 1]) / (2.0 + i); \
                    x = x + (1.0 + i) * I(<t[i]>); \
                end \
                I(t[2]) <+ 0.25 * x; \
                for (i = 0; i < 3; i = i + 1) begin \
                    if (i == 0) ia = I(<t[i]>); \
                    if (i == 1) ib = I(<t[i]>); \
                    if (i == 2) ic = I(<t[2 * i - 2]>); \
                end",
        scalar_decls: "real x;",
        scalar_stmts: "x = 0.0; \
                       I(a, b) <+ V(a, b) / 2.0; x = x + 1.0 * I(<a>); \
                       I(b, c) <+ V(b, c) / 3.0; x = x + 2.0 * I(<b>); \
                       I(c) <+ 0.25 * x; \
                       ia = I(<a>); ib = I(<b>); ic = I(<c>);",
        reads: &["a", "b", "c"],
        unknowns: ALL,
    },
    BusCase {
        what: "the flow into a bit under an operator, and in the condition of a statement",
        bus: "t",
        range: "[0:2]",
        decls: "",
        stmts: "I(t[0], t[2]) <+ V(t[0], t[2]) / 2.0; I(t[1], t[2]) <+ ddt(0.5 * I(<t[0]>)); \
                if (I(<t[0]>) > 0.0) ib = I(<t[1]>); else ib = I(<t[1]>);",
        scalar_decls: "",
        scalar_stmts: "I(a, c) <+ V(a, c) / 2.0; I(b, c) <+ ddt(0.5 * I(<a>)); \
                       if (I(<a>) > 0.0) ib = I(<b>); else ib = I(<b>);",
        reads: &["a", "b"],
        unknowns: &["a", "b", "c", "flow(<a>)", "flow(<b>)"],
    },
];

/// `pf` with one bus port in the place of the terminals a, b and c
fn bus_module(bus: &str, range: &str, decls: &str, stmts: &str) -> String {
    format!(
        r#"`include "disciplines.vams"
`define TOP 2
module pf({bus});
    inout {range} {bus};
    electrical {range} {bus};
    electrical n1, n2;
    {decls}
    parameter real r1 = 0.0;
    parameter real r2 = 0.0;
    (* desc = "the flow into a" *) real ia;
    (* desc = "the flow into b" *) real ib;
    (* desc = "the flow into c" *) real ic;
    analog begin
        {stmts}
    end
endmodule
"#
    )
}

/// The text with `t[0]`, `t[1]` and `t[2]` in the place of the names a, b and c
fn on_the_bus(text: &str) -> String {
    let mut res = String::with_capacity(text.len() + 32);
    let mut name = String::new();
    let mut in_string = false;
    let flush = |name: &mut String, res: &mut String| {
        match name.as_str() {
            "a" => res.push_str("t[0]"),
            "b" => res.push_str("t[1]"),
            "c" => res.push_str("t[2]"),
            other => res.push_str(other),
        }
        name.clear();
    };
    for ch in text.chars() {
        let in_name = !in_string
            && (ch.is_ascii_alphabetic()
                || ch == '_'
                || ch == '$'
                || (ch.is_ascii_digit() && !name.is_empty()));
        if in_name {
            name.push(ch);
            continue;
        }
        flush(&mut name, &mut res);
        if ch == '"' {
            in_string = !in_string;
        }
        res.push(ch);
    }
    flush(&mut name, &mut res);
    res
}

/// What differs between the operating point of the module with the bus and that of the
/// module with the terminals a, b and c
fn compare(at: &str, bus: &Point, scalar: &Point, differences: &mut Vec<String>) {
    let near = |found: f64, expected: f64| {
        (found - expected).abs() <= 1e-9 * (1.0 + found.abs().max(expected.abs()))
    };
    let mut names = bus.nodes.clone();
    names.sort_unstable();
    let mut scalar_names = scalar.nodes.clone();
    scalar_names.sort_unstable();
    if names != scalar_names {
        differences
            .push(format!("{at}: the unknowns are {names:?}, with a, b and c {scalar_names:?}"));
        return;
    }
    let place = |point: &Point, name: &str| point.nodes.iter().position(|it| *it == name).unwrap();
    for &row in &names {
        let (i, k) = (place(bus, row), place(scalar, row));
        if !near(bus.values[i], scalar.values[k]) {
            differences.push(format!(
                "{at}: {row} is {:e}, with a, b and c {:e}",
                bus.values[i], scalar.values[k]
            ));
        }
        for &col in &names {
            let found = bus.matrix[i][place(bus, col)];
            let expected = scalar.matrix[k][place(scalar, col)];
            if !near(found.0, expected.0) || !near(found.1, expected.1) {
                differences.push(format!(
                    "{at}: the entry ({row}, {col}) of the matrix is {found:?}, with a, b and c \
                     {expected:?}"
                ));
            }
        }
    }
    for (name, (found, expected)) in
        ["ia", "ib", "ic"].iter().zip(bus.variables.iter().zip(&scalar.variables))
    {
        if !near(*found, *expected) {
            differences.push(format!("{at}: {name} is {found:e}, with a, b and c {expected:e}"));
        }
    }
}

pub fn bus_ports() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    let mut on_bus = Vec::new();
    let mut scalar = Vec::new();
    // a port branch is declared for a port, and not for a bit of one (3.12.1)
    for case in CASES.iter().filter(|case| !case.decls.contains("<")) {
        on_bus.push(InCircuit {
            what: case.what,
            text: bus_module("t", "[0:2]", &on_the_bus(case.decls), &on_the_bus(case.stmts)),
            stmts: case.stmts,
            reads: case.reads,
            settings: case.settings,
        });
        scalar.push(InCircuit {
            what: case.what,
            text: super::src(case),
            stmts: case.stmts,
            reads: case.reads,
            settings: case.settings,
        });
    }
    assert_eq!(on_bus.len(), 22, "the cases of the flow into a port without a port branch");
    for case in BUS_CASES {
        let settings: &'static [(f64, f64, &'static [&'static str])] =
            Box::leak(Box::new([(0.0, 0.0, case.unknowns)]));
        on_bus.push(InCircuit {
            what: case.what,
            text: bus_module(case.bus, case.range, case.decls, case.stmts),
            stmts: case.scalar_stmts,
            reads: case.reads,
            settings,
        });
        scalar.push(InCircuit {
            what: case.what,
            text: super::text(case.scalar_decls, case.scalar_stmts),
            stmts: case.scalar_stmts,
            reads: case.reads,
            settings,
        });
    }

    let (mut differences, points) = flows_in_the_circuit(&on_bus, "bus_")?;
    let (scalar_differences, scalar_points) = flows_in_the_circuit(&scalar, "bus_twin_")?;
    differences.extend(scalar_differences.into_iter().map(|it| format!("with a, b and c: {it}")));
    assert_eq!(points.len(), scalar_points.len());

    // the points are in the order of the settings of the modules, for one device and for
    // three in parallel, without `-s` and with it
    let mut at = Vec::new();
    for compact in [true, false] {
        for case in &on_bus {
            for &(r1, r2, _) in case.settings {
                for mfactor in [1.0, 3.0] {
                    at.push(format!(
                        "compact={compact} r1={r1} r2={r2} $mfactor={mfactor} {}",
                        case.what
                    ));
                }
            }
        }
    }
    assert_eq!(points.len(), at.len());
    let mut compared = 0;
    for ((bus, scalar), at) in points.iter().zip(&scalar_points).zip(&at) {
        if let (Some(bus), Some(scalar)) = (bus, scalar) {
            compare(at, bus, scalar, &mut differences);
            compared += 1;
        }
    }
    assert!(
        differences.is_empty(),
        "{} differences, the first of them:\n{}",
        differences.len(),
        differences[..differences.len().min(12)].join("\n")
    );
    assert_eq!(compared, at.len(), "an operating point for every module");
    Ok(())
}
