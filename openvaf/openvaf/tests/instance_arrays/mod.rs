//! An array parameter of an instantiated module.
//!
//! "Verilog-AMS HDL includes behavioral extensions which utilize arrays. It requires these
//! arrays be initialized in their definitions and allows overriding their values, as with
//! other parameter types." "An array assigned to an instance of a module to override the
//! default value of an array parameter shall be of the exact size of the parameter array, as
//! determined by its declaration." (Verilog-AMS 2023, 3.4.4) "Here are the contexts in
//! Verilog-AMS where an array assignment pattern is allowed;" "Parameter array assignment in
//! an instantiation" (4.2.14).
//!
//! The items of an instance are items of the module that has it, each with the name of the
//! instance in front of its own. Before, an array parameter kept its bare name there: two
//! instances of a module with an array parameter were two arrays of one name ("'arr' was
//! already declared in this scope"), one instance had a parameter `arr` where every other
//! parameter of it is `x1__g`, and a name `arr` of the module that has the instance met it.
//! By name the array was "no parameter" of its module, and by order every element took a
//! place of its own: the pattern was dropped without a word and the values behind it went to
//! other parameters.
//!
//! Every case holds `top`, with instances, against `twin`: the same module written by hand
//! without instances, the array of the instance `x1` as `x1__arr`. The two are the same to a
//! simulator: the parameters (names, aliases, type, kind, number of values, description),
//! their values and given flags after a set-up with and without given values, the nodes,
//! and the residuals and the Jacobian at three points; without `-s`, with it, and with
//! `-O 0`. Where one conductance says it, its value is written here by hand.

use std::ffi::{c_char, CStr, CString};
use std::{ptr, slice};

use camino::Utf8PathBuf;
use mini_harness::Result;
use openvaf::{CompilationTermination, LLVMCodeGenOptLevel};

use crate::compile_opts;
use crate::load::{
    load_osdi_lib, osdi_str, EvalFlags, OsdiDescriptor, OsdiInstance, OsdiModel,
    ACCESS_FLAG_INSTANCE, ACCESS_FLAG_READ, ACCESS_FLAG_SET, PARA_TY_INT, PARA_TY_MASK,
    PARA_TY_REAL,
};

mod inner_ports;
pub use inner_ports::{
    alias_given, bus_bits_by_path, bus_bits_named_as_module, bus_bits_named_as_module_more,
    hidden_ports, hidden_ports_more, inner_names_more, made_names, names_in_every_place, no_marks,
    paths_behind_root, paths_into_blocks, written_words,
};

/// The ways a file is compiled: what it is called, `compact` (without `-s`), and `-O 0`
const MODES: [(&str, bool, bool); 3] =
    [("", true, false), (" (-s)", false, false), (" (-O 0)", true, true)];

const R2: &str = "    parameter real arr[0:1] = '{1.0, 2.0};
    analog I(a, b) <+ (arr[0] + 10.0 * arr[1]) * V(a, b);";
const R2_56: &str = "    parameter real arr[0:1] = '{5.0, 6.0};
    analog I(a, b) <+ (arr[0] + 10.0 * arr[1]) * V(a, b);";
const I2: &str = "    parameter integer arr[0:1] = '{3, 4};
    analog I(a, b) <+ (arr[0] + 10 * arr[1]) * V(a, b);";
const S2: &str = r#"    parameter string arr[0:1] = '{"ab", "cd"};
    analog I(a, b) <+ ((arr[0] == "ab" ? 1.0 : 2.0) + (arr[1] == "cd" ? 10.0 : 20.0)) * V(a, b);"#;
const R1: &str = "    parameter real arr[0:0] = '{5.0};
    analog I(a, b) <+ arr[0] * V(a, b);";
const IDXP: &str = "    parameter real arr[0:1] = '{1.0, 2.0};
    parameter integer k = 1;
    analog I(a, b) <+ arr[k] * V(a, b);";
const IDXL: &str = "    parameter real arr[0:1] = '{1.0, 2.0};
    integer i;
    real s;
    analog begin
        s = 0.0;
        for (i = 0; i < 2; i = i + 1)
            s = s + (i + 1) * arr[i];
        I(a, b) <+ s * V(a, b);
    end";
const IDXG: &str = "    parameter real arr[0:1] = '{1.0, 2.0};
    genvar g;
    analog begin
        for (g = 0; g < 2; g = g + 1)
            I(a, b) <+ (g + 1) * arr[g] * V(a, b);
    end";
const DFLT: &str = "    parameter real arr[0:1] = '{1.0, 2.0};
    parameter real pp = arr[1];
    analog I(a, b) <+ pp * V(a, b);";
const RNGE: &str = "    parameter real arr[0:1] = '{1.0, 2.0};
    parameter real q = 1.5 from [arr[0]:arr[1]];
    analog I(a, b) <+ q * V(a, b);";
const FSUM: &str = "    analog function real fsum;
        input x;
        real x[0:1];
        begin
            fsum = x[0] + 10.0 * x[1];
        end
    endfunction
";
const FUNC: &str = "    parameter real arr[0:1] = '{1.0, 2.0};
    analog function real fsum;
        input x;
        real x[0:1];
        begin
            fsum = x[0] + 10.0 * x[1];
        end
    endfunction
    analog I(a, b) <+ fsum(arr) * V(a, b);";
const FDFL: &str = "    parameter real arr[0:1] = '{1.0, 2.0};
    analog function real fsum;
        input x;
        real x[0:1];
        begin
            fsum = x[0] + 10.0 * x[1];
        end
    endfunction
    parameter real pp = fsum(arr);
    analog I(a, b) <+ pp * V(a, b);";
const GIVN: &str = "    parameter real arr[0:1] = '{1.0, 2.0};
    analog I(a, b) <+ (($param_given(arr) ? 50.0 : 70.0) + arr[0]) * V(a, b);";
const GIVE: &str = "    parameter real arr[0:1] = '{1.0, 2.0};
    analog I(a, b) <+ (($param_given(arr[0]) ? 50.0 : 70.0) + arr[0]) * V(a, b);";
const GDFL: &str = "    parameter real arr[0:1] = '{1.0, 2.0};
    parameter real seen = $param_given(arr) ? 8.0 : 9.0;
    analog I(a, b) <+ (seen + arr[0]) * V(a, b);";
const INST: &str = r#"    (* type = "instance" *) parameter real arr[0:1] = '{1.0, 2.0};
    analog I(a, b) <+ (arr[0] + 10.0 * arr[1]) * V(a, b);"#;
const ATTR: &str = r#"    (* desc = "weights", units = "S" *) parameter real arr[0:1] = '{1.0, 2.0};
    analog I(a, b) <+ (arr[0] + 10.0 * arr[1]) * V(a, b);"#;
const LOCL: &str = "    localparam real arr[0:1] = '{1.0, 2.0};
    analog I(a, b) <+ (arr[0] + 10.0 * arr[1]) * V(a, b);";
const LOCH: &str = "    localparam real arr[0:1] = '{1.0, 2.0};
    parameter real h = 1.0;
    analog I(a, b) <+ (100.0 * h + arr[0] + 10.0 * arr[1]) * V(a, b);";
const BLCK: &str = "    analog begin : blk
        parameter real arr[0:1] = '{1.0, 2.0};
        I(a, b) <+ (arr[0] + 10.0 * arr[1]) * V(a, b);
    end";
const LAPL: &str = "    parameter real num[0:1] = '{2.0, 0.0};
    parameter real den[0:1] = '{1.0, 1u};
    analog I(a, b) <+ laplace_nd(V(a, b), num, den);";
const ALIA: &str = "    parameter real arr[0:1] = '{1.0, 2.0};
    aliasparam coef = arr;
    analog I(a, b) <+ (arr[0] + 10.0 * arr[1]) * V(a, b);";
const DESC: &str = "    parameter real arr[2:0] = '{4.0, 2.0, 1.0};
    analog I(a, b) <+ (arr[2] + 10.0 * arr[0]) * V(a, b);";
const NEGR: &str = "    parameter real arr[-1:1] = '{4.0, 2.0, 1.0};
    analog I(a, b) <+ (arr[-1] + 10.0 * arr[1]) * V(a, b);";
const MDIM: &str = "    parameter real c[0:1][0:1] = '{'{1.0, 2.0}, '{3.0, 4.0}};
    analog I(a, b) <+ (c[0][1] + 10.0 * c[1][0]) * V(a, b);";
const G_ARR: &str = "    parameter real g = 1.0;
    parameter real arr[0:1] = '{1.0, 2.0};
    analog I(a, b) <+ (100.0 * g + arr[0] + 10.0 * arr[1]) * V(a, b);";
const ARR_H: &str = "    parameter real arr[0:1] = '{1.0, 2.0};
    parameter real h = 1.0;
    analog I(a, b) <+ (100.0 * h + arr[0] + 10.0 * arr[1]) * V(a, b);";
const G_ARR3_H: &str = "    parameter real g = 1.0;
    parameter real arr[0:2] = '{1.0, 2.0, 3.0};
    parameter real h = 1.0;
    analog I(a, b) <+ (1000.0 * g + 100.0 * h + arr[0] + 10.0 * arr[1] + 0.1 * arr[2]) * V(a, b);";
const SCAL: &str = "    parameter real g = 1.0;
    analog I(a, b) <+ g * V(a, b);";
const DFSC: &str = "    parameter real g = 2.0;
    parameter real arr[0:1] = '{g, 3.0 * g};
    analog I(a, b) <+ (arr[0] + 10.0 * arr[1]) * V(a, b);";
const VRNG: &str = "    parameter real arr[0:1] = '{1.0, 2.0} from [0:inf) exclude 5.0;
    analog I(a, b) <+ (arr[0] + 10.0 * arr[1]) * V(a, b);";
const ESCA: &str = r"    parameter real \a.r [0:1] = '{1.0, 2.0};
    analog I(a, b) <+ (\a.r [0] + 10.0 * \a.r [1]) * V(a, b);";
const FRD: &str = "    parameter real arr[0:1] = '{1.0, 2.0};
    analog function real fr;
        input x;
        real x;
        begin
            fr = x * arr[1];
        end
    endfunction
    analog I(a, b) <+ fr(V(a, b));";
const SELF: &str = "    parameter real arr[0:1] = '{1.0, 2.0};
    analog I(a, b) <+ (leaf.arr[0] + 10.0 * arr[1]) * V(a, b);";
const PARR: &str = "    parameter real arr[0:1] = '{1.0, 2.0};
    analog I(a, b) <+ (arr[0] + 10.0 * arr[1]) * V(a, b);";
const PARR_DECL: &str = "    parameter real arr[0:1] = '{1.0, 2.0};";
const AVAR: &str = "    real z[0:1];
    analog begin
        z[0] = V(a, b);
        z[1] = 2.0 * z[0];
        I(a, b) <+ z[0] + z[1];
    end";
const ABUS: &str = "    electrical [0:1] w;
    analog begin
        I(a, w[0]) <+ V(a, w[0]);
        I(w[0], w[1]) <+ 2.0 * V(w[0], w[1]);
        I(w[1], b) <+ 3.0 * V(w[1], b);
    end";
const SCG: &str = "    parameter real g = 1.0 from [0.5:10.0];
    parameter real h = 2.0;
    analog I(a, b) <+ (g + 10.0 * h + ($param_given(g) ? 100.0 : 0.0)) * V(a, b);";

/// The 300 values of [`r300`]: 0.001, 0.002, up to 0.3
fn v300() -> String {
    (1..=300).map(|k| format!("{}", k as f64 / 1000.0)).collect::<Vec<_>>().join(", ")
}

/// A leaf with an array of 300 elements that a loop reads
fn r300() -> String {
    format!(
        "    parameter real arr[0:299] = '{{{}}};
    integer i;
    real s;
    analog begin
        s = 0.0;
        for (i = 0; i < 300; i = i + 1)
            s = s + arr[i];
        I(a, b) <+ (s + arr[299]) * V(a, b);
    end",
        v300()
    )
}

/// The module `name` with the ports `ports` and the items `items`
fn module(name: &str, ports: &str, items: &str) -> String {
    format!(
        "module {name}({ports});\n    inout {ports};\n    electrical {ports};\n{}\nendmodule\n",
        items.trim_end_matches('\n')
    )
}

/// The items `body` of a module as they are written by hand in the module that has an
/// instance of it: each of `names` with `prefix` in front of it. A name behind a period,
/// behind `$` or behind a backslash is none of them, and neither is one in a string.
fn flat(body: &str, prefix: &str, names: &[&str]) -> String {
    let chars: Vec<char> = body.chars().collect();
    let word = |c: char| c.is_ascii_alphanumeric() || c == '_' || c == '$';
    let mut out = String::with_capacity(body.len() + 64);
    let mut at = 0;
    while at < chars.len() {
        let c = chars[at];
        if c == '"' {
            let end = (at + 1..chars.len()).find(|&k| chars[k] == '"').unwrap_or(chars.len() - 1);
            out.extend(&chars[at..=end]);
            at = end + 1;
        } else if c.is_ascii_alphabetic() || c == '_' {
            let end = (at..chars.len()).find(|&k| !word(chars[k])).unwrap_or(chars.len());
            let name: String = chars[at..end].iter().collect();
            let before = at.checked_sub(1).map(|k| chars[k]);
            let own = !matches!(before, Some('.' | '$' | '\\')) && !before.is_some_and(word);
            if own && names.contains(&name.as_str()) {
                out.push_str(prefix);
            }
            out.push_str(&name);
            at = end;
        } else {
            out.push(c);
            at += 1;
        }
    }
    out
}

/// A file with `top` and `twin`, and what one conductance of them is
struct Case {
    name: String,
    /// The modules that `top` has instances of
    modules: String,
    /// The ports of `top` and of `twin`
    ports: &'static str,
    top: String,
    twin: String,
    /// The conductance from the first port to the second one with nothing given, where the
    /// two ports are the only nodes
    g: Option<f64>,
    /// The file where it is written out whole: `top` or `twin` has a bus port
    whole: Option<String>,
}

impl Case {
    fn new(name: &str, modules: String, top: &str, twin: &str, g: Option<f64>) -> Case {
        Case {
            name: name.to_owned(),
            modules,
            ports: "a, b",
            top: top.to_owned(),
            twin: twin.to_owned(),
            g,
            whole: None,
        }
    }

    fn src(&self) -> String {
        if let Some(whole) = &self.whole {
            return whole.clone();
        }
        format!(
            "`include \"disciplines.vams\"\n{}{}{}",
            self.modules,
            module("top", self.ports, &self.top),
            module("twin", self.ports, &self.twin)
        )
    }
}

fn leaf(body: &str) -> String {
    module("leaf", "a, b", body)
}

/// `top` with the instantiations `insts` of the module `leaf` with the items `body`, whose
/// instances have the names of `prefixes` (`x1__` for `x1`, `x_0__` for `x[0]`). `g` is the
/// conductance of one instance.
fn insts(
    name: &str,
    body: &str,
    names: &[&str],
    top: &str,
    prefixes: &[&str],
    g: Option<f64>,
) -> Case {
    let twin: Vec<String> = prefixes.iter().map(|prefix| flat(body, prefix, names)).collect();
    let g = g.map(|g| g * prefixes.len() as f64);
    Case::new(name, leaf(body), top, &twin.join("\n"), g)
}

/// `top` with `count` instances `x1`, `x2` and so on of `leaf`
fn plain(name: &str, body: &str, names: &[&str], count: usize, g: Option<f64>) -> Case {
    let top: Vec<String> = (1..=count).map(|k| format!("    leaf x{k}(a, b);")).collect();
    let prefixes: Vec<String> = (1..=count).map(|k| format!("x{k}__")).collect();
    let prefixes: Vec<&str> = prefixes.iter().map(String::as_str).collect();
    insts(&format!("{name}_i{count}"), body, names, &top.join("\n"), &prefixes, g)
}

/// The instantiation `inst` of `leaf` (the items `body`) as the instance `x1`, behind the
/// items `above` of `top`: the twin has the items `flat` of the leaf under the names of `x1`
fn over(
    name: &str,
    body: &str,
    names: &[&str],
    above: &str,
    inst: &str,
    flat_body: &str,
    g: Option<f64>,
) -> Case {
    let above = if above.is_empty() { String::new() } else { format!("{above}\n") };
    Case::new(
        name,
        leaf(body),
        &format!("{above}    {inst}"),
        &format!("{above}{}", flat(flat_body, "x1__", names)),
        g,
    )
}

/// What the descriptor says of a parameter
#[derive(Debug, PartialEq)]
struct Param {
    /// Its name and its aliases
    names: Vec<String>,
    /// Its type and its kind
    flags: u32,
    /// The number of its values if it is an array
    len: u32,
    description: String,
    units: String,
}

fn params(desc: &OsdiDescriptor) -> Vec<Param> {
    let text = |raw: *mut c_char| {
        if raw.is_null() {
            String::new()
        } else {
            unsafe { osdi_str(raw) }.to_owned()
        }
    };
    desc.params()
        .iter()
        .map(|param| Param {
            names: (0..=param.num_alias as usize)
                .map(|k| text(unsafe { *param.name.add(k) }))
                .collect(),
            flags: param.flags,
            len: param.len,
            description: text(param.description),
            units: text(param.units),
        })
        .collect()
}

/// The values of a parameter: one, or those of an array
#[derive(Debug, Clone, PartialEq)]
enum Vals {
    Real(Vec<f64>),
    Int(Vec<i32>),
    Str(Vec<String>),
}

impl Vals {
    /// What a simulator gives the parameter `id` in place of these values
    fn given(&self, id: u32) -> Vals {
        let factor = 2 + id as i32;
        match self {
            Vals::Real(vals) => {
                Vals::Real(vals.iter().map(|val| val * f64::from(factor)).collect())
            }
            Vals::Int(vals) => Vals::Int(vals.iter().map(|val| val * factor).collect()),
            Vals::Str(vals) => Vals::Str(vals.iter().map(|val| format!("{val}x")).collect()),
        }
    }
}

/// The values of the parameter `id` that `instance` of `model` works with after its set-up
fn values_of(model: &OsdiModel, instance: &OsdiInstance, id: u32) -> Vals {
    let desc = model.descriptor;
    let info = &desc.params()[id as usize];
    let len = info.len.max(1) as usize;
    let mut at = desc.access(instance.data, model.data, id, ACCESS_FLAG_INSTANCE);
    if at.is_null() {
        at = desc.access(ptr::null_mut(), model.data, id, ACCESS_FLAG_READ);
    }
    assert!(!at.is_null(), "parameter {id} has no value");
    unsafe {
        match info.flags & PARA_TY_MASK {
            PARA_TY_REAL => Vals::Real(slice::from_raw_parts(at as *const f64, len).to_vec()),
            PARA_TY_INT => Vals::Int(slice::from_raw_parts(at as *const i32, len).to_vec()),
            _ => Vals::Str(
                slice::from_raw_parts(at as *const *const c_char, len)
                    .iter()
                    .map(|&val| match val.is_null() {
                        true => String::new(),
                        false => CStr::from_ptr(val).to_string_lossy().into_owned(),
                    })
                    .collect(),
            ),
        }
    }
}

/// Gives the parameter `id` of `model` the values `vals`, as a simulator does
fn give(model: &OsdiModel, id: u32, vals: &Vals) {
    let at = model.descriptor.access(ptr::null_mut(), model.data, id, ACCESS_FLAG_SET);
    assert!(!at.is_null(), "parameter {id} cannot be set");
    unsafe {
        match vals {
            Vals::Real(vals) => ptr::copy_nonoverlapping(vals.as_ptr(), at as *mut f64, vals.len()),
            Vals::Int(vals) => ptr::copy_nonoverlapping(vals.as_ptr(), at as *mut i32, vals.len()),
            Vals::Str(vals) => {
                for (k, val) in vals.iter().enumerate() {
                    // the model keeps the pointer
                    let val: &'static CStr =
                        Box::leak(CString::new(val.as_str()).unwrap().into_boxed_c_str());
                    (at as *mut *const c_char).add(k).write(val.as_ptr());
                }
            }
        }
    }
}

/// What a simulator sees of a module with one set of given values
#[derive(Debug, Default)]
struct Seen {
    /// What the set-up of the model or of the instance says if it fails
    error: Option<String>,
    values: Vec<Vals>,
    /// Whether each parameter is given: in the model, and in the instance
    given: Vec<(bool, bool)>,
    nodes: Vec<&'static str>,
    residuals: Vec<(f64, f64)>,
    jacobian: Vec<Option<(f64, f64)>>,
    /// The voltages of the first two nodes and the residual of the first at the first point
    first: Option<(f64, f64, f64)>,
}

/// The voltage of the `k`-th node at the point `point`
fn voltage(k: usize, point: usize) -> f64 {
    const VOLTS: [f64; 8] = [0.9, 0.2, 0.55, 0.4, 0.7, 0.1, 0.8, 0.3];
    VOLTS[(k + 3 * point) % VOLTS.len()] + 0.05 * point as f64
}

/// The set-up and three evaluations of `desc`. `set` says which parameters the simulator
/// gives: none (0), all of them (1), the arrays (2). `defaults` are their values with
/// nothing given.
fn seen(desc: &'static OsdiDescriptor, set: usize, defaults: &[Vals]) -> Seen {
    let model = desc.new_model();
    for (id, default) in defaults.iter().enumerate() {
        let is_array = desc.params()[id].len != 0;
        if set == 1 || (set == 2 && is_array) {
            give(&model, id as u32, &default.given(id as u32));
        }
    }
    let mut found = Seen::default();
    if let Err(error) = model.process_params() {
        found.error = Some(format!("model: {error}"));
        return found;
    }
    for point in 0..3 {
        let mut instance = model.new_instance();
        let mut sim = match instance.mock_simulation(&model, desc.num_terminals, 300.0) {
            Ok(sim) => sim,
            Err(error) => {
                found.error = Some(format!("instance: {error}"));
                return found;
            }
        };
        if point == 0 {
            for id in 0..desc.num_params {
                found.values.push(values_of(&model, &instance, id));
                found.given.push((model.param_given(id), instance.param_given(id)));
            }
        }
        let mut nodes: Vec<&'static str> =
            sim.nodes.iter().copied().filter(|node| *node != "gnd").collect();
        nodes.sort_unstable();
        for (k, node) in nodes.iter().enumerate() {
            sim.set_voltage(node, voltage(k, point));
        }
        instance.eval(&model, &mut sim, EvalFlags::ANALYSIS_DC);
        instance.load_dae(&model, &mut sim);
        for node in &nodes {
            found.residuals.push(sim.read_residual(node));
            for other in &nodes {
                found.jacobian.push(sim.read_jacobian_entry(node, other));
            }
        }
        if point == 0 && nodes.len() == 2 {
            found.first = Some((voltage(0, 0), voltage(1, 0), sim.read_residual(nodes[0]).0));
        }
        found.nodes = nodes;
    }
    found
}

fn close(x: f64, y: f64) -> bool {
    (x - y).abs() <= 1e-12 * x.abs().max(y.abs()).max(1e-9)
}

/// What is different between what a simulator sees of two modules, `None` if nothing is
fn different(found: &Seen, expected: &Seen) -> Option<String> {
    if found.error != expected.error {
        return Some(format!("set-up {:?}, expected {:?}", found.error, expected.error));
    }
    for (id, (got, want)) in found.values.iter().zip(&expected.values).enumerate() {
        if got != want {
            return Some(format!("value of parameter {id}: {got:?}, expected {want:?}"));
        }
    }
    if found.given != expected.given {
        return Some(format!("given flags {:?}, expected {:?}", found.given, expected.given));
    }
    if found.nodes != expected.nodes {
        return Some(format!("nodes {:?}, expected {:?}", found.nodes, expected.nodes));
    }
    let nodes = found.nodes.len();
    for (k, (got, want)) in found.residuals.iter().zip(&expected.residuals).enumerate() {
        if !close(got.0, want.0) || !close(got.1, want.1) {
            let node = found.nodes[k % nodes];
            return Some(format!("residual of {node}: {got:?}, expected {want:?}"));
        }
    }
    for (k, (got, want)) in found.jacobian.iter().zip(&expected.jacobian).enumerate() {
        let same = match (got, want) {
            (Some(got), Some(want)) => close(got.0, want.0) && close(got.1, want.1),
            // an entry that is always zero can be left out
            (Some(one), None) | (None, Some(one)) => one.0 == 0.0 && one.1 == 0.0,
            (None, None) => true,
        };
        if !same {
            let (row, column) = (found.nodes[k / nodes % nodes], found.nodes[k % nodes]);
            return Some(format!("d {row} / d {column}: {got:?}, expected {want:?}"));
        }
    }
    None
}

