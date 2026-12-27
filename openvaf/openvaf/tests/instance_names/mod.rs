//! The names of an instance in the module that has it (Verilog-AMS 2023, 6.7 and 6.8).
//!
//! "Inside any module, each module instance and named begin-end block define a new branch of
//! the hierarchy." "Each node in the hierarchical name tree is treated as a separate scope
//! with respect to identifiers. A particular identifier can be declared only once in any
//! scope." (6.7) "An identifier shall be used to declare only one item within a scope." (6.8)
//!
//! A name of an instance is therefore no name of the module that has the instance, and no
//! name of another instance: two instances of a module with a named block are two blocks, and
//! a module can have a block of that name itself ([`scopes`]). Before, the named block of an
//! instance kept its name, and the second one was refused as "already declared".
//!
//! The compiler writes the items of an instance into the module that has it, each with the
//! name of the instance and two underscores in front of its own (`x1__mid` for the net `mid`
//! of the instance `x1`). Such a name can be one that the module declares, or one of another
//! instance: of the element `x[0]` of an array of instances and of an instance `x_0`. That is
//! refused at the instantiation, with the two items by their names ([`collisions`]). Before,
//! it was refused as an error of a text that the user does not have.
//!
//! The net of a port that is left open has a name that the compiler chooses. It is no name
//! that the module or another instance has ([`scopes`]).
//!
//! [`generated`] makes files of up to six modules with instances of each other, up to a
//! hundred where they are flattened, with names that can be those of other instances. Such a
//! file is refused for a name that two items have, and for no other; the others have the nodes
//! and the currents of their instances.

use camino::Utf8PathBuf;
use mini_harness::Result;

use crate::load::{osdi_str, EvalFlags, OsdiDescriptor, ParameterFlags};
use crate::networks::Rng;
use crate::{compile_and_load_modules, outcome, refusal};

/// `leaf` is 6.5 * g between its ports: 3 * g of the variable of `blk`, 2 * g of the
/// variable of the same name of `inner`, and half of the first once more by its path
const MODULES: &str = r#"`include "disciplines.vams"
module leaf(p, n);
    inout p, n;
    electrical p, n;
    parameter real g = 1.0;
    real seen;
    analog begin : blk
        parameter real k = 3.0;
        real loc;
        loc = k * g * V(p, n);
        begin : inner
            real loc;
            loc = 2.0 * g;
            seen = loc;
        end
        I(p, n) <+ loc + seen * V(p, n);
    end
    analog I(p, n) <+ 0.5 * blk.loc;
endmodule
module midm(p, n);
    inout p, n;
    electrical p, n;
    leaf y(p, n);
    analog begin : blk
        real loc;
        loc = 11.0 * V(p, n);
        I(p, n) <+ loc;
    end
endmodule
module tap(p, n, q);
    inout p, n, q;
    electrical p, n, q;
    electrical open__q;
    analog begin
        I(p, open__q) <+ 2.0 * V(p, open__q);
        I(open__q, n) <+ 3.0 * V(open__q, n);
        I(q, n) <+ 5.0 * V(q, n);
    end
endmodule
module taps(p, n, q, q_0_);
    inout p, n, q_0_;
    inout [0:1] q;
    electrical p, n, q_0_;
    electrical [0:1] q;
    analog begin
        I(p, n) <+ V(p, n);
        I(q[0], n) <+ 2.0 * V(q[0], n);
        I(q[1], n) <+ 3.0 * V(q[1], n);
        I(q_0_, n) <+ 5.0 * V(q_0_, n);
    end
endmodule
module attr(p, n);
    inout p, n;
    electrical p, n;
    (* desc = "conductance", units = "S" *) parameter real desc = 4.0;
    (* type = "instance" *) parameter real type = 0.5;
    analog I(p, n) <+ desc * type * V(p, n);
endmodule
module kinds(p, n);
    inout p, n;
    electrical p, n;
    electrical mid;
    electrical [0:1] w;
    parameter real g = 1.0;
    aliasparam ga = g;
    real v;
    real arr[0:1];
    branch (p, mid) br;
    analog function real f;
        input u;
        real u;
        f = 2.0 * u;
    endfunction
    analog begin : blk
        arr[0] = g;
        arr[1] = 3.0 * g;
        v = f(g) * V(br);
        I(br) <+ v;
        I(mid, n) <+ arr[1] * V(mid, n);
        I(w[0], n) <+ V(w[0], n);
        I(w[1], n) <+ V(w[1], n);
    end
