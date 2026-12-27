use std::fs;

use expect_test::expect_file;
use hir::diagnostics::ConsoleSink;
use hir::CompilationDB;
use indoc::indoc;
use lasso::Rodeo;
use stdx::{integration_test_dir, openvaf_test_data};

use crate::context::{Context, OptimiziationStage};
use crate::dae::{DaeSystem, SimUnknown};
use crate::{topology, SimUnknownKind};

fn run_test(src: &str) {
    let db = CompilationDB::new_virtual(src).unwrap();
    let module = crate::collect_modules(&db, false, &mut ConsoleSink::new(&db)).unwrap().remove(0);
    let mut literals = Rodeo::new();
    let mut context = Context::new(&db, &mut literals, &module, &[], true).unwrap();
    context.compute_outputs(true);
    context.compute_cfg();
    context.optimize(OptimiziationStage::Initial);
    let topology = topology::Topology::new(&mut context);
    let mut dae_system = DaeSystem::new(&mut context, topology);
    context.compute_cfg();
    context.optimize(OptimiziationStage::Final);
    dae_system.sparsify(&mut context);
    let name = module.module.name(&db);
    let test_dir = openvaf_test_data("dae");
    let topology = format!("{dae_system:#?}");
    assert!(context.func.validate());
    expect_file![test_dir.join(format!("{name}_system.snap"))].assert_eq(&topology);
    let func = format!("{:#?}", context.func);
    expect_file![test_dir.join(format!("{name}_mir.snap"))].assert_eq(&func)
}

#[test]
fn diode() {
    let src = fs::read_to_string(integration_test_dir("DIODE").join("diode.va")).unwrap();
    run_test(&src);
}

#[test]
fn resistor() {
    let src = fs::read_to_string(integration_test_dir("RESISTOR").join("resistor.va")).unwrap();
    run_test(&src);
}

/// Every form of `idt(expr, ic, assert)`: the equation of each call site is that of
/// an integral, of the integrand and of 0 while the result is held. The reset is in
/// the result and in the offset that the call site keeps.
#[test]
fn idt_reset() {
    let src = fs::read_to_string(openvaf_test_data("osdi").join("idt_reset.va")).unwrap();
    run_test(&src);
}