fn find<'a>(libs: &'a [OsdiDescriptor], name: &str) -> Option<&'a OsdiDescriptor> {
    libs.iter().find(|desc| unsafe { osdi_str(desc.name) } == name)
}

/// The file `name` with the text `src`, compiled in the way `mode` of [`MODES`]: its
/// modules, or what the compiler says
fn compiled(
    name: &str,
    src: &str,
    mode: usize,
) -> Result<std::result::Result<&'static [OsdiDescriptor], String>> {
    let (_, compact, unoptimized) = MODES[mode];
    let root_file = root_file(name, mode)?;
    std::fs::write(&root_file, src)?;
    let mut opts = compile_opts(&root_file, compact);
    if unoptimized {
        opts.opt_lvl = LLVMCodeGenOptLevel::LLVMCodeGenLevelNone;
    }
    Ok(match openvaf::compile(&opts) {
        Ok(CompilationTermination::Compiled { lib_file }) => {
            Ok(unsafe { load_osdi_lib(&lib_file) }?)
        }
        Ok(CompilationTermination::FatalDiagnostic) => Err("does not compile".to_owned()),
        Err(err) if err.downcast_ref::<openvaf::InstantiationError>().is_some() => {
            Err(format!("refused: {err:#}"))
        }
        Err(err) => Err(format!("fails: {err:#}")),
    })
}

/// What [`compiled`] gave for a file: its modules, or what the compiler says
type Modules = std::result::Result<&'static [OsdiDescriptor], String>;

/// What is wrong with `case`, whose file [`compiled`] to `built`: `None` if `top` is `twin`
fn difference(case: &Case, built: &Modules) -> Result<Option<String>> {
    let libs = match built {
        Ok(libs) => *libs,
        Err(said) => return Ok(Some(said.lines().next().unwrap_or_default().to_owned())),
    };
    let (Some(top), Some(twin)) = (find(libs, "top"), find(libs, "twin")) else {
        return Ok(Some("top or twin is not in the library".to_owned()));
    };
    let counts = |desc: &OsdiDescriptor| {
        (desc.num_params, desc.num_instance_params, desc.num_opvars, desc.num_terminals)
    };
    if counts(top) != counts(twin) {
        return Ok(Some(format!(
            "(parameters, of the instance, output variables, terminals) {:?}, expected {:?}",
            counts(top),
            counts(twin)
        )));
    }
    for (id, (got, want)) in params(top).iter().zip(&params(twin)).enumerate() {
        if got != want {
            return Ok(Some(format!("parameter {id}: {got:?}, expected {want:?}")));
        }
    }
    let defaults = seen(twin, 0, &[]).values;
    for set in 0..3 {
        let (found, expected) = (seen(top, set, &defaults), seen(twin, set, &defaults));
        if let Some(what) = different(&found, &expected) {
            return Ok(Some(format!("given set {set}: {what}")));
        }
        // the number that is written by hand
        if let (0, Some(g), Some((hi, lo, residual))) = (set, case.g, found.first) {
            let got = residual / (hi - lo);
            if (got - g).abs() > 1e-9 * g.abs() {
                return Ok(Some(format!("{got} S between the ports, expected {g} S")));
            }
        }
    }
    Ok(None)
}

/// What a test found wrong, and the number of its checks
#[derive(Default)]
struct Found {
    wrong: Vec<String>,
    checks: usize,
}

impl Found {
    /// Fails the test if something is wrong, with all of it
    fn conclude(self) -> Result<()> {
        assert!(
            self.wrong.is_empty(),
            "{} of {} are not as expected:\n{}",
            self.wrong.len(),
            self.checks,
            self.wrong.join("\n")
        );
        Ok(())
    }
}

/// Compiles the cases of the test `group` in the three ways and says which of them are not
/// as their twins
fn check(group: &str, cases: &[Case], found: &mut Found) -> Result<()> {
    check_and_keep(group, cases, found).map(|_| ())
}

/// [`check`], and what the compile of each case gave in each way (`[mode][case]`), for the
/// further checks of a test on the same cases: a case is compiled once in a way. What comes
/// back lives as long as the test's call that asked for it.
fn check_and_keep(group: &str, cases: &[Case], found: &mut Found) -> Result<Vec<Vec<Modules>>> {
    let mut kept = Vec::new();
    for (mode, (said, ..)) in MODES.iter().enumerate() {
        let mut of_mode = Vec::new();
        for case in cases {
            found.checks += 1;
            let built = compiled(&format!("{group}_{}", case.name), &case.src(), mode)?;
            if let Some(what) = difference(case, &built)? {
                found.wrong.push(format!("{}{said}: not as its twin: {what}", case.name));
            }
            of_mode.push(built);
        }
        kept.push(of_mode);
    }
    Ok(kept)
}

/// How the compiler refuses a file
#[derive(Clone, Copy)]
enum Refused<'a> {
    /// By the diagnostics of the file as it is written: one of its errors has this piece in
    /// its message, at `line:column` of the file where a place is given, and none of them is
    /// at a line of the text that the compiler makes of the file. A file that is refused
    /// for another reason is not refused in this way.
    Said(&'a str, Option<(usize, usize)>),
    /// Where the instances are flattened: this message and no other, at `line:column` of
    /// the file
    At(&'a str, usize, usize),
}

/// The file of the case `name` of a test in the way `mode` of [`MODES`]
fn root_file(name: &str, mode: usize) -> Result<Utf8PathBuf> {
    Ok(Utf8PathBuf::try_from(std::env::temp_dir())?
        .join(format!("openvaf_instance_arrays_{name}_{mode}.va")))
}

/// The diagnostics that the compiler reports for `root_file`, as the UI tests record them
fn diagnostics(root_file: &Utf8PathBuf, compact: bool) -> Result<String> {
    let path = openvaf::AbsPathBuf::assert(root_file.canonicalize()?);
    let mut db = hir::CompilationDB::new_fs(path, &[], &[], &[])?;
    db.set_full_semantics_flag(!compact)?;
    Ok(db.compilation_unit().test_diagnostics(&db))
}

/// The errors of `diagnostics`: the message of each, and its line and column in its file
fn errors_of(diagnostics: &str) -> Vec<(String, usize, usize)> {
    let mut errors = Vec::new();
    let mut lines = diagnostics.lines();
    while let Some(line) = lines.next() {
        let Some(message) = line.strip_prefix("error: ") else { continue };
        // "   --> /<file>:<line>:<column>"
        let place = lines.next().and_then(|line| line.split_once("--> ")).map_or("", |it| it.1);
        let mut place = place.rsplitn(3, ':').map(|part| part.trim().parse().unwrap_or(0));
        let (column, line) = (place.next().unwrap_or(0), place.next().unwrap_or(0));
        errors.push((message.to_owned(), line, column));
    }
    errors
}

/// What is wrong with the way in which the file `name` with the text `src` is refused in
/// the way `mode` of [`MODES`], `None` if it is refused as `how` says
fn not_refused(name: &str, src: &str, mode: usize, how: Refused) -> Result<Option<String>> {
    Ok(match (compiled(name, src, mode)?, how) {
        (Ok(_), _) => Some("not refused: compiles".to_owned()),
        (Err(text), Refused::Said(piece, at)) => {
            if text != "does not compile" {
                return Ok(Some(format!("not refused by the file: {text}")));
            }
            let said = diagnostics(&root_file(name, mode)?, MODES[mode].1)?;
            let errors = errors_of(&said);
            let found = errors.iter().any(|(message, line, column)| {
                message.contains(piece) && at.map_or(true, |at| at == (*line, *column))
            });
            if !found || said.contains("__elaborated") {
                Some(format!("expected an error with {piece:?} at {at:?}, found {errors:?}"))
            } else {
                None
            }
        }
        (Err(text), Refused::At(message, line, column)) => {
            let place = format!("_{mode}.va:{line}:{column}\n");
            let as_expected = text.starts_with(&format!("refused: {message}\n"))
                && text.contains(&place)
                && text.matches("-->").count() == 1;
            (!as_expected).then(|| format!("{text}\nexpected {message} at {line}:{column}"))
        }
    })
}

/// `top` with the items `items`, which the compiler refuses in the three ways as the case
/// says
fn check_refused(
    name: &str,
    modules: &str,
    cases: &[(&str, Refused)],
    found: &mut Found,
) -> Result<()> {
    for (mode, (said, ..)) in MODES.iter().enumerate() {
        for (k, (items, how)) in cases.iter().enumerate() {
            found.checks += 1;
            let src = format!(
                "`include \"disciplines.vams\"\n{modules}{}",
                module("top", "a, b", &format!("    {items}"))
            );
            if let Some(what) = not_refused(&format!("{name}_{k}"), &src, mode, *how)? {
                found.wrong.push(format!("{items:?}{said}: {what}"));
            }
        }
    }
    Ok(())
}

/// The conductance from `a` to `b` of the module `top` of a file that has no other node,
/// with nothing given, in the way `mode` of [`MODES`]; or what the compiler says
fn conductance(name: &str, src: &str, mode: usize) -> Result<std::result::Result<f64, String>> {
    let libs = match compiled(name, src, mode)? {
        Ok(libs) => libs,
        Err(said) => return Ok(Err(said.lines().next().unwrap_or_default().to_owned())),
    };
    let Some(top) = find(libs, "top") else { return Ok(Err("no module top".to_owned())) };
    let found = seen(top, 0, &[]);
    Ok(match (found.error, found.first) {
        (Some(error), _) => Err(error),
        (None, Some((hi, lo, residual))) => Ok(residual / (hi - lo)),
        (None, None) => Err(format!("the nodes are {:?}", found.nodes)),
    })
}

/// A file with its name, its text, and the errors that it gets: the message, the line and
/// the column of each
type Wrong = (String, String, Vec<(String, usize, usize)>);

/// The files `cases` are refused in the three ways by their own diagnostics, each with
/// exactly its errors: no other error, none twice, and none at a line of the text that the
/// compiler makes of a file
fn check_errors(group: &str, cases: &[Wrong], found: &mut Found) -> Result<()> {
    for (mode, (way, compact, _)) in MODES.iter().enumerate() {
        for (name, src, errors) in cases {
            found.checks += 1;
            let name = format!("{group}_{name}");
            let what = match compiled(&name, src, mode)? {
                Ok(_) => Some("compiles".to_owned()),
                Err(text) if text != "does not compile" => Some(text),
                Err(_) => {
                    let mut got = errors_of(&diagnostics(&root_file(&name, mode)?, *compact)?);
                    let mut expected = errors.clone();
                    got.sort();
                    expected.sort();
                    (got != expected).then(|| format!("{got:?}, expected {expected:?}"))
                }
            };
            if let Some(what) = what {
                found.wrong.push(format!("{name}{way}: {what}"));
            }
        }
    }
    Ok(())
}

/// The array of an instance is one parameter of the module that has it, with the name of
/// the instance in front of its own (`x1__arr`, `x_0__arr`, `x1__y__arr`) and with its
/// number of values, as a single parameter `g` is `x1__g`: with one, two and eight
/// instances, real, integer and string arrays, one and two elements, ranges that descend
/// and that start below zero, two ranges, the attributes of the declaration, an escaped
/// name, two modules with an array of one name, two and three levels, and arrays of
/// instances.
pub fn names() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }
    let arr = &["arr"][..];
    let mid1 = module("mid", "a, b", "    leaf y(a, b);");
    let big = module("big", "a, b", "    mid m(a, b);");
    let esct = ESCA.replace(r"\a.r ", r"\x1__a.r ");
    let mut cases = vec![
        plain("r2", R2, arr, 1, Some(21.0)),
        plain("r2", R2, arr, 2, Some(21.0)),
        plain("r2", R2, arr, 8, Some(21.0)),
        plain("int2", I2, arr, 1, Some(43.0)),
        plain("int2", I2, arr, 2, Some(43.0)),
        plain("str2", S2, arr, 1, Some(11.0)),
        plain("str2", S2, arr, 2, Some(11.0)),
        plain("r1", R1, arr, 1, Some(5.0)),
        plain("r1", R1, arr, 2, Some(5.0)),
        plain("descending", DESC, arr, 2, Some(14.0)),
        plain("negative", NEGR, arr, 2, Some(14.0)),
        plain("twodim", MDIM, &["c"], 1, Some(32.0)),
        plain("twodim", MDIM, &["c"], 2, Some(32.0)),
        plain("instance", INST, arr, 1, Some(21.0)),
        plain("instance", INST, arr, 2, Some(21.0)),
        plain("attributes", ATTR, arr, 2, Some(21.0)),
        // two instances of one statement
        insts(
            "one_statement",
            R2,
            arr,
            "    leaf x1(a, b), x2(a, b);",
            &["x1__", "x2__"],
            Some(21.0),
        ),
        // an escaped name: `\x1__a.r `
        Case::new("escaped_i1", leaf(ESCA), "    leaf x1(a, b);", &esct, Some(21.0)),
        Case::new(
            "escaped_i2",
            leaf(ESCA),
            "    leaf x1(a, b);\n    leaf x2(a, b);",
            &format!("{esct}\n{}", esct.replace("x1__", "x2__")),
            Some(42.0),
        ),
        // one instance of each of two modules that both have an array `arr`
        Case::new(
            "two_modules",
            module("leafa", "a, b", R2) + &module("leafb", "a, b", R2_56),
            "    leafa x1(a, b);\n    leafb x2(a, b);",
            &format!("{}\n{}", flat(R2, "x1__", arr), flat(R2_56, "x2__", arr)),
            Some(86.0),
        ),
        // two and three levels
        Case::new(
            "nest2",
            leaf(R2) + &mid1,
            "    mid x1(a, b);",
            &flat(R2, "x1__y__", arr),
            Some(21.0),
        ),
        Case::new(
            "nest2_two_leaves",
            leaf(R2) + &module("mid", "a, b", "    leaf y1(a, b);\n    leaf y2(a, b);"),
            "    mid x1(a, b);",
            &format!("{}\n{}", flat(R2, "x1__y1__", arr), flat(R2, "x1__y2__", arr)),
            Some(42.0),
        ),
        Case::new(
            "nest2_two_mids",
            leaf(R2) + &mid1,
            "    mid x1(a, b);\n    mid x2(a, b);",
            &format!("{}\n{}", flat(R2, "x1__y__", arr), flat(R2, "x2__y__", arr)),
            Some(42.0),
        ),
        Case::new(
            "nest3",
            leaf(R2) + &mid1 + &big,
            "    big x1(a, b);",
            &flat(R2, "x1__m__y__", arr),
            Some(21.0),
        ),
        Case::new(
            "nest3_two",
            leaf(R2) + &mid1 + &big,
            "    big x1(a, b);\n    big x2(a, b);",
            &format!("{}\n{}", flat(R2, "x1__m__y__", arr), flat(R2, "x2__m__y__", arr)),
            Some(42.0),
        ),
        // the module in between has an array `arr` of its own
        Case::new(
            "nest_mid_own",
            leaf(R2) + &module("mid", "a, b", &format!("{R2_56}\n    leaf y(a, b);")),
            "    mid x1(a, b);",
            &format!("{}\n{}", flat(R2_56, "x1__", arr), flat(R2, "x1__y__", arr)),
            Some(86.0),
        ),
        // and is instantiated twice, over a leaf without one
        Case::new(
            "above_mid_two",
            leaf(SCAL) + &module("mid", "a, b", &format!("{PARR}\n    leaf y(a, b);")),
            "    mid x1(a, b);\n    mid x2(a, b);",
            &["x1__", "x2__"]
                .map(|x| {
                    format!("{}\n{}", flat(PARR, x, arr), flat(SCAL, &format!("{x}y__"), &["g"]))
                })
                .join("\n"),
            Some(44.0),
        ),
    ];
    // arrays of instances
    for (name, range, prefixes) in [
        ("arrinst_1", "[0:0]", vec!["x_0__".to_owned()]),
        ("arrinst_2", "[0:1]", vec!["x_0__".to_owned(), "x_1__".to_owned()]),
        ("arrinst_8", "[0:7]", (0..8).map(|k| format!("x_{k}__")).collect()),
        ("arrinst_neg", "[-1:0]", vec!["x_m1__".to_owned(), "x_0__".to_owned()]),
    ] {
        let prefixes: Vec<&str> = prefixes.iter().map(String::as_str).collect();
        let inst = format!("    leaf x{range}(a, b);");
        cases.push(insts(name, R2, arr, &inst, &prefixes, Some(21.0)));
    }
    let mut found = Found::default();
    check("names", &cases, &mut found)?;
    found.conclude()
}

/// The sizes: 64 instances and an array of 64 instances with two elements each, one and
/// two instances with 300 elements, and 64 instances whose array the instantiation gives
pub fn sizes() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }
    let arr = &["arr"][..];
    let r300 = r300();
    let x64: Vec<String> = (0..64).map(|k| format!("x_{k}__")).collect();
    let x64: Vec<&str> = x64.iter().map(String::as_str).collect();
    let r2_34 = R2.replace("'{1.0, 2.0}", "'{3.0, 4.0}");
    let twin_34: Vec<String> = x64.iter().map(|prefix| flat(&r2_34, prefix, arr)).collect();
    let cases = [
        plain("r2", R2, arr, 64, Some(21.0)),
        insts("arrinst_64", R2, arr, "    leaf x[0:63](a, b);", &x64, Some(21.0)),
        plain("r300", &r300, &["arr", "i", "s"], 1, Some(45.45)),
        plain("r300", &r300, &["arr", "i", "s"], 2, Some(45.45)),
        Case::new(
            "arrinst_64_given",
            leaf(R2),
            "    leaf #(.arr('{3.0, 4.0})) x[0:63](a, b);",
            &twin_34.join("\n"),
            Some(2752.0),
        ),
    ];
    let mut found = Found::default();
    check("sizes", &cases, &mut found)?;
    found.conclude()
}

/// Every way of reading the array in the module of the instance, with one instance and
/// with two: an index that is a parameter, a variable of a loop and a genvar; in the
/// default value and in the range of another parameter; the whole array as the argument of
/// an analog function and of `laplace_nd`; `$param_given`; an alias; a default value that
/// reads a parameter of the instance; a range of values; an analog function that reads an
/// element; a path that starts with the name of the module; and a local array.
pub fn reading() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }
    let arr = &["arr"][..];
    let forms: [(&str, &str, &[&str], Option<f64>); 16] = [
        ("idxparam", IDXP, &["arr", "k"], Some(2.0)),
        ("idxloop", IDXL, &["arr", "i", "s"], Some(5.0)),
        ("idxgenvar", IDXG, &["arr", "g"], Some(5.0)),
        ("default", DFLT, &["arr", "pp"], Some(2.0)),
        ("range", RNGE, &["arr", "q"], Some(1.5)),
        ("func", FUNC, &["arr", "fsum"], Some(21.0)),
        ("funcdefault", FDFL, &["arr", "fsum", "pp"], Some(21.0)),
        ("given", GIVN, arr, Some(71.0)),
        ("givenelem", GIVE, arr, Some(71.0)),
        ("laplace", LAPL, &["num", "den"], None),
        ("alias", ALIA, &["arr", "coef"], Some(21.0)),
        ("default_from_scalar", DFSC, &["arr", "g"], Some(62.0)),
        ("valuerange", VRNG, arr, Some(21.0)),
        ("given_in_default", GDFL, &["arr", "seen"], Some(10.0)),
        ("function_reads", FRD, &["arr", "fr"], Some(2.0)),
        ("local", LOCL, arr, Some(21.0)),
    ];
    let mut cases = Vec::new();
    for (name, body, names, g) in forms {
        // one instance of a local array is as its twin before as well: see `controls`
        if name != "local" {
            cases.push(plain(name, body, names, 1, g));
        }
        cases.push(plain(name, body, names, 2, g));
    }
    // `leaf.arr[0]` in the module of the instance
    cases.push(Case::new(
        "path_self_i1",
        leaf(SELF),
        "    leaf x1(a, b);",
        &flat(R2, "x1__", arr),
        Some(21.0),
    ));
    cases.push(Case::new(
        "path_self_i2",
        leaf(SELF),
        "    leaf x1(a, b);\n    leaf x2(a, b);",
        &format!("{}\n{}", flat(R2, "x1__", arr), flat(R2, "x2__", arr)),
        Some(42.0),
    ));
    // a local array takes no place by order
    cases.push(Case::new(
        "local_by_order_i2",
        leaf(LOCH),
        "    leaf #(5.0) x1(a, b);\n    leaf #(6.0) x2(a, b);",
        &format!(
            "{}\n{}",
            flat(&LOCH.replace("h = 1.0", "h = 5.0"), "x1__", &["arr", "h"]),
            flat(&LOCH.replace("h = 1.0", "h = 6.0"), "x2__", &["arr", "h"])
        ),
        Some(1142.0),
    ));
    let mut found = Found::default();
    check("reading", &cases, &mut found)?;
    found.conclude()
}

