//! The first value of a variable of the module that calls an analog function, and a
//! variable in a constant.
//!
//! "| real_identifier = constant_expression" (Verilog-AMS 2023, Syntax 3-1): the first
//! value of a variable is a constant expression, and "| constant_analog_function_call" is
//! a "constant_primary" (A.8.4): "analog_function_identifier { attribute_instance } (
//! constant_expression { , constant_expression } )". So `real y = f(1.0);` is the standard's
//! text, whatever the function has: a loop, a variable of its own that it reads first.
//!
//! A call in a first value starts with the first values of the variables of its function
//! ("Real variables are initialized to zero (0) at the start of a simulation.", 3.2), as a
//! call in a parameter's value does: the same constant expression has the same value in a
//! parameter and in a variable. The standard does not say whether a variable of an analog
//! function keeps its value from one call to the next; this is the compiler's rule. And a
//! call in a first value changes nothing that a call in the analog block sees.
//!
//! Before, a loop in such a function ended the compiler (`assertion failed:
//! cx.func.validate()`), a variable that the function reads first did so too (`called
//! Option::unwrap() on a None value`) unless the analog block called the function as well,
//! and then the second call of a first value saw what the first one left (`f(2.0) + 10.0 *
//! f(2.0)` with `t = t + 1.0; f = x * t;` was 42, and 22 in a parameter). With `-s` and a
//! variable that is kept the compiler ended with `HiddenStateInit(..) depends on the
//! operating point`.
//!
//! The list of "constant_primary" has no variable: an element of an array variable, or the
//! array as a whole, in a first value, in the value of a parameter or of a localparam and
//! in a range is the error that the name of a variable is there ([`refused`]; the messages
//! with their places are in the UI tests `first_value_array_variable*.va`). Before, each
//! ended the compiler.
//!
//! Each file is compiled beside its twin, the same text with every first value written as
//! the number that it is by hand, without `-s`, with it and with `-O 0`: the two have the
//! same descriptors, residuals and Jacobian in two evaluations of one instance, and each
//! module has the conductance that is worked out by hand.

use std::panic::{catch_unwind, AssertUnwindSafe};

use camino::Utf8PathBuf;
use mini_harness::Result;
use openvaf::{CompilationTermination, LLVMCodeGenOptLevel};

use crate::load::{load_osdi_lib, osdi_str, EvalFlags, OsdiDescriptor};
use crate::{compile_opts, compiles};

/// Without `-s`, with it, and with `-O 0`: what it is called, `compact`, and whether the
/// code is not optimized
const MODES: [(&str, bool, bool); 3] =
    [("", true, false), (" (-s)", false, false), (" (-O 0)", true, true)];

/// A value that is given to a parameter
#[derive(Clone, Copy, Debug)]
enum Given {
    Real(f64),
    Int(i32),
}

/// A module of a file, the parameter that is given (nothing is given for `None`), and the
/// conductance in siemens that its first port has to the others, worked out by hand: in
/// the first evaluation of an instance, and in its second evaluation, after the first was
/// accepted, without `-s` and with it. With `-s` a variable that the analog block reads
/// before it assigns it keeps its value from one evaluation to the next, and so does such
/// a variable of an analog function.
type Row = (&'static str, Option<(&'static str, Given)>, [f64; 3]);

/// A row whose conductance is the same in every evaluation
const fn row(module: &'static str, hand: f64) -> Row {
    (module, None, [hand, hand, hand])
}

/// [`row`] with a parameter that is given
const fn given(module: &'static str, param: &'static str, value: Given, hand: f64) -> Row {
    (module, Some((param, value)), [hand, hand, hand])
}

/// A function that reads a variable of its own before it assigns it: `x` in a call that
/// starts with the first value of `t`, and `x` times the number of the call where `t` is
/// kept
const F: &str = "    analog function real f;\n        input x;\n        real x;\n        real \
                 t;\n        begin\n            t = t + 1.0;\n            f = x * t;\n        \
                 end\n    endfunction\n";

/// A function with a loop: `n` times `x`
const FL: &str = "    analog function real fl;\n        input x, n;\n        real x;\n        \
                  integer n;\n        integer i;\n        begin\n            fl = 0.0;\n            \
                  for (i = 0; i < n; i = i + 1) fl = fl + x;\n        end\n    endfunction\n";

/// The module `name` with the ports `p` and `n` and the items `items`
fn module(name: &str, items: &str) -> String {
    format!("module {name}(p, n);\n    inout p, n;\n    electrical p, n;\n{items}endmodule\n")
}

