//! Attribute instances inside expressions and in front of port connections.
//!
//! "An attribute_instance can appear in the Verilog-AMS description as a prefix attached to
//! a declaration, a module item, a statement, or a port connection. It can appear as a
//! suffix to an operator or a Verilog-AMS function name in an expression." (Verilog-AMS
//! 2023, 2.9). In an expression it stands behind a unary operator, behind a binary operator,
//! behind the `?` of a conditional ("expression1 ? { attribute_instance } expression2 :
//! expression3", Syntax 4-1) and behind the name of a function in a call
//! ("analog_function_identifier { attribute_instance } ( analog_expression { ,
//! analog_expression } )", Syntax 4-6); at a port connection in front of it
//! ("ordered_port_connection ::= { attribute_instance } [ expression ]",
//! "named_port_connection ::= { attribute_instance } . port_identifier ( [ expression ] )",
//! Syntax 2-9).
//!
//! Such an attribute instance has no effect. Before (compiler `942d75de`) each of them was
//! a syntax error.
//!
//! Each file is compiled beside its twin, the same text without these attribute instances
//! and without the blank behind each, without `-s`, with it and with `-O 0`. The two are
//! compiled one after the other from a file of one name, because a library has the name of
//! its file: the library of the file is the library of its twin, byte for byte. Its modules
//! have the conductance that is worked out by hand. What is refused, with its message and
//! its place, is in the UI tests `attr_instance_*.va`.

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

/// An attribute instance as it is marked in the text of a test, see [`texts`]
const K: &str = "#[(* k *) ]#";

/// `text`, in which the attribute instances of the test stand between `#[` and `]#`, each
/// with the blank behind it, with them, and its twin without them
fn texts(text: &str) -> (String, String) {
    let (mut with, mut without) = (String::new(), String::new());
    let mut rest = text;
    while let Some((before, behind)) = rest.split_once("#[") {
        let (attribute, behind) = behind.split_once("]#").expect("a marked text ends with ]#");
        with += before;
        with += attribute;
        without += before;
        rest = behind;
    }
    (with + rest, without + rest)
}

/// The library of `text`, compiled in the mode `mode` of [`MODES`] from the file of the
/// case `case`, and where it is: an `Err` says why there is none
fn library(
    case: &str,
    text: &str,
    mode: usize,
) -> Result<std::result::Result<(Vec<u8>, Utf8PathBuf), String>> {
    let (_, compact, unoptimized) = MODES[mode];
    let file = Utf8PathBuf::try_from(std::env::temp_dir())?
        .join(format!("openvaf_attr_instances_{case}_{mode}.va"));
    std::fs::write(&file, format!("`include \"disciplines.vams\"\n{text}"))?;
    let mut opts = compile_opts(&file, compact);
    if unoptimized {
        opts.opt_lvl = LLVMCodeGenOptLevel::LLVMCodeGenLevelNone;
    }
    Ok(match catch_unwind(AssertUnwindSafe(|| openvaf::compile(&opts))) {
        Ok(Ok(CompilationTermination::Compiled { lib_file })) => {
            Ok((std::fs::read(&lib_file)?, lib_file))
        }
        Ok(Ok(CompilationTermination::FatalDiagnostic)) => Err("is refused".to_owned()),
        Ok(Err(err)) => Err(format!("is refused: {err:#}")),
        Err(_) => Err("ends the compiler with a panic".to_owned()),
    })
}

/// The current into the first node of an instance of `desc` with 1 V there and 0 V at
/// every other node: the conductance from that node to the others
fn conductance(desc: &'static OsdiDescriptor) -> Result<f64> {
    let model = desc.new_model();
    model.process_params()?;
    let mut instance = model.new_instance();
    let mut sim = instance.mock_simulation(&model, desc.num_terminals, 300.0)?;
    let nodes: Vec<&'static str> =
        sim.nodes.iter().copied().filter(|node| *node != "gnd").collect();
    for (k, node) in nodes.iter().enumerate() {
        sim.set_voltage(node, f64::from(u8::from(k == 0)));
    }
    instance.eval(&model, &mut sim, EvalFlags::ANALYSIS_DC | EvalFlags::INITIAL_STEP);
    instance.load_dae(&model, &mut sim);
    Ok(sim.read_residual(nodes[0]).0)
}

