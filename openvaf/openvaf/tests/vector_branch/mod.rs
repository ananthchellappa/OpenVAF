//! Vector branches (Verilog-AMS 2023, 3.12 and 5.5.2).
//!
//! `branch (a, b) br;` with a bus as a terminal declares one branch for each element:
//! `br[0]`, `br[1]`, ... "If the range of the vector branch is not specified then the
//! indexing of the vector branch shall start at 0." (3.12) An access function takes one
//! element, selected by an index that is known when the module is compiled.
//!
//! The compiled module is the one with a branch between two nets written out for every
//! element. Every test compiles such a twin first and holds it against what the rules say,
//! worked out by hand: the residual of every node and the matrix entries, of which there is
//! none between nets that no element joins. Then it compiles the module with the vector
//! branch, which has the descriptor and the numbers of its twin, bit for bit.
//!
//! - Two buses ([`flow_contributions`], [`standard_example`]): the elements join the nets
//!   of the buses by position, from left to right of each range as it is declared, and
//!   element 0 joins the leftmost nets. The standard does not say which nets correspond
//!   when the two ranges run in opposite directions; `vb_down` pins this choice.
//! - A bus and a scalar net, and a bus alone ([`scalar_and_ground`]): every element ends
//!   at the scalar net, on the side where it is written, or at the ground.
//! - A potential contribution to an element ([`potential_contributions`]) makes its flow
//!   an unknown with the name of the element: `flow(br[0])`.
//!
//! - A module with a vector branch can have instances of other modules
//!   ([`beside_an_instance`]).
//! - The bounds of the buses do not matter but for the positions of their nets, an element
//!   can be named by a path from its module, and a vector branch can be declared before its
//!   nets ([`ranges_and_names`]). A switch and noise sources on elements
//!   ([`switch_and_noise`]).
//!
//! What is not supported is refused: [`not_supported`], [`refused_in_an_instance`].

use std::collections::BTreeMap;

use camino::Utf8PathBuf;
use mini_harness::Result;

use crate::load::{osdi_str, EvalFlags, OsdiDescriptor};
use crate::{compile_and_load_modules, compiles, refusal};

/// The modules of `src`, compiled from a file of its own
fn compile(file: &str, src: &str, compact: bool) -> Result<&'static [OsdiDescriptor]> {
    let root_file = Utf8PathBuf::try_from(std::env::temp_dir())?
        .join(format!("openvaf_vector_branch_{file}_compact_{compact}.va"));
    std::fs::write(&root_file, format!("`include \"disciplines.vams\"\n{src}"))?;
    Ok(compile_and_load_modules(&root_file, compact))
}

