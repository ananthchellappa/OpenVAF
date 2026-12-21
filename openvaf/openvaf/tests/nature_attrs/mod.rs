//! An attribute of the nature of a net as a value: `a.potential.abstol`.
//!
//! "Attributes are attached to the nature of a potential or flow. Therefore, the attributes
//! for a net or a branch can be accessed by using the hierarchical referencing operator (.)
//! to the potential or flow for the net or branch." and "nature_attribute_reference ::=
//! net_identifier . potential_or_flow . nature_attribute_identifier" (Verilog-AMS 2023,
//! 5.5.3 and Syntax 5-4). It is a primary of an analog expression and a constant_primary
//! (A.8.4).
//!
//! The reference is a constant: the value that the attribute has in the nature of the
//! potential, or of the flow, of the discipline of the net. In a module that is
//! instantiated it is the value of the discipline of its own port, whatever net the port
//! is connected to.
//!
//! Before (compiler `942d75de`) every such reference was refused: `expected a scope but
//! found node 'a'`.
//!
//! Each file is compiled beside its twin, the same text with the number or the string in
//! the place of the reference, without `-s`, with it and with `-O 0`: the two have the same
//! descriptors, residuals and Jacobian in two evaluations of one instance, and each module
//! has the conductance that is worked out by hand. The messages of what is refused, with
//! their places, are in the UI tests `nature_attr_*.va`.
//!
//! One difference to the twin is expected and counted ([`OWN`]): a port of an instance whose
//! nature the instantiated module reads is a net of the instance, declared with the
//! discipline of the port and collapsed into the net that the port is connected to. The
//! module with the instance has that node and that pair more than its twin, and what a
//! simulator sees of it after the nodes are collapsed is the twin's.

use std::panic::{catch_unwind, AssertUnwindSafe};

use camino::Utf8PathBuf;
use mini_harness::Result;
use openvaf::{CompilationTermination, LLVMCodeGenOptLevel};

use crate::compile_opts;
use crate::load::{load_osdi_lib, osdi_str, EvalFlags, OsdiDescriptor};

/// Without `-s`, with it, and with `-O 0`: what it is called, `compact`, and whether the
/// code is not optimized
const MODES: [(&str, bool, bool); 3] =
    [("", true, false), (" (-s)", false, false), (" (-O 0)", true, true)];

/// The natures and disciplines of the tests, beside those of `disciplines.vams`
/// (`electrical`: Voltage with abstol 1e-6 and units "V", Current with 1e-12 and "A").
/// The values of abstol differ by orders of magnitude; `weight` is an integer, `label` a
/// string and `scale` a real attribute, `twice` one with an expression of constants as its
/// value. `Derived` has an attribute of its own, one that its parent has too, and those of
/// its parent. `ovr_d` overrides two attributes.
const NATURES: &str = r#"
nature Tiny
    units = "t";
    access = Vt;
    abstol = 1e-30;
    weight = 3;
    label = "tiny";
    scale = 2.5;
    twice = 2.0 * 1.25;
endnature
nature One
    units = "o";
    access = Fo;
    abstol = 1;
    weight = -40;
    label = "one";
endnature
nature Huge
    units = "h";
    access = Vh;
    abstol = 1e30;
    weight = 2147483647;
    label = "a longer text, with blanks";
endnature
nature Derived : Tiny
    abstol = 1e-20;
    extra = 7;
endnature
discipline tiny_d
    potential Tiny;
    flow One;
enddiscipline
discipline huge_d
    potential Huge;
    flow One;
enddiscipline
discipline der_d
    potential Derived;
    flow One;
enddiscipline
discipline ovr_d
    potential Tiny;
    flow One;
    flow.abstol = 10u;
    potential.abstol = 1e-25;
enddiscipline
discipline potonly_d
    potential Tiny;
enddiscipline
"#;

/// More natures, for what is refused: attributes whose value is no constant expression
/// (the compiler says nothing about them where no net reads them), and a nature that
/// derives from the nature of the flow of a discipline, which has overrides
const LOOSE: &str = r#"
nature Loose
    units = "l";
    access = Lo;
    abstol = 1e-3;
    temp = $temperature;
    word = nothing;
endnature
discipline loose_d
    potential Loose;
    flow One;
enddiscipline
nature FromSlot : ovr_d.flow
    mine = 5;
endnature
discipline slot_d
    potential Tiny;
    flow FromSlot;
enddiscipline
"#;

/// A module of a file, the real parameter that is given on the model (nothing is given
/// for `None`), and the conductance in siemens that its first port has to the others,
/// worked out by hand
type Row = (&'static str, Option<(&'static str, f64)>, f64);

const fn row(module: &'static str, hand: f64) -> Row {
    (module, None, hand)
}

const fn given(module: &'static str, param: &'static str, value: f64, hand: f64) -> Row {
    (module, Some((param, value)), hand)
}

/// The module `name` with the electrical ports `p` and `n`, the ports `more` (each begins
/// with a comma) and the items `items`
fn module(name: &str, more: &str, items: &str) -> String {
    format!(
        "module {name}(p, n{more});\n    inout p, n{more};\n    electrical p, n;\n{items}endmodule\n"
    )
}

/// The module `name` with the port `a` of the discipline `discipline` beside `p` and `n`,
/// and the conductance `value` between these two
fn valued(name: &str, discipline: &str, value: &str) -> String {
    let items = format!("    {discipline} a;\n    analog I(p, n) <+ {value} * V(p, n);\n");
    module(name, ", a", &items)
}

/// `text`, in which `<<with||without>>` is written where an attribute of a nature is
/// read, with the references, and its twin with the values
fn texts(text: &str) -> (String, String) {
    let (mut with, mut without) = (String::new(), String::new());
    let mut rest = text;
    while let Some((before, behind)) = rest.split_once("<<") {
        let (value, behind) = behind.split_once(">>").expect("a marked text ends with >>");
        let (reference, number) = value.split_once("||").expect("a marked text has two forms");
        with += before;
        with += reference;
        without += before;
        without += number;
        rest = behind;
    }
    (with + rest, without + rest)
}