endmodule
module deep(p, n);
    inout p, n;
    electrical p, n;
    electrical y__mid;
    analog begin
        I(p, y__mid) <+ V(p, y__mid);
        I(y__mid, n) <+ V(y__mid, n);
    end
endmodule
module mid2(p, n);
    inout p, n;
    electrical p, n;
    kinds y(p, n);
endmodule
module vee(p, v);
    inout p, v;
    electrical p, v;
    analog I(p, v) <+ V(p, v);
endmodule
"#;

/// The modules and `top(a, b, c)` with `items`, one in a line
fn src(items: &str) -> String {
    let items: String = items.lines().map(|line| format!("    {}\n", line.trim())).collect();
    format!(
        "{MODULES}module top(a, b, c);\n    inout a, b, c;\n    electrical a, b, c;\n{items}    \
         analog I(a, b) <+ 1u * V(a, b);\nendmodule\n"
    )
}

fn module(libs: &'static [OsdiDescriptor], name: &str) -> &'static OsdiDescriptor {
    libs.iter()
        .find(|desc| unsafe { osdi_str(desc.name) } == name)
        .unwrap_or_else(|| panic!("module {name} was compiled"))
}

const TERMINALS: [&str; 3] = ["a", "b", "c"];

/// A conductance between two nodes
type Branch = (f64, &'static str, &'static str);

/// The items of `top`, and the conductances that they are
fn cases() -> Vec<(&'static str, Vec<Branch>)> {
    vec![
        // two instances of a module with a named block
        ("leaf x1(a, b);\nleaf #(.g(2.0)) x2(a, c);", vec![(6.5, "a", "b"), (13.0, "a", "c")]),
        ("leaf #(.g(2.0)) x[0:1](a, b);", vec![(26.0, "a", "b")]),
        ("leaf x1(a, b), x2(c, b), x3(a, c);", vec![(6.5, "a", "b"), (6.5, "c", "b"), (6.5, "a", "c")]),
        // a block of that name in the module that has the instance
        (
            "leaf x1(a, b);\nanalog begin : blk real loc; loc = 7.0 * V(a, c); I(a, c) <+ loc; end",
            vec![(6.5, "a", "b"), (7.0, "a", "c")],
        ),
        (
            "analog begin : blk real loc; loc = 7.0 * V(a, c); I(a, c) <+ loc; end\nleaf x1(a, b);\n\
             analog I(a, c) <+ 2.0 * blk.loc;",
            vec![(6.5, "a", "b"), (7.0, "a", "c"), (14.0, "a", "c")],
        ),
        // and in the module of an instance that has an instance
        ("midm x1(a, b);\nmidm x2(a, c);", vec![(17.5, "a", "b"), (17.5, "a", "c")]),
        ("midm x1(a, b);\nleaf y(a, c);", vec![(17.5, "a", "b"), (6.5, "a", "c")]),
        // the net of a port that is left open: the module has a net `open__q` itself
        (
            "tap x1(a, b);",
            vec![(2.0, "a", "x1__open__q"), (3.0, "x1__open__q", "b"), (5.0, "x1__open__q_", "b")],
        ),
        // the port `q_0_` and the bit `q[0]` of a bus port, both left open
        (
            "taps x1(a, b);",
            vec![
                (1.0, "a", "b"),
                (5.0, "x1__open__q_0_", "b"),
                (2.0, "x1__open__q_0__", "b"),
                (3.0, "x1__open__q_1_", "b"),
            ],
        ),
        // the module that has the instance declares the name
        (
            "electrical x1__open__n;\nleaf x1(a);\nanalog I(x1__open__n, c) <+ 9.0 * V(x1__open__n, c);",
            vec![(6.5, "a", "x1__open__n_"), (9.0, "x1__open__n", "c")],
        ),
        // an instance that is written before has an item of that name
        (
            "kinds x1__open(a, c);\nvee x1(a);",
            vec![
                (2.0, "a", "x1__open__mid"),
                (3.0, "x1__open__mid", "c"),
                (1.0, "x1__open__w[0]", "c"),
                (1.0, "x1__open__w[1]", "c"),
                (1.0, "a", "x1__open__v_"),
            ],
        ),
        // the name of an attribute is no name of the module
        ("attr x1(a, b);", vec![(2.0, "a", "b")]),
    ]
}

/// The voltage of a node: of a terminal, or of the `k`-th other node
fn voltage(node: &str, others: &[&str]) -> f64 {
    match node {
        "a" => 1.0,
        "b" => 0.25,
        "c" => 0.5,
        _ => 0.125 + 0.0625 * others.iter().position(|other| *other == node).unwrap() as f64,
    }
}

/// What is wrong with `top` with `items`: `None` if it has the nodes and the currents of
/// `branches`
fn difference(k: usize, items: &str, branches: &[Branch], compact: bool) -> Result<Option<String>> {
    let root_file = Utf8PathBuf::try_from(std::env::temp_dir())?
        .join(format!("openvaf_instance_names_{compact}_{k}.va"));
    std::fs::write(&root_file, src(items))?;
    // compiled once: whether it is refused, whether it compiles, and its modules
    let built = outcome(&root_file, compact);
    if let Some(said) = built.refusal() {
        return Ok(Some(format!("refused: {}", said.lines().next().unwrap_or_default())));
    }
    if !built.compiles() {
        return Ok(Some("does not compile".to_owned()));
    }
    let libs = built.modules();
    let desc = module(libs, "top");

    let branches: Vec<Branch> = branches.iter().copied().chain([(1e-6, "a", "b")]).collect();
    let mut others: Vec<&str> = branches
        .iter()
        .flat_map(|&(_, hi, lo)| [hi, lo])
        .filter(|node| !TERMINALS.contains(node))
        .collect();
    others.sort_unstable();
    others.dedup();
    let mut nodes: Vec<_> =
        desc.nodes().iter().map(|node| unsafe { osdi_str(node.name) }).collect();
    nodes.sort_unstable();
    let mut expected: Vec<&str> = TERMINALS.iter().chain(&others).copied().collect();
    expected.sort_unstable();
    if nodes != expected {
        return Ok(Some(format!("nodes {nodes:?}, expected {expected:?}")));
    }

    let model = desc.new_model();
    model.process_params()?;
    let mut instance = model.new_instance();
    let mut sim = instance.mock_simulation(&model, desc.num_terminals, 300.0)?;
    for node in &expected {
        sim.set_voltage(node, voltage(node, &others));
    }
    instance.eval(&model, &mut sim, EvalFlags::ANALYSIS_DC);
    instance.load_dae(&model, &mut sim);
    for node in &expected {
        // what leaves the node through each branch, and the sum of the magnitudes: the
        // currents of a node can cancel
        let at_node = branches.iter().filter_map(|&(g, hi, lo)| {
            let i = g * (voltage(hi, &others) - voltage(lo, &others));
            match () {
                _ if hi == *node => Some(i),
                _ if lo == *node => Some(-i),
                _ => None,
            }
        });
        let (i_exp, scale) =
            at_node.fold((0.0, 0.0), |(sum, scale), i: f64| (sum + i, scale + i.abs()));
        let i = sim.read_residual(node).0;
        if (i - i_exp).abs() > 1e-12 * scale.max(1e-9) {
            return Ok(Some(format!("{i:e} A leaves {node}, expected {i_exp:e} A")));
        }
    }
    Ok(None)
}

/// An instance is a scope: its named blocks are blocks of the instance, and the net of a
/// port that is left open has a name that nothing else has
pub fn scopes() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    let mut wrong = Vec::new();
    for compact in [true, false] {
        for (k, (items, branches)) in cases().iter().enumerate() {
            if let Some(what) = difference(k, items, branches, compact)? {
                wrong.push(format!("compact={compact} {items:?}: {what}"));
            }
        }
    }
    assert!(wrong.is_empty(), "{} of {}:\n{}", wrong.len(), 2 * cases().len(), wrong.join("\n"));
    Ok(())
}

