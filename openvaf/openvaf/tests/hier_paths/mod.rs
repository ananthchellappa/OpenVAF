//! Paths from a module into its instances and through its named blocks (Verilog-AMS 2023,
//! 6.7).
//!
//! "Any named object can be referenced uniquely in its full form by concatenating the names
//! of the module instance or named blocks that contain it. The period character (.) is used
//! to separate names in the hierarchy." "The complete path name to any object starts at a
//! top-level module. This path name can be used from any level in the description. The first
//! name in a path name can also be the top of a hierarchy which starts at the level where the
//! path is being used." (6.7)
//!
//! "Potential and flow access for named and unnamed branches (including port branches) can
//! be done hierarchically." "Access of parameters can be done hierarchically. However,
//! parameter declaration statements shall not make out-of-module references (e.g., for
//! setting default values)." "Analog user-defined functions can be accessed hierarchically."
//! "It shall be an error to access analog variables hierarchically." "Potential and flow
//! contributions to named and unnamed branches can be done hierarchically." "It shall be an
//! error to assign to an analog variable using hierarchical notation." (6.7.1)
//!
//! Before, every path into an instance was refused ("expected a scope but found instance
//! 'x1'"). A path of three names through named blocks (`outer.inner.w`) was refused as well
//! ("'w' was not found in 'inner'"), a path that starts with the name of its own module was
//! refused in an instance of that module, and a path into another module of the file that
//! is no instance was compiled: its net read 0 V, its parameter ended the compiler.
//!
//! [`twins`] compares a module that has paths into its instances with the same module
//! written by hand without instances: the same nodes, residuals and Jacobian. [`blocks`] has
//! the paths through named blocks, [`refused`] what is an error, and [`generated`] makes
//! files of modules with instances of each other and paths into them at every depth.
//!
//! "hierarchical_identifier ::= [ $root . ] { identifier [ [ constant_expression ] ] . }
//! identifier" (Syntax 6-9), "Hierarchical names consist of instance names separated by
//! periods, where an instance name can be an array element." (6.7), with the example
//! `adder1[5].sum`. Before, the period behind the index was a syntax error. [`arrays`],
//! [`refused_arrays`] and [`generated_arrays`] are the same tests with arrays of instances
//! and paths into their elements (`x[0].mid`).
//!
//! An element of a vector branch of an instance (`x1.br[1]`, 3.12): [`vector_branches`] and
//! [`vector_branches_refused`].

use std::collections::HashMap;

use camino::Utf8PathBuf;
use mini_harness::Result;

use crate::load::{osdi_str, EvalFlags, OsdiDescriptor};
use crate::networks::Rng;
use crate::outcome;

const MODULES: &str = r#"`include "disciplines.vams"
module leaf(p, n);
    inout p, n;
    electrical p, n, mid;
    electrical [0:1] w;
    parameter real g = 1.0;
    localparam real h = 3.0 * g;
    aliasparam ga = g;
    real v;
    branch (p, mid) br;
    branch (mid, w[0]) vb;
    analog function real f;
        input x;
        real x;
        f = 2.0 * x * x;
    endfunction
    analog begin : blk
        parameter real k = 3.0;
        real loc;
        loc = g * V(br);
        v = loc;
        I(br) <+ loc;
        V(vb) <+ 0.5 * I(vb);
        I(w[0], w[1]) <+ k * V(w[0], w[1]) + ddt(1n * V(w[0], w[1]));
        I(w[1], n) <+ h * V(w[1], n);
    end
endmodule
module busm(p, n, d);
    inout p, n;
    inout [0:1] d;
    electrical p, n;
    electrical [0:1] d;
    analog begin
        I(p, d[0]) <+ 2.0 * V(p, d[0]);
        I(d[0], d[1]) <+ 3.0 * V(d[0], d[1]);
        I(d[1], n) <+ 4.0 * V(d[1], n);
    end
endmodule
module midm(p, n);
    inout p, n;
    electrical p, n, mid;
    parameter real q = 7.0;
    leaf #(.g(4.0)) y(p, mid);
    analog begin
        I(mid, n) <+ q * V(mid, n);
        I(p, n) <+ y.g * V(y.mid, n) + y.f(V(y.w[1], n));
    end
endmodule
module selfm(p, n);
    inout p, n;
    electrical p, n, mid;
    parameter real g = 1.0;
    analog function real f;
        input x;
        real x;
        f = selfm.g * x;
    endfunction
    analog begin : blk
        parameter real k = 3.0;
        real g;
        g = 0.25;
        I(p, mid) <+ selfm.g * V(selfm.p, selfm.mid) + g * V(p, mid);
        I(mid, n) <+ selfm.blk.k * V(mid, n) + selfm.f(V(mid, n));
        I(p, n) <+ ($param_given(selfm.g) ? 5.0 : 7.0) * V(p, n);
        if ($port_connected(selfm.n))
            I(p, n) <+ 11.0 * V(p, n);
    end
endmodule
module esc(p, n);
    inout p, n;
    electrical p, n, \m-id ;
    parameter real \g.1 = 2.0;
    analog begin
        I(p, \m-id ) <+ \g.1 * V(p, \m-id );
        I(\m-id , n) <+ 3.0 * V(\m-id , n);
    end
endmodule
"#;

/// What an instance `x` of `leaf` between `p` and `n` is in the module that has it
fn leaf_twin(x: &str, p: &str, n: &str, g: &str) -> String {
    format!(
        r#"electrical {x}__mid;
electrical [0:1] {x}__w;
parameter real {x}__g = {g};
localparam real {x}__h = 3.0 * {x}__g;
aliasparam {x}__ga = {x}__g;
real {x}__v;
branch ({p}, {x}__mid) {x}__br;
branch ({x}__mid, {x}__w[0]) {x}__vb;
analog function real {x}__f;
    input x;
    real x;
    {x}__f = 2.0 * x * x;
endfunction
analog begin : {x}__blk
    parameter real k = 3.0;
    real loc;
    loc = {x}__g * V({x}__br);
    {x}__v = loc;
    I({x}__br) <+ loc;
    V({x}__vb) <+ 0.5 * I({x}__vb);
    I({x}__w[0], {x}__w[1]) <+ k * V({x}__w[0], {x}__w[1]) + ddt(1n * V({x}__w[0], {x}__w[1]));
    I({x}__w[1], {n}) <+ {x}__h * V({x}__w[1], {n});
end
"#
    )
}

/// The same for an instance of `midm`
fn midm_twin(x: &str, p: &str, n: &str, q: &str) -> String {
    let y = format!("{x}__y");
    format!(
        "electrical {x}__mid;\nparameter real {x}__q = {q};\n{}analog begin\n    I({x}__mid, {n}) \
         <+ {x}__q * V({x}__mid, {n});\n    I({p}, {n}) <+ {y}__g * V({y}__mid, {n}) + \
         {y}__f(V({y}__w[1], {n}));\nend\n",
        leaf_twin(&y, p, &format!("{x}__mid"), "4.0")
    )
}

/// The same for an instance of `selfm`, whose instantiation assigns `g` a value or not, and
/// connects the port `n` or not
fn selfm_twin(x: &str, p: &str, n: &str, g: &str, given: bool, connected: bool) -> String {
    let connected = if connected { 11.0 } else { 0.0 };
    // a parameter that the instantiation does not assign is one of the module that has
    // the instance: a simulator can assign it
    let given =
        if given { "5.0".to_owned() } else { format!("($param_given({x}__g) ? 5.0 : 7.0)") };
    format!(
        "electrical {x}__mid;\nparameter real {x}__g = {g};\nanalog begin : {x}__blk\n    \
         parameter real k = 3.0;\n    real own;\n    own = 0.25;\n    I({p}, {x}__mid) <+ {x}__g * \
         V({p}, {x}__mid) + own * V({p}, {x}__mid);\n    I({x}__mid, {n}) <+ k * V({x}__mid, \
         {n}) + {x}__g * V({x}__mid, {n});\n    I({p}, {n}) <+ {given} * V({p}, {n}) + {connected:?} * \
         V({p}, {n});\nend\n"
    )
}

/// The file of a case: the modules, `top(a, b, c)` with `top` and `twin(a, b, c)` with `twin`
fn src(top: &str, twin: &str) -> String {
    let module = |name: &str, items: &str| {
        format!(
            "module {name}(a, b, c);\n    inout a, b, c;\n    electrical a, b, c;\n{items}\n    \
             analog I(a, b) <+ 1u * V(a, b);\nendmodule\n"
        )
    };
    format!("{MODULES}{}{}", module("top", top), module("twin", twin))
}