/// The modules of `text`, compiled in the mode `mode` of [`MODES`]: an `Err` says why
/// there are none
fn compiled(
    name: &str,
    text: &str,
    mode: usize,
) -> Result<std::result::Result<&'static [OsdiDescriptor], String>> {
    let (_, compact, unoptimized) = MODES[mode];
    let file = Utf8PathBuf::try_from(std::env::temp_dir())?
        .join(format!("openvaf_nature_attrs_{name}_{mode}.va"));
    std::fs::write(&file, format!("`include \"disciplines.vams\"\n{NATURES}{text}"))?;
    let mut opts = compile_opts(&file, compact);
    if unoptimized {
        opts.opt_lvl = LLVMCodeGenOptLevel::LLVMCodeGenLevelNone;
    }
    Ok(match catch_unwind(AssertUnwindSafe(|| openvaf::compile(&opts))) {
        Ok(Ok(CompilationTermination::Compiled { lib_file })) => {
            Ok(unsafe { load_osdi_lib(&lib_file)? })
        }
        Ok(Ok(CompilationTermination::FatalDiagnostic)) => Err("is refused".to_owned()),
        Ok(Err(err)) => Err(format!("is refused: {err:#}")),
        Err(_) => Err("ends the compiler with a panic".to_owned()),
    })
}

/// What a simulator sees of a module in two evaluations of one instance, the first of
/// which is accepted, at each of three operating points: the residuals of every node and
/// the Jacobian entry of every pair of nodes (`None` where the module has none). With
/// `given`, at the first point and in the first evaluation only: the residual of the first
/// node with 1 V there and 0 V at every other node, which is the conductance to the others.
fn seen(
    desc: &'static OsdiDescriptor,
    given: Option<Option<(&str, f64)>>,
) -> Result<Vec<Vec<f64>>> {
    let model = desc.new_model();
    if let Some(Some((name, value))) = given {
        model.set_real_param(desc.param_id(name), value);
    }
    model.process_params()?;
    let mut found = Vec::new();
    let (points, evaluations) = if given.is_some() { (1, 1) } else { (3, 2) };
    for point in 0..points {
        let mut instance = model.new_instance();
        let mut sim = instance.mock_simulation(&model, desc.num_terminals, 300.0)?;
        let nodes: Vec<&'static str> =
            sim.nodes.iter().copied().filter(|node| *node != "gnd").collect();
        for (k, node) in nodes.iter().enumerate() {
            let volts = match given {
                Some(_) => f64::from(u8::from(k == 0)),
                None => 0.3 + 0.17 * k as f64 - 0.45 * point as f64,
            };
            sim.set_voltage(node, volts);
        }
        for evaluation in 0..evaluations {
            if evaluation == 1 {
                instance.accept(&model, 0.0, 0.0);
                sim.clear();
            }
            // the first evaluation is the initial step of the analysis
            let step = if evaluation == 0 { EvalFlags::INITIAL_STEP } else { EvalFlags::empty() };
            instance.eval(&model, &mut sim, EvalFlags::ANALYSIS_DC | step);
            instance.load_dae(&model, &mut sim);
            let mut vals = Vec::new();
            for node in &nodes {
                if given.is_some() {
                    vals.push(sim.read_residual(node).0);
                    break;
                }
                let (resist, react) = sim.read_residual(node);
                vals.extend([resist, react]);
                for other in &nodes {
                    let (resist, react) =
                        sim.read_jacobian_entry(node, other).unwrap_or((f64::NAN, f64::NAN));
                    vals.extend([resist, react]);
                }
            }
            found.push(vals);
        }
    }
    Ok(found)
}

fn close(found: f64, hand: f64) -> bool {
    (found - hand).abs() <= 1e-12 * hand.abs()
}

/// The same numbers, a missing entry of the Jacobian (a NaN here) being the same as one
fn same(found: &[Vec<f64>], expected: &[Vec<f64>]) -> bool {
    found.len() == expected.len()
        && found.iter().zip(expected).all(|(found, expected)| {
            found.len() == expected.len()
                && found.iter().zip(expected).all(|(a, b)| a == b || (a.is_nan() && b.is_nan()))
        })
}

fn find(libs: &'static [OsdiDescriptor], module: &str) -> Option<&'static OsdiDescriptor> {
    libs.iter().find(|desc| unsafe { osdi_str(desc.name) } == module)
}

/// The rows `rows` of the modules `libs` (`what` says whose they are): what is not as
/// expected goes to `wrong`. Returns the number of checks.
fn hand_values(
    libs: &'static [OsdiDescriptor],
    what: &str,
    rows: &[Row],
    wrong: &mut Vec<String>,
) -> Result<usize> {
    for &(module, given, hand) in rows {
        let Some(desc) = find(libs, module) else {
            wrong.push(format!("{what} has no module {module}"));
            continue;
        };
        match seen(desc, Some(given)) {
            Ok(found) if close(found[0][0], hand) => (),
            Ok(found) => wrong.push(format!(
                "{what}: {module} with {given:?} has {:e} S, by hand {hand:e} S",
                found[0][0]
            )),
            Err(err) => wrong.push(format!("{what}: {module} with {given:?}: {err:?}")),
        }
    }
    Ok(rows.len())
}

/// The lines of the descriptor `desc` that the descriptor `twin` does not have, and those
/// of `twin` that `desc` does not have
fn differences<'a>(desc: &'a str, twin: &'a str) -> [Vec<&'a str>; 2] {
    let only = |a: &'a str, b: &'a str| -> Vec<&'a str> {
        a.lines().filter(|line| !b.lines().any(|it| it == *line)).collect()
    };
    [only(desc, twin), only(twin, desc)]
}

