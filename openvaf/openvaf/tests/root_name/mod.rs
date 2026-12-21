//! The word `root` is a name, and `$root` is the front of a path and nothing else.
//!
//! "Keywords are predefined nonescaped identifiers that define Verilog-AMS language
//! constructs. An escaped identifier shall not be treated as a keyword. Verilog-AMS reserves
//! the keywords listed in Table B.1." (Verilog-AMS 2023, Annex B). The table has `return`,
//! `rnmos` and `rpmos` and no `root`: a net, a port, a parameter, a variable, a branch, a
//! block, an analog function, an argument, a genvar, an instance and a module can have that
//! name. "Neither the leading backslash character nor the terminating white space is
//! considered to be part of the identifier. Therefore, an escaped identifier \cpu3 is
//! treated the same as a non-escaped identifier cpu3." (2.8.1): `\root ` is the same name.
//!
//! "hierarchical_identifier ::= [ $root . ] { identifier [ [ constant_expression ] ] . }
//! identifier" (Syntax 6-9): `$root` stands in front of the first name of a path, and
//! nowhere else.
//!
//! Before, the word `root` was read as `$root`. Where a name is declared it was refused
//! (`unexpected token 'root'; expected identifier`), where a value is read it ended the
//! compiler (`internal error: entered unreachable code`), as `$root` by itself did, and in
//! a path it was `$root`: `root.m.g` was `$root.m.g`. A `$root` behind one name was read
//! without what stands in front of it: `zz.$root.g` was `g`, without a message.
//!
//! [`items`], [`instances`] and [`many`] hold a file of modules that have something named
//! `root` against its twin, the same text with the name `r00t`: the two have the same
//! descriptors, residuals and Jacobian but for the name, and each module has the
//! conductance that is worked out by hand, without `-s`, with it and with `-O 0`.
//! [`refused`] has what is an error (the messages with their places are in the UI tests
//! `root_*.va`), and [`controls`] the paths with `$root` and the names that look like the
//! word, which were right before.

use std::ffi::CStr;
use std::fmt::Write;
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
#[derive(Clone, Copy)]
enum Given {
    Real(f64),
    Int(i32),
    Str(&'static CStr),
}

/// A module of a file, the parameter that is given (nothing is given for `None`), and the
/// conductance in siemens that its first port then has to the others, worked out by hand
type Row = (&'static str, Option<(&'static str, Given)>, f64);

/// `text` with the name `r00t` in place of the name `root`: the word by itself, the
/// escaped identifier `\root ` and the word behind the name of an instance in a name that
/// the compiler makes (`x1__root`), and not `$root`
fn twin(text: &str) -> String {
    let word = |c: u8| c.is_ascii_alphanumeric() || c == b'_' || c == b'$';
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while at < bytes.len() {
        let is_name = bytes[at..].starts_with(b"root")
            && (at == 0 || !word(bytes[at - 1]) || bytes[..at].ends_with(b"__"))
            && (!bytes.get(at + 4).is_some_and(|c| word(*c)) || bytes[at + 4..].starts_with(b"__"));
        if is_name {
            out.extend_from_slice(b"r00t");
            at += 4;
        } else {
            out.push(bytes[at]);
            at += 1;
        }
    }
    String::from_utf8(out).expect("a name is replaced by a name")
}

fn module_item(name: &str, ports: &str, items: &str) -> String {
    format!(
        "module {name}({ports});\n    inout {ports};\n    electrical {ports};\n{items}endmodule\n"
    )
}

