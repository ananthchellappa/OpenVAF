//! A parameter that is declared in an analog function.
//!
//! "analog_function_item_declaration ::= analog_block_item_declaration | input_declaration ;
//! | output_declaration ; | inout_declaration ;" and "analog_block_item_declaration ::= {
//! attribute_instance } parameter_declaration ; | { attribute_instance } integer_declaration
//! | { attribute_instance } real_declaration" (Verilog-AMS 2023, Syntax 4-5): an analog
//! function may declare a parameter. It "shall only reference locally-defined variables,
//! variables passed as arguments, locally-defined parameters and module-level parameters;
//! and if a locally-defined parameter with the specified name does not exist, then the
//! module-level parameter of the specified name will be used." (4.7.1)
//!
//! Such a parameter is a local value of the instance, as the parameter of a named block is
//! (`local_params`): it has the value of its expression, with the parameters as the instance
//! has them. It is none of the descriptor, and nothing gives it a value from outside: no
//! path leads into a function, and an instantiation names the parameters of the module. So
//! `$param_given` of it is 0. A value outside of its range is reported by the set-up of the
//! instance as that of a block's parameter is, `local parameter f.k is out of bounds`, also
//! where nothing reads the parameter. `localparam` in a function, which the syntax of the
//! standard does not have, is taken as `parameter`: nothing gives either a value.
//!
//! Before (compiler `590436bd`) the compiler ended with a panic wherever code that it kept
//! read such a parameter (`attempted to read undefined value`, `called Option::unwrap() on
//! a None value`), a value outside of its range that nothing read was not reported, and a
//! value that read an argument of the function ended the compiler too.
//!
//! Each file is compiled beside its twin, the same text without the declarations and with
//! every read written as the number or the expression that the parameter is, without `-s`,
//! with it and with `-O 0`: the two have the same descriptors, residuals and Jacobian in
//! two evaluations of one instance, and each module has the conductance that is worked out
//! by hand. The messages of what is refused, with their places, are in the UI tests
//! `function_param_*.va`.

use std::panic::{catch_unwind, AssertUnwindSafe};

use camino::Utf8PathBuf;
use mini_harness::Result;
use openvaf::{CompilationTermination, LLVMCodeGenOptLevel};

use crate::compile_opts;
use crate::load::{
    load_osdi_lib, osdi_str, record_log, take_log, EvalFlags, OsdiDescriptor, LOG_LVL_FATAL,
};

/// Without `-s`, with it, and with `-O 0`: what it is called, `compact`, and whether the
/// code is not optimized
const MODES: [(&str, bool, bool); 3] =
    [("", true, false), (" (-s)", false, false), (" (-O 0)", true, true)];

/// A value that is given to a parameter: on the model, or on the instance
#[derive(Clone, Copy, Debug)]
enum Given {
    Model(f64),
    Instance(f64),
}

/// A module of a file, the parameter that is given (nothing is given for `None`), and the
/// conductance in siemens that its first port has to the others, worked out by hand
type Row = (&'static str, Option<(&'static str, Given)>, f64);

const fn row(module: &'static str, hand: f64) -> Row {
    (module, None, hand)
}

/// [`row`] with a parameter that is given on the model
const fn given(module: &'static str, param: &'static str, value: f64, hand: f64) -> Row {
    (module, Some((param, Given::Model(value))), hand)
}

/// The conductance is what the function has for 2: `f(2.0)`
const A6: &str = "    analog I(p, n) <+ f(2.0) * V(p, n);\n";

/// The module `name` with the ports `p` and `n` and the items `items`
fn module(name: &str, items: &str) -> String {
    format!("module {name}(p, n);\n    inout p, n;\n    electrical p, n;\n{items}endmodule\n")
}

/// The real function `name` of the real argument `x`, with the declarations `decls` and
/// the statement `stmt`
fn function(name: &str, decls: &str, stmt: &str) -> String {
    format!(
        "    analog function real {name};\n        input x;\n        real x;\n{decls}        \
         {stmt}\n    endfunction\n"
    )
}

/// A declaration of a function that its twin does not have
fn decl(text: &str) -> String {
    format!("<<        {text}\n||>>")
}

/// `f` with the parameter `k = 3.0`: three times its argument
fn fk() -> String {
    function("f", &decl("parameter real k = 3.0;"), "f = <<k||3.0>> * x;")
}