/// The value that an instantiation gives the array: an assignment pattern, by name, by
/// order (where the array takes one place) and by an alias; with elements that read
/// parameters and elements of arrays of the module that has the instance; through two and
/// three levels; and `$param_given` of an array that the instantiation gives.
pub fn values() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }
    let arr = &["arr"][..];
    let r2_34 = R2.replace("'{1.0, 2.0}", "'{3.0, 4.0}");
    let r2_56 = R2.replace("'{1.0, 2.0}", "'{5.0, 6.0}");
    let given_1 =
        |body: &str| body.replace("$param_given(arr)", "1").replace("'{1.0, 2.0}", "'{3.0, 4.0}");
    let r300 = r300();
    let lapl = LAPL.replace("'{2.0, 0.0}", "'{3.0, 0.0}").replace("'{1.0, 1u}", "'{2.0, 1u}");
    let g_arr = &["arr", "g"][..];
    let arr_h = &["arr", "h"][..];
    let three = &["arr", "g", "h"][..];
    let by_name = "leaf #(.arr('{3.0, 4.0})) x1(a, b);";
    let above = "    parameter real g = 3.0;\n    parameter real parr[0:1] = '{7.0, 8.0};";
    let cases = vec![
        over("name", R2, arr, "", by_name, &r2_34, Some(43.0)),
        Case::new(
            "name_i2",
            leaf(R2),
            "    leaf #(.arr('{3.0, 4.0})) x1(a, b);\n    leaf #(.arr('{5.0, 6.0})) x2(a, b);",
            &format!("{}\n{}", flat(&r2_34, "x1__", arr), flat(&r2_56, "x2__", arr)),
            Some(108.0),
        ),
        over("order", R2, arr, "", "leaf #('{3.0, 4.0}) x1(a, b);", &r2_34, Some(43.0)),
        over(
            "order_scalar_first",
            G_ARR,
            g_arr,
            "",
            "leaf #(5.0, '{3.0, 4.0}) x1(a, b);",
            &G_ARR.replace("g = 1.0", "g = 5.0").replace("'{1.0, 2.0}", "'{3.0, 4.0}"),
            Some(543.0),
        ),
        over(
            "order_scalar_after",
            ARR_H,
            arr_h,
            "",
            "leaf #('{3.0, 4.0}, 5.0) x1(a, b);",
            &ARR_H.replace("h = 1.0", "h = 5.0").replace("'{1.0, 2.0}", "'{3.0, 4.0}"),
            Some(543.0),
        ),
        over(
            "name_scalar_after",
            ARR_H,
            arr_h,
            "",
            "leaf #(.h(5.0)) x1(a, b);",
            &ARR_H.replace("h = 1.0", "h = 5.0"),
            Some(521.0),
        ),
        over(
            "order_scalar_only",
            G_ARR3_H,
            three,
            "",
            "leaf #(5.0) x1(a, b);",
            &G_ARR3_H.replace("g = 1.0", "g = 5.0"),
            Some(5121.3),
        ),
        over(
            "order_three",
            G_ARR3_H,
            three,
            "",
            "leaf #(5.0, '{7.0, 8.0, 9.0}, 6.0) x1(a, b);",
            &G_ARR3_H
                .replace("g = 1.0", "g = 5.0")
                .replace("h = 1.0", "h = 6.0")
                .replace("'{1.0, 2.0, 3.0}", "'{7.0, 8.0, 9.0}"),
            Some(5687.9),
        ),
        // the elements read the module that has the instance
        over(
            "elements_from_above",
            R2,
            arr,
            "    parameter real k = 2.0;",
            "leaf #(.arr('{k, 2.0 * k})) x1(a, b);",
            &R2.replace("'{1.0, 2.0}", "'{k, 2.0 * k}"),
            Some(42.0),
        ),
        over(
            "elements_of_an_array_above",
            R2,
            arr,
            above,
            "leaf #(.arr('{g, 2.0 * parr[1]})) x1(a, b);",
            &R2.replace("'{1.0, 2.0}", "'{g, 2.0 * parr[1]}"),
            Some(163.0),
        ),
        over(
            "elements_of_an_array_above_by_order",
            R2,
            arr,
            above,
            "leaf #('{parr[0], parr[1]}) x1(a, b);",
            &R2.replace("'{1.0, 2.0}", "'{parr[0], parr[1]}"),
            Some(87.0),
        ),
        // a name without a value assigns nothing
        over("empty_name", R2, arr, "", "leaf #(.arr()) x1(a, b);", R2, Some(21.0)),
        // `$param_given` of an array that the instantiation gives is 1
        over("given_name", GIVN, arr, "", by_name, &given_1(GIVN), Some(53.0)),
        over("given_order", GIVN, arr, "", "leaf #('{3.0, 4.0}) x1(a, b);", &given_1(GIVN), Some(53.0)),
        over("given_in_default", GDFL, &["arr", "seen"], "", by_name, &given_1(GDFL), Some(11.0)),
        // of one element it is left as it is: that of the parameter of the instance
        over(
            "given_element",
            GIVE,
            arr,
            "",
            by_name,
            &GIVE.replace("'{1.0, 2.0}", "'{3.0, 4.0}"),
            Some(73.0),
        ),
        // real values for an integer array, strings, an alias, a replication
        over(
            "integer_from_real",
            I2,
            arr,
            "",
            "leaf #(.arr('{2.5, -2.5})) x1(a, b);",
            &I2.replace("'{3, 4}", "'{2.5, -2.5}"),
            Some(-27.0),
        ),
        over(
            "string",
            S2,
            arr,
            "",
            r#"leaf #(.arr('{"x", "cd"})) x1(a, b);"#,
            &S2.replace(r#"'{"ab", "cd"}"#, r#"'{"x", "cd"}"#),
            Some(12.0),
        ),
        over(
            "alias",
            ALIA,
            &["arr", "coef"],
            "",
            "leaf #(.coef('{3.0, 4.0})) x1(a, b);",
            &ALIA.replace("'{1.0, 2.0}", "'{3.0, 4.0}"),
            Some(43.0),
        ),
        over(
            "alias_from_above",
            ALIA,
            &["arr", "coef"],
            above,
            "leaf #(.coef('{parr[1], g})) x1(a, b);",
            &ALIA.replace("'{1.0, 2.0}", "'{parr[1], g}"),
            Some(38.0),
        ),
        over(
            "replication",
            R2,
            arr,
            "",
            "leaf #(.arr('{2{3.0}})) x1(a, b);",
            &R2.replace("'{1.0, 2.0}", "'{2{3.0}}"),
            Some(33.0),
        ),
        over(
            "values_300",
            &r300,
            &["arr", "i", "s"],
            "",
            "leaf #(.arr('{300{2.0}})) x1(a, b);",
            &r300.replace(&format!("'{{{}}}", v300()), "'{300{2.0}}"),
            Some(602.0),
        ),
        // an array of instances, an array of the instance, two arrays, two ranges
        Case::new(
            "arrinst",
            leaf(R2),
            "    leaf #(.arr('{3.0, 4.0})) x[0:1](a, b);",
            &format!("{}\n{}", flat(&r2_34, "x_0__", arr), flat(&r2_34, "x_1__", arr)),
            Some(86.0),
        ),
        over(
            "instance",
            INST,
            arr,
            "",
            by_name,
            &INST.replace("'{1.0, 2.0}", "'{3.0, 4.0}"),
            Some(43.0),
        ),
        over(
            "laplace_name",
            LAPL,
            &["num", "den"],
            "",
            "leaf #(.num('{3.0, 0.0}), .den('{2.0, 1u})) x1(a, b);",
            &lapl,
            None,
        ),
        over(
            "laplace_order",
            LAPL,
            &["num", "den"],
            "",
            "leaf #('{3.0, 0.0}, '{2.0, 1u}) x1(a, b);",
            &lapl,
            None,
        ),
        over(
            "twodim",
            MDIM,
            &["c"],
            "",
            "leaf #(.c('{'{5.0, 6.0}, '{7.0, 8.0}})) x1(a, b);",
            &MDIM.replace("'{'{1.0, 2.0}, '{3.0, 4.0}}", "'{'{5.0, 6.0}, '{7.0, 8.0}}"),
            Some(76.0),
        ),
        // through two levels, and through three
        Case::new(
            "through_two",
            leaf(R2)
                + &module(
                    "mid",
                    "a, b",
                    "    parameter real q[0:1] = '{5.0, 6.0};\n    leaf #(.arr('{q[0], q[1]})) y(a, b);",
                ),
            "    mid #(.q('{3.0, 4.0})) x1(a, b);",
            &format!(
                "    parameter real x1__q[0:1] = '{{3.0, 4.0}};\n{}",
                flat(&R2.replace("'{1.0, 2.0}", "'{x1__q[0], x1__q[1]}"), "x1__y__", arr)
            ),
            Some(43.0),
        ),
        Case::new(
            "through_three",
            leaf(GIVN)
                + &module(
                    "mid",
                    "a, b",
                    "    parameter real q[0:1] = '{5.0, 6.0};\n    leaf #(.arr('{q[0], q[1]})) y(a, b);",
                )
                + &module(
                    "big",
                    "a, b",
                    "    parameter real r[0:1] = '{9.0, 9.5};\n    mid #(.q('{r[1], r[0]})) m(a, b);",
                ),
            "    big #(.r('{3.0, 4.0})) x1(a, b);",
            &format!(
                "    parameter real x1__r[0:1] = '{{3.0, 4.0}};\n    parameter real x1__m__q[0:1] = \
                 '{{x1__r[1], x1__r[0]}};\n{}",
                flat(
                    &GIVN
                        .replace("'{1.0, 2.0}", "'{x1__m__q[0], x1__m__q[1]}")
                        .replace("$param_given(arr)", "1"),
                    "x1__m__y__",
                    arr
                )
            ),
            Some(54.0),
        ),
        // `$param_given` of the array of a module in between, given and not given
        Case::new(
            "given_in_between",
            leaf(R2)
                + &module(
                    "mid",
                    "a, b",
                    "    parameter real q[0:1] = '{5.0, 6.0};\n    leaf y(a, b);\n    analog I(a, b) <+ \
                     (($param_given(q) ? 50.0 : 70.0) + q[1]) * V(a, b);",
                ),
            "    mid #(.q('{3.0, 4.0})) x1(a, b);\n    mid x2(a, b);",
            &format!(
                "    parameter real x1__q[0:1] = '{{3.0, 4.0}};\n{}\n    analog I(a, b) <+ ((1 ? 50.0 : \
                 70.0) + x1__q[1]) * V(a, b);\n    parameter real x2__q[0:1] = '{{5.0, 6.0}};\n{}\n    \
                 analog I(a, b) <+ (($param_given(x2__q) ? 50.0 : 70.0) + x2__q[1]) * V(a, b);",
                flat(R2, "x1__y__", arr),
                flat(R2, "x2__y__", arr)
            ),
            Some(21.0 + 54.0 + 21.0 + 76.0),
        ),
    ];
    let mut found = Found::default();
    check("values", &cases, &mut found)?;
    found.conclude()
}

/// An element of the array of an instance by a path, with an index that the compiler can
/// work out where it is written: an integer, an expression of integers, a genvar of a loop,
/// a macro that is one of these. From the module that has the instance, into an array of
/// instances, through two levels, with the name of the module in front, as the value of a
/// parameter of another instance, and in the module of an instance. What a path does not
/// lead to is refused in the file as it is written: a parameter or a variable as the index,
/// the whole array, an index outside of the range.
pub fn paths() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }
    let arr = &["arr"][..];
    let mid1 = module("mid", "a, b", "    leaf y(a, b);");
    let x1 = flat(R2, "x1__", arr);
    let x2 = flat(R2, "x2__", arr);
    let path = |name: &str, body: &str, names: &[&str], stmt: &str, twin: &str, g: f64| {
        Case::new(
            name,
            leaf(body),
            &format!("    leaf x1(a, b);\n    {stmt}"),
            &format!("{}\n    {twin}", flat(body, "x1__", names)),
            Some(g),
        )
    };
    let cases = vec![
        path(
            "element",
            R2,
            arr,
            "analog I(a, b) <+ x1.arr[1] * V(a, b);",
            "analog I(a, b) <+ x1__arr[1] * V(a, b);",
            23.0,
        ),
        Case::new(
            "element_i2",
            leaf(R2),
            "    leaf x1(a, b);\n    leaf x2(a, b);\n    analog I(a, b) <+ x2.arr[1] * V(a, b);",
            &format!("{x1}\n{x2}\n    analog I(a, b) <+ x2__arr[1] * V(a, b);"),
            Some(44.0),
        ),
        // the path is written before the instantiation
        Case::new(
            "element_before",
            leaf(R2),
            "    analog I(a, b) <+ x1.arr[0] * V(a, b);\n    leaf x1(a, b);",
            &format!("    analog I(a, b) <+ x1__arr[0] * V(a, b);\n{x1}"),
            Some(22.0),
        ),
        Case::new(
            "arrinst",
            leaf(R2),
            "    leaf x[0:1](a, b);\n    analog I(a, b) <+ x[1].arr[0] * V(a, b);",
            &format!(
                "{}\n{}\n    analog I(a, b) <+ x_1__arr[0] * V(a, b);",
                flat(R2, "x_0__", arr),
                flat(R2, "x_1__", arr)
            ),
            Some(43.0),
        ),
        Case::new(
            "nest",
            leaf(R2) + &mid1,
            "    mid x1(a, b);\n    analog I(a, b) <+ x1.y.arr[1] * V(a, b);",
            &format!(
                "{}\n    analog I(a, b) <+ x1__y__arr[1] * V(a, b);",
                flat(R2, "x1__y__", arr)
            ),
            Some(23.0),
        ),
        path(
            "module_name",
            R2,
            arr,
            "analog I(a, b) <+ top.x1.arr[1] * V(a, b);",
            "analog I(a, b) <+ x1__arr[1] * V(a, b);",
            23.0,
        ),
        // as the value of a parameter of another instance
        Case::new(
            "in_a_value",
            leaf(R2) + &module("leaf2", "a, b", SCAL),
            "    leaf x1(a, b);\n    leaf2 #(.g(x1.arr[1])) x2(a, b);",
            &format!("{x1}\n{}", flat(&SCAL.replace("g = 1.0", "g = x1__arr[1]"), "x2__", &["g"])),
            Some(23.0),
        ),
        // as an element of the value of an array of another instance
        Case::new(
            "in_a_pattern",
            leaf(R2),
            "    leaf x1(a, b);\n    leaf #(.arr('{x1.arr[1], 2.0 * x1.arr[0]})) x2(a, b);",
            &format!(
                "{x1}\n{}",
                flat(&R2.replace("'{1.0, 2.0}", "'{x1__arr[1], 2.0 * x1__arr[0]}"), "x2__", arr)
            ),
            Some(21.0 + 22.0),
        ),
        path(
            "local",
            LOCL,
            arr,
            "analog I(a, b) <+ x1.arr[1] * V(a, b);",
            "analog I(a, b) <+ x1__arr[1] * V(a, b);",
            23.0,
        ),
        path(
            "twodim",
            MDIM,
            &["c"],
            "analog I(a, b) <+ x1.c[0][1] * V(a, b);",
            "analog I(a, b) <+ x1__c[0][1] * V(a, b);",
            34.0,
        ),
        path(
            "negative",
            NEGR,
            arr,
            "analog I(a, b) <+ x1.arr[-1] * V(a, b);",
            "analog I(a, b) <+ x1__arr[-1] * V(a, b);",
            18.0,
        ),
        path(
            "string",
            S2,
            arr,
            r#"analog I(a, b) <+ (x1.arr[1] == "cd" ? 3.0 : 4.0) * V(a, b);"#,
            r#"analog I(a, b) <+ (x1__arr[1] == "cd" ? 3.0 : 4.0) * V(a, b);"#,
            14.0,
        ),
        // in a module that is itself an instance
        Case::new(
            "from_mid",
            leaf(R2)
                + &module(
                    "mid",
                    "a, b",
                    "    leaf y(a, b);\n    analog I(a, b) <+ y.arr[1] * V(a, b);",
                ),
            "    mid x1(a, b);",
            &format!(
                "{}\n    analog I(a, b) <+ x1__y__arr[1] * V(a, b);",
                flat(R2, "x1__y__", arr)
            ),
            Some(23.0),
        ),
        // An index that is known where it is written: an expression of integers, a genvar
        // of a loop, and a macro. (One below zero in a range that starts there: `negative`.)
        path(
            "index_expression",
            R2,
            arr,
            "analog I(a, b) <+ x1.arr[1-1] * V(a, b);",
            "analog I(a, b) <+ x1__arr[1-1] * V(a, b);",
            22.0,
        ),
        path(
            "index_expression_of_three",
            G_ARR3_H,
            &["arr", "g", "h"],
            "analog I(a, b) <+ x1.arr[2*(3-2)] * V(a, b);",
            "analog I(a, b) <+ x1__arr[2*(3-2)] * V(a, b);",
            1124.3,
        ),
        path(
            "index_genvar",
            R2,
            arr,
            "genvar i;\n    analog begin\n        for (i = 0; i < 2; i = i + 1)\n            I(a, b) <+ (i \
             + 1) * x1.arr[i] * V(a, b);\n    end",
            "genvar i;\n    analog begin\n        for (i = 0; i < 2; i = i + 1)\n            I(a, b) <+ (i \
             + 1) * x1__arr[i] * V(a, b);\n    end",
            26.0,
        ),
        Case::new(
            "index_macro",
            format!("`define LAST 1\n{}", leaf(R2)),
            "    leaf x1(a, b);\n    analog I(a, b) <+ x1.arr[`LAST] * V(a, b);",
            &format!("{x1}\n    analog I(a, b) <+ x1__arr[`LAST] * V(a, b);"),
            Some(23.0),
        ),
    ];
    let mut found = Found::default();
    check("paths", &cases, &mut found)?;

    // Refused, each by a diagnostic of the file as it is written: a parameter and a variable
    // as the index, the whole array by a path, an index outside of the range, the function
    // of an instance, the declaration of a parameter, and the alias. The line of the first
    // item of `top` behind the instantiation is 20.
    let modules = leaf(ALIA) + &module("lap", "a, b", LAPL);
    let x1 = "leaf x1(a, b);\n    ";
    let not_found = "was not found in 'x1'";
    let no_constant = "bus bit-select index must be a constant";
    let refused: Vec<(String, Refused)> = [
        (
            "parameter integer k = 1;\n    analog I(a, b) <+ x1.arr[k] * V(a, b);".to_owned(),
            Refused::Said(no_constant, Some((21, 23))),
        ),
        (
            "integer i;\n    analog begin\n        i = 1;\n        I(a, b) <+ x1.arr[i] * V(a, b);\n    \
             end"
            .to_owned(),
            Refused::Said(no_constant, Some((23, 20))),
        ),
        (
            format!("{FSUM}    analog I(a, b) <+ fsum(x1.arr) * V(a, b);"),
            Refused::Said("'arr' was not found in 'x1'", Some((27, 28))),
        ),
        (
            "analog I(a, b) <+ x1.arr[2] * V(a, b);".to_owned(),
            Refused::Said("'arr[2]' was not found in 'x1'", Some((20, 23))),
        ),
        (
            "analog I(a, b) <+ x1.arr[-1] * V(a, b);".to_owned(),
            Refused::Said("'arr[-1]' was not found in 'x1'", Some((20, 23))),
        ),
        (
            "analog I(a, b) <+ ($param_given(x1.arr) ? 5.0 : 7.0) * V(a, b);".to_owned(),
            Refused::Said(
                "the argument of $param_given leads into the instance 'x1'",
                Some((20, 37)),
            ),
        ),
        (
            "parameter real q = x1.arr[0];\n    analog I(a, b) <+ q * V(a, b);".to_owned(),
            Refused::Said(
                "the declaration of a parameter refers into the instance 'x1'",
                Some((20, 24)),
            ),
        ),
        (
            "analog I(a, b) <+ x1.coef[1] * V(a, b);".to_owned(),
            Refused::Said("'coef[1]' was not found in 'x1'", Some((20, 23))),
        ),
    ]
    .into_iter()
    .map(|(items, how)| (format!("{x1}{items}"), how))
    .chain([(
        "lap x1(a, b);\n    analog I(a, b) <+ laplace_nd(V(a, b), x1.num, x1.den);".to_owned(),
        Refused::Said(not_found, Some((20, 43))),
    )])
    .collect();
    let refused: Vec<(&str, Refused)> =
        refused.iter().map(|(items, how)| (items.as_str(), *how)).collect();
    check_refused("paths", &modules, &refused, &mut found)?;
    found.conclude()
}

/// A name `arr` of the module that has the instance beside the array `arr` of the instance:
/// both are there, as in the twin. A name that is the one that an item of the instance gets
/// (`x1__arr`) is refused at the instantiation, as for a single parameter.
pub fn names_above() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }
    let arr = &["arr"][..];
    let x1 = flat(R2, "x1__", arr);
    let above = |name: &str, items: &str, g: Option<f64>| {
        Case::new(
            name,
            leaf(R2),
            &format!("{items}\n    leaf x1(a, b);"),
            &format!("{items}\n{x1}"),
            g,
        )
    };
    let mut cases = vec![
        above("parameter", "    parameter real arr = 3.0;\n    analog I(a, b) <+ arr * V(a, b);", Some(24.0)),
        above(
            "array_parameter",
            "    parameter real arr[0:1] = '{5.0, 6.0};\n    analog I(a, b) <+ (arr[0] + 10.0 * arr[1]) * \
             V(a, b);",
            Some(86.0),
        ),
        above(
            "variable",
            "    real arr;\n    analog begin\n        arr = 2.0;\n        I(a, b) <+ arr * V(a, b);\n    end",
            Some(23.0),
        ),
        above(
            "array_variable",
            "    real arr[0:1];\n    analog begin\n        arr[0] = 2.0;\n        arr[1] = 3.0;\n        \
             I(a, b) <+ (arr[0] + arr[1]) * V(a, b);\n    end",
            Some(26.0),
        ),
        above(
            "net",
            "    electrical arr;\n    analog begin\n        I(a, arr) <+ V(a, arr);\n        I(arr, b) <+ \
             V(arr, b);\n    end",
            None,
        ),
        above(
            "function",
            "    analog function real arr;\n        input x;\n        real x;\n        begin\n            \
             arr = 2.0 * x;\n        end\n    endfunction\n    analog I(a, b) <+ arr(V(a, b));",
            Some(23.0),
        ),
        above("branch", "    branch (a, b) arr;\n    analog I(arr) <+ V(arr);", Some(22.0)),
        above(
            "block",
            "    analog begin : arr\n        I(a, b) <+ V(a, b);\n    end",
            Some(22.0),
        ),
        // the instance has the name `arr`
        Case::new(
            "instance_name",
            leaf(R2),
            "    leaf arr(a, b);",
            &flat(R2, "arr__", arr),
            Some(21.0),
        ),
        // An escaped name of the module that is spelled like the array of the instance with
        // an index outside of its range is no element of it: 21 S and 3 S. (One that is
        // spelled like an element is refused: below.)
        Case::new(
            "escaped_no_element",
            leaf(R2),
            "    parameter real \\x1__arr[2]  = 3.0;\n    analog I(a, b) <+ \\x1__arr[2]  * V(a, b);\n    \
             leaf x1(a, b);",
            &format!(
                "    parameter real \\x1__arr[2]  = 3.0;\n    analog I(a, b) <+ \\x1__arr[2]  * V(a, \
                 b);\n{x1}"
            ),
            Some(24.0),
        ),
    ];
    // a port `arr`
    cases.push(Case {
        name: "port".to_owned(),
        modules: leaf(R2),
        ports: "a, arr",
        top: "    leaf x1(a, arr);".to_owned(),
        twin:
            "    parameter real x1__arr[0:1] = '{1.0, 2.0};\n    analog I(a, arr) <+ (x1__arr[0] + \
               10.0 * x1__arr[1]) * V(a, arr);"
                .to_owned(),
        g: Some(21.0),
        whole: None,
    });
    let mut found = Found::default();
    check("names_above", &cases, &mut found)?;

    let modules = leaf(R2) + &module("leaf2", "a, b", SCAL);
    let both = |item: &str, of: &str, other: &str, name: &str, advice: &str| {
        format!(
            "{item} of instance '{of}') and {other} both have the name '{name}' where the \
             instances are flattened: {advice}"
        )
    };
    let module_item = "rename the instance or that item of the module";
    let refused = [
        both(
            "array parameter 'arr'",
            "x1' (module 'leaf",
            "parameter 'x1__arr' of module 'top'",
            "x1__arr",
            module_item,
        ),
        both(
            "parameter 'g'",
            "x1' (module 'leaf2",
            "array parameter 'x1__g' of module 'top'",
            "x1__g",
            module_item,
        ),
        both(
            "array parameter 'arr'",
            "x1' (module 'leaf",
            "array variable 'x1__arr' of module 'top'",
            "x1__arr",
            module_item,
        ),
        both(
            "array parameter 'arr'",
            "x[0]' (module 'leaf",
            "array parameter 'arr' of instance 'x_0' (module 'leaf')",
            "x_0__arr",
            "rename one of the two instances",
        ),
        "'arr' is a parameter of module 'top', not a net".to_owned(),
    ];
    // the items of `top`: the first one stands in line 17 of the file (the directive, six
    // lines each of `leaf` and of `leaf2`, and three of `top` are in front of it)
    let items = [
        "parameter real x1__arr = 3.0;\n    analog I(a, b) <+ x1__arr * V(a, b);\n    leaf x1(a, b);",
        "parameter real x1__g[0:1] = '{1.0, 2.0};\n    analog I(a, b) <+ x1__g[1] * V(a, b);\n    leaf2 \
         x1(a, b);",
        "real x1__arr[0:1];\n    analog begin\n        x1__arr[0] = 1.0;\n        I(a, b) <+ x1__arr[0] * \
         V(a, b);\n    end\n    leaf x1(a, b);",
        "leaf x_0(a, b);\n    leaf x[0:1](a, b);",
        "parameter real arr[0:1] = '{1.0, 2.0};\n    analog I(a, b) <+ arr[1] * V(a, b);\n    leaf2 x1(a, \
         arr);",
    ];
    // the line of the instantiation that is refused, and the column of what is marked: the
    // instance, and the name in the connection
    let places = [(19, 10), (19, 11), (22, 10), (18, 10), (19, 17)];
    let refused: Vec<(&str, Refused)> = items
        .iter()
        .zip(&refused)
        .zip(places)
        .map(|((items, message), (line, column))| (*items, Refused::At(message, line, column)))
        .collect();
    check_refused("names_above", &modules, &refused, &mut found)?;

    // A name of `top` that is spelled like an element of an array of the instance where the
    // instances are flattened (`\x1__arr[0] ` beside `arr[0:1]` of `x1`) is refused at the
    // instantiation as well: an element of an array is known by the name of the array and
    // its index, so that the name was the element. The module compiled, without the
    // parameter that the name declares, and with 22 S where its text says 21 S + 3 S; in
    // the other order it was "'x1__arr[0]' was already declared" at a line of the text
    // that the compiler makes of the file. So for an array parameter, a local array and an
    // array variable of the instance, through two levels, and the other way round: an item
    // of the instance beside an array of `top`.
    let element = |kind: &str, elem: &str, of: &str, other: &str, flat: &str| {
        both(
            &format!("{kind} '{elem}'"),
            of,
            &format!("{other} '{flat}' of module 'top'"),
            flat,
            module_item,
        )
    };
    let parameter = element("parameter", "arr[0]", "x1' (module 'leaf", "parameter", "x1__arr[0]");
    let variable = element("parameter", "arr[1]", "x1' (module 'leaf", "variable", "x1__arr[1]");
    // `leaf` and `leaf2` are in front of `top`: its first item stands in line 17
    let refused = [
        (
            "parameter real \\x1__arr[0]  = 3.0;\n    analog I(a, b) <+ \\x1__arr[0]  * V(a, b);\n    leaf \
             x1(a, b);",
            Refused::At(&parameter, 19, 10),
        ),
        (
            "leaf x1(a, b);\n    parameter real \\x1__arr[0]  = 3.0;\n    analog I(a, b) <+ \\x1__arr[0]  * \
             V(a, b);",
            Refused::At(&parameter, 17, 10),
        ),
        (
            "real \\x1__arr[1] ;\n    analog begin\n        \\x1__arr[1]  = 3.0;\n        I(a, b) <+ \
             \\x1__arr[1]  * V(a, b);\n    end\n    leaf x1(a, b);",
            Refused::At(&variable, 22, 10),
        ),
    ];
    check_refused("names_above_element", &modules, &refused, &mut found)?;

    // a local array, and an array variable: the ten lines of `leafv` are behind the six of
    // `leaf`, and the first item of `top` stands in line 21
    let modules = module("leaf", "a, b", LOCL) + &module("leafv", "a, b", AVAR);
    let local = element("parameter", "arr[1]", "x1' (module 'leaf", "parameter", "x1__arr[1]");
    let of_variable = element("variable", "z[0]", "x1' (module 'leafv", "variable", "x1__z[0]");
    let refused = [
        ("localparam real \\x1__arr[1]  = 3.0;\n    leaf x1(a, b);", Refused::At(&local, 22, 10)),
        (
            "real \\x1__z[0] ;\n    analog begin\n        \\x1__z[0]  = 3.0;\n    end\n    leafv x1(a, b);\n    \
             analog I(a, b) <+ \\x1__z[0]  * V(a, b);",
            Refused::At(&of_variable, 25, 11),
        ),
        (
            "leafv x1(a, b);\n    real \\x1__z[0] ;\n    analog I(a, b) <+ \\x1__z[0]  * V(a, b);",
            Refused::At(&of_variable, 21, 11),
        ),
    ];
    check_refused("names_above_variable", &modules, &refused, &mut found)?;

    // two levels: `leaf` (six lines) and `mid` (five), the first item of `top` in line 16
    let modules = leaf(R2) + &module("mid", "a, b", "    leaf y(a, b);");
    let two_levels =
        element("parameter", "arr[0]", "x1.y' (module 'leaf", "parameter", "x1__y__arr[0]");
    let refused = [(
        "parameter real \\x1__y__arr[0]  = 3.0;\n    mid x1(a, b);",
        Refused::At(&two_levels, 17, 9),
    )];
    check_refused("names_above_levels", &modules, &refused, &mut found)?;

    // The other way round. `leafe` (six lines) has a parameter `\arr[0] ` and `leafw` (nine)
    // a variable `\w[1] `; the first item of `top` stands in line 20.
    let modules = module(
        "leafe",
        "a, b",
        "    parameter real \\arr[0]  = 3.0;\n    analog I(a, b) <+ \\arr[0]  * V(a, b);",
    ) + &module(
        "leafw",
        "a, b",
        "    real \\w[1] ;\n    analog begin\n        \\w[1]  = 3.0;\n        I(a, b) <+ \\w[1]  * V(a, \
         b);\n    end",
    );
    let of_instance =
        element("parameter", "arr[0]", "x1' (module 'leafe", "parameter", "x1__arr[0]");
    let of_instance_variable =
        element("variable", "w[1]", "x1' (module 'leafw", "variable", "x1__w[1]");
    let refused = [
        (
            "parameter real x1__arr[0:1] = '{1.0, 2.0};\n    analog I(a, b) <+ x1__arr[1] * V(a, b);\n    \
             leafe x1(a, b);",
            Refused::At(&of_instance, 22, 11),
        ),
        (
            "leafe x1(a, b);\n    parameter real x1__arr[0:1] = '{1.0, 2.0};\n    analog I(a, b) <+ \
             x1__arr[1] * V(a, b);",
            Refused::At(&of_instance, 20, 11),
        ),
        (
            "real x1__w[0:1];\n    analog begin\n        x1__w[0] = 1.0;\n        x1__w[1] = 2.0;\n        \
             I(a, b) <+ x1__w[1] * V(a, b);\n    end\n    leafw x1(a, b);",
            Refused::At(&of_instance_variable, 26, 11),
        ),
    ];
    check_refused("names_above_mirror", &modules, &refused, &mut found)?;
    found.conclude()
}