/// The modules of `text` against those of its twin and against `rows`, in the three
/// modes: what is not as expected goes to `wrong`. Returns the number of checks.
///
/// `own` has the modules with instances whose ports are nets of the instance because
/// their nature is read, the number of these nets, and the number of the nets of the
/// module that nothing but such a port is connected to: see [`OWN`].
fn check(
    name: &str,
    text: &str,
    rows: &[Row],
    own: &[(&str, usize, usize)],
    wrong: &mut Vec<String>,
) -> Result<usize> {
    let (text, twin) = texts(text);
    let mut count = 0;
    for (mode, (flag, ..)) in MODES.into_iter().enumerate() {
        // the twin first: it has the hand values with any compiler
        count += 1;
        let twins = match compiled(&format!("{name}_twin"), &twin, mode)? {
            Ok(twins) => twins,
            Err(why) => {
                wrong.push(format!("{name}{flag}: the twin {why}"));
                continue;
            }
        };
        count += hand_values(twins, &format!("the twin of {name}{flag}"), rows, wrong)?;

        count += 1;
        let libs = match compiled(name, &text, mode)? {
            Ok(libs) => libs,
            Err(why) => {
                wrong.push(format!("{name}{flag}: the file {why}"));
                continue;
            }
        };
        count += hand_values(libs, &format!("{name}{flag}"), rows, wrong)?;
        let names = |libs: &'static [OsdiDescriptor]| -> Vec<&str> {
            libs.iter().map(|desc| unsafe { osdi_str(desc.name) }).collect()
        };
        if names(libs) != names(twins) {
            wrong.push(format!("{name}{flag}: modules {:?}, twin {:?}", names(libs), names(twins)));
            continue;
        }
        for (desc, other) in libs.iter().zip(twins) {
            count += 2;
            let module = unsafe { osdi_str(desc.name) };
            // the reference is a constant: nothing of it is in the descriptor, but the
            // nets of the ports of the instances whose nature is read
            let (_, nets, alone) = own.iter().find(|it| it.0 == module).unwrap_or(&("", 0, 0));
            let (text, twin) = (format!("{desc:?}"), format!("{other:?}"));
            let [more, less] = differences(&text, &twin);
            let begins = |with: &str| more.iter().filter(|line| line.starts_with(with)).count();
            let grounded =
                |line: &&str| line.starts_with("collapsible (") && line.ends_with(", gnd)");
            if more.len() != 2 * nets
                || begins("node \"") != *nets
                || begins("collapsible (") != *nets
                || less.len() != *alone
                || !less.iter().all(grounded)
            {
                wrong.push(format!(
                    "{name}{flag}: the descriptor of {module} is\n{text}\nand that of its twin, \
                     which has {nets} nets less and {alone} more pairs with gnd, is\n{twin}"
                ));
                continue;
            }
            // such a net of the module is a node of the file and none of its twin
            if *alone != 0 {
                continue;
            }
            let (found, expected) = (seen(desc, None)?, seen(other, None)?);
            if !same(&found, &expected) {
                wrong.push(format!(
                    "{name}{flag}: {module} is not its twin: {found:?}, expected {expected:?}"
                ));
            }
        }
    }
    Ok(count)
}

fn report(wrong: &[String], count: usize) {
    assert!(
        wrong.is_empty(),
        "{} of {count} checks are not as expected:\n{}",
        wrong.len(),
        wrong.iter().take(80).cloned().collect::<Vec<_>>().join("\n")
    );
}

/// The kinds of attribute: abstol and units, a real, an integer and a string attribute of
/// the natures of a discipline, of the potential and of the flow, values that differ by
/// orders of magnitude, and the attributes of a nature that derives from another one
pub fn values() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    let mut text = String::new();
    let mut m = |name: &str, discipline: &str, value: &str| {
        text += &valued(name, discipline, value);
    };
    // the natures of `disciplines.vams`
    m("e_pot_abstol", "electrical", "<<a.potential.abstol||1e-6>>");
    m("e_flow_abstol", "electrical", "<<a.flow.abstol||1e-12>>");
    m("e_pot_units", "electrical", "((<<a.potential.units||\"V\">> == \"V\") ? 3.0 : 5.0)");
    m("e_flow_units", "electrical", "((<<a.flow.units||\"A\">> == \"A\") ? 3.0 : 5.0)");
    m("e_units_differ", "electrical", "((<<a.flow.units||\"A\">> == \"V\") ? 3.0 : 5.0)");
    m("e_voltage", "voltage", "<<a.potential.abstol||1e-6>>");
    // abstol of 1e-30, 1 and 1e30
    m("t_abstol", "tiny_d", "<<a.potential.abstol||1e-30>>");
    m("t_flow_abstol", "tiny_d", "<<a.flow.abstol||1>>");
    m("h_abstol", "huge_d", "<<a.potential.abstol||1e30>>");
    m("p_abstol", "potonly_d", "<<a.potential.abstol||1e-30>>");
    // a real, an integer and a string attribute
    m("t_real", "tiny_d", "<<a.potential.scale||2.5>>");
    m("t_expr", "tiny_d", "<<a.potential.twice||2.5>>");
    m("t_int", "tiny_d", "<<a.potential.weight||3>>");
    m("t_int_flow", "tiny_d", "<<a.flow.weight||-40>>");
    m("h_int", "huge_d", "<<a.potential.weight||2147483647>>");
    // an integer: 3 / 2 is 1, and 3 % 2 is 1
    m("t_int_div", "tiny_d", "(<<a.potential.weight||3>> / 2 + <<a.potential.weight||3>> % 2)");
    m("t_str", "tiny_d", "((<<a.potential.label||\"tiny\">> == \"tiny\") ? 3.0 : 5.0)");
    m("t_str_flow", "tiny_d", "((<<a.flow.label||\"one\">> == \"one\") ? 3.0 : 5.0)");
    m(
        "h_str",
        "huge_d",
        "((<<a.potential.label||\"a longer text, with blanks\">> == \"a longer text, with \
         blanks\") ? 3.0 : 5.0)",
    );
    m("t_units", "tiny_d", "((<<a.potential.units||\"t\">> == \"t\") ? 3.0 : 5.0)");
    // a nature that derives from another: its own attribute, the one that both have, and
    // those of its parent
    m("d_own", "der_d", "<<a.potential.extra||7>>");
    m("d_both", "der_d", "(1e20 * <<a.potential.abstol||1e-20>>)");
    m("d_real", "der_d", "<<a.potential.scale||2.5>>");
    m("d_int", "der_d", "<<a.potential.weight||3>>");
    m("d_str", "der_d", "((<<a.potential.label||\"tiny\">> == \"tiny\") ? 3.0 : 5.0)");
    m("d_units", "der_d", "((<<a.potential.units||\"t\">> == \"t\") ? 3.0 : 5.0)");
    m("d_flow", "der_d", "<<a.flow.weight||-40>>");
    // an attribute that a discipline with overrides does not override
    m("o_real", "ovr_d", "<<a.potential.scale||2.5>>");
    m("o_int_flow", "ovr_d", "<<a.flow.weight||-40>>");
    // nets of three disciplines in one module, and the reference in an expression
    text += &module(
        "mixed",
        ", a, b, c",
        "    tiny_d a;\n    huge_d b;\n    electrical c;\n    analog I(p, n) <+ \
         (<<a.potential.abstol||1e-30>> * <<b.potential.abstol||1e30>> + 1e6 * \
         <<c.potential.abstol||1e-6>> + sqrt(4.0 * <<a.potential.scale||2.5>>) - \
         <<a.flow.weight||-40>>) * V(p, n);\n",
    );
    // a string variable that is assigned the attribute
    text += &module(
        "str_var",
        ", a",
        "    tiny_d a;\n    string s;\n    analog begin\n        s = \
         <<a.potential.label||\"tiny\">>;\n        I(p, n) <+ ((s == \"tiny\") ? 3.0 : 5.0) * V(p, \
         n);\n    end\n",
    );
    let rows = [
        row("e_pot_abstol", 1e-6),
        row("e_flow_abstol", 1e-12),
        row("e_pot_units", 3.0),
        row("e_flow_units", 3.0),
        row("e_units_differ", 5.0),
        row("e_voltage", 1e-6),
        row("t_abstol", 1e-30),
        row("t_flow_abstol", 1.0),
        row("h_abstol", 1e30),
        row("p_abstol", 1e-30),
        row("t_real", 2.5),
        row("t_expr", 2.5),
        row("t_int", 3.0),
        row("t_int_flow", -40.0),
        row("h_int", 2147483647.0),
        row("t_int_div", 2.0),
        row("t_str", 3.0),
        row("t_str_flow", 3.0),
        row("h_str", 3.0),
        row("t_units", 3.0),
        row("d_own", 7.0),
        row("d_both", 1.0),
        row("d_real", 2.5),
        row("d_int", 3.0),
        row("d_str", 3.0),
        row("d_units", 3.0),
        row("d_flow", -40.0),
        row("o_real", 2.5),
        row("o_int_flow", -40.0),
        // 1 + 1 + sqrt(10) + 40
        row("mixed", 42.0 + 10f64.sqrt()),
        row("str_var", 3.0),
    ];
    let mut wrong = Vec::new();
    let count = check("values", &text, &rows, &[], &mut wrong)?;
    report(&wrong, count);
    Ok(())
}