/// `text`, in which a first value is written `<<call||number>>`, with the calls, and its
/// twin with the numbers
fn texts(text: &str) -> (String, String) {
    let (mut calls, mut numbers) = (String::new(), String::new());
    let mut rest = text;
    while let Some((before, behind)) = rest.split_once("<<") {
        let (value, behind) = behind.split_once(">>").expect("a first value ends with >>");
        let (call, number) = value.split_once("||").expect("a first value has a call and a number");
        calls += before;
        calls += call;
        numbers += before;
        numbers += number;
        rest = behind;
    }
    (calls + rest, numbers + rest)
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
        .join(format!("openvaf_first_value_{name}_{mode}.va"));
    std::fs::write(&file, format!("`include \"disciplines.vams\"\n{text}"))?;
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
/// `given`, at the first point only: the residual of the first node with 1 V there and
/// 0 V at every other node, which is the conductance to the others.
fn seen(
    desc: &'static OsdiDescriptor,
    given: Option<Option<(&str, Given)>>,
) -> Result<Vec<Vec<f64>>> {
    let model = desc.new_model();
    if let Some(Some((name, value))) = given {
        let id = desc.param_id(name);
        match value {
            Given::Real(value) => model.set_real_param(id, value),
            Given::Int(value) => model.set_int_param(id, value),
        }
    }
    model.process_params()?;
    let mut found = Vec::new();
    let points = if given.is_some() { 1 } else { 3 };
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
        for evaluation in 0..2 {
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

/// The conductance of `desc` in the first and in the second evaluation of one instance
fn conductances(desc: &'static OsdiDescriptor, given: Option<(&str, Given)>) -> Result<[f64; 2]> {
    let found = seen(desc, Some(given))?;
    Ok([found[0][0], found[1][0]])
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

/// The rows `rows` of the modules `libs` (`what` says whose they are), compiled with
/// `flag`: what is not as expected goes to `wrong`. Returns the number of checks.
fn hand_values(
    libs: &'static [OsdiDescriptor],
    what: &str,
    (flag, compact): (&str, bool),
    rows: &[Row],
    wrong: &mut Vec<String>,
) -> Result<usize> {
    for &(module, given, [first, second, second_kept]) in rows {
        let Some(desc) = libs.iter().find(|desc| unsafe { osdi_str(desc.name) } == module) else {
            wrong.push(format!("{what}{flag} has no module {module}"));
            continue;
        };
        let hand = [first, if compact { second } else { second_kept }];
        let found = conductances(desc, given)?;
        for (evaluation, (found, hand)) in found.into_iter().zip(hand).enumerate() {
            if !close(found, hand) {
                wrong.push(format!(
                    "{what}{flag}: {module} with {given:?} has {found:e} S in evaluation {}, by \
                     hand {hand:e} S",
                    evaluation + 1
                ));
            }
        }
    }
    Ok(2 * rows.len())
}

/// The modules of `text` against those of its twin and against `rows`, in the three
/// modes: what is not as expected goes to `wrong`. Returns the number of checks.
fn check(name: &str, text: &str, rows: &[Row], wrong: &mut Vec<String>) -> Result<usize> {
    let (text, twin) = texts(text);
    let mut count = 0;
    for (mode, (flag, compact, _)) in MODES.into_iter().enumerate() {
        // the twin first: it has the hand values with any compiler
        count += 1;
        let twins = match compiled(&format!("{name}_twin"), &twin, mode)? {
            Ok(twins) => twins,
            Err(why) => {
                wrong.push(format!("{name}{flag}: the twin {why}"));
                continue;
            }
        };
        count += hand_values(twins, &format!("the twin of {name}"), (flag, compact), rows, wrong)?;

        count += 1;
        let libs = match compiled(name, &text, mode)? {
            Ok(libs) => libs,
            Err(why) => {
                wrong.push(format!("{name}{flag}: the file {why}"));
                continue;
            }
        };
        count += hand_values(libs, name, (flag, compact), rows, wrong)?;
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
            if format!("{desc:?}") != format!("{other:?}") {
                wrong.push(format!(
                    "{name}{flag}: the descriptor of {module} is\n{desc:?}\nand that of its twin \
                     is\n{other:?}"
                ));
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

/// The module `name` whose conductance is the variable `y` with the first value `value`,
/// behind the items `items`
fn reads_y(name: &str, items: &str, value: &str) -> String {
    module(name, &format!("{items}    real y = {value};\n    analog I(p, n) <+ y * V(p, n);\n"))
}

/// A loop in a function that a first value calls, of every kind
pub fn loops() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    let function = |name: &str, decls: &str, body: &str| {
        format!(
            "    analog function real {name};\n{decls}        begin\n{body}        end\n    \
             endfunction\n"
        )
    };
    let x = "        input x;\n        real x;\n";
    let xn = "        input x, n;\n        real x;\n        integer n;\n";
    let mut text = String::new();
    // a repeat loop in a function without a variable
    text += &reads_y(
        "l_repeat",
        &function("fr", x, "            fr = 0.0;\n            repeat (3) fr = fr + x;\n"),
        "<<fr(1.0)||3.0>>",
    );
    // a for loop of a constant count
    text += &reads_y(
        "l_const",
        &function(
            "fc",
            &format!("{x}        integer i;\n"),
            "            fc = 0.0;\n            for (i = 0; i < 3; i = i + 1) fc = fc + x;\n",
        ),
        "<<fc(1.0)||3.0>>",
    );
    // a bound that is an argument, and one that is a parameter
    text += &reads_y("l_arg", FL, "<<fl(2.5, 4)||10.0>>");
    text += &reads_y(
        "l_param",
        &format!("    parameter integer cnt = 4;\n    parameter real g = 2.5;\n{FL}"),
        "<<fl(g, cnt)||g * cnt>>",
    );
    // an argument in the condition alone, and a loop that break leaves
    let counts = "            fw = 0.0;\n            i = 0;\n            while (i < n) begin\n                \
                  fw = fw + 2.0;\n                i = i + 1;\n            end\n";
    text += &reads_y(
        "l_while",
        &function("fw", "        input n;\n        integer n;\n        integer i;\n", counts),
        "<<fw(2)||4.0>>",
    );
    let breaks =
        "            fb = 0.0;\n            i = 0;\n            while (1) begin\n                \
                  if (i >= n) break;\n                fb = fb + x;\n                i = i + \
                  1;\n            end\n";
    text += &reads_y(
        "l_break",
        &function("fb", &format!("{xn}        integer i;\n"), breaks),
        "<<fb(1.5, 2)||3.0>>",
    );
    // two loops, one in the other
    let nested =
        "            fn2 = 0.0;\n            for (i = 0; i < 3; i = i + 1)\n                \
                  for (j = 0; j < 2; j = j + 1) fn2 = fn2 + x;\n";
    text += &reads_y(
        "l_nested",
        &function("fn2", &format!("{x}        integer i, j;\n"), nested),
        "<<fn2(1.0)||6.0>>",
    );
    // a loop over an array parameter of the module
    let over = "            fa = 0.0;\n            for (i = 0; i < 3; i = i + 1) fa = fa + x * \
                arr[i];\n";
    text += &reads_y(
        "l_array",
        &format!(
            "    parameter real arr[0:2] = '{{2.0, 4.0, 8.0}};\n{}",
            function("fa", &format!("{x}        integer i;\n"), over)
        ),
        "<<fa(1.0)||14.0>>",
    );
    // a loop that adds to a variable of the function that it reads first
    text += &reads_y(
        "l_unassigned",
        &function(
            "fu",
            &format!("{x}        real t;\n        integer i;\n"),
            "            for (i = 0; i < 3; i = i + 1) t = t + x;\n            fu = t;\n",
        ),
        "<<fu(2.0)||6.0>>",
    );
    // an integer and a string from a loop
    text += &module(
        "l_integer",
        "    analog function integer fi;\n        input n;\n        integer n;\n        integer \
         i;\n        begin\n            fi = 0;\n            for (i = 1; i <= n; i = i + 1) fi = \
         fi + i;\n        end\n    endfunction\n    integer k = <<fi(4)||10>>;\n    analog I(p, n) \
         <+ k * V(p, n);\n",
    );
    text += &module(
        "l_string",
        "    analog function string fs;\n        input n;\n        integer n;\n        integer \
         i;\n        begin\n            fs = \"a\";\n            for (i = 0; i < n; i = i + 1) fs = \
         (fs == \"a\") ? \"b\" : \"a\";\n        end\n    endfunction\n    string s = \
         <<fs(3)||\"b\">>;\n    analog I(p, n) <+ ((s == \"b\") ? 3.0 : 5.0) * V(p, n);\n",
    );
    // the first value of a block's variable and those of an array variable
    text += &module(
        "l_block",
        &format!(
            "{FL}    analog begin : blk\n        real y = <<fl(1.0, 3)||3.0>>;\n        I(p, n) <+ \
             y * V(p, n);\n    end\n"
        ),
    );
    text += &module(
        "l_pattern",
        &format!(
            "{FL}    real w[0:1] = '{{<<fl(1.0, 3)||3.0>>, <<fl(2.0, 2)||4.0>>}};\n    analog I(p, \
             n) <+ (w[0] + w[1]) * V(p, n);\n"
        ),
    );
    let rows = [
        row("l_repeat", 3.0),
        row("l_const", 3.0),
        row("l_arg", 10.0),
        row("l_param", 10.0),
        given("l_param", "cnt", Given::Int(2), 5.0),
        given("l_param", "g", Given::Real(1e30), 4e30),
        given("l_param", "g", Given::Real(1e-30), 4e-30),
        row("l_while", 4.0),
        row("l_break", 3.0),
        row("l_nested", 6.0),
        row("l_array", 14.0),
        row("l_unassigned", 6.0),
        row("l_integer", 10.0),
        row("l_string", 3.0),
        row("l_block", 3.0),
        row("l_pattern", 7.0),
    ];
    let mut wrong = Vec::new();
    let count = check("loops", &text, &rows, &mut wrong)?;
    report(&wrong, count);
    Ok(())
}

/// A function that reads a variable of its own before it assigns it, called by a first
/// value: each call starts with the first values of the function's variables
pub fn function_variables() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    let mut text = String::new();
    text += &reads_y("v_unassigned", F, "<<f(2.0)||2.0>>");
    // two calls in one first value: 2 * 1 + 10 * (2 * 1), and not 2 * 1 + 10 * (2 * 2)
    text += &reads_y("v_twice", F, "<<f(2.0) + 10.0 * f(2.0)||22.0>>");
    // two first values
    text += &module(
        "v_two",
        &format!(
            "{F}    real y = <<f(2.0)||2.0>>;\n    real z = <<f(2.0)||2.0>>;\n    analog I(p, n) \
             <+ (y + 10.0 * z) * V(p, n);\n"
        ),
    );
    // the same constant expression in a parameter's value and in a first value
    text += &module(
        "v_param",
        &format!(
            "{F}    parameter real q = f(2.0) + 10.0 * f(2.0);\n    real y = <<f(2.0) + 10.0 * \
             f(2.0)||22.0>>;\n    analog I(p, n) <+ (y + 1000.0 * q) * V(p, n);\n"
        ),
    );
    // the function's variable has a first value of its own: 1 * (2 + 1)
    let own = F.replace("real t;", "real t = 2.0;");
    text += &reads_y("v_init", &own, "<<f(1.0)||3.0>>");
    // ... that calls a function that reads its variable first: u = 1, g = 3, t = 3 + 1
    let g = F.replace(" f;", " g;").replace("f = x * t;", "g = x * t;");
    let calls = F.replace("real t;", "real t = g(3.0);");
    text += &reads_y("v_init_calls", &format!("{g}{calls}"), "<<f(2.0)||8.0>>");
    // a variable that is assigned under a condition only
    let cond = F.replace("t = t + 1.0;", "if (x > 1.0) t = 5.0;").replace("x * t", "t + x");
    text += &reads_y(
        "v_cond",
        &format!("    parameter real g = 2.0;\n{cond}"),
        "<<f(g)||((g > 1.0) ? 5.0 + g : g)>>",
    );
    // through a second function
    text += &reads_y(
        "v_nested",
        &format!(
            "{F}    analog function real h;\n        input x;\n        real x;\n        h = f(x) + \
             1.0;\n    endfunction\n"
        ),
        "<<h(2.0)||3.0>>",
    );
    // an integer and a string
    text += &module(
        "v_integer",
        "    analog function integer fi;\n        input x;\n        integer x;\n        integer \
         t;\n        begin\n            t = t + 2;\n            fi = x * t;\n        end\n    \
         endfunction\n    integer k = <<fi(2)||4>>;\n    integer l = <<fi(3)||6>>;\n    analog I(p, \
         n) <+ (k + 10 * l) * V(p, n);\n",
    );
    text += &module(
        "v_string",
        "    analog function string fs;\n        input x;\n        real x;\n        string \
         t;\n        begin\n            fs = (t == \"\") ? \"empty\" : \"other\";\n            t = \
         \"set\";\n        end\n    endfunction\n    string s = <<fs(1.0)||\"empty\">>;\n    string \
         r = <<fs(1.0)||\"empty\">>;\n    analog I(p, n) <+ (((s == \"empty\") ? 3.0 : 5.0) + ((r \
         == \"empty\") ? 30.0 : 50.0)) * V(p, n);\n",
    );
    // a block's variable, the first values of an array variable, an output variable
    text += &module(
        "v_block",
        &format!(
            "{F}    analog begin : blk\n        real y = <<f(2.0)||2.0>>;\n        I(p, n) <+ y * \
             V(p, n);\n    end\n"
        ),
    );
    text += &module(
        "v_pattern",
        &format!(
            "{F}    real w[0:1] = '{{<<f(2.0)||2.0>>, <<f(4.0)||4.0>>}};\n    analog I(p, n) <+ \
             (w[0] + w[1]) * V(p, n);\n"
        ),
    );
    text += &module(
        "v_output",
        &format!(
            "{F}    (* desc = \"y\" *) real y = <<f(2.0)||2.0>>;\n    analog I(p, n) <+ y * V(p, \
             n);\n"
        ),
    );
    // read by the statement of an event: with -s it runs at the initial step only, and
    // what it assigns is kept
    text += &module(
        "v_event",
        &format!(
            "{F}    real y = <<f(2.0)||2.0>>;\n    real z;\n    analog begin\n        \
             @(initial_step) z = y;\n        I(p, n) <+ z * V(p, n);\n    end\n"
        ),
    );
    // orders of magnitude
    text += &reads_y("v_orders", &format!("    parameter real g = 1.0;\n{F}"), "<<f(g)||g>>");
    let rows = [
        row("v_unassigned", 2.0),
        row("v_twice", 22.0),
        row("v_two", 22.0),
        row("v_param", 22022.0),
        given("v_param", "q", Given::Real(1.0), 1022.0),
        row("v_init", 3.0),
        row("v_init_calls", 8.0),
        row("v_cond", 7.0),
        given("v_cond", "g", Given::Real(0.5), 0.5),
        row("v_nested", 3.0),
        row("v_integer", 64.0),
        row("v_string", 33.0),
        row("v_block", 2.0),
        row("v_pattern", 6.0),
        row("v_output", 2.0),
        row("v_event", 2.0),
        row("v_orders", 1.0),
        given("v_orders", "g", Given::Real(1e30), 1e30),
        given("v_orders", "g", Given::Real(1e-30), 1e-30),
    ];
    let mut wrong = Vec::new();
    let count = check("function_variables", &text, &rows, &mut wrong)?;
    report(&wrong, count);
    Ok(())
}

/// A condition that a parameter decides in a function that a first value calls: the
/// value has the type of the variable. Before, an integer was read as -1 without a
/// message and a real or a string ended the compiler (`assertion failed:
/// llmod.verify_and_print()`): what the function assigns under the condition was kept
/// with the instance as a value of another type.
pub fn conditions() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    let function = |ty: &str, name: &str, decls: &str, body: &str| {
        format!(
            "    parameter real g = 2.0;\n    analog function {ty} {name};\n        input \
             x;\n        real x;\n{decls}        begin\n{body}        end\n    endfunction\n"
        )
    };
    let large = "(g > 1.0)";
    let mut text = String::new();
    text += &reads_y(
        "d_real",
        &function(
            "real",
            "fr",
            "",
            "            if (x > 1.0) fr = 2.0 * x;\n            else fr = x;\n",
        ),
        &format!("<<fr(g)||({large} ? 2.0 * g : g)>>"),
    );
    text += &module(
        "d_integer",
        &format!(
            "{}    integer k = <<fi(g)||({large} ? 7 : 3)>>;\n    analog I(p, n) <+ k * V(p, n);\n",
            function(
                "integer",
                "fi",
                "",
                "            if (x > 1.0) fi = 7;\n            else fi = 3;\n"
            )
        ),
    );
    text += &module(
        "d_string",
        &format!(
            "{}    string s = <<fs(g)||({large} ? \"hi\" : \"lo\")>>;\n    analog I(p, n) <+ ((s \
             == \"hi\") ? 3.0 : 5.0) * V(p, n);\n",
            function(
                "string",
                "fs",
                "",
                "            if (x > 1.0) fs = \"hi\";\n            else fs = \"lo\";\n"
            )
        ),
    );
    // a variable of the function that is assigned under the condition
    text += &module(
        "d_variable",
        &format!(
            "{}    integer k = <<fv(g)||({large} ? 9 : 4)>>;\n    analog I(p, n) <+ k * V(p, n);\n",
            function(
                "integer",
                "fv",
                "        integer c;\n",
                "            c = 4;\n            if (x > 1.0) c = 9;\n            fv = c;\n"
            )
        ),
    );
    // a case statement, and a condition in a loop
    text += &reads_y(
        "d_case",
        "    parameter integer sel = 2;\n    analog function real fc;\n        input n;\n        \
         integer n;\n        begin\n            case (n)\n                1: fc = \
         10.0;\n                2: fc = 20.0;\n                default: fc = 30.0;\n            \
         endcase\n        end\n    endfunction\n",
        "<<fc(sel)||((sel == 1) ? 10.0 : ((sel == 2) ? 20.0 : 30.0))>>",
    );
    text += &module(
        "d_loop",
        &format!(
            "{}    integer k = <<fl(g)||({large} ? 6 : 3)>>;\n    analog I(p, n) <+ k * V(p, n);\n",
            function(
                "integer",
                "fl",
                "        integer i;\n",
                "            fl = 0;\n            for (i = 0; i < 3; i = i + 1) begin\n                \
                 if (x > 1.0) fl = fl + 2;\n                else fl = fl + 1;\n            \
                 end\n"
            )
        ),
    );
    let small = Given::Real(0.5);
    let rows = [
        row("d_real", 4.0),
        given("d_real", "g", small, 0.5),
        row("d_integer", 7.0),
        given("d_integer", "g", small, 3.0),
        row("d_string", 3.0),
        given("d_string", "g", small, 5.0),
        row("d_variable", 9.0),
        given("d_variable", "g", small, 4.0),
        row("d_case", 20.0),
        given("d_case", "sel", Given::Int(1), 10.0),
        given("d_case", "sel", Given::Int(5), 30.0),
        row("d_loop", 6.0),
        given("d_loop", "g", small, 3.0),
    ];
    let mut wrong = Vec::new();
    let count = check("conditions", &text, &rows, &mut wrong)?;
    report(&wrong, count);
    Ok(())
}

/// What the calls of the analog block see where a first value calls the function too:
/// what they see in the twin, in the first evaluation of an instance and in the second
pub fn analog_block_calls() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    // the variable `y` with the first value `value`, and the statements of the analog block
    let with = |name: &str, functions: &str, value: &str, block: &str| {
        module(
            name,
            &format!("{functions}    real y = {value};\n    analog begin\n{block}    end\n"),
        )
    };
    let twice = "<<f(2.0) + 10.0 * f(2.0)||22.0>>";
    let kept = "        if (V(p, n) > 100.0) y = 0.0;\n";
    let mut text = String::new();
    // the call of the analog block behind the read of the variable, and in front of it
    text += &with("b_both", F, "<<f(2.0)||2.0>>", "        I(p, n) <+ (y + f(2.0)) * V(p, n);\n");
    text += &with("b_rev", F, "<<f(2.0)||2.0>>", "        I(p, n) <+ (f(2.0) + y) * V(p, n);\n");
    text += &with(
        "b_once",
        F,
        "<<f(2.0)||2.0>>",
        "        I(p, n) <+ (y + 100.0 * f(2.0)) * V(p, n);\n",
    );
    text += &with("b_twice", F, twice, "        I(p, n) <+ (y + 100.0 * f(2.0)) * V(p, n);\n");
    text += &with("b_twice_rev", F, twice, "        I(p, n) <+ (100.0 * f(2.0) + y) * V(p, n);\n");
    text += &module(
        "b_two",
        &format!(
            "{F}    real y = <<f(2.0)||2.0>>;\n    real z = <<f(2.0)||2.0>>;\n    analog I(p, n) \
             <+ (y + 10.0 * z + 100.0 * f(2.0)) * V(p, n);\n"
        ),
    );
    // the variable with the first value is kept with -s: the analog block assigns it under
    // a condition of the solution
    text += &with(
        "b_once_kept",
        F,
        "<<f(2.0)||2.0>>",
        &format!("{kept}        I(p, n) <+ (y + 100.0 * f(2.0)) * V(p, n);\n"),
    );
    text += &with(
        "b_twice_kept",
        F,
        twice,
        &format!("{kept}        I(p, n) <+ (y + 100.0 * f(2.0)) * V(p, n);\n"),
    );
    text += &with(
        "b_twice_kept_rev",
        F,
        twice,
        &format!("{kept}        I(p, n) <+ (100.0 * f(2.0) + y) * V(p, n);\n"),
    );
    // the analog block meets the function's variable first
    text += &with(
        "b_kept_behind",
        F,
        twice,
        &format!(
            "        I(p, n) <+ 100.0 * f(2.0) * V(p, n);\n{kept}        I(p, n) <+ y * V(p, n);\n"
        ),
    );
    text += &module(
        "b_two_kept",
        &format!(
            "{F}    real y = <<f(2.0)||2.0>>;\n    real z = <<f(2.0)||2.0>>;\n    analog \
             begin\n        if (V(p, n) > 100.0) begin\n            y = 0.0;\n            z = \
             0.0;\n        end\n        I(p, n) <+ (y + 10.0 * z + 100.0 * f(2.0)) * V(p, n);\n    \
             end\n"
        ),
    );
    // the variable is read and then raised by one: kept with -s
    let raised = "        I(p, n) <+ y * V(p, n);\n        y = y + 1.0;\n";
    text += &with("b_raised", F, "<<f(2.0)||2.0>>", raised);
    text += &with("b_raised_loop", FL, "<<fl(1.0, 3)||3.0>>", raised);
    text += &with(
        "b_assigned",
        F,
        "<<f(2.0)||2.0>>",
        "        if (V(p, n) > 100.0) y = 7.0;\n        I(p, n) <+ y * V(p, n);\n",
    );
    // a first value, the analog initial block and the analog block call the function
    text += &module(
        "b_initial",
        &format!(
            "{F}    real y = <<f(2.0)||2.0>>;\n    real z;\n    analog initial z = f(2.0);\n    \
             analog I(p, n) <+ (y + 10.0 * z + 100.0 * f(2.0)) * V(p, n);\n"
        ),
    );
    // the function with the loop
    text += &with(
        "b_loop",
        FL,
        "<<fl(1.0, 3)||3.0>>",
        "        I(p, n) <+ (y + fl(2.0, 2)) * V(p, n);\n",
    );
    text += &with(
        "b_loop_kept",
        FL,
        "<<fl(1.0, 3)||3.0>>",
        &format!("{kept}        I(p, n) <+ (y + fl(2.0, 2)) * V(p, n);\n"),
    );
    // In the second evaluation with -s the function's variable is 1 at its call: f(2.0)
    // is 4 there.
    let rows: [Row; 17] = [
        ("b_both", None, [4.0, 4.0, 6.0]),
        ("b_rev", None, [4.0, 4.0, 6.0]),
        ("b_once", None, [202.0, 202.0, 402.0]),
        ("b_twice", None, [222.0, 222.0, 422.0]),
        ("b_twice_rev", None, [222.0, 222.0, 422.0]),
        ("b_two", None, [222.0, 222.0, 422.0]),
        ("b_once_kept", None, [202.0, 202.0, 402.0]),
        ("b_twice_kept", None, [222.0, 222.0, 422.0]),
        ("b_twice_kept_rev", None, [222.0, 222.0, 422.0]),
        ("b_kept_behind", None, [222.0, 222.0, 422.0]),
        ("b_two_kept", None, [222.0, 222.0, 422.0]),
        // the variable itself is kept: 2 and then 3
        ("b_raised", None, [2.0, 2.0, 3.0]),
        ("b_raised_loop", None, [3.0, 3.0, 4.0]),
        row("b_assigned", 2.0),
        // the analog initial block's call leaves 1 in the function's variable: 2 + 10 * 2
        // + 100 * (2 * 2), and with -s 100 * (2 * 3) in the second evaluation
        ("b_initial", None, [422.0, 422.0, 622.0]),
        row("b_loop", 7.0),
        row("b_loop_kept", 7.0),
    ];
    let mut wrong = Vec::new();
    let count = check("analog_block_calls", &text, &rows, &mut wrong)?;
    report(&wrong, count);
    Ok(())
}

/// 8 and 64 first values that call a function, 8 and 64 calls in one first value, of each
/// type, and values that differ by orders of magnitude
pub fn many() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    // `n` variables `y1` ... of the type `ty` with the first values `value(k)`, and the
    // conductance `term(k)` of each
    let vars = |name: &str,
                functions: &str,
                ty: &str,
                n: usize,
                value: &dyn Fn(usize) -> String,
                term: &dyn Fn(usize) -> String| {
        let mut items = functions.to_owned();
        for k in 1..=n {
            items += &format!("    {ty} y{k} = {};\n", value(k));
        }
        let sum: Vec<String> = (1..=n).map(term).collect();
        items += &format!("    analog I(p, n) <+ ({}) * V(p, n);\n", sum.join(" + "));
        module(name, &items)
    };
    let y = |k: usize| format!("y{k}");
    let fi = "    analog function integer fi;\n        input x;\n        integer x;\n        \
              integer t;\n        begin\n            t = t + 2;\n            fi = x * t;\n        \
              end\n    endfunction\n";
    let fs = "    analog function string fs;\n        input x;\n        real x;\n        string \
              t;\n        begin\n            fs = (t == \"\") ? \"empty\" : \"other\";\n            \
              t = \"set\";\n        end\n    endfunction\n";
    let mut text = String::new();
    let mut rows = Vec::new();
    for n in [8, 64] {
        let total = (n * (n + 1) / 2) as f64;
        text += &vars(&format!("m_var{n}"), F, "real", n, &|k| format!("<<f({k}.0)||{k}.0>>"), &y);
        rows.push((format!("m_var{n}"), total));
        text += &vars(
            &format!("m_loop{n}"),
            FL,
            "real",
            n,
            &|k| format!("<<fl({k}.0, 3)||{}.0>>", 3 * k),
            &y,
        );
        rows.push((format!("m_loop{n}"), 3.0 * total));
        let calls: Vec<String> = (1..=n).map(|k| format!("f({k}.0)")).collect();
        text +=
            &reads_y(&format!("m_calls{n}"), F, &format!("<<{}||{total:?}>>", calls.join(" + ")));
        rows.push((format!("m_calls{n}"), total));
        text += &vars(
            &format!("m_int{n}"),
            fi,
            "integer",
            n,
            &|k| format!("<<fi({k})||{}>>", 2 * k),
            &y,
        );
        rows.push((format!("m_int{n}"), 2.0 * total));
        text += &vars(
            &format!("m_str{n}"),
            fs,
            "string",
            n,
            &|k| format!("<<fs({k}.0)||\"empty\">>"),
            &|k| format!("((y{k} == \"empty\") ? {k}.0 : 1000.0)"),
        );
        rows.push((format!("m_str{n}"), total));
    }
    for (name, value) in [("m_small", "1e-30"), ("m_one", "1.0"), ("m_big", "1e30")] {
        text += &reads_y(name, F, &format!("<<f({value})||{value}>>"));
        rows.push((name.to_owned(), value.parse()?));
        let sum = format!("0.0 + {value} + {value} + {value}");
        text += &reads_y(&format!("{name}_loop"), FL, &format!("<<fl({value}, 3)||{sum}>>"));
        rows.push((format!("{name}_loop"), 3.0 * value.parse::<f64>()?));
    }
    let rows: Vec<Row> =
        rows.into_iter().map(|(name, hand)| row(Box::leak(name.into_boxed_str()), hand)).collect();
    let mut wrong = Vec::new();
    let count = check("many", &text, &rows, &mut wrong)?;
    report(&wrong, count);
    Ok(())
}

/// First values that call a function in modules that are instantiated: one, two and three
/// levels, with values of the instantiation
pub fn instances() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    let mut text = String::new();
    // 3 * g
    text += &module(
        "leaf",
        &format!(
            "    parameter real g = 2.0;\n{F}{FL}    real y = <<f(g) + fl(g, 2)||g + (0.0 + g + \
             g)>>;\n    analog I(p, n) <+ y * V(p, n);\n"
        ),
    );
    // h + 3 * 3 + 3 * 2
    text += &module(
        "one",
        &format!(
            "    parameter real h = 1.0;\n{F}    real y1 = <<f(h)||h>>;\n    leaf #(.g(3.0)) x1(p, \
             n);\n    leaf x2(p, n);\n    analog I(p, n) <+ y1 * V(p, n);\n"
        ),
    );
    // 10 + (4 + 15) + (1 + 15)
    text += &module(
        "two",
        &format!(
            "{FL}    real y2 = <<fl(2.0, 5)||10.0>>;\n    one #(.h(4.0)) u1(p, n);\n    one u2(p, \
             n);\n    analog I(p, n) <+ y2 * V(p, n);\n"
        ),
    );
    // 0.5 + 45 + 3 * 5
    text += &module(
        "three",
        &format!(
            "{F}    real y3 = <<f(0.5)||0.5>>;\n    two v1(p, n);\n    leaf #(.g(5.0)) w1(p, \
             n);\n    analog I(p, n) <+ y3 * V(p, n);\n"
        ),
    );
    let rows = [
        row("leaf", 6.0),
        given("leaf", "g", Given::Real(0.5), 1.5),
        row("one", 16.0),
        given("one", "h", Given::Real(2.5), 17.5),
        row("two", 45.0),
        row("three", 60.5),
    ];
    let mut wrong = Vec::new();
    let count = check("instances", &text, &rows, &mut wrong)?;
    report(&wrong, count);
    Ok(())
}

/// What was right before: a first value that is a number, an expression of parameters, a
/// call of a function without a variable and without a loop, and of one that assigns its
/// variable before it reads it
pub fn controls() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    let g = "    parameter real g = 4.0;\n";
    let plain =
        "    analog function real f0;\n        input x;\n        real x;\n        f0 = 3.0 * \
                 x;\n    endfunction\n";
    let assigns = F.replace("t = t + 1.0;", "t = 3.0;");
    let branches = "    analog function real fb;\n        input x;\n        real x;\n        \
                    begin\n            if (x > 1.0) fb = 2.0 * x;\n            else fb = \
                    x;\n        end\n    endfunction\n";
    let mut text = String::new();
    text += &reads_y("c_number", "", "3.0");
    text += &reads_y("c_param", g, "<<g||g>>");
    text += &reads_y("c_expr", g, "<<2.0 * g + 1.0||2.0 * g + 1.0>>");
    text += &reads_y("c_plain", plain, "<<f0(1.0)||3.0>>");
    text += &reads_y("c_plain_param", &format!("{g}{plain}"), "<<f0(g)||3.0 * g>>");
    text += &reads_y("c_assigns", &assigns, "<<f(1.0)||3.0>>");
    text += &reads_y("c_branches", branches, "<<fb(2.5)||5.0>>");
    text += &module(
        "c_array",
        "    real w[0:1] = '{3.0, 4.0};\n    analog I(p, n) <+ (w[0] + w[1]) * V(p, n);\n",
    );
    let rows = [
        row("c_number", 3.0),
        row("c_param", 4.0),
        given("c_param", "g", Given::Real(0.5), 0.5),
        row("c_expr", 9.0),
        row("c_plain", 3.0),
        row("c_plain_param", 12.0),
        given("c_plain_param", "g", Given::Real(1e30), 3e30),
        row("c_assigns", 3.0),
        row("c_branches", 5.0),
        row("c_array", 7.0),
    ];
    let mut wrong = Vec::new();
    let count = check("controls", &text, &rows, &mut wrong)?;
    report(&wrong, count);
    Ok(())
}