/// The module `name` with the ports `p` and `n` and the items `items`
fn module(name: &str, items: &str) -> String {
    module_item(name, "p, n", items)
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
        .join(format!("openvaf_root_name_{name}_{mode}.va"));
    std::fs::write(&file, text)?;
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

/// The conductance at the first port of `desc`: what flows into it with 1 V there and 0 V
/// at every other node, with `given` set
fn conductance(desc: &'static OsdiDescriptor, given: Option<(&str, Given)>) -> Result<f64> {
    let model = desc.new_model();
    if let Some((name, value)) = given {
        let id = desc.param_id(name);
        match value {
            Given::Real(value) => model.set_real_param(id, value),
            Given::Int(value) => model.set_int_param(id, value),
            Given::Str(value) => model.set_str_param(id, value),
        }
    }
    model.process_params()?;
    let mut instance = model.new_instance();
    let mut sim = instance.mock_simulation(&model, desc.num_terminals, 300.0)?;
    let first = unsafe { osdi_str(desc.nodes()[0].name) };
    sim.set_voltage(first, 1.0);
    instance.eval(&model, &mut sim, EvalFlags::ANALYSIS_DC);
    instance.load_dae(&model, &mut sim);
    Ok(sim.read_residual(first).0)
}

/// What a simulator sees of a module at three operating points: its nodes in the order
/// of the descriptor, and for each point the residuals of every node and the Jacobian
/// entry of every pair of nodes (`None` where the module has none)
#[derive(PartialEq, Debug)]
struct Seen {
    nodes: Vec<String>,
    residuals: Vec<(f64, f64)>,
    jacobian: Vec<Option<(f64, f64)>>,
}

fn seen(desc: &'static OsdiDescriptor) -> Result<Seen> {
    let model = desc.new_model();
    model.process_params()?;
    let mut found = Seen { nodes: Vec::new(), residuals: Vec::new(), jacobian: Vec::new() };
    for point in 0..3 {
        let mut instance = model.new_instance();
        let mut sim = instance.mock_simulation(&model, desc.num_terminals, 300.0)?;
        let nodes: Vec<&'static str> =
            sim.nodes.iter().copied().filter(|node| *node != "gnd").collect();
        for (k, node) in nodes.iter().enumerate() {
            sim.set_voltage(node, 0.3 + 0.17 * k as f64 - 0.45 * point as f64);
        }
        instance.eval(&model, &mut sim, EvalFlags::ANALYSIS_DC);
        instance.load_dae(&model, &mut sim);
        for node in &nodes {
            found.residuals.push(sim.read_residual(node));
            for other in &nodes {
                found.jacobian.push(sim.read_jacobian_entry(node, other));
            }
        }
        found.nodes = nodes.iter().map(|node| twin(node)).collect();
    }
    Ok(found)
}

fn close(found: f64, hand: f64) -> bool {
    (found - hand).abs() <= 1e-12 * hand.abs()
}

/// The modules of `text` against those of its twin and against `rows`, in the three
/// modes: what is not as expected goes to `wrong`. Returns the number of checks.
fn check(name: &str, text: &str, rows: &[Row], wrong: &mut Vec<String>) -> Result<usize> {
    let mut count = 0;
    for (mode, (flag, ..)) in MODES.into_iter().enumerate() {
        // the twin first: it has the hand values with any compiler
        count += 1;
        let twins = match compiled(&format!("{name}_twin"), &twin(text), mode)? {
            Ok(twins) => twins,
            Err(why) => {
                wrong.push(format!("{name}{flag}: the twin {why}"));
                continue;
            }
        };
        let by_name = |libs: &'static [OsdiDescriptor], module: &str| {
            libs.iter().find(|desc| unsafe { osdi_str(desc.name) } == module)
        };
        for &(module, given, hand) in rows {
            count += 1;
            let given = given.map(|(param, value)| (twin(param), value));
            let given = given.as_ref().map(|(param, value)| (param.as_str(), *value));
            match by_name(twins, &twin(module)) {
                Some(desc) => {
                    let found = conductance(desc, given)?;
                    if !close(found, hand) {
                        wrong.push(format!(
                            "{name}{flag}: the twin of {module} with {:?} has {found:e} S, by \
                             hand {hand:e} S",
                            given.map(|(param, _)| param)
                        ));
                    }
                }
                None => wrong.push(format!("{name}{flag}: the twin has no module {module}")),
            }
        }

        count += 1;
        let libs = match compiled(name, text, mode)? {
            Ok(libs) => libs,
            Err(why) => {
                wrong.push(format!("{name}{flag}: the file {why}"));
                continue;
            }
        };
        let names = |libs: &'static [OsdiDescriptor]| -> Vec<String> {
            libs.iter().map(|desc| twin(unsafe { osdi_str(desc.name) })).collect()
        };
        if names(libs) != names(twins) {
            wrong.push(format!("{name}{flag}: modules {:?}, twin {:?}", names(libs), names(twins)));
            continue;
        }
        for (desc, other) in libs.iter().zip(twins) {
            count += 2;
            let module = unsafe { osdi_str(desc.name) };
            if twin(&format!("{desc:?}")) != format!("{other:?}") {
                wrong.push(format!(
                    "{name}{flag}: the descriptor of {module} is\n{desc:?}\nand that of its twin \
                     is\n{other:?}"
                ));
                continue;
            }
            let (found, expected) = (seen(desc)?, seen(other)?);
            if found != expected {
                wrong.push(format!(
                    "{name}{flag}: {module} is not its twin: {found:?}, expected {expected:?}"
                ));
            }
        }
        for &(module, given, hand) in rows {
            count += 1;
            match by_name(libs, module) {
                Some(desc) => {
                    let found = conductance(desc, given)?;
                    if !close(found, hand) {
                        wrong.push(format!(
                            "{name}{flag}: {module} with {:?} has {found:e} S, by hand {hand:e} S",
                            given.map(|(param, _)| param)
                        ));
                    }
                }
                None => wrong.push(format!("{name}{flag}: no module {module}")),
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

/// Each kind of item with the name `root`, one module for each
const ITEMS: &[(&str, &str, &str)] = &[
    (
        "m_net",
        "p, n",
        "    electrical root;\n    analog begin\n        I(p, root) <+ 2.0 * V(p, root);\n        \
         I(root, n) <+ 2.0 * V(root, n);\n    end\n",
    ),
    ("m_port", "p, root", "    analog I(p, root) <+ 3.0 * V(p, root);\n"),
    ("m_param", "p, n", "    parameter real root = 5.0;\n    analog I(p, n) <+ root * V(p, n);\n"),
    (
        "m_iparam",
        "p, n",
        "    parameter integer root = 2;\n    analog I(p, n) <+ root * V(p, n);\n",
    ),
    (
        "m_sparam",
        "p, n",
        "    parameter string root = \"cd\";\n    analog I(p, n) <+ ((root == \"ab\") ? 3.0 : 5.0) \
         * V(p, n);\n",
    ),
    (
        "m_localparam",
        "p, n",
        "    localparam real root = 5.0;\n    analog I(p, n) <+ root * V(p, n);\n",
    ),
    (
        "m_alias",
        "p, n",
        "    parameter real g = 5.0;\n    aliasparam root = g;\n    analog I(p, n) <+ g * V(p, \
         n);\n",
    ),
    (
        "m_var",
        "p, n",
        "    real root;\n    analog begin\n        root = 2.0;\n        I(p, n) <+ root * V(p, \
         n);\n    end\n",
    ),
    (
        "m_ivar",
        "p, n",
        "    integer root;\n    analog begin\n        root = 2;\n        I(p, n) <+ root * V(p, \
         n);\n    end\n",
    ),
    (
        "m_svar",
        "p, n",
        "    string root;\n    analog begin\n        root = \"ab\";\n        I(p, n) <+ ((root == \
         \"ab\") ? 3.0 : 5.0) * V(p, n);\n    end\n",
    ),
    ("m_varinit", "p, n", "    real root = 2.0;\n    analog I(p, n) <+ root * V(p, n);\n"),
    (
        "m_arrvar",
        "p, n",
        "    real root[0:1];\n    analog begin\n        root[0] = 3.0;\n        root[1] = 4.0;\n        \
         I(p, n) <+ (root[0] + root[1]) * V(p, n);\n    end\n",
    ),
    ("m_branch", "p, n", "    branch (p, n) root;\n    analog I(root) <+ 4.0 * V(root);\n"),
    (
        "m_block",
        "p, n",
        "    analog begin : root\n        real t;\n        t = 6.0;\n        I(p, n) <+ t * V(p, \
         n);\n    end\n",
    ),
    (
        "m_blockpath",
        "p, n",
        "    analog begin\n        begin : root\n            parameter real k = 3.0;\n            \
         real t;\n            t = 2.0 * k;\n        end\n        I(p, n) <+ (root.t + root.k) * \
         V(p, n);\n    end\n",
    ),
    (
        "m_function",
        "p, n",
        "    analog function real root;\n        input x;\n        real x;\n        root = 7.0 * \
         x;\n    endfunction\n    analog I(p, n) <+ root(1.0) * V(p, n);\n",
    ),
    (
        "m_arg",
        "p, n",
        "    analog function real f;\n        input root;\n        real root;\n        f = 2.0 * \
         root;\n    endfunction\n    analog I(p, n) <+ f(1.5) * V(p, n);\n",
    ),
    (
        "m_funvar",
        "p, n",
        "    analog function real f;\n        input x;\n        real x;\n        real root;\n        \
         begin\n            root = 2.0 * x;\n            f = root;\n        end\n    \
         endfunction\n    analog I(p, n) <+ f(1.5) * V(p, n);\n",
    ),
    (
        "m_genvar",
        "p, n",
        "    genvar root;\n    analog begin\n        for (root = 0; root < 2; root = root + 1) \
         begin\n            I(p, n) <+ (root + 1.0) * V(p, n);\n        end\n    end\n",
    ),
    (
        "m_attr",
        "p, n",
        "    parameter real g = 4.0;\n    (* root = 1 *) real t;\n    analog begin\n        t = \
         g;\n        I(p, n) <+ t * V(p, n);\n    end\n",
    ),
    (
        "m_path",
        "p, n",
        "    parameter real root = 5.0;\n    analog I(p, n) <+ m_path.root * V(p, n);\n",
    ),
    // declared with the escape character and read without it, and the other way round
    (
        "m_escaped",
        "p, n",
        "    real \\root ;\n    analog begin\n        root = 2.0;\n        I(p, n) <+ root * V(p, \
         n);\n    end\n",
    ),
    (
        "m_escparam",
        "p, n",
        "    parameter real root = 5.0;\n    analog I(p, n) <+ \\root  * V(p, n);\n",
    ),
    (
        "root",
        "p, n",
        "    parameter real g = 4.0;\n    analog I(p, n) <+ $root.root.g * V(p, n);\n",
    ),
];

/// The hand values of [`ITEMS`]: the conductance that the text of each module says
const ITEM_ROWS: &[Row] = &[
    ("m_net", None, 2.0),
    ("m_port", None, 3.0),
    ("m_param", None, 5.0),
    ("m_param", Some(("root", Given::Real(0.5))), 0.5),
    ("m_param", Some(("root", Given::Real(1e30))), 1e30),
    ("m_param", Some(("root", Given::Real(1e-30))), 1e-30),
    ("m_iparam", None, 2.0),
    ("m_iparam", Some(("root", Given::Int(7))), 7.0),
    ("m_sparam", None, 5.0),
    ("m_sparam", Some(("root", Given::Str(c"ab"))), 3.0),
    ("m_localparam", None, 5.0),
    ("m_alias", None, 5.0),
    ("m_alias", Some(("g", Given::Real(0.5))), 0.5),
    ("m_var", None, 2.0),
    ("m_ivar", None, 2.0),
    ("m_svar", None, 3.0),
    ("m_varinit", None, 2.0),
    ("m_arrvar", None, 7.0),
    ("m_branch", None, 4.0),
    ("m_block", None, 6.0),
    ("m_blockpath", None, 9.0),
    ("m_function", None, 7.0),
    ("m_arg", None, 3.0),
    ("m_funvar", None, 3.0),
    ("m_genvar", None, 3.0),
    ("m_attr", None, 4.0),
    ("m_path", None, 5.0),
    ("m_escaped", None, 2.0),
    ("m_escparam", None, 5.0),
    ("m_escparam", Some(("root", Given::Real(0.5))), 0.5),
    ("root", None, 4.0),
    ("root", Some(("g", Given::Real(0.5))), 0.5),
];

fn file(modules: &[(&str, &str, &str)]) -> String {
    let mut text = String::from("`include \"disciplines.vams\"\n");
    for (name, ports, items) in modules {
        text += &module_item(name, ports, items);
    }
    text
}

/// A net, a port, a parameter of each type, a localparam, an aliasparam, a variable of
/// each type, with a first value and an array, a branch, a block and a path into it, an
/// analog function, an argument and a variable of one, a genvar, an attribute, the name
/// behind the name of its module, the escaped name, and a module: each named `root`, each
/// with its hand value and as its twin
pub fn items() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    let mut wrong = Vec::new();
    let text = file(ITEMS);
    let count = check("items", &text, ITEM_ROWS, &mut wrong)?;

    // the alias is a name of the parameter `g`
    let alias: Vec<_> = ITEMS.iter().copied().filter(|(name, ..)| *name == "m_alias").collect();
    match compiled("items_alias", &file(&alias), 0)? {
        Ok(libs) => {
            let said = format!("{:?}", libs[0]);
            if !said.contains("param \"g\", \"root\"\n") {
                wrong.push(format!("m_alias: no parameter with the names g and root:\n{said}"));
            }
        }
        Err(why) => wrong.push(format!("m_alias by itself {why}")),
    }
    report(&wrong, count + 1);
    Ok(())
}

/// Something named `root` on both sides of an instance: in the module that has the
/// instance and in the module of the instance, as the name of the instance and as the name
/// of the module, by a path (`x1.root`, `root.root`, `$root.root.g`), by the name of a
/// parameter (`#(.root(2.0))`) and of a port (`.root(p)`); at one, two and three levels
const INSTANCES: &[(&str, &str, &str)] = &[
    ("leafp", "p, n", "    parameter real root = 3.0;\n    analog I(p, n) <+ root * V(p, n);\n"),
    (
        "leafn",
        "p, n",
        "    electrical root;\n    analog begin\n        I(p, root) <+ 2.0 * V(p, root);\n        \
         I(root, n) <+ 2.0 * V(root, n);\n    end\n",
    ),
    ("leafport", "root, n", "    analog I(root, n) <+ 3.0 * V(root, n);\n"),
    (
        "leafv",
        "p, n",
        "    real root;\n    analog begin\n        root = 3.0 * V(p, n);\n        I(p, n) <+ \
         root;\n    end\n",
    ),
    (
        "leafb",
        "p, n",
        "    analog begin : root\n        parameter real k = 3.0;\n        real t;\n        t = \
         k;\n        I(p, n) <+ t * V(p, n);\n    end\n",
    ),
    (
        "leaff",
        "p, n",
        "    analog function real root;\n        input x;\n        real x;\n        root = 3.0 * \
         x;\n    endfunction\n    analog I(p, n) <+ root(V(p, n));\n",
    ),
    ("leafbr", "p, n", "    branch (p, n) root;\n    analog I(root) <+ 3.0 * V(root);\n"),
    (
        "t_param",
        "p, n",
        "    parameter real root = 5.0;\n    leafp #(.root(2.0 * root)) x1(p, n);\n    analog I(p, \
         n) <+ (root + x1.root) * V(p, n);\n",
    ),
    (
        "t_net",
        "p, n",
        "    electrical root;\n    leafn x1(p, root);\n    leafn x2(root, n);\n    analog I(p, \
         root) <+ 4.0 * V(p, root);\n",
    ),
    (
        "t_port",
        "root, n",
        "    leafport x1(.root(root), .n(n));\n    analog I(root, n) <+ 2.0 * V(root, n);\n",
    ),
    (
        "t_inst",
        "p, n",
        "    leafp #(.root(2.0)) root(p, n);\n    analog I(p, n) <+ root.root * V(p, n);\n",
    ),
    (
        "t_var",
        "p, n",
        "    real root;\n    leafv x1(p, n);\n    analog begin\n        root = 2.0 * V(p, n);\n        \
         I(p, n) <+ root;\n    end\n",
    ),
    (
        "t_block",
        "p, n",
        "    leafb x1(p, n);\n    analog begin : root\n        real t;\n        t = 2.0;\n        \
         I(p, n) <+ (t + x1.root.k) * V(p, n);\n    end\n",
    ),
    (
        "t_function",
        "p, n",
        "    analog function real root;\n        input x;\n        real x;\n        root = 2.0 * \
         x;\n    endfunction\n    leaff x1(p, n);\n    analog I(p, n) <+ root(V(p, n)) + \
         x1.root(V(p, n));\n",
    ),
    (
        "t_branch",
        "p, n",
        "    branch (p, n) root;\n    leafbr x1(p, n);\n    analog I(root) <+ 2.0 * V(root) + 1.0 \
         * V(x1.root);\n",
    ),
    (
        "root",
        "p, n",
        "    parameter real g = 4.0;\n    analog I(p, n) <+ $root.root.g * V(p, n);\n",
    ),
    ("t_module", "p, n", "    root x1(p, n);\n    root #(.g(1.0)) x2(p, n);\n"),
    (
        "mid",
        "p, n",
        "    parameter real q = 2.0;\n    leafp #(.root(q)) root(p, n);\n    analog I(p, n) <+ \
         root.root * V(p, n);\n",
    ),
    (
        "top2",
        "p, n",
        "    parameter real q = 5.0;\n    mid #(.q(q)) root(p, n);\n    analog I(p, n) <+ \
         root.root.root * V(p, n);\n",
    ),
    (
        "top3",
        "p, n",
        "    parameter real q = 5.0;\n    top2 #(.q(q)) root(p, n);\n    analog I(p, n) <+ \
         root.root.root.root * V(p, n);\n",
    ),
    (
        "lv",
        "p, n",
        "    real root;\n    analog function real f;\n        input root;\n        real root;\n        \
         f = 2.0 * root;\n    endfunction\n    analog begin\n        root = 1.0;\n        begin : \
         blk\n            real root;\n            root = 3.0;\n            I(p, n) <+ root * V(p, \
         n);\n        end\n        I(p, n) <+ (root + f(1.0)) * V(p, n);\n    end\n",
    ),
    ("l1", "p, n", "    lv x1(p, n);\n"),
    ("l2", "p, n", "    l1 x1(p, n);\n    l1 x2(p, n);\n"),
    ("l3", "p, n", "    l2 x1(p, n);\n"),
];

/// The hand values of [`INSTANCES`]. `t_param`: 2 * 5 in the instance and 5 + 10 beside
/// it. `mid`: `q` in the instance and `q` beside it; `top2` has that and `q`, `top3` that
/// and `q`. `lv`: 3 + 1 + 2.
const INSTANCE_ROWS: &[Row] = &[
    ("leafp", None, 3.0),
    ("leafn", None, 2.0),
    ("leafport", None, 3.0),
    ("leafv", None, 3.0),
    ("leafb", None, 3.0),
    ("leaff", None, 3.0),
    ("leafbr", None, 3.0),
    ("t_param", None, 25.0),
    ("t_param", Some(("root", Given::Real(0.5))), 2.5),
    ("t_net", None, 6.0),
    ("t_port", None, 5.0),
    ("t_inst", None, 4.0),
    ("t_var", None, 5.0),
    ("t_block", None, 8.0),
    ("t_function", None, 8.0),
    ("t_branch", None, 6.0),
    ("root", None, 4.0),
    ("t_module", None, 5.0),
    ("mid", None, 4.0),
    ("top2", None, 15.0),
    ("top2", Some(("q", Given::Real(1e30))), 3e30),
    ("top3", None, 20.0),
    ("top3", Some(("q", Given::Real(1e30))), 4e30),
    ("top3", Some(("q", Given::Real(1e-30))), 4e-30),
    ("lv", None, 6.0),
    ("l1", None, 6.0),
    ("l2", None, 12.0),
    ("l3", None, 12.0),
];

pub fn instances() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    let mut wrong = Vec::new();
    let count = check("instances", &file(INSTANCES), INSTANCE_ROWS, &mut wrong)?;
    report(&wrong, count);
    Ok(())
}

/// The name 8 and 64 times: `top8` and `top64` have that many instances of a module with
/// a parameter `root`, each given by its name and read by a path (the sum of `k * root`
/// in the instances and once more beside them: `n * (n + 1) * root`), `m8` and `m64` that
/// many blocks with a variable `root` and functions with an argument `root` (`k` of each:
/// `n * (n + 1)`)
pub fn many() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    let mut text = String::from("`include \"disciplines.vams\"\n");
    text +=
        &module("leafp", "    parameter real root = 3.0;\n    analog I(p, n) <+ root * V(p, n);\n");
    for n in [8, 64] {
        let mut items = String::from("    parameter real root = 1.0;\n");
        for k in 1..=n {
            writeln!(items, "    leafp #(.root({k}.0 * root)) x{k}(p, n);")?;
        }
        let read: Vec<String> = (1..=n).map(|k| format!("x{k}.root")).collect();
        writeln!(items, "    analog I(p, n) <+ ({}) * V(p, n);", read.join(" + "))?;
        text += &module(&format!("top{n}"), &items);

        let mut items = String::new();
        for k in 1..=n {
            write!(
                items,
                "    analog function real f{k};\n        input root;\n        real root;\n        \
                 f{k} = {k}.0 * root;\n    endfunction\n"
            )?;
        }
        items += "    analog begin\n";
        for k in 1..=n {
            write!(
                items,
                "        begin : b{k}\n            real root;\n            root = {k}.0;\n            \
                 I(p, n) <+ (root + f{k}(1.0)) * V(p, n);\n        end\n"
            )?;
        }
        items += "    end\n";
        text += &module(&format!("m{n}"), &items);
    }
    let rows: &[Row] = &[
        ("leafp", None, 3.0),
        ("top8", None, 72.0),
        ("top8", Some(("root", Given::Real(0.5))), 36.0),
        ("top8", Some(("root", Given::Real(1e30))), 72e30),
        ("top8", Some(("root", Given::Real(1e-30))), 72e-30),
        ("m8", None, 72.0),
        ("top64", None, 4160.0),
        ("top64", Some(("root", Given::Real(0.5))), 2080.0),
        ("m64", None, 4160.0),
    ];
    let mut wrong = Vec::new();
    let count = check("many", &text, rows, &mut wrong)?;
    report(&wrong, count);
    Ok(())
}