/// The net: a port, a net of the module, a net that is declared ground, a bus by its
/// name, a net with an escaped name, and a net that is named from a named block
pub fn nets() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    let g = |value: &str| format!("    analog I(p, n) <+ {value} * V(p, n);\n");
    let mut text = String::new();
    let mut m = |name: &str, more: &str, items: String| text += &module(name, more, &items);
    // the ports of the module themselves: 1e6 * 1e-6 + 1e12 * 1e-12
    m("n_ports", "", g("(1e6 * <<p.potential.abstol||1e-6>> + 1e12 * <<n.flow.abstol||1e-12>>)"));
    m("n_inner", "", "    tiny_d q;\n".to_owned() + &g("<<q.potential.scale||2.5>>"));
    m("n_ground", "", "    tiny_d q;\n    ground q;\n".to_owned() + &g("<<q.flow.weight||-40>>"));
    // a bus by its name: a bus of the module, and a bus port
    m("n_bus", "", "    tiny_d [0:3] b;\n".to_owned() + &g("<<b.potential.scale||2.5>>"));
    m("n_bus_down", "", "    huge_d [7:4] b;\n".to_owned() + &g("<<b.potential.abstol||1e30>>"));
    text += "module n_bus_port(p, n, a);\n    inout p, n;\n    inout [1:2] a;\n    electrical p, \
             n;\n    tiny_d [1:2] a;\n    analog I(p, n) <+ <<a.flow.weight||-40>> * V(p, \
             n);\nendmodule\n";
    let mut m = |name: &str, more: &str, items: String| text += &module(name, more, &items);
    m(
        "n_escaped",
        "",
        "    tiny_d \\my.net ;\n".to_owned() + &g("<<\\my.net .potential.scale||2.5>>"),
    );
    m(
        "n_block",
        ", a",
        "    tiny_d a;\n    analog begin : blk\n        real x;\n        x = \
         <<a.potential.scale||2.5>>;\n        begin : inner\n            x = x + \
         <<a.flow.weight||-40>>;\n        end\n        I(p, n) <+ x * V(p, n);\n    end\n"
            .to_owned(),
    );
    // white space and a comment between the names
    m(
        "n_spaced",
        ", a",
        "    tiny_d a;\n".to_owned() + &g("<<a . potential /* of a */ .\n        scale||2.5>>"),
    );
    let rows = [
        row("n_ports", 2.0),
        row("n_inner", 2.5),
        row("n_ground", -40.0),
        row("n_bus", 2.5),
        row("n_bus_down", 1e30),
        row("n_bus_port", -40.0),
        row("n_escaped", 2.5),
        row("n_block", -37.5),
        row("n_spaced", 2.5),
    ];
    let mut wrong = Vec::new();
    let count = check("nets", &text, &rows, &[], &mut wrong)?;
    report(&wrong, count);
    Ok(())
}