/// The items of a module that reads a variable in a constant: an element of an array
/// variable or the array as a whole. The last two were refused before (controls).
const REFUSED: &[(&str, &str)] = &[
    ("element", "    real w[0:1];\n    real y = w[0];\n"),
    ("element_by_index", "    parameter integer k = 1;\n    real w[0:1];\n    real y = w[k];\n"),
    ("whole", "    real w[0:1];\n    real y = fsum(w);\n"),
    ("in_expression", "    real w[0:1];\n    real y = 1.0 + 2.0 * w[1];\n"),
    ("in_pattern", "    real w[0:1];\n    real v[0:1] = '{w[1], 1.0};\n    real y = 1.0;\n"),
    ("integer", "    integer w[0:1];\n    integer y = w[1];\n"),
    ("two_ranges", "    real w[0:1][0:1];\n    real y = w[0][1];\n"),
    (
        "index_of_parameter",
        "    parameter real ap[0:1] = '{1.0, 2.0};\n    integer w[0:1];\n    real y = ap[w[0]];\n",
    ),
    ("parameter", "    real w[0:1];\n    parameter real y = w[0];\n"),
    ("parameter_whole", "    real w[0:1];\n    parameter real y = fsum(w);\n"),
    ("localparam", "    real w[0:1];\n    localparam real y = w[1];\n"),
    ("localparam_whole", "    real w[0:1];\n    localparam real y = fsum(w);\n"),
    ("range", "    real w[0:1];\n    parameter real y = 1.0 from [0:w[1]];\n"),
    ("range_whole", "    real w[0:1];\n    parameter real y = 1.0 from [0:fsum(w)];\n"),
    ("excluded", "    real w[0:1];\n    parameter real y = 1.0 exclude w[0];\n"),
    (
        "eight",
        "    real w[0:1];\n    real y1 = w[0];\n    real y2 = w[1];\n    real y3 = w[0];\n    real \
         y4 = w[1];\n    real y5 = w[0];\n    real y6 = w[1];\n    real y7 = w[0];\n    real y = \
         w[1];\n",
    ),
    ("control_variable", "    real a;\n    real y = a;\n"),
    ("control_variable_in_parameter", "    real a;\n    parameter real y = a;\n"),
];