fn module(libs: &'static [OsdiDescriptor], name: &str) -> &'static OsdiDescriptor {
    libs.iter()
        .find(|desc| unsafe { osdi_str(desc.name) } == name)
        .unwrap_or_else(|| panic!("module {name} was compiled"))
}

/// The value of the unknown `k` of the simulator in the checks (0 is the ground): a binary
/// fraction, and another one for every unknown
fn potential(k: usize) -> f64 {
    0.0625 * (k * k) as f64
}

fn close(val: f64, expected: f64) -> bool {
    (val - expected).abs() <= 1e-12 * expected.abs() + 1e-18
}

/// What a module has at the point of [`potential`]: its unknowns in the order of the
/// simulator (the ground first), the residual of every unknown but the ground, and every
/// matrix entry by the names of its unknowns. The numbers are kept as bits.
#[derive(Debug, PartialEq)]
struct Numbers {
    nodes: Vec<String>,
    residuals: Vec<(u64, u64)>,
    entries: Vec<(String, String, u64, u64)>,
}

impl Numbers {
    fn of(desc: &'static OsdiDescriptor) -> Result<Numbers> {
        let model = desc.new_model();
        model.process_params()?;
        let mut instance = model.new_instance();
        let mut sim = instance.mock_simulation(&model, desc.num_terminals, 300.0)?;
        let nodes: Vec<&str> = sim.nodes.iter().copied().collect();
        for (k, node) in nodes.iter().enumerate().skip(1) {
            sim.set_voltage(node, potential(k));
        }
        instance.eval(&model, &mut sim, EvalFlags::ANALYSIS_TRAN);
        instance.load_dae(&model, &mut sim);
        let residuals = nodes[1..]
            .iter()
            .map(|node| {
                let (resist, react) = sim.read_residual(node);
                (resist.to_bits(), react.to_bits())
            })
            .collect();
        let mut entries = Vec::new();
        for &(hi, lo) in &sim.jacobian_info {
            if hi == 0 || lo == 0 {
                continue;
            }
            let (hi, lo) = (nodes[hi as usize], nodes[lo as usize]);
            let (resist, react) = sim.read_jacobian(hi, lo);
            entries.push((hi.to_owned(), lo.to_owned(), resist.to_bits(), react.to_bits()));
        }
        Ok(Numbers { nodes: nodes.into_iter().map(str::to_owned).collect(), residuals, entries })
    }

    fn index(&self, node: &str) -> usize {
        self.nodes.iter().position(|it| it == node).unwrap_or_else(|| panic!("no node {node}"))
    }

    /// The residual of the unknown `k`, resistive and reactive
    fn residual(&self, k: usize) -> (f64, f64) {
        let (resist, react) = self.residuals[k - 1];
        (f64::from_bits(resist), f64::from_bits(react))
    }

    /// The matrix entries by the indices of their unknowns
    fn matrix(&self) -> BTreeMap<(usize, usize), (f64, f64)> {
        self.entries
            .iter()
            .map(|(hi, lo, resist, react)| {
                (
                    (self.index(hi), self.index(lo)),
                    (f64::from_bits(*resist), f64::from_bits(*react)),
                )
            })
            .collect()
    }

    /// The numbers of a twin, whose branches `br0`, `br1`, ... are the elements `br[0]`,
    /// `br[1]`, ...: with the names that the flows of the elements have
    fn with_elements(mut self) -> Numbers {
        let name = |node: &mut String| *node = element_names(node);
        self.nodes.iter_mut().for_each(name);
        self.entries.iter_mut().for_each(|(hi, lo, ..)| {
            *hi = element_names(hi);
            *lo = element_names(lo);
        });
        self
    }
}

/// `flow(br2)`, the flow of the branch `br2` of a twin, as `flow(br[2])`
fn element_names(text: &str) -> String {
    (0..4).fold(text.to_owned(), |text, k| {
        text.replace(&format!("flow(br{k})"), &format!("flow(br[{k}])"))
    })
}

/// A conductance and a source of current from the net `hi` to the net `lo`, or to the
/// ground: `I(hi, lo) <+ g*V(hi, lo) + j`
type Element = (String, Option<String>, f64, f64);

/// Holds the numbers of a module against its elements: the residual of every node is what
/// the elements at it carry, and the matrix entries are those of the elements and no other
fn holds(what: &str, numbers: &Numbers, elements: &[Element]) {
    let mut residual = vec![0.0; numbers.nodes.len()];
    let mut matrix: BTreeMap<(usize, usize), f64> = BTreeMap::new();
    for (hi, lo, g, j) in elements {
        let hi = numbers.index(hi);
        let lo = lo.as_ref().map_or(0, |lo| numbers.index(lo));
        let flow = g * (potential(hi) - potential(lo)) + j;
        residual[hi] += flow;
        residual[lo] -= flow;
        for (row, column, sign) in [(hi, hi, 1.0), (hi, lo, -1.0), (lo, hi, -1.0), (lo, lo, 1.0)] {
            if row != 0 && column != 0 {
                *matrix.entry((row, column)).or_insert(0.0) += sign * g;
            }
        }
    }
    for (k, node) in numbers.nodes.iter().enumerate().skip(1) {
        let (resist, react) = numbers.residual(k);
        assert!(
            close(resist, residual[k]),
            "{what}: the residual of {node} is {resist:e}, the elements carry {:e}",
            residual[k]
        );
        assert_eq!(react, 0.0, "{what}: the reactive residual of {node}");
    }
    let found = numbers.matrix();
    let name = |&(row, column): &(usize, usize)| {
        format!("({}, {})", numbers.nodes[row], numbers.nodes[column])
    };
    assert_eq!(
        found.keys().map(name).collect::<Vec<_>>(),
        matrix.keys().map(name).collect::<Vec<_>>(),
        "{what}: the matrix entries are those of the elements"
    );
    for (entry, g) in &matrix {
        let (resist, react) = found[entry];
        assert!(close(resist, *g), "{what}: {} is {resist:e}, expected {g:e}", name(entry));
        assert_eq!(react, 0.0, "{what}: the reactive part of {}", name(entry));
    }
}

fn bit(bus: &str, index: i32) -> String {
    format!("{bus}[{index}]")
}

/// A module with vector branches that was held against its twin: how it was compiled,
/// its descriptor and its numbers
type Checked = (String, &'static OsdiDescriptor, Numbers);

/// Compiles the twins and then the modules with vector branches, with `-s` and without.
/// Each twin `<name>_ref` holds against the elements of `<name>`, and `<name>` has the
/// descriptor and the numbers of its twin.
fn twins(
    file: &str,
    twin_src: &str,
    src: &str,
    cases: &[(&str, Vec<Element>)],
) -> Result<Vec<Checked>> {
    let mut checked = Vec::new();
    for compact in [false, true] {
        let twin_libs = compile(&format!("{file}_ref"), twin_src, compact)?;
        assert_eq!(twin_libs.len(), cases.len(), "compact={compact}");
        let mut expected = Vec::new();
        for (name, elements) in cases {
            let what = format!("{name}_ref compact={compact}");
            let twin = module(twin_libs, &format!("{name}_ref"));
            let numbers = Numbers::of(twin)?;
            holds(&what, &numbers, elements);
            expected.push((twin, numbers));
        }

        let libs = compile(file, src, compact)?;
        assert_eq!(libs.len(), cases.len(), "compact={compact}");
        for ((name, elements), (twin, twin_numbers)) in cases.iter().zip(expected) {
            let what = format!("{name} compact={compact}");
            let desc = module(libs, name);
            // nodes, matrix entries and their flags
            assert_eq!(format!("{desc:?}"), format!("{twin:?}"), "{what}");
            let numbers = Numbers::of(desc)?;
            holds(&what, &numbers, elements);
            assert_eq!(numbers, twin_numbers, "{what}");
            checked.push((what, desc, numbers));
        }
    }
    Ok(checked)
}

// `I(br[i]) <+ g*(i + 1)*V(br[i])` in a loop on a genvar, between two buses of four nets:
// a bank of four conductances. Element i joins `a[i]` and `b[i]`: the residual at `a[i]` is
// g*(i + 1)*V(a[i], b[i]), that at `b[i]` its negative, and the matrix has entries between
// `a[i]` and `b[i]` and no other.
pub fn flow_contributions() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    const TWIN: &str = r#"
module vb_res_ref(a, b);
    inout [0:3] a, b;
    electrical [0:3] a, b;
    parameter real g = 1m;
    branch (a[0], b[0]) br0;
    branch (a[1], b[1]) br1;
    branch (a[2], b[2]) br2;
    branch (a[3], b[3]) br3;
    analog begin
        I(br0) <+ g*1*V(br0);
        I(br1) <+ g*2*V(br1);
        I(br2) <+ g*3*V(br2);
        I(br3) <+ g*4*V(br3);
    end
endmodule
"#;
    const SRC: &str = r#"
module vb_res(a, b);
    inout [0:3] a, b;
    electrical [0:3] a, b;
    parameter real g = 1m;
    genvar i;
    branch (a, b) br;
    analog begin
        for (i = 0; i < 4; i = i + 1)
            I(br[i]) <+ g*(i + 1)*V(br[i]);
    end
endmodule
"#;
    let elements: Vec<Element> =
        (0..4).map(|i| (bit("a", i), Some(bit("b", i)), 1e-3 * f64::from(i + 1), 0.0)).collect();
    // eight terminals in the order of the ports, and no other unknown: a vector branch
    // adds no node. 16 matrix entries, four for each element.
    for (what, desc, numbers) in twins("res", TWIN, SRC, &[("vb_res", elements)])? {
        assert_eq!((desc.num_terminals, desc.num_nodes), (8, 8), "{what}");
        let nodes = ["gnd", "a[0]", "a[1]", "a[2]", "a[3]", "b[0]", "b[1]", "b[2]", "b[3]"];
        assert_eq!(numbers.nodes, nodes, "{what}");
        assert_eq!(numbers.entries.len(), 16, "{what}");
        // 1, 2, 3 and 4 mS, and the potentials of a[i] and b[i] are 1.5 + i/2 apart
        for i in 0..4 {
            let (a, b) = (numbers.index(&bit("a", i)), numbers.index(&bit("b", i)));
            let expected = -1e-3 * f64::from(i + 1) * (1.5 + 0.5 * f64::from(i));
            let (at_a, at_b) = (numbers.residual(a).0, numbers.residual(b).0);
            assert!(close(at_a, expected), "{what} at a[{i}]: {at_a:e}");
            assert!(close(at_b, -expected), "{what} at b[{i}]: {at_b:e}");
        }
    }
    Ok(())
}

// The example of 3.12: `electrical [3:5]a; electrical [1:3]b; branch (a,b) br1;`. "Branch
// br1 is of size 3 and can be indexed from 0 to 2": `br1[0]` joins `a[3]` and `b[1]`,
// `br1[2]` joins `a[5]` and `b[3]`. A source of current in every element tells its
// direction: from the net of the first terminal to that of the second.
//
// `vb_down` has a bus that runs the other way. The standard does not say which nets
// correspond then. The elements join the nets by position, from left to right of each
// range as it is declared: `bd[0]` joins `p[0]` and `q[2]`, `bd[2]` joins `p[2]` and `q[0]`.
pub fn standard_example() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    const TWIN: &str = r#"
module vb_std_ref(a, b);
    inout [3:5] a;
    inout [1:3] b;
    electrical [3:5] a;
    electrical [1:3] b;
    branch (a[3], b[1]) br1_0;
    branch (a[4], b[2]) br1_1;
    branch (a[5], b[3]) br1_2;
    analog begin
        I(br1_0) <+ 1m*V(br1_0) + 1u;
        I(br1_1) <+ 2m*V(br1_1) + 2u;
        I(br1_2) <+ 4m*V(br1_2) + 4u;
    end
endmodule

module vb_down_ref(p, q);
    inout [0:2] p;
    inout [2:0] q;
    electrical [0:2] p;
    electrical [2:0] q;
    branch (p[0], q[2]) bd_0;
    branch (p[1], q[1]) bd_1;
    branch (p[2], q[0]) bd_2;
    analog begin
        I(bd_0) <+ 1m*V(bd_0) + 1u;
        I(bd_1) <+ 2m*V(bd_1) + 2u;
        I(bd_2) <+ 4m*V(bd_2) + 4u;
    end
endmodule
"#;
    const SRC: &str = r#"
module vb_std(a, b);
    inout [3:5] a;
    inout [1:3] b;
    electrical [3:5] a;
    electrical [1:3] b;
    branch (a, b) br1;
    analog begin
        I(br1[0]) <+ 1m*V(br1[0]) + 1u;
        I(br1[1]) <+ 2m*V(br1[1]) + 2u;
        I(br1[2]) <+ 4m*V(br1[2]) + 4u;
    end
endmodule

module vb_down(p, q);
    inout [0:2] p;
    inout [2:0] q;
    electrical [0:2] p;
    electrical [2:0] q;
    branch (p, q) bd;
    analog begin
        I(bd[0]) <+ 1m*V(bd[0]) + 1u;
        I(bd[1]) <+ 2m*V(bd[1]) + 2u;
        I(bd[2]) <+ 4m*V(bd[2]) + 4u;
    end
endmodule
"#;
    // element k has 2^k mS and 2^k uA
    let element = |k: i32, hi: String, lo: String| -> Element {
        let weight = f64::from(1 << k);
        (hi, Some(lo), 1e-3 * weight, 1e-6 * weight)
    };
    let std = (0..3).map(|k| element(k, bit("a", 3 + k), bit("b", 1 + k))).collect();
    let down = (0..3).map(|k| element(k, bit("p", k), bit("q", 2 - k))).collect();
    twins("std", TWIN, SRC, &[("vb_std", std), ("vb_down", down)])?;
    Ok(())
}