/// What an instantiation cannot give an array, and what it cannot give a parameter that is
/// none: each is an error of the file as it is written (the messages are tested where they
/// are made, in `hir`, and in `test_data/ui/instance_array_param_errors.va`).
pub fn refused() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }
    let modules = leaf(R2)
        + &module("three", "a, b", G_ARR3_H)
        + &module("two", "a, b", MDIM)
        + &module("loc", "a, b", LOCH)
        + &module("scal", "a, b", SCAL);
    let above = "parameter real parr[0:1] = '{7.0, 8.0};\n    parameter integer n = 2;\n    ";
    // Each with a piece of the message that it gets: a file that is refused for another
    // reason is not refused as it is here. The instantiation stands in line 40 of the file.
    let no_pattern = "is assigned a value that is not an assignment pattern (instance 'x1')";
    let pattern = "is not an array and is assigned an assignment pattern (instance 'x1')";
    let refused: Vec<(String, Refused)> = [
        // "shall be of the exact size of the parameter array"
        ("leaf #(.arr('{1.0})) x1(a, b);", "'arr' of module 'leaf' has 2 elements and is assigned 1 value"),
        ("leaf #('{1.0, 2.0, 3.0}) x1(a, b);", "'arr' of module 'leaf' has 2 elements and is assigned 3 values"),
        (
            "two #(.c('{'{1.0, 2.0}})) x1(a, b);",
            "'c' of module 'two' has 2 elements in its first range and is assigned 1 value there",
        ),
        (
            "two #(.c('{'{1.0, 2.0}, '{3.0}})) x1(a, b);",
            "'c' of module 'two' has 2 elements in its second range and is assigned 1 value there",
        ),
        (
            "two #(.c('{1.0, 2.0})) x1(a, b);",
            "a value for an element of the first range of the array parameter 'c' of module 'two' is \
             not an assignment pattern",
        ),
        (
            "two #(.c('{1.0, 2.0, 3.0, 4.0})) x1(a, b);",
            "'c' of module 'two' has 2 elements in its first range and is assigned 4 values there",
        ),
        (
            "leaf #(.arr('{n{3.0}})) x1(a, b);",
            "the replication count of the pattern that is assigned to the array parameter 'arr' of \
             module 'leaf' is not a positive integer constant",
        ),
        // a value that is no assignment pattern
        ("leaf #(.arr(3.0)) x1(a, b);", no_pattern),
        ("leaf #(.arr(parr)) x1(a, b);", no_pattern),
        ("leaf #(parr) x1(a, b);", no_pattern),
        ("leaf #(.arr(parr[0])) x1(a, b);", no_pattern),
        // by order an array takes one place
        ("three #(5.0, 6.0) x1(a, b);", "'arr' of module 'three' is assigned a value that is not"),
        (
            "three #(5.0, 6.0, 7.0, 8.0) x1(a, b);",
            "has 4 positional parameter override(s), but 'three' only declares 3",
        ),
        (
            "three #(5.0, 6.0, 7.0, 8.0, 9.0) x1(a, b);",
            "has 5 positional parameter override(s), but 'three' only declares 3",
        ),
        ("leaf #(1.0, 2.0) x1(a, b);", "has 2 positional parameter override(s), but 'leaf' only declares 1"),
        (
            "leaf #(1.0, 2.0, 3.0) x1(a, b);",
            "has 3 positional parameter override(s), but 'leaf' only declares 1",
        ),
        // a pattern for a parameter that is no array
        ("scal #(.g('{1.0, 2.0})) x1(a, b);", pattern),
        ("scal #('{1.0}) x1(a, b);", pattern),
        ("three #('{5.0}) x1(a, b);", "parameter 'g' of module 'three' is not an array"),
        // a local array
        (
            "loc #(.arr('{3.0, 4.0})) x1(a, b);",
            "'arr' is a local parameter of module 'loc' and cannot be set",
        ),
        (
            "loc #(5.0, '{3.0, 4.0}) x1(a, b);",
            "has 2 positional parameter override(s), but 'loc' only declares 1",
        ),
    ]
    .iter()
    .map(|(inst, piece)| (format!("{above}{inst}"), Refused::Said(piece, Some((40, 5)))))
    // one element, and a statement that is none of the language here
    .chain([
        (
            format!("{above}leaf #(.arr[0](3.0)) x1(a, b);"),
            Refused::Said("unexpected token '['; expected '('", Some((40, 16))),
        ),
        (
            format!("{above}leaf x1(a, b);\n    defparam x1.arr = '{{3.0, 4.0}};"),
            Refused::Said("unexpected token '.'; expected ',' or ';'", Some((41, 16))),
        ),
    ])
    .collect();
    let refused: Vec<(&str, Refused)> =
        refused.iter().map(|(items, how)| (items.as_str(), *how)).collect();
    let mut found = Found::default();
    check_refused("refused", &modules, &refused, &mut found)?;
    found.conclude()
}

/// A pattern in parentheses, however many there are, is no value for a parameter that is no
/// array, as it is none without them, and that is said at the instantiation: before, it was
/// "type mismatch: expected real value but found real[0:1] value" at a line of the text that
/// the compiler makes of the file. For an array, a pattern in parentheses is no assignment
/// pattern, in an instantiation as in the declaration of an array ("the default of an array
/// parameter is not an assignment pattern"), and that is said at the instantiation as it
/// was. A number in parentheses is the number.
pub fn parentheses() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }
    let r2_34 = R2.replace("'{1.0, 2.0}", "'{3.0, 4.0}");
    let cases = vec![
        // without parentheses: 3 S + 10 * 4 S
        over("array", R2, &["arr"], "", "leaf #(.arr('{3.0, 4.0})) x1(a, b);", &r2_34, Some(43.0)),
        // the elements of a pattern in parentheses
        over(
            "elements",
            R2,
            &["arr"],
            "",
            "leaf #(.arr('{(3.0), ((4.0))})) x1(a, b);",
            &R2.replace("'{1.0, 2.0}", "'{(3.0), ((4.0))}"),
            Some(43.0),
        ),
        over(
            "scalar",
            SCAL,
            &["g"],
            "",
            "leaf #(.g(((3.0)))) x1(a, b);",
            &SCAL.replace("g = 1.0", "g = ((3.0))"),
            Some(3.0),
        ),
    ];
    let mut found = Found::default();
    check("parentheses", &cases, &mut found)?;

    // the instantiation stands in line 25 of the file, behind `leaf`, `three` and `scal`
    let modules = leaf(R2) + &module("three", "a, b", G_ARR3_H) + &module("scal", "a, b", SCAL);
    let scalar =
        "parameter 'g' of module 'scal' is not an array and is assigned an assignment pattern \
         (instance 'x1')";
    let three = "parameter 'g' of module 'three' is not an array and is assigned an assignment \
                 pattern (instance 'x1')";
    let array = "the array parameter 'arr' of module 'leaf' is assigned a value that is not an \
                 assignment pattern (instance 'x1')";
    let refused = [
        // a parameter that is no array: one pair of parentheses and three, by name and by order
        ("scal #(.g(('{1.0, 2.0}))) x1(a, b);", scalar),
        ("scal #(.g(((('{1.0, 2.0}))))) x1(a, b);", scalar),
        ("scal #(('{1.0})) x1(a, b);", scalar),
        ("scal #(((('{1.0})))) x1(a, b);", scalar),
        ("three #(((('{5.0})))) x1(a, b);", three),
        // an array: one pair and three, by name and by order, and whatever is in them
        ("leaf #(.arr(('{3.0, 4.0}))) x1(a, b);", array),
        ("leaf #(.arr(((('{3.0, 4.0}))))) x1(a, b);", array),
        ("leaf #(('{3.0, 4.0})) x1(a, b);", array),
        ("leaf #(.arr(('{1.0}))) x1(a, b);", array),
        ("leaf #(.arr(((3.0)))) x1(a, b);", array),
    ]
    .map(|(inst, message)| (inst, Refused::Said(message, Some((25, 5)))));
    check_refused("parentheses", &modules, &refused, &mut found)?;
    found.conclude()
}

/// One declaration with several names, a single parameter in front of the array and one
/// behind it; four levels of instances, by themselves and with the value of the array
/// handed down from the top; and what a simulator sets on the instance.
pub fn more() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }
    let arr = &["arr"][..];
    let several = "    parameter real g = 0.5, arr[0:1] = '{1.0, 2.0}, h = 0.25;
    analog I(a, b) <+ (100.0 * g + arr[0] + 10.0 * arr[1] + 1000.0 * h) * V(a, b);";
    let names = &["arr", "g", "h"][..];
    let mid = module("mid", "a, b", "    leaf y(a, b);");
    let big = module("big", "a, b", "    mid m(a, b);");
    let huge = module("huge", "a, b", "    big h(a, b);");
    let down = |name: &str, own: &str, below: &str| {
        module(
            name,
            "a, b",
            &format!("    parameter real {own}[0:1] = '{{9.0, 9.5}};\n    {below}"),
        )
    };
    let cases = vec![
        plain("several", several, names, 1, Some(321.0)),
        plain("several", several, names, 2, Some(321.0)),
        over(
            "several_by_order",
            several,
            names,
            "",
            "leaf #(2.0, '{3.0, 4.0}, 0.5) x1(a, b);",
            &several
                .replace("g = 0.5", "g = 2.0")
                .replace("'{1.0, 2.0}", "'{3.0, 4.0}")
                .replace("h = 0.25", "h = 0.5"),
            Some(743.0),
        ),
        over(
            "several_by_name",
            several,
            names,
            "",
            "leaf #(.h(0.5), .arr('{3.0, 4.0})) x1(a, b);",
            &several.replace("'{1.0, 2.0}", "'{3.0, 4.0}").replace("h = 0.25", "h = 0.5"),
            Some(593.0),
        ),
        Case::new(
            "four_levels",
            leaf(R2) + &mid + &big + &huge,
            "    huge x1(a, b);",
            &flat(R2, "x1__h__m__y__", arr),
            Some(21.0),
        ),
        Case::new(
            "four_levels_two",
            leaf(R2) + &mid + &big + &huge,
            "    huge x1(a, b);\n    huge x2(a, b);",
            &format!("{}\n{}", flat(R2, "x1__h__m__y__", arr), flat(R2, "x2__h__m__y__", arr)),
            Some(42.0),
        ),
        // the value goes down four levels, the two elements changing places once
        Case::new(
            "four_levels_given",
            leaf(R2)
                + &down("mid", "q", "leaf #(.arr('{q[0], q[1]})) y(a, b);")
                + &down("big", "r", "mid #(.q('{r[1], r[0]})) m(a, b);")
                + &down("huge", "s", "big #(.r('{s[0], s[1]})) h(a, b);"),
            "    huge #(.s('{3.0, 4.0})) x1(a, b);",
            &format!(
                "    parameter real x1__s[0:1] = '{{3.0, 4.0}};\n    parameter real x1__h__r[0:1] = \
                 '{{x1__s[0], x1__s[1]}};\n    parameter real x1__h__m__q[0:1] = '{{x1__h__r[1], \
                 x1__h__r[0]}};\n{}",
                flat(
                    &R2.replace("'{1.0, 2.0}", "'{x1__h__m__q[0], x1__h__m__q[1]}"),
                    "x1__h__m__y__",
                    arr
                )
            ),
            Some(34.0),
        ),
    ];
    let mut found = Found::default();
    check("more", &cases, &mut found)?;

    // What a simulator sets: the array of the instance `x1` is the parameter `x1__arr` of
    // `top`, of the instance where its declaration says so. Nothing set: 1 S + 10 * 2 S;
    // on the model 5 and 6: 65 S; on the instance 3 and 4, with and without that: 43 S.
    let src = format!(
        "`include \"disciplines.vams\"\n{}{}",
        leaf(INST),
        module("top", "a, b", "    leaf x1(a, b);")
    );
    for (mode, (said, ..)) in MODES.iter().enumerate() {
        let libs = match compiled("more_set", &src, mode)? {
            Ok(libs) => libs,
            Err(text) => {
                found.wrong.push(format!("set on the instance{said}: {text}"));
                continue;
            }
        };
        let top = find(libs, "top").expect("the module top");
        let id = params(top).iter().position(|param| param.names == ["x1__arr"]);
        let Some(id) = id else {
            found.wrong.push(format!("set on the instance{said}: no parameter x1__arr"));
            continue;
        };
        let id = id as u32;
        for (on_model, on_instance, g) in
            [(false, false, 21.0), (true, false, 65.0), (false, true, 43.0), (true, true, 43.0)]
        {
            found.checks += 1;
            let model = top.new_model();
            if on_model {
                model.set_real_array_param(id, &[5.0, 6.0]);
            }
            model.process_params()?;
            let mut instance = model.new_instance();
            if on_instance {
                instance.set_real_array_param(id, &[3.0, 4.0]);
            }
            let mut sim = instance.mock_simulation(&model, top.num_terminals, 300.0)?;
            sim.set_voltage("a", 0.75);
            sim.set_voltage("b", 0.25);
            instance.eval(&model, &mut sim, EvalFlags::ANALYSIS_DC);
            instance.load_dae(&model, &mut sim);
            let got = sim.read_residual("a").0 / 0.5;
            let given = (model.param_given(id), instance.param_given(id));
            if (got - g).abs() > 1e-9 * g || given != (on_model, on_instance) {
                found.wrong.push(format!(
                    "set on the model {on_model}, on the instance {on_instance}{said}: {got} S, \
                     expected {g} S; given {given:?}"
                ));
            }
        }
    }
    found.conclude()
}

/// The declaration of the name `\arr[0] ` in the tests of [`element_names`], what is in
/// front of it, the statements that give it a value and those that read it, and the column
/// of what an error marks in it
const ELEMENT_NAMES: [(&str, &str, &str, &str, &str, usize); 11] = [
    (
        "parameter",
        "",
        "    parameter real \\arr[0]  = 3.0;",
        "",
        "        I(a, b) <+ 100.0 * \\arr[0]  * V(a, b);",
        20,
    ),
    (
        "localparam",
        "",
        "    localparam real \\arr[0]  = 3.0;",
        "",
        "        I(a, b) <+ 100.0 * \\arr[0]  * V(a, b);",
        21,
    ),
    (
        "variable",
        "",
        "    real \\arr[0] ;",
        "        \\arr[0]  = 3.0;",
        "        I(a, b) <+ 100.0 * \\arr[0]  * V(a, b);",
        10,
    ),
    (
        "net",
        "",
        "    electrical \\arr[0] ;",
        "",
        "        I(a, \\arr[0] ) <+ 300.0 * V(a, \\arr[0] );\n        I(\\arr[0] , b) <+ V(\\arr[0] , b);",
        5,
    ),
    (
        "branch",
        "",
        "    branch (a, b) \\arr[0] ;",
        "",
        "        I(\\arr[0] ) <+ 300.0 * V(\\arr[0] );",
        19,
    ),
    (
        "block",
        "",
        "    analog begin : \\arr[0] \n        real q;\n        q = 3.0;\n        I(a, b) <+ 100.0 * q * \
         V(a, b);\n    end",
        "",
        "",
        20,
    ),
    (
        "function",
        "",
        "    analog function real \\arr[0] ;\n        input x;\n        real x;\n        begin\n            \
         \\arr[0]  = 3.0 * x;\n        end\n    endfunction",
        "",
        "        I(a, b) <+ 100.0 * \\arr[0] (1.0) * V(a, b);",
        26,
    ),
    ("instance", "", "    leaf3 \\arr[0] (a, b);", "", "", 11),
    (
        "aliasparam",
        "    parameter real h = 3.0;",
        "    aliasparam \\arr[0]  = h;",
        "",
        "        I(a, b) <+ 100.0 * h * V(a, b);",
        5,
    ),
    (
        "genvar",
        "",
        "    genvar \\arr[0] ;",
        "",
        "        for (\\arr[0]  = 0; \\arr[0]  < 3; \\arr[0]  = \\arr[0]  + 1)\n            I(a, b) <+ 100.0 \
         * V(a, b);",
        12,
    ),
    ("event", "", "    event \\arr[0] ;", "", "", 11),
];