/// `text`, in which `<<with||without>>` is written where a parameter of a function is
/// declared or read, with the parameters, and its twin without them
fn texts(text: &str) -> (String, String) {
    let (mut with, mut without) = (String::new(), String::new());
    let mut rest = text;
    while let Some((before, behind)) = rest.split_once("<<") {
        let (value, behind) = behind.split_once(">>").expect("a marked text ends with >>");
        let (param, number) = value.split_once("||").expect("a marked text has two forms");
        with += before;
        with += param;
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
        .join(format!("openvaf_function_params_{name}_{mode}.va"));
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
/// `given`, at the first point and in the first evaluation only: the residual of the first
/// node with 1 V there and 0 V at every other node, which is the conductance to the others.
fn seen(
    desc: &'static OsdiDescriptor,
    given: Option<Option<(&str, Given)>>,
) -> Result<Vec<Vec<f64>>> {
    let model = desc.new_model();
    if let Some(Some((name, Given::Model(value)))) = given {
        model.set_real_param(desc.param_id(name), value);
    }
    model.process_params()?;
    let mut found = Vec::new();
    let (points, evaluations) = if given.is_some() { (1, 1) } else { (3, 2) };
    for point in 0..points {
        let mut instance = model.new_instance();
        if let Some(Some((name, Given::Instance(value)))) = given {
            instance.set_real_param(desc.param_id(name), value);
        }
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

/// The modules of `text` against those of its twin and against `rows`, in the three
/// modes: what is not as expected goes to `wrong`. Returns the number of checks.
fn check(name: &str, text: &str, rows: &[Row], wrong: &mut Vec<String>) -> Result<usize> {
    Ok(check_and_keep(name, text, rows, wrong)?.0)
}

/// What [`compiled`] gave for a file: its modules, or why there are none
type Modules = std::result::Result<&'static [OsdiDescriptor], String>;

/// [`check`], and what the compile of the file gave in each mode, for the further checks
/// of a test on the same file: `None` in a mode in which `check` did not come to compile
/// it, because its twin is refused
fn check_and_keep(
    name: &str,
    text: &str,
    rows: &[Row],
    wrong: &mut Vec<String>,
) -> Result<(usize, Vec<Option<Modules>>)> {
    let (text, twin) = texts(text);
    let mut count = 0;
    let mut kept = Vec::new();
    for (mode, (flag, ..)) in MODES.into_iter().enumerate() {
        kept.push(None);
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
        let built = compiled(name, &text, mode)?;
        kept[mode] = Some(built.clone());
        let libs = match built {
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
            // a parameter of a function is none of the descriptor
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
    Ok((count, kept))
}

fn report(wrong: &[String], count: usize) {
    assert!(
        wrong.is_empty(),
        "{} of {count} checks are not as expected:\n{}",
        wrong.len(),
        wrong.iter().take(80).cloned().collect::<Vec<_>>().join("\n")
    );
}

/// Each type that a parameter of a named block may have, values that differ by orders of
/// magnitude, and what the value may read
pub fn values() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    let int_function = |name: &str, value: &str| {
        format!(
            "    analog function integer {name};\n        input x;\n        integer \
             x;\n<<        parameter integer k = {value};\n||>>        {name} = <<k||({value})>> \
             * x;\n    endfunction\n"
        )
    };
    let string_function = |value: &str| {
        function(
            "f",
            &decl(&format!("parameter string s = \"{value}\";")),
            &format!("f = (<<s||\"{value}\">> == \"{value}\") ? 3.0 * x : 5.0 * x;"),
        )
    };
    let g = "    parameter real g = 4.0;\n";
    let fg = function("f", &decl("parameter real k = 2.0 * g;"), "f = <<k||(2.0 * g)>> * x;");
    let mut text = String::new();
    let mut m = |name: &str, items: String| text += &module(name, &items);

    // the types
    m("t_real", fk() + A6);
    m("t_int", function("f", &decl("parameter integer k = 3;"), "f = <<k||3>> * x;") + A6);
    m("t_str", string_function("abc") + A6);
    m(
        "t_arr",
        function(
            "f",
            &decl("parameter real k[0:1] = '{3.0, 4.0};"),
            "f = (<<k[0]||3.0>> + <<k[1]||4.0>>) * x;",
        ) + A6,
    );
    m(
        "t_arr_loop",
        function(
            "f",
            &(decl("parameter real k[0:1] = '{3.0, 4.0};") + "        integer i;\n"),
            "begin\n            f = 0.0;\n            for (i = 0; i < 2; i = i + 1) f = f + \
             <<k[i]||((i == 0) ? 3.0 : 4.0)>> * x;\n        end",
        ) + A6,
    );
    m(
        "t_int_arr",
        function(
            "f",
            &decl("parameter integer k[0:2] = '{1, 2, 3};"),
            "f = (<<k[0]||1>> + 10 * <<k[1]||2>> + 100 * <<k[2]||3>>) * x;",
        ) + A6,
    );
    m(
        "t_str_arr",
        function(
            "f",
            &decl("parameter string s[0:1] = '{\"ab\", \"cd\"};"),
            "f = ((<<s[0]||\"ab\">> == \"ab\") && (<<s[1]||\"cd\">> == \"cd\")) ? 3.0 * x : 5.0 * \
             x;",
        ) + A6,
    );
    m("t_intfun", int_function("fi", "3") + "    analog I(p, n) <+ fi(2) * V(p, n);\n");
    m(
        "t_strfun",
        "    analog function string fs;\n        input x;\n        real x;\n<<        parameter \
         string s = \"ab\";\n||>>        fs = <<s||\"ab\">>;\n    endfunction\n    string t;\n    \
         analog begin\n        t = fs(1.0);\n        I(p, n) <+ ((t == \"ab\") ? 3.0 : 5.0) * \
         V(p, n);\n    end\n"
            .to_owned(),
    );
    // a list of parameters, and parameters without a type
    m(
        "t_list",
        function(
            "f",
            &decl("parameter real a = 1.0, b = 2.0;"),
            "f = (<<a||1.0>> + <<b||2.0>>) * x;",
        ) + A6,
    );
    m(
        "t_untyped",
        function(
            "f",
            &(decl("parameter kr = 3.0;") + &decl("parameter ki = 5;")),
            "f = (<<kr||3.0>> + <<ki||5>>) * x;",
        ) + A6,
    );
    // escaped names
    m(
        "t_escaped",
        function("\\f.1 ", &decl("parameter real \\k[0] = 3.0;"), "\\f.1 = <<\\k[0] ||3.0>> * x;")
            + "    analog I(p, n) <+ \\f.1 (2.0) * V(p, n);\n",
    );
    // `localparam`, which the syntax of the standard does not have in a function
    m("t_localparam", function("f", &decl("localparam real k = 3.0;"), "f = <<k||3.0>> * x;") + A6);
    // declared and not read
    m("t_notread", function("f", &decl("parameter real k = 3.0;"), "f = 2.0 * x;") + A6);
    // ranges and excluded values, the values allowed: (3 * 2 + 1 + 2 * 2) * 2
    m(
        "t_ranges",
        function(
            "f",
            &(decl("parameter real k = 3.0 from [0:10] exclude 5.0;")
                + &decl("parameter integer n = 2 from [1:3];")
                + &decl("parameter real a[0:1] = '{1.0, 2.0} from (0:inf);")
                + &decl("parameter string s = \"abc\" exclude '{\"x\", \"y\"};")),
            "f = (<<s||\"abc\">> == \"abc\") ? (<<k||3.0>> * <<n||2>> + <<a[0]||1.0>> + \
             <<a[1]||2.0>> * 2.0) * x : 0.0;",
        ) + A6,
    );
    // a parameter in a named block of the function (the compiler has such blocks)
    m(
        "t_fun_block",
        function(
            "f",
            "",
            "begin : fb\n<<            parameter real k = 3.0;\n||>>            f = <<k||3.0>> * \
             x;\n        end",
        ) + A6,
    );
    // a variable that the function reads first, beside the parameter
    m(
        "t_kept",
        function(
            "f",
            &(decl("parameter real k = 3.0;") + "        real t;\n"),
            "begin\n            t = t + 1.0;\n            f = <<k||3.0>> * x * t;\n        end",
        ) + A6,
    );
    // the bound of a loop: 1 * 3 + 2 * 3 + 3 * 3
    m(
        "t_loop_bound",
        function(
            "f",
            &(decl("parameter integer n = 3;") + "        integer i;\n"),
            "begin\n            f = 0.0;\n            for (i = 0; i < <<n||3>>; i = i + 1) f = f + \
             x;\n        end",
        ) + "    parameter real q = f(1.0);\n    real y = f(2.0);\n    analog I(p, n) <+ (q + y + \
             f(3.0)) * V(p, n);\n",
    );
    // two modules of one file with a function `f` and a parameter `k`: t_real and this one
    m("t_other", function("f", &decl("parameter real k = 5.0;"), "f = <<k||5.0>> * x;") + A6);

    // orders of magnitude
    for (name, value) in [("m_small", "1e-30"), ("m_one", "1.0"), ("m_big", "1e30")] {
        let decl = decl(&format!("parameter real k = {value};"));
        m(name, function("f", &decl, &format!("f = <<k||{value}>> * x;")) + A6);
    }
    for (name, value, arg) in [
        ("i_one", "1", 2),
        ("i_million", "1000000", 2),
        ("i_max", "2147483647", 1),
        ("i_min", "-2147483647", 1),
    ] {
        let reads = format!("    analog I(p, n) <+ fi({arg}) * V(p, n);\n");
        m(name, int_function("fi", value) + &reads);
    }
    let long = "abcdefghijklmnopqrstuvwxyz0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ+-";
    for (name, value) in [("s_empty", ""), ("s_one", "a"), ("s_long", long)] {
        m(name, string_function(value) + A6);
    }

    // what the value reads
    m("v_modparam", g.to_owned() + &fg + A6);
    m(
        "v_instparam",
        "    (* type = \"instance\" *) parameter real g = 4.0;\n".to_owned() + &fg + A6,
    );
    m(
        "v_localparam",
        g.to_owned()
            + "    localparam real lg = 2.0 * g;\n"
            + &function("f", &decl("parameter real k = 2.0 * lg;"), "f = <<k||(2.0 * lg)>> * x;")
            + A6,
    );
    m(
        "v_earlier",
        function(
            "f",
            &(decl("parameter real a = 3.0;") + &decl("parameter real k = a + 1.0;")),
            "f = <<k||(3.0 + 1.0)>> * x;",
        ) + A6,
    );
    m(
        "v_calls",
        function("h", &decl("parameter real kh = 2.0;"), "h = <<kh||2.0>> * x;")
            + &function(
                "f",
                &decl("parameter real k = h(1.0) + 1.0;"),
                "f = <<k||(h(1.0) + 1.0)>> * x;",
            )
            + A6,
    );
    m(
        "v_array",
        "    parameter real arr[0:1] = '{3.0, 4.0};\n".to_owned()
            + &function(
                "f",
                &decl("parameter real k = arr[0] + arr[1];"),
                "f = <<k||(arr[0] + arr[1])>> * x;",
            )
            + A6,
    );
    m(
        "v_given",
        g.to_owned()
            + &function(
                "f",
                &decl("parameter real k = $param_given(g) ? 5.0 : 3.0;"),
                "f = <<k||($param_given(g) ? 5.0 : 3.0)>> * x;",
            )
            + A6,
    );

    let rows = [
        row("t_real", 6.0),
        row("t_int", 6.0),
        row("t_str", 6.0),
        row("t_arr", 14.0),
        row("t_arr_loop", 14.0),
        row("t_int_arr", 642.0),
        row("t_str_arr", 6.0),
        row("t_intfun", 6.0),
        row("t_strfun", 3.0),
        row("t_list", 6.0),
        row("t_untyped", 16.0),
        row("t_escaped", 6.0),
        row("t_localparam", 6.0),
        row("t_notread", 4.0),
        row("t_ranges", 22.0),
        row("t_fun_block", 6.0),
        row("t_kept", 6.0),
        row("t_loop_bound", 18.0),
        row("t_other", 10.0),
        row("m_small", 2e-30),
        row("m_one", 2.0),
        row("m_big", 2e30),
        row("i_one", 2.0),
        row("i_million", 2e6),
        row("i_max", 2147483647.0),
        row("i_min", -2147483647.0),
        row("s_empty", 6.0),
        row("s_one", 6.0),
        row("s_long", 6.0),
        row("v_modparam", 16.0),
        given("v_modparam", "g", 0.5, 2.0),
        given("v_modparam", "g", 1e30, 4e30),
        given("v_modparam", "g", 1e-30, 4e-30),
        row("v_instparam", 16.0),
        given("v_instparam", "g", 0.5, 2.0),
        ("v_instparam", Some(("g", Given::Instance(0.25))), 1.0),
        row("v_localparam", 32.0),
        given("v_localparam", "g", 0.5, 4.0),
        row("v_earlier", 8.0),
        row("v_calls", 6.0),
        row("v_array", 14.0),
        row("v_given", 6.0),
        given("v_given", "g", 0.5, 10.0),
    ];
    let mut wrong = Vec::new();
    let count = check("values", &text, &rows, &mut wrong)?;
    report(&wrong, count);
    Ok(())
}

/// The function's own parameter goes before a parameter of the module of the same name,
/// two functions may each have a `k`, and `$param_given` of a function's parameter is 0
pub fn scope() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    let k7 = "    parameter real k = 7.0;\n";
    let both = "    analog I(p, n) <+ (f(2.0) + k) * V(p, n);\n";
    let asks = function(
        "f",
        &decl("parameter real k = 3.0;"),
        "f = <<$param_given(k)||0>> ? 7.0 * x : 5.0 * x;",
    );
    let mut text = String::new();
    let mut m = |name: &str, items: String| text += &module(name, &items);
    // 3 * 2 + 7
    m("s_like_module", k7.to_owned() + &fk() + both);
    // the module's is declared behind the function
    m("s_like_module_behind", fk() + k7 + both);
    // the module's is one of the instance
    m(
        "s_like_instparam",
        "    (* type = \"instance\" *) parameter real k = 7.0;\n".to_owned() + &fk() + both,
    );
    // 3 * 2 + 5 * 2 + 7
    m(
        "s_two_k",
        k7.to_owned()
            + &fk()
            + &function("h", &decl("parameter real k = 5.0;"), "h = <<k||5.0>> * x;")
            + "    analog I(p, n) <+ (f(2.0) + h(2.0) + k) * V(p, n);\n",
    );
    m("s_like_localparam", "    localparam real k = 7.0;\n".to_owned() + &fk() + both);
    // a second function without a `k` reads the module's: 3 * 2 + 7 * 2
    m(
        "s_like_module_reads",
        k7.to_owned()
            + &fk()
            + &function("h", "", "h = k * x;")
            + "    analog I(p, n) <+ (f(2.0) + h(2.0)) * V(p, n);\n",
    );
    // a block with a `k` of its own calls the function: 3 * 2 + 5
    m(
        "s_block_and_function",
        fk() + "    real y;\n    analog begin : blk\n        parameter real k = 5.0;\n        y = \
                f(2.0) + k;\n        I(p, n) <+ y * V(p, n);\n    end\n",
    );
    // `$param_given` of the function's own parameter: 5 * 2
    m("s_given", asks.clone() + A6);
    // ... also where the module's `k` is given: 5 * 2 + 7
    m("s_given_like_module", k7.to_owned() + &asks + both);
    // control: a function without a `k` asks for the module's: 7 * 2 + 100 where it is given
    m(
        "s_given_of_module",
        k7.to_owned() + &function("f", "", "f = $param_given(k) ? 7.0 * x : 5.0 * x;") + both,
    );
    let rows = [
        row("s_like_module", 13.0),
        given("s_like_module", "k", 100.0, 106.0),
        row("s_like_module_behind", 13.0),
        given("s_like_module_behind", "k", 100.0, 106.0),
        row("s_like_instparam", 13.0),
        given("s_like_instparam", "k", 100.0, 106.0),
        ("s_like_instparam", Some(("k", Given::Instance(50.0))), 56.0),
        row("s_two_k", 23.0),
        given("s_two_k", "k", 100.0, 116.0),
        row("s_like_localparam", 13.0),
        row("s_like_module_reads", 20.0),
        given("s_like_module_reads", "k", 100.0, 206.0),
        row("s_block_and_function", 11.0),
        row("s_given", 10.0),
        row("s_given_like_module", 17.0),
        given("s_given_like_module", "k", 100.0, 110.0),
        row("s_given_of_module", 17.0),
        given("s_given_of_module", "k", 100.0, 114.0),
    ];
    let mut wrong = Vec::new();
    let count = check("scope", &text, &rows, &mut wrong)?;
    report(&wrong, count);
    Ok(())
}

/// Whether the set-up of a model of `desc` with `param = value` refuses the value
fn out_of_bounds(desc: &'static OsdiDescriptor, param: &str, value: f64) -> bool {
    let model = desc.new_model();
    model.set_real_param(desc.param_id(param), value);
    let expected = format!("value supplied for parameter '{param}' is out of bounds");
    model.process_params().is_err_and(|err| err.to_string() == expected)
}

/// The function is called from every place that a function is called from, and the
/// statement that calls it may stand above it
pub fn called_from() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    let calls = function("h", "", "h = f(x) + 1.0;");
    let reads_q = "    analog I(p, n) <+ q * V(p, n);\n";
    let reads_y = "    analog I(p, n) <+ y * V(p, n);\n";
    // q + lq + r + y + h(5.0) + f(7.0) + z with f = k * x: (1 + 2 + 4 + 5 + 7 + 6) k + 2
    let all = format!(
        "    parameter real q = f(1.0);\n    localparam real lq = f(2.0);\n    parameter real r = \
         1.0 from [0.0:f(3.0)];\n    real y = f(4.0);\n    real z;\n{calls}    analog begin\n        \
         @(initial_step) z = f(6.0);\n        I(p, n) <+ (q + lq + r + y + h(5.0) + f(7.0) + z) * \
         V(p, n);\n    end\n"
    );
    let mut text = String::new();
    let mut m = |name: &str, items: String| text += &module(name, &items);
    m(
        "c_event",
        fk() + "    real y;\n    analog begin\n        @(initial_step) y = f(2.0);\n        I(p, n) \
                <+ y * V(p, n);\n    end\n",
    );
    m("c_initial", fk() + "    real y;\n    analog initial y = f(2.0);\n" + reads_y);
    m("c_function", fk() + &calls + "    analog I(p, n) <+ h(2.0) * V(p, n);\n");
    m("c_param", fk() + "    parameter real q = f(2.0);\n" + reads_q);
    m("c_instparam", fk() + "    (* type = \"instance\" *) parameter real q = f(2.0);\n" + reads_q);
    m("c_localparam", fk() + "    localparam real q = f(2.0);\n" + reads_q);
    m("c_range", fk() + "    parameter real q = 1.0 from [0.0:f(2.0)];\n" + reads_q);
    m("c_exclude", fk() + "    parameter real q = 1.0 exclude f(2.0);\n" + reads_q);
    m("c_varinit", fk() + "    real y = f(2.0);\n" + reads_y);
    m(
        "c_blockparam",
        fk()
            + "    analog begin : blk\n        parameter real kb = f(2.0);\n        I(p, n) <+ kb \
                * V(p, n);\n    end\n",
    );
    // with a potential; the read in an arm that the solution decides; under ddt
    m("c_bias", fk() + "    analog I(p, n) <+ f(V(p, n));\n");
    m(
        "c_cond_bias",
        function("f", &decl("parameter real k = 3.0;"), "f = (x > 0.5) ? x : <<k||3.0>> * x;")
            + "    analog I(p, n) <+ f(V(p, n));\n",
    );
    m("c_ddt", fk() + "    analog I(p, n) <+ f(2.0) * V(p, n) + ddt(f(V(p, n)));\n");
    m("c_all", fk() + &all);
    // the order of the text: the first value, the analog block and the calling function
    // stand above the function
    m("o_varinit", "    real y = f(2.0);\n".to_owned() + &fk() + reads_y);
    m("o_analog", A6.to_owned() + &fk());
    m("o_function", calls.clone() + &fk() + "    analog I(p, n) <+ h(2.0) * V(p, n);\n");
    let rows = [
        row("c_event", 6.0),
        row("c_initial", 6.0),
        row("c_function", 7.0),
        row("c_param", 6.0),
        given("c_param", "q", 11.0, 11.0),
        row("c_instparam", 6.0),
        given("c_instparam", "q", 11.0, 11.0),
        ("c_instparam", Some(("q", Given::Instance(12.0))), 12.0),
        row("c_localparam", 6.0),
        row("c_range", 1.0),
        given("c_range", "q", 6.0, 6.0),
        row("c_exclude", 1.0),
        given("c_exclude", "q", 5.0, 5.0),
        row("c_varinit", 6.0),
        row("c_blockparam", 6.0),
        row("c_bias", 3.0),
        row("c_cond_bias", 1.0),
        row("c_ddt", 6.0),
        row("c_all", 77.0),
        given("c_all", "q", 10.0, 84.0),
        row("o_varinit", 6.0),
        row("o_analog", 6.0),
        row("o_function", 7.0),
    ];
    let mut wrong = Vec::new();
    let (mut count, kept) = check_and_keep("called_from", &text, &rows, &mut wrong)?;
    // the bound and the excluded value are 6, the value of the function
    let (text, _) = texts(&text);
    for (mode, (flag, ..)) in MODES.into_iter().enumerate() {
        // the file as `check` compiled it in this mode; where `check` did not come to it,
        // it is compiled here
        let built = match kept[mode].clone() {
            Some(built) => built,
            None => compiled("called_from", &text, mode)?,
        };
        let Ok(libs) = built else { continue };
        for (module, value, refused) in [
            ("c_range", 6.5, true),
            ("c_range", 6.0, false),
            ("c_exclude", 6.0, true),
            ("c_exclude", 6.5, false),
            ("c_all", 9.5, true),
            ("c_all", 9.0, false),
        ] {
            count += 1;
            let param = if module == "c_all" { "r" } else { "q" };
            let found = find(libs, module).map(|desc| out_of_bounds(desc, param, value));
            if found != Some(refused) {
                wrong.push(format!(
                    "called_from{flag}: {module} with {param} = {value} is refused: {found:?}, \
                     expected {refused}"
                ));
            }
        }
    }
    report(&wrong, count);
    Ok(())
}

/// 8 and 64 parameters in one function, 8 and 64 functions with a `k`, and 8 and 64 calls
pub fn many() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    let mut text = String::new();
    let mut rows = Vec::new();
    for n in [8, 64] {
        let total = (n * (n + 1) / 2) as f64;
        // each parameter reads the one in front of it: 1, 2, ...
        let mut decls = decl("parameter real k0 = 1.0;");
        for i in 1..n {
            decls += &decl(&format!("parameter real k{i} = k{} + 1.0;", i - 1));
        }
        let sum: Vec<String> = (0..n).map(|i| format!("<<k{i}||{}.0>>", i + 1)).collect();
        let f = function("f", &decls, &format!("f = ({}) * x;", sum.join(" + ")));
        text += &module(&format!("m_params{n}"), &(f + A6));
        rows.push((format!("m_params{n}"), 2.0 * total));

        let mut items = String::new();
        for i in 0..n {
            let decl = decl(&format!("parameter real k = {}.0;", i + 1));
            items += &function(&format!("f{i}"), &decl, &format!("f{i} = <<k||{}.0>> * x;", i + 1));
        }
        let sum: Vec<String> = (0..n).map(|i| format!("f{i}(2.0)")).collect();
        items += &format!("    analog I(p, n) <+ ({}) * V(p, n);\n", sum.join(" + "));
        text += &module(&format!("m_functions{n}"), &items);
        rows.push((format!("m_functions{n}"), 2.0 * total));

        let sum: Vec<String> = (1..=n).map(|i| format!("f({i}.0)")).collect();
        let reads = format!("    analog I(p, n) <+ ({}) * V(p, n);\n", sum.join(" + "));
        text += &module(&format!("m_calls{n}"), &(fk() + &reads));
        rows.push((format!("m_calls{n}"), 3.0 * total));
    }
    let rows: Vec<Row> =
        rows.into_iter().map(|(name, hand)| row(Box::leak(name.into_boxed_str()), hand)).collect();
    let mut wrong = Vec::new();
    let count = check("many", &text, &rows, &mut wrong)?;
    report(&wrong, count);
    Ok(())
}

/// A function with a parameter in modules that are instantiated: one, two and three
/// levels, 8 and 64 instances, with values of the instantiation
pub fn instances() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    let fg = function("f", &decl("parameter real k = 2.0 * g;"), "f = <<k||(2.0 * g)>> * x;");
    let mut text = String::new();
    let mut m = |name: &str, items: String| text += &module(name, &items);
    // 4 g
    m("leaf", "    parameter real g = 4.0;\n".to_owned() + &fg + A6);
    m("one", "    leaf x1(p, n);\n".to_owned());
    // 4 * 0.5 + 16
    m("two", "    leaf #(.g(0.5)) x1(p, n);\n    leaf x2(p, n);\n".to_owned());
    // a function `f` with a parameter `k` at each of three levels: 4 gm + 3 gm
    m(
        "mid",
        "    parameter real gm = 1.0;\n".to_owned()
            + &function("f", &decl("parameter real k = 3.0 * gm;"), "f = <<k||(3.0 * gm)>> * x;")
            + "    leaf #(.g(gm)) x1(p, n);\n    analog I(p, n) <+ f(1.0) * V(p, n);\n",
    );
    // 7 * 2 + 7 + 5
    m(
        "top",
        function("f", &decl("parameter real k = 5.0;"), "f = <<k||5.0>> * x;")
            + "    mid #(.gm(2.0)) y1(p, n);\n    mid y2(p, n);\n    analog I(p, n) <+ f(1.0) * \
               V(p, n);\n",
    );
    for n in [8, 64] {
        let insts: String =
            (1..=n).map(|i| format!("    leaf #(.g({i}.0)) x{i}(p, n);\n")).collect();
        m(&format!("many{n}"), insts);
    }
    // the module's `k` is given by the instantiation, the function's own stays: 3 * 2 + 100
    m(
        "leaf_k",
        "    parameter real k = 7.0;\n".to_owned()
            + &fk()
            + "    analog I(p, n) <+ (f(2.0) + k) * V(p, n);\n",
    );
    m("top_k", "    leaf_k #(.k(100.0)) x1(p, n);\n".to_owned());
    // values by order go to the parameters of the module: 3 * 2 + 7 + 9
    m(
        "leaf_o",
        "    parameter real g = 4.0;\n".to_owned()
            + &fk()
            + "    parameter real h = 100.0;\n    analog I(p, n) <+ (f(2.0) + g + h) * V(p, n);\n",
    );
    m("top_o", "    leaf_o #(7.0, 9.0) x1(p, n);\n".to_owned());
    // called from a parameter, a localparam, a range, a first value, another function and
    // the analog block, with k = 3 g: (1 + 2 + 4 + 5 + 7) * 3 g + 1 + 1
    m(
        "leaf_all",
        "    parameter real g = 1.0;\n".to_owned()
            + &function("f", &decl("parameter real k = 3.0 * g;"), "f = <<k||(3.0 * g)>> * x;")
            + "    parameter real q = f(1.0);\n    localparam real lq = f(2.0);\n    parameter \
               real r = 1.0 from [0.0:f(3.0)];\n    real y = f(4.0);\n"
            + &function("h", "", "h = f(x) + 1.0;")
            + "    analog I(p, n) <+ (q + lq + r + y + h(5.0) + f(7.0)) * V(p, n);\n",
    );
    m("mid_all", "    leaf_all x1(p, n);\n    leaf_all #(.g(2.0)) x2(p, n);\n".to_owned());
    m("top_all", "    mid_all y1(p, n);\n    leaf_all #(.g(3.0)) x3(p, n);\n".to_owned());
    let rows = [
        row("leaf", 16.0),
        given("leaf", "g", 0.5, 2.0),
        row("one", 16.0),
        row("two", 18.0),
        row("mid", 7.0),
        given("mid", "gm", 2.0, 14.0),
        row("top", 26.0),
        row("many8", 144.0),
        row("many64", 8320.0),
        row("leaf_k", 13.0),
        row("top_k", 106.0),
        row("leaf_o", 110.0),
        row("top_o", 22.0),
        row("leaf_all", 59.0),
        given("leaf_all", "g", 2.0, 116.0),
        row("mid_all", 175.0),
        row("top_all", 348.0),
    ];
    let mut wrong = Vec::new();
    let count = check("instances", &text, &rows, &mut wrong)?;
    report(&wrong, count);
    Ok(())
}

/// What the two set-ups of `desc` with `given` do: whether that of the model returns
/// without an error, whether that of an instance does, and what the latter logs as a
/// fatal error about a local parameter
fn set_ups(desc: &'static OsdiDescriptor, given: Option<(&str, f64)>) -> (bool, bool, Vec<String>) {
    let model = desc.new_model();
    if let Some((name, value)) = given {
        model.set_real_param(desc.param_id(name), value);
    }
    let model_ok = model.process_params().is_ok();
    record_log();
    let mut instance = model.new_instance();
    let instance_ok = instance.mock_simulation(&model, desc.num_terminals, 300.0).is_ok();
    let log = take_log();
    let fatal = log.iter().filter(|msg| msg.lvl == LOG_LVL_FATAL);
    (model_ok, instance_ok, fatal.map(|msg| msg.msg.clone()).collect())
}

/// The rows `rows` (a module, a parameter that is given, the local parameters that are
/// reported as out of their range) of the modules of `text`, in the three modes
fn reports(
    name: &str,
    text: &str,
    rows: &[(&str, Option<(&str, f64)>, &[&str])],
    wrong: &mut Vec<String>,
) -> Result<usize> {
    for (mode, (flag, ..)) in MODES.into_iter().enumerate() {
        let libs = match compiled(name, text, mode)? {
            Ok(libs) => libs,
            Err(why) => {
                wrong.push(format!("{name}{flag}: the file {why}"));
                continue;
            }
        };
        for &(module, given, params) in rows {
            let Some(desc) = find(libs, module) else {
                wrong.push(format!("{name}{flag} has no module {module}"));
                continue;
            };
            let expected: Vec<String> = params
                .iter()
                .map(|param| format!("local parameter {param} is out of bounds\n"))
                .collect();
            // the set-up of the model returns; that of the instance ends as with `$fatal`
            // if a value is out of its range
            let found = set_ups(desc, given);
            if found != (true, expected.is_empty(), expected.clone()) {
                wrong.push(format!(
                    "{name}{flag}: {module} with {given:?}: (the model is set up, the instance is \
                     set up, fatal messages) = {found:?}, expected messages {expected:?}"
                ));
            }
        }
    }
    Ok(3 * (1 + rows.len()))
}

/// A value outside of its range is reported by the set-up of the instance with the name
/// of the function and of the parameter, also where nothing reads the parameter
pub fn out_of_range() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    let out = "        parameter real k = 30.0 from [0:10];\n";
    let follows = function("f", "        parameter real k = 2.0 * g from [0:10];\n", "f = k * x;");
    let g = "    parameter real g = 4.0;\n";
    let mut text = String::new();
    let mut m = |name: &str, items: String| text += &module(name, &items);
    m("r_read", function("f", out, "f = k * x;") + A6);
    m("r_notread", function("f", out, "f = 2.0 * x;") + A6);
    m("r_notcalled", function("f", out, "f = k * x;") + "    analog I(p, n) <+ 5.0 * V(p, n);\n");
    m(
        "r_exclude",
        function("f", "        parameter real k = 5.0 from [0:10] exclude 5.0;\n", "f = k * x;")
            + A6,
    );
    m("r_follows", g.to_owned() + &follows + A6);
    m("r_int", function("f", "        parameter integer k = 30 from [0:10];\n", "f = k * x;") + A6);
    m(
        "r_arr",
        function(
            "f",
            "        parameter real k[0:1] = '{3.0, 40.0} from [0:10];\n",
            "f = (k[0] + k[1]) * x;",
        ) + A6,
    );
    m(
        "r_str",
        function(
            "f",
            "        parameter string s = \"abc\" exclude '{\"abc\", \"x\"};\n",
            "f = (s == \"abc\") ? 3.0 * x : 5.0 * x;",
        ) + A6,
    );
    m(
        "r_two",
        function("f", out, "f = k * x;")
            + &function("h", "        parameter real k = 50.0 from [0:10];\n", "h = k * x;")
            + "    analog I(p, n) <+ (f(2.0) + h(2.0)) * V(p, n);\n",
    );
    m(
        "r_localparam",
        function("f", "        localparam real k = 30.0 from [0:10];\n", "f = k * x;") + A6,
    );
    m(
        "r_fun_block",
        function("f", "", &format!("begin : fb\n    {out}            f = k * x;\n        end"))
            + A6,
    );
    // in an instance the name is that of the flattened text, as for a named block
    m("r_leaf", g.to_owned() + &follows + A6);
    m("r_top", "    r_leaf #(.g(20.0)) x1(p, n);\n".to_owned());
    let rows: [(&str, Option<(&str, f64)>, &[&str]); 18] = [
        ("r_read", None, &["f.k"]),
        ("r_notread", None, &["f.k"]),
        ("r_notcalled", None, &["f.k"]),
        ("r_exclude", None, &["f.k"]),
        ("r_follows", None, &[]),
        ("r_follows", Some(("g", 5.0)), &[]),
        ("r_follows", Some(("g", 5.000001)), &["f.k"]),
        ("r_follows", Some(("g", 20.0)), &["f.k"]),
        ("r_follows", Some(("g", 1e30)), &["f.k"]),
        ("r_follows", Some(("g", -1e-30)), &["f.k"]),
        ("r_int", None, &["f.k"]),
        ("r_arr", None, &["f.k"]),
        ("r_str", None, &["f.s"]),
        ("r_two", None, &["f.k", "h.k"]),
        ("r_localparam", None, &["f.k"]),
        ("r_fun_block", None, &["f.fb.k"]),
        ("r_leaf", None, &[]),
        ("r_top", None, &["x1__f.k"]),
    ];
    let mut wrong = Vec::new();
    let count = reports("out_of_range", &text, &rows, &mut wrong)?;
    report(&wrong, count);
    Ok(())
}