const G: &str = "    parameter real g = 4.0;\n";

/// A function for the files of [`refused`] that call one
const F: &str =
    "    analog function real f;\n        input x;\n        real x;\n        f = 2.0 * \
                 x;\n    endfunction\n";

/// The module `leaf` of the files of [`refused`] with an instance
const LEAF: &str = "    parameter real g = 3.0;\n    analog I(p, n) <+ g * V(p, n);\n";

/// What is an error: `$root` by itself, `$root` behind a name, and the word `root` where
/// nothing has that name. The name of each file, the items of its module `leaf` (none:
/// the file has no instance) and the items of its module `m`.
const REFUSED: &[(&str, Option<&str>, &str)] = &[
    // $root by itself
    ("alone", None, "    analog I(p, n) <+ $root * V(p, n);\n"),
    ("argument", None, "    analog I(p, n) <+ f($root) * V(p, n);\n"),
    ("called", None, "    analog I(p, n) <+ $root(1.0) * V(p, n);\n"),
    ("value", None, "    parameter real q = $root;\n    analog I(p, n) <+ q * V(p, n);\n"),
    (
        "range",
        None,
        "    parameter real q = 1.0 from [0:$root];\n    analog I(p, n) <+ q * V(p, n);\n",
    ),
    ("first_value", None, "    real y = $root;\n    analog I(p, n) <+ y * V(p, n);\n"),
    ("net", None, "    analog I(p, n) <+ g * V($root);\n"),
    ("branch", None, "    analog I($root) <+ g * V(p, n);\n"),
    ("port_flow", None, "    analog I(p, n) <+ g * V(p, n) + I(<$root>);\n"),
    ("given", None, "    analog I(p, n) <+ ($param_given($root) ? 1.0 : 2.0) * V(p, n);\n"),
    ("condition", None, "    analog if ($root) I(p, n) <+ g * V(p, n);\n"),
    (
        "event",
        None,
        "    analog begin\n        @(cross($root)) ;\n        I(p, n) <+ g * V(p, n);\n    end\n",
    ),
    (
        "strobe",
        None,
        "    analog begin\n        $strobe(\"%g\", $root);\n        I(p, n) <+ g * V(p, n);\n    \
         end\n",
    ),
    ("alone_in_leaf", Some("    analog I(p, n) <+ $root * V(p, n);\n"), "    leaf x1(p, n);\n"),
    (
        "alone_with_instance",
        Some(LEAF),
        "    leaf x1(p, n);\n    analog I(p, n) <+ $root * V(p, n);\n",
    ),
    // $root behind a name, or behind $root
    ("behind_module", None, "    analog I(p, n) <+ m.$root.g * V(p, n);\n"),
    ("behind_nothing", None, "    analog I(p, n) <+ zz.$root.g * V(p, n);\n"),
    ("behind_parameter", None, "    analog I(p, n) <+ g.$root.g * V(p, n);\n"),
    ("behind_root", None, "    analog I(p, n) <+ $root.$root.g * V(p, n);\n"),
    ("behind_root_module", None, "    analog I(p, n) <+ $root.$root.m.g * V(p, n);\n"),
    ("behind_nothing_module", None, "    analog I(p, n) <+ zz.$root.m.g * V(p, n);\n"),
    ("behind_in_net", None, "    analog I(p, n) <+ g * V(zz.$root.p, n);\n"),
    (
        "behind_in_value",
        None,
        "    parameter real q = zz.$root.g;\n    analog I(p, n) <+ q * V(p, n);\n",
    ),
    (
        "behind_in_given",
        None,
        "    analog I(p, n) <+ ($param_given(zz.$root.g) ? 1.0 : 2.0) * V(p, n);\n",
    ),
    (
        "behind_with_instance",
        Some(LEAF),
        "    leaf x1(p, n);\n    analog I(p, n) <+ zz.$root.g * V(p, n);\n",
    ),
    (
        "behind_instance",
        Some(LEAF),
        "    leaf x1(p, n);\n    analog I(p, n) <+ x1.$root.g * V(p, n);\n",
    ),
    (
        "behind_in_leaf",
        Some("    parameter real g = 3.0;\n    analog I(p, n) <+ zz.$root.g * V(p, n);\n"),
        "    leaf x1(p, n);\n",
    ),
    // the word where nothing has that name
    ("word_first", None, "    analog I(p, n) <+ root.m.g * V(p, n);\n"),
    ("word_second", None, "    analog I(p, n) <+ m.root.g * V(p, n);\n"),
    ("word_behind_nothing", None, "    analog I(p, n) <+ zz.root.g * V(p, n);\n"),
    ("word_alone", None, "    analog I(p, n) <+ root * V(p, n);\n"),
    ("word_called", None, "    analog I(p, n) <+ root(1.0) * V(p, n);\n"),
    ("word_net", None, "    analog I(p, n) <+ g * V(root, n);\n"),
    (
        "word_first_with_instance",
        Some(LEAF),
        "    leaf x1(p, n);\n    analog I(p, n) <+ root.m.x1.g * V(p, n);\n",
    ),
    (
        "word_in_instance",
        Some(LEAF),
        "    leaf x1(p, n);\n    analog I(p, n) <+ x1.root.g * V(p, n);\n",
    ),
    ("word_parameter_of_instance", Some(LEAF), "    leaf #(.root(2.0)) x1(p, n);\n"),
    ("word_port_of_instance", Some(LEAF), "    leaf x1(.root(p), .n(n));\n"),
];

