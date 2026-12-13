//! A net of a discipline that has a potential and no flow, at a port of a discipline that has
//! both (Verilog-AMS 2023, 1.3.4 and 3.11.1).
//!
//! "electrical and sig_flow_v are compatible disciplines because the nature for potential
//! is same for both disciplines and the nature for flow does not exist in sig_flow_v."
//! (3.11.1) "As a result of port connections of analog nets, a single node may be bound to a
//! number of nets of different disciplines. If a node is bound only to disciplines which
//! have potential nature only, current contributions to that node are not legal." (1.3.4)
//! A node that is also bound to a port of a discipline with a flow gets the flows that the
//! module of that port contributes.
//!
//! The compiler writes a module with instances as one module. There the statements of the
//! instance were written with the net of the module that has the instance, whose discipline
//! has no flow: `voltage v1; leaf x1(a, v1);` was refused with "invalid destination for
//! branch contribution" at a line of that text. Now the port is a net of the instance with
//! the discipline of the port, and a potential of zero ties it to the net: the two are
//! collapsed into one node.

use camino::Utf8PathBuf;
use mini_harness::Result;

use crate::load::{osdi_str, EvalFlags, OsdiDescriptor, OsdiNodePair};
use crate::{compile_and_load_modules, compiles};

/// A conductance between two nodes
type Branch = (f64, &'static str, &'static str);

const MODULES: &str = r#"`include "disciplines.vams"
module leaf(p, n);
    inout p, n;
    electrical p, n;
    parameter real g = 1m;
    analog I(p, n) <+ g * V(p, n);
endmodule
module bus2(d, c);
    inout [0:1] d;
    inout c;
    electrical [0:1] d;
    electrical c;
    genvar i;
    analog begin
        I(d[0], c) <+ 1m * V(d[0], c);
        for (i = 1; i < 2; i = i + 1)
            I(d[i], c) <+ 2m * V(d[i], c);
    end
endmodule
module follow(p, n);
    input p;
    output n;
    voltage p, n;
    leaf u1(p, n);
endmodule
module mid(p, n);
    inout p, n;
    electrical p, n;
    voltage m;
    leaf u1(p, m), u2(m, n);
endmodule
module load(p);
    inout p;
    electrical p;
    analog I(p) <+ 2m * V(p);
endmodule
"#;

/// A net with the nature Angle and no flow, and modules with ports of the discipline
/// rotational: a torque of 1 N*m for each volt into the shaft and 1 mS between p and n, a
/// spring of 2 N*m/rad, and 1 mA for each rad
const ROTATIONAL: &str = r#"`include "disciplines.vams"
discipline angle_only
    potential Angle;
enddiscipline
module motor(p, n, shaft);
    inout p, n, shaft;
    electrical p, n;
    rotational shaft;
    analog begin
        Tau(shaft) <+ -1.0 * V(p, n);
        I(p, n) <+ 1m * V(p, n);
    end
endmodule
module spring(p);
    inout p;
    rotational p;
    analog Tau(p) <+ 2.0 * Theta(p);
endmodule
module sensor(t, p, n);
    input t;
    inout p, n;
    angle_only t;
    electrical p, n;
    analog I(p, n) <+ 1m * Theta(t);
endmodule
module top(a, b);
    inout a, b;
    electrical a, b;
    angle_only t1;
    motor x1(a, b, t1);
    spring x2(t1);
    sensor x3(t1, a, b);
endmodule
"#;

fn potential(node: &str) -> f64 {
    match node {
        "a" | "p" => 1.0,
        "b" | "n" => 0.25,
        // the reference node
        "0" => 0.0,
        _ => {
            let sum: u32 =
                node.bytes().enumerate().map(|(k, c)| (k as u32 + 1) * u32::from(c)).sum();
            0.3 + f64::from(sum % 601) / 1000.0
        }
    }
}

/// The flow that leaves `node` through the conductances `branches`
fn through(branches: &[Branch], node: &str) -> f64 {
    branches
        .iter()
        .map(|&(g, hi, lo)| {
            let i = g * (potential(hi) - potential(lo));
            match () {
                _ if hi == node => i,
                _ if lo == node => -i,
                _ => 0.0,
            }
        })
        .sum()
}