/// A variable in a constant is an error, with `-s` and without, in a module by itself and
/// in one that is instantiated
pub fn refused() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    let fsum =
        "    analog function real fsum;\n        input [0:1] v;\n        real v[0:1];\n        \
                fsum = v[0] + v[1];\n    endfunction\n";
    let reads = "    analog I(p, n) <+ y * V(p, n);\n";
    let block =
        "    real w[0:1];\n    analog begin : blk\n        real y = w[0];\n        I(p, n) \
                 <+ y * V(p, n);\n    end\n";
    let block_param = block.replace("real y = w[0];", "parameter real y = w[0];");
    let mut files: Vec<(String, String)> = REFUSED
        .iter()
        .map(|(name, items)| ((*name).to_owned(), module("m", &format!("{fsum}{items}{reads}"))))
        .collect();
    files.push(("block".to_owned(), module("m", block)));
    files.push(("block_parameter".to_owned(), module("m", &block_param)));
    // in a module that is instantiated, and in the one that instantiates
    let leaf = module("leaf", &format!("    real w[0:1];\n    real y = w[0];\n{reads}"));
    files.push((
        "instantiated".to_owned(),
        format!("{leaf}{}", module("m", "    leaf x1(p, n);\n")),
    ));
    let leaf = module("leaf", "    analog I(p, n) <+ 2.0 * V(p, n);\n");
    let top =
        module("m", &format!("    real w[0:1];\n    real y = w[0];\n    leaf x1(p, n);\n{reads}"));
    files.push(("instantiates".to_owned(), format!("{leaf}{top}")));

    let dir = Utf8PathBuf::try_from(std::env::temp_dir())?;
    let mut wrong = Vec::new();
    for compact in [true, false] {
        for (name, text) in &files {
            let file = dir.join(format!("openvaf_first_value_refused_{name}_{compact}.va"));
            std::fs::write(&file, format!("`include \"disciplines.vams\"\n{text}"))?;
            let what = match catch_unwind(AssertUnwindSafe(|| compiles(&file, compact))) {
                Ok(false) => continue,
                Ok(true) => "compiles",
                Err(_) => "ends the compiler with a panic",
            };
            wrong.push(format!("{name} (compact={compact}) {what}"));
        }
    }
    report(&wrong, 2 * files.len());
    Ok(())
}