/// Each file of [`REFUSED`] is refused, with `-s` and without, and none of them ends the
/// compiler
pub fn refused() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    let dir = Utf8PathBuf::try_from(std::env::temp_dir())?;
    let mut wrong = Vec::new();
    for compact in [true, false] {
        for (name, leaf, items) in REFUSED {
            let mut text = String::from("`include \"disciplines.vams\"\n");
            if let Some(leaf) = leaf {
                text += &module("leaf", leaf);
            }
            text += &module("m", &format!("{G}{F}{items}"));
            let file = dir.join(format!("openvaf_root_name_refused_{name}_{compact}.va"));
            std::fs::write(&file, &text)?;
            let what = match catch_unwind(AssertUnwindSafe(|| compiles(&file, compact))) {
                Ok(false) => continue,
                Ok(true) => "compiles",
                Err(_) => "ends the compiler with a panic",
            };
            wrong.push(format!("{name} (compact={compact}) {what}"));
        }
    }
    report(&wrong, 2 * REFUSED.len());
    Ok(())
}

/// What was right before: `$root` in front of a path, the escaped name where it is
/// written with the escape character everywhere, a macro and an argument of a macro with
/// the name, and names that have the word in them
const CONTROLS: &[(&str, &str, &str)] = &[
    ("c_param", "p, n", "    parameter real g = 4.0;\n    analog I(p, n) <+ $root.c_param.g * V(p, n);\n"),
    (
        "c_block",
        "p, n",
        "    analog begin\n        begin : blk\n            real t;\n            t = 6.0;\n        \
         end\n        I(p, n) <+ $root.c_block.blk.t * V(p, n);\n    end\n",
    ),
    ("c_leaf", "p, n", "    parameter real g = 3.0;\n    analog I(p, n) <+ g * V(p, n);\n"),
    (
        "c_inst",
        "p, n",
        "    c_leaf x1(p, n);\n    analog I(p, n) <+ $root.c_inst.x1.g * V(p, n);\n",
    ),
    ("c_net", "p, n", "    analog I(p, n) <+ 2.0 * V($root.c_net.p, n);\n"),
    (
        "c_value",
        "p, n",
        "    parameter real g = 4.0;\n    parameter real q = 2.0 * $root.c_value.g;\n    analog \
         I(p, n) <+ q * V(p, n);\n",
    ),
    (
        "c_given",
        "p, n",
        "    parameter real g = 4.0;\n    analog I(p, n) <+ ($param_given($root.c_given.g) ? 7.0 \
         : 5.0) * V(p, n);\n",
    ),
    (
        "c_fun",
        "p, n",
        "    parameter real g = 4.0;\n    analog function real f;\n        input x;\n        real \
         x;\n        f = x * $root.c_fun.g;\n    endfunction\n    analog I(p, n) <+ f(2.0) * V(p, \
         n);\n",
    ),
    (
        "c_space",
        "p, n",
        "    parameter real g = 4.0;\n    analog I(p, n) <+ $root . c_space . g * V(p, n);\n",
    ),
    (
        "c_newline",
        "p, n",
        "    parameter real g = 4.0;\n    analog I(p, n) <+ $root\n        .c_newline.g * V(p, \
         n);\n",
    ),
    (
        "c_escaped",
        "p, n",
        "    real \\root ;\n    analog begin\n        \\root  = 2.0;\n        I(p, n) <+ \\root  * \
         V(p, n);\n    end\n",
    ),
    (
        "c_escparam",
        "p, n",
        "    parameter real \\root  = 5.0;\n    analog I(p, n) <+ \\root  * V(p, n);\n",
    ),
    (
        "c_dollar",
        "p, n",
        "    real \\$root ;\n    analog begin\n        \\$root  = 2.0;\n        I(p, n) <+ \\$root  \
         * V(p, n);\n    end\n",
    ),
    ("c_macro", "p, n", "    analog I(p, n) <+ `root * V(p, n);\n"),
    ("c_macroarg", "p, n", "    analog I(p, n) <+ `twice(3.0) * V(p, n);\n"),
    (
        "c_upper",
        "p, n",
        "    real Root, ROOT, rooted, _root, root1;\n    analog begin\n        Root = 1.0; ROOT = \
         2.0; rooted = 3.0; _root = 4.0; root1 = 5.0;\n        I(p, n) <+ (Root + ROOT + rooted + \
         _root + root1) * V(p, n);\n    end\n",
    ),
];