/// Where a value may stand in the analog block, and where a constant may stand: the
/// tolerance of `ddt`, `idt`, `idtmod`, `cross`, `above`, `timer` and `transition`, the
/// argument of `last_crossing`, a condition, an argument of a function and of a display
/// task, the value and the range of a parameter, a `localparam`, and the first value of a
/// variable
pub fn places() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    let tol = "<<a.potential.abstol||1e-6>>";
    let mut text = String::new();
    let mut m = |name: &str, items: String| {
        text += &module(name, ", a", &("    electrical a;\n".to_owned() + &items));
    };
    let block = |stmts: &str| format!("    real x;\n    analog begin\n{stmts}    end\n");
    let event = |event: &str| {
        block(&format!(
            "        x = 2.0;\n        @({event}) x = 3.0;\n        I(p, n) <+ x * V(p, n);\n"
        ))
    };
    m("p_ddt", block(&format!("        I(p, n) <+ 2.0 * V(p, n) + 1p * ddt(V(p, n), {tol});\n")));
    m(
        "p_idt",
        block(&format!("        I(p, n) <+ 2.0 * V(p, n) + idt(V(p, n), 0.0, 0, {tol});\n")),
    );
    m(
        "p_idtmod",
        block(&format!(
            "        I(p, n) <+ 2.0 * V(p, n) + idtmod(V(p, n), 0.0, 1.0, 0.0, {tol});\n"
        )),
    );
    m("p_cross", event(&format!("cross(V(p, n) - 0.5, 1, 1n, {tol})")));
    m("p_above", event(&format!("above(V(p, n) - 0.5, 1n, {tol})")));
    m("p_timer", event(&format!("timer(1n, 2n, {tol})")));
    m(
        "p_transition",
        block(&format!(
            "        I(p, n) <+ 2.0 * V(p, n) + transition(V(p, n) > 0.5 ? 1.0 : 0.0, 0, 1n, 1n, \
             {tol});\n"
        )),
    );
    m(
        "p_last_crossing",
        block(&format!(
            "        x = last_crossing(V(p, n) - {tol}, 1);\n        I(p, n) <+ 2.0 * V(p, n);\n"
        )),
    );
    m(
        "p_condition",
        block(&format!(
            "        if ({tol} < 1e-3)\n            x = 2.0;\n        else\n            x = \
             3.0;\n        I(p, n) <+ x * V(p, n);\n"
        )),
    );
    m(
        "p_function",
        "    analog function real f;\n        input x;\n        real x;\n        f = 2.0 * x;\n    \
         endfunction\n    analog I(p, n) <+ f(1e6 * <<a.potential.abstol||1e-6>>) * V(p, n);\n"
            .to_owned(),
    );
    m(
        "p_strobe",
        block(
            "        $strobe(\"%g %s\", <<a.potential.abstol||1e-6>>, \
             <<a.potential.units||\"V\">>);\n        I(p, n) <+ 2.0 * V(p, n);\n",
        ),
    );
    let g = "    analog I(p, n) <+ g * V(p, n);\n";
    m("c_param", "    parameter real g = 1e6 * <<a.potential.abstol||1e-6>>;\n".to_owned() + g);
    m(
        "c_range",
        "    parameter real g = 2.0 from [1e6 * <<a.potential.abstol||1e-6>>:inf);\n".to_owned()
            + g,
    );
    m(
        "c_exclude",
        "    parameter real g = 2.0 exclude 3e6 * <<a.potential.abstol||1e-6>>;\n".to_owned() + g,
    );
    m(
        "c_localparam",
        "    localparam real g = 2e6 * <<a.potential.abstol||1e-6>>;\n".to_owned() + g,
    );
    m("c_first_value", "    real g = 2e6 * <<a.potential.abstol||1e-6>>;\n".to_owned() + g);
    m(
        "c_integer",
        "    parameter integer g = 2 * (<<a.flow.abstol||1e-12>> < 1.0);\n".to_owned() + g,
    );
    m(
        "c_string",
        "    parameter string s = <<a.potential.units||\"V\">>;\n    analog I(p, n) <+ ((s == \
         \"V\") ? 2.0 : 5.0) * V(p, n);\n"
            .to_owned(),
    );
    // a parameter of a named block, and one of an analog function
    m(
        "c_block_param",
        "    analog begin : blk\n        parameter real k = 2e6 * \
         <<a.potential.abstol||1e-6>>;\n        I(p, n) <+ k * V(p, n);\n    end\n"
            .to_owned(),
    );
    let rows = [
        row("p_ddt", 2.0),
        row("p_idt", 2.0),
        row("p_idtmod", 2.0),
        row("p_last_crossing", 2.0),
        row("p_condition", 2.0),
        row("p_function", 2.0),
        row("p_strobe", 2.0),
        row("c_param", 1.0),
        given("c_param", "g", 4.0, 4.0),
        row("c_range", 2.0),
        given("c_range", "g", 1.0, 1.0),
        row("c_exclude", 2.0),
        row("c_localparam", 2.0),
        row("c_first_value", 2.0),
        row("c_integer", 2.0),
        row("c_string", 2.0),
        row("c_block_param", 2.0),
    ];
    let mut wrong = Vec::new();
    let mut count = check("places", &text, &rows, &[], &mut wrong)?;

    // the range and the excluded value of a parameter have the value of the reference:
    // what is outside is refused by the set-up of the model, as with the number
    let (text, twin) = texts(&text);
    for (mode, (flag, ..)) in MODES.into_iter().enumerate() {
        for (what, text) in [("the file", &text), ("the twin", &twin)] {
            let name = if what == "the file" { "places_range" } else { "places_range_twin" };
            let libs = match compiled(name, text, mode)? {
                Ok(libs) => libs,
                Err(why) => {
                    wrong.push(format!("places{flag}: {what} {why}"));
                    continue;
                }
            };
            for (module, value, refused) in
                [("c_range", 0.5, true), ("c_exclude", 3.0, true), ("c_exclude", 2.5, false)]
            {
                count += 1;
                let Some(desc) = find(libs, module) else {
                    wrong.push(format!("places{flag}: {what} has no module {module}"));
                    continue;
                };
                let model = desc.new_model();
                model.set_real_param(desc.param_id("g"), value);
                if model.process_params().is_err() != refused {
                    wrong.push(format!(
                        "places{flag}: {module} of {what} with g = {value}: refused is not \
                         {refused}"
                    ));
                }
            }
        }
    }
    report(&wrong, count);
    Ok(())
}

/// The reference once, 8 and 64 times: in one expression, and in as many statements
pub fn many() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    let mut text = String::new();
    for n in [1usize, 8, 64] {
        let refs = vec!["<<a.potential.scale||2.5>>"; n].join(" + ");
        text += &valued(&format!("sum{n}"), "tiny_d", &format!("({refs})"));
        let stmts: String = (0..n)
            .map(|i| {
                let reference = match i % 4 {
                    0 => "<<a.potential.scale||2.5>>",
                    1 => "<<a.flow.weight||-40>>",
                    2 => "(1e30 * <<a.potential.abstol||1e-30>>)",
                    _ => "((<<a.potential.label||\"tiny\">> == \"tiny\") ? 3.0 : 5.0)",
                };
                format!("        x = x + {reference};\n")
            })
            .collect();
        text += &module(
            &format!("stmts{n}"),
            ", a",
            &format!(
                "    tiny_d a;\n    real x;\n    analog begin\n        x = 0.0;\n{stmts}        \
                 I(p, n) <+ x * V(p, n);\n    end\n"
            ),
        );
    }
    // 2.5 - 40 + 1 + 3 for every four statements
    let rows = [
        row("sum1", 2.5),
        row("sum8", 20.0),
        row("sum64", 160.0),
        row("stmts1", 2.5),
        row("stmts8", -67.0),
        row("stmts64", -536.0),
    ];
    let mut wrong = Vec::new();
    let count = check("many", &text, &rows, &[], &mut wrong)?;
    report(&wrong, count);
    Ok(())
}