fn close(found: f64, hand: f64) -> bool {
    (found - hand).abs() <= 1e-12 * hand.abs()
}

/// The file `text` of the case `case` against its twin, in the three modes: both compile,
/// to the same bytes, and each module of `rows` has the conductance in siemens that is
/// worked out by hand. With `alike` the two may also be refused, with the same words. What
/// is not as expected goes to `wrong`. Returns the number of checks.
fn check(
    case: &str,
    text: &str,
    rows: &[(&str, f64)],
    alike: bool,
    wrong: &mut Vec<String>,
) -> Result<usize> {
    let (text, twin) = texts(text);
    let mut count = 0;
    for (mode, (flag, ..)) in MODES.into_iter().enumerate() {
        count += 1;
        // the twin first: the library that stays in the file is that of the text
        let twin = library(case, &twin, mode)?;
        let lib_file = match (library(case, &text, mode)?, twin) {
            (Ok((bytes, lib_file)), Ok((twin, _))) if bytes == twin => lib_file,
            (Ok((bytes, _)), Ok((twin, _))) => {
                wrong.push(format!(
                    "{case}{flag}: a library of {} bytes, which is not that of its twin of {} \
                     bytes",
                    bytes.len(),
                    twin.len()
                ));
                continue;
            }
            (Err(why), Err(twin)) if alike && why == twin => continue,
            (Err(why), Ok(_)) => {
                wrong.push(format!("{case}{flag}: the file {why}; its twin compiles"));
                continue;
            }
            (Ok(_), Err(why)) => {
                wrong.push(format!("{case}{flag}: the file compiles; its twin {why}"));
                continue;
            }
            (Err(why), Err(twin)) => {
                wrong.push(format!("{case}{flag}: the file {why}; its twin {twin}"));
                continue;
            }
        };
        if rows.is_empty() {
            continue;
        }
        let libs = unsafe { load_osdi_lib(&lib_file)? };
        for &(module, hand) in rows {
            count += 1;
            let Some(desc) = libs.iter().find(|desc| unsafe { osdi_str(desc.name) } == module)
            else {
                wrong.push(format!("{case}{flag}: no module {module}"));
                continue;
            };
            match conductance(desc) {
                Ok(found) if close(found, hand) => (),
                Ok(found) => wrong
                    .push(format!("{case}{flag}: {module} has {found:e} S, by hand {hand:e} S")),
                Err(err) => wrong.push(format!("{case}{flag}: {module}: {err:?}")),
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

/// The analog function of the modules of the tests
const ADD: &str =
    "    analog function real add;\n        input u, v;\n        real u, v;\n        \
                   add = u + v;\n    endfunction\n";

/// The module `name` with the ports `p` and `n`, the parameters `b` (2 mS), `c` (3 mS), `d`
/// (4 mS), `i` (6) and `j` (3), the function `add` and the items `items`
fn module(name: &str, items: &str) -> String {
    format!(
        "module {name}(p, n);\n    inout p, n;\n    electrical p, n;\n    parameter real b = 2m, \
         c = 3m, d = 4m;\n    parameter integer i = 6, j = 3;\n{ADD}{items}endmodule\n"
    )
}

/// The module `name` of [`module`] with the conductance `value` between its ports
fn valued(name: &str, value: &str) -> String {
    module(name, &format!("    analog I(p, n) <+ ({value}) * V(p, n);\n"))
}

/// Every place of an attribute instance in an expression: behind each unary and each
/// binary operator, behind the `?` of a conditional and behind the name of a function in a
/// call (an analog function, a built-in function, a filter and an access function, also
/// that of the target of a contribution); in the value and in the range of a parameter, in
/// the first value of a variable, in the statements of the analog block, in an analog
/// function and in the head of a loop on a genvar
pub fn places() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    let mut text = String::new();
    let mut rows: Vec<(&str, f64)> = Vec::new();
    let mut m = |name: &'static str, value: &str, hand: f64| {
        text += &valued(name, &value.replace('@', K));
        rows.push((name, hand));
    };
    // "unary_operator { attribute_instance } primary"
    m("unary_minus", "- @b", -2e-3);
    m("unary_plus", "+ @b", 2e-3);
    m("unary_not", "(! @(i - 6)) * b", 2e-3);
    m("unary_bitneg", "(~ @i) * b", -14e-3);
    // "expression binary_operator { attribute_instance } expression"
    m("plus", "b + @c", 5e-3);
    m("minus", "b - @c", -1e-3);
    m("mul", "b * @c", 6e-6);
    m("div", "b / @c", 2e-3 / 3e-3);
    m("power", "b ** @2", 4e-6);
    m("modulo", "(i % @4) * b", 4e-3);
    m("lt", "((b < @c) + 2) * d", 12e-3);
    m("le", "((b <= @c) + 2) * d", 12e-3);
    m("gt", "((b > @c) + 2) * d", 8e-3);
    m("ge", "((b >= @c) + 2) * d", 8e-3);
    m("eq", "((b == @c) + 2) * d", 8e-3);
    m("ne", "((b != @c) + 2) * d", 12e-3);
    m("land", "((i && @j) + 2) * d", 12e-3);
    m("lor", "((i || @0) + 2) * d", 12e-3);
    m("band", "(i & @j) * b", 4e-3);
    m("bor", "(i | @j) * b", 14e-3);
    m("bxor", "(i ^ @j) * b", 10e-3);
    m("bxnor", "(i ~^ @j) * b", -12e-3);
    m("bxnor2", "(i ^~ @j) * b", -12e-3);
    m("shl", "(i << @j) * b", 96e-3);
    m("shr", "(i >> @1) * b", 6e-3);
    // "expression1 ? { attribute_instance } expression2 : expression3"
    m("cond_then", "(b < c) ? @c : d", 3e-3);
    m("cond_else", "(b > c) ? @c : d", 4e-3);
    // "analog_function_identifier { attribute_instance } ( ... )", and the functions that
    // are called the same way
    m("call_user", "add @(b, c)", 5e-3);
    m("call_user_in_arg", "add(add @(b, c), d)", 9e-3);
    m("call_sin", "sin @(b)", 2e-3_f64.sin());
    m("call_pow", "pow @(b, 2)", 4e-6);
    m("call_max", "max @(b, c)", 3e-3);
    m("call_limexp", "limexp @(b)", 2e-3_f64.exp());
    // more than one at a place, and more than one place in an expression
    m("two_at_once", "b + @@c", 5e-3);
    m("three_places", "(b + @c) * @(- @d)", -20e-6);
    drop(m);
    let mut m = |name: &'static str, items: &str, hand: f64| {
        text += &module(name, &items.replace('@', K));
        rows.push((name, hand));
    };
    m("access_value", "    analog I(p, n) <+ b * V @(p, n);\n", 2e-3);
    m("access_target", "    analog I @(p, n) <+ b * V(p, n);\n", 2e-3);
    m("access_both", "    analog flow @(p, n) <+ b * potential @(p, n);\n", 2e-3);
    m("filter", "    analog I(p, n) <+ b * V(p, n) + 1n * ddt @(V @(p, n));\n", 2e-3);
    // where a constant stands
    m(
        "constants",
        "    parameter real g = b + @c from [0 : - @-1];\n    localparam real h = b * @2;\n    \
         real v = c + @d;\n    analog I(p, n) <+ (g + h + v) * V(p, n);\n",
        16e-3,
    );
    // in the statements of the analog block
    m(
        "statements",
        "    real x, y, z;\n    integer q;\n    analog begin\n        if (b < @c)\n            x \
         = d;\n        else\n            x = 0.0;\n        case (i + @0)\n            6: y = \
         b;\n            default: y = 0.0;\n        endcase\n        z = 0.0;\n        for (q = \
         0; q < @3; q = q + @1)\n            z = z + @b;\n        I(p, n) <+ (x + y + z) * \
         V(p, n);\n    end\n",
        12e-3,
    );
    // in an analog function
    m(
        "in_function",
        "    analog function real twice;\n        input u;\n        real u;\n        twice = 2 \
         * @u + @(- @u) + add @(u, 0.0);\n    endfunction\n    analog I(p, n) <+ twice(b) * \
         V(p, n);\n",
        4e-3,
    );
    // in the head of a loop on a genvar: two passes
    m(
        "genvar_loop",
        "    genvar q;\n    analog begin\n        for (q = 0; q < @2; q = q + @1)\n            \
         I(p, n) <+ b * V(p, n);\n    end\n",
        4e-3,
    );
    drop(m);

    let mut wrong = Vec::new();
    let count = check("places", &text, &rows, false, &mut wrong)?;
    report(&wrong, count);
    Ok(())
}

/// One, 8 and 64 attribute instances in one expression and in the statements of a module,
/// and attributes with values of each type and of every size (which are not read)
pub fn many() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    let mut text = String::new();
    let mut rows: Vec<(String, f64)> = Vec::new();
    for n in [1usize, 8, 64] {
        // b + b + ... + b, with an attribute instance behind each operator
        let sum = vec!["b"; n + 1].join(&format!(" + {K}"));
        text += &valued(&format!("sum{n}"), &sum);
        rows.push((format!("sum{n}"), 2e-3 * (n + 1) as f64));
        let stmts: String = (0..n)
            .map(|k| match k % 4 {
                0 => format!("        x = x + {K}b;\n"),
                1 => format!("        x = add {K}(x, b);\n"),
                2 => format!("        x = (x > 0) ? {K}x + b : x;\n"),
                _ => format!("        x = x - {K}(- {K}b);\n"),
            })
            .collect();
        text += &module(
            &format!("stmts{n}"),
            &format!(
                "    real x;\n    analog begin\n        x = 0.0;\n{stmts}        I(p, n) <+ x * \
                 V(p, n);\n    end\n"
            ),
        );
        rows.push((format!("stmts{n}"), 2e-3 * n as f64));
    }
    let values = [
        ("real_tiny", "#[(* k = 1e-30 *) ]#"),
        ("real_one", "#[(* k = 1.0 *) ]#"),
        ("real_huge", "#[(* k = 1e30 *) ]#"),
        ("integer", "#[(* k = 7 *) ]#"),
        ("integer_max", "#[(* k = 2147483647 *) ]#"),
        ("string", "#[(* k = \"cla\" *) ]#"),
        ("string_long", "#[(* k = \"a longer text, with blanks *) and (* in it\" *) ]#"),
        ("list", "#[(* k = -1, m = 2.5k, q = \"s\", r *) ]#"),
        ("expression", "#[(* k = (b + c) * 2 *) ]#"),
        // the value of an attribute is not read: a name in it is not looked up
        ("unknown_name", "#[(* k = nosuch *) ]#"),
        ("empty", "#[(* *) ]#"),
    ];
    for (name, attribute) in values {
        text += &valued(&format!("value_{name}"), &format!("b + {attribute}c"));
        rows.push((format!("value_{name}"), 5e-3));
    }
    let rows: Vec<(&str, f64)> = rows.iter().map(|(name, hand)| (name.as_str(), *hand)).collect();

    let mut wrong = Vec::new();
    let count = check("many", &text, &rows, false, &mut wrong)?;
    report(&wrong, count);
    Ok(())
}