/// The items of a module `m` (of a module `leaf` that `m` instantiates where `leaf` is
/// written) that are an error. The first eleven ended the compiler before or compiled; the
/// others were refused before (controls).
const REFUSED: &[(&str, &str)] = &[
    // the value or the range reads an argument, the value of the function or an element
    // of an argument: no constant expression
    ("argument", "PARAM real k = x + 1.0;"),
    ("argument_twice", "PARAM real k = x + 2.0 * x;"),
    ("argument_integer", "PARAM integer k = x;"),
    ("argument_in_range", "PARAM real k = 1.0 from [0:x];"),
    ("argument_excluded", "PARAM real k = 1.0 exclude x;"),
    ("argument_in_call", "PARAM real k = exp(x);"),
    ("argument_in_array", "PARAM real k[0:1] = '{1.0, x};"),
    ("value_of_function", "PARAM real k = f + 1.0;"),
    ("localparam_argument", "localparam real k = x + 1.0;"),
    ("not_called", "NOTCALLED PARAM real k = x + 1.0;"),
    ("instantiated", "LEAF PARAM real k = x + 1.0;"),
    // a variable of the function
    ("control_variable", "real t;\n        PARAM real k = t + 1.0;"),
    ("control_array_variable", "real w[0:1];\n        PARAM real k = w[0] + 1.0;"),
    ("control_variable_excluded", "real t;\n        PARAM real k = 1.0 exclude t;"),
    // a parameter that is declared later, in the function and in the module
    ("control_later", "PARAM real a = k + 1.0;\n        PARAM real k = 3.0;"),
    ("control_later_of_module", "LATER PARAM real k = 2.0 * g;"),
    // a value that calls the function, above the function
    ("control_parameter_above", "ABOVE parameter real q = f(2.0);"),
    ("control_localparam_above", "ABOVE localparam real q = f(2.0);"),
    ("control_range_above", "ABOVE parameter real q = 1.0 from [0.0:f(2.0)];"),
    // nothing reads the parameter from outside, and nothing gives it a value
    ("control_path", "OUTSIDE f.k"),
    ("control_name_outside", "OUTSIDE k"),
    ("control_instantiation", "LEAF #(.k(5.0))"),
    ("control_by_order", "LEAF #(1.0, 2.0)"),
    // other errors
    ("control_temperature", "PARAM real k = $temperature;"),
    ("control_mfactor", "PARAM real k = 3.0 * $mfactor;"),
    ("control_twice", "PARAM real k = 3.0;\n        PARAM real k = 4.0;"),
    ("control_like_argument", "PARAM real x = 3.0;"),
    ("control_like_function", "PARAM real f = 3.0;"),
    ("control_calls_itself", "PARAM real k = f(3.0);"),
    ("control_aliasparam", "PARAM real k = 3.0;\n        aliasparam ka = k;"),
];