/// The items of `top` with paths, and the items of `twin` that they are
fn cases() -> Vec<(String, String)> {
    let x1 = "leaf #(.g(2.0)) x1(a, b);\n";
    let x1_flat = leaf_twin("x1", "a", "b", "2.0");
    let x2 = "leaf #(.g(0.5)) x2(c, b);\n";
    let x2_flat = leaf_twin("x2", "c", "b", "0.5");
    // the paths of a statement as they are where `x1` and `x2` are flattened
    let flat = |stmt: &str| {
        let ports = [("x1.p", "a"), ("x1.n", "b"), ("x2.p", "c"), ("x2.n", "b")];
        let stmt = ports.iter().fold(stmt.to_owned(), |stmt, (port, net)| stmt.replace(port, net));
        stmt.replace("top.", "").replace("$root.", "").replace("x1.", "x1__").replace("x2.", "x2__")
    };
    let one = |stmt: &str| (format!("{x1}{stmt}"), format!("{x1_flat}{}", flat(stmt)));
    let two = |stmt: &str| (format!("{x1}{x2}{stmt}"), format!("{x1_flat}{x2_flat}{}", flat(stmt)));

    vec![
        // the potential of a net of an instance: between two nets, and of one
        one("analog I(a, c) <+ 3.0 * V(x1.mid, b);"),
        one("analog I(a, c) <+ 3.0 * V(x1.mid) + V(c, x1.mid);"),
        // a port of an instance is the net that it is connected to
        one("analog I(a, c) <+ 3.0 * V(x1.p, x1.n) + 2.0 * V(x1.p, x1.mid) + V(x1.n);"),
        // a bit of a bus of an instance
        one("analog I(a, c) <+ 3.0 * V(x1.w[1], b) + V(x1.w[0]) + V(x1.w[0], x1.w[1]);"),
        // the potential and the flow of a named branch of an instance
        one("analog I(a, c) <+ 3.0 * V(x1.br) + 2.0 * I(x1.br);"),
        one("analog I(a, c) <+ 3.0 * I(x1.vb) + V(x1.vb);"),
        // a parameter, a local parameter, an alias, and the parameter of a named block
        one("analog I(a, c) <+ (x1.g + 10.0 * x1.h + 100.0 * x1.ga + 1e3 * x1.blk.k) * V(a, c);"),
        // an analog function of an instance
        one("analog I(a, c) <+ x1.f(V(c)) + x1.f(x1.g) * V(a, c);"),
        // a contribution to an unnamed branch between a net of an instance and one of the
        // module, and the flow of that branch
        one("analog begin\nI(x1.mid, c) <+ 2.0 * V(x1.mid, c);\nI(a, c) <+ 0.5 * I(x1.mid, c);\nend"),
        // contributions to the named branches of an instance
        one("analog begin\nI(x1.br) <+ 3.0 * V(c);\nV(x1.vb) <+ 0.25 * V(c);\nend"),
        // a branch of the module between a net of an instance and a net of the module, and
        // one between two nets of the instance
        one("branch (x1.mid, c) hb;\nanalog I(hb) <+ 2.0 * V(hb);"),
        one("branch (x1.p, x1.w[1]) hb;\nanalog I(hb) <+ 2.0 * V(hb) + I(x1.vb);"),
        // two instances
        two("analog I(a, c) <+ x2.g * V(x1.mid, x2.mid) + x2.f(x1.h) * V(x2.w[0], x1.w[1]);"),
        // the path starts with the name of the module, and with $root
        one("analog I(a, c) <+ 3.0 * top.x1.g * V(top.x1.mid, top.b) + V(top.a, c);"),
        one("analog I(a, c) <+ 3.0 * $root.top.x1.g * V($root.top.x1.mid, b);"),
        // blanks and comments between the names of a path
        one("analog I(a, c) <+ 3.0 * V(x1 . mid, b) + x1/* the */./* gain */g * V(x1\n.\nmid);")
            .with_twin("analog I(a, c) <+ 3.0 * V(x1__mid, b) + x1__g * V(x1__mid);"),
        // in a named block of the module, in a condition and in a loop
        one("analog begin : tb\nreal t;\ninteger i;\nt = x1.g;\nif (x1.h > 1.0)\nI(a, c) <+ t * \
             V(x1.mid, c);\nfor (i = 0; i < x1.blk.k; i = i + 1)\nI(a, c) <+ V(x1.w[1], c);\nend"),
        // in an analog operator and in ddx()
        one("analog I(a, c) <+ ddt(1n * V(x1.mid, b)) + ddx(V(x1.mid, b) * V(x1.mid, b), V(x1.mid));"),
        // the path is written before the instantiation
        (
            format!("analog I(a, c) <+ x1.g * V(x1.mid, b);\n{x1}"),
            format!("analog I(a, c) <+ x1__g * V(x1__mid, b);\n{x1_flat}"),
        ),
        // in the value that an instantiation assigns to a parameter of another instance,
        // which is written before it
        (
            format!("{x1}leaf #(.g(2.0 * x1.g + x1.blk.k)) x2(c, b);"),
            format!("{x1_flat}{}", leaf_twin("x2", "c", "b", "2.0 * x1__g + 3.0")),
        ),
        // the net of a port that is left open
        (
            "leaf x3(a);\nanalog I(a, c) <+ 3.0 * V(x3.n, b) + V(x3.p, x3.mid);".to_owned(),
            format!(
                "electrical x3__open__n;\n{}analog I(a, c) <+ 3.0 * V(x3__open__n, b) + V(a, \
                 x3__mid);",
                leaf_twin("x3", "a", "x3__open__n", "1.0")
            ),
        ),
        // the bits of a bus port of an instance are the nets that they are connected to
        (
            "electrical [0:1] u;\nbusm z1(a, b, u);\nanalog I(a, c) <+ 5.0 * V(z1.d[1], c) + V(z1 . \
             d [ 0 ], top.z1.d[1]);"
                .to_owned(),
            "electrical [0:1] u;\nanalog begin\nI(a, u[0]) <+ 2.0 * V(a, u[0]);\nI(u[0], u[1]) <+ \
             3.0 * V(u[0], u[1]);\nI(u[1], b) <+ 4.0 * V(u[1], b);\nI(a, c) <+ 5.0 * V(u[1], c) + \
             V(u[0], u[1]);\nend"
                .to_owned(),
        ),
        // an instance of an instance, and a path in the module of an instance
        (
            "midm #(.q(5.0)) y1(a, c);\nanalog I(a, b) <+ y1.y.g * V(y1.y.mid, c) + y1.q * \
             V(y1.mid, b) + y1.y.blk.k * V(y1.y.vb) + y1.y.f(V(y1.y.p, y1.y.n));"
                .to_owned(),
            format!(
                "{}analog I(a, b) <+ y1__y__g * V(y1__y__mid, c) + y1__q * V(y1__mid, b) + 3.0 * \
                 V(y1__y__vb) + y1__y__f(V(a, y1__mid));",
                midm_twin("y1", "a", "c", "5.0")
            ),
        ),
        (
            "midm y1(a, c), y2(c, b);\nanalog I(a, b) <+ V(y1.y.mid, y2.y.mid) + y2.y.h * \
             V(y2.mid, y1.mid);"
                .to_owned(),
            format!(
                "{}{}analog I(a, b) <+ V(y1__y__mid, y2__y__mid) + y2__y__h * V(y2__mid, y1__mid);",
                midm_twin("y1", "a", "c", "7.0"),
                midm_twin("y2", "c", "b", "7.0")
            ),
        ),
        // a module that names itself in its paths, as an instance: the parameter of the
        // module and not the variable of that name of its block
        (
            "selfm #(.g(2.0)) s1(a, c);\nselfm s2(c, b);\nanalog I(a, b) <+ s1.g * V(s1.mid, \
             s2.mid) + s2.blk.k * V(s2.mid);"
                .to_owned(),
            format!(
                "{}{}analog I(a, b) <+ s1__g * V(s1__mid, s2__mid) + 3.0 * V(s2__mid);",
                selfm_twin("s1", "a", "c", "2.0", true, true),
                selfm_twin("s2", "c", "b", "1.0", false, true)
            ),
        ),
        // and with a port that is left open
        (
            "selfm s3(a);\nanalog I(a, b) <+ V(s3.n, b) + V(s3.mid, c);".to_owned(),
            format!(
                "electrical s3__open__n;\n{}analog I(a, b) <+ V(s3__open__n, b) + V(s3__mid, c);",
                selfm_twin("s3", "a", "s3__open__n", "1.0", false, false)
            ),
        ),
        // a bit of a bus of the module with the name of the module in front, in a module
        // without an instance
        (
            "electrical [0:1] u;\nanalog begin\nI(a, top.u[1]) <+ 2.0 * V(a, top.u[1]);\n\
             I($root.top.u[1], u[0]) <+ 3.0 * V(top.u[1], u[0]);\nI(u[0], c) <+ 4.0 * V(u[0], \
             top.c);\nend"
                .to_owned(),
            "electrical [0:1] u;\nanalog begin\nI(a, u[1]) <+ 2.0 * V(a, u[1]);\nI(u[1], u[0]) <+ \
             3.0 * V(u[1], u[0]);\nI(u[0], c) <+ 4.0 * V(u[0], c);\nend"
                .to_owned(),
        ),
        // escaped names
        (
            "esc #(.\\g.1 (4.0)) \\x.1 (a, c);\nanalog I(a, b) <+ \\x.1 .\\g.1 * V(\\x.1 .\\m-id , \
             b);"
            .to_owned(),
            "electrical \\x.1__m-id ;\nparameter real \\x.1__g.1 = 4.0;\nanalog begin\nI(a, \
             \\x.1__m-id ) <+ \\x.1__g.1 * V(a, \\x.1__m-id );\nI(\\x.1__m-id , c) <+ 3.0 * \
             V(\\x.1__m-id , c);\nI(a, b) <+ \\x.1__g.1 * V(\\x.1__m-id , b);\nend"
                .to_owned(),
        ),
    ]
}

trait WithTwin {
    fn with_twin(self, stmt: &str) -> Self;
}

impl WithTwin for (String, String) {
    /// The case with `stmt` as what its statement is in `twin`: it stands behind what the
    /// instance `x1` is
    fn with_twin(self, stmt: &str) -> Self {
        (self.0, format!("{}{stmt}", leaf_twin("x1", "a", "b", "2.0")))
    }
}