/// The modules of [`instances`] with instances whose ports are nets of the instance,
/// because the instantiated module reads their nature, and the number of these nets,
/// counted by hand: one for each such port of each instance at each level (`top` has two
/// instances of `mid`, each with its port and two of `leaf`, and one of `leaf`), and one
/// for each bit of a bus port. A port that is left open is a net of the instance anyway.
/// The descriptor has as many nodes and as many collapsible pairs more than that of the
/// twin.
///
/// The last number is that of the nets of the module that are no ports and that nothing
/// but such a port is connected to. In the twin nothing uses such a net, and it is
/// collapsed into the reference node (`collapsible (b[0], gnd)`). Here it is one node with
/// the net of the instance, and that node has no equation: a cost of the way in which
/// the discipline of the port is kept, which a net that something else uses does not have.
const OWN: &[(&str, usize, usize)] = &[
    ("one", 1, 0),
    ("mid", 2, 0),
    ("top", 7, 0),
    ("many8", 8, 0),
    ("many64", 64, 0),
    ("other_d", 1, 0),
    ("other_t", 2, 0),
    ("mid_d", 1, 0),
    ("top_d", 2, 0),
    ("at_bits", 2, 2),
    ("at_array", 8, 8),
    ("at_bus", 2, 2),
    ("at_concat", 2, 2),
    ("passes_top", 1, 0),
    ("top_s", 1, 0),
];

/// The reference in a module that is instantiated: the value of the discipline of its own
/// port, at one, two and three levels, with 8 and 64 instances, at a net of another
/// discipline, at a bit of a bus, at a port that is left open, and in the value that an
/// instantiation gives a parameter
pub fn instances() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    let mut text = String::new();
    let mut m = |name: &str, more: &str, items: &str| text += &module(name, more, items);
    let g = |value: &str| format!("    analog I(p, n) <+ {value} * V(p, n);\n");
    m("leaf", ", a", &("    tiny_d a;\n".to_owned() + &g("<<a.potential.scale||2.5>>")));
    m("one", ", a", "    tiny_d a;\n    leaf x1(p, n, a);\n");
    // 2.5 + 2.5 - 40
    m(
        "mid",
        ", a",
        &("    tiny_d a;\n    leaf x1(p, n, a);\n    leaf x2(.p(p), .n(n), .a(a));\n".to_owned()
            + &g("<<a.flow.weight||-40>>")),
    );
    // -35 - 35 + 2.5 + 1
    m(
        "top",
        ", a",
        &("    tiny_d a;\n    mid y1(p, n, a);\n    mid y2(p, n, a);\n    leaf x3(p, n, a);\n"
            .to_owned()
            + &g("(1e30 * <<a.potential.abstol||1e-30>>)")),
    );
    for n in [8, 64] {
        let insts: String = (1..=n).map(|i| format!("    leaf x{i}(p, n, a);\n")).collect();
        m(&format!("many{n}"), ", a", &("    tiny_d a;\n".to_owned() + &insts));
    }
    // The discipline of the port, not that of the net that it is connected to: `der_d` has
    // an abstol of 1e-20 and an attribute `extra`, the net of `tiny_d` 1e-30 and none.
    // 1 + 7
    m(
        "leaf_d",
        ", a",
        &("    der_d a;\n".to_owned()
            + &g("(1e20 * <<a.potential.abstol||1e-20>> + <<a.potential.extra||7>>)")),
    );
    m("other_d", ", a", "    tiny_d a;\n    leaf_d x1(p, n, a);\n");
    // the other way round: a port of `tiny_d` at a net of `der_d`: 1 + 8
    m(
        "leaf_t",
        ", a",
        &("    tiny_d a;\n".to_owned() + &g("(1e30 * <<a.potential.abstol||1e-30>>)")),
    );
    m("other_t", ", a", "    der_d a;\n    leaf_t x1(p, n, a);\n    leaf_d x2(p, n, a);\n");
    // another discipline two levels up: 8 + 1e20 * 1e-20
    m(
        "mid_d",
        ", a",
        &("    der_d a;\n    leaf_d x1(p, n, a);\n".to_owned()
            + &g("(1e20 * <<a.potential.abstol||1e-20>>)")),
    );
    m("top_d", ", a", "    tiny_d a;\n    mid_d y1(p, n, a);\n");
    // a bit of a bus at the port, and an array of instances at a bus: 2.5 each
    m("at_bits", "", "    tiny_d [0:1] b;\n    leaf x1(p, n, b[0]);\n    leaf x2(p, n, b[1]);\n");
    m("at_array", "", "    tiny_d [0:7] b;\n    leaf x[0:7](p, n, b);\n");
    // a port that is left open, by order and by name
    m("open", "", "    leaf x1(p, n);\n    leaf x2(.p(p), .n(n), .a());\n");
    // a net of the instance itself
    m("leaf_q", "", &("    huge_d q;\n".to_owned() + &g("(1e-30 * <<q.potential.abstol||1e30>>)")));
    m("inner", "", "    leaf_q x1(p, n);\n    leaf_q x2(p, n);\n");
    // a bus port of the instance by its name
    text += "module leaf_b(p, n, a);\n    inout p, n;\n    inout [0:1] a;\n    electrical p, \
             n;\n    tiny_d [0:1] a;\n    analog I(p, n) <+ <<a.potential.weight||3>> * V(p, \
             n);\nendmodule\n";
    let mut m = |name: &str, more: &str, items: &str| text += &module(name, more, items);
    m("at_bus", "", "    tiny_d [0:1] c;\n    leaf_b x1(p, n, c);\n");
    m("at_concat", "", "    tiny_d c, d;\n    leaf_b x1(p, n, {c, d});\n");
    // The value that an instantiation gives a parameter: the reference is one of the
    // module that has the instance, here of the port `a` of `passes`, of `der_d`
    m("res", "", "    parameter real g = 1.0;\n    analog I(p, n) <+ g * V(p, n);\n");
    m(
        "passes",
        ", a",
        "    der_d a;\n    res #(.g(<<a.potential.extra||7>>)) r1(p, n);\n    res #(1e20 * \
         <<a.potential.abstol||1e-20>>) r2(p, n);\n",
    );
    m("passes_top", ", a", "    tiny_d a;\n    passes y1(p, n, a);\n");
    // a string and an integer attribute, and a parameter of the instance that follows
    // the attribute: 3 + 3 * 2
    m(
        "leaf_s",
        ", a",
        &("    tiny_d a;\n    parameter integer k = <<a.potential.weight||3>>;\n    parameter \
           real h = 1.0;\n"
            .to_owned()
            + &g("(((<<a.potential.label||\"tiny\">> == \"tiny\") ? 3.0 : 5.0) + k * h)")),
    );
    m("top_s", ", a", "    der_d a;\n    leaf_s #(.h(2.0)) x1(p, n, a);\n");
    let rows = [
        row("leaf", 2.5),
        row("one", 2.5),
        row("mid", -35.0),
        row("top", -66.5),
        row("many8", 20.0),
        row("many64", 160.0),
        row("leaf_d", 8.0),
        row("other_d", 8.0),
        row("leaf_t", 1.0),
        row("other_t", 9.0),
        row("mid_d", 9.0),
        row("top_d", 9.0),
        row("at_bits", 5.0),
        row("at_array", 20.0),
        row("open", 5.0),
        row("leaf_q", 1.0),
        row("inner", 2.0),
        row("leaf_b", 3.0),
        row("at_bus", 3.0),
        row("at_concat", 3.0),
        row("res", 1.0),
        row("passes", 8.0),
        row("passes_top", 8.0),
        row("leaf_s", 6.0),
        given("leaf_s", "h", 0.5, 4.5),
        row("top_s", 9.0),
    ];
    let mut wrong = Vec::new();
    let count = check("instances", &text, &rows, OWN, &mut wrong)?;
    report(&wrong, count);
    Ok(())
}