// A bus and a scalar net: one element for each net of the bus, and each ends at the scalar
// net, on the side where it is written (`vb_star`, `vb_star_rev`). A bus alone: each
// element goes to the ground (`vb_gnd`). A source of current in every element tells its
// direction. The flows of the elements add up at the scalar net.
pub fn scalar_and_ground() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    const TWIN: &str = r#"
module vb_star_ref(a, c);
    inout [0:3] a;
    inout c;
    electrical [0:3] a;
    electrical c;
    parameter real g = 1m;
    branch (a[0], c) bs0;
    branch (a[1], c) bs1;
    branch (a[2], c) bs2;
    branch (a[3], c) bs3;
    analog begin
        I(bs0) <+ g*1*V(bs0) + 1u*1;
        I(bs1) <+ g*2*V(bs1) + 1u*2;
        I(bs2) <+ g*3*V(bs2) + 1u*3;
        I(bs3) <+ g*4*V(bs3) + 1u*4;
    end
endmodule

module vb_star_rev_ref(a, c);
    inout [0:3] a;
    inout c;
    electrical [0:3] a;
    electrical c;
    parameter real g = 1m;
    branch (c, a[0]) bt0;
    branch (c, a[1]) bt1;
    branch (c, a[2]) bt2;
    branch (c, a[3]) bt3;
    analog begin
        I(bt0) <+ g*1*V(bt0) + 1u*1;
        I(bt1) <+ g*2*V(bt1) + 1u*2;
        I(bt2) <+ g*3*V(bt2) + 1u*3;
        I(bt3) <+ g*4*V(bt3) + 1u*4;
    end