fn module(libs: &'static [OsdiDescriptor], name: &str) -> &'static OsdiDescriptor {
    libs.iter()
        .find(|desc| unsafe { osdi_str(desc.name) } == name)
        .unwrap_or_else(|| panic!("module {name} was compiled"))
}

/// What a simulator sees of a module at `points` operating points: its nodes by their
/// names, and for each point the residuals of every node and the Jacobian entry of every
/// pair of nodes (`None` where the module has none)
struct Seen {
    nodes: Vec<&'static str>,
    residuals: Vec<(f64, f64)>,
    jacobian: Vec<Option<(f64, f64)>>,
}

/// The voltage of the `k`-th node at the point `point`
fn voltage(k: usize, point: usize) -> f64 {
    let mut rng = Rng::new((1000 * point + k) as u64);
    (rng.below(2001) as f64 - 1000.0) / 800.0
}

fn seen(desc: &'static OsdiDescriptor, points: usize) -> Result<Seen> {
    let model = desc.new_model();
    model.process_params()?;
    let mut found = Seen { nodes: Vec::new(), residuals: Vec::new(), jacobian: Vec::new() };
    for point in 0..points {
        let mut instance = model.new_instance();
        let mut sim = instance.mock_simulation(&model, desc.num_terminals, 300.0)?;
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
        found.nodes = nodes;
    }
    Ok(found)
}

fn close(x: f64, y: f64) -> bool {
    (x - y).abs() <= 1e-12 * x.abs().max(y.abs()).max(1e-9)
}

/// What is different between two modules, `None` if a simulator sees the same of both
fn different(found: &Seen, expected: &Seen) -> Option<String> {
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

/// What is wrong with a file of `top` and `twin`: `None` if the two are the same
fn difference(name: &str, src: &str, compact: bool) -> Result<Option<String>> {
    let root_file = Utf8PathBuf::try_from(std::env::temp_dir())?
        .join(format!("openvaf_hier_paths_{name}_{compact}.va"));
    std::fs::write(&root_file, src)?;
    // compiled once: whether it is refused, whether it compiles, and its modules
    let built = outcome(&root_file, compact);
    if let Some(said) = built.refusal() {
        return Ok(Some(format!("refused: {}", said.lines().next().unwrap_or_default())));
    }
    if !built.compiles() {
        return Ok(Some("does not compile".to_owned()));
    }
    let libs = built.modules();
    let found = seen(module(libs, "top"), 3)?;
    let expected = seen(module(libs, "twin"), 3)?;
    Ok(different(&found, &expected))
}

/// A module with paths into its instances is the module that has the items of the
/// instances itself
pub fn twins() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    let cases = cases();
    let mut wrong = Vec::new();
    for compact in [true, false] {
        for (k, (top, twin)) in cases.iter().enumerate() {
            if let Some(what) = difference(&format!("twins_{k}"), &src(top, twin), compact)? {
                wrong.push(format!("compact={compact} {top:?}: {what}"));
            }
        }
    }
    assert!(wrong.is_empty(), "{} of {}:\n{}", wrong.len(), 2 * cases.len(), wrong.join("\n"));
    Ok(())
}

/// A module with an array of instances and paths into its elements
const ARRAY_MODULES: &str = r#"module arrm(p, n);
    inout p, n;
    electrical p, n, mid;
    parameter real q = 7.0;
    leaf #(.g(4.0)) y[0:1](p, mid);
    analog begin
        I(mid, n) <+ q * V(mid, n);
        I(p, n) <+ y[1].g * V(y[0].mid, n) + y[0].f(V(y[1].w[1], n)) + arrm.y[1].blk.k * V(arrm.y[0].br);
    end
endmodule
"#;

/// The front of the names that the items of the element `index` of the array of instances
/// `name` have where it is flattened, without the two underscores: `x_0` and `x_m1`
fn element(name: &str, index: i32) -> String {
    match index < 0 {
        true => format!("{name}_m{}", index.unsigned_abs()),
        false => format!("{name}_{index}"),
    }
}

/// What an instance `x` of `arrm` between `p` and `n` is in the module that has it
fn arrm_twin(x: &str, p: &str, n: &str, q: &str) -> String {
    let (y0, y1) = (format!("{x}__y_0"), format!("{x}__y_1"));
    format!(
        "electrical {x}__mid;\nparameter real {x}__q = {q};\n{}{}analog begin\n    I({x}__mid, {n}) \
         <+ {x}__q * V({x}__mid, {n});\n    I({p}, {n}) <+ {y1}__g * V({y0}__mid, {n}) + \
         {y0}__f(V({y1}__w[1], {n})) + 3.0 * V({y0}__br);\nend\n",
        leaf_twin(&y0, p, &format!("{x}__mid"), "4.0"),
        leaf_twin(&y1, p, &format!("{x}__mid"), "4.0")
    )
}

/// The file of a case with an array of instances: [`src`] with [`ARRAY_MODULES`]
fn array_src(top: &str, twin: &str) -> String {
    src(top, twin).replacen("module top(", &format!("{ARRAY_MODULES}module top("), 1)
}

/// The items of `top` with paths into the elements of arrays of instances, and the items
/// of `twin` that they are
fn array_cases() -> Vec<(String, String)> {
    // `leaf #(.g(2.0)) x[left:right](a, b);` and what its elements are
    let x = |left: i32, right: i32| format!("leaf #(.g(2.0)) x[{left}:{right}](a, b);\n");
    let x_flat = |indices: &[i32]| -> String {
        indices.iter().map(|i| leaf_twin(&element("x", *i), "a", "b", "2.0")).collect()
    };
    // the paths of a statement as they are where the elements of `x` are flattened
    let flat = |stmt: &str, indices: &[i32]| {
        let mut stmt = stmt.replace("top.", "").replace("$root.", "");
        for i in indices {
            stmt = stmt
                .replace(&format!("x[{i}].p"), "a")
                .replace(&format!("x[{i}].n"), "b")
                .replace(&format!("x[{i}]."), &format!("{}__", element("x", *i)));
        }
        stmt
    };
    let case = |left: i32, right: i32, stmt: &str| {
        let indices: Vec<i32> = (left.min(right)..=left.max(right)).collect();
        (
            format!("{}{stmt}", x(left, right)),
            format!("{}{}", x_flat(&indices), flat(stmt, &indices)),
        )
    };
    let both = x_flat(&[0, 1]);
    let busm =
        "I(a, u[0]) <+ 2.0 * V(a, u[0]);\nI(u[0], u[1]) <+ 3.0 * V(u[0], u[1]);\nI(u[1], b) \
                <+ 4.0 * V(u[1], b);\n";

    vec![
        // the potential of a net of an element: between two nets, and of one
        case(0, 1, "analog I(a, c) <+ 3.0 * V(x[0].mid, b) + V(x[1].mid) + V(c, x[1].mid);"),
        // an index below zero, a range that falls, and an array of one element
        case(-1, 0, "analog I(a, c) <+ x[-1].g * V(x[-1].mid, x[0].mid) + x[-1].f(V(x[0].w[1]));"),
        case(1, -1, "analog I(a, c) <+ 3.0 * V(x[-1].mid, x[1].mid) + x[0].h * V(x[0].w[1], b);"),
        case(3, 3, "analog I(a, c) <+ x[3].g * V(x[3].mid, b) + I(x[3].br);"),
        case(-2, -3, "analog I(a, c) <+ x[-3].g * V(x[-2].mid, b) + V(x[-3].w[0], x[-2].w[1]);"),
        // a port of an element is the net that it is connected to
        case(0, 1, "analog I(a, c) <+ 3.0 * V(x[0].p, x[1].n) + 2.0 * V(x[1].p, x[0].mid) + V(x[0].n);"),
        // a bit of a bus of an element
        case(0, 1, "analog I(a, c) <+ 3.0 * V(x[1].w[1], b) + V(x[0].w[0]) + V(x[0].w[0], x[1].w[1]);"),
        // the potential and the flow of the named branches of an element
        case(0, 1, "analog I(a, c) <+ 3.0 * V(x[0].br) + 2.0 * I(x[1].br) + I(x[1].vb) + V(x[0].vb);"),
        // a parameter, a local parameter, an alias, and the parameter of a named block
        case(
            0,
            1,
            "analog I(a, c) <+ (x[1].g + 10.0 * x[0].h + 100.0 * x[1].ga + 1e3 * x[0].blk.k) * V(a, c);",
        ),
        // an analog function of an element
        case(0, 1, "analog I(a, c) <+ x[1].f(V(c)) + x[0].f(x[1].g) * V(a, c);"),
        // a contribution to an unnamed branch between the nets of two elements, and the
        // flow of that branch
        case(
            0,
            1,
            "analog begin\nI(x[0].mid, x[1].mid) <+ 2.0 * V(x[0].mid, x[1].mid);\nI(a, c) <+ 0.5 * \
             I(x[0].mid, x[1].mid);\nend",
        ),
        // contributions to the named branches of the elements
        case(0, 1, "analog begin\nI(x[1].br) <+ 3.0 * V(c);\nV(x[0].vb) <+ 0.25 * V(c);\nend"),
        // a branch of the module between the nets of two elements
        case(0, 1, "branch (x[0].mid, x[1].w[1]) hb;\nanalog I(hb) <+ 2.0 * V(hb) + I(x[1].vb);"),
        case(0, 1, "branch (x[1].p, x[0].w[0]) hb;\nanalog I(hb) <+ 2.0 * V(hb);"),
        // the path starts with the name of the module, and with $root
        case(
            0,
            1,
            "analog I(a, c) <+ 3.0 * top.x[1].g * V(top.x[1].mid, top.b) + $root.top.x[0].g * \
             V($root.top.x[0].mid, b);",
        ),
        // in a named block of the module, in a condition and in a loop
        case(
            0,
            1,
            "analog begin : tb\nreal t;\ninteger i;\nt = x[1].g;\nif (x[0].h > 1.0)\nI(a, c) <+ t * \
             V(x[1].mid, c);\nfor (i = 0; i < x[0].blk.k; i = i + 1)\nI(a, c) <+ V(x[1].w[1], \
             c);\nend",
        ),
        // in an analog operator and in ddx()
        case(
            0,
            1,
            "analog I(a, c) <+ ddt(1n * V(x[1].mid, b)) + ddx(V(x[0].mid, b) * V(x[0].mid, b), \
             V(x[0].mid));",
        ),
        // blanks and comments around the index, a sign in front of it, and a macro as it
        (
            format!(
                "`define K 1\n{}analog I(a, c) <+ 3.0 * V(x [ 0 ] . mid, b) + x/* the */[ +1 ]/* one \
                 */./* gain */g * V(x[`K]\n.\nmid) + V(x\n[\n0\n]\n.\nw\n[\n1\n]\n, c);",
                x(0, 1)
            ),
            format!(
                "{both}analog I(a, c) <+ 3.0 * V(x_0__mid, b) + x_1__g * V(x_1__mid) + V(x_0__w[1], c);"
            ),
        ),
        // the path is written before the instantiation
        (
            format!("analog I(a, c) <+ x[1].g * V(x[0].mid, b);\n{}", x(0, 1)),
            format!("analog I(a, c) <+ x_1__g * V(x_0__mid, b);\n{both}"),
        ),
        // in the value that an instantiation assigns to a parameter of an instance that is
        // written behind the array, and of the elements of a second array
        (
            format!("{}leaf #(.g(2.0 * x[1].g + x[0].blk.k)) x2(c, b);", x(0, 1)),
            format!("{both}{}", leaf_twin("x2", "c", "b", "2.0 * x_1__g + 3.0")),
        ),
        (
            format!(
                "{}leaf #(.g(2.0 * x[1].g)) z[5:4](c, b);\nanalog I(a, c) <+ z[5].g * V(z[4].mid, \
                 x[1].mid);",
                x(0, 1)
            ),
            format!(
                "{both}{}{}analog I(a, c) <+ z_5__g * V(z_4__mid, x_1__mid);",
                leaf_twin("z_4", "c", "b", "2.0 * x_1__g"),
                leaf_twin("z_5", "c", "b", "2.0 * x_1__g")
            ),
        ),
        // two arrays and an instance in one instantiation
        (
            "leaf #(.g(2.0)) x[0:1](a, b), x2(c, b), w[2:3](c, a);\nanalog I(a, c) <+ x[1].g * \
             V(w[3].mid, x2.mid) + w[2].h * V(w[2].w[1], x[0].w[0]);"
                .to_owned(),
            format!(
                "{both}{}{}{}analog I(a, c) <+ x_1__g * V(w_3__mid, x2__mid) + w_2__h * \
                 V(w_2__w[1], x_0__w[0]);",
                leaf_twin("x2", "c", "b", "2.0"),
                leaf_twin("w_2", "c", "a", "2.0"),
                leaf_twin("w_3", "c", "a", "2.0")
            ),
        ),
        // the elements are connected to the bits of a bus: the net of a port of an element
        (
            "electrical [0:1] u;\nleaf #(.g(2.0)) x[0:1](a, u);\nanalog I(a, c) <+ 3.0 * V(x[1].n, \
             c) + V(x[0].n, x[1].mid) + V(x[0].p, top.x[1].n);"
                .to_owned(),
            format!(
                "electrical [0:1] u;\n{}{}analog I(a, c) <+ 3.0 * V(u[1], c) + V(u[0], x_1__mid) + \
                 V(a, u[1]);",
                leaf_twin("x_0", "a", "u[0]", "2.0"),
                leaf_twin("x_1", "a", "u[1]", "2.0")
            ),
        ),
        // the bits of a bus port of an element are the nets that they are connected to
        (
            "electrical [0:1] u;\nbusm z[0:1](a, b, u);\nanalog I(a, c) <+ 5.0 * V(z[1].d[1], c) + \
             V(z [ 0 ] . d [ 0 ], top.z[1].d[1]);"
                .to_owned(),
            format!(
                "electrical [0:1] u;\nanalog begin\n{busm}{busm}I(a, c) <+ 5.0 * V(u[1], c) + V(u[0], \
                 u[1]);\nend"
            ),
        ),
        // an array of instances of a module with an instance
        (
            "midm #(.q(5.0)) y[0:1](a, c);\nanalog I(a, b) <+ y[1].y.g * V(y[0].y.mid, c) + y[1].q * \
             V(y[0].mid, b) + y[0].y.blk.k * V(y[1].y.vb) + y[0].y.f(V(y[1].y.p, y[1].y.n));"
                .to_owned(),
            format!(
                "{}{}analog I(a, b) <+ y_1__y__g * V(y_0__y__mid, c) + y_1__q * V(y_0__mid, b) + 3.0 \
                 * V(y_1__y__vb) + y_0__y__f(V(a, y_1__mid));",
                midm_twin("y_0", "a", "c", "5.0"),
                midm_twin("y_1", "a", "c", "5.0")
            ),
        ),
        // an instance of a module with an array of instances, and the paths of that module
        (
            "arrm #(.q(5.0)) z1(a, c);\nanalog I(a, b) <+ z1.y[1].g * V(z1.y[0].mid, c) + z1.q * \
             V(z1.mid, b) + z1.y[0].f(V(z1.y[1].p, z1.y[1].n)) + top.z1.y[1].blk.k * \
             V($root.top.z1.y[0].w[1]);"
                .to_owned(),
            format!(
                "{}analog I(a, b) <+ z1__y_1__g * V(z1__y_0__mid, c) + z1__q * V(z1__mid, b) + \
                 z1__y_0__f(V(a, z1__mid)) + 3.0 * V(z1__y_0__w[1]);",
                arrm_twin("z1", "a", "c", "5.0")
            ),
        ),
        // an array of instances of such a module: two indices in a path
        (
            "arrm z[-1:0](a, c);\nanalog I(a, b) <+ V(z[-1].y[1].mid, z[0].y[0].mid) + z[0].y[1].h * \
             V(z[0].mid, z[-1].mid) + V(z[-1].y[0].w[0], c);"
                .to_owned(),
            format!(
                "{}{}analog I(a, b) <+ V(z_m1__y_1__mid, z_0__y_0__mid) + z_0__y_1__h * V(z_0__mid, \
                 z_m1__mid) + V(z_m1__y_0__w[0], c);",
                arrm_twin("z_m1", "a", "c", "7.0"),
                arrm_twin("z_0", "a", "c", "7.0")
            ),
        ),
        // a module that names itself in its paths, as the elements of an array
        (
            "selfm #(.g(2.0)) s[0:1](a, c);\nanalog I(a, b) <+ s[0].g * V(s[0].mid, s[1].mid) + \
             s[1].blk.k * V(s[1].mid);"
                .to_owned(),
            format!(
                "{}{}analog I(a, b) <+ s_0__g * V(s_0__mid, s_1__mid) + 3.0 * V(s_1__mid);",
                selfm_twin("s_0", "a", "c", "2.0", true, true),
                selfm_twin("s_1", "a", "c", "2.0", true, true)
            ),
        ),
        // a named block in a block has the name of the array: a path with an index leads
        // into an element, and one without into the block
        (
            format!(
                "{}analog begin : outer\nbegin : x\nparameter real k = 5.0;\nend\nI(a, c) <+ x.k * \
                 V(x[0].mid, b) + outer.x.k * V(x[1].mid, c);\nend",
                x(0, 1)
            ),
            format!("{both}analog I(a, c) <+ 5.0 * V(x_0__mid, b) + 5.0 * V(x_1__mid, c);"),
        ),
    ]
}

/// A module with paths into the elements of its arrays of instances is the module that has
/// the items of the elements itself
pub fn arrays() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    let cases = array_cases();
    let mut wrong = Vec::new();
    for compact in [true, false] {
        for (k, (top, twin)) in cases.iter().enumerate() {
            let src = array_src(top, twin);
            if let Some(what) = difference(&format!("arrays_{k}"), &src, compact)? {
                wrong.push(format!("compact={compact} {top:?}: {what}"));
            }
        }
    }
    assert!(wrong.is_empty(), "{} of {}:\n{}", wrong.len(), 2 * cases.len(), wrong.join("\n"));
    Ok(())
}