#[test]
fn lim_rhs() {
    let src = indoc! {r#"
        `include "disciplines.vams"
        module lim_rhs(inout a, inout c);
            electrical a, c;
            parameter real foo=1.0, bar=2.0;
            analog begin
                I(a, c) <+ foo*exp($limit(V(a,c), "testlim"));
            end
        endmodule
    "#};
    run_test(src);
}

#[test]
fn lim_rhs_react() {
    let src = indoc! {r#"
        `include "disciplines.vams"
        module lim_rhs_react(inout a, inout c);
            electrical a, c;
            parameter real foo=1.0, bar=2.0;
            analog begin
                I(a, c) <+ ddt(foo*$limit(V(a,c), "testlim"));
            end
        endmodule
    "#};
    run_test(src);
}

#[test]
fn lim_rhs_sign() {
    let src = indoc! {r#"
        `include "disciplines.vams"
        module lim_rhs_sign(inout a, inout c);
            electrical a, c;
            parameter real foo=1.0, bar=2.0;
            real Vac;
            analog begin
                if (foo < 0) 
                    Vac = $limit(V(c, a), "testlim");
                else
                    Vac = $limit(V(a, c), "testlim");

                I(a, c) <+ foo*exp(Vac);
            end
        endmodule
    "#};
    run_test(src);
}

#[test]
fn voltage_src() {
    let src = indoc! {r#"
        `include "disciplines.vams"
        module voltage_src(inout a, inout c);
            electrical a, c;
            parameter real foo=1.0;
            analog begin
                V(a, c) <+ foo;
            end
        endmodule
    "#};
    run_test(src);
}

#[test]
fn const_switch_branch() {
    let src = indoc! {r#"
        `include "disciplines.vams"
        module const_switch_branch(inout a, inout c);
            electrical a, c;
            parameter real foo=1.0;
            analog begin
                if (foo < 0 )
                    V(a, c) <+ foo;
                else
                    I(a, c) <+ foo;
            end
        endmodule
    "#};
    run_test(src);
}

#[test]
fn dyn_switch_branch() {
    let src = indoc! {r#"
        `include "disciplines.vams"
        module dyn_switch_branch(inout a, inout c);
            electrical a, c;
            parameter real foo=1.0;
            analog begin
                if (V(a, c) < 0) 
                    V(a, c) <+ foo * V(a, c);
                else
                    I(a, c) <+ foo * V(a, c);
            end
        endmodule
    "#};
    run_test(src);
}

// Enhancement-2: indirect branch assignment `V(out) : V(pin,nin) == 0`. `out` is driven
// by an implicit flow unknown whose equation is the residual `V(pin,nin) - 0`.
#[test]
fn indirect_opamp() {
    let src = indoc! {r#"
        `include "disciplines.vams"
        module indirect_opamp(out, pin, nin);
            inout out, pin, nin;
            electrical out, pin, nin;
            analog
                V(out) : V(pin,nin) == 0;
        endmodule
    "#};
    run_test(src);
}

// Enhancement-2: generalized left-hand side of the equality, the residual is
// `2*V(pin,nin) + 1 - 1`.
#[test]
fn indirect_lhs() {
    let src = indoc! {r#"
        `include "disciplines.vams"
        module indirect_lhs(out, pin, nin);
            inout out, pin, nin;
            electrical out, pin, nin;
            analog
                V(out) : 2*V(pin,nin) + 1 == 1;
        endmodule
    "#};
    run_test(src);
}

/// The system of equations of a module with the terminals a and c, the nets q and s, the
/// branches res and cap of q and the variable x, and the names of its unknowns: that of the
/// node, or "implicit" for the unknown of an operator
fn with_system<T>(
    body: &str,
    read: impl FnOnce(&DaeSystem, &dyn Fn(SimUnknown) -> String) -> T,
) -> T {
    let src = format!(
        "`include \"disciplines.vams\"\nmodule kcl(inout a, inout c);\n    electrical a, c;\n    \
         electrical q, s;\n    branch (q) res, cap;\n    real x;\n    analog begin\n        \
         {body}\n    end\nendmodule\n"
    );
    let db = CompilationDB::new_virtual(&src).unwrap();
    let module = crate::collect_modules(&db, false, &mut ConsoleSink::new(&db)).unwrap().remove(0);
    let mut literals = Rodeo::new();
    let mut context = Context::new(&db, &mut literals, &module, &[], true).unwrap();
    context.compute_outputs(true);
    context.compute_cfg();
    context.optimize(OptimiziationStage::Initial);
    let topology = topology::Topology::new(&mut context);
    let mut dae_system = DaeSystem::new(&mut context, topology);
    context.compute_cfg();
    context.optimize(OptimiziationStage::Final);
    dae_system.sparsify(&mut context);
    assert!(context.func.validate());
    let name = |unknown| match dae_system.unknowns[unknown] {
        SimUnknownKind::KirchoffLaw(node) => node.name(&db).to_string(),
        SimUnknownKind::Implicit(_) => "implicit".to_owned(),
        other => format!("{other:?}"),
    };
    read(&dae_system, &name)
}

/// The entries of the matrix that have a part with the time derivative, as (row, column)
fn reactive(system: &DaeSystem, name: &dyn Fn(SimUnknown) -> String) -> Vec<(String, String)> {
    let mut entries: Vec<_> = system
        .jacobian
        .iter()
        .filter(|entry| entry.react != mir::F_ZERO)
        .map(|entry| (name(entry.row), name(entry.col)))
        .collect();
    entries.sort();
    entries
}

/// The number of nodes that are at zero in the large signal analysis, and the entries of
/// the matrix that have a part with the time derivative, as (row, column)
fn reactive_entries(body: &str) -> (usize, Vec<(String, String)>) {
    with_system(body, |system, name| (system.small_signal_parameters.len(), reactive(system, name)))
}

/// An operator whose value is the argument of a `ddt`, and a noise source with an unknown
/// of its own.
///
/// A `ddt` whose argument was nothing but the value of another `ddt` or of a noise source
/// had a charge that nothing computes: the unknown of the inner operator was not in it
/// (the compiler stopped later, at the set-up function). And the noise source of an
/// operator with an unknown of its own was in no list: the module had the unknown and its
/// row, and no noise.
#[test]
fn operator_with_an_unknown() {
    let entries = |entries: &[(&str, &str)]| -> Vec<(String, String)> {
        entries.iter().map(|(row, col)| (row.to_string(), col.to_string())).collect()
    };
    let both = [("a", "implicit"), ("c", "implicit"), ("implicit", "a"), ("implicit", "c")];
    let mut wrong = Vec::new();
    for (what, body, expected, noise) in [
        ("a derivative of a derivative", "I(a, c) <+ ddt(ddt(V(a, c)));", entries(&both), vec![]),
        (
            "a derivative of a variable that is one",
            "x = ddt(V(a, c)); I(a, c) <+ ddt(x) + x;",
            entries(&both),
            vec![],
        ),
        (
            "a derivative of a noise source",
            "I(a, c) <+ ddt(white_noise(1e-20, \"n\"));",
            entries(&[("a", "implicit"), ("c", "implicit")]),
            vec!["implicit"],
        ),
        (
            "a noise source with a factor that depends on the solution",
            "I(a, c) <+ V(a, c) * white_noise(1e-20, \"n\");",
            entries(&[]),
            vec!["implicit"],
        ),
        (
            "one noise source in two branches",
            "x = white_noise(1e-20, \"n\"); I(a) <+ x; I(c) <+ 2.0 * x;",
            entries(&[]),
            vec!["implicit"],
        ),
        // what was right before: a noise source that needs no unknown
        (
            "a noise source with a constant factor",
            "I(a, c) <+ 2.0 * white_noise(1e-20, \"n\");",
            entries(&[]),
            vec!["a"],
        ),
    ] {
        let found = with_system(body, |system, name| {
            let mut rows: Vec<String> =
                system.noise_sources.iter().map(|source| name(source.hi)).collect();
            rows.sort();
            (reactive(system, name), rows)
        });
        let noise: Vec<String> = noise.iter().map(|row| row.to_string()).collect();
        if found != (expected.clone(), noise.clone()) {
            wrong.push(format!(
                "{what}: the entries with a capacitance {:?} and the noise sources at {:?}, \
                 expected {expected:?} and {noise:?}",
                found.0, found.1
            ));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// A node that is at zero in the large signal analysis (a node of a noise network) keeps
/// the charges that depend on its potential. What depends on such a potential is moved out
/// of the equations of the large signal analysis into a part of its own, and the matrix has
/// the derivatives of that part. A charge that came from `ddt` was not moved: the potential
/// in it was replaced by zero, and with it the capacitance was gone from the matrix. A
/// noise network with a capacitor (the induced gate noise of PSP) had the response of one
/// without it at every frequency.
#[test]
fn charge_at_a_node_at_zero() {
    let entries = |entries: &[(&str, &str)]| -> Vec<(String, String)> {
        entries.iter().map(|(row, col)| (row.to_string(), col.to_string())).collect()
    };
    let mut wrong = Vec::new();
    for (what, body, nodes, expected) in [
        (
            "a conductance and a capacitance in one statement",
            "I(q) <+ 0.5 * V(q) + ddt(0.5 * V(q)) - white_noise(1e-20, \"n\"); I(a, c) <+ 1m * \
             V(q);",
            1,
            entries(&[("q", "q")]),
        ),
        (
            "in two statements",
            "I(q) <+ ddt(0.5 * V(q)); I(q) <+ 0.5 * V(q); I(a, c) <+ 1m * V(q);",
            1,
            entries(&[("q", "q")]),
        ),
        (
            "the factor outside the derivative",
            "I(q) <+ 0.5 * V(q); I(q) <+ 0.5 * ddt(V(q)); I(a, c) <+ 1m * V(q);",
            1,
            entries(&[("q", "q")]),
        ),
        (
            "branches with a name",
            "I(res) <+ V(res) / 2.0; I(cap) <+ ddt(1n * V(cap)); I(a, c) <+ 1m * V(q);",
            1,
            entries(&[("q", "q")]),
        ),
        (
            "a charge that leaves other nodes, as in PSP",
            "I(q) <+ white_noise(1e-20, \"n\"); I(res) <+ V(res) / 2.0; I(cap) <+ ddt(1n * \
             V(cap)); I(a, c) <+ -ddt(0.5n * V(cap));",
            1,
            entries(&[("a", "q"), ("c", "q"), ("q", "q")]),
        ),
        (
            "a charge of the branch to another node",
            "I(q) <+ 2.0 * V(q); I(q, a) <+ ddt(1n * V(q)); I(a, c) <+ 1m * V(q);",
            1,
            entries(&[("a", "q"), ("q", "q")]),
        ),
        (
            "two nodes at zero",
            "I(q) <+ 2.0 * V(q) + ddt(1n * V(q)) + ddt(2n * V(s)); I(s) <+ 3.0 * V(s) + ddt(1n * \
             V(s)); I(a, c) <+ 1m * V(q) + 1m * V(s);",
            2,
            entries(&[("q", "q"), ("q", "s"), ("s", "s")]),
        ),
        // what was right before: a node that is not at zero
        (
            "a node that is not at zero",
            "I(q) <+ 2.0 * V(q) + ddt(1n * V(q)) - 1m * V(a, c); I(a, c) <+ 1m * V(q);",
            0,
            entries(&[("q", "q")]),
        ),
    ] {
        let found = reactive_entries(body);
        if found != (nodes, expected.clone()) {
            wrong.push(format!(
                "{what}: {} nodes at zero and the entries {:?}, expected {nodes} and {expected:?}",
                found.0, found.1
            ));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}