endmodule

module vb_gnd_ref(a);
    inout [0:3] a;
    electrical [0:3] a;
    parameter real g = 1m;
    branch (a[0]) bg0;
    branch (a[1]) bg1;
    branch (a[2]) bg2;
    branch (a[3]) bg3;
    analog begin
        I(bg0) <+ g*1*V(bg0) + 1u*1;
        I(bg1) <+ g*2*V(bg1) + 1u*2;
        I(bg2) <+ g*3*V(bg2) + 1u*3;
        I(bg3) <+ g*4*V(bg3) + 1u*4;
    end
endmodule
"#;
    const SRC: &str = r#"
module vb_star(a, c);
    inout [0:3] a;
    inout c;
    electrical [0:3] a;
    electrical c;
    parameter real g = 1m;
    genvar i;
    branch (a, c) bs;
    analog begin
        for (i = 0; i < 4; i = i + 1)
            I(bs[i]) <+ g*(i + 1)*V(bs[i]) + 1u*(i + 1);
    end
endmodule

module vb_star_rev(a, c);
    inout [0:3] a;
    inout c;
    electrical [0:3] a;
    electrical c;
    parameter real g = 1m;
    genvar i;
    branch (c, a) bt;
    analog begin
        for (i = 0; i < 4; i = i + 1)
            I(bt[i]) <+ g*(i + 1)*V(bt[i]) + 1u*(i + 1);
    end
endmodule

module vb_gnd(a);
    inout [0:3] a;
    electrical [0:3] a;
    parameter real g = 1m;
    genvar i;
    branch (a) bg;
    analog begin
        for (i = 0; i < 4; i = i + 1)
            I(bg[i]) <+ g*(i + 1)*V(bg[i]) + 1u*(i + 1);
    end
endmodule
"#;
    // element i has i + 1 mS and i + 1 uA
    let element = |i: i32, hi: String, lo: Option<String>| -> Element {
        let weight = f64::from(i + 1);
        (hi, lo, 1e-3 * weight, 1e-6 * weight)
    };
    let c = || "c".to_owned();
    let star = (0..4).map(|i| element(i, bit("a", i), Some(c()))).collect();
    let star_rev = (0..4).map(|i| element(i, c(), Some(bit("a", i)))).collect();
    let gnd = (0..4).map(|i| element(i, bit("a", i), None)).collect();
    let cases = [("vb_star", star), ("vb_star_rev", star_rev), ("vb_gnd", gnd)];
    for (what, _, numbers) in twins("star", TWIN, SRC, &cases)? {
        let matrix = numbers.matrix();
        if what.starts_with("vb_gnd ") {
            // nothing between two nets of the bus
            assert_eq!(matrix.len(), 4, "{what}");
            continue;
        }
        // 10 mS at the scalar net, and nothing between two nets of the bus
        let c = numbers.index("c");
        assert!(close(matrix[&(c, c)].0, 10e-3), "{what}: {:e}", matrix[&(c, c)].0);
        assert_eq!(matrix.len(), 13, "{what}");
        let (a0, a1) = (numbers.index("a[0]"), numbers.index("a[1]"));
        assert!(!matrix.contains_key(&(a0, a1)), "{what}");
    }
    Ok(())
}

// `V(br[i]) <+ 0.25*(i + 1) + r*I(br[i])` in a loop: four sources of voltage with a
// resistance in series. The flow of every element is an unknown of the module, named
// after the element: `flow(br[0])` to `flow(br[3])`, behind the terminals. The flow of
// element i leaves `a[i]` and enters `b[i]`, and its equation is that of the element.
pub fn potential_contributions() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    const TWIN: &str = r#"
module vb_vsrc_ref(a, b);
    inout [0:3] a, b;
    electrical [0:3] a, b;
    parameter real r = 1k;
    branch (a[0], b[0]) br0;
    branch (a[1], b[1]) br1;
    branch (a[2], b[2]) br2;
    branch (a[3], b[3]) br3;
    analog begin
        V(br0) <+ 0.25*1 + r*I(br0);
        V(br1) <+ 0.25*2 + r*I(br1);
        V(br2) <+ 0.25*3 + r*I(br2);
        V(br3) <+ 0.25*4 + r*I(br3);
    end
endmodule
"#;
    const SRC: &str = r#"
module vb_vsrc(a, b);
    inout [0:3] a, b;
    electrical [0:3] a, b;
    parameter real r = 1k;
    genvar i;
    branch (a, b) br;
    analog begin
        for (i = 0; i < 4; i = i + 1)
            V(br[i]) <+ 0.25*(i + 1) + r*I(br[i]);
    end