/// A module with an attribute instance at each place of an expression, with the conductance
/// 1 / `r` between its ports
const LEAF: &str = "module leaf(p, n);\n    inout p, n;\n    electrical p, n;\n    parameter real \
                    r = 1k;\n    analog function real add;\n        input u, v;\n        real u, \
                    v;\n        add = u + #[(* k *) ]#v;\n    endfunction\n    real g;\n    analog \
                    begin\n        g = add #[(* k *) ]#(1.0, 0.0) / r;\n        g = g + #[(* k \
                    *) ]#(- #[(* k *) ]#g) + #[(* k = g *) ]#g;\n        g = (g > 0) ? #[(* k \
                    *) ]#g : 0.0;\n        I #[(* k *) ]#(p, n) <+ g * V #[(* k *) ]#(p, n);\n    \
                    end\nendmodule\n";

/// Attribute instances in front of port connections, by order and by name, in front of a
/// port that is left open and in the value that an instantiation gives a parameter; and
/// attribute instances in the expressions of modules that are instantiated, one, two and
/// three levels down, with 8 and 64 instances: the instance is what it is without them
pub fn instances() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    let head = "    inout p, n;\n    electrical p, n;\n";
    let mut text = LEAF.to_owned();
    // one level: by order, by name, an open port, the values of parameters
    text += &format!(
        "module leaf3(p, n, o);\n    inout p, n, o;\n    electrical p, n, o;\n    analog I(p, \
         n) <+ 1m * V(p, n);\nendmodule\n\
         module ordered(p, n);\n{head}    leaf x1({K}p, {K}{K}n);\nendmodule\n\
         module named(p, n);\n{head}    leaf x1(#[(* k = \"s\" *) ]#.p(p), #[(* m, q = 2 *) \
         ]#.n(n));\nendmodule\n\
         module open(p, n);\n{head}    leaf3 x1(p, n, {K});\nendmodule\n\
         module open_named(p, n);\n{head}    leaf3 x1(.p(p), .n(n), {K}.o());\nendmodule\n\
         module value(p, n);\n{head}    leaf #(.r(1k + {K}1k)) x1(p, n);\nendmodule\n\
         module value_ordered(p, n);\n{head}    leaf #(- {K}-4k) x1(p, n);\nendmodule\n\
         module array(p, n);\n{head}    leaf x[0:1]({K}p, {K}n);\nendmodule\n"
    );
    // two and three levels
    text += &format!(
        "module mid(p, n);\n{head}    leaf #(.r(2k + {K}0)) x1({K}p, n);\n    leaf x2({K}.p(p), \
         {K}.n(n));\nendmodule\n\
         module two(p, n);\n{head}    mid y1({K}p, n), y2(p, {K}n);\nendmodule\n\
         module three(p, n);\n{head}    two z1({K}p, {K}n);\n    leaf x1(p, n);\nendmodule\n"
    );
    // 8 and 64 instances
    for n in [8usize, 64] {
        let units: Vec<String> = (0..n).map(|k| format!("x{k}({K}p, {K}n)")).collect();
        text +=
            &format!("module many{n}(p, n);\n{head}    leaf {};\nendmodule\n", units.join(", "));
    }
    let rows = [
        ("leaf", 1e-3),
        ("ordered", 1e-3),
        ("named", 1e-3),
        ("open", 1e-3),
        ("open_named", 1e-3),
        ("value", 0.5e-3),
        ("value_ordered", 0.25e-3),
        ("array", 2e-3),
        ("mid", 1.5e-3),
        ("two", 3e-3),
        ("three", 4e-3),
        ("many8", 8e-3),
        ("many64", 64e-3),
    ];
    let mut wrong = Vec::new();
    let mut count = check("instances", &text, &rows, false, &mut wrong)?;

    // What the flattening reads from the text of an instantiated module, with an attribute
    // instance behind the name of the function: the flow into a port, an access with a
    // bit of a bus port, a function of the instance.
    let reads = format!(
        "module port_flow(p, n);\n{head}    (* desc = \"the flow into p\" *) real ip;\n    analog \
         begin\n        I(p, n) <+ 1m * V(p, n);\n        ip = I {K}(<p>);\n    \
         end\nendmodule\n\
         module bits(q, n);\n    inout [0:1] q;\n    inout n;\n    electrical [0:1] q;\n    \
         electrical n;\n    analog begin\n        I {K}(q[0], n) <+ 1m * V {K}(q[0], n);\n        \
         I(q[1], n) <+ 2m * V {K}(q[1], n);\n    end\nendmodule\n\
         module reads(p, n);\n{head}    port_flow x1(p, n);\n    bits x2({{p, p}}, n);\n    leaf \
         x3(p, n);\nendmodule\n"
    );
    count += check("instances_reads", &format!("{LEAF}{reads}"), &[], false, &mut wrong)?;

    // A transition filter without a rise time in a module that follows another
    // `default_transition than the module with its instance is refused, with the attribute
    // instance as without it
    let filter = format!(
        "`default_transition 1n\nmodule filter(p, n);\n{head}    analog I(p, n) <+ transition \
         {K}(1m) * V(p, n);\nendmodule\n`default_transition 2n\nmodule follows(p, n);\n{head}    \
         filter x1(p, n);\nendmodule\n"
    );
    count += check("instances_filter", &filter, &[], true, &mut wrong)?;
    report(&wrong, count);
    Ok(())
}