/// The parameters of an instance keep their attributes, also where a parameter of the
/// module has the name of an attribute
pub fn attributes() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    for compact in [true, false] {
        let root_file = Utf8PathBuf::try_from(std::env::temp_dir())?
            .join(format!("openvaf_instance_names_attributes_{compact}.va"));
        std::fs::write(&root_file, src("attr x1(a, b);"))?;
        let libs = compile_and_load_modules(&root_file, compact);
        let read = |module_name: &str, param_name: &str| {
            let desc = module(libs, module_name);
            let param = desc
                .params()
                .iter()
                .find(|param| unsafe { osdi_str(*param.name) } == param_name)
                .unwrap_or_else(|| panic!("compact={compact}: {module_name} has {param_name}"));
            let kind = ParameterFlags::from_bits(param.flags).unwrap();
            unsafe {
                (
                    osdi_str(param.description).to_owned(),
                    osdi_str(param.units).to_owned(),
                    kind.contains(ParameterFlags::PARA_KIND_INST),
                )
            }
        };
        for (own, of_instance) in [("desc", "x1__desc"), ("type", "x1__type")] {
            let expected = read("attr", own);
            assert_eq!(read("top", of_instance), expected, "compact={compact}: {of_instance}");
        }
        assert_eq!(read("attr", "desc"), ("conductance".to_owned(), "S".to_owned(), false));
        assert_eq!(read("attr", "type"), (String::new(), String::new(), true));
    }
    Ok(())
}