/// A declaration whose name is spelled like an element of an array of its scope
/// (`\arr[0] ` beside `arr[0:1]`) is an error at that declaration, whichever of the two
/// comes first, for every kind of declaration and for an array parameter, a local array
/// and an array variable, of a module, of a named block and of an analog function.
///
/// "Neither the leading backslash character nor the terminating white space is considered
/// to be part of the identifier." (Verilog-AMS 2023, 2.8.1): the name is `arr[0]`, and the
/// compiler knows the element by that name. Before, with the array behind it, the name was
/// the element: a parameter `\arr[0] ` with the default 3 was gone and what read it read
/// the element (121 S where the text says 321 S), a net or a function with the name was
/// "expected a function but found parameter 'arr[0]'" and the like at its uses; with the
/// array in front of it, it was "'arr[0]' was already declared in this scope".
///
/// The name is what is declared with it for the rest of the file, so that nothing else is
/// said where it is used. What reads or assigns the element with an integer as its index
/// (`arr[0]`) meets the name, and where the two are of two kinds (a net that is read as a
/// value, a parameter that is assigned) that is no second error: what is wrong with a piece
/// of text that is written with the name is held back, the declaration has the error.
///
/// The same error, once, at the name: an array whose own name is spelled like an element
/// (`\arr[0] [0:1]` beside `arr[0:1]`: in front of it the two were two things, behind it
/// "'arr[0]' was already declared"), two arrays whose elements are spelled alike
/// (`\c[0] [0:1]` beside `c[0:1][0:1]`: the module compiled without one of the two arrays,
/// 2132 S and 6536 S where its text says 6532 S), and an argument of a function beside a
/// local array (`\fv[0] ` beside `fv[0:1]`: "'fv' was not found in the current scope").
///
/// What is no element is a name of its own: an index outside of the range, and one index
/// where the array has two ranges.
pub fn element_names() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }
    let said = |name: &str, array: &str| {
        format!(
            "the name '{name}' is spelled like an element of the array '{array}', which is \
             declared in the same scope"
        )
    };
    let leaf3 = module(
        "leaf3",
        "a, b",
        "    parameter real g = 300.0;\n    analog I(a, b) <+ g * V(a, b);",
    );
    // (the name of the case, its text, the errors that it gets: message, line, column)
    let mut cases: Vec<Wrong> = Vec::new();

    // in a module: an array parameter, a local array and an array variable
    let reads = "        I(a, b) <+ (arr[0] + 10.0 * arr[1]) * V(a, b);";
    let arrays = [
        ("parameter", "    parameter real arr[0:1] = '{1.0, 2.0};", ""),
        ("local", "    localparam real arr[0:1] = '{1.0, 2.0};", ""),
        ("variable", "    real arr[0:1];", "        arr[0] = 1.0;\n        arr[1] = 2.0;"),
    ];
    for (array, array_decl, array_set) in arrays {
        for (kind, front, decl, set, read, column) in ELEMENT_NAMES {
            for name_first in [true, false] {
                let (first, second) =
                    if name_first { (decl, array_decl) } else { (array_decl, decl) };
                let body: Vec<&str> = [
                    front,
                    first,
                    second,
                    "    analog begin",
                    set,
                    array_set,
                    reads,
                    read,
                    "    end",
                ]
                .into_iter()
                .filter(|part| !part.is_empty())
                .collect();
                let src = format!(
                    "`include \"disciplines.vams\"\n{leaf3}{}",
                    module("top", "a, b", &body.join("\n"))
                );
                // The element is the name where it is read and where it is assigned (a net
                // that is read as a value, a parameter that is assigned): no second error
                let errors = vec![(said("arr[0]", "arr"), line_of(&src, decl), column)];
                let order = if name_first { "name_first" } else { "array_first" };
                cases.push((format!("module_{array}_{kind}_{order}"), src, errors));
            }
        }
    }

    // in a named block and in an analog function: an array variable, and in the block an
    // array parameter; with the column of the name in its declaration
    let names = [
        ("variable", "real \\arr[0] ;", "\\arr[0]  = 3.0;", 6),
        ("parameter", "parameter real \\arr[0]  = 3.0;", "", 16),
        ("localparam", "localparam real \\arr[0]  = 3.0;", "", 17),
    ];
    let arrays = [
        ("variable", "real arr[0:1];", "arr[0] = 1.0;\narr[1] = 2.0;"),
        ("parameter", "parameter real arr[0:1] = '{1.0, 2.0};", ""),
    ];
    let indented = |lines: &[&str], by: &str| {
        let lines = lines.iter().flat_map(|part| part.lines()).filter(|line| !line.is_empty());
        lines.map(|line| format!("{by}{line}")).collect::<Vec<_>>().join("\n")
    };
    for (array, array_decl, array_set) in arrays {
        for (kind, decl, set, column) in names {
            for name_first in [true, false] {
                let (first, second) =
                    if name_first { (decl, array_decl) } else { (array_decl, decl) };
                let order = if name_first { "name_first" } else { "array_first" };
                // the named block
                let read = "I(a, b) <+ (arr[0] + 10.0 * arr[1] + 100.0 * \\arr[0] ) * V(a, b);";
                let src = format!(
                    "`include \"disciplines.vams\"\n{}",
                    module(
                        "top",
                        "a, b",
                        &format!(
                            "    analog begin : blk\n{}\n    end",
                            indented(&[first, second, set, array_set, read], "        ")
                        )
                    )
                );
                let errors = vec![(
                    said("arr[0]", "arr"),
                    line_of(&src, &format!("        {decl}")),
                    8 + column,
                )];
                cases.push((format!("block_{array}_{kind}_{order}"), src, errors));
                // the function, which has no array parameter
                if array == "parameter" {
                    continue;
                }
                let read = "f = (arr[0] + 10.0 * arr[1] + 100.0 * \\arr[0] ) * x;";
                let src = format!(
                    "`include \"disciplines.vams\"\n{}",
                    module(
                        "top",
                        "a, b",
                        &format!(
                            "    analog function real f;\n{}\n        begin\n{}\n        end\n    \
                             endfunction\n    analog I(a, b) <+ f(V(a, b));",
                            indented(&["input x;", "real x;", first, second], "        "),
                            indented(&[set, array_set, read], "            ")
                        )
                    )
                );
                let errors = vec![(
                    said("arr[0]", "arr"),
                    line_of(&src, &format!("        {decl}")),
                    8 + column,
                )];
                cases.push((format!("function_{array}_{kind}_{order}"), src, errors));
            }
        }
    }
    let one = |name: &str, items: &str, the_name: &str, array: &str, decl: &str, column: usize| {
        let src = format!("`include \"disciplines.vams\"\n{}", module("top", "a, b", items));
        let errors = vec![(said(the_name, array), line_of(&src, decl), column)];
        (name.to_owned(), src, errors)
    };
    // a named block of the block and of the function, the function itself (which gave 0 S
    // for 21 S), and a variable beside an argument that is an array
    cases.push(one(
        "block_in_block",
        "    analog begin : blk\n        real arr[0:1];\n        arr[0] = 1.0;\n        arr[1] = 2.0;\n        \
         I(a, b) <+ (arr[0] + 10.0 * arr[1]) * V(a, b);\n        begin : \\arr[0] \n            I(a, b) <+ \
         300.0 * V(a, b);\n        end\n    end",
        "arr[0]",
        "arr",
        "        begin : \\arr[0] ",
        17,
    ));
    cases.push(one(
        "function_its_name",
        "    analog function real \\arr[0] ;\n        input x;\n        real x;\n        real arr[0:1];\n        \
         begin\n            arr[0] = 1.0;\n            arr[1] = 2.0;\n            \\arr[0]  = (arr[0] + 10.0 * \
         arr[1]) * x;\n        end\n    endfunction\n    analog I(a, b) <+ \\arr[0] (V(a, b));",
        "arr[0]",
        "arr",
        "    analog function real \\arr[0] ;",
        26,
    ));
    cases.push(one(
        "function_block",
        "    analog function real f;\n        input x;\n        real x;\n        real arr[0:1];\n        begin\n            \
         arr[0] = 1.0;\n            arr[1] = 2.0;\n            f = (arr[0] + 10.0 * arr[1]) * x;\n            \
         begin : \\arr[0] \n                f = f + 300.0 * x;\n            end\n        end\n    \
         endfunction\n    analog I(a, b) <+ f(V(a, b));",
        "arr[0]",
        "arr",
        "            begin : \\arr[0] ",
        21,
    ));
    for (order, decls) in [
        (
            "name_first",
            "        real \\y[0] ;\n        input x, y;\n        real x;\n        real y[0:1];",
        ),
        (
            "array_first",
            "        input x, y;\n        real x;\n        real y[0:1];\n        real \\y[0] ;",
        ),
    ] {
        cases.push(one(
            &format!("function_array_argument_{order}"),
            &format!(
                "    parameter real pa[0:1] = '{{1.0, 2.0}};\n    analog function real f;\n{decls}\n        \
                 begin\n            \\y[0]  = 3.0;\n            f = (y[0] + 10.0 * y[1] + 100.0 * \\y[0] ) * \
                 x;\n        end\n    endfunction\n    analog I(a, b) <+ f(V(a, b), pa);"
            ),
            "y[0]",
            "y",
            "        real \\y[0] ;",
            14,
        ));
    }
    // two ranges, a range that descends (both ended the compiler: "the elements of arr
    // follow each other"), and an index below zero
    let two = "    parameter real arr[0:1][0:1] = '{'{1.0, 2.0}, '{3.0, 4.0}};";
    let two_name = "    parameter real \\arr[0][1]  = 5.0;";
    let two_read =
        "    analog I(a, b) <+ (arr[0][1] + 10.0 * arr[1][0] + 100.0 * \\arr[0][1] ) * V(a, b);";
    for (order, first, second) in [("name_first", two_name, two), ("array_first", two, two_name)] {
        cases.push(one(
            &format!("two_ranges_{order}"),
            &format!("{first}\n{second}\n{two_read}"),
            "arr[0][1]",
            "arr",
            two_name,
            20,
        ));
    }
    cases.push(one(
        "two_ranges_variable",
        "    real \\arr[0][1] ;\n    real arr[0:1][0:1];\n    analog begin\n        \\arr[0][1]  = 5.0;\n        \
         arr[0][1] = 2.0;\n        arr[1][0] = 3.0;\n        I(a, b) <+ (arr[0][1] + 10.0 * arr[1][0] + 100.0 * \
         \\arr[0][1] ) * V(a, b);\n    end",
        "arr[0][1]",
        "arr",
        "    real \\arr[0][1] ;",
        10,
    ));
    cases.push(one(
        "descending",
        "    parameter real \\arr[0]  = 3.0;\n    parameter real arr[1:0] = '{2.0, 1.0};\n    analog I(a, b) <+ \
         (arr[0] + 10.0 * arr[1] + 100.0 * \\arr[0] ) * V(a, b);",
        "arr[0]",
        "arr",
        "    parameter real \\arr[0]  = 3.0;",
        20,
    ));
    cases.push(one(
        "below_zero",
        "    parameter real \\arr[-1]  = 3.0;\n    parameter real arr[-1:0] = '{1.0, 2.0};\n    analog I(a, b) \
         <+ (arr[-1] + 10.0 * arr[0] + 100.0 * \\arr[-1] ) * V(a, b);",
        "arr[-1]",
        "arr",
        "    parameter real \\arr[-1]  = 3.0;",
        20,
    ));

    // An array whose own name is spelled like an element, in both orders: a parameter and
    // a variable
    let named = [
        ("parameter", "    parameter real \\arr[0] [0:1] = '{5.0, 6.0};", PARR_DECL, 20),
        ("variable", "    real \\arr[0] [0:1];", "    real arr[0:1];", 10),
    ];
    for (kind, name_decl, array_decl, column) in named {
        for (order, first, second) in
            [("name_first", name_decl, array_decl), ("array_first", array_decl, name_decl)]
        {
            let read = if kind == "parameter" {
                "    analog I(a, b) <+ (arr[0] + 10.0 * arr[1] + 100.0 * \\arr[0] [0] + 1000.0 * \\arr[0] \
                 [1]) * V(a, b);"
            } else {
                "    analog begin\n        arr[0] = 1.0;\n        arr[1] = 2.0;\n        \\arr[0] [0] = \
                 5.0;\n        \\arr[0] [1] = 6.0;\n        I(a, b) <+ (arr[0] + 10.0 * arr[1] + 100.0 * \
                 \\arr[0] [0] + 1000.0 * \\arr[0] [1]) * V(a, b);\n    end"
            };
            cases.push(one(
                &format!("array_named_{kind}_{order}"),
                &format!("{first}\n{second}\n{read}"),
                "arr[0]",
                "arr",
                name_decl,
                column,
            ));
        }
    }
    // two arrays whose elements are spelled alike, in both orders
    let alike =
        "the element 'c[0][0]' of the array 'c[0]' is spelled like an element of the array \
                 'c', which is declared in the same scope";
    let like_decl = "    parameter real \\c[0] [0:1] = '{5.0, 6.0};";
    let two_decl = "    parameter real c[0:1][0:1] = '{'{1.0, 2.0}, '{3.0, 4.0}};";
    let both_read =
        "    analog I(a, b) <+ (c[0][1] + 10.0 * c[1][0] + 100.0 * \\c[0] [0] + 1000.0 * \\c[0] \
                     [1]) * V(a, b);";
    for (order, first, second) in
        [("name_first", like_decl, two_decl), ("array_first", two_decl, like_decl)]
    {
        let src = format!(
            "`include \"disciplines.vams\"\n{}",
            module("top", "a, b", &format!("{first}\n{second}\n{both_read}"))
        );
        let errors = vec![(alike.to_owned(), line_of(&src, like_decl), 20)];
        cases.push((format!("elements_alike_{order}"), src, errors));
    }
    // an argument of a function beside a local array of the function, in both orders
    for (order, decls) in [
        (
            "name_first",
            "        input x, \\fv[0] ;\n        real x, \\fv[0] ;\n        real fv[0:1];",
        ),
        (
            "array_first",
            "        real fv[0:1];\n        input x, \\fv[0] ;\n        real x, \\fv[0] ;",
        ),
    ] {
        cases.push(one(
            &format!("function_argument_{order}"),
            &format!(
                "    analog function real f;\n{decls}\n        begin\n            fv[0] = 1.0;\n            \
                 fv[1] = 2.0;\n            f = (fv[0] + 10.0 * fv[1] + 100.0 * \\fv[0] ) * x;\n        \
                 end\n    endfunction\n    analog I(a, b) <+ f(V(a, b), 7.0);"
            ),
            "fv[0]",
            "fv",
            "        input x, \\fv[0] ;",
            18,
        ));
    }

    let mut found = Found::default();
    check_errors("element", &cases, &mut found)?;

    // What is no element is a name of its own, with the value that the text says: an index
    // outside of the range (21 S of the array and 300 S of the name), one index where the
    // array has two (32 S and 300 S), and the same name in another module.
    let outside = "    parameter real \\arr[2]  = 3.0;\n    parameter real arr[0:1] = '{1.0, 2.0};\n    analog \
                   I(a, b) <+ (arr[0] + 10.0 * arr[1] + 100.0 * \\arr[2] ) * V(a, b);";
    let outside_variable = "    real arr[0:1];\n    real \\arr[2] ;\n    analog begin\n        \\arr[2]  = 3.0;\n        \
                            arr[0] = 1.0;\n        arr[1] = 2.0;\n        I(a, b) <+ (arr[0] + 10.0 * arr[1] + \
                            100.0 * \\arr[2] ) * V(a, b);\n    end";
    let part = "    parameter real \\arr[0]  = 3.0;\n    parameter real arr[0:1][0:1] = '{'{1.0, 2.0}, '{3.0, \
                4.0}};\n    analog I(a, b) <+ (arr[0][1] + 10.0 * arr[1][0] + 100.0 * \\arr[0] ) * V(a, b);";
    let other_module = format!(
        "{}{}",
        module("other", "a, b", "    parameter real arr[0:1] = '{1.0, 2.0};\n    analog I(a, b) <+ arr[1] * V(a, b);"),
        module("top", "a, b", "    parameter real \\arr[0]  = 3.0;\n    analog I(a, b) <+ 107.0 * \\arr[0]  * V(a, b);")
    );
    let own = [
        ("outside", module("top", "a, b", outside), 321.0),
        ("outside_variable", module("top", "a, b", outside_variable), 321.0),
        ("part", module("top", "a, b", part), 332.0),
        ("other_module", other_module, 321.0),
    ];
    for (mode, (way, ..)) in MODES.iter().enumerate() {
        for (name, modules, g) in &own {
            found.checks += 1;
            let src = format!("`include \"disciplines.vams\"\n{modules}");
            match conductance(&format!("element_own_{name}"), &src, mode)? {
                Ok(got) if (got - g).abs() <= 1e-9 * g => (),
                Ok(got) => found.wrong.push(format!("{name}{way}: {got} S, expected {g} S")),
                Err(text) => found.wrong.push(format!("{name}{way}: {text}")),
            }
        }
    }
    found.conclude()
}

/// What was right before and stays: an array of the module that has the instances beside
/// instances without one, an element of it as the value of a parameter of an instance, an
/// array of a named block, an array variable, a bus and single parameters of two
/// instances, a single parameter `arr` in the instance beside an array `arr` above, and a
/// local array in one instance.
pub fn controls() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }
    let g = &["g"][..];
    let scal_arr = "    parameter real arr = 1.0;\n    analog I(a, b) <+ arr * V(a, b);";
    let parr_56 = PARR.replace("'{1.0, 2.0}", "'{5.0, 6.0}");
    let cases = vec![
        Case::new(
            "above_i1",
            leaf(SCAL),
            &format!("    leaf x1(a, b);\n{PARR}"),
            &format!("{}\n{PARR}", flat(SCAL, "x1__", g)),
            Some(22.0),
        ),
        Case::new(
            "above_i2",
            leaf(SCAL),
            &format!("    leaf x1(a, b);\n    leaf x2(a, b);\n{PARR}"),
            &format!("{}\n{}\n{PARR}", flat(SCAL, "x1__", g), flat(SCAL, "x2__", g)),
            Some(23.0),
        ),
        Case::new(
            "above_pass",
            leaf(SCAL),
            &format!("{PARR}\n    leaf #(.g(arr[1])) x1(a, b);"),
            &format!("{PARR}\n{}", flat(&SCAL.replace("g = 1.0", "g = arr[1]"), "x1__", g)),
            Some(23.0),
        ),
        Case::new(
            "above_arrinst",
            leaf(SCAL),
            &format!("{PARR}\n    leaf #(.g(arr[0])) x[0:1](a, b);"),
            &format!(
                "{PARR}\n{}\n{}",
                flat(&SCAL.replace("g = 1.0", "g = arr[0]"), "x_0__", g),
                flat(&SCAL.replace("g = 1.0", "g = arr[0]"), "x_1__", g)
            ),
            Some(23.0),
        ),
        plain("block", BLCK, &["blk"], 2, Some(21.0)),
        Case::new(
            "path_block",
            leaf(BLCK),
            "    leaf x1(a, b);\n    analog I(a, b) <+ x1.blk.arr[1] * V(a, b);",
            &format!(
                "{}\n    analog I(a, b) <+ x1__blk.arr[1] * V(a, b);",
                flat(BLCK, "x1__", &["blk"])
            ),
            Some(23.0),
        ),
        plain("array_variable", AVAR, &["z"], 2, Some(3.0)),
        plain("bus", ABUS, &["w"], 2, None),
        Case::new(
            "scalar_i2",
            leaf(SCAL),
            "    leaf #(.g(3.0)) x1(a, b);\n    leaf x2(a, b);",
            &format!(
                "{}\n{}",
                flat(&SCAL.replace("g = 1.0", "g = 3.0"), "x1__", g),
                flat(SCAL, "x2__", g)
            ),
            Some(4.0),
        ),
        Case::new(
            "scalar_order",
            leaf(SCG),
            "    leaf #(3.0) x1(a, b);",
            &flat(
                &SCG.replace("g = 1.0", "g = 3.0").replace("$param_given(g)", "1"),
                "x1__",
                &["g", "h"],
            ),
            Some(123.0),
        ),
        Case::new(
            "scalar_in_leaf",
            module("leaf", "a, b", scal_arr),
            &format!("{parr_56}\n    leaf x1(a, b);"),
            &format!("{parr_56}\n{}", flat(scal_arr, "x1__", &["arr"])),
            Some(66.0),
        ),
        plain("local", LOCL, &["arr"], 1, Some(21.0)),
        Case::new(
            "local_by_order_i1",
            leaf(LOCH),
            "    leaf #(5.0) x1(a, b);",
            &flat(&LOCH.replace("h = 1.0", "h = 5.0"), "x1__", &["arr", "h"]),
            Some(521.0),
        ),
    ];
    let mut found = Found::default();
    check("controls", &cases, &mut found)?;
    found.conclude()
}

/// The lines `lines`, each with `by` in front of it
fn indent(lines: &[&str], by: &str) -> String {
    let lines = lines.iter().flat_map(|part| part.lines()).filter(|line| !line.is_empty());
    lines.map(|line| format!("{by}{line}")).collect::<Vec<_>>().join("\n")
}

/// The line of `src` that begins with the first line of `text`, counted from 1
fn line_of(src: &str, text: &str) -> usize {
    let text = text.lines().next().unwrap_or_default();
    1 + src.lines().position(|line| line.starts_with(text)).expect("the line is in the file")
}