/// The examples of the standard, as it prints them: Examples 6 to 8 of 2.9 ("To attach an
/// attribute to an operator", "to a Verilog function call", "to a conditional operator")
/// and the port connections of E.3.2.1, each in a module of the test. `resistor` and `vcvs`
/// are no modules of the standard: they are written here, `vcvs` with the disciplines that
/// the attributes of the example name.
pub fn standard() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    let mut text = String::new();
    let mut rows: Vec<(&str, f64)> = Vec::new();
    let mut m = |name: &'static str, stmt: &str, hand: f64| {
        text += &module(
            name,
            &format!(
                "    real a;\n    analog begin\n        {stmt}\n        I(p, n) <+ a * V(p, \
                 n);\n    end\n"
            ),
        );
        rows.push((name, hand));
    };
    m("example6", "a = b + #[(* mode = \"cla\" *) ]#c;", 5e-3);
    m("example7", "a = add #[(* mode = \"cla\" *) ]#(b, c);", 5e-3);
    m("example8", "a = b ? #[(* no_glitch *) ]#c : d;", 3e-3);
    drop(m);
    text += "module resistor(p, n);\n    inout p, n;\n    electrical p, n;\n    parameter real r \
             = 1;\n    analog V(p, n) <+ r * I(p, n);\nendmodule\n\
             module vcvs(p, n, ps, ns);\n    inout p, n, ps, ns;\n    electrical p, n;\n    \
             rotational_omega ps, ns;\n    parameter real gain = 1;\n    analog V(p, n) <+ gain \
             * Omega(ps, ns);\nendmodule\n\
             module ports;\n    electrical node1, node2;\n    resistor #(.r(1k)) r3\n        \
             (#[(* port_discipline=\"rotational\" *) ]#node1,\n         #[(* \
             port_discipline=\"rotational\" *) ]#node2);\nendmodule\n\
             module motor;\n    electrical n1, gnd_e;\n    rotational_omega shaft1, gnd_rot;\n    \
             (* port_discipline=\"electrical\" *) vcvs #(.gain(1.45e-3))\n        motor1 (n1, \
             gnd_e,\n            #[(* port_discipline=\"rotational_omega\" *) ]#shaft1,\n            \
             #[(* port_discipline=\"rotational_omega\" *) ]#gnd_rot);\nendmodule\n";

    let mut wrong = Vec::new();
    let count = check("standard", &text, &rows, false, &mut wrong)?;
    report(&wrong, count);
    Ok(())
}