/// Three named blocks in each other, each with a parameter and a variable `w`
const BLOCKS: &str = r#"`include "disciplines.vams"
module deepm(p, n);
    inout p, n;
    electrical p, n;
    analog begin : outer
        parameter real k = 2.0;
        real w;
        w = 3.0;
        begin : inner
            parameter real k = 5.0;
            real w;
            w = 7.0;
            begin : core
                parameter real k = 11.0;
                real w;
                w = 13.0;
            end
        end
    end
    analog I(p, n) <+ (PATHS) * V(p, n);
endmodule
module top(a, b);
    inout a, b;
    electrical a, b;
    deepm x1(a, b);
    analog I(a, b) <+ (INTO) * V(a, b);
endmodule
"#;

/// Paths through named blocks, of two names and of more: the conductance of `deepm` that
/// they are, and the same paths from `top` into its instance where they lead to a
/// parameter
pub fn blocks() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    let cases: [(&str, f64, bool); 12] = [
        ("outer.w", 3.0, false),
        ("outer.k", 2.0, true),
        ("outer.inner.w", 7.0, false),
        ("outer.inner.k", 5.0, true),
        ("outer.inner.core.w", 13.0, false),
        ("outer.inner.core.k", 11.0, true),
        ("deepm.outer.w", 3.0, false),
        ("deepm.outer.inner.w", 7.0, false),
        ("deepm.outer.inner.core.k", 11.0, true),
        ("$root.deepm.outer.inner.core.w", 13.0, false),
        ("outer.k + 10.0 * outer.inner.k + 100.0 * outer.inner.core.k", 1152.0, true),
        ("outer.w + 10.0 * outer.inner.w + 100.0 * deepm.outer.inner.core.w", 1373.0, false),
    ];
    let mut wrong = Vec::new();
    for compact in [true, false] {
        for (k, &(paths, value, parameters)) in cases.iter().enumerate() {
            // the paths from `top` are those from `deepm` behind the name of the instance
            let into = if parameters {
                paths
                    .replace("$root.deepm.", "")
                    .replace("deepm.", "")
                    .replace("outer.", "x1.outer.")
            } else {
                "0.0".to_owned()
            };
            let root_file = Utf8PathBuf::try_from(std::env::temp_dir())?
                .join(format!("openvaf_hier_paths_blocks_{k}_{compact}.va"));
            std::fs::write(&root_file, BLOCKS.replace("PATHS", paths).replace("INTO", &into))?;
            let built = outcome(&root_file, compact);
            if !built.compiles() {
                wrong.push(format!("compact={compact} {paths}: does not compile"));
                continue;
            }
            let libs = built.modules();
            let expected = [
                ("deepm", "p", "n", value),
                ("top", "a", "b", value + if parameters { value } else { 0.0 }),
            ];
            for (name, hi, lo, g) in expected {
                let desc = module(libs, name);
                let model = desc.new_model();
                model.process_params()?;
                let mut instance = model.new_instance();
                let mut sim = instance.mock_simulation(&model, desc.num_terminals, 300.0)?;
                sim.set_voltage(hi, 0.75);
                sim.set_voltage(lo, 0.25);
                instance.eval(&model, &mut sim, EvalFlags::ANALYSIS_DC);
                instance.load_dae(&model, &mut sim);
                let i = sim.read_residual(hi).0;
                if !close(i, 0.5 * g) {
                    wrong.push(format!(
                        "compact={compact} {paths} in {name}: {i:e} A, expected {:e} A",
                        0.5 * g
                    ));
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{} of {}:\n{}", wrong.len(), 4 * cases.len(), wrong.join("\n"));
    Ok(())
}

/// What is no path of a module: the items of `top` of each file are refused. The messages
/// are in `test_data/ui/hier_path_errors.va`.
pub fn refused() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    let x1 = "leaf #(.g(2.0)) x1(a, b);\n";
    let cases = [
        // "It shall be an error to access analog variables hierarchically."
        format!("{x1}analog I(a, c) <+ x1.v * V(a, c);"),
        format!("{x1}analog I(a, c) <+ x1.blk.loc * V(a, c);"),
        // "It shall be an error to assign to an analog variable using hierarchical notation."
        format!("{x1}analog begin\nx1.v = 1.0;\nI(a, c) <+ V(a, c);\nend"),
        // "parameter declaration statements shall not make out-of-module references"
        format!("{x1}parameter real q = x1.g;\nanalog I(a, c) <+ q * V(a, c);"),
        format!("{x1}localparam real q = 2.0 * x1.h;\nanalog I(a, c) <+ q * V(a, c);"),
        // what the instance does not have
        format!("{x1}analog I(a, c) <+ V(x1.nothing, c);"),
        format!("{x1}analog I(a, c) <+ x1.blk.nothing * V(a, c);"),
        format!("{x1}analog I(a, c) <+ V(x1.mid.x, c);"),
        // an instance is no value
        format!("{x1}analog I(a, c) <+ x1 * V(a, c);"),
        // a module of the file that is no instance: its net, its parameter, its function
        "analog I(a, c) <+ V(leaf.mid, b);".to_owned(),
        "analog I(a, c) <+ leaf.g * V(a, c);".to_owned(),
        "analog I(a, c) <+ leaf.f(1.0) * V(a, c);".to_owned(),
        "analog I(a, c) <+ V($root.leaf.mid, b);".to_owned(),
        "branch (leaf.mid, c) hb;\nanalog I(hb) <+ V(hb);".to_owned(),
        format!("{x1}analog I(a, c) <+ V(leaf.mid, b);"),
        // a port is connected to a net of the module
        format!("{x1}leaf x2(x1.mid, c);"),
        // the hierarchy detection functions say how the module itself was instantiated
        format!("{x1}analog I(a, c) <+ ($param_given(x1.g) ? 1.0 : 2.0) * V(a, c);"),
        format!("{x1}analog I(a, c) <+ ($port_connected(x1.p) ? 1.0 : 2.0) * V(a, c);"),
        // a parameter refers to what is written before it: the value that an instantiation
        // assigns leads into an instance that is written behind it, or into its own
        format!("leaf #(.g(2.0 * x1.g)) x2(c, b);\n{x1}"),
        "leaf #(.g(2.0 * x2.h)) x2(c, b);".to_owned(),
    ];
    let mut wrong = Vec::new();
    for compact in [true, false] {
        for (k, items) in cases.iter().enumerate() {
            let root_file = Utf8PathBuf::try_from(std::env::temp_dir())?
                .join(format!("openvaf_hier_paths_refused_{k}_{compact}.va"));
            std::fs::write(&root_file, src(items, ""))?;
            let accepted = std::panic::catch_unwind(|| {
                let built = outcome(&root_file, compact);
                built.refusal().is_none() && built.compiles()
            });
            match accepted {
                Ok(false) => (),
                Ok(true) => wrong.push(format!("compact={compact} {items:?}: compiles")),
                Err(_) => wrong.push(format!("compact={compact} {items:?}: the compiler panics")),
            }
        }
    }
    assert!(wrong.is_empty(), "{} of {}:\n{}", wrong.len(), 2 * cases.len(), wrong.join("\n"));
    Ok(())
}

/// What is no path into an element of an array of instances: the items of `top` of each
/// file are refused. The messages are in `test_data/ui/hier_path_array_errors.va`.
pub fn refused_arrays() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    let x = "leaf #(.g(2.0)) x[0:1](a, b);\n";
    let x1 = "leaf #(.g(2.0)) x1(a, b);\n";
    let cases = [
        // the array has no element of that number
        format!("{x}analog I(a, c) <+ V(x[2].mid, c);"),
        format!("{x}analog I(a, c) <+ x[-1].g * V(a, c);"),
        // the array itself has no items
        format!("{x}analog I(a, c) <+ V(x.mid, c);"),
        format!("{x}analog I(a, c) <+ x.g * V(a, c);"),
        // an index that is not written as a number
        format!("{x}integer i;\nanalog begin\ni = 1;\nI(a, c) <+ V(x[i].mid, c);\nend"),
        format!("{x}parameter integer k = 1;\nanalog I(a, c) <+ V(x[k].mid, c);"),
        format!("{x}analog I(a, c) <+ V(x[1 - 1].mid, c);"),
        format!("{x}analog I(a, c) <+ V(x[(1)].mid, c);"),
        format!("{x}analog I(a, c) <+ V(x[1.0].mid, c);"),
        format!("{x}analog I(a, c) <+ V(x[\"0\"].mid, c);"),
        format!("{x}analog I(a, c) <+ V(x[0:1].mid, c);"),
        format!("{x}analog I(a, c) <+ V(x[].mid, c);"),
        // two indices
        format!("{x}analog I(a, c) <+ V(x[0][1].mid, c);"),
        // an index at what is no array of instances
        format!("{x1}analog I(a, c) <+ V(x1[0].mid, c);"),
        format!("{x1}analog I(a, c) <+ V(x1.mid[0].w, c);"),
        format!("{x1}analog I(a, c) <+ x1.blk[0].k * V(a, c);"),
        format!("{x1}analog I(a, c) <+ V(top[0].x1.mid, c);"),
        format!("{x1}analog I(a, c) <+ V($root[0].top.x1.mid, c);"),
        "analog I(a, c) <+ V(leaf[0].mid, c);".to_owned(),
        // "It shall be an error to access analog variables hierarchically."
        format!("{x}analog I(a, c) <+ x[0].v * V(a, c);"),
        format!("{x}analog begin\nx[1].v = 1.0;\nI(a, c) <+ V(a, c);\nend"),
        // "parameter declaration statements shall not make out-of-module references"
        format!("{x}parameter real q = x[0].g;\nanalog I(a, c) <+ q * V(a, c);"),
        // what the element does not have
        format!("{x}analog I(a, c) <+ V(x[0].nothing, c);"),
        format!("{x}analog I(a, c) <+ V(x[0].mid.x, c);"),
        // an element is no value and no net
        format!("{x}analog I(a, c) <+ x[0] * V(a, c);"),
        format!("{x}analog I(a, c) <+ V(x[0], c);"),
        // a port is connected to a net of the module
        format!("{x}leaf x2(x[0].mid, c);"),
        // the hierarchy detection functions say how the module itself was instantiated
        format!("{x}analog I(a, c) <+ ($param_given(x[0].g) ? 1.0 : 2.0) * V(a, c);"),
        format!("{x}analog I(a, c) <+ ($port_connected(x[1].p) ? 1.0 : 2.0) * V(a, c);"),
        // a parameter refers to what is written before it: the value that an instantiation
        // assigns leads into an element that is written behind it, or into its own array
        format!("leaf #(.g(2.0 * x[0].g)) x2(c, b);\n{x}"),
        "leaf #(.g(2.0 * x[1].h)) x[0:1](c, b);".to_owned(),
        // the items of the element 0 of `x` and those of an instance `x_0` have one name
        format!("{x}leaf x_0(c, b);\nanalog I(a, c) <+ V(x[0].mid, x_0.mid);"),
    ];
    let mut wrong = Vec::new();
    for compact in [true, false] {
        for (k, items) in cases.iter().enumerate() {
            let root_file = Utf8PathBuf::try_from(std::env::temp_dir())?
                .join(format!("openvaf_hier_paths_refused_arrays_{k}_{compact}.va"));
            std::fs::write(&root_file, array_src(items, ""))?;
            let accepted = std::panic::catch_unwind(|| {
                let built = outcome(&root_file, compact);
                built.refusal().is_none() && built.compiles()
            });
            match accepted {
                Ok(false) => (),
                Ok(true) => wrong.push(format!("compact={compact} {items:?}: compiles")),
                Err(_) => wrong.push(format!("compact={compact} {items:?}: the compiler panics")),
            }
        }
    }
    assert!(wrong.is_empty(), "{} of {}:\n{}", wrong.len(), 2 * cases.len(), wrong.join("\n"));
    Ok(())
}

/// A generated module `m<k>(p, n)`: a conductance `g` between `p` and its net `mid`, one of
/// `c` between `mid` and `n`, a function `f(x) = fc * x`, instances of the modules before
/// it, and statements with paths into them
struct Made {
    g: f64,
    c: f64,
    fc: f64,
    instances: Vec<Instance>,
    reads: Vec<Read>,
    /// Whether the statements with the paths are written in front of the instantiations
    paths_first: bool,
}

struct Instance {
    module: usize,
    name: &'static str,
    /// The nets of the ports `p` and `n`: 0 is `p`, 1 is `n`, 2 is `mid`
    nets: [usize; 2],
    /// `#(.g(factor * g))` with the `g` of the module that has the instance, the value of
    /// its own parameter without
    factor: Option<f64>,
    /// For an element of an array of instances its index, and for the first element the
    /// range `[left:right]` of the array as it is declared
    element: Option<(i32, Option<(i32, i32)>)>,
}

impl Instance {
    /// The front of the names of its items in the module that has it, without the two
    /// underscores
    fn front(&self) -> String {
        self.element.map_or(self.name.to_owned(), |(index, _)| element(self.name, index))
    }
}

/// `I(p, n) <+ coef * <param>.g * <fun>.f(V(<hi>, <lo>));`: each of the four is a path of
/// instance names from the module, empty for the module itself; `fun` is none for
/// `V(<hi>, <lo>)` itself
struct Read {
    coef: f64,
    param: Vec<usize>,
    fun: Option<Vec<usize>>,
    hi: (Vec<usize>, usize),
    lo: (Vec<usize>, usize),
    /// The path starts with the name of the module
    own_name: bool,
}

const NETS: [&str; 3] = ["p", "n", "mid"];

/// A path of up to three instances from the module `k`, as the places of the instances in
/// the modules that have them: empty one time in four, and for a module without instances
fn descent<'a>(rng: &mut Rng, all: &'a [Made], instances: &'a [Instance]) -> Vec<usize> {
    let mut path = Vec::new();
    let mut instances = instances;
    while path.len() < 3 && !instances.is_empty() && !rng.chance(4) {
        let pos = rng.below(instances.len());
        path.push(pos);
        instances = &all[instances[pos].module].instances;
    }
    path
}