/// The items of `top`, the instantiation that is refused, and the two items that have one
/// name where the instances are flattened
fn collide() -> Vec<(&'static str, &'static str, [&'static str; 3])> {
    const X1: &str = "of instance 'x1' (module 'kinds')";
    vec![
        // a name that the module declares
        (
            "electrical x1__mid;\nkinds x1(a, b);",
            "kinds x1(a, b);",
            ["net 'mid' of instance 'x1' (module 'kinds')", "net 'x1__mid' of module 'top'", "'x1__mid'"],
        ),
        (
            "real x1__v;\nkinds x1(a, b);",
            "kinds x1(a, b);",
            ["variable 'v' of instance 'x1' (module 'kinds')", "variable 'x1__v' of module 'top'", "'x1__v'"],
        ),
        (
            "parameter real x1__g = 5.0;\nkinds x1(a, b);",
            "kinds x1(a, b);",
            ["parameter 'g' of instance 'x1' (module 'kinds')", "parameter 'x1__g' of module 'top'", "'x1__g'"],
        ),
        (
            "branch (a, c) x1__br;\nkinds x1(a, b);",
            "kinds x1(a, b);",
            ["branch 'br' of instance 'x1' (module 'kinds')", "branch 'x1__br' of module 'top'", "'x1__br'"],
        ),
        (
            "analog function real x1__f; input u; real u; x1__f = 7.0 * u; endfunction\nkinds x1(a, b);",
            "kinds x1(a, b);",
            ["function 'f' of instance 'x1' (module 'kinds')", "function 'x1__f' of module 'top'", "'x1__f'"],
        ),
        (
            "kinds x1(a, b);\nanalog begin : x1__blk I(a, c) <+ V(a, c); end",
            "kinds x1(a, b);",
            ["block 'blk' of instance 'x1' (module 'kinds')", "block 'x1__blk' of module 'top'", "'x1__blk'"],
        ),
        (
            "electrical [0:1] x1__w;\nkinds x1(a, b);",
            "kinds x1(a, b);",
            ["bus 'w' of instance 'x1' (module 'kinds')", "bus 'x1__w' of module 'top'", "'x1__w'"],
        ),
        (
            "real x1__arr[0:3];\nkinds x1(a, b);",
            "kinds x1(a, b);",
            ["array variable 'arr' of instance 'x1' (module 'kinds')", "array variable 'x1__arr' of module 'top'", "'x1__arr'"],
        ),
        // a name in a named block of the module: a path into the instance is written with
        // the name that its item has in the module, and inside of the block that was the
        // variable of the block
        (
            "leaf x1(a, b);\nanalog begin : own real x1__seen; x1__seen = 3.0; I(a, c) <+ x1__seen * V(a, c); end",
            "leaf x1(a, b);",
            ["variable 'seen' of instance 'x1' (module 'leaf')", "variable 'x1__seen' of block 'own' of module 'top'", "'x1__seen'"],
        ),
        // items of two kinds
        (
            "real x1__mid;\nkinds x1(a, b);",
            "kinds x1(a, b);",
            ["net 'mid' of instance 'x1' (module 'kinds')", "variable 'x1__mid' of module 'top'", "'x1__mid'"],
        ),
        (
            "electrical x1__ga;\nkinds x1(a, b);",
            "kinds x1(a, b);",
            ["alias parameter 'ga' of instance 'x1' (module 'kinds')", "net 'x1__ga' of module 'top'", "'x1__ga'"],
        ),
        (
            "parameter real x1__blk = 1.0;\nkinds x1(a, b);",
            "kinds x1(a, b);",
            ["block 'blk' of instance 'x1' (module 'kinds')", "parameter 'x1__blk' of module 'top'", "'x1__blk'"],
        ),
        // a net that the module uses without a declaration
        (
            "kinds x1(a, b);\nleaf x2(a, x1__mid);",
            "kinds x1(a, b);",
            ["net 'mid' of instance 'x1' (module 'kinds')", "net 'x1__mid' of module 'top'", "'x1__mid'"],
        ),
        // an escaped identifier is the name without the backslash
        (
            "electrical \\x1__mid ;\nkinds x1(a, b);",
            "kinds x1(a, b);",
            ["net 'mid' of instance 'x1' (module 'kinds')", "net 'x1__mid' of module 'top'", "'x1__mid'"],
        ),
        // an element of an array of instances and an instance
        (
            "kinds x_0(a, b);\nkinds x[0:1](c, b);",
            "kinds x[0:1](c, b);",
            ["of instance 'x[0]' (module 'kinds')", "of instance 'x_0' (module 'kinds')", "'x_0__"],
        ),
        (
            "kinds x[0:1](c, b);\nkinds x_1(a, b);",
            "kinds x_1(a, b);",
            ["of instance 'x_1' (module 'kinds')", "of instance 'x[1]' (module 'kinds')", "'x_1__"],
        ),
        (
            "kinds x_m1(a, b);\nkinds x[-1:0](c, b);",
            "kinds x[-1:0](c, b);",
            ["of instance 'x[-1]' (module 'kinds')", "of instance 'x_m1' (module 'kinds')", "'x_m1__"],
        ),
        // an instance of an instance
        (
            "mid2 x1(a, b);\nkinds x1__y(a, c);",
            "kinds x1__y(a, c);",
            ["of instance 'x1__y' (module 'kinds')", "of instance 'x1.y' (module 'kinds')", "'x1__y__"],
        ),
        (
            "kinds x1__y(a, c);\nmid2 x1(a, b);",
            "mid2 x1(a, b);",
            ["of instance 'x1.y' (module 'kinds')", "of instance 'x1__y' (module 'kinds')", "'x1__y__"],
        ),
        // a name of the module of the instance that has two underscores itself
        (
            "deep x1(a, b);\nkinds x1__y(a, c);",
            "kinds x1__y(a, c);",
            ["net 'mid' of instance 'x1__y' (module 'kinds')", "net 'y__mid' of instance 'x1' (module 'deep')", "'x1__y__mid'"],
        ),
        // the net of a port that is left open, and an item of an instance further down
        (
            "vee x1(a);\nkinds x1__open(a, c);",
            "kinds x1__open(a, c);",
            [
                "variable 'v' of instance 'x1__open' (module 'kinds')",
                "net of the open port 'v' of instance 'x1' (module 'vee')",
                "'x1__open__v'",
            ],
        ),
        // more than one name of the module: one message
        ("electrical x1__mid;\nreal x1__v;\nkinds x1(a, b);", "kinds x1(a, b);", [X1, "of module 'top'", "'x1__mid'"]),
    ]
}

/// Two items with one name where the instances are flattened: refused at the instantiation,
/// once, with both items
pub fn collisions() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    let mut wrong = Vec::new();
    for compact in [true, false] {
        for (k, (items, at, parts)) in collide().iter().enumerate() {
            let root_file = Utf8PathBuf::try_from(std::env::temp_dir())?
                .join(format!("openvaf_instance_names_collisions_{compact}_{k}.va"));
            let source = src(items);
            std::fs::write(&root_file, &source)?;
            // a library of an earlier run is none of this one
            let _ = std::fs::remove_file(crate::lib_file_of(&root_file, compact));
            let what = format!("compact={compact} {items:?}");
            let Some(said) = refusal(&root_file, compact) else {
                let compiled = crate::compiles(&root_file, compact);
                wrong.push(format!(
                    "{what}: not refused at the instantiation (compiles: {compiled})"
                ));
                continue;
            };
            let line = 1 + source.lines().position(|line| line.trim() == *at).unwrap();
            let missing: Vec<_> = parts.iter().filter(|part| !said.contains(**part)).collect();
            if !missing.is_empty() {
                wrong.push(format!("{what}: {missing:?} is not in {said}"));
            } else if !said.contains("where the instances are flattened") {
                wrong.push(format!("{what}: {said}"));
            } else if said.matches("-->").count() != 1 {
                wrong.push(format!("{what}: not one message: {said}"));
            } else if !said.contains(&format!("--> {root_file}:{line}:")) {
                wrong.push(format!("{what}: not at line {line}: {said}"));
            } else if crate::lib_file_of(&root_file, compact).exists() {
                wrong.push(format!("{what}: a library was written"));
            }
        }
    }
    assert!(wrong.is_empty(), "{} of {}:\n{}", wrong.len(), 2 * collide().len(), wrong.join("\n"));
    Ok(())
}