endmodule
"#;
    const NODES: [&str; 13] = [
        "gnd",
        "a[0]",
        "a[1]",
        "a[2]",
        "a[3]",
        "b[0]",
        "b[1]",
        "b[2]",
        "b[3]",
        "flow(br[0])",
        "flow(br[1])",
        "flow(br[2])",
        "flow(br[3])",
    ];
    // the unknowns, the residuals and the matrix of the four sources
    let check = |what: &str, desc: &'static OsdiDescriptor, numbers: &Numbers| {
        assert_eq!((desc.num_terminals, desc.num_nodes), (8, 12), "{what}");
        assert_eq!(numbers.nodes, NODES, "{what}");
        let mut matrix = numbers.matrix();
        for i in 0..4 {
            let (a, b, flow) = (1 + i, 5 + i, 9 + i);
            let current = potential(flow);
            // the flow of the element leaves a[i] and enters b[i]
            assert_eq!(numbers.residual(a), (current, 0.0), "{what}: at a[{i}]");
            assert_eq!(numbers.residual(b), (-current, 0.0), "{what}: at b[{i}]");
            // 0.25*(i + 1) + r*I(br[i]) - V(br[i])
            let equation = 0.25 * (i + 1) as f64 + 1e3 * current - (potential(a) - potential(b));
            let (resist, react) = numbers.residual(flow);
            assert!(close(resist, equation), "{what}: the equation of br[{i}] is {resist:e}");
            assert_eq!(react, 0.0, "{what}: the equation of br[{i}]");
            for (row, column, expected) in [
                (a, flow, 1.0),
                (b, flow, -1.0),
                (flow, a, -1.0),
                (flow, b, 1.0),
                (flow, flow, 1e3),
            ] {
                let entry = matrix.remove(&(row, column));
                assert_eq!(
                    entry,
                    Some((expected, 0.0)),
                    "{what}: ({}, {})",
                    NODES[row],
                    NODES[column]
                );
            }
        }
        assert!(matrix.is_empty(), "{what}: more matrix entries than those of the elements");
    };

    for compact in [false, true] {
        let twin = module(compile("vsrc_ref", TWIN, compact)?, "vb_vsrc_ref");
        let twin_numbers = Numbers::of(twin)?.with_elements();
        check(&format!("vb_vsrc_ref compact={compact}"), twin, &twin_numbers);

        let desc = module(compile("vsrc", SRC, compact)?, "vb_vsrc");
        let numbers = Numbers::of(desc)?;
        check(&format!("vb_vsrc compact={compact}"), desc, &numbers);
        // nodes, matrix entries and their flags
        assert_eq!(format!("{desc:?}"), element_names(&format!("{twin:?}")), "compact={compact}");
        assert_eq!(numbers, twin_numbers, "compact={compact}");
    }
    Ok(())
}

// A module with a vector branch and an instance of another module, which has none. The
// instance is flattened as text into the module, and the vector branch of the module is
// what it is without the instance: `br[0]` joins `a[0]` and `b[0]`, `br[1]` joins `a[1]`
// and `b[1]`, and the conductance of the instance is between `a[0]` and `b[1]`.
pub fn beside_an_instance() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    const CELL: &str = r#"
module vb_cell(p, n);
    inout p, n;
    electrical p, n;
    analog I(p, n) <+ 1m*V(p, n) + 1u;
endmodule
"#;
    const TWIN: &str = r#"
module vb_host_ref(a, b);
    inout [0:1] a, b;
    electrical [0:1] a, b;
    branch (a[0], b[0]) br0;
    branch (a[1], b[1]) br1;
    vb_cell x1(a[0], b[1]);
    analog begin
        I(br0) <+ 2m*V(br0) + 2u;
        I(br1) <+ 4m*V(br1) + 4u;
    end
endmodule
"#;
    const SRC: &str = r#"
module vb_host(a, b);
    inout [0:1] a, b;
    electrical [0:1] a, b;
    branch (a, b) br;
    vb_cell x1(a[0], b[1]);
    analog begin
        I(br[0]) <+ 2m*V(br[0]) + 2u;
        I(br[1]) <+ 4m*V(br[1]) + 4u;
    end
endmodule
"#;
    let elements: [Element; 3] = [
        (bit("a", 0), Some(bit("b", 0)), 2e-3, 2e-6),
        (bit("a", 1), Some(bit("b", 1)), 4e-3, 4e-6),
        (bit("a", 0), Some(bit("b", 1)), 1e-3, 1e-6),
    ];
    for compact in [false, true] {
        let twin_libs = compile("host_ref", &format!("{CELL}{TWIN}"), compact)?;
        assert_eq!(twin_libs.len(), 2, "compact={compact}");
        let twin = module(twin_libs, "vb_host_ref");
        let twin_numbers = Numbers::of(twin)?;
        holds(&format!("vb_host_ref compact={compact}"), &twin_numbers, &elements);

        let libs = compile("host", &format!("{CELL}{SRC}"), compact)?;
        assert_eq!(libs.len(), 2, "compact={compact}");
        let desc = module(libs, "vb_host");
        let what = format!("vb_host compact={compact}");
        // nodes, matrix entries and their flags
        assert_eq!(format!("{desc:?}"), format!("{twin:?}"), "{what}");
        let numbers = Numbers::of(desc)?;
        holds(&what, &numbers, &elements);
        assert_eq!(numbers, twin_numbers, "{what}");
    }
    Ok(())
}