/// The modules of a file: each has up to three instances of the modules before it, and no
/// more than `limit` where they are flattened. With `arrays` one instantiation in two is an
/// array of one to three instances, with a range that rises or falls and starts at -2 to 2.
fn made(rng: &mut Rng, modules: usize, limit: usize, arrays: bool) -> Vec<Made> {
    const NAMES: [&str; 6] = ["x", "y", "u", "x_0", "xy", "mid_"];
    let mut all: Vec<Made> = Vec::new();
    let mut sizes: Vec<usize> = Vec::new();
    for k in 0..modules {
        let mut instances: Vec<Instance> = Vec::new();
        let mut size = 0;
        for _ in 0..rng.below(4) {
            if k == 0 {
                break;
            }
            let module = rng.below(k);
            let name = NAMES[rng.below(NAMES.len())];
            if instances.iter().any(|inst| inst.name == name) || size + sizes[module] + 1 > limit {
                continue;
            }
            let first = rng.below(3);
            let second = (first + 1 + rng.below(2)) % 3;
            let factor = (!rng.chance(3)).then(|| rng.pick(&[0.5, 2.0, 3.0]));
            let mut elements = vec![None];
            if arrays && rng.chance(2) {
                let len = 1 + rng.below(3);
                let low = rng.below(5) as i32 - 2;
                let high = low + len as i32 - 1;
                let range = if rng.chance(2) { (low, high) } else { (high, low) };
                if size + len * (sizes[module] + 1) <= limit {
                    elements =
                        (low..=high).map(|i| Some((i, (i == low).then_some(range)))).collect();
                }
            }
            let new: Vec<Instance> = elements
                .into_iter()
                .map(|element| Instance { module, name, nets: [first, second], factor, element })
                .collect();
            // `x_0__mid` is an item of the element 0 of `x` and of an instance `x_0`
            if new.iter().any(|new| instances.iter().any(|inst| inst.front() == new.front())) {
                continue;
            }
            size += new.len() * (sizes[module] + 1);
            instances.extend(new);
        }
        let mut reads = Vec::new();
        for _ in 0..rng.below(5) {
            let net = |rng: &mut Rng| (descent(rng, &all, &instances), rng.below(3));
            reads.push(Read {
                coef: rng.pick(&[0.25, 1.5, -2.0, 4.0]),
                param: descent(rng, &all, &instances),
                fun: rng.chance(3).then(|| descent(rng, &all, &instances)),
                hi: net(rng),
                lo: net(rng),
                own_name: rng.chance(4),
            });
        }
        sizes.push(size);
        all.push(Made {
            g: rng.pick(&[0.5, 1.0, 2.0, 3.0]),
            c: rng.pick(&[0.25, 1.0, 5.0]),
            fc: rng.pick(&[0.5, 2.0, -1.5]),
            instances,
            reads,
            paths_first: rng.chance(2),
        });
    }
    all
}

/// The path as it is written in the module `k`: the names of the instances with periods,
/// and a period behind the last one
fn written(all: &[Made], k: usize, path: &[usize]) -> String {
    let mut module = k;
    let mut text = String::new();
    for &pos in path {
        let inst = &all[module].instances[pos];
        text.push_str(inst.name);
        if let Some((index, _)) = inst.element {
            text.push_str(&format!("[{index}]"));
        }
        text.push('.');
        module = inst.module;
    }
    text
}