/// Controls, which hold with the compiler before as well: a text without a marked attribute
/// instance is compiled twice to the same bytes, and an attribute instance in front of a
/// declaration, of a statement and of an instantiation, where it stood before, leaves the
/// library as it is without it
pub fn controls() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    let mut wrong = Vec::new();
    let plain = valued("plain", "b + c");
    let mut count = check("controls_twice", &plain, &[("plain", 5e-3)], false, &mut wrong)?;
    let prefixes = format!(
        "{}{}module top(p, n);\n    inout p, n;\n    electrical p, n;\n    #[(* k = 1 + 2, m = \
         \"s\" *) ]#prefixed x1(p, n);\nendmodule\n",
        module(
            "prefixed",
            "    #[(* k *) ]#real x;\n    #[(* k = nosuch *) ]#parameter real e = 1m;\n    analog \
             begin\n        #[(* k = 1.5 *) ]#x = b + c;\n        #[(* k *) ]#I(p, n) <+ (x + e) \
             * V(p, n);\n    end\n"
        ),
        plain,
    );
    let rows = [("prefixed", 6e-3), ("plain", 5e-3), ("top", 6e-3)];
    count += check("controls_prefixes", &prefixes, &rows, false, &mut wrong)?;
    report(&wrong, count);
    Ok(())
}