// The bounds of the buses do not matter but for the positions of their nets, counted from
// the left of each range as it is declared: negative bounds in opposite directions
// (`vb_neg`: `br[0]` joins `a[-2]` and `b[1]`), buses of one net (`vb_one`), eight elements
// (`vb_wide`: `br[0]` joins `a[7]` and `b[10]`). The unnamed branch between the nets of an
// element is beside the element: the flows of both add at the two nets (`vb_unnamed`). A
// path from the module names an element (`vb_path`). A vector branch can be declared
// before its nets, with attributes (`vb_early`: `bn[0]` joins `n[3]` and `c`). A source of
// current in every element tells its direction.
pub fn ranges_and_names() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    const TWIN: &str = r#"
module vb_neg_ref(a, b);
    inout [-2:1] a;
    inout [1:-2] b;
    electrical [-2:1] a;
    electrical [1:-2] b;
    branch (a[-2], b[1]) br0;
    branch (a[-1], b[0]) br1;
    branch (a[0], b[-1]) br2;
    branch (a[1], b[-2]) br3;
    analog begin
        I(br0) <+ 1m*1*V(br0) + 1u*1;
        I(br1) <+ 1m*2*V(br1) + 1u*2;
        I(br2) <+ 1m*3*V(br2) + 1u*3;
        I(br3) <+ 1m*4*V(br3) + 1u*4;
    end
endmodule

module vb_one_ref(a, b);
    inout [5:5] a, b;
    electrical [5:5] a, b;
    branch (a[5], b[5]) br0;
    analog I(br0) <+ 3m*V(br0) + 3u;
endmodule

module vb_wide_ref(a, b);
    inout [7:0] a;
    inout [10:17] b;
    electrical [7:0] a;
    electrical [10:17] b;
    branch (a[7], b[10]) br0;
    branch (a[6], b[11]) br1;
    branch (a[5], b[12]) br2;
    branch (a[4], b[13]) br3;
    branch (a[3], b[14]) br4;
    branch (a[2], b[15]) br5;
    branch (a[1], b[16]) br6;
    branch (a[0], b[17]) br7;
    analog begin
        I(br0) <+ 1m*1*V(br0) + 1u*1;
        I(br1) <+ 1m*2*V(br1) + 1u*2;
        I(br2) <+ 1m*3*V(br2) + 1u*3;
        I(br3) <+ 1m*4*V(br3) + 1u*4;
        I(br4) <+ 1m*5*V(br4) + 1u*5;
        I(br5) <+ 1m*6*V(br5) + 1u*6;
        I(br6) <+ 1m*7*V(br6) + 1u*7;
        I(br7) <+ 1m*8*V(br7) + 1u*8;
    end
endmodule

module vb_unnamed_ref(a, b);
    inout [0:2] a, b;
    electrical [0:2] a, b;
    branch (a[0], b[0]) br0;
    branch (a[1], b[1]) br1;
    branch (a[2], b[2]) br2;
    analog begin
        I(br0) <+ 1m*1*V(br0);
        I(br1) <+ 1m*2*V(br1);
        I(br2) <+ 1m*3*V(br2);
        I(a[1], b[1]) <+ 5m*V(a[1], b[1]) + 5u;
    end
endmodule

module vb_path_ref(a, b);
    inout [0:2] a, b;
    electrical [0:2] a, b;
    branch (a[0], b[0]) br0;
    branch (a[1], b[1]) br1;
    branch (a[2], b[2]) br2;
    analog begin
        I(vb_path_ref.br0) <+ 1m*1*V(vb_path_ref.br0) + 1u*1;
        I(vb_path_ref.br1) <+ 1m*2*V(vb_path_ref.br1) + 1u*2;
        I(vb_path_ref.br2) <+ 1m*3*V(vb_path_ref.br2) + 1u*3;
    end
endmodule

module vb_early_ref(a, b, n, c);
    (* desc = "bank" *) branch (a[0], b[0]) br0;
    (* desc = "bank" *) branch (a[1], b[1]) br1;
    branch (n[3], c) bn0;
    branch (n[2], c) bn1;
    branch (n[1], c) bn2;
    branch (n[0], c) bn3;
    inout [0:1] a, b;
    inout [3:0] n;
    inout c;
    electrical [0:1] a, b;
    electrical [3:0] n;
    electrical c;
    analog begin
        I(br0) <+ 1m*1*V(br0) + 1u*1;
        I(br1) <+ 1m*2*V(br1) + 1u*2;
        I(bn0) <+ 1m*3*V(bn0) + 1u*3;
        I(bn1) <+ 1m*4*V(bn1) + 1u*4;
        I(bn2) <+ 1m*5*V(bn2) + 1u*5;
        I(bn3) <+ 1m*6*V(bn3) + 1u*6;
    end
endmodule
"#;
    const SRC: &str = r#"
module vb_neg(a, b);
    inout [-2:1] a;
    inout [1:-2] b;
    electrical [-2:1] a;
    electrical [1:-2] b;
    genvar i;
    branch (a, b) br;
    analog begin
        for (i = 0; i < 4; i = i + 1)
            I(br[i]) <+ 1m*(i + 1)*V(br[i]) + 1u*(i + 1);
    end
endmodule

module vb_one(a, b);
    inout [5:5] a, b;
    electrical [5:5] a, b;
    branch (a, b) br;
    analog I(br[0]) <+ 3m*V(br[0]) + 3u;
endmodule

module vb_wide(a, b);
    inout [7:0] a;
    inout [10:17] b;
    electrical [7:0] a;
    electrical [10:17] b;
    genvar i;
    branch (a, b) br;
    analog begin
        for (i = 0; i < 8; i = i + 1)
            I(br[i]) <+ 1m*(i + 1)*V(br[i]) + 1u*(i + 1);
    end
endmodule

module vb_unnamed(a, b);
    inout [0:2] a, b;
    electrical [0:2] a, b;
    genvar i;
    branch (a, b) br;
    analog begin
        for (i = 0; i < 3; i = i + 1)
            I(br[i]) <+ 1m*(i + 1)*V(br[i]);
        I(a[1], b[1]) <+ 5m*V(a[1], b[1]) + 5u;
    end
endmodule

module vb_path(a, b);
    inout [0:2] a, b;
    electrical [0:2] a, b;
    genvar i;
    branch (a, b) br;
    analog begin
        for (i = 0; i < 2; i = i + 1)
            I(vb_path.br[i]) <+ 1m*(i + 1)*V(vb_path.br[i]) + 1u*(i + 1);
        I(vb_path.br[2]) <+ 1m*3*V(vb_path.br[2]) + 1u*3;
    end