fn text(all: &[Made]) -> String {
    let mut src = String::from("`include \"disciplines.vams\"\n");
    for (k, made) in all.iter().enumerate() {
        src.push_str(&format!(
            "module m{k}(p, n);\n    inout p, n;\n    electrical p, n, mid;\n    parameter real g = \
             {:?};\n    analog function real f;\n        input x;\n        real x;\n        f = \
             {:?} * x;\n    endfunction\n",
            made.g, made.fc
        ));
        let mut instances = String::new();
        for inst in &made.instances {
            let assignment = inst.factor.map_or(String::new(), |f| format!(" #(.g({f:?} * g))"));
            let range = match inst.element {
                None => String::new(),
                Some((_, Some((left, right)))) => format!("[{left}:{right}]"),
                // an element behind the first one of its array
                Some((_, None)) => continue,
            };
            instances.push_str(&format!(
                "    m{}{assignment} {}{range}({}, {});\n",
                inst.module, inst.name, NETS[inst.nets[0]], NETS[inst.nets[1]]
            ));
        }
        let mut reads = String::new();
        for read in &made.reads {
            let own = if read.own_name { format!("m{k}.") } else { String::new() };
            let net = |(path, net): &(Vec<usize>, usize)| {
                format!("{own}{}{}", written(all, k, path), NETS[*net])
            };
            let probe = format!("V({}, {})", net(&read.hi), net(&read.lo));
            let value = match &read.fun {
                Some(path) => format!("{own}{}f({probe})", written(all, k, path)),
                None => probe,
            };
            reads.push_str(&format!(
                "    analog I(p, n) <+ {:?} * {own}{}g * {value};\n",
                read.coef,
                written(all, k, &read.param)
            ));
        }
        if made.paths_first {
            src.push_str(&reads);
            src.push_str(&instances);
        } else {
            src.push_str(&instances);
            src.push_str(&reads);
        }
        src.push_str(&format!(
            "    analog begin\n        I(p, mid) <+ g * V(p, mid);\n        I(mid, n) <+ {:?} * \
             V(mid, n);\n    end\nendmodule\n",
            made.c
        ));
    }
    src
}

/// `g * (V(hi) - V(lo))` flows from `from` to `to`
type Term = (f64, String, String, String, String);

/// A module as an instance: the names of its nets in the module that is flattened, its
/// value of `g`, and the same of the instances that it has
struct Elaborated {
    nets: [String; 3],
    g: f64,
    fc: f64,
    instances: Vec<Elaborated>,
}

/// The module `k` with the nets `p` and `n`, `prefix` in front of the names of its items,
/// and the value `g` of its parameter: its terms go to `terms`
fn elaborate(
    all: &[Made],
    k: usize,
    p: &str,
    n: &str,
    prefix: &str,
    g: f64,
    terms: &mut Vec<Term>,
) -> Elaborated {
    let made = &all[k];
    let nets = [p.to_owned(), n.to_owned(), format!("{prefix}mid")];
    terms.push((g, nets[0].clone(), nets[2].clone(), nets[0].clone(), nets[2].clone()));
    terms.push((made.c, nets[2].clone(), nets[1].clone(), nets[2].clone(), nets[1].clone()));
    let instances: Vec<Elaborated> = made
        .instances
        .iter()
        .map(|inst| {
            let value = inst.factor.map_or(all[inst.module].g, |factor| factor * g);
            elaborate(
                all,
                inst.module,
                &nets[inst.nets[0]],
                &nets[inst.nets[1]],
                &format!("{prefix}{}__", inst.front()),
                value,
                terms,
            )
        })
        .collect();
    let this = Elaborated { nets, g, fc: made.fc, instances };
    for read in &made.reads {
        let at = |path: &[usize]| path.iter().fold(&this, |at, &pos| &at.instances[pos]);
        let net = |(path, net): &(Vec<usize>, usize)| at(path).nets[*net].clone();
        let gain =
            read.coef * at(&read.param).g * read.fun.as_ref().map_or(1.0, |path| at(path).fc);
        terms.push((
            gain,
            this.nets[0].clone(),
            this.nets[1].clone(),
            net(&read.hi),
            net(&read.lo),
        ));
    }
    this
}

/// What is wrong with the module `k` of a generated file, `None` if it has the nodes and
/// the currents of its instances and of its paths
fn check(all: &[Made], k: usize, desc: &'static OsdiDescriptor) -> Result<Option<String>> {
    let mut terms = Vec::new();
    elaborate(all, k, "p", "n", "", all[k].g, &mut terms);
    let mut expected: Vec<&str> = terms
        .iter()
        .flat_map(|(_, from, to, hi, lo)| [from.as_str(), to.as_str(), hi.as_str(), lo.as_str()])
        .collect();
    expected.sort_unstable();
    expected.dedup();

    let model = desc.new_model();
    model.process_params()?;
    let mut instance = model.new_instance();
    let mut sim = instance.mock_simulation(&model, desc.num_terminals, 300.0)?;
    let mut nodes: Vec<&str> = sim.nodes.iter().copied().filter(|node| *node != "gnd").collect();
    nodes.sort_unstable();
    if nodes != expected {
        return Ok(Some(format!("nodes {nodes:?}, expected {expected:?}")));
    }
    let voltages: HashMap<&str, f64> =
        nodes.iter().enumerate().map(|(pos, node)| (*node, voltage(pos, k))).collect();
    for node in &nodes {
        sim.set_voltage(node, voltages[node]);
    }
    instance.eval(&model, &mut sim, EvalFlags::ANALYSIS_DC);
    instance.load_dae(&model, &mut sim);
    for node in &nodes {
        // what leaves the node, and the sum of the magnitudes: the currents can cancel
        let (mut sum, mut scale) = (0.0, 0.0);
        for (g, from, to, hi, lo) in &terms {
            let i = g * (voltages[hi.as_str()] - voltages[lo.as_str()]);
            if from == node {
                sum += i;
                scale += i.abs();
            }
            if to == node {
                sum -= i;
                scale += i.abs();
            }
        }
        let i = sim.read_residual(node).0;
        if (i - sum).abs() > 1e-11 * scale.max(1e-9) {
            return Ok(Some(format!("{i:e} A leaves {node}, expected {sum:e} A")));
        }
    }
    Ok(None)
}

/// Files of modules with instances of each other and paths into them: every module of a
/// file has the nodes and the currents of its instances and of what its paths read.
/// `HIER_PATH_FILES` is the number of files.
pub fn generated() -> Result<()> {
    generated_files(false)
}

/// The same with arrays of instances and paths into their elements
pub fn generated_arrays() -> Result<()> {
    generated_files(true)
}

fn generated_files(arrays: bool) -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    let files: usize =
        std::env::var("HIER_PATH_FILES").ok().and_then(|n| n.parse().ok()).unwrap_or(40);
    let mut wrong = Vec::new();
    let (mut modules, mut paths, mut indexed) = (0, 0, 0);
    for seed in 0..files {
        let mut rng = Rng::new(if arrays { 9900 } else { 7700 } + seed as u64);
        let count = 2 + rng.below(5);
        let all = made(&mut rng, count, 40, arrays);
        let compact = seed % 2 == 0;
        let root_file = Utf8PathBuf::try_from(std::env::temp_dir())?.join(format!(
            "openvaf_hier_paths_generated_{}{seed}.va",
            if arrays { "arrays_" } else { "" }
        ));
        std::fs::write(&root_file, text(&all))?;
        let built = outcome(&root_file, compact);
        if let Some(said) = built.refusal() {
            wrong
                .push(format!("seed {seed}: refused: {}", said.lines().next().unwrap_or_default()));
            continue;
        }
        if !built.compiles() {
            wrong.push(format!("seed {seed}: does not compile"));
            continue;
        }
        let libs = built.modules();
        for k in 0..all.len() {
            modules += 1;
            paths += all[k].reads.len();
            // the statements with a path through an element of an array
            indexed += all[k]
                .reads
                .iter()
                .filter(|read| {
                    let fun = read.fun.as_ref();
                    [Some(&read.param), fun, Some(&read.hi.0), Some(&read.lo.0)]
                        .into_iter()
                        .flatten()
                        .any(|path| {
                            let mut module = k;
                            path.iter().any(|&pos| {
                                let inst = &all[module].instances[pos];
                                module = inst.module;
                                inst.element.is_some()
                            })
                        })
                })
                .count();
            if let Some(what) = check(&all, k, module(libs, &format!("m{k}")))? {
                wrong.push(format!("seed {seed} module m{k}: {what}"));
            }
        }
    }
    assert!(
        wrong.is_empty(),
        "{} of {modules} modules with {paths} statements:\n{}",
        wrong.len(),
        wrong.join("\n")
    );
    // the generator makes what it is for
    assert!(paths >= 2 * files, "{paths} statements with paths in {files} files");
    assert!(
        if arrays { indexed >= files } else { indexed == 0 },
        "{indexed} statements with a path through an element of an array in {files} files"
    );
    Ok(())
}

/// A chain of modules, each an instance `u` of the one before it, and a module with many
/// instances: a path of `depth` names, and a path into each of `width` instances
pub fn long_and_wide() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    let (depth, width) = (12, 150);
    let mut src = String::from(
        "`include \"disciplines.vams\"\nmodule c0(p, n);\n    inout p, n;\n    electrical p, n, \
         mid;\n    parameter real g = 2.0;\n    analog begin\n        I(p, mid) <+ g * V(p, \
         mid);\n        I(mid, n) <+ 3.0 * V(mid, n);\n    end\nendmodule\n",
    );
    for k in 1..=depth {
        src.push_str(&format!(
            "module c{k}(p, n);\n    inout p, n;\n    electrical p, n;\n    c{} u(p, n);\nendmodule\n",
            k - 1
        ));
    }
    let path = "u.".repeat(depth + 1);
    src.push_str(&format!(
        "module chain(p, n);\n    inout p, n;\n    electrical p, n;\n    c{depth} u(p, n);\n    \
         analog I(p, n) <+ {path}g * V({path}mid, n);\nendmodule\n"
    ));
    src.push_str("module wide(p, n);\n    inout p, n;\n    electrical p, n;\n");
    for k in 0..width {
        src.push_str(&format!("    c0 #(.g({k}.5)) x{k}(p, n);\n"));
    }
    for k in 0..width {
        src.push_str(&format!("    analog I(p, n) <+ x{k}.g * V(x{k}.mid, n);\n"));
    }
    src.push_str("endmodule\n");

    for compact in [true, false] {
        let root_file = Utf8PathBuf::try_from(std::env::temp_dir())?
            .join(format!("openvaf_hier_paths_long_and_wide_{compact}.va"));
        std::fs::write(&root_file, &src)?;
        let built = outcome(&root_file, compact);
        assert_eq!(built.refusal(), None);
        let libs = built.modules();

        // `chain`: 2 S and 3 S in series, and 2 * V(mid, n) once more
        let desc = module(libs, "chain");
        let model = desc.new_model();
        model.process_params()?;
        let mut instance = model.new_instance();
        let mut sim = instance.mock_simulation(&model, desc.num_terminals, 300.0)?;
        let mid = format!("{}mid", "u__".repeat(depth + 1));
        sim.set_voltage("p", 1.0);
        sim.set_voltage("n", 0.25);
        sim.set_voltage(&mid, 0.5);
        instance.eval(&model, &mut sim, EvalFlags::ANALYSIS_DC);
        instance.load_dae(&model, &mut sim);
        let i = sim.read_residual("p").0;
        assert!(close(i, 2.0 * 0.5 + 2.0 * 0.25), "chain, compact={compact}: {i:e} A leaves p");

        // `wide`: the conductance k + 0.5 of each instance, and (k + 0.5) * V(mid, n) of it
        let desc = module(libs, "wide");
        let model = desc.new_model();
        model.process_params()?;
        let mut instance = model.new_instance();
        let mut sim = instance.mock_simulation(&model, desc.num_terminals, 300.0)?;
        sim.set_voltage("p", 1.0);
        sim.set_voltage("n", 0.25);
        let mut expected = 0.0;
        for k in 0..width {
            let v = 0.3 + 0.001 * k as f64;
            sim.set_voltage(&format!("x{k}__mid"), v);
            expected += (k as f64 + 0.5) * (1.0 - v) + (k as f64 + 0.5) * (v - 0.25);
        }
        instance.eval(&model, &mut sim, EvalFlags::ANALYSIS_DC);
        instance.load_dae(&model, &mut sim);
        let i = sim.read_residual("p").0;
        assert!(
            close(i, expected),
            "wide, compact={compact}: {i:e} A leaves p, expected {expected:e}"
        );
    }
    Ok(())
}