/// What is an error is refused in the three modes, and does not end the compiler
pub fn refused() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    let mut files = Vec::new();
    for &(name, form) in REFUSED {
        let plain = "        parameter real k = 3.0;\n";
        let text = if let Some(read) = form.strip_prefix("OUTSIDE ") {
            let reads = format!("    analog I(p, n) <+ (f(2.0) + {read}) * V(p, n);\n");
            module("m", &(function("f", plain, "f = k * x;") + &reads))
        } else if let Some(values) = form.strip_prefix("LEAF #") {
            let leaf =
                "    parameter real g = 4.0;\n".to_owned() + &function("f", plain, "f = k * x;");
            module("leaf", &(leaf + A6)) + &module("m", &format!("    leaf #{values} x1(p, n);\n"))
        } else if let Some(decl) = form.strip_prefix("ABOVE ") {
            let items = format!("    {decl}\n{}", function("f", plain, "f = k * x;"));
            module("m", &(items + "    analog I(p, n) <+ q * V(p, n);\n"))
        } else {
            let (place, decls) = match form.split_once(' ') {
                Some((place @ ("NOTCALLED" | "LEAF" | "LATER"), decls)) => (place, decls),
                _ => ("", form),
            };
            let decls = format!("        {}\n", decls.replace("PARAM", "parameter"));
            // the function reads the parameter where it is a single value named `k`
            let reads = !(name.contains("array") || name.contains("like_"));
            let f = function("f", &decls, if reads { "f = k * x;" } else { "f = 2.0 * x;" });
            match place {
                "NOTCALLED" => module("m", &(f + "    analog I(p, n) <+ 5.0 * V(p, n);\n")),
                "LEAF" => module("leaf", &(f + A6)) + &module("m", "    leaf x1(p, n);\n"),
                "LATER" => module("m", &(f + "    parameter real g = 4.0;\n" + A6)),
                _ => module("m", &(f + A6)),
            }
        };
        files.push((name, text));
    }

    let dir = Utf8PathBuf::try_from(std::env::temp_dir())?;
    let mut wrong = Vec::new();
    for (mode, (flag, compact, unoptimized)) in MODES.into_iter().enumerate() {
        for (name, text) in &files {
            let file = dir.join(format!("openvaf_function_params_refused_{name}_{mode}.va"));
            std::fs::write(&file, format!("`include \"disciplines.vams\"\n{text}"))?;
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

/// What was right before, and stays: a parameter of a named block, a function that reads
/// a parameter of the module, and a function's parameter that no code reads
pub fn controls() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    let block = |decl: &str, stmt: &str| {
        format!(
            "    real y;\n    analog begin : blk\n        {decl}\n        {stmt}\n        I(p, n) \
             <+ y * V(p, n);\n    end\n"
        )
    };
    let plain = "        parameter real k = 3.0;\n";
    let mut text = String::new();
    let mut m = |name: &str, items: String| text += &module(name, &items);
    m("b_param", block("parameter real k = 3.0;", "y = 2.0 * k;"));
    m(
        "b_follows",
        "    parameter real g = 1.0;\n".to_owned()
            + &block("parameter real k = 3.0 * g from [0:10];", "y = 2.0 * k;"),
    );
    m("b_given", block("parameter real k = 3.0;", "y = $param_given(k) ? 14.0 : 10.0;"));
    m(
        "f_modparam",
        "    parameter real k = 3.0;\n".to_owned() + &function("f", "", "f = k * x;") + A6,
    );
    m("f_notcalled", function("f", plain, "f = k * x;") + "    analog I(p, n) <+ 5.0 * V(p, n);\n");
    m("f_notread", function("f", plain, "f = 2.0 * x;") + A6);
    m(
        "f_array_notread",
        function("f", "        parameter real k[0:1] = '{3.0, 4.0};\n", "f = 2.0 * x;") + A6,
    );
    m(
        "f_call_removed",
        function("f", plain, "f = k * x;")
            + "    real y;\n    analog begin\n        y = 5.0;\n        if (0) y = f(2.0);\n        \
               I(p, n) <+ y * V(p, n);\n    end\n",
    );
    m("f_dead_branch", function("f", plain, "f = (x > 100.0) ? k : x;") + A6);
    let rows = [
        row("b_param", 6.0),
        row("b_follows", 6.0),
        given("b_follows", "g", 0.5, 3.0),
        row("b_given", 10.0),
        row("f_modparam", 6.0),
        given("f_modparam", "k", 0.5, 1.0),
        row("f_notcalled", 5.0),
        row("f_notread", 4.0),
        row("f_array_notread", 4.0),
        row("f_call_removed", 5.0),
        row("f_dead_branch", 2.0),
    ];
    let mut wrong = Vec::new();
    let mut count = check("controls", &text, &rows, &mut wrong)?;

    // the reports of a block's parameter and of a localparam of the module
    let out = "parameter real k = 30.0 from [0:10];";
    let mut text = String::new();
    let mut m = |name: &str, items: String| text += &module(name, &items);
    m("b_out", block(out, "y = 2.0 * k;"));
    m("b_out_notread", block(out, "y = 2.0;"));
    m(
        "l_out",
        "    localparam real k = 30.0 from [0:10];\n    analog I(p, n) <+ k * V(p, n);\n"
            .to_owned(),
    );
    let rows: [(&str, Option<(&str, f64)>, &[&str]); 3] =
        [("b_out", None, &["blk.k"]), ("b_out_notread", None, &["blk.k"]), ("l_out", None, &["k"])];
    count += reports("controls_reports", &text, &rows, &mut wrong)?;
    // a parameter of the module outside of its range is an error of the model's set-up
    let text = module(
        "p_out",
        "    parameter real k = 30.0 from [0:10];\n    analog I(p, n) <+ k * V(p, n);\n",
    );
    for mode in 0..MODES.len() {
        count += 1;
        let refused = compiled("controls_module", &text, mode)?
            .is_ok_and(|libs| libs[0].new_model().process_params().is_err());
        if !refused {
            wrong.push(format!("controls{}: p_out is not refused by the model", MODES[mode].0));
        }
    }
    report(&wrong, count);
    Ok(())
}