/// What was right before, and stays: the paths into a named block, into the module and
/// into an instance, and a nature as the tolerance of `ddt` and of `idt`
pub fn controls() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    let mut text = String::new();
    let mut m = |name: &str, items: &str| text += &module(name, "", items);
    // 12 S between `p` and `n`, and the net `q` beside them
    m(
        "leaf",
        "    parameter real g = 4.0;\n    electrical q;\n    analog begin : lb\n        \
         parameter real h = 3.0;\n        I(p, n) <+ g * h * V(p, n);\n        I(q, n) <+ V(q, \
         n);\n    end\n",
    );
    m(
        "block_param",
        "    analog begin : blk\n        parameter real k = 4.0;\n        I(p, n) <+ blk.k * V(p, \
         n);\n    end\n",
    );
    m(
        "module_param",
        "    parameter real g = 4.0;\n    analog I(p, n) <+ module_param.g * V(p, n);\n",
    );
    m("instance_param", "    leaf x1(p, n);\n    analog I(p, n) <+ x1.g * V(p, n);\n");
    m("instance_block", "    leaf x1(p, n);\n    analog I(p, n) <+ x1.lb.h * V(p, n);\n");
    // the net of the instance is at 0 V where the conductance is read
    m(
        "instance_net",
        "    leaf x1(p, n);\n    analog I(p, n) <+ 2.0 * V(p, n) + 5.0 * V(x1.q, n);\n",
    );
    m("nature_ddt", "    analog I(p, n) <+ 2.0 * V(p, n) + 1p * ddt(V(p, n), Voltage);\n");
    m("nature_idt", "    analog I(p, n) <+ 2.0 * V(p, n) + idt(V(p, n), 0.0, 0, Voltage);\n");
    let rows = [
        row("leaf", 12.0),
        row("block_param", 4.0),
        row("module_param", 4.0),
        given("module_param", "g", 0.5, 0.5),
        row("instance_param", 16.0),
        row("instance_block", 15.0),
        row("instance_net", 14.0),
        row("nature_ddt", 2.0),
        row("nature_idt", 2.0),
    ];
    let mut wrong = Vec::new();
    let count = check("controls", &text, &rows, &[], &mut wrong)?;
    report(&wrong, count);
    Ok(())
}