/// A name that is spelled like an element of an array where the two are declared in two
/// scopes of one module and the inner scope sees the outer one: the array in a module and
/// the name in a named block of it (`parameter real arr[0:1]` and `real \arr[0] ;`), or the
/// name in the module and the array in the block; a block and a block in it; the named
/// block of a genvar loop; a module and an analog function of it, which sees the parameters
/// and the functions of its module and nothing else; a function and a block of it.
///
/// Inside the inner scope the compiler found the one that is declared there under the name
/// `arr[0]`: a block that read `arr[0]` of its module read its own variable (727 S where the
/// text says 721 S), and one that read the parameter `\arr[0] ` of its module read the
/// element of its own array (121 S); with a named block or an argument of a function as
/// the name the compiler ended ("invalid HIR: path BitSelect ... was not resolved"). It is
/// one error, at the declaration in the inner scope, that names the array and the scope
/// that it is declared in; it does not ask for the order of the two in the text or whether
/// either is used, and no second error follows where the name is read.
///
/// Two scopes that do not see each other have the two as two things, with the value that
/// the text says: two blocks beside each other, two functions, a function and a variable
/// of its module; and what is no element (an index outside of the range, one index of two
/// ranges), and an array of a block with the name of an array of its module.
pub fn scope_names() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }
    let said = |name: &str, name_scope: &str, array: &str, array_scope: &str| {
        format!(
            "the name '{name}' of {name_scope} is spelled like an element of the array '{array}', \
             which is declared in {array_scope}"
        )
    };
    let top = "module 'top'";
    let file =
        |items: &str| format!("`include \"disciplines.vams\"\n{}", module("top", "a, b", items));
    let leaf7 =
        module("leaf7", "a, b", "    parameter real g = 7.0;\n    analog I(a, b) <+ g * V(a, b);");
    let mut cases: Vec<Wrong> = Vec::new();
    let read = "I(a, b) <+ (arr[0] + 10.0 * arr[1] + 100.0 * \\arr[0] ) * V(a, b);";
    let set = "arr[0] = 1.0;\narr[1] = 2.0;";

    // The array in the module, the name in a named block: (the array, its declaration, the
    // statements of the module that set it)
    let outer_arrays = [
        ("parameter", "parameter real arr[0:1] = '{1.0, 2.0};", ""),
        ("local", "localparam real arr[0:1] = '{1.0, 2.0};", ""),
        ("variable", "real arr[0:1];", "analog begin\n    arr[0] = 1.0;\n    arr[1] = 2.0;\nend"),
    ];
    // (the name, its declaration in the block, the statement that sets it, the column of
    // the name in its declaration)
    let inner_names = [
        ("variable", "real \\arr[0] ;", "\\arr[0]  = 7.0;", 6),
        ("parameter", "parameter real \\arr[0]  = 7.0;", "", 16),
        ("localparam", "localparam real \\arr[0]  = 7.0;", "", 17),
    ];
    for (array, array_decl, array_set) in outer_arrays {
        for (kind, decl, name_set, column) in inner_names {
            for array_first in [true, false] {
                if array == "local" && (kind != "variable" || !array_first) {
                    continue;
                }
                let block =
                    format!("analog begin : blk\n{}\nend", indent(&[decl, name_set, read], "    "));
                let items = if array_first {
                    indent(&[array_decl, array_set, &block], "    ")
                } else {
                    indent(&[array_set, &block, array_decl], "    ")
                };
                let src = file(&items);
                let errors = vec![(
                    said("arr[0]", "block 'blk'", "arr", top),
                    line_of(&src, &format!("        {decl}")),
                    8 + column,
                )];
                let order = if array_first { "array_first" } else { "block_first" };
                cases.push((format!("block_name_{array}_{kind}_{order}"), src, errors));
            }
        }
        // a named block of the block with the name: the compiler ended where the block
        // read the element
        if array != "local" {
            let block = "analog begin : blk\n    I(a, b) <+ (arr[0] + 10.0 * arr[1]) * V(a, b);\n    begin : \
                         \\arr[0] \n        I(a, b) <+ 700.0 * V(a, b);\n    end\nend";
            let src = file(&indent(&[array_decl, array_set, block], "    "));
            let errors = vec![(
                said("arr[0]", "block 'blk'", "arr", top),
                line_of(&src, "        begin : \\arr[0] "),
                17,
            )];
            cases.push((format!("block_name_{array}_block"), src, errors));
        }
    }
    // the name is declared and not used, and the element is read outside of the block
    let src = file(
        "    parameter real arr[0:1] = '{1.0, 2.0};\n    analog begin : blk\n        real \\arr[0] ;\n        \
         I(a, b) <+ 0.0 * V(a, b);\n    end\n    analog I(a, b) <+ (arr[0] + 10.0 * arr[1]) * V(a, b);",
    );
    let errors = vec![(
        said("arr[0]", "block 'blk'", "arr", top),
        line_of(&src, "        real \\arr[0] ;"),
        14,
    )];
    cases.push(("block_name_not_used".to_owned(), src, errors));

    // The name in the module, the array in a named block: (the name, its declarations,
    // the statements of the module that set it, what reads it inside the block)
    let name_read = "I(a, b) <+ 100.0 * \\arr[0]  * V(a, b);";
    let outer_names = [
        ("parameter", "parameter real \\arr[0]  = 7.0;", "", name_read),
        ("localparam", "localparam real \\arr[0]  = 7.0;", "", name_read),
        ("variable", "real \\arr[0] ;", "analog begin\n    \\arr[0]  = 7.0;\nend", name_read),
        (
            "net",
            "electrical \\arr[0] ;",
            "",
            "I(a, \\arr[0] ) <+ 700.0 * V(a, \\arr[0] );\nI(\\arr[0] , b) <+ V(\\arr[0] , b);",
        ),
        ("branch", "branch (a, b) \\arr[0] ;", "", "I(\\arr[0] ) <+ 700.0 * V(\\arr[0] );"),
        (
            "block",
            "analog begin : \\arr[0] \n    parameter real q = 7.0;\n    I(a, b) <+ 0.0 * q * V(a, b);\nend",
            "",
            "I(a, b) <+ 100.0 * \\arr[0] .q * V(a, b);",
        ),
        (
            "function",
            "analog function real \\arr[0] ;\n    input x;\n    real x;\n    begin\n        \\arr[0]  = 7.0 * \
             x;\n    end\nendfunction",
            "",
            "I(a, b) <+ 100.0 * \\arr[0] (1.0) * V(a, b);",
        ),
        ("instance", "leaf7 \\arr[0] (a, b);", "", "I(a, b) <+ 100.0 * \\arr[0] .g * V(a, b);"),
        (
            "aliasparam",
            "parameter real h = 7.0;\naliasparam \\arr[0]  = h;",
            "",
            "I(a, b) <+ 100.0 * h * V(a, b);",
        ),
        (
            "genvar",
            "genvar \\arr[0] ;",
            "",
            "for (\\arr[0]  = 0; \\arr[0]  < 7; \\arr[0]  = \\arr[0]  + 1)\n    I(a, b) <+ 100.0 * V(a, b);",
        ),
        ("event", "event \\arr[0] ;", "", "I(a, b) <+ 700.0 * V(a, b);"),
    ];
    // (the array, its declaration in the block, the statements that set it, the column of
    // its name)
    let inner_arrays = [
        ("variable", "real arr[0:1];", set, 6),
        ("parameter", "parameter real arr[0:1] = '{1.0, 2.0};", "", 16),
    ];
    let array_read = "I(a, b) <+ (arr[0] + 10.0 * arr[1]) * V(a, b);";
    for (kind, decl, name_set, name_read) in outer_names {
        for (array, array_decl, array_set, column) in inner_arrays {
            for name_first in [true, false] {
                if !name_first && !matches!(kind, "parameter" | "variable" | "net") {
                    continue;
                }
                let block = format!(
                    "analog begin : blk\n{}\nend",
                    indent(&[array_decl, array_set, array_read, name_read], "    ")
                );
                let items = if name_first {
                    indent(&[decl, name_set, &block], "    ")
                } else {
                    indent(&[name_set, &block, decl], "    ")
                };
                let src = format!(
                    "`include \"disciplines.vams\"\n{leaf7}{}",
                    module("top", "a, b", &items)
                );
                let errors = vec![(
                    said("arr[0]", top, "arr", "block 'blk'"),
                    line_of(&src, &format!("        {array_decl}")),
                    8 + column,
                )];
                let order = if name_first { "name_first" } else { "block_first" };
                cases.push((format!("block_array_{kind}_{array}_{order}"), src, errors));
            }
        }
    }
    // the name is not read in the block
    let src = file(
        "    parameter real \\arr[0]  = 7.0;\n    analog begin : blk\n        real arr[0:1];\n        arr[0] = \
         1.0;\n        arr[1] = 2.0;\n        I(a, b) <+ (arr[0] + 10.0 * arr[1]) * V(a, b);\n    end\n    \
         analog I(a, b) <+ 100.0 * \\arr[0]  * V(a, b);",
    );
    let errors = vec![(
        said("arr[0]", top, "arr", "block 'blk'"),
        line_of(&src, "        real arr[0:1];"),
        14,
    )];
    cases.push(("block_array_read_outside".to_owned(), src, errors));

    // A block and a block in it, a block between the two, and the module with a block of a
    // block: (the case, the items of `top`, the scope of the name, the scope of the array,
    // the line with the error, its column)
    let nested = [
        (
            "nested_name_variable",
            "    analog begin : blk\n        real arr[0:1];\n        arr[0] = 1.0;\n        arr[1] = 2.0;\n        \
             begin : inner\n            real \\arr[0] ;\n            \\arr[0]  = 7.0;\n            I(a, b) <+ \
             (arr[0] + 10.0 * arr[1] + 100.0 * \\arr[0] ) * V(a, b);\n        end\n    end",
            "block 'inner'",
            "block 'blk'",
            "            real \\arr[0] ;",
            18,
        ),
        (
            "nested_name_parameter",
            "    analog begin : blk\n        parameter real arr[0:1] = '{1.0, 2.0};\n        begin : inner\n            \
             parameter real \\arr[0]  = 7.0;\n            I(a, b) <+ (arr[0] + 10.0 * arr[1] + 100.0 * \
             \\arr[0] ) * V(a, b);\n        end\n    end",
            "block 'inner'",
            "block 'blk'",
            "            parameter real \\arr[0]  = 7.0;",
            28,
        ),
        (
            "nested_name_block",
            "    analog begin : blk\n        real arr[0:1];\n        arr[0] = 1.0;\n        arr[1] = 2.0;\n        \
             begin : inner\n            I(a, b) <+ (arr[0] + 10.0 * arr[1]) * V(a, b);\n            begin : \
             \\arr[0] \n                I(a, b) <+ 700.0 * V(a, b);\n            end\n        end\n    end",
            "block 'inner'",
            "block 'blk'",
            "            begin : \\arr[0] ",
            21,
        ),
        (
            "nested_name_between",
            "    analog begin : blk\n        real arr[0:1];\n        arr[0] = 1.0;\n        arr[1] = 2.0;\n        \
             begin : between\n            begin : inner\n                real \\arr[0] ;\n                \
             \\arr[0]  = 7.0;\n                I(a, b) <+ (arr[0] + 10.0 * arr[1] + 100.0 * \\arr[0] ) * V(a, \
             b);\n            end\n        end\n    end",
            "block 'inner'",
            "block 'blk'",
            "                real \\arr[0] ;",
            22,
        ),
        (
            "nested_array_variable",
            "    analog begin : blk\n        real \\arr[0] ;\n        \\arr[0]  = 7.0;\n        begin : inner\n            \
             real arr[0:1];\n            arr[0] = 1.0;\n            arr[1] = 2.0;\n            I(a, b) <+ (arr[0] \
             + 10.0 * arr[1] + 100.0 * \\arr[0] ) * V(a, b);\n        end\n    end",
            "block 'blk'",
            "block 'inner'",
            "            real arr[0:1];",
            18,
        ),
        (
            "nested_array_localparam",
            "    analog begin : blk\n        localparam real \\arr[0]  = 7.0;\n        begin : inner\n            \
             parameter real arr[0:1] = '{1.0, 2.0};\n            I(a, b) <+ (arr[0] + 10.0 * arr[1] + 100.0 * \
             \\arr[0] ) * V(a, b);\n        end\n    end",
            "block 'blk'",
            "block 'inner'",
            "            parameter real arr[0:1] = '{1.0, 2.0};",
            28,
        ),
        (
            "nested_array_block_beside",
            "    analog begin : blk\n        begin : \\arr[0] \n            parameter real q = 7.0;\n            \
             I(a, b) <+ 0.0 * q * V(a, b);\n        end\n        begin : inner\n            real arr[0:1];\n            \
             arr[0] = 1.0;\n            arr[1] = 2.0;\n            I(a, b) <+ (arr[0] + 10.0 * arr[1] + 100.0 * \
             \\arr[0] .q) * V(a, b);\n        end\n    end",
            "block 'blk'",
            "block 'inner'",
            "            real arr[0:1];",
            18,
        ),
        (
            "module_array_block_of_a_block",
            "    parameter real arr[0:1] = '{1.0, 2.0};\n    analog begin : blk\n        begin : inner\n            \
             real \\arr[0] ;\n            \\arr[0]  = 7.0;\n            I(a, b) <+ (arr[0] + 10.0 * arr[1] + \
             100.0 * \\arr[0] ) * V(a, b);\n        end\n    end",
            "block 'inner'",
            top,
            "            real \\arr[0] ;",
            18,
        ),
        (
            "module_name_block_of_a_block",
            "    parameter real \\arr[0]  = 7.0;\n    analog begin : blk\n        begin : inner\n            real \
             arr[0:1];\n            arr[0] = 1.0;\n            arr[1] = 2.0;\n            I(a, b) <+ (arr[0] + \
             10.0 * arr[1] + 100.0 * \\arr[0] ) * V(a, b);\n        end\n    end",
            top,
            "block 'inner'",
            "            real arr[0:1];",
            18,
        ),
        // the named block of a genvar loop, the element read with the genvar as its index
        (
            "loop_name",
            "    parameter real arr[0:1] = '{1.0, 2.0};\n    genvar i;\n    analog begin\n        for (i = 0; i < \
             1; i = i + 1) begin : lp\n            real \\arr[0] ;\n            \\arr[0]  = 7.0;\n            \
             I(a, b) <+ (arr[i] + 10.0 * arr[1] + 100.0 * \\arr[0] ) * V(a, b);\n        end\n    end",
            "block 'lp'",
            top,
            "            real \\arr[0] ;",
            18,
        ),
        (
            "loop_array",
            "    parameter real \\arr[0]  = 7.0;\n    genvar i;\n    analog begin\n        for (i = 0; i < 1; i = \
             i + 1) begin : lp\n            real arr[0:1];\n            arr[0] = 1.0;\n            arr[1] = \
             2.0;\n            I(a, b) <+ (arr[0] + 10.0 * arr[1] + 100.0 * \\arr[0] ) * V(a, b);\n        \
             end\n    end",
            top,
            "block 'lp'",
            "            real arr[0:1];",
            18,
        ),
        // the index of the element as an expression
        (
            "index_expression",
            "    parameter real arr[0:1] = '{1.0, 2.0};\n    analog begin : blk\n        real \\arr[0] ;\n        \
             \\arr[0]  = 7.0;\n        I(a, b) <+ (arr[1-1] + 10.0 * arr[1] + 100.0 * \\arr[0] ) * V(a, \
             b);\n    end",
            "block 'blk'",
            top,
            "        real \\arr[0] ;",
            14,
        ),
        // a range that descends
        (
            "descending",
            "    parameter real \\arr[0]  = 7.0;\n    analog begin : blk\n        parameter real arr[1:0] = \
             '{2.0, 1.0};\n        I(a, b) <+ (arr[0] + 10.0 * arr[1] + 100.0 * \\arr[0] ) * V(a, b);\n    end",
            top,
            "block 'blk'",
            "        parameter real arr[1:0] = '{2.0, 1.0};",
            24,
        ),
        // an array of the block whose own name is spelled like an element of the module's
        (
            "array_named",
            "    parameter real arr[0:1] = '{1.0, 2.0};\n    analog begin : blk\n        real \\arr[0] \
             [0:1];\n        \\arr[0] [0] = 5.0;\n        \\arr[0] [1] = 6.0;\n        I(a, b) <+ (arr[0] + \
             10.0 * arr[1] + 100.0 * \\arr[0] [0] + 1000.0 * \\arr[0] [1]) * V(a, b);\n    end",
            "block 'blk'",
            top,
            "        real \\arr[0] [0:1];",
            14,
        ),
    ];
    for (name, items, name_scope, array_scope, line, column) in nested {
        let src = file(items);
        let errors =
            vec![(said("arr[0]", name_scope, "arr", array_scope), line_of(&src, line), column)];
        cases.push((name.to_owned(), src, errors));
    }
    // two ranges, a range below zero, and two arrays whose elements are spelled alike
    let other = [
        (
            "two_ranges",
            "    parameter real arr[0:1][0:1] = '{'{1.0, 2.0}, '{3.0, 4.0}};\n    analog begin : blk\n        real \
             \\arr[0][1] ;\n        \\arr[0][1]  = 7.0;\n        I(a, b) <+ (arr[0][1] + 10.0 * arr[1][0] + \
             100.0 * \\arr[0][1] ) * V(a, b);\n    end",
            said("arr[0][1]", "block 'blk'", "arr", top),
            "        real \\arr[0][1] ;",
        ),
        (
            "below_zero",
            "    parameter real arr[-1:0] = '{1.0, 2.0};\n    analog begin : blk\n        real \\arr[-1] ;\n        \
             \\arr[-1]  = 7.0;\n        I(a, b) <+ (arr[-1] + 10.0 * arr[0] + 100.0 * \\arr[-1] ) * V(a, \
             b);\n    end",
            said("arr[-1]", "block 'blk'", "arr", top),
            "        real \\arr[-1] ;",
        ),
        (
            "elements_alike",
            "    parameter real c[0:1][0:1] = '{'{1.0, 2.0}, '{3.0, 4.0}};\n    analog begin : blk\n        real \
             \\c[0] [0:1];\n        \\c[0] [0] = 5.0;\n        \\c[0] [1] = 6.0;\n        I(a, b) <+ (c[0][1] + \
             10.0 * c[1][0] + 100.0 * \\c[0] [0] + 1000.0 * \\c[0] [1]) * V(a, b);\n    end",
            "the element 'c[0][0]' of the array 'c[0]' of block 'blk' is spelled like an element of the \
             array 'c', which is declared in module 'top'"
                .to_owned(),
            "        real \\c[0] [0:1];",
        ),
    ];
    for (name, items, message, line) in other {
        let src = file(items);
        let errors = vec![(message, line_of(&src, line), 14)];
        cases.push((name.to_owned(), src, errors));
    }

    // A module and an analog function of it, which sees the parameters and the functions
    // of the module; a function and a block of it; the module and a block of a function:
    // (the case, the items of `top`, the scope of the name, the scope of the array, the
    // line with the error, its column)
    let call = "    analog I(a, b) <+ f(V(a, b));";
    let fun = |decls: &str, stmts: &str| {
        format!(
            "    analog function real f;\n        input x;\n        real x;\n{}\n        begin\n{}\n        \
             end\n    endfunction",
            indent(&[decls], "        "),
            indent(&[stmts], "            ")
        )
    };
    let f_read = "f = (arr[0] + 10.0 * arr[1] + 100.0 * \\arr[0] ) * x;";
    let f_name = fun("real \\arr[0] ;", &format!("\\arr[0]  = 7.0;\n{f_read}"));
    let f_array = fun("real arr[0:1];", &format!("{set}\n{f_read}"));
    let f_block = "    analog function real f;\n        input x;\n        real x;\n        begin\n            f = \
                   (arr[0] + 10.0 * arr[1]) * x;\n            begin : \\arr[0] \n                f = f + 700.0 * \
                   x;\n            end\n        end\n    endfunction";
    let f_argument = "    analog function real f;\n        input x, \\arr[0] ;\n        real x;\n        real \
                      \\arr[0] ;\n        begin\n            f = (arr[0] + 10.0 * arr[1] + 100.0 * \\arr[0] ) * \
                      x;\n        end\n    endfunction";
    let f_array_argument = "    analog function real f;\n        input x, arr;\n        real x;\n        real \
                            arr[0:1];\n        begin\n            f = (arr[0] + 10.0 * arr[1] + 100.0 * \\arr[0] \
                            ) * x;\n        end\n    endfunction";
    let call_7 = "    analog I(a, b) <+ f(V(a, b), 7.0);";
    let pa = "    parameter real pa[0:1] = '{1.0, 2.0};";
    let call_pa = "    analog I(a, b) <+ f(V(a, b), pa);";
    let named_function = "    analog function real \\arr[0] ;\n        input x;\n        real x;\n        begin\n            \
                          \\arr[0]  = 7.0 * x;\n        end\n    endfunction";
    let f_calls = fun(
        "real arr[0:1];",
        &format!("{set}\nf = (arr[0] + 10.0 * arr[1] + 100.0 * \\arr[0] (1.0)) * x;"),
    );
    let in_function = "function 'f'";
    let functions: Vec<(&str, String, &str, &str, &str, usize)> = vec![
        (
            "function_name_parameter",
            format!("{PARR_DECL}\n{f_name}\n{call}"),
            in_function,
            top,
            "        real \\arr[0] ;",
            14,
        ),
        (
            "function_name_parameter_behind",
            format!("{f_name}\n{call}\n{PARR_DECL}"),
            in_function,
            top,
            "        real \\arr[0] ;",
            14,
        ),
        (
            "function_name_local",
            format!("    localparam real arr[0:1] = '{{1.0, 2.0}};\n{f_name}\n{call}"),
            in_function,
            top,
            "        real \\arr[0] ;",
            14,
        ),
        (
            "function_argument_parameter",
            format!("{PARR_DECL}\n{f_argument}\n{call_7}"),
            in_function,
            top,
            "        input x, \\arr[0] ;",
            18,
        ),
        (
            "function_block_parameter",
            format!("{PARR_DECL}\n{f_block}\n{call}"),
            in_function,
            top,
            "            begin : \\arr[0] ",
            21,
        ),
        (
            "function_array_parameter",
            format!("    parameter real \\arr[0]  = 7.0;\n{f_array}\n{call}"),
            top,
            in_function,
            "        real arr[0:1];",
            14,
        ),
        (
            "function_array_parameter_behind",
            format!("{f_array}\n{call}\n    parameter real \\arr[0]  = 7.0;"),
            top,
            in_function,
            "        real arr[0:1];",
            14,
        ),
        (
            "function_array_localparam",
            format!("    localparam real \\arr[0]  = 7.0;\n{f_array}\n{call}"),
            top,
            in_function,
            "        real arr[0:1];",
            14,
        ),
        (
            "function_array_argument_parameter",
            format!("{pa}\n    parameter real \\arr[0]  = 7.0;\n{f_array_argument}\n{call_pa}"),
            top,
            in_function,
            "        real arr[0:1];",
            14,
        ),
        (
            "function_array_function",
            format!("{named_function}\n{f_calls}\n{call}"),
            top,
            in_function,
            "        real arr[0:1];",
            14,
        ),
        // a function and a named block of it
        (
            "function_block_name",
            format!(
                "{}\n{call}",
                fun(
                    "real arr[0:1];",
                    &format!("{set}\nbegin : fb\n    real \\arr[0] ;\n    \\arr[0]  = 7.0;\n    {f_read}\nend")
                )
            ),
            "block 'fb'",
            in_function,
            "                real \\arr[0] ;",
            22,
        ),
        (
            "function_block_array",
            format!(
                "{}\n{call}",
                fun(
                    "real \\arr[0] ;",
                    &format!("\\arr[0]  = 7.0;\nbegin : fb\n    real arr[0:1];\n    {}\n    {f_read}\nend", set.replace('\n', "\n    "))
                )
            ),
            in_function,
            "block 'fb'",
            "                real arr[0:1];",
            22,
        ),
        (
            "function_itself_block_array",
            "    analog function real \\arr[0] ;\n        input x;\n        real x;\n        begin\n            \
             \\arr[0]  = 7.0;\n            begin : fb\n                real arr[0:1];\n                arr[0] = \
             1.0;\n                arr[1] = 2.0;\n                \\arr[0] = (arr[0] + 10.0 * arr[1] + 100.0 * \
             \\arr[0] ) * x;\n            end\n        end\n    endfunction\n    analog I(a, b) <+ \\arr[0] (V(a, \
             b));"
                .to_owned(),
            "function 'arr[0]'",
            "block 'fb'",
            "                real arr[0:1];",
            22,
        ),
        // the module and a named block of a function
        (
            "module_array_function_block",
            format!(
                "{PARR_DECL}\n{}\n{call}",
                fun("", &format!("begin : fb\n    real \\arr[0] ;\n    \\arr[0]  = 7.0;\n    {f_read}\nend"))
            ),
            "block 'fb'",
            top,
            "                real \\arr[0] ;",
            22,
        ),
        (
            "module_name_function_block",
            format!(
                "    parameter real \\arr[0]  = 7.0;\n{}\n{call}",
                fun("", &format!("begin : fb\n    real arr[0:1];\n    {}\n    {f_read}\nend", set.replace('\n', "\n    ")))
            ),
            top,
            "block 'fb'",
            "                real arr[0:1];",
            22,
        ),
    ];
    for (name, items, name_scope, array_scope, line, column) in &functions {
        let src = file(items);
        let errors =
            vec![(said("arr[0]", name_scope, "arr", array_scope), line_of(&src, line), *column)];
        cases.push(((*name).to_owned(), src, errors));
    }

    let mut found = Found::default();
    check_errors("scope", &cases, &mut found)?;

    // Two scopes that do not see each other, and what is no element: two things, with the
    // value that the text says (21 S of the array and 700 S of the name).
    let own_array = "real arr[0:1];\narr[0] = 1.0;\narr[1] = 2.0;\nI(a, b) <+ (arr[0] + 10.0 * arr[1]) * V(a, b);";
    let own_name = "real \\arr[0] ;\n\\arr[0]  = 7.0;\nI(a, b) <+ 100.0 * \\arr[0]  * V(a, b);";
    let block = |name: &str, body: &str, by: &str| {
        format!("{by}begin : {name}\n{}\n{by}end", indent(&[body], &format!("{by}    ")))
    };
    let f_only_name = fun("real \\arr[0] ;", "\\arr[0]  = 7.0;\nf = 100.0 * \\arr[0]  * x;");
    let f_only_array = fun("real arr[0:1];", &format!("{set}\nf = (arr[0] + 10.0 * arr[1]) * x;"));
    let g_only_name = f_only_name.replace("real f;", "real g;").replace("f = 100.0", "g = 100.0");
    let legal: Vec<(&str, String, f64)> = vec![
        (
            "two_blocks",
            format!(
                "    analog {}\n    analog {}",
                block("blk1", own_array, "    ").trim_start(),
                block("blk2", own_name, "    ").trim_start()
            ),
            721.0,
        ),
        (
            "two_blocks_of_a_block",
            format!(
                "    analog begin : blk\n{}\n{}\n    end",
                block("in1", own_name, "        "),
                block("in2", own_array, "        ")
            ),
            721.0,
        ),
        (
            "two_functions",
            format!("{f_only_array}\n{g_only_name}\n    analog I(a, b) <+ f(V(a, b)) + g(V(a, b));"),
            721.0,
        ),
        (
            "block_and_function",
            format!(
                "{f_only_name}\n    analog begin : blk\n        real arr[0:1];\n        arr[0] = 1.0;\n        \
                 arr[1] = 2.0;\n        I(a, b) <+ (arr[0] + 10.0 * arr[1]) * V(a, b) + f(V(a, b));\n    end"
            ),
            721.0,
        ),
        // a function does not see the variables of its module
        (
            "function_name_module_array_variable",
            format!(
                "    real arr[0:1];\n{f_only_name}\n    analog begin\n        arr[0] = 1.0;\n        arr[1] = \
                 2.0;\n        I(a, b) <+ (arr[0] + 10.0 * arr[1]) * V(a, b) + f(V(a, b));\n    end"
            ),
            721.0,
        ),
        (
            "function_array_module_variable",
            format!(
                "    real \\arr[0] ;\n{f_only_array}\n    analog begin\n        \\arr[0]  = 7.0;\n        I(a, b) \
                 <+ 100.0 * \\arr[0]  * V(a, b) + f(V(a, b));\n    end"
            ),
            721.0,
        ),
        // no element: an index outside of the range, and one index of two ranges
        (
            "outside_of_the_range",
            "    parameter real arr[0:1] = '{1.0, 2.0};\n    analog begin : blk\n        real \\arr[2] ;\n        \
             \\arr[2]  = 7.0;\n        I(a, b) <+ (arr[0] + 10.0 * arr[1] + 100.0 * \\arr[2] ) * V(a, \
             b);\n    end"
                .to_owned(),
            721.0,
        ),
        (
            "one_index_of_two",
            "    parameter real arr[0:1][0:1] = '{'{1.0, 2.0}, '{3.0, 4.0}};\n    analog begin : blk\n        real \
             \\arr[0] ;\n        \\arr[0]  = 7.0;\n        I(a, b) <+ (arr[0][1] + 10.0 * arr[1][0] + 100.0 * \
             \\arr[0] ) * V(a, b);\n    end"
                .to_owned(),
            732.0,
        ),
        // an array of the block with the name of the array of the module: 21 S and 43 S
        (
            "array_of_the_same_name",
            "    parameter real arr[0:1] = '{1.0, 2.0};\n    analog I(a, b) <+ (arr[0] + 10.0 * arr[1]) * V(a, \
             b);\n    analog begin : blk\n        real arr[0:1];\n        arr[0] = 3.0;\n        arr[1] = \
             4.0;\n        I(a, b) <+ (arr[0] + 10.0 * arr[1]) * V(a, b);\n    end"
                .to_owned(),
            64.0,
        ),
    ];
    for (mode, (way, ..)) in MODES.iter().enumerate() {
        for (name, items, g) in &legal {
            found.checks += 1;
            match conductance(&format!("scope_own_{name}"), &file(items), mode)? {
                Ok(got) if (got - g).abs() <= 1e-9 * g => (),
                Ok(got) => found.wrong.push(format!("{name}{way}: {got} S, expected {g} S")),
                Err(text) => found.wrong.push(format!("{name}{way}: {text}")),
            }
        }
    }
    found.conclude()
}

/// A leaf with one of every kind of item: 25 S with its net `mid` at the voltage of `b`
/// (21 S of the array and 4 S of the branch `br`)
const KINDS: &str = "    parameter real g = 2.0;
    parameter real arr[0:1] = '{1.0, 2.0};
    localparam real loc[0:1] = '{3.0, 4.0};
    real z[0:1];
    real v;
    electrical mid;
    branch (a, mid) br;
    analog begin : blk
        parameter real k = 5.0;
        z[0] = 1.0;
        z[1] = 1.0;
        v = 1.0;
        I(br) <+ 4.0 * V(br);
        I(mid, b) <+ 4.0 * V(mid, b);
        I(a, b) <+ (arr[0] + 10.0 * arr[1] + 0.0 * (g + loc[0] + z[0] + v + k)) * V(a, b);
    end";