/// A chain of modules, each with an array of two instances of the one before it, and a
/// module with an array of many instances: a path with `depth + 1` indices, and a path
/// into each of `width` elements, with numbers below zero and above
pub fn long_and_wide_arrays() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    let (depth, width) = (6usize, 300i32);
    let mut src = String::from(
        "`include \"disciplines.vams\"\nmodule c0(p, n);\n    inout p, n;\n    electrical p, n, \
         mid;\n    parameter real g = 2.0;\n    analog begin\n        I(p, mid) <+ g * V(p, \
         mid);\n        I(mid, n) <+ 3.0 * V(mid, n);\n    end\nendmodule\n",
    );
    for k in 1..=depth {
        src.push_str(&format!(
            "module c{k}(p, n);\n    inout p, n;\n    electrical p, n;\n    c{} u[0:1](p, \
             n);\nendmodule\n",
            k - 1
        ));
    }
    // u[1].u[0].u[1]. and so on
    let path: String = (0..=depth).map(|k| format!("u[{}].", (k + 1) % 2)).collect();
    src.push_str(&format!(
        "module chain(p, n);\n    inout p, n;\n    electrical p, n;\n    c{depth} u[0:1](p, n);\n    \
         analog I(p, n) <+ {path}g * V({path}mid, n);\nendmodule\n"
    ));
    let low = -width / 2;
    src.push_str(&format!(
        "module wide(p, n);\n    inout p, n;\n    electrical p, n;\n    c0 #(.g(0.5)) x[{}:{low}](p, \
         n);\n",
        low + width - 1
    ));
    for k in low..low + width {
        src.push_str(&format!(
            "    analog I(p, n) <+ {}.0 * x[{k}].g * V(x[{k}].mid, n);\n",
            k - low
        ));
    }
    src.push_str("endmodule\n");

    for compact in [true, false] {
        let root_file = Utf8PathBuf::try_from(std::env::temp_dir())?
            .join(format!("openvaf_hier_paths_long_and_wide_arrays_{compact}.va"));
        std::fs::write(&root_file, &src)?;
        let built = outcome(&root_file, compact);
        assert_eq!(built.refusal(), None);
        let libs = built.modules();

        // `chain`: 2 S between p and the net `mid` of each of the 2^(depth + 1) modules at
        // the end, and 2 * V(mid, n) of the one that the path leads to
        let desc = module(libs, "chain");
        let model = desc.new_model();
        model.process_params()?;
        let mut instance = model.new_instance();
        let mut sim = instance.mock_simulation(&model, desc.num_terminals, 300.0)?;
        let mids = sim.nodes.iter().filter(|node| node.ends_with("__mid")).count();
        assert_eq!(mids, 1 << (depth + 1), "chain, compact={compact}");
        let mid: String =
            (0..=depth).map(|k| format!("u_{}__", (k + 1) % 2)).collect::<String>() + "mid";
        sim.set_voltage("p", 1.0);
        sim.set_voltage("n", 0.25);
        sim.set_voltage(&mid, 0.5);
        instance.eval(&model, &mut sim, EvalFlags::ANALYSIS_DC);
        instance.load_dae(&model, &mut sim);
        let i = sim.read_residual("p").0;
        let expected = 2.0 * (mids - 1) as f64 + 2.0 * 0.5 + 2.0 * 0.25;
        assert!(
            close(i, expected),
            "chain, compact={compact}: {i:e} A leaves p, expected {expected:e}"
        );

        // `wide`: the conductance 0.5 of each element, and its number above the lowest
        // one times 0.5 * V(mid, n) of it
        let desc = module(libs, "wide");
        let model = desc.new_model();
        model.process_params()?;
        let mut instance = model.new_instance();
        let mut sim = instance.mock_simulation(&model, desc.num_terminals, 300.0)?;
        sim.set_voltage("p", 1.0);
        sim.set_voltage("n", 0.25);
        let mut expected = 0.0;
        for k in low..low + width {
            let v = 0.3 + 0.001 * (k - low) as f64;
            sim.set_voltage(&format!("{}__mid", element("x", k)), v);
            expected += 0.5 * (1.0 - v) + (k - low) as f64 * 0.5 * (v - 0.25);
        }
        instance.eval(&model, &mut sim, EvalFlags::ANALYSIS_DC);
        instance.load_dae(&model, &mut sim);
        let i = sim.read_residual("p").0;
        assert!(
            close(i, expected),
            "wide, compact={compact}: {i:e} A leaves p, expected {expected:e}"
        );
    }
    Ok(())
}

/// A module with vector branches, and a module with an instance of it, for the paths to the
/// elements of a vector branch of an instance: `br[k]` has k + 1 mS between `a[k]` and
/// `b[k]`, `bn[5]` has 4 mS between `a[0]` and `b[2]`, `bn[4]` has 5 mS between `a[1]` and
/// `b[1]`, and `bg[0]` has 6 mS from `b[0]` to the ground
const VECTOR_MODULES: &str = r#"`include "disciplines.vams"
module vleaf(a, b);
    inout [0:2] a, b;
    electrical [0:2] a, b;
    branch (a, b) br;
    branch (a[0:1], b[2:1]) bn[5:4];
    branch (b) bg;
    analog begin
        I(br[0]) <+ 1m * V(br[0]);
        I(br[1]) <+ 2m * V(br[1]);
        I(br[2]) <+ 3m * V(br[2]);
        I(bn[5]) <+ 4m * V(bn[5]);
        I(bn[4]) <+ 5m * V(bn[4]);
        I(bg[0]) <+ 6m * V(bg[0]);
    end
endmodule

module vmid(e, f);
    inout [0:2] e, f;
    electrical [0:2] e, f;
    vleaf x(f[2:0], e);
endmodule
"#;

/// What an instance of `vleaf` is, written by hand without a vector branch: its elements
/// on the nets `a` and `b` of its two bus ports, from the left of each port
fn vleaf_twin(a: [&str; 3], b: [&str; 3]) -> String {
    let element = |g: u32, hi: &str, lo: &str| format!("I({hi}, {lo}) <+ {g}m * V({hi}, {lo});\n");
    format!(
        "analog begin\n{}{}{}{}{}I({b0}) <+ 6m * V({b0});\nend\n",
        element(1, a[0], b[0]),
        element(2, a[1], b[1]),
        element(3, a[2], b[2]),
        element(4, a[0], b[2]),
        element(5, a[1], b[1]),
        b0 = b[0],
    )
}

/// What an instance `x` of `vleaf` at the buses `p` and `q` is, written by hand with its
/// vector branches on those buses: for a case that reads the flow of an element, which is
/// an unknown with the name of the element (`flow(x1__br[2])`), as the flow of a branch
/// between two nets of an instance is that is read by a path (`flow(x1__br)`)
fn vleaf_flat(x: &str) -> String {
    format!(
        "branch (p[0:2], q[0:2]) {x}__br;\nbranch (p[0:1], q[2:1]) {x}__bn[5:4];\n\
         branch (q[0:2]) {x}__bg;\nanalog begin\nI({x}__br[0]) <+ 1m * V({x}__br[0]);\n\
         I({x}__br[1]) <+ 2m * V({x}__br[1]);\nI({x}__br[2]) <+ 3m * V({x}__br[2]);\n\
         I({x}__bn[5]) <+ 4m * V({x}__bn[5]);\nI({x}__bn[4]) <+ 5m * V({x}__bn[4]);\n\
         I({x}__bg[0]) <+ 6m * V({x}__bg[0]);\nend\n"
    )
}

/// The file of a case: the modules, `top(p, q, c, d)` with `top` and `twin(p, q, c, d)` with
/// `twin`, which have the buses `p` and `q` of three nets
fn vector_src(top: &str, twin: &str) -> String {
    format!("{VECTOR_MODULES}{}{}", vector_module("top", top), vector_module("twin", twin))
}

/// The module `name(p, q, c, d)` of [`vector_src`] with `items`
fn vector_module(name: &str, items: &str) -> String {
    format!(
        "module {name}(p, q, c, d);\n    inout [0:2] p, q;\n    inout c, d;\n    \
         electrical [0:2] p, q;\n    electrical c, d;\n{items}\n    \
         analog I(c, d) <+ 1u * V(c, d);\nendmodule\n"
    )
}