/// A module `m{k}(p, n)` of a generated file: 2 * g between `p` and its inner net, and
/// 3 * g between that net and `n`; 2 * g between `p` and `n` without an inner net. The first
/// is the flow of a variable of its named block.
struct Made {
    mid: Option<&'static str>,
    var: &'static str,
    block: &'static str,
    g: f64,
    instances: Vec<Instance>,
}

/// An instantiation in a generated module
struct Instance {
    module: usize,
    name: &'static str,
    /// `[first:last]` of an array of instances
    range: Option<(i32, i32)>,
    /// The nets of the ports `p` and `n`: 0 is `p`, 1 is `n`, 2 is the inner net
    nets: [usize; 2],
    /// `#(.g(factor * g))`, with the `g` of the module that has the instance
    factor: Option<f64>,
}

impl Instance {
    /// The names of the instances, as a path has them and as the compiler writes them in
    /// front of the names of their items
    fn elements(&self) -> Vec<String> {
        match self.range {
            None => vec![format!("{}__", self.name)],
            Some((first, last)) => (first.min(last)..=first.max(last))
                .map(|index| match index {
                    index if index < 0 => format!("{}_m{}__", self.name, -index),
                    index => format!("{}_{index}__", self.name),
                })
                .collect(),
        }
    }
}