/// The module `desc` has the terminals `terminals` and the nets `inner`; every other node of
/// the descriptor is the net of a port of an instance, and is collapsed into one of them:
/// the nodes of the simulation are `terminals` and `inner`, and the flow that leaves each is
/// `flow`
fn check(
    what: &str,
    desc: &'static OsdiDescriptor,
    terminals: &[&str],
    inner: &[&str],
    flow: &dyn Fn(&str) -> f64,
) -> Result<()> {
    let names: Vec<&str> = desc.nodes().iter().map(|node| unsafe { osdi_str(node.name) }).collect();
    assert_eq!(&names[..desc.num_terminals as usize], terminals, "{what}: the terminals");
    let own = |node: u32| {
        names
            .get(node as usize)
            .is_some_and(|name| terminals.contains(name) || inner.contains(name))
    };

    let model = desc.new_model();
    model.process_params()?;
    let mut instance = model.new_instance();
    let mut sim = instance.mock_simulation(&model, desc.num_terminals, 300.0)?;

    // the net of a port is the first node of one pair, whose other node is a net of the
    // module: the pair is collapsed
    let mut ports = 0;
    for (node, name) in names.iter().enumerate().filter(|(node, _)| !own(*node as u32)) {
        let pairs: Vec<usize> = desc
            .collapsible()
            .iter()
            .enumerate()
            .filter(|(_, &OsdiNodePair { node_1, .. })| node_1 as usize == node)
            .map(|(pair, _)| pair)
            .collect();
        assert_eq!(pairs.len(), 1, "{what}: the pairs of {name}");
        assert!(own(desc.collapsible()[pairs[0]].node_2), "{what}: {name} is tied to a net");
        assert!(instance.collapsed()[pairs[0]], "{what}: {name} is collapsed");
        ports += 1;
    }
    assert_eq!(names.len(), terminals.len() + inner.len() + ports, "{what}: {names:?}");

    let mut nodes: Vec<&str> = sim.nodes.iter().copied().filter(|node| *node != "gnd").collect();
    nodes.sort_unstable();
    let mut expected: Vec<&str> = terminals.iter().chain(inner.iter()).copied().collect();
    expected.sort_unstable();
    assert_eq!(nodes, expected, "{what}: the nodes of the simulation");

    for node in &expected {
        sim.set_voltage(node, potential(node));
    }
    instance.eval(&model, &mut sim, EvalFlags::ANALYSIS_DC);
    instance.load_dae(&model, &mut sim);
    for node in &expected {
        let i_exp = flow(node);
        let i = sim.read_residual(node).0;
        assert!(
            (i - i_exp).abs() <= 1e-12 * i_exp.abs().max(1e-9),
            "{what}: {i:e} A leaves {node}, expected {i_exp:e} A"
        );
    }
    Ok(())
}