/// A name of a NAMED BLOCK of the module that has the instances which is the name that an
/// item of an instance gets where the instances are flattened (`real x1__g;` in a block
/// beside the parameter `g` of `x1`), or which is spelled like an element of an array of an
/// instance (`real \x1__arr[0] ;` beside `arr[0:1]` of `x1`), is refused at the
/// instantiation, as such a name of the module itself is: the message names the block.
///
/// Inside the block a path into the instance (`x1.g`, `x1.arr[0]`) is written with that
/// name, and it was the item of the block: 7725 S where the text says 7225 S (`x1__g`, as
/// with the compiler before the arrays) and 7125 S (`\x1__arr[0] `), without a message;
/// with a named block of the block as the name the compiler ended. For every kind of item
/// that a block declares, at any depth, in the named block of a genvar loop, through two
/// levels, with an array of instances, in a block of the module between two levels,
/// whether or not a path is read inside the block.
///
/// What stays: a name that is no element (an index outside of the range), a variable or
/// an argument of an analog function of the module (a path is refused inside a function),
/// a block of another module, the bare name `arr` in a block, and an INSTANCE with the
/// name of a flat element (`leaf5 \x1__arr[0] (a, b);` beside `leaf x1(a, b);`): an instance
/// has no name of its own where the instances are flattened.
pub fn block_names() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }
    let kinds = module("leaf", "a, b", KINDS);
    let mid = module("mid", "a, b", "    leaf y(a, b);");
    let esc = module(
        "esc",
        "a, b",
        "    parameter real \\q[0]  = 3.0;\n    analog I(a, b) <+ \\q[0]  * V(a, b);",
    );
    let both = |item: &str, of: &str, other: &str, block: &str, flat: &str| {
        format!(
            "{item} of instance '{of}' (module 'leaf') and {other} '{flat}' of block '{block}' of module \
             'top' both have the name '{flat}' where the instances are flattened: rename the instance or \
             that item of the module"
        )
    };
    // a block `tb` of `top` with the declaration `decl`, behind the instantiation
    let tb = |decl: &str, stmts: &str| {
        format!(
            "    leaf x1(a, b);\n    analog begin : tb\n{}\n    end",
            indent(&[decl, stmts, "I(a, b) <+ 0.0 * V(a, b);"], "        ")
        )
    };
    let elem = "parameter 'arr[0]'";
    // (the case, the modules in front of `top`, the items of `top`, the message, the line
    // of the instantiation that is refused, the column of the instance)
    let x1 = "    leaf x1(a, b);";
    let refused: Vec<(&str, String, String, String, &str, usize)> = vec![
        // an element of the array parameter: read by its path inside the block, outside
        // of it, and not at all; a variable, a parameter, a localparam, a named block
        (
            "element_variable_read_inside",
            kinds.clone(),
            tb(
                "real \\x1__arr[0] ;",
                "\\x1__arr[0]  = 7.0;\nI(a, b) <+ (100.0 * x1.arr[0] + 1000.0 * \\x1__arr[0] ) * V(a, b);",
            ),
            both(elem, "x1", "variable", "tb", "x1__arr[0]"),
            x1,
            10,
        ),
        (
            "element_parameter_read_outside",
            kinds.clone(),
            format!(
                "{}\n    analog I(a, b) <+ 100.0 * x1.arr[0] * V(a, b);",
                tb("parameter real \\x1__arr[0]  = 7.0;", "I(a, b) <+ 1000.0 * \\x1__arr[0]  * V(a, b);")
            ),
            both(elem, "x1", "parameter", "tb", "x1__arr[0]"),
            x1,
            10,
        ),
        (
            "element_localparam_not_read",
            kinds.clone(),
            tb("localparam real \\x1__arr[0]  = 7.0;", ""),
            both(elem, "x1", "parameter", "tb", "x1__arr[0]"),
            x1,
            10,
        ),
        (
            "element_block_read_inside",
            kinds.clone(),
            "    leaf x1(a, b);\n    analog begin : tb\n        I(a, b) <+ 100.0 * x1.arr[0] * V(a, b);\n        \
             begin : \\x1__arr[0] \n            I(a, b) <+ 7000.0 * V(a, b);\n        end\n    end"
                .to_owned(),
            both(elem, "x1", "block", "tb", "x1__arr[0]"),
            x1,
            10,
        ),
        // the block in front of the instantiation
        (
            "element_variable_block_first",
            kinds.clone(),
            "    analog begin : tb\n        real \\x1__arr[0] ;\n        \\x1__arr[0]  = 7.0;\n        I(a, b) <+ \
             (100.0 * x1.arr[0] + 1000.0 * \\x1__arr[0] ) * V(a, b);\n    end\n    leaf x1(a, b);"
                .to_owned(),
            both(elem, "x1", "variable", "tb", "x1__arr[0]"),
            x1,
            10,
        ),
        // a parameter that is no array, and the names of the other kinds of item
        (
            "scalar_variable_read_inside",
            kinds.clone(),
            tb("real x1__g;", "x1__g = 7.0;\nI(a, b) <+ (100.0 * x1.g + 1000.0 * x1__g) * V(a, b);"),
            both("parameter 'g'", "x1", "variable", "tb", "x1__g"),
            x1,
            10,
        ),
        (
            "scalar_array_parameter",
            kinds.clone(),
            tb("parameter real x1__g[0:1] = '{7.0, 0.0};", ""),
            both("parameter 'g'", "x1", "array parameter", "tb", "x1__g"),
            x1,
            10,
        ),
        (
            "array_array_variable_read_inside",
            kinds.clone(),
            tb(
                "real x1__arr[0:1];",
                "x1__arr[0] = 7.0;\nx1__arr[1] = 0.0;\nI(a, b) <+ (100.0 * x1.arr[1] + 1000.0 * x1__arr[0]) * \
                 V(a, b);",
            ),
            both("array parameter 'arr'", "x1", "array variable", "tb", "x1__arr"),
            x1,
            10,
        ),
        (
            "local_array_element",
            kinds.clone(),
            tb("real \\x1__loc[1] ;", "\\x1__loc[1]  = 7.0;"),
            both("parameter 'loc[1]'", "x1", "variable", "tb", "x1__loc[1]"),
            x1,
            10,
        ),
        (
            "array_variable_element",
            kinds.clone(),
            tb("real \\x1__z[0] ;", "\\x1__z[0]  = 7.0;"),
            both("variable 'z[0]'", "x1", "variable", "tb", "x1__z[0]"),
            x1,
            10,
        ),
        (
            "array_variable",
            kinds.clone(),
            tb("real x1__z;", "x1__z = 7.0;"),
            both("array variable 'z'", "x1", "variable", "tb", "x1__z"),
            x1,
            10,
        ),
        (
            "variable",
            kinds.clone(),
            tb("real x1__v;", "x1__v = 7.0;"),
            both("variable 'v'", "x1", "variable", "tb", "x1__v"),
            x1,
            10,
        ),
        (
            "net",
            kinds.clone(),
            tb("real x1__mid;", "x1__mid = 7.0;"),
            both("net 'mid'", "x1", "variable", "tb", "x1__mid"),
            x1,
            10,
        ),
        (
            "block",
            kinds.clone(),
            tb("parameter real x1__blk = 7.0;", "I(a, b) <+ 100.0 * x1.blk.k * V(a, b);"),
            both("block 'blk'", "x1", "parameter", "tb", "x1__blk"),
            x1,
            10,
        ),
        (
            "branch",
            kinds.clone(),
            tb("real x1__br;", "x1__br = 7.0;"),
            both("branch 'br'", "x1", "variable", "tb", "x1__br"),
            x1,
            10,
        ),
        // a block of a block, and the named block of a genvar loop
        (
            "block_of_a_block",
            kinds.clone(),
            "    leaf x1(a, b);\n    analog begin : tb\n        begin : inner\n            real \\x1__arr[0] ;\n            \
             \\x1__arr[0]  = 7.0;\n            I(a, b) <+ (100.0 * x1.arr[0] + 1000.0 * \\x1__arr[0] ) * V(a, \
             b);\n        end\n    end"
                .to_owned(),
            both(elem, "x1", "variable", "inner", "x1__arr[0]"),
            x1,
            10,
        ),
        (
            "loop_block",
            kinds.clone(),
            "    leaf x1(a, b);\n    genvar i;\n    analog begin\n        for (i = 0; i < 1; i = i + 1) begin : \
             lp\n            real \\x1__arr[0] ;\n            \\x1__arr[0]  = 7.0;\n            I(a, b) <+ (100.0 * \
             x1.arr[i] + 1000.0 * \\x1__arr[0] ) * V(a, b);\n        end\n    end"
                .to_owned(),
            both(elem, "x1", "variable", "lp", "x1__arr[0]"),
            x1,
            10,
        ),
        // two levels, and an array of instances
        (
            "two_levels",
            format!("{kinds}{mid}"),
            "    mid x1(a, b);\n    analog begin : tb\n        real \\x1__y__arr[0] ;\n        \\x1__y__arr[0]  = \
             7.0;\n        I(a, b) <+ (100.0 * x1.y.arr[0] + 1000.0 * \\x1__y__arr[0] ) * V(a, b);\n    end"
                .to_owned(),
            both(elem, "x1.y", "variable", "tb", "x1__y__arr[0]"),
            "    mid x1(a, b);",
            9,
        ),
        (
            "array_of_instances",
            kinds.clone(),
            "    leaf x[0:1](a, b);\n    analog begin : tb\n        real \\x_1__arr[0] ;\n        \\x_1__arr[0]  = \
             7.0;\n        I(a, b) <+ (100.0 * x[1].arr[0] + 1000.0 * \\x_1__arr[0] ) * V(a, b);\n    end"
                .to_owned(),
            both(elem, "x[1]", "variable", "tb", "x_1__arr[0]"),
            "    leaf x[0:1](a, b);",
            10,
        ),
        // a block of the module between two levels, with the name that an element of ITS
        // instance gets: said for that module, at its instantiation
        (
            "module_between",
            format!(
                "{kinds}{}",
                module(
                    "mid",
                    "a, b",
                    "    leaf y(a, b);\n    analog begin : mb\n        real \\y__arr[0] ;\n        \\y__arr[0]  = \
                     7.0;\n        I(a, b) <+ (100.0 * y.arr[0] + 1000.0 * \\y__arr[0] ) * V(a, b);\n    end"
                )
            ),
            "    mid x1(a, b);".to_owned(),
            "parameter 'arr[0]' of instance 'y' (module 'leaf') and variable 'y__arr[0]' of block 'mb' of \
             module 'mid' both have the name 'y__arr[0]' where the instances are flattened: rename the \
             instance or that item of the module"
                .to_owned(),
            "    leaf y(a, b);",
            10,
        ),
        // the other way round: an array of the block, and a name of the instance that is
        // spelled like an element of it
        (
            "mirror",
            esc.clone(),
            "    esc x1(a, b);\n    analog begin : tb\n        real x1__q[0:1];\n        x1__q[0] = 1.0;\n        \
             x1__q[1] = 2.0;\n        I(a, b) <+ x1__q[1] * V(a, b);\n    end"
                .to_owned(),
            "parameter 'q[0]' of instance 'x1' (module 'esc') and variable 'x1__q[0]' of block 'tb' of \
             module 'top' both have the name 'x1__q[0]' where the instances are flattened: rename the \
             instance or that item of the module"
                .to_owned(),
            "    esc x1(a, b);",
            9,
        ),
    ];
    let mut found = Found::default();
    for (mode, (way, ..)) in MODES.iter().enumerate() {
        for (name, modules, items, message, at, column) in &refused {
            found.checks += 1;
            let src =
                format!("`include \"disciplines.vams\"\n{modules}{}", module("top", "a, b", items));
            let how = Refused::At(message, line_of(&src, at), *column);
            if let Some(what) = not_refused(&format!("block_names_{name}"), &src, mode, how)? {
                found.wrong.push(format!("{name}{way}: {what}"));
            }
        }
    }

    // What stays, with the value that the text says. The leaf has no net of its own here
    // (`g` and `arr`: 100 S + 21 S); a path reads 1 S and gives 100 S, the name 7000 S.
    let f = |decls: &str, stmts: &str, args: &str| {
        format!(
            "    analog function real f;\n        input {args};\n        real x;\n{}\n        begin\n{}\n        \
             end\n    endfunction",
            indent(&[decls], "        "),
            indent(&[stmts], "            ")
        )
    };
    let read_element = "    analog I(a, b) <+ 100.0 * x1.arr[0] * V(a, b) + f(V(a, b));";
    let other = module(
        "other",
        "a, b",
        "    analog begin : ob\n        real \\x1__arr[0] ;\n        \\x1__arr[0]  = 7.0;\n        I(a, b) <+ 1000.0 * \
         \\x1__arr[0]  * V(a, b);\n    end",
    );
    let mid_above = module(
        "mid",
        "a, b",
        "    leaf y(a, b);\n    analog begin : mb\n        real \\x1__arr[0] ;\n        \\x1__arr[0]  = 7.0;\n        \
         I(a, b) <+ 1000.0 * \\x1__arr[0]  * V(a, b);\n    end",
    );
    let kinds = leaf(G_ARR);
    let leaf5 =
        module("leaf5", "a, b", "    parameter real g = 5.0;\n    analog I(a, b) <+ g * V(a, b);");
    let stays: Vec<(&str, String, String, f64)> = vec![
        (
            "outside_of_the_range",
            kinds.clone(),
            tb(
                "real \\x1__arr[2] ;",
                "\\x1__arr[2]  = 7.0;\nI(a, b) <+ (100.0 * x1.arr[0] + 1000.0 * \\x1__arr[2] ) * V(a, b);",
            ),
            7221.0,
        ),
        (
            "function_variable",
            kinds.clone(),
            format!(
                "    leaf x1(a, b);\n{}\n{read_element}",
                f("real \\x1__arr[0] ;", "\\x1__arr[0]  = 7.0;\nf = 1000.0 * \\x1__arr[0]  * x;", "x")
            ),
            7221.0,
        ),
        (
            "function_argument",
            kinds.clone(),
            format!(
                "    leaf x1(a, b);\n{}\n    analog I(a, b) <+ 100.0 * x1.g * V(a, b) + f(V(a, b), 7.0);",
                f("real x1__g;", "f = 1000.0 * x1__g * x;", "x, x1__g")
            ),
            7221.0,
        ),
        (
            "function_block_variable",
            kinds.clone(),
            format!(
                "    leaf x1(a, b);\n{}\n{read_element}",
                f(
                    "",
                    "begin : fb\n    real \\x1__arr[0] ;\n    \\x1__arr[0]  = 7.0;\n    f = 1000.0 * \\x1__arr[0]  * \
                     x;\nend",
                    "x"
                )
            ),
            7221.0,
        ),
        (
            "block_of_another_module",
            format!("{kinds}{other}"),
            "    leaf x1(a, b);\n    analog I(a, b) <+ 100.0 * x1.arr[0] * V(a, b);".to_owned(),
            221.0,
        ),
        (
            "block_of_an_instance_beside",
            format!("{kinds}{other}"),
            "    leaf x1(a, b);\n    other x2(a, b);\n    analog I(a, b) <+ 100.0 * x1.arr[0] * V(a, b);"
                .to_owned(),
            7221.0,
        ),
        (
            "block_of_the_module_between_name_of_the_level_above",
            format!("{kinds}{mid_above}"),
            "    mid x1(a, b);\n    leaf x2(a, b);".to_owned(),
            7242.0,
        ),
        (
            "bare_name",
            kinds.clone(),
            tb("real arr;", "arr = 7.0;\nI(a, b) <+ (100.0 * x1.arr[0] + 1000.0 * arr) * V(a, b);"),
            7221.0,
        ),
        // an instance with the name of a flat element: 21 S and 5 S, and both read by paths
        (
            "instance_named_like_an_element",
            format!("{}{leaf5}", leaf(R2)),
            "    leaf x1(a, b);\n    leaf5 \\x1__arr[0] (a, b);".to_owned(),
            26.0,
        ),
        (
            "instance_named_like_an_element_paths",
            format!("{}{leaf5}", leaf(R2)),
            "    leaf5 \\x1__arr[0] (a, b);\n    leaf x1(a, b);\n    analog I(a, b) <+ (100.0 * x1.arr[1] + 200.0 * \
             \\x1__arr[0] .g) * V(a, b);"
                .to_owned(),
            1226.0,
        ),
    ];
    for (mode, (way, ..)) in MODES.iter().enumerate() {
        for (name, modules, items, g) in &stays {
            found.checks += 1;
            let src =
                format!("`include \"disciplines.vams\"\n{modules}{}", module("top", "a, b", items));
            match conductance(&format!("block_names_stays_{name}"), &src, mode)? {
                Ok(got) if (got - g).abs() <= 1e-9 * g => (),
                Ok(got) => found.wrong.push(format!("{name}{way}: {got} S, expected {g} S")),
                Err(text) => found.wrong.push(format!("{name}{way}: {text}")),
            }
        }
    }
    found.conclude()
}