endmodule

module vb_early(a, b, n, c);
    (* desc = "bank" *) branch (a, b) br;
    branch (n, c) bn;
    inout [0:1] a, b;
    inout [3:0] n;
    inout c;
    electrical [0:1] a, b;
    electrical [3:0] n;
    electrical c;
    genvar i;
    analog begin
        for (i = 0; i < 2; i = i + 1)
            I(br[i]) <+ 1m*(i + 1)*V(br[i]) + 1u*(i + 1);
        for (i = 0; i < 4; i = i + 1)
            I(bn[i]) <+ 1m*(i + 3)*V(bn[i]) + 1u*(i + 3);
    end
endmodule
"#;
    // an element with `weight` mS and `weight` uA
    let element = |weight: i32, hi: String, lo: String| -> Element {
        (hi, Some(lo), 1e-3 * f64::from(weight), 1e-6 * f64::from(weight))
    };
    let neg = (0..4).map(|k| element(k + 1, bit("a", k - 2), bit("b", 1 - k))).collect();
    let one = vec![element(3, bit("a", 5), bit("b", 5))];
    let wide = (0..8).map(|k| element(k + 1, bit("a", 7 - k), bit("b", 10 + k))).collect();
    let mut unnamed: Vec<Element> =
        (0..3).map(|k| (bit("a", k), Some(bit("b", k)), 1e-3 * f64::from(k + 1), 0.0)).collect();
    unnamed.push(element(5, bit("a", 1), bit("b", 1)));
    let path = (0..3).map(|k| element(k + 1, bit("a", k), bit("b", k))).collect();
    let mut early: Vec<Element> =
        (0..2).map(|k| element(k + 1, bit("a", k), bit("b", k))).collect();
    early.extend((0..4).map(|k| element(k + 3, bit("n", 3 - k), "c".to_owned())));
    let cases = [
        ("vb_neg", neg),
        ("vb_one", one),
        ("vb_wide", wide),
        ("vb_unnamed", unnamed),
        ("vb_path", path),
        ("vb_early", early),
    ];
    for (what, desc, numbers) in twins("ranges", TWIN, SRC, &cases)? {
        // no unknown but the terminals
        assert_eq!(desc.num_terminals, desc.num_nodes, "{what}");
        if what.starts_with("vb_wide ") {
            // 32 matrix entries, four for each element: none between nets that no element
            // joins
            assert_eq!(numbers.entries.len(), 32, "{what}");
        }
    }
    Ok(())
}

// A flow and a potential contribution to one element, each under an `if`, make the element
// a switch: its flow is an unknown (`flow(br[0])`, `flow(br[2])`). Noise sources on
// elements are between the nets of the elements. The twins have branches with the names of
// the elements, written as escaped identifiers: the modules have their descriptors and
// their numbers, with `-s` and without.
pub fn switch_and_noise() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    const TWIN: &str = r#"
module vb_switch_ref(a, b, c);
    inout [0:2] a, b;
    inout c;
    electrical [0:2] a, b;
    electrical c;
    branch (a[0], b[0]) \br[0] ;
    branch (a[1], b[1]) \br[1] ;
    branch (a[2], b[2]) \br[2] ;
    analog begin
        if (V(c) > 0.5)
            I(\br[0] ) <+ 1m*V(\br[0] );
        else
            V(\br[0] ) <+ 0.0;
        if (V(c) > 0.5)
            V(\br[2] ) <+ 10*I(\br[2] );
        else
            I(\br[2] ) <+ 0.0;
        I(\br[1] ) <+ 1m*V(\br[1] );
    end
endmodule

module vb_noise_ref(a, b);
    inout [0:1] a, b;
    electrical [0:1] a, b;
    branch (a[0], b[0]) \br[0] ;
    branch (a[1], b[1]) \br[1] ;
    analog begin
        I(\br[0] ) <+ 1m*V(\br[0] ) + white_noise(4e-21, "thermal0");
        I(\br[1] ) <+ 2m*V(\br[1] ) + flicker_noise(1e-12, 1.0, "fl1");
    end
endmodule
"#;
    const SRC: &str = r#"
module vb_switch(a, b, c);
    inout [0:2] a, b;
    inout c;
    electrical [0:2] a, b;
    electrical c;
    branch (a, b) br;
    analog begin
        if (V(c) > 0.5)
            I(br[0]) <+ 1m*V(br[0]);
        else
            V(br[0]) <+ 0.0;
        if (V(c) > 0.5)
            V(br[2]) <+ 10*I(br[2]);
        else
            I(br[2]) <+ 0.0;
        I(br[1]) <+ 1m*V(br[1]);
    end
endmodule

module vb_noise(a, b);
    inout [0:1] a, b;
    electrical [0:1] a, b;
    branch (a, b) br;
    analog begin
        I(br[0]) <+ 1m*V(br[0]) + white_noise(4e-21, "thermal0");
        I(br[1]) <+ 2m*V(br[1]) + flicker_noise(1e-12, 1.0, "fl1");
    end