/// Nets of the discipline voltage at ports of the discipline electrical: the nodes of the
/// simulation are the nets of the module, and the currents are those of the instances
pub fn potential_only_nets() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    // the items of the module top, the number of nets that its instances have for their
    // ports, its nodes in the simulation beside a and b, the conductances
    let cases: [(&str, &str, usize, &[&str], &[Branch]); 13] = [
        // a module whose flow is from its port to the reference node
        (
            "to_the_reference",
            "electrical a, b;\n    voltage v1;\n    leaf x1(a, v1), x2(v1, b);\n    load x3(v1);",
            3,
            &["v1"],
            &[(1e-3, "a", "v1"), (1e-3, "v1", "b"), (2e-3, "v1", "0")],
        ),
        // a net of the module, at a port by its place and at one by its name
        (
            "net",
            "electrical a, b;\n    voltage v1;\n    leaf x1(a, v1), x2(.p(v1), .n(b));",
            2,
            &["v1"],
            &[(1e-3, "a", "v1"), (1e-3, "v1", "b")],
        ),
        // declared below the instances: the node has the name of the net
        (
            "declared_below",
            "electrical a, b;\n    leaf x1(a, v1), x2(v1, b);\n    voltage v1;",
            2,
            &["v1"],
            &[(1e-3, "a", "v1"), (1e-3, "v1", "b")],
        ),
        // beside a net of the discipline electrical
        (
            "net_and_electrical",
            "electrical a, b;\n    voltage v1;\n    electrical e1;\n    leaf x1(a, v1), x2(v1, e1), \
             x3(e1, b);",
            2,
            &["v1", "e1"],
            &[(1e-3, "a", "v1"), (1e-3, "v1", "e1"), (1e-3, "e1", "b")],
        ),
        // a terminal of the module
        (
            "terminal",
            "electrical a;\n    voltage b;\n    leaf x1(a, b), x2(b, a);",
            2,
            &[],
            &[(2e-3, "a", "b")],
        ),
        // through a module whose ports have the discipline voltage
        (
            "through",
            "electrical a, b;\n    electrical e1;\n    follow x1(a, e1);\n    leaf x2(e1, b);",
            2,
            &["e1"],
            &[(1e-3, "a", "e1"), (1e-3, "e1", "b")],
        ),
        // ... and from a net of the discipline voltage through such a module
        (
            "through_voltage",
            "electrical a, b;\n    voltage v1;\n    follow x1(a, v1), x2(v1, b);",
            4,
            &["v1"],
            &[(1e-3, "a", "v1"), (1e-3, "v1", "b")],
        ),
        // in a module whose ports have the discipline electrical, and at its ports
        (
            "inside",
            "electrical a, b;\n    voltage v1;\n    mid x1(a, v1), x2(v1, b);",
            6,
            &["v1", "x1__m", "x2__m"],
            &[
                (1e-3, "a", "x1__m"),
                (1e-3, "x1__m", "v1"),
                (1e-3, "v1", "x2__m"),
                (1e-3, "x2__m", "b"),
            ],
        ),
        // a bus, at a bus port with a bit that a genvar selects
        (
            "bus",
            "electrical a, b;\n    voltage [0:1] w;\n    bus2 x1(w, b);\n    leaf x2(a, w[0]), \
             x3(a, w[1]);",
            4,
            &["w[0]", "w[1]"],
            &[(1e-3, "w[0]", "b"), (2e-3, "w[1]", "b"), (1e-3, "a", "w[0]"), (1e-3, "a", "w[1]")],
        ),
        // a part of a bus whose range falls to an index below zero
        (
            "part",
            "electrical a, b;\n    voltage [1:-1] w;\n    bus2 x1(w[0:-1], b);\n    leaf x2(a, \
             w[0]), x3(a, w[-1]), x4(a, w[1]), x5(w[1], b);",
            6,
            &["w[1]", "w[0]", "w[-1]"],
            &[
                (1e-3, "w[0]", "b"),
                (2e-3, "w[-1]", "b"),
                (1e-3, "a", "w[0]"),
                (1e-3, "a", "w[-1]"),
                (1e-3, "a", "w[1]"),
                (1e-3, "w[1]", "b"),
            ],
        ),
        // in a concatenation with a net of the discipline electrical
        (
            "concatenation",
            "electrical a, b;\n    voltage v1;\n    bus2 x1({v1, a}, b);\n    leaf x2(a, v1);",
            3,
            &["v1"],
            &[(1e-3, "v1", "b"), (2e-3, "a", "b"), (1e-3, "a", "v1")],
        ),
        // at the port of every instance of an array
        (
            "array",
            "electrical a, b;\n    voltage [0:1] w;\n    leaf x[0:1](w, b);\n    leaf y0(a, w[0]), \
             y1(a, w[1]);",
            4,
            &["w[0]", "w[1]"],
            &[(1e-3, "w[0]", "b"), (1e-3, "w[1]", "b"), (1e-3, "a", "w[0]"), (1e-3, "a", "w[1]")],
        ),
        // a parameter of the instance, the net twice at one instance, and names that are
        // escaped identifiers
        (
            "twice",
            "electrical a, b;\n    voltage \\v+1 ;\n    leaf #(.g(3m)) \\x.1 (a, \\v+1 );\n    leaf \
             x2(\\v+1 , \\v+1 ), x3(\\v+1 , b);",
            4,
            &["v+1"],
            &[(3e-3, "a", "v+1"), (1e-3, "v+1", "b")],
        ),
    ];

    for compact in [true, false] {
        for (name, items, ports, inner, branches) in &cases {
            let what = format!("compact={compact}, {name}");
            let source =
                format!("{MODULES}module top(a, b);\n    inout a, b;\n    {items}\nendmodule\n");
            let root_file = Utf8PathBuf::try_from(std::env::temp_dir())?
                .join(format!("openvaf_signal_flow_{compact}_{name}.va"));
            std::fs::write(&root_file, source)?;
            let libs = compile_and_load_modules(&root_file, compact);
            let module = |name: &str| {
                libs.iter()
                    .find(|desc| unsafe { osdi_str(desc.name) } == name)
                    .unwrap_or_else(|| panic!("module {name} was compiled"))
            };
            let top = module("top");
            assert_eq!(
                top.nodes().len(),
                2 + inner.len() + ports,
                "{what}: the nets that the instances have for their ports"
            );
            check(&what, top, &["a", "b"], inner, &|node| through(branches, node))?;
            // the module with ports of the discipline voltage, by itself
            check(&what, module("follow"), &["p", "n"], &[], &|node| {
                through(&[(1e-3, "p", "n")], node)
            })?;
            // and one without such a net: no node is collapsed
            assert_eq!(module("leaf").collapsible().len(), 0, "{what}: leaf");
            assert_eq!(module("bus2").collapsible().len(), 0, "{what}: bus2");
        }
    }
    Ok(())
}