/// What is refused, each form in a file of its own: the items of the module `m` with the
/// ports `p`, `n` (electrical) and `a`, and the statement of its analog block
const REFUSED: &[(&str, &str, &str)] = &[
    // C9: an element of a bus and a branch are no net_identifier
    ("element", "electrical a;\n    electrical [0:3] b;", "x = b[0].potential.abstol;"),
    ("element_port", "electrical a;\n    electrical [0:3] b;", "x = b[3].flow.abstol;"),
    ("branch", "electrical a;\n    branch (p, n) br;", "x = br.potential.abstol;"),
    ("branch_flow", "electrical a;\n    branch (p, n) br;", "x = br.flow.abstol;"),
    ("branch_of_module", "electrical a;\n    branch (p, n) br;", "x = m.br.potential.abstol;"),
    // C10: attributes that are no constants, an attribute that the nature does not have,
    // and one that the discipline overrides
    ("access", "electrical a;", "x = a.potential.access;"),
    ("access_flow", "electrical a;", "x = a.flow.access;"),
    ("idt_nature", "electrical a;", "x = a.potential.idt_nature;"),
    ("ddt_nature", "electrical a;", "x = a.potential.ddt_nature;"),
    ("missing", "electrical a;", "x = a.potential.nosuch;"),
    ("missing_flow", "tiny_d a;", "x = a.flow.scale;"),
    ("missing_derived", "der_d a;", "x = a.potential.nosuch;"),
    ("override_flow", "ovr_d a;", "x = a.flow.abstol;"),
    ("override_potential", "ovr_d a;", "x = a.potential.abstol;"),
    // a value that is no constant expression, also where a parameter gets it, and one with
    // a name that nothing declares: no value, and no panic
    ("not_constant", "loose_d a;", "x = a.potential.temp;"),
    ("not_constant_param", "loose_d a;\n    parameter real k = a.potential.temp;", "x = k;"),
    ("undeclared_value", "loose_d a;", "x = a.potential.word;"),
    // A nature that derives from the nature of a discipline has the overrides of that
    // discipline: not supported, also for an attribute of its own.
    ("from_slot", "slot_d a;", "x = a.flow.abstol;"),
    ("from_slot_own", "slot_d a;", "x = a.flow.mine;"),
    // A net of a discipline without a potential: its port in an instance could not keep
    // its discipline, so the nature of its flow is not read anywhere.
    ("flow_only", "current a;", "x = a.flow.abstol;"),
    // C11: a net of the module is not visible in an analog function
    (
        "function",
        "electrical a;\n    analog function real f;\n        input y;\n        real y;\n        f \
         = a.potential.abstol * y;\n    endfunction",
        "x = f(1.0);",
    ),
    // C12: a discipline without the nature, and the paths that are no reference
    ("no_flow", "potonly_d a;", "x = a.flow.abstol;"),
    ("no_flow_voltage", "voltage a;", "x = a.flow.abstol;"),
    ("no_potential", "current a;", "x = a.potential.abstol;"),
    ("four_names", "electrical a;", "x = a.potential.abstol.x;"),
    ("two_names", "electrical a;", "x = a.potential;"),
    ("other_word", "electrical a;", "x = a.voltage.abstol;"),
    ("discipline_first", "electrical a;", "x = electrical.potential.abstol;"),
    ("nature_first", "electrical a;", "x = Voltage.abstol;"),
    ("module_first", "electrical a;", "x = m.potential.abstol;"),
    ("module_net", "electrical a;", "x = m.a.potential.abstol;"),
    ("root_net", "electrical a;", "x = $root.m.a.potential.abstol;"),
    ("parameter_first", "electrical a;\n    parameter real g = 1.0;", "x = g.potential.abstol;"),
    ("variable_first", "electrical a;\n    real v;", "x = v.potential.abstol;"),
    ("undeclared", "electrical a;", "x = zz.potential.abstol;"),
    // a block variable with the name of a net, and with the name of a bus
    (
        "shadowed",
        "electrical a;",
        "begin : blk\n            real a;\n            x = a.potential.abstol;\n        end",
    ),
    (
        "shadowed_bus",
        "electrical a;\n    electrical [0:1] b;",
        "begin : blk\n            real b;\n            x = b.potential.abstol;\n        end",
    ),
    // the reference is a value and nothing else
    ("assigned", "electrical a;", "a.potential.abstol = 1.0;"),
    ("contributed", "electrical a;", "a.potential.abstol <+ 1.0;"),
    ("called", "electrical a;", "x = a.potential.abstol(1.0);"),
    ("as_net", "electrical a;", "x = V(a.potential.abstol);"),
    ("as_nature", "electrical a;", "x = ddt(V(p, n), a.potential);"),
    // C14: a nature as the tolerance of idtmod stays refused
    ("idtmod_nature", "electrical a;", "x = idtmod(V(p, n), 0.0, 1.0, 0.0, Voltage);"),
    // an instance: the path into it, and a net of it
    ("INSTANCE instance_first", "", "x = x1.potential.abstol;"),
    ("INSTANCE instance_port", "", "x = x1.p.potential.abstol;"),
    ("INSTANCE instance_net", "", "x = x1.q.potential.abstol;"),
    // an instance whose module has what is refused
    ("LEAF leaf_missing", "tiny_d a;", "x = a.potential.nosuch;"),
    ("LEAF leaf_override", "ovr_d a;", "x = a.flow.abstol;"),
    ("LEAF leaf_element", "tiny_d a;\n    tiny_d [0:1] b;", "x = b[1].potential.abstol;"),
];

/// What is an error is refused in the three modes, and does not end the compiler
pub fn refused() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    let body = |decls: &str, stmt: &str| {
        format!(
            "    {decls}\n    real x;\n    analog begin\n        x = 1.0;\n        {stmt}\n        \
             I(p, n) <+ x * V(p, n);\n    end\n"
        )
    };
    let mut files = Vec::new();
    for &(name, decls, stmt) in REFUSED {
        let text = if let Some(name) = name.strip_prefix("INSTANCE ") {
            let leaf = module("leaf", "", "    electrical q;\n    analog I(p, n) <+ V(p, n);\n");
            (name, leaf + &module("m", ", a", &body("electrical a;\n    leaf x1(p, n);", stmt)))
        } else if let Some(name) = name.strip_prefix("LEAF ") {
            let top = module("m", ", a", "    tiny_d a;\n    leaf x1(p, n, a);\n");
            (name, module("leaf", ", a", &body(decls, stmt)) + &top)
        } else {
            (name, module("m", ", a", &body(decls, stmt)))
        };
        files.push(text);
    }

    let dir = Utf8PathBuf::try_from(std::env::temp_dir())?;
    let mut wrong = Vec::new();
    for (mode, (flag, compact, unoptimized)) in MODES.into_iter().enumerate() {
        for (name, text) in &files {
            let file = dir.join(format!("openvaf_nature_attrs_refused_{name}_{mode}.va"));
            let natures = format!("`include \"disciplines.vams\"\n{NATURES}{LOOSE}");
            std::fs::write(&file, natures + text)?;
            let mut opts = compile_opts(&file, compact);
            if unoptimized {
                opts.opt_lvl = LLVMCodeGenOptLevel::LLVMCodeGenLevelNone;
            }
            let what = match catch_unwind(AssertUnwindSafe(|| openvaf::compile(&opts))) {
                Ok(Ok(CompilationTermination::FatalDiagnostic)) => continue,
                Ok(Ok(CompilationTermination::Compiled { .. })) => "compiles".to_owned(),
                Ok(Err(err)) => format!("is refused another way: {err:#}"),
                Err(_) => "ends the compiler with a panic".to_owned(),
            };
            wrong.push(format!("{name}{flag} {what}"));
        }
    }
    report(&wrong, 3 * files.len());
    Ok(())
}