/// A name of an INNER SCOPE of an instantiated module (a named block at any depth, the
/// named block of a genvar loop, an analog function: its variables, its arguments and its
/// blocks, and the name of a block in a block) that is the name which an item of that
/// instance gets where the instances are flattened: `real x1__g;` in a block of `leaf`
/// beside its parameter `g`, with `leaf x1(a, b);` in `top`. The text of an instance is
/// written with the names that its items have in the module above (`g` is `x1__g`), and
/// inside the scope the name of the scope was found for both: 707 S where the text says
/// 702 S and 727 S for 721 S, without a message; a net, a branch, a function, a block or
/// the net of an open port of the leaf under such a name was an error at a line of the
/// text that the compiler makes, and a block in a block or an argument of a function that
/// is spelled like a flat element ended the compiler. The same for the module between two
/// levels and an item of ITS instance (`real x1__y__g;` in a block of `mid` that reads
/// `y.g`: 7702 S for 2702 S).
///
/// It is one error at the instantiation in the module that is flattened (`top`), in the
/// file as it is written, that names both items; it does not ask whether the name is used.
/// An analog function sees the parameters and the functions of its module and nothing
/// else, and a path is refused inside a function: its names are held against those kinds
/// of item of its own module alone.
///
/// What stays, with the value that the text says: the same module under another instance
/// name, a block of an instance beside, a name of the level above in the module between
/// and in the leaf, a name of a function with the flat name of what a function does not
/// see, an index outside of the range, and a name that the module of the instance has
/// itself (the two are renamed together).
pub fn inner_names() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }
    let both = |item: &str, of: &str, module: &str, other: &str, owner: &str, flat: &str| {
        format!(
            "{item} of instance '{of}' (module '{module}') and {other} of module '{owner}' both have the \
             name '{flat}' where the instances are flattened: rename the instance or that item of the module"
        )
    };
    const PAR: &str = "    parameter real g = 2.0;\n";
    const ARR: &str = "    parameter real arr[0:1] = '{1.0, 2.0};\n";
    const FN: &str = "    analog function real fn;\n        input x;\n        real x;\n        fn = 3.0 * x;\n    \
                      endfunction\n";
    const Z: &str =
        "    real z[0:1];\n    analog begin\n        z[0] = 1.0;\n        z[1] = 2.0;\n    end\n";
    // a named block `name` with the declaration `decl` and the statements `stmts`
    let block = |name: &str, decl: &str, stmts: &str| {
        format!("    analog begin : {name}\n{}\n    end", indent(&[decl, stmts], "        "))
    };
    let lb = |decl: &str, stmts: &str| block("lb", decl, stmts);
    // an analog function `f` of `x` and of `args`, with the declarations `decls`, and the
    // contribution that calls it with `call`
    let f = |args: &str, decls: &str, stmts: &str, call: &str| {
        format!(
            "    analog function real f;\n        input x{args};\n        real x;\n{}\n        begin\n{}\n        \
             end\n    endfunction\n    analog I(a, b) <+ f({call});",
            indent(&[decls], "        "),
            indent(&[stmts], "            ")
        )
    };
    let leaf_of = |items: &str| module("leaf", "a, b", items);
    let plain = leaf_of(&format!("{PAR}    analog I(a, b) <+ g * V(a, b);"));
    let plain_arr =
        leaf_of(&format!("{ARR}    analog I(a, b) <+ (arr[0] + 10.0 * arr[1]) * V(a, b);"));
    let mid_of = |items: &str| module("mid", "a, b", items);
    // the leaf of the first case: 2 S of `g` and 700 S of the variable of its block
    let scalar = "x1__g = 7.0;\nI(a, b) <+ (g + 100.0 * x1__g) * V(a, b);";
    let first = leaf_of(&format!("{PAR}{}", lb("real x1__g;", scalar)));
    let element = "\\x1__arr[0]  = 7.0;\nI(a, b) <+ (arr[0] + 10.0 * arr[1] + 100.0 * \\x1__arr[0] ) * V(a, b);";
    let first_element = leaf_of(&format!("{ARR}{}", lb("real \\x1__arr[0] ;", element)));
    let x1 = "    leaf x1(a, b);";
    let mid_x1 = "    mid x1(a, b);";
    let g = |other: &str| both("parameter 'g'", "x1", "leaf", other, "leaf", "x1__g");
    let arr0 = |other: &str| both("parameter 'arr[0]'", "x1", "leaf", other, "leaf", "x1__arr[0]");
    let arr = |other: &str| both("array parameter 'arr'", "x1", "leaf", other, "leaf", "x1__arr");
    // (the case, the modules in front of `top`, the items of `top`: the first line is the
    // instantiation that is refused, the message, the column of the instance)
    let refused: Vec<(&str, String, &str, String, usize)> = vec![
        // a parameter of the leaf, and what its block declares
        ("block_variable", first.clone(), x1, g("variable 'x1__g' of block 'lb'"), 10),
        (
            "block_parameter",
            leaf_of(&format!(
                "{PAR}{}",
                lb("parameter real x1__g = 7.0;", "I(a, b) <+ (g + 100.0 * x1__g) * V(a, b);")
            )),
            x1,
            g("parameter 'x1__g' of block 'lb'"),
            10,
        ),
        (
            "block_variable_not_read",
            leaf_of(&format!(
                "{PAR}{}\n    analog I(a, b) <+ g * V(a, b);",
                lb("real x1__g;", "I(a, b) <+ 0.0 * V(a, b);")
            )),
            x1,
            g("variable 'x1__g' of block 'lb'"),
            10,
        ),
        (
            "block_in_a_block",
            leaf_of(&format!(
                "{PAR}    analog begin : lb\n        begin : nb\n            real x1__g;\n            x1__g = \
                 7.0;\n            I(a, b) <+ (g + 100.0 * x1__g) * V(a, b);\n        end\n    end"
            )),
            x1,
            g("variable 'x1__g' of block 'nb'"),
            10,
        ),
        (
            "block_of_a_loop",
            leaf_of(&format!(
                "{PAR}    genvar i;\n    analog begin\n        for (i = 0; i < 1; i = i + 1) begin : lp\n            \
                 real x1__g;\n            x1__g = 7.0;\n            I(a, b) <+ (g + 100.0 * x1__g) * V(a, b);\n        \
                 end\n    end"
            )),
            x1,
            g("variable 'x1__g' of block 'lp'"),
            10,
        ),
        (
            "name_of_a_block_in_a_block",
            leaf_of(&format!(
                "{PAR}    analog begin : lb\n        begin : x1__g\n            I(a, b) <+ 700.0 * V(a, b);\n        \
                 end\n        I(a, b) <+ g * V(a, b);\n    end"
            )),
            x1,
            g("block 'x1__g' of block 'lb'"),
            10,
        ),
        // an element of an array parameter
        ("block_variable_element", first_element.clone(), x1, arr0("variable 'x1__arr[0]' of block 'lb'"), 10),
        (
            "block_parameter_element",
            leaf_of(&format!(
                "{ARR}{}",
                lb(
                    "parameter real \\x1__arr[0]  = 7.0;",
                    "I(a, b) <+ (arr[0] + 10.0 * arr[1] + 100.0 * \\x1__arr[0] ) * V(a, b);"
                )
            )),
            x1,
            arr0("parameter 'x1__arr[0]' of block 'lb'"),
            10,
        ),
        (
            "name_of_a_block_in_a_block_element",
            leaf_of(&format!(
                "{ARR}    analog begin : lb\n        begin : \\x1__arr[0] \n            I(a, b) <+ 700.0 * V(a, \
                 b);\n        end\n        I(a, b) <+ (arr[0] + 10.0 * arr[1]) * V(a, b);\n    end"
            )),
            x1,
            arr0("block 'x1__arr[0]' of block 'lb'"),
            10,
        ),
        (
            "element_and_a_path_above",
            first_element.clone(),
            "    leaf x1(a, b);\n    analog I(a, b) <+ 1000.0 * x1.arr[0] * V(a, b);",
            arr0("variable 'x1__arr[0]' of block 'lb'"),
            10,
        ),
        // the name of the array itself: a variable, and an array of the block
        (
            "block_variable_array",
            leaf_of(&format!(
                "{ARR}{}",
                lb(
                    "real x1__arr;",
                    "x1__arr = 7.0;\nI(a, b) <+ (arr[0] + 10.0 * arr[1] + 100.0 * x1__arr) * V(a, b);"
                )
            )),
            x1,
            arr("variable 'x1__arr' of block 'lb'"),
            10,
        ),
        (
            "block_array_array",
            leaf_of(&format!(
                "{ARR}{}",
                lb(
                    "real x1__arr[0:1];",
                    "x1__arr[0] = 7.0;\nx1__arr[1] = 8.0;\nI(a, b) <+ (arr[0] + 10.0 * arr[1] + 100.0 * x1__arr[0] + \
                     1000.0 * x1__arr[1]) * V(a, b);"
                )
            )),
            x1,
            arr("array variable 'x1__arr' of block 'lb'"),
            10,
        ),
        // the other kinds of item of the leaf
        (
            "localparam",
            leaf_of(&format!(
                "    localparam real lq = 2.0;\n{}",
                lb("real x1__lq;", "x1__lq = 7.0;\nI(a, b) <+ (lq + 100.0 * x1__lq) * V(a, b);")
            )),
            x1,
            both("parameter 'lq'", "x1", "leaf", "variable 'x1__lq' of block 'lb'", "leaf", "x1__lq"),
            10,
        ),
        (
            "local_array_element",
            leaf_of(&format!(
                "    localparam real loc[0:1] = '{{1.0, 2.0}};\n{}",
                lb(
                    "real \\x1__loc[1] ;",
                    "\\x1__loc[1]  = 7.0;\nI(a, b) <+ (loc[0] + 10.0 * loc[1] + 100.0 * \\x1__loc[1] ) * V(a, b);"
                )
            )),
            x1,
            both("parameter 'loc[1]'", "x1", "leaf", "variable 'x1__loc[1]' of block 'lb'", "leaf", "x1__loc[1]"),
            10,
        ),
        (
            "variable",
            leaf_of(&format!(
                "    real v;\n    analog v = 2.0;\n{}",
                lb("real x1__v;", "x1__v = 7.0;\nI(a, b) <+ (v + 100.0 * x1__v) * V(a, b);")
            )),
            x1,
            both("variable 'v'", "x1", "leaf", "variable 'x1__v' of block 'lb'", "leaf", "x1__v"),
            10,
        ),
        (
            "array_variable",
            leaf_of(&format!(
                "{Z}{}",
                lb("real x1__z;", "x1__z = 7.0;\nI(a, b) <+ (z[0] + 10.0 * z[1] + 100.0 * x1__z) * V(a, b);")
            )),
            x1,
            both("array variable 'z'", "x1", "leaf", "variable 'x1__z' of block 'lb'", "leaf", "x1__z"),
            10,
        ),
        (
            "array_variable_element",
            leaf_of(&format!(
                "{Z}{}",
                lb(
                    "real \\x1__z[0] ;",
                    "\\x1__z[0]  = 7.0;\nI(a, b) <+ (z[0] + 10.0 * z[1] + 100.0 * \\x1__z[0] ) * V(a, b);"
                )
            )),
            x1,
            both("variable 'z[0]'", "x1", "leaf", "variable 'x1__z[0]' of block 'lb'", "leaf", "x1__z[0]"),
            10,
        ),
        (
            "net",
            leaf_of(&format!(
                "    electrical n;\n{}",
                lb(
                    "real x1__n;",
                    "x1__n = 7.0;\nI(a, n) <+ 3.0 * V(a, n);\nI(n, b) <+ 4.0 * V(n, b);\nI(a, b) <+ 100.0 * x1__n * \
                     V(a, b);"
                )
            )),
            x1,
            both("net 'n'", "x1", "leaf", "variable 'x1__n' of block 'lb'", "leaf", "x1__n"),
            10,
        ),
        (
            "branch",
            leaf_of(&format!(
                "    branch (a, b) br;\n{}",
                lb("real x1__br;", "x1__br = 7.0;\nI(br) <+ (2.0 + 100.0 * x1__br) * V(br);")
            )),
            x1,
            both("branch 'br'", "x1", "leaf", "variable 'x1__br' of block 'lb'", "leaf", "x1__br"),
            10,
        ),
        (
            "function",
            leaf_of(&format!(
                "{FN}{}",
                lb("real x1__fn;", "x1__fn = 7.0;\nI(a, b) <+ (fn(1.0) + 100.0 * x1__fn) * V(a, b);")
            )),
            x1,
            both("function 'fn'", "x1", "leaf", "variable 'x1__fn' of block 'lb'", "leaf", "x1__fn"),
            10,
        ),
        (
            "block",
            leaf_of(&format!(
                "{}\n{}",
                block("blk", "parameter real k = 5.0;", "I(a, b) <+ 0.0 * k * V(a, b);"),
                lb("real x1__blk;", "x1__blk = 7.0;\nI(a, b) <+ (blk.k + 100.0 * x1__blk) * V(a, b);")
            )),
            x1,
            both("block 'blk'", "x1", "leaf", "variable 'x1__blk' of block 'lb'", "leaf", "x1__blk"),
            10,
        ),
        (
            "net_of_an_open_port",
            module(
                "leafo",
                "a, b, q",
                &lb(
                    "real x1__open__q;",
                    "x1__open__q = 7.0;\nI(a, b) <+ (2.0 + 100.0 * x1__open__q) * V(a, b);\nI(a, q) <+ 3.0 * V(a, q);",
                ),
            ),
            "    leafo x1(.a(a), .b(b), .q());",
            both(
                "net of the open port 'q'",
                "x1",
                "leafo",
                "variable 'x1__open__q' of block 'lb'",
                "leafo",
                "x1__open__q",
            ),
            11,
        ),
        // an analog function of the leaf: a variable, an argument, a block and what it
        // declares, an array, beside a parameter, an element and a function of the leaf
        (
            "function_variable",
            leaf_of(&format!(
                "{PAR}{}",
                f("", "real x1__g;", "x1__g = 7.0;\nf = (g + 100.0 * x1__g) * x;", "V(a, b)")
            )),
            x1,
            g("variable 'x1__g' of function 'f'"),
            10,
        ),
        (
            "function_argument",
            leaf_of(&format!(
                "{PAR}{}",
                f(", x1__g", "real x1__g;", "f = (g + 100.0 * x1__g) * x;", "V(a, b), 7.0")
            )),
            x1,
            g("argument 'x1__g' of function 'f'"),
            10,
        ),
        (
            "function_block_variable",
            leaf_of(&format!(
                "{PAR}{}",
                f(
                    "",
                    "",
                    "begin : fb\n    real x1__g;\n    x1__g = 7.0;\n    f = (g + 100.0 * x1__g) * x;\nend",
                    "V(a, b)"
                )
            )),
            x1,
            g("variable 'x1__g' of block 'fb'"),
            10,
        ),
        (
            "function_block_name",
            leaf_of(&format!(
                "{PAR}{}",
                f("", "", "begin : x1__g\n    f = (g + 700.0) * x;\nend", "V(a, b)")
            )),
            x1,
            g("block 'x1__g' of function 'f'"),
            10,
        ),
        (
            "function_variable_element",
            leaf_of(&format!(
                "{ARR}{}",
                f(
                    "",
                    "real \\x1__arr[1] ;",
                    "\\x1__arr[1]  = 7.0;\nf = (arr[0] + 10.0 * arr[1] + 100.0 * \\x1__arr[1] ) * x;",
                    "V(a, b)"
                )
            )),
            x1,
            both(
                "parameter 'arr[1]'",
                "x1",
                "leaf",
                "variable 'x1__arr[1]' of function 'f'",
                "leaf",
                "x1__arr[1]",
            ),
            10,
        ),
        (
            "function_argument_element",
            leaf_of(&format!(
                "{ARR}{}",
                f(
                    ", \\x1__arr[0] ",
                    "real \\x1__arr[0] ;",
                    "f = (arr[0] + 10.0 * arr[1] + 100.0 * \\x1__arr[0] ) * x;",
                    "V(a, b), 7.0"
                )
            )),
            x1,
            arr0("argument 'x1__arr[0]' of function 'f'"),
            10,
        ),
        (
            "function_array",
            leaf_of(&format!(
                "{ARR}{}",
                f(
                    "",
                    "real x1__arr[0:1];",
                    "x1__arr[0] = 7.0;\nx1__arr[1] = 8.0;\nf = (arr[0] + 10.0 * arr[1] + 100.0 * x1__arr[0] + 1000.0 * \
                     x1__arr[1]) * x;",
                    "V(a, b)"
                )
            )),
            x1,
            arr("array variable 'x1__arr' of function 'f'"),
            10,
        ),
        (
            "function_variable_function",
            leaf_of(&format!(
                "{FN}{}",
                f("", "real x1__fn;", "x1__fn = 7.0;\nf = (fn(1.0) + 100.0 * x1__fn) * x;", "V(a, b)")
            )),
            x1,
            both("function 'fn'", "x1", "leaf", "variable 'x1__fn' of function 'f'", "leaf", "x1__fn"),
            10,
        ),
        // two instances, an array of instances, two and three levels
        ("two_instances", first.clone(), "    leaf x1(a, b);\n    leaf x2(a, b);", g("variable 'x1__g' of block 'lb'"), 10),
        (
            "array_of_instances",
            leaf_of(&format!(
                "{PAR}{}",
                lb("real x_0__g;", "x_0__g = 7.0;\nI(a, b) <+ (g + 100.0 * x_0__g) * V(a, b);")
            )),
            "    leaf x[0:1](a, b);",
            both("parameter 'g'", "x[0]", "leaf", "variable 'x_0__g' of block 'lb'", "leaf", "x_0__g"),
            10,
        ),
        (
            "two_levels",
            format!(
                "{}{}",
                leaf_of(&format!(
                    "{PAR}{}",
                    lb("real x1__y__g;", "x1__y__g = 7.0;\nI(a, b) <+ (g + 100.0 * x1__y__g) * V(a, b);")
                )),
                mid_of("    leaf y(a, b);")
            ),
            mid_x1,
            both("parameter 'g'", "x1.y", "leaf", "variable 'x1__y__g' of block 'lb'", "leaf", "x1__y__g"),
            9,
        ),
        (
            "three_levels",
            format!(
                "{}{}{}",
                leaf_of(&format!(
                    "{PAR}{}",
                    lb(
                        "real x1__y__z__g;",
                        "x1__y__z__g = 7.0;\nI(a, b) <+ (g + 100.0 * x1__y__z__g) * V(a, b);"
                    )
                )),
                module("low", "a, b", "    leaf z(a, b);"),
                mid_of("    low y(a, b);")
            ),
            mid_x1,
            both(
                "parameter 'g'",
                "x1.y.z",
                "leaf",
                "variable 'x1__y__z__g' of block 'lb'",
                "leaf",
                "x1__y__z__g",
            ),
            9,
        ),
        // the module between two levels: a name of its block that is the name which an
        // item of ITS instance gets in `top`, read by a path in that block, and not read
        (
            "module_between",
            format!(
                "{plain}{}",
                mid_of(&format!(
                    "    leaf y(a, b);\n{}",
                    block(
                        "mb",
                        "real x1__y__g;",
                        "x1__y__g = 7.0;\nI(a, b) <+ (1000.0 * y.g + 100.0 * x1__y__g) * V(a, b);"
                    )
                ))
            ),
            mid_x1,
            both("parameter 'g'", "x1.y", "leaf", "variable 'x1__y__g' of block 'mb'", "mid", "x1__y__g"),
            9,
        ),
        (
            "module_between_not_read",
            format!(
                "{plain}{}",
                mid_of(&format!(
                    "    leaf y(a, b);\n{}",
                    block("mb", "real x1__y__g;", "x1__y__g = 7.0;\nI(a, b) <+ 100.0 * x1__y__g * V(a, b);")
                ))
            ),
            mid_x1,
            both("parameter 'g'", "x1.y", "leaf", "variable 'x1__y__g' of block 'mb'", "mid", "x1__y__g"),
            9,
        ),
        (
            "module_between_element",
            format!(
                "{plain_arr}{}",
                mid_of(&format!(
                    "    leaf y(a, b);\n{}",
                    block(
                        "mb",
                        "real \\x1__y__arr[0] ;",
                        "\\x1__y__arr[0]  = 7.0;\nI(a, b) <+ (1000.0 * y.arr[0] + 100.0 * \\x1__y__arr[0] ) * V(a, b);"
                    )
                ))
            ),
            mid_x1,
            both(
                "parameter 'arr[0]'",
                "x1.y",
                "leaf",
                "variable 'x1__y__arr[0]' of block 'mb'",
                "mid",
                "x1__y__arr[0]",
            ),
            9,
        ),
        (
            "module_between_net_of_an_open_port",
            format!(
                "{}{}",
                module(
                    "leafo",
                    "a, b, q",
                    "    analog begin\n        I(a, b) <+ 2.0 * V(a, b);\n        I(a, q) <+ 3.0 * V(a, q);\n    end"
                ),
                mid_of(&format!(
                    "    leafo y(.a(a), .b(b), .q());\n{}",
                    block(
                        "mb",
                        "real x1__y__open__q;",
                        "x1__y__open__q = 7.0;\nI(a, b) <+ 100.0 * x1__y__open__q * V(a, b);"
                    )
                ))
            ),
            mid_x1,
            both(
                "net of the open port 'q'",
                "x1.y",
                "leafo",
                "variable 'x1__y__open__q' of block 'mb'",
                "mid",
                "x1__y__open__q",
            ),
            9,
        ),
        // the other way round: an array of the block, and a name of the leaf that is
        // spelled like an element of it
        (
            "mirror",
            module(
                "esc",
                "a, b",
                &format!(
                    "    parameter real \\q[0]  = 3.0;\n{}",
                    lb(
                        "real x1__q[0:1];",
                        "x1__q[0] = 1.0;\nx1__q[1] = 2.0;\nI(a, b) <+ (\\q[0]  + x1__q[1]) * V(a, b);"
                    )
                ),
            ),
            "    esc x1(a, b);",
            both("parameter 'q[0]'", "x1", "esc", "variable 'x1__q[0]' of block 'lb'", "esc", "x1__q[0]"),
            9,
        ),
    ];
    let mut found = Found::default();
    for (mode, (way, ..)) in MODES.iter().enumerate() {
        for (name, modules, items, message, column) in &refused {
            found.checks += 1;
            let src =
                format!("`include \"disciplines.vams\"\n{modules}{}", module("top", "a, b", items));
            let how = Refused::At(message, line_of(&src, items), *column);
            if let Some(what) = not_refused(&format!("inner_names_{name}"), &src, mode, how)? {
                found.wrong.push(format!("{name}{way}: {what}"));
            }
        }
    }

    // A path into an instance inside an analog function is refused in the file as it is
    // written, in the module above and in the module between, also with a variable of the
    // function that has the flat name: the names of a function are held against the items
    // of an instance of its module nowhere.
    let above = "f = (100.0 * x1__g + 1000.0 * x1.g) * x;";
    let between = "f = (100.0 * x1__y__g + 1000.0 * y.g) * x;";
    let paths = [
        (
            "path_in_a_function_of_the_module_above",
            plain.clone(),
            format!(
                "    leaf x1(a, b);\n{}",
                f("", "real x1__g;", &format!("x1__g = 7.0;\n{above}"), "V(a, b)")
            ),
            ("'x1' was not found in the current scope", above, 43),
        ),
        (
            "path_in_a_function_of_the_module_between",
            format!(
                "{plain}{}",
                mid_of(&format!(
                    "    leaf y(a, b);\n{}",
                    f("", "real x1__y__g;", &format!("x1__y__g = 7.0;\n{between}"), "V(a, b)")
                ))
            ),
            mid_x1.to_owned(),
            ("'y' was not found in the current scope", between, 46),
        ),
    ];
    for (mode, (way, ..)) in MODES.iter().enumerate() {
        for (name, modules, items, (piece, at, column)) in &paths {
            found.checks += 1;
            let src =
                format!("`include \"disciplines.vams\"\n{modules}{}", module("top", "a, b", items));
            let place = (line_of(&src, &format!("            {at}")), *column);
            let how = Refused::Said(piece, Some(place));
            if let Some(what) = not_refused(&format!("inner_names_{name}"), &src, mode, how)? {
                found.wrong.push(format!("{name}{way}: {what}"));
            }
        }
    }

    // What stays, with the value that the text says
    let other = module(
        "other",
        "a, b",
        &block("ob", "real x1__g;", "x1__g = 7.0;\nI(a, b) <+ 100.0 * x1__g * V(a, b);"),
    );
    let stays: Vec<(&str, String, String, f64)> = vec![
        // 2 S and 700 S
        ("another_instance_name", first.clone(), "    leaf x2(a, b);".to_owned(), 702.0),
        // 2 S of x1, 700 S of the block of x2
        (
            "block_of_an_instance_beside",
            format!("{plain}{other}"),
            "    leaf x1(a, b);\n    other x2(a, b);".to_owned(),
            702.0,
        ),
        // 2 S of x1.y, 2000 S and 700 S of the block of x1, 2 S of x2
        (
            "name_of_the_level_above_in_the_module_between",
            format!(
                "{plain}{}",
                mid_of(&format!(
                    "    leaf y(a, b);\n{}",
                    block(
                        "mb",
                        "real x2__g;",
                        "x2__g = 7.0;\nI(a, b) <+ (1000.0 * y.g + 100.0 * x2__g) * V(a, b);"
                    )
                ))
            ),
            "    mid x1(a, b);\n    leaf x2(a, b);".to_owned(),
            2704.0,
        ),
        // 2 S and 700 S of x1.y, 30 S of x1
        (
            "name_of_the_module_between_in_the_leaf",
            format!(
                "{}{}",
                leaf_of(&format!(
                    "{PAR}{}",
                    lb("real x1__h;", "x1__h = 7.0;\nI(a, b) <+ (g + 100.0 * x1__h) * V(a, b);")
                )),
                mid_of("    parameter real h = 3.0;\n    leaf y(a, b);\n    analog I(a, b) <+ 10.0 * h * V(a, b);")
            ),
            mid_x1.to_owned(),
            732.0,
        ),
        // what a function does not see: 700 S of the function, 2 S and 21 S of the module
        (
            "function_variable_beside_a_variable",
            leaf_of(&format!(
                "    real v;\n    analog v = 2.0;\n{}\n    analog I(a, b) <+ v * V(a, b);",
                f("", "real x1__v;", "x1__v = 7.0;\nf = 100.0 * x1__v * x;", "V(a, b)")
            )),
            x1.to_owned(),
            702.0,
        ),
        (
            "function_variable_beside_an_element_of_an_array_variable",
            leaf_of(&format!(
                "{Z}{}\n    analog I(a, b) <+ (z[0] + 10.0 * z[1]) * V(a, b);",
                f("", "real \\x1__z[0] ;", "\\x1__z[0]  = 7.0;\nf = 100.0 * \\x1__z[0]  * x;", "V(a, b)")
            )),
            x1.to_owned(),
            721.0,
        ),
        // 2 S of x1.y and 700 S of the function of x1
        (
            "function_of_the_module_between",
            format!(
                "{plain}{}",
                mid_of(&format!(
                    "    leaf y(a, b);\n{}",
                    f("", "real x1__y__g;", "x1__y__g = 7.0;\nf = 100.0 * x1__y__g * x;", "V(a, b)")
                ))
            ),
            mid_x1.to_owned(),
            702.0,
        ),
        // no element: 21 S and 700 S
        (
            "index_outside_of_the_range",
            leaf_of(&format!(
                "{ARR}{}",
                lb(
                    "real \\x1__arr[2] ;",
                    "\\x1__arr[2]  = 7.0;\nI(a, b) <+ (arr[0] + 10.0 * arr[1] + 100.0 * \\x1__arr[2] ) * V(a, b);"
                )
            )),
            x1.to_owned(),
            721.0,
        ),
        (
            "function_index_outside_of_the_range",
            leaf_of(&format!(
                "{ARR}{}",
                f(
                    "",
                    "real \\x1__arr[2] ;",
                    "\\x1__arr[2]  = 7.0;\nf = (arr[0] + 10.0 * arr[1] + 100.0 * \\x1__arr[2] ) * x;",
                    "V(a, b)"
                )
            )),
            x1.to_owned(),
            721.0,
        ),
        // a name that the leaf has itself: its parameter `x1__g` is 5 (50 S), `g` is 2 S and
        // the variable of the block 700 S
        (
            "name_of_the_leaf_itself",
            leaf_of(&format!(
                "    parameter real x1__g = 5.0;\n{PAR}{}\n    analog I(a, b) <+ 10.0 * x1__g * V(a, b);",
                lb("real x1__g;", scalar)
            )),
            x1.to_owned(),
            752.0,
        ),
        (
            "function_name_of_the_leaf_itself",
            leaf_of(&format!(
                "    parameter real x1__g = 5.0;\n{PAR}{}\n    analog I(a, b) <+ 10.0 * x1__g * V(a, b);",
                f("", "real x1__g;", "x1__g = 7.0;\nf = (g + 100.0 * x1__g) * x;", "V(a, b)")
            )),
            x1.to_owned(),
            752.0,
        ),
    ];
    for (mode, (way, ..)) in MODES.iter().enumerate() {
        for (name, modules, items, g) in &stays {
            found.checks += 1;
            let src =
                format!("`include \"disciplines.vams\"\n{modules}{}", module("top", "a, b", items));
            match conductance(&format!("inner_names_stays_{name}"), &src, mode)? {
                Ok(got) if (got - g).abs() <= 1e-9 * g => (),
                Ok(got) => found.wrong.push(format!("{name}{way}: {got} S, expected {g} S")),
                Err(text) => found.wrong.push(format!("{name}{way}: {text}")),
            }
        }
    }
    found.conclude()
}

/// An error at text with a name that is spelled like an element of an array is held back
/// beside the error of that name (the name is the element or the item wherever it is
/// written): in the module that has the name, and nowhere else. A line of ANOTHER module of
/// the file that is wrong is reported beside the error of the name. A line of the same
/// module that is wrong by itself and is written with the name (`arr[0] = 5.0;` with a
/// parameter array) stays held back, and is reported once the name is another one.
pub fn held_back() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }
    let file = |modules: &[String]| format!("`include \"disciplines.vams\"\n{}", modules.concat());
    let said =
        "the name 'arr[0]' of block 'blk' is spelled like an element of the array 'arr', which is \
                declared in module";
    let same_scope =
        "the name 'arr[0]' is spelled like an element of the array 'arr', which is declared in \
                      the same scope";
    let wrong_line = "invalid destination for assignment";
    const ARR: &str = "    parameter real arr[0:1] = '{1.0, 2.0};\n";
    // a module with the array and a block that declares `name`: 21 S and 700 S
    let named = |module_name: &str, name: &str, more: &str| {
        module(
            module_name,
            "a, b",
            &format!(
                "{ARR}    real w;\n    analog begin\n        begin : blk\n            real {name};\n            {name} \
                 = 7.0;\n            w = 100.0 * {name};\n        end\n{more}        I(a, b) <+ (arr[0] + 10.0 * \
                 arr[1] + w) * V(a, b);\n    end"
            ),
        )
    };
    // a module that assigns an element of its parameter array
    let assigns = |module_name: &str| {
        module(
            module_name,
            "a, b",
            &format!(
                "{ARR}    analog begin\n        arr[0] = 5.0;\n        I(a, b) <+ (arr[0] + 10.0 * arr[1]) * V(a, \
                 b);\n    end"
            ),
        )
    };
    let assignment = "        arr[0] = 5.0;";
    let mut cases: Vec<Wrong> = Vec::new();

    // the wrong line in another module, behind the module with the name and in front of it
    let src = file(&[named("m1", "\\arr[0] ", ""), assigns("top")]);
    let errors = vec![
        (format!("{said} 'm1'"), line_of(&src, "            real \\arr[0] ;"), 18),
        (wrong_line.to_owned(), line_of(&src, assignment), 9),
    ];
    cases.push(("another_module_behind".to_owned(), src, errors));
    let src = file(&[assigns("m0"), named("top", "\\arr[0] ", "")]);
    let errors = vec![
        (wrong_line.to_owned(), line_of(&src, assignment), 9),
        (format!("{said} 'top'"), line_of(&src, "            real \\arr[0] ;"), 18),
    ];
    cases.push(("another_module_in_front".to_owned(), src, errors));
    // the name and the array in one scope of a module, the wrong line in another module
    let src = file(&[
        module(
            "m1",
            "a, b",
            &format!("{ARR}    real \\arr[0] ;\n    analog I(a, b) <+ (arr[0] + 10.0 * arr[1]) * V(a, b);"),
        ),
        assigns("top"),
    ]);
    let errors = vec![
        (same_scope.to_owned(), line_of(&src, "    real \\arr[0] ;"), 10),
        (wrong_line.to_owned(), line_of(&src, assignment), 9),
    ];
    cases.push(("another_module_same_scope".to_owned(), src, errors));

    // the wrong line in the module that has the name: held back
    let src = file(&[named("top", "\\arr[0] ", "        arr[0] = 5.0;\n")]);
    let errors = vec![(format!("{said} 'top'"), line_of(&src, "            real \\arr[0] ;"), 18)];
    cases.push(("same_module".to_owned(), src, errors));
    // and reported once the name is another one
    let src = file(&[named("top", "renamed", "        arr[0] = 5.0;\n")]);
    let errors = vec![(wrong_line.to_owned(), line_of(&src, assignment), 9)];
    cases.push(("same_module_renamed".to_owned(), src, errors));

    let mut found = Found::default();
    check_errors("held_back", &cases, &mut found)?;
    found.conclude()
}