/// The items of `top` with paths to elements of vector branches of its instances, and the
/// items of `twin` that they are: the elements of the instances and the statements on the
/// nets that the elements join, written by hand
fn vector_cases() -> Vec<(String, String)> {
    let (p, q) = (["p[0]", "p[1]", "p[2]"], ["q[0]", "q[1]", "q[2]"]);
    let x1 = "vleaf x1(p, q);\n";
    let x1_flat = vleaf_twin(p, q);
    let one = |stmt: &str, twin: &str| (format!("{x1}{stmt}"), format!("{x1_flat}{twin}"));
    vec![
        // the potential of an element, and its flow
        one("analog I(c, d) <+ 1m * V(x1.br[1]);", "analog I(c, d) <+ 1m * V(p[1], q[1]);"),
        (
            format!("{x1}analog I(c, d) <+ 2.0 * I(x1.br[2]);"),
            format!("{}analog I(c, d) <+ 2.0 * I(x1__br[2]);", vleaf_flat("x1")),
        ),
        // a range on the name of the branch, with parts of the buses as terminals
        one(
            "analog I(c, d) <+ 1m * V(x1.bn[5]) + 2m * V(x1.bn[4]);",
            "analog I(c, d) <+ 1m * V(p[0], q[2]) + 2m * V(p[1], q[1]);",
        ),
        // a bus alone: to the ground
        (
            format!("{x1}analog I(c, d) <+ 1m * V(x1.bg[2]) + 2.0 * I(x1.bg[0]);"),
            format!(
                "{}analog I(c, d) <+ 1m * V(x1__bg[2]) + 2.0 * I(x1__bg[0]);",
                vleaf_flat("x1")
            ),
        ),
        // "Potential and flow contributions to named and unnamed branches can be done
        // hierarchically." (6.7.1)
        one("analog I(x1.br[2]) <+ 7m * V(c, d);", "analog I(p[2], q[2]) <+ 7m * V(c, d);"),
        one(
            "analog I(x1.bn[4]) <+ 7m * V(x1.bn[4]);",
            "analog I(p[1], q[1]) <+ 7m * V(p[1], q[1]);",
        ),
        // the flow of an element with a potential contribution is an unknown with the name
        // of the element of the instance
        (
            format!("{x1}analog V(x1.bg[1]) <+ 0.5 + 1k * I(x1.bg[1]);"),
            format!(
                "{x1_flat}branch (q[0:2]) x1__bg;\nanalog V(x1__bg[1]) <+ 0.5 + 1k * I(x1__bg[1]);"
            ),
        ),
        // the index is a genvar, in a loop on it
        one(
            "genvar k;\nanalog for (k = 0; k < 3; k = k + 1) I(c, d) <+ (k + 1) * 1m * V(x1.br[k]);",
            "analog begin\nI(c, d) <+ 1 * 1m * V(p[0], q[0]);\nI(c, d) <+ 2 * 1m * V(p[1], q[1]);\n\
             I(c, d) <+ 3 * 1m * V(p[2], q[2]);\nend",
        ),
        // an expression of a genvar, in what is read and in the destination
        one(
            "genvar k;\nanalog for (k = 0; k < 2; k = k + 1) I(x1.bn[5 - k]) <+ (k + 1) * 1m * \
             V(x1.br[2 - k]);",
            "analog begin\nI(p[0], q[2]) <+ 1 * 1m * V(p[2], q[2]);\n\
             I(p[1], q[1]) <+ 2 * 1m * V(p[1], q[1]);\nend",
        ),
        // integer literals and operators
        one(
            "analog I(c, d) <+ 1m * V(x1.br[1 + 1]) + 2m * V(x1.br[(4 >> 1) - 2]);",
            "analog I(c, d) <+ 1m * V(p[2], q[2]) + 2m * V(p[0], q[0]);",
        ),
        // the path starts at the module, or at the root
        one(
            "analog I(c, d) <+ 1m * V(top.x1.br[0]) + 2m * V($root.top.x1.bn[4]);",
            "analog I(c, d) <+ 1m * V(p[0], q[0]) + 2m * V(p[1], q[1]);",
        ),
        // the bus port at a part that is written against its bus
        (
            "vleaf x1(p[2:0], q);\nanalog I(c, d) <+ 1m * V(x1.br[0]) + 2m * V(x1.bn[5]);".to_owned(),
            format!(
                "{}analog I(c, d) <+ 1m * V(p[2], q[0]) + 2m * V(p[2], q[2]);",
                vleaf_twin(["p[2]", "p[1]", "p[0]"], q)
            ),
        ),
        // the bus port at nets that are no part of one bus
        (
            "vleaf x1({c, p[0], d}, q);\nanalog I(p[1], p[2]) <+ 1m * V(x1.br[0]) + 2m * \
             V(x1.bn[4]);\nanalog I(x1.br[2]) <+ 7m * V(p[1], p[2]);"
                .to_owned(),
            format!(
                "{}analog I(p[1], p[2]) <+ 1m * V(c, q[0]) + 2m * V(p[0], q[1]);\n\
                 analog I(d, q[2]) <+ 7m * V(p[1], p[2]);",
                vleaf_twin(["c", "p[0]", "d"], q)
            ),
        ),
        // the bus port is left open: its nets are those of the instance
        (
            "vleaf x1(.b(q));\nanalog I(c, d) <+ 1m * V(x1.br[0]) + 2m * V(x1.bn[4]);".to_owned(),
            format!(
                "electrical [0:2] x1__a;\n{}analog I(c, d) <+ 1m * V(x1__a[0], q[0]) + 2m * \
                 V(x1__a[1], q[1]);",
                vleaf_twin(["x1__a[0]", "x1__a[1]", "x1__a[2]"], q)
            ),
        ),
        // two instances
        (
            format!(
                "{x1}vleaf x2(q, p);\nanalog I(c, d) <+ 1m * V(x1.br[0]) + 2m * V(x2.bn[5]);"
            ),
            format!(
                "{x1_flat}{}analog I(c, d) <+ 1m * V(p[0], q[0]) + 2m * V(q[0], p[2]);",
                vleaf_twin(q, p)
            ),
        ),
        // an element of an array of instances
        (
            "vleaf x[0:1](p, q);\nanalog I(c, d) <+ 1m * V(x[1].br[2]) + 2.0 * I(x[0].bn[5]);\n\
             analog I(x[0].br[1]) <+ 7m * V(c, d);"
                .to_owned(),
            format!(
                "{}{}analog I(c, d) <+ 1m * V(x_1__br[2]) + 2.0 * I(x_0__bn[5]);\n\
                 analog I(x_0__br[1]) <+ 7m * V(c, d);",
                vleaf_flat("x_0"),
                vleaf_flat("x_1")
            ),
        ),
        // an instance in an instance: the port `a` of `y1.x` is `q` against its range
        (
            "vmid y1(p, q);\nanalog I(c, d) <+ 1m * V(y1.x.br[0]) + 2m * V(y1.x.bn[5]);\n\
             analog I(y1.x.br[2]) <+ 7m * V(c, d);"
                .to_owned(),
            format!(
                "{}analog I(c, d) <+ 1m * V(q[2], p[0]) + 2m * V(q[2], p[2]);\n\
                 analog I(q[0], p[2]) <+ 7m * V(c, d);",
                vleaf_twin(["q[2]", "q[1]", "q[0]"], p)
            ),
        ),
    ]
}

/// An element of a vector branch of an instance, by a path from the module that has the
/// instance (`x1.br[1]`): its potential and its flow are read, and it is the destination of
/// a contribution. The index is made of integer literals, integer operators and genvars, as
/// that of a bit of a bus of an instance is. Each module is the module that is written by
/// hand without the instance and without a vector branch, with the statements on the nets
/// that the element joins. (Before, the instantiation was refused: "a vector branch is not
/// supported in an instance".)
pub fn vector_branches() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    let cases = vector_cases();
    let mut wrong = Vec::new();
    for compact in [true, false] {
        for (k, (top, twin)) in cases.iter().enumerate() {
            // the twin has no instance and no path: it compiles in a file of its own
            let alone = Utf8PathBuf::try_from(std::env::temp_dir())?
                .join(format!("openvaf_hier_paths_vector_branches_twin_{k}_{compact}.va"));
            let twin_alone = vector_module("twin", twin);
            std::fs::write(&alone, format!("`include \"disciplines.vams\"\n{twin_alone}"))?;
            let built = outcome(&alone, compact);
            if built.refusal().is_some() || !built.compiles() {
                wrong.push(format!("compact={compact} {twin:?}: the twin does not compile"));
                continue;
            }
            let src = vector_src(top, twin);
            if let Some(what) = difference(&format!("vector_branches_{k}"), &src, compact)? {
                wrong.push(format!("compact={compact} {top:?}: {what}"));
            }
        }
    }
    assert!(wrong.is_empty(), "{} of {}:\n{}", wrong.len(), 2 * cases.len(), wrong.join("\n"));
    Ok(())
}

/// What is no path to an element of a vector branch of an instance: the items of `top` of
/// each file are refused. The messages are in
/// `test_data/ui/vector_branch_instance_errors.va`.
///
/// This test passed before an instance of a module with a vector branch was supported,
/// when every file here was refused at the instantiation, and it passes with it: none of
/// these starts to compile.
pub fn vector_branches_refused() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    let x1 = "vleaf x1(p, q);\n";
    let cases = [
        // the vector branch has no element of that number
        "analog I(c, d) <+ V(x1.br[3]);",
        "analog I(c, d) <+ V(x1.br[-1]);",
        "analog I(c, d) <+ V(x1.bn[3]);",
        "analog I(c, d) <+ V(x1.bn[6]);",
        "analog I(x1.br[3]) <+ V(c, d);",
        "genvar k;\nanalog for (k = 0; k < 4; k = k + 1) I(c, d) <+ V(x1.br[k]);",
        // the vector branch itself is no branch
        "analog I(c, d) <+ V(x1.br);",
        "analog I(x1.br) <+ V(c, d);",
        // two indices, and an element is no scope
        "analog I(c, d) <+ V(x1.br[0][1]);",
        "analog I(c, d) <+ V(x1.br[0].x);",
        // an index that is not known where the path is resolved
        "parameter integer k = 1;\nanalog I(c, d) <+ V(x1.br[k]);",
        "localparam integer k = 1;\nanalog I(c, d) <+ V(x1.br[k]);",
        "integer i;\nanalog begin\ni = 1;\nI(c, d) <+ V(x1.br[i]);\nend",
        "analog I(c, d) <+ V(x1.br[1.0]);",
        // a genvar has no value outside a loop on it
        "genvar k;\nanalog I(c, d) <+ V(x1.br[k]);",
        // what the instance does not have
        "analog I(c, d) <+ V(x1.nothing[0]);",
    ];
    let mut wrong = Vec::new();
    for compact in [true, false] {
        for (k, items) in cases.iter().enumerate() {
            let root_file = Utf8PathBuf::try_from(std::env::temp_dir())?
                .join(format!("openvaf_hier_paths_vector_refused_{k}_{compact}.va"));
            std::fs::write(&root_file, vector_src(&format!("{x1}{items}"), ""))?;
            let accepted = std::panic::catch_unwind(|| {
                let built = outcome(&root_file, compact);
                built.refusal().is_none() && built.compiles()
            });
            match accepted {
                Ok(false) => (),
                Ok(true) => wrong.push(format!("compact={compact} {items:?}: compiles")),
                Err(_) => wrong.push(format!("compact={compact} {items:?}: the compiler panics")),
            }
        }
    }
    assert!(wrong.is_empty(), "{} of {}:\n{}", wrong.len(), 2 * cases.len(), wrong.join("\n"));
    Ok(())
}