/// One of the first `plain` names, and one in three times one of the others: a name that
/// an item of another instance can have where the instances are flattened
fn name(rng: &mut Rng, names: &[&'static str], plain: usize) -> &'static str {
    if rng.chance(3) {
        names[plain + rng.below(names.len() - plain)]
    } else {
        names[rng.below(plain)]
    }
}

/// The modules of a file: each has up to three instantiations of the modules before it, and
/// the last one has no more than `limit` instances where they are flattened
fn made(rng: &mut Rng, modules: usize, limit: usize) -> Vec<Made> {
    const INSTANCES: [&str; 8] = ["x", "y", "u", "x_0", "x_1", "x_m1", "x__y", "y__u"];
    const RANGES: [(i32, i32); 3] = [(0, 1), (1, 0), (-1, 0)];
    let mut all: Vec<Made> = Vec::new();
    let mut sizes: Vec<usize> = Vec::new();
    for k in 0..modules {
        let mid = (k == 0 || !rng.chance(3))
            .then(|| name(rng, &["mid", "w", "y__mid", "x__mid", "u__w", "x_0__mid"], 2));
        let var = name(rng, &["v", "seen", "y__v", "x__v", "u__seen", "x_1__v"], 2);
        let block = name(rng, &["blk", "b", "y__blk", "x__blk", "u__b", "x_m1__b"], 2);
        let mut instances: Vec<Instance> = Vec::new();
        let mut size = 1;
        // with a high limit more of them, and more of the module before this one: the
        // number of instances grows with each module
        let wanted = match limit {
            _ if k == 0 => 0,
            limit if limit > 30 => 2 + rng.below(3),
            _ => rng.below(4),
        };
        for _ in 0..wanted {
            let near = if limit > 30 { !rng.chance(4) } else { rng.chance(2) };
            let module = if near { k - 1 } else { rng.below(k) };
            let name = name(rng, &INSTANCES, 3);
            if instances.iter().any(|other| other.name == name) {
                continue;
            }
            let range = rng.chance(5).then(|| RANGES[rng.below(RANGES.len())]);
            let nets = 2 + usize::from(mid.is_some());
            let first = rng.below(nets);
            let second = (first + 1 + rng.below(nets - 1)) % nets;
            let factor = rng.chance(2).then(|| rng.pick(&[0.5, 2.0, 10.0]));
            let added = sizes[module] * if range.is_some() { 2 } else { 1 };
            if size + added > limit {
                continue;
            }
            size += added;
            instances.push(Instance { module, name, range, nets: [first, second], factor });
        }
        sizes.push(size);
        all.push(Made { mid, var, block, g: rng.pick(&[1e-3, 1.0, 4.0]), instances });
    }
    all
}

/// The text of the modules
fn made_text(all: &[Made]) -> String {
    let mut text = "`include \"disciplines.vams\"\n".to_owned();
    for (k, module) in all.iter().enumerate() {
        let net = |net: usize| [Some("p"), Some("n"), module.mid][net].unwrap();
        let far = module.mid.unwrap_or("n");
        text += &format!("module m{k}(p, n);\n    inout p, n;\n    electrical p, n;\n");
        if let Some(mid) = module.mid {
            text += &format!("    electrical {mid};\n");
        }
        text += &format!("    parameter real g = {:?};\n    real {};\n", module.g, module.var);
        for instance in &module.instances {
            let factor = instance.factor.map(|k| format!("#(.g({k:?} * g)) ")).unwrap_or_default();
            let range = instance.range.map(|(a, b)| format!("[{a}:{b}]")).unwrap_or_default();
            let [hi, lo] = instance.nets.map(net);
            let (module, name) = (instance.module, instance.name);
            text += &format!("    m{module} {factor}{name}{range}({hi}, {lo});\n");
        }
        text += &format!(
            "    analog begin : {}\n        real loc;\n        loc = g * V(p, {far});\n        \
             {var} = 2.0 * loc;\n        I(p, {far}) <+ loc + 0.5 * {var};\n    end\n",
            module.block,
            var = module.var,
        );
        if let Some(mid) = module.mid {
            text += &format!("    analog I({mid}, n) <+ 3.0 * g * V({mid}, n);\n");
        }
        text += "endmodule\n";
    }
    text
}

/// The names that the items of `module` and of its instances have where the instances are
/// flattened, each in front of `prefix`, and the conductances between its nets. `ports` are
/// the nets of `p` and `n`, and `g` is the value of its parameter.
fn flattened(
    all: &[Made],
    module: usize,
    prefix: &str,
    ports: [&str; 2],
    g: f64,
    names: &mut Vec<String>,
    branches: &mut Vec<(f64, String, String)>,
) {
    let made = &all[module];
    let mid = made.mid.map(|mid| format!("{prefix}{mid}"));
    let own = [made.mid, Some("g"), Some(made.var), Some(made.block)];
    names.extend(own.iter().flatten().map(|name| format!("{prefix}{name}")));
    let net = |net: usize| match net {
        2 => mid.clone().unwrap(),
        net => ports[net].to_owned(),
    };
    match &mid {
        Some(mid) => {
            branches.push((2.0 * g, net(0), mid.clone()));
            branches.push((3.0 * g, mid.clone(), net(1)));
        }
        None => branches.push((2.0 * g, net(0), net(1))),
    }
    for instance in &made.instances {
        let g = instance.factor.map_or(all[instance.module].g, |factor| factor * g);
        let [hi, lo] = instance.nets.map(net);
        for element in instance.elements() {
            let prefix = format!("{prefix}{element}");
            flattened(all, instance.module, &prefix, [&hi, &lo], g, names, branches);
        }
    }
}

/// What is wrong with the file of `seed`, and whether it is one that has to be refused
fn generated_difference(seed: u64, high: usize, compact: bool) -> Result<(bool, Option<String>)> {
    let mut rng = Rng::new(seed);
    let modules = 2 + (seed % 5) as usize;
    let limit = [3, 30, high][(seed % 3) as usize];
    let all = made(&mut rng, modules, limit);
    let root_file = Utf8PathBuf::try_from(std::env::temp_dir())?
        .join(format!("openvaf_instance_names_generated_{compact}_{seed}.va"));
    std::fs::write(&root_file, made_text(&all))?;
    let _ = std::fs::remove_file(crate::lib_file_of(&root_file, compact));

    // the names that two items of a module have where its instances are flattened
    let mut twice = Vec::new();
    let (mut top_names, mut top_branches) = (Vec::new(), Vec::new());
    for module in 0..all.len() {
        let (mut names, mut branches) = (vec!["p".to_owned(), "n".to_owned()], Vec::new());
        flattened(&all, module, "", ["p", "n"], all[module].g, &mut names, &mut branches);
        names.sort_unstable();
        twice
            .extend(names.windows(2).filter(|pair| pair[0] == pair[1]).map(|pair| pair[0].clone()));
        (top_names, top_branches) = (names, branches);
    }

    // compiled once: whether it is refused, whether it compiles, and its modules
    let built = outcome(&root_file, compact);
    let said = built.refusal();
    if !twice.is_empty() {
        let Some(said) = said else {
            return Ok((true, Some(format!("not refused, and two items have the name {twice:?}"))));
        };
        let named: Vec<&str> = said
            .split("both have the name '")
            .skip(1)
            .map(|rest| rest.split('\'').next().unwrap_or_default())
            .collect();
        let wrong = named.is_empty()
            || named.iter().any(|name| !twice.iter().any(|other| other == name))
            || said.matches("-->").count() != named.len()
            || crate::lib_file_of(&root_file, compact).exists();
        return Ok((true, wrong.then(|| format!("{twice:?} have two items each: {said}"))));
    }
    if let Some(said) = said {
        return Ok((false, Some(format!("no two items have one name: {said}"))));
    }
    if !built.compiles() {
        return Ok((false, Some("does not compile".to_owned())));
    }

    let libs = built.modules();
    let desc = module(libs, &format!("m{}", all.len() - 1));
    // the nodes are the ports and the inner nets
    let is_net = |name: &&String| top_branches.iter().any(|(_, hi, lo)| hi == *name || lo == *name);
    let expected: Vec<&String> = top_names.iter().filter(is_net).collect();
    let mut nodes: Vec<_> =
        desc.nodes().iter().map(|node| unsafe { osdi_str(node.name) }).collect();
    nodes.sort_unstable();
    if nodes != expected.iter().map(|name| name.as_str()).collect::<Vec<_>>() {
        return Ok((false, Some(format!("nodes {nodes:?}, expected {expected:?}"))));
    }
    let voltage = |node: &str| match node {
        "p" => 1.0,
        "n" => 0.25,
        _ => {
            let k = expected.iter().position(|other| *other == node).unwrap();
            0.1 + 0.8 * (k as f64 * 0.618_033_988_749_895).fract()
        }
    };

    let model = desc.new_model();
    model.process_params()?;
    let mut instance = model.new_instance();
    let mut sim = instance.mock_simulation(&model, desc.num_terminals, 300.0)?;
    for node in &expected {
        sim.set_voltage(node, voltage(node));
    }
    instance.eval(&model, &mut sim, EvalFlags::ANALYSIS_DC);
    instance.load_dae(&model, &mut sim);
    for node in &expected {
        let at_node = top_branches.iter().filter_map(|(g, hi, lo)| {
            let i = g * (voltage(hi) - voltage(lo));
            match () {
                _ if hi == lo => None,
                _ if hi == *node => Some(i),
                _ if lo == *node => Some(-i),
                _ => None,
            }
        });
        let (i_exp, scale) =
            at_node.fold((0.0, 0.0), |(sum, scale), i: f64| (sum + i, scale + i.abs()));
        let i = sim.read_residual(node).0;
        if (i - i_exp).abs() > 1e-12 * scale.max(1e-9) {
            return Ok((false, Some(format!("{i:e} A leaves {node}, expected {i_exp:e} A"))));
        }
    }
    Ok((false, None))
}

/// 24 files, with `-s` and without: up to six modules, and up to 3, 30 and 100 instances
/// where they are flattened. `INSTANCE_SEEDS=n` in the environment takes n files, and
/// `INSTANCE_LIMIT=n` up to n instances in place of 100.
pub fn generated() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }
    let seeds = std::env::var("INSTANCE_SEEDS").ok().and_then(|it| it.parse().ok()).unwrap_or(24);
    let high = std::env::var("INSTANCE_LIMIT").ok().and_then(|it| it.parse().ok()).unwrap_or(100);
    let mut wrong = Vec::new();
    let mut refused = 0;
    for seed in 0..seeds {
        for compact in [true, false] {
            let (is_refused, what) = generated_difference(seed, high, compact)?;
            refused += usize::from(is_refused && compact);
            if let Some(what) = what {
                wrong.push(format!("seed {seed} compact={compact}: {what}"));
            }
        }
    }
    assert!(wrong.is_empty(), "{} of {}:\n{}", wrong.len(), 2 * seeds, wrong.join("\n"));
    // both kinds of files are among them
    let enough = |count: u64| seeds < 24 || 8 * count >= seeds;
    assert!(
        enough(refused as u64) && enough(seeds - refused as u64),
        "{refused} of {seeds} files are refused"
    );
    Ok(())
}