/// Another nature, with its access functions: a net with the nature Angle and no flow at
/// ports of the discipline rotational. The spring has its flow from its port to the reference
/// node, which is linear in the potential of the port: the flow of the motor reaches that
/// node through the net.
pub fn other_natures() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    for compact in [true, false] {
        let what = format!("compact={compact}, rotational");
        let root_file = Utf8PathBuf::try_from(std::env::temp_dir())?
            .join(format!("openvaf_signal_flow_{compact}_rotational.va"));
        std::fs::write(&root_file, ROTATIONAL)?;
        let libs = compile_and_load_modules(&root_file, compact);
        let top = libs
            .iter()
            .find(|desc| unsafe { osdi_str(desc.name) } == "top")
            .expect("module top was compiled");
        // the nets of the shaft of the motor and of the port of the spring
        assert_eq!(top.nodes().len(), 5, "{what}: the nodes of the descriptor");
        let (v, theta) = (potential("a") - potential("b"), potential("t1"));
        check(&what, top, &["a", "b"], &["t1"], &|node| match node {
            "a" => 1e-3 * v + 1e-3 * theta,
            "b" => -1e-3 * v - 1e-3 * theta,
            "t1" => -v + 2.0 * theta,
            _ => unreachable!(),
        })?;
    }
    Ok(())
}

/// What stays refused: a flow that a module contributes to its own net of the discipline
/// voltage, also where that net is at a port of the discipline electrical
pub fn own_flow_is_refused() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    let wrong = [
        "voltage v1;\n    analog I(a, v1) <+ 1m * V(a, v1);",
        "voltage v1;\n    leaf x1(v1, b);\n    analog I(a, v1) <+ 1m * V(a, v1);",
        "voltage v1;\n    leaf x1(a, v1);\n    analog I(v1) <+ 1m * V(v1);",
    ];
    for compact in [true, false] {
        for (k, items) in wrong.iter().enumerate() {
            let source = format!(
                "{MODULES}module top(a, b);\n    inout a, b;\n    electrical a, b;\n    \
                 {items}\nendmodule\n"
            );
            let root_file = Utf8PathBuf::try_from(std::env::temp_dir())?
                .join(format!("openvaf_signal_flow_refused_{compact}_{k}.va"));
            std::fs::write(&root_file, source)?;
            assert!(!compiles(&root_file, compact), "compact={compact}: {items}");
        }
    }
    Ok(())
}