/// The hand values of [`CONTROLS`]
const CONTROL_ROWS: &[Row] = &[
    ("c_param", None, 4.0),
    ("c_param", Some(("g", Given::Real(0.5))), 0.5),
    ("c_block", None, 6.0),
    ("c_leaf", None, 3.0),
    ("c_inst", None, 6.0),
    ("c_net", None, 2.0),
    ("c_value", None, 8.0),
    ("c_value", Some(("g", Given::Real(0.5))), 1.0),
    ("c_given", None, 5.0),
    ("c_given", Some(("g", Given::Real(1.0))), 7.0),
    ("c_fun", None, 8.0),
    ("c_space", None, 4.0),
    ("c_newline", None, 4.0),
    ("c_escaped", None, 2.0),
    ("c_escparam", None, 5.0),
    ("c_escparam", Some(("root", Given::Real(0.5))), 0.5),
    ("c_dollar", None, 2.0),
    ("c_macro", None, 2.0),
    ("c_macroarg", None, 6.0),
    ("c_upper", None, 15.0),
];

/// A control: these were right before the word became a name, and are as they were
pub fn controls() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    let text =
        file(CONTROLS).replacen('\n', "\n`define root 2.0\n`define twice(root) (2.0 * root)\n", 1);
    let mut wrong = Vec::new();
    let mut count = 0;
    for (mode, (flag, ..)) in MODES.into_iter().enumerate() {
        count += 1;
        let libs = match compiled("controls", &text, mode)? {
            Ok(libs) => libs,
            Err(why) => {
                wrong.push(format!("controls{flag}: the file {why}"));
                continue;
            }
        };
        for &(module, given, hand) in CONTROL_ROWS {
            count += 1;
            let desc = libs.iter().find(|desc| unsafe { osdi_str(desc.name) } == module);
            let Some(desc) = desc else {
                wrong.push(format!("controls{flag}: no module {module}"));
                continue;
            };
            let found = conductance(desc, given)?;
            if !close(found, hand) {
                wrong.push(format!(
                    "controls{flag}: {module} with {:?} has {found:e} S, by hand {hand:e} S",
                    given.map(|(param, _)| param)
                ));
            }
        }
    }
    report(&wrong, count);
    Ok(())
}