endmodule
"#;
    for compact in [false, true] {
        let twin_libs = compile("switch_ref", TWIN, compact)?;
        let libs = compile("switch", SRC, compact)?;
        assert_eq!((twin_libs.len(), libs.len()), (2, 2), "compact={compact}");
        for name in ["vb_switch", "vb_noise"] {
            let what = format!("{name} compact={compact}");
            let twin = module(twin_libs, &format!("{name}_ref"));
            let desc = module(libs, name);
            // nodes, matrix entries and their flags, noise sources
            assert_eq!(format!("{desc:?}"), format!("{twin:?}"), "{what}");
            assert_eq!(Numbers::of(desc)?, Numbers::of(twin)?, "{what}");
        }

        // the flows of the two elements that switch are unknowns, behind the terminals
        let switch = module(libs, "vb_switch");
        let numbers = Numbers::of(switch)?;
        assert_eq!((switch.num_terminals, switch.num_nodes), (7, 9), "compact={compact}");
        let mut flows: Vec<&str> = numbers.nodes[8..].iter().map(String::as_str).collect();
        flows.sort_unstable();
        assert_eq!(flows, ["flow(br[0])", "flow(br[2])"], "compact={compact}");
        // each source of noise is between the nets of its element
        let noise = format!("{:?}", module(libs, "vb_noise"));
        for source in ["noise \"thermal0\" (a[0], b[0])", "noise \"fl1\" (a[1], b[1])"] {
            assert_eq!(noise.matches(source).count(), 1, "compact={compact} {source}: {noise}");
        }
        assert_eq!(noise.matches("noise \"").count(), 2, "compact={compact}: {noise}");
    }
    Ok(())
}

// What is not supported is refused, with `-s` and without: a range on the name of the
// branch, a part of a bus as a terminal (`a[1:2]`, `a[0+:2]`, `a[3-:2]`), a bit that a
// constant expression selects, a bus of an instance as a terminal, and the branch of a
// bus port. This is what the compiler does without vector branches as well: none of these
// starts to compile with them. What the compiler says of each form, and how many errors
// that is, is held in `vector_branch_not_supported` of hir/tests/data_tests.rs.
pub fn not_supported() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    let cases = [
        "branch (a, b) br[0:3];\nanalog I(br[0]) <+ 1m*V(br[0]);",
        "branch (a[1:2], b[1:2]) br;\nanalog I(br[0]) <+ 1m*V(br[0]);",
        "branch (a[0+:2], b[0+:2]) br;\nanalog I(br[0]) <+ 1m*V(br[0]);",
        "branch (a[3-:2], b[3-:2]) br;\nanalog I(br[0]) <+ 1m*V(br[0]);",
        "branch (a[2-1], b[0]) s;\nanalog I(s) <+ 1m*V(s);",
        "vb_leaf x1(a[0], b[0]);\nbranch (x1.w, v) br;\nanalog I(br[0]) <+ 1m*V(br[0]);",
        "vb_leaf x1(a[0], b[0]);\nbranch (x1.w, b[1]) br;\nanalog I(br[0]) <+ 1m*V(br[0]);",
        "branch (<a>) pa;\nanalog I(b[0]) <+ 1m*V(b[0]);",
    ];
    let src = |items: &str| {
        format!(
            r#"`include "disciplines.vams"
module vb_leaf(p, q);
    inout p, q;
    electrical p, q;
    electrical [0:1] w;
    analog begin
        I(p, w[0]) <+ 1m*V(p, w[0]);
        I(w[0], w[1]) <+ 1m*V(w[0], w[1]);
        I(w[1], q) <+ 1m*V(w[1], q);
    end
endmodule

module vb_top(a, b);
    inout [0:3] a, b;
    electrical [0:3] a, b;
    electrical [0:1] v;
    {items}
endmodule
"#
        )
    };
    let mut wrong = Vec::new();
    for compact in [true, false] {
        for (k, items) in cases.iter().enumerate() {
            let root_file = Utf8PathBuf::try_from(std::env::temp_dir())?
                .join(format!("openvaf_vector_branch_not_supported_{k}_{compact}.va"));
            std::fs::write(&root_file, src(items))?;
            let accepted = std::panic::catch_unwind(|| {
                refusal(&root_file, compact).is_none() && compiles(&root_file, compact)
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

// A module with a vector branch that another module has an instance of: the terminals of
// the branch are bus ports, which the instance connects to nets of the other module. Such
// an instance is not supported. It is refused at the instantiation, once, with the branch
// and its module, and no library is written. It is not compiled with the nets of the wrong
// bits: here the port `a` is connected to `a[1:0]`, so `br[0]` of the instance would join
// `a[1]` and `b[0]`, and the module has a bus `a` of its own.
pub fn refused_in_an_instance() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    const SRC: &str = r#"`include "disciplines.vams"
module vb_leaf(a, b);
    inout [0:1] a, b;
    electrical [0:1] a, b;
    branch (a, b) br;
    analog begin
        I(br[0]) <+ 1m*V(br[0]);
        I(br[1]) <+ 2m*V(br[1]);
    end
endmodule

module vb_top(a, b);
    inout [0:1] a, b;
    electrical [0:1] a, b;
    vb_leaf x1(a[1:0], b);
endmodule
"#;
    for compact in [true, false] {
        let root_file = Utf8PathBuf::try_from(std::env::temp_dir())?
            .join(format!("openvaf_vector_branch_instance_{compact}.va"));
        std::fs::write(&root_file, SRC)?;
        let lib_file = root_file.with_extension("osdi");
        let _ = std::fs::remove_file(&lib_file);
        let said = refusal(&root_file, compact).unwrap_or_else(|| {
            panic!("compact={compact}: the instance of vb_leaf is not refused at the instantiation")
        });
        let what = format!("compact={compact}: {said}");
        assert!(said.contains("vector branch"), "{what}");
        assert!(said.contains("'br'") && said.contains("'vb_leaf'"), "{what}");
        assert!(said.contains("not supported"), "{what}");
        assert_eq!(said.matches("-->").count(), 1, "{what}");
        let line =
            1 + SRC.lines().position(|line| line.trim() == "vb_leaf x1(a[1:0], b);").unwrap();
        assert!(said.contains(&format!("--> {root_file}:{line}:")), "{what}");
        assert!(!lib_file.exists(), "{what}");
    }
    Ok(())
}
