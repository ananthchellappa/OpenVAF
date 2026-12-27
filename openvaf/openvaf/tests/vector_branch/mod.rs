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
//! - The rest of the declaration (Syntax 3-9): a part of a bus as a terminal, a bit that a
//!   constant expression selects, and a range on the name of the branch, whose leftmost
//!   index names the leftmost pair of nets ([`part_and_named_range`],
//!   [`declaration_forms`]). The bounds of a part are constant integer expressions, as a
//!   terminal of a branch and at the port of an instance ([`part_bounds_by_operators`],
//!   [`part_bounds_at_a_port`]). The other constants of a port expression have the same
//!   operators: the index of a bit ([`bit_index_at_a_port`],
//!   [`bit_index_at_a_port_of_a_loop`]) and the replication constant
//!   ([`replication_constant_by_operators`]).
//! - The branch of a bus port (3.12.1) is a vector branch: one port branch for each bit of
//!   the port, and the flow of an element is the flow into that bit
//!   ([`port_branch_of_a_bus_port`]). An element of such a branch of an instance that only
//!   a path reads ([`port_branch_element_by_a_path`]).
//!
//! - A module with a vector branch as the module of an instance: the instance is what its
//!   declarations and statements are in the module that has it, on the nets that its ports
//!   are connected to. A terminal that is a bus port is a part of the bus that the port is
//!   connected to ([`in_an_instance`], [`in_an_instance_sizes`], [`potential_in_an_instance`]),
//!   or, where the nets are not a part of one bus, a bus of the instance whose bits are tied
//!   to the nets ([`in_an_instance_tied`]). A bus port without a potential cannot be tied
//!   ([`refused_in_an_instance`]). A net of any name is such a net ([`net_named_refused`]).
//!   An element across the two nets of a tie is a branch from a net to itself: a source of
//!   potential there has its flow as an unknown ([`in_an_instance_across_a_tie`]).
//!
//! - What an element is as any branch between two nets, by hand and beside a twin: in
//!   `$mfactor` devices in parallel ([`mfactor`]), with a `ddt` ([`ddt_on_an_element`]), as a
//!   potential of zero without a condition ([`potential_of_zero`]), and with a noise source
//!   in the module of an instance ([`noise_in_an_instance`]).
//!
//! What is not supported is refused: [`not_supported`].

use std::collections::BTreeMap;

use camino::Utf8PathBuf;
use mini_harness::Result;

use crate::load::{osdi_str, EvalFlags, OsdiDescriptor, OsdiModel, OsdiNodePair};
use crate::{compile_and_load_modules, refusal};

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

/// The same at the operating point `point` of the checks: point 0 is [`potential`], point 1
/// has other binary fractions, which fall from one unknown to the next
fn potential_at(k: usize, point: usize) -> f64 {
    match (k, point) {
        (0, _) => 0.0,
        (_, 0) => potential(k),
        _ => 1.5 - 0.3125 * k as f64 + 0.015625 * ((k * k) % 7) as f64,
    }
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
        Numbers::at(desc, 0)
    }

    /// The numbers at the operating point `point` (see [`potential_at`])
    fn at(desc: &'static OsdiDescriptor, point: usize) -> Result<Numbers> {
        Numbers::with(desc, point, &|_| ())
    }

    /// The same for an instance of a model whose parameters `set` has set
    fn with(
        desc: &'static OsdiDescriptor,
        point: usize,
        set: &dyn Fn(&OsdiModel),
    ) -> Result<Numbers> {
        let model = desc.new_model();
        set(&model);
        model.process_params()?;
        let mut instance = model.new_instance();
        let mut sim = instance.mock_simulation(&model, desc.num_terminals, 300.0)?;
        let nodes: Vec<&str> = sim.nodes.iter().copied().collect();
        for (k, node) in nodes.iter().enumerate().skip(1) {
            sim.set_voltage(node, potential_at(k, point));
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
    holds_at(what, numbers, elements, 0)
}

/// The same for numbers of the operating point `point` (see [`Numbers::at`])
fn holds_at(what: &str, numbers: &Numbers, elements: &[Element], point: usize) {
    let mut residual = vec![0.0; numbers.nodes.len()];
    let mut matrix: BTreeMap<(usize, usize), f64> = BTreeMap::new();
    for (hi, lo, g, j) in elements {
        let hi = numbers.index(hi);
        let lo = lo.as_ref().map_or(0, |lo| numbers.index(lo));
        let flow = g * (potential_at(hi, point) - potential_at(lo, point)) + j;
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
    let mut twin_libs = |compact: bool| compile(&format!("{file}_ref"), twin_src, compact);
    twins_of(file, &mut twin_libs, src, cases)
}

/// [`twins`] with the modules of the file of the twins from `twin_libs` (its argument is
/// `compact`): a test that has compiled that file itself hands its modules over, and the
/// file is not compiled once more.
fn twins_of(
    file: &str,
    twin_libs: &mut dyn FnMut(bool) -> Result<&'static [OsdiDescriptor]>,
    src: &str,
    cases: &[(&str, Vec<Element>)],
) -> Result<Vec<Checked>> {
    let mut checked = Vec::new();
    for compact in [false, true] {
        let twin_libs = twin_libs(compact)?;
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

/// `vb_top` with the bus ports `a` and `b` of four nets, the bus `v` of two, and `items`,
/// behind a module `vb_leaf` with the bus `w` that `items` can have an instance of
fn top_with(items: &str) -> String {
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
}

/// Compiles [`top_with`] each of `cases`, with `-s` and without, from files of their own
/// (`openvaf_vector_branch_<file>_<k>_<compact>.va`), and says which of them do not end as
/// `compiles` says: `true` for a library, `false` for a refusal.
fn outcomes(file: &str, cases: &[&str], compiles: bool) -> Result<Vec<String>> {
    let mut wrong = Vec::new();
    for compact in [true, false] {
        for (k, items) in cases.iter().enumerate() {
            let root_file = Utf8PathBuf::try_from(std::env::temp_dir())?
                .join(format!("openvaf_vector_branch_{file}_{k}_{compact}.va"));
            std::fs::write(&root_file, top_with(items))?;
            let accepted = std::panic::catch_unwind(|| {
                // compiled once: whether it is refused, and whether it compiles
                let built = crate::outcome(&root_file, compact);
                built.refusal().is_none() && built.compiles()
            });
            match accepted {
                Ok(accepted) if accepted == compiles => (),
                Ok(true) => wrong.push(format!("compact={compact} {items:?}: compiles")),
                Ok(false) => wrong.push(format!("compact={compact} {items:?}: is refused")),
                Err(_) => wrong.push(format!("compact={compact} {items:?}: the compiler panics")),
            }
        }
    }
    Ok(wrong)
}

// What is not supported is refused, with `-s` and without: an indexed part of a bus as a
// terminal (`a[0+:2]`, `a[3-:2]`) and a bus of an instance as a terminal. This is what the
// compiler does without vector branches as well: none of these starts to compile with
// them. What the compiler says of each form, and how many errors that is, is held in
// `vector_branch_not_supported` and `vector_branch_forms` of hir/tests/data_tests.rs.
//
// These forms were refused before the rest of the declaration ([`declaration_forms`]) and
// the branch of a bus port ([`port_branch_of_a_bus_port`]), and they are refused with
// them: the test passes before and after.
pub fn not_supported() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    let cases = [
        "branch (a[0+:2], b[0+:2]) br;\nanalog I(br[0]) <+ 1m*V(br[0]);",
        "branch (a[3-:2], b[3-:2]) br;\nanalog I(br[0]) <+ 1m*V(br[0]);",
        "branch (a[0+:2], b[0]) br;\nanalog I(b[1]) <+ 1m*V(b[1]);",
        "vb_leaf x1(a[0], b[0]);\nbranch (x1.w, v) br;\nanalog I(br[0]) <+ 1m*V(br[0]);",
        "vb_leaf x1(a[0], b[0]);\nbranch (x1.w, b[1]) br;\nanalog I(br[0]) <+ 1m*V(br[0]);",
    ];
    let wrong = outcomes("not_supported", &cases, false)?;
    assert!(wrong.is_empty(), "{} of {}:\n{}", wrong.len(), 2 * cases.len(), wrong.join("\n"));
    Ok(())
}

/// A file whose modules have an instance is flattened before it is compiled, and the
/// functions of its library have other names than those of a file that is not flattened
/// (`access_2`, `access_3`, ... for `access_0`, `access_1`, ...). Every file of the tests of
/// instances ends with these two modules, so that the file of the modules that are written
/// by hand without an instance is flattened as well: a module and the module written by
/// hand can then have the same library, byte for byte.
const KEEPER: &str = r#"
module vb_cell(p, n);
    inout p, n;
    electrical p, n;
    analog I(p, n) <+ 1m*V(p, n);
endmodule

module vb_keeper(a, b);
    inout a, b;
    electrical a, b;
    vb_cell x1(a, b);
endmodule
"#;

/// The bytes of the library of `src`, or what the compiler says where it writes none. The
/// file is `vb.va` in a folder of its own, which is removed again: a library has the name
/// of its file, so a module and the module written by hand are compiled from two files of
/// one name.
fn library(folder: &str, src: &str, compact: bool) -> Result<std::result::Result<Vec<u8>, String>> {
    let dir = Utf8PathBuf::try_from(std::env::temp_dir())?
        .join(format!("openvaf_vector_branch_{folder}_{compact}"));
    std::fs::create_dir_all(&dir)?;
    let root_file = dir.join("vb.va");
    std::fs::write(&root_file, format!("`include \"disciplines.vams\"\n{src}"))?;
    let outcome = match openvaf::compile(&crate::compile_opts(&root_file, compact)) {
        Ok(openvaf::CompilationTermination::Compiled { lib_file }) => Ok(std::fs::read(lib_file)?),
        Ok(openvaf::CompilationTermination::FatalDiagnostic) => Err("does not compile".to_owned()),
        Err(error) => Err(format!("{error:#}")),
    };
    std::fs::remove_dir_all(&dir)?;
    Ok(outcome)
}

/// Modules with instances of modules that have vector branches (`src`), beside the same
/// modules written by hand without those instances (`twin_src`): what E2 of the batch says
/// that the instance is. Both stand behind their `front` (the modules that they have
/// instances of, for `src` and for `twin_src`) and in front of [`KEEPER`], with `-s` and
/// without.
///
/// `check` holds the numbers of a module of `names` at an operating point against what is
/// worked out by hand. First the modules written by hand are checked, at two operating
/// points. With `direct_src`, the same modules with their elements on the nets themselves,
/// they are checked too, and have the unknowns of the modules written by hand: a net of an
/// instance that is tied to its net is one node with it. Then the file with the instances
/// compiles to the library of the file written by hand, byte for byte, and each of its
/// modules has the descriptor and the numbers of the module written by hand.
fn instance_twins(
    file: &str,
    front: [&str; 2],
    src: &str,
    twin_src: &str,
    direct_src: Option<&str>,
    names: &[&str],
    check: &dyn Fn(&str, &str, &Numbers, usize),
) -> Result<Vec<Checked>> {
    let mut checked = Vec::new();
    for compact in [false, true] {
        let twin_text = format!("{}{twin_src}{KEEPER}", front[1]);
        let twin_libs = compile(&format!("{file}_ref"), &twin_text, compact)?;
        let mut expected = Vec::new();
        for name in names {
            let twin = module(twin_libs, name);
            let numbers = [Numbers::at(twin, 0)?, Numbers::at(twin, 1)?];
            for (point, numbers) in numbers.iter().enumerate() {
                let what = format!("{name} by hand compact={compact} point {point}");
                check(name, &what, numbers, point);
            }
            expected.push((twin, numbers));
        }
        if let Some(direct_src) = direct_src {
            let direct_text = format!("{}{direct_src}{KEEPER}", front[1]);
            let direct_libs = compile(&format!("{file}_direct"), &direct_text, compact)?;
            for (name, (_, by_hand)) in names.iter().zip(&expected) {
                let direct = module(direct_libs, name);
                for (point, by_hand) in by_hand.iter().enumerate() {
                    let what = format!("{name} on the nets compact={compact} point {point}");
                    let numbers = Numbers::at(direct, point)?;
                    check(name, &what, &numbers, point);
                    assert_eq!(numbers.nodes, by_hand.nodes, "{what}: the unknowns");
                }
            }
        }

        // the same library, byte for byte
        let twin_lib = library(&format!("{file}_ref"), &twin_text, compact)?
            .unwrap_or_else(|said| panic!("compact={compact} {file}, written by hand: {said}"));
        let text = format!("{}{src}{KEEPER}", front[0]);
        let lib = library(file, &text, compact)?
            .unwrap_or_else(|said| panic!("compact={compact} {file}: {said}"));
        assert!(
            lib == twin_lib,
            "compact={compact} {file}: the library ({} bytes) is not that of the modules written \
             by hand ({} bytes)",
            lib.len(),
            twin_lib.len()
        );

        let libs = compile(file, &text, compact)?;
        assert_eq!(libs.len(), twin_libs.len(), "compact={compact} {file}");
        for (name, (twin, twin_numbers)) in names.iter().zip(expected) {
            let desc = module(libs, name);
            // nodes, matrix entries and their flags
            assert_eq!(format!("{desc:?}"), format!("{twin:?}"), "{name} compact={compact}");
            for (point, twin_numbers) in twin_numbers.into_iter().enumerate() {
                let what = format!("{name} compact={compact} point {point}");
                let numbers = Numbers::at(desc, point)?;
                check(name, &what, &numbers, point);
                assert_eq!(numbers, twin_numbers, "{what}");
                if point == 0 {
                    checked.push((format!("{name} compact={compact}"), desc, numbers));
                }
            }
        }
    }
    Ok(checked)
}

/// [`instance_twins`] for modules that are held against their elements
fn instance_twins_of_elements(
    file: &str,
    front: [&str; 2],
    src: &str,
    twin_src: &str,
    direct_src: Option<&str>,
    cases: &[(&str, Vec<Element>)],
) -> Result<Vec<Checked>> {
    let names: Vec<&str> = cases.iter().map(|(name, _)| *name).collect();
    let check = |name: &str, what: &str, numbers: &Numbers, point: usize| {
        let (_, elements) = cases.iter().find(|(case, _)| *case == name).unwrap();
        holds_at(what, numbers, elements, point);
    };
    instance_twins(file, front, src, twin_src, direct_src, &names, &check)
}

/// The modules with vector branches that the tests of instances have instances of.
/// `vb_bank`: three conductances over six decades between two buses, each with a source.
/// `vb_star`: a bus port whose range falls, to a scalar port on either side of the branch
/// and to the ground, in a loop, with a range on one name.
/// `vb_part`: parts of the bus port as terminals, one against the other, a range on the
/// name, and a bit of the port in the body.
const LEAVES: &str = r#"
module vb_bank(a, b);
    inout [0:2] a, b;
    electrical [0:2] a, b;
    branch (a, b) br;
    analog begin
        I(br[0]) <+ 1u*V(br[0]) + 1n;
        I(br[1]) <+ 1m*V(br[1]) + 2u;
        I(br[2]) <+ 1.0*V(br[2]) + 3m;
    end
endmodule

module vb_star(a, c);
    inout [2:0] a;
    inout c;
    electrical [2:0] a;
    electrical c;
    branch (a, c) bs;
    branch (c, a) bt[1:3];
    branch (a) bg;
    genvar i;
    analog begin
        for (i = 0; i < 3; i = i + 1) begin
            I(bs[i]) <+ 1m*(i + 1)*V(bs[i]) + 1u*(i + 1);
            I(bt[i + 1]) <+ 10m*(i + 1)*V(bt[i + 1]) + 10u*(i + 1);
            I(bg[i]) <+ 100m*(i + 1)*V(bg[i]) + 100u*(i + 1);
        end
    end
endmodule

module vb_part(a, c);
    inout [0:3] a;
    inout c;
    electrical [0:3] a;
    electrical c;
    branch (a[1:2], c) bp;
    branch (a[3:2], a[0:1]) bq[7:6];
    analog begin
        I(bp[0]) <+ 1m*V(bp[0]) + 1u;
        I(bp[1]) <+ 2m*V(bp[1]) + 2u;
        I(bq[7]) <+ 4m*V(bq[7]) + 4u;
        I(bq[6]) <+ 8m*V(bq[6]) + 8u;
        I(a[0], c) <+ 16m*V(a[0], c) + 16u;
    end
endmodule
"#;

/// A module with an instance of `vb_bank`, for an instance in an instance: the bus `f` is
/// connected against its range
const MID: &str = r#"
module vb_mid(e, f);
    inout [0:2] e, f;
    electrical [0:2] e, f;
    vb_bank x(f[2:0], e);
endmodule
"#;

/// A module `name` with the bus ports `p` and `q` (`[0:2]`), `r` (`[2:0]`) and `s`
/// (`[0:5]`), the ports `c` and `d`, and `items`
fn host(name: &str, items: &str) -> String {
    format!(
        "\nmodule {name}(p, q, r, s, c, d);\n    inout [0:2] p, q;\n    inout [2:0] r;\n    \
         inout [0:5] s;\n    inout c, d;\n    electrical [0:2] p, q;\n    electrical [2:0] r;\n    \
         electrical [0:5] s;\n    electrical c, d;\n{items}endmodule\n"
    )
}

/// What an instance `x` of `vb_bank` is in the module that has it, written by hand: the
/// branch between the terminals `a` and `b`, and its statements
fn bank_flat(x: &str, a: &str, b: &str) -> String {
    format!(
        "    branch ({a}, {b}) {x}__br;\n    analog begin\n        I({x}__br[0]) <+ \
         1u*V({x}__br[0]) + 1n;\n        I({x}__br[1]) <+ 1m*V({x}__br[1]) + 2u;\n        \
         I({x}__br[2]) <+ 1.0*V({x}__br[2]) + 3m;\n    end\n"
    )
}

/// The elements of an instance of `vb_bank`: element k from the net `a[k]` to the net `b[k]`
fn bank(a: [&str; 3], b: [&str; 3]) -> Vec<Element> {
    let (g, j) = ([1e-6, 1e-3, 1.0], [1e-9, 2e-6, 3e-3]);
    (0..3).map(|k| (a[k].to_owned(), Some(b[k].to_owned()), g[k], j[k])).collect()
}

/// The same elements as statements on the nets themselves
fn bank_direct(a: [&str; 3], b: [&str; 3]) -> String {
    let (g, j) = (["1u", "1m", "1.0"], ["1n", "2u", "3m"]);
    let stmts: String = (0..3)
        .map(|k| format!("        I({0}, {1}) <+ {2}*V({0}, {1}) + {3};\n", a[k], b[k], g[k], j[k]))
        .collect();
    format!("    analog begin\n{stmts}    end\n")
}

/// What an instance `x` of `vb_star` is in the module that has it, written by hand: the
/// branches with the terminal `a` for the bus port and the net `c`, and the loop
fn star_flat(x: &str, a: &str, c: &str) -> String {
    format!(
        "    branch ({a}, {c}) {x}__bs;\n    branch ({c}, {a}) {x}__bt[1:3];\n    branch ({a}) \
         {x}__bg;\n    genvar {x}__i;\n    analog begin\n        for ({x}__i = 0; {x}__i < 3; \
         {x}__i = {x}__i + 1) begin\n            I({x}__bs[{x}__i]) <+ 1m*({x}__i + \
         1)*V({x}__bs[{x}__i]) + 1u*({x}__i + 1);\n            I({x}__bt[{x}__i + 1]) <+ \
         10m*({x}__i + 1)*V({x}__bt[{x}__i + 1]) + 10u*({x}__i + 1);\n            \
         I({x}__bg[{x}__i]) <+ 100m*({x}__i + 1)*V({x}__bg[{x}__i]) + 100u*({x}__i + 1);\n        \
         end\n    end\n"
    )
}

/// The elements of an instance of `vb_star`, whose bus port has the nets `a` from its left:
/// `bs[i]` from `a[i]` to `c`, `bt[i + 1]` from `c` to `a[i]`, `bg[i]` from `a[i]` to the
/// ground, with (i + 1) times 1 mS and 1 uA, 10 mS and 10 uA, 100 mS and 100 uA
fn star(a: [&str; 3], c: &str) -> Vec<Element> {
    let mut elements = Vec::new();
    for (i, net) in a.iter().enumerate() {
        let weight = (i + 1) as f64;
        let (net, c) = (net.to_string(), c.to_owned());
        elements.push((net.clone(), Some(c.clone()), 1e-3 * weight, 1e-6 * weight));
        elements.push((c, Some(net.clone()), 10e-3 * weight, 10e-6 * weight));
        elements.push((net, None, 100e-3 * weight, 100e-6 * weight));
    }
    elements
}

/// The same elements as statements on the nets themselves
fn star_direct(a: [&str; 3], c: &str) -> String {
    let mut stmts = String::new();
    for (i, net) in a.iter().enumerate() {
        let k = i + 1;
        stmts += &format!("        I({net}, {c}) <+ 1m*{k}*V({net}, {c}) + 1u*{k};\n");
        stmts += &format!("        I({c}, {net}) <+ 10m*{k}*V({c}, {net}) + 10u*{k};\n");
        stmts += &format!("        I({net}) <+ 100m*{k}*V({net}) + 100u*{k};\n");
    }
    format!("    analog begin\n{stmts}    end\n")
}

/// What an instance `x` of `vb_part` is in the module that has it, written by hand: `bp`
/// from the terminal `bp` to the net `c`, `bq` between the terminals `bq`, and the bit 0 of
/// the port as `a0`
fn part_flat(x: &str, bp: &str, bq: [&str; 2], a0: &str, c: &str) -> String {
    format!(
        "    branch ({bp}, {c}) {x}__bp;\n    branch ({}, {}) {x}__bq[7:6];\n    analog begin\n        \
         I({x}__bp[0]) <+ 1m*V({x}__bp[0]) + 1u;\n        I({x}__bp[1]) <+ 2m*V({x}__bp[1]) + \
         2u;\n        I({x}__bq[7]) <+ 4m*V({x}__bq[7]) + 4u;\n        I({x}__bq[6]) <+ \
         8m*V({x}__bq[6]) + 8u;\n        I({a0}, {c}) <+ 16m*V({a0}, {c}) + 16u;\n    end\n",
        bq[0], bq[1]
    )
}

/// The elements of an instance of `vb_part`, whose bus port has the nets `a` at its bits 0
/// to 3: `bp[0]` from `a[1]` and `bp[1]` from `a[2]` to `c`, `bq[7]` from `a[3]` to `a[0]`,
/// `bq[6]` from `a[2]` to `a[1]`, and the branch from `a[0]` to `c`
fn part(a: [&str; 4], c: &str) -> Vec<Element> {
    [(1, None, 1.0), (2, None, 2.0), (3, Some(0), 4.0), (2, Some(1), 8.0), (0, None, 16.0)]
        .into_iter()
        .map(|(hi, lo, weight): (usize, Option<usize>, f64)| {
            let lo = lo.map_or(c, |lo| a[lo]);
            (a[hi].to_owned(), Some(lo.to_owned()), 1e-3 * weight, 1e-6 * weight)
        })
        .collect()
}

/// The same elements as statements on the nets themselves
fn part_direct(a: [&str; 4], c: &str) -> String {
    let stmts: String =
        [(a[1], c, 1), (a[2], c, 2), (a[3], a[0], 4), (a[2], a[1], 8), (a[0], c, 16)]
            .into_iter()
            .map(|(hi, lo, k)| format!("        I({hi}, {lo}) <+ {k}m*V({hi}, {lo}) + {k}u;\n"))
            .collect();
    format!("    analog begin\n{stmts}    end\n")
}

/// The bus `bus` of an instance with the range `range`, and the ties of its bits, from the
/// bit `first` up, to `nets`: what is written behind the items of a module for a bus port
/// that is tied
fn ties(bus: &str, range: &str, first: i32, nets: &[String]) -> String {
    let mut text = format!("    electrical {range} {bus};\n");
    for (k, net) in nets.iter().enumerate() {
        text += &format!("    analog V({bus}[{}], {net}) <+ 0;\n", first + k as i32);
    }
    text
}

fn nets(names: &[&str]) -> Vec<String> {
    names.iter().map(|name| name.to_string()).collect()
}

// A module with a vector branch as the module of an instance, where the bus ports under
// its branches are connected to the bits of one bus, in their order or against it: a bus,
// a bus that runs the other way, a part, a part against its bus, such bits in a
// concatenation. The instance is what its declarations and statements are in the module
// that has it, with that part of the bus as the terminal of the branch: element k joins
// the k-th nets from the left of the two terminals as the module of the instance declares
// them. (Before, the instantiation was refused: "a vector branch is not supported in an
// instance".)
//
// Each module is held beside the module that is written by hand without the instance, with
// the vector branch on those parts (`branch (r[2:0], q[0:2]) x1__br;`): the same library,
// byte for byte, and the residual of every node and every matrix entry at two operating
// points, worked out by hand from the elements, of which there is none at a net that no
// element joins.
// `vb_at_bus`, `vb_at_other_way`, `vb_at_parts`, `vb_at_concat`: `vb_bank` between two
// buses, at a bus whose range falls (`br[0]` joins `r[2]` and `q[0]`), between two parts of
// one bus, and at the bits of buses in concatenations against their ranges.
// `vb_at_star`: two instances of `vb_star`, whose port has a range that falls, at a bus and
// at a part: a bus and a scalar net on either side, a bus alone, a range on the name.
// `vb_at_part`: parts of the bus port as terminals.
// `vb_at_two`: two instances, and an array of two, with their elements side by side.
// `vb_at_mid` and `vb_mid`: an instance in an instance, and the module in between.
pub fn in_an_instance() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    let src = [
        host("vb_at_bus", "    vb_bank x1(p, q);\n"),
        host("vb_at_other_way", "    vb_bank x1(r, q);\n"),
        host("vb_at_parts", "    vb_bank x1(s[0:2], s[5:3]);\n"),
        host("vb_at_concat", "    vb_bank x1({r[0], r[1], r[2]}, {q[2], q[1], q[0]});\n"),
        host("vb_at_star", "    vb_star x1(p, c);\n    vb_star x2(s[4:2], d);\n"),
        host("vb_at_part", "    vb_part x1({s[5], s[4], s[3], s[2]}, c);\n"),
        host(
            "vb_at_two",
            "    vb_bank x1(p, q);\n    vb_bank x2(q, r);\n    vb_bank y[0:1](p, r);\n",
        ),
        host("vb_at_mid", "    vb_mid y1(q, r);\n"),
    ]
    .concat();
    let two = [
        bank_flat("x1", "p[0:2]", "q[0:2]"),
        bank_flat("x2", "q[0:2]", "r[2:0]"),
        bank_flat("y_0", "p[0:2]", "r[2:0]"),
        bank_flat("y_1", "p[0:2]", "r[2:0]"),
    ]
    .concat();
    let twin = [
        host("vb_at_bus", &bank_flat("x1", "p[0:2]", "q[0:2]")),
        host("vb_at_other_way", &bank_flat("x1", "r[2:0]", "q[0:2]")),
        host("vb_at_parts", &bank_flat("x1", "s[0:2]", "s[5:3]")),
        host("vb_at_concat", &bank_flat("x1", "r[0:2]", "q[2:0]")),
        host("vb_at_star", &(star_flat("x1", "p[0:2]", "c") + &star_flat("x2", "s[4:2]", "d"))),
        host("vb_at_part", &part_flat("x1", "s[4:3]", ["s[2:3]", "s[5:4]"], "s[5]", "c")),
        host("vb_at_two", &two),
        host("vb_at_mid", &bank_flat("y1__x", "r[0:2]", "q[0:2]")),
    ]
    .concat();
    // the module in between, written by hand
    let mid = MID.replace("    vb_bank x(f[2:0], e);\n", &bank_flat("x", "f[2:0]", "e[0:2]"));
    assert_ne!(mid, MID);

    let (p, q) = (["p[0]", "p[1]", "p[2]"], ["q[0]", "q[1]", "q[2]"]);
    let r = ["r[0]", "r[1]", "r[2]"];
    let r_down = ["r[2]", "r[1]", "r[0]"];
    let mut two = bank(p, q);
    two.extend(bank(q, r_down));
    two.extend(bank(p, r_down));
    two.extend(bank(p, r_down));
    let mut stars = star(p, "c");
    stars.extend(star(["s[4]", "s[3]", "s[2]"], "d"));
    let cases = [
        ("vb_at_bus", bank(p, q)),
        ("vb_at_other_way", bank(r_down, q)),
        ("vb_at_parts", bank(["s[0]", "s[1]", "s[2]"], ["s[5]", "s[4]", "s[3]"])),
        ("vb_at_concat", bank(r, ["q[2]", "q[1]", "q[0]"])),
        ("vb_at_star", stars),
        ("vb_at_part", part(["s[5]", "s[4]", "s[3]", "s[2]"], "c")),
        ("vb_at_two", two),
        ("vb_at_mid", bank(r, q)),
        ("vb_mid", bank(["f[2]", "f[1]", "f[0]"], ["e[0]", "e[1]", "e[2]"])),
    ];
    let front = [format!("{LEAVES}{MID}"), format!("{LEAVES}{mid}")];
    let front = [front[0].as_str(), front[1].as_str()];
    for (what, desc, numbers) in
        instance_twins_of_elements("inst_at", front, &src, &twin, None, &cases)?
    {
        // no unknown but the terminals, in the order of the ports: an instance in place
        // adds no node
        assert_eq!(desc.num_terminals, desc.num_nodes, "{what}");
        assert_eq!(numbers.nodes.len(), 1 + desc.num_terminals as usize, "{what}");
    }
    Ok(())
}

// The same where the nets of a bus port are not a part of one bus: a concatenation of
// other nets, bits of two buses, the bits of one bus in another order, one net at every
// bit. The port is then a bus of the instance (`electrical [0:2] x1__a;`), each bit tied to
// its net by a potential of zero (`analog V(x1__a[0], d) <+ 0;`), and the terminal of the
// branch is that bus: the text that an open bus port whose flow is read has already. A
// port that is left open is the bus of the instance without a tie.
//
// Each module is held beside the module that is written by hand in that tied form: the
// same library, byte for byte. A net of an instance that is tied to its net is one node
// with it, so the numbers of the tied module are those of the module that is written by
// hand with the elements on the nets themselves, which is the third of each kind here:
// the same unknowns, and at two operating points the residuals and the matrix entries
// that the elements give.
// `vb_tied_concat`: `vb_bank` at `{d, p[0], s[5]}`. `vb_tied_two_buses`: both ports tied.
// `vb_tied_one_net`: `vb_star` with the net `d` at every bit: nine elements at one net.
// `vb_tied_part`: parts of the tied port as terminals. `vb_tied_levels`: an instance in an
// instance. `vb_tied_open`: the port `a` is left open, and its three nets are unknowns.
pub fn in_an_instance_tied() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    let src = [
        host("vb_tied_concat", "    vb_bank x1({d, p[0], s[5]}, q);\n"),
        host("vb_tied_two_buses", "    vb_bank x1({p[0], q[1], p[2]}, {r[2], r[0], r[1]});\n"),
        host("vb_tied_one_net", "    vb_star x1({d, d, d}, c);\n"),
        host("vb_tied_part", "    vb_part x1({d, p[0], s[5], p[1]}, c);\n"),
        host("vb_tied_levels", "    vb_mid y1(q, {d, p[0], s[5]});\n"),
        host("vb_tied_open", "    vb_bank x1(.b(q));\n"),
    ]
    .concat();
    // by hand: the items of the instance, and behind them the bus of the port and its ties
    let two_buses = bank_flat("x1", "x1__a", "x1__b")
        + &ties("x1__a", "[0:2]", 0, &nets(&["p[0]", "q[1]", "p[2]"]))
        + &ties("x1__b", "[0:2]", 0, &nets(&["r[2]", "r[0]", "r[1]"]));
    let part_tied = part_flat("x1", "x1__a[1:2]", ["x1__a[3:2]", "x1__a[0:1]"], "x1__a[0]", "c")
        + &ties("x1__a", "[0:3]", 0, &nets(&["d", "p[0]", "s[5]", "p[1]"]));
    let concat = nets(&["d", "p[0]", "s[5]"]);
    let twin = [
        host(
            "vb_tied_concat",
            &(bank_flat("x1", "x1__a", "q[0:2]") + &ties("x1__a", "[0:2]", 0, &concat)),
        ),
        host("vb_tied_two_buses", &two_buses),
        host(
            "vb_tied_one_net",
            &(star_flat("x1", "x1__a", "c") + &ties("x1__a", "[2:0]", 0, &nets(&["d", "d", "d"]))),
        ),
        host("vb_tied_part", &part_tied),
        host(
            "vb_tied_levels",
            &(bank_flat("y1__x", "y1__x__a", "q[0:2]")
                + &ties("y1__x__a", "[0:2]", 0, &nets(&["s[5]", "p[0]", "d"]))),
        ),
        host(
            "vb_tied_open",
            &(bank_flat("x1", "x1__a", "q[0:2]") + &ties("x1__a", "[0:2]", 0, &[])),
        ),
    ]
    .concat();
    // by hand: the elements on the nets themselves
    let q = ["q[0]", "q[1]", "q[2]"];
    let open = ["x1__a[0]", "x1__a[1]", "x1__a[2]"];
    let direct = [
        host("vb_tied_concat", &bank_direct(["d", "p[0]", "s[5]"], q)),
        host("vb_tied_two_buses", &bank_direct(["p[0]", "q[1]", "p[2]"], ["r[2]", "r[0]", "r[1]"])),
        host("vb_tied_one_net", &star_direct(["d", "d", "d"], "c")),
        host("vb_tied_part", &part_direct(["d", "p[0]", "s[5]", "p[1]"], "c")),
        host("vb_tied_levels", &bank_direct(["s[5]", "p[0]", "d"], q)),
        host("vb_tied_open", &(ties("x1__a", "[0:2]", 0, &[]) + &bank_direct(open, q))),
    ]
    .concat();
    let mid = MID.replace("    vb_bank x(f[2:0], e);\n", &bank_flat("x", "f[2:0]", "e[0:2]"));
    assert_ne!(mid, MID);

    let cases = [
        ("vb_tied_concat", bank(["d", "p[0]", "s[5]"], q)),
        ("vb_tied_two_buses", bank(["p[0]", "q[1]", "p[2]"], ["r[2]", "r[0]", "r[1]"])),
        ("vb_tied_one_net", star(["d", "d", "d"], "c")),
        ("vb_tied_part", part(["d", "p[0]", "s[5]", "p[1]"], "c")),
        ("vb_tied_levels", bank(["s[5]", "p[0]", "d"], q)),
        ("vb_tied_open", bank(open, q)),
    ];
    let front = [format!("{LEAVES}{MID}"), format!("{LEAVES}{mid}")];
    let front = [front[0].as_str(), front[1].as_str()];
    for (what, desc, numbers) in
        instance_twins_of_elements("inst_tied", front, &src, &twin, Some(&direct), &cases)?
    {
        // The unknowns of the simulator are the terminals: every net of the instance that
        // is tied is one node with its net. The three nets of the open port are unknowns.
        let own = if what.contains("vb_tied_open") { 3 } else { 0 };
        assert_eq!(numbers.nodes.len(), 1 + desc.num_terminals as usize + own, "{what}");
        if own == 3 {
            assert_eq!(numbers.nodes[numbers.nodes.len() - 3..], open, "{what}");
        }
    }
    Ok(())
}

// Buses of 1, 2, 3, 8 and 64 nets, in a port whose range rises (`vb_w8u`) and in one whose
// range falls (`vb_w8d`): a bank of conductances from the bus port to a scalar port, in a
// loop. Element i, counted from the left of the port, has 10^((i % 7) - 6) S, six decades
// from 1 uS to 1 S, and a source of (i + 1) nA.
// In place (`vb_at_w8u`, `vb_at_w8d`): the port with the rising range at a part that is
// written against its bus (`p[7:0]`), the one with the falling range at the bus.
// Tied (`vb_tied_w8u`, `vb_tied_w8d`): at a concatenation of the bits of the bus but the
// last one and the net `d` (for one net: at `d`).
// Each beside the module written by hand, as in [`in_an_instance`] and
// [`in_an_instance_tied`]: the same library, and the numbers worked out by hand.
pub fn in_an_instance_sizes() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    let host = |name: &str, n: usize, items: &str| {
        format!(
            "\nmodule {name}(p, c, d);\n    inout [0:{0}] p;\n    inout c, d;\n    \
             electrical [0:{0}] p;\n    electrical c, d;\n{items}endmodule\n",
            n - 1
        )
    };
    // what an instance `x1` of a bank is in the module that has it, by hand
    let flat = |n: usize, terminal: &str| {
        format!(
            "    branch ({terminal}, c) x1__bs;\n    genvar x1__i;\n    analog for (x1__i = 0; \
             x1__i < {n}; x1__i = x1__i + 1)\n        I(x1__bs[x1__i]) <+ pow(10.0, (x1__i % 7) - \
             6)*V(x1__bs[x1__i]) + 1n*(x1__i + 1);\n"
        )
    };
    // element i from the net `nets[i]` to `c`
    let elements = |nets: &[String]| -> Vec<Element> {
        nets.iter()
            .enumerate()
            .map(|(i, net)| {
                let g = 10f64.powi((i % 7) as i32 - 6);
                (net.clone(), Some("c".to_owned()), g, 1e-9 * (i + 1) as f64)
            })
            .collect()
    };
    let on_the_nets = |nets: &[String]| {
        let stmts: String = nets
            .iter()
            .enumerate()
            .map(|(i, net)| {
                format!(
                    "        I({net}, c) <+ pow(10.0, ({i} % 7) - 6)*V({net}, c) + 1n*({i} + 1);\n"
                )
            })
            .collect();
        format!("    analog begin\n{stmts}    end\n")
    };

    let mut leaves = String::new();
    let (mut src, mut twin) = (String::new(), String::new());
    let (mut tied_src, mut tied_twin, mut direct) = (String::new(), String::new(), String::new());
    let (mut cases, mut tied_cases) = (Vec::new(), Vec::new());
    let mut names = Vec::new();
    for n in [1usize, 2, 3, 8, 64] {
        for down in [false, true] {
            let leaf = format!("vb_w{n}{}", if down { 'd' } else { 'u' });
            let range = if down { format!("[{}:0]", n - 1) } else { format!("[0:{}]", n - 1) };
            leaves += &format!(
                "\nmodule {leaf}(a, c);\n    inout {range} a;\n    inout c;\n    \
                 electrical {range} a;\n    electrical c;\n    branch (a, c) bs;\n    genvar i;\n    \
                 analog for (i = 0; i < {n}; i = i + 1)\n        I(bs[i]) <+ pow(10.0, (i % 7) - \
                 6)*V(bs[i]) + 1n*(i + 1);\nendmodule\n"
            );
            let bits: Vec<String> = (0..n).map(|k| format!("p[{k}]")).collect();
            let against: Vec<String> = bits.iter().rev().cloned().collect();

            // in place: the nets from the left of the port, and the part that they are
            let (conn, part, at) = match down {
                false => (format!("p[{}:0]", n - 1), format!("p[{}:0]", n - 1), against),
                true => ("p".to_owned(), format!("p[0:{}]", n - 1), bits.clone()),
            };
            let name = format!("vb_at_{}", &leaf[3..]);
            src += &host(&name, n, &format!("    {leaf} x1({conn}, c);\n"));
            twin += &host(&name, n, &flat(n, &part));
            cases.push((name, elements(&at)));

            // tied: the bits of the bus but the last one, and the net `d`
            let mut at = bits[..n - 1].to_vec();
            at.push("d".to_owned());
            // the net of the bit k of the port, from its lowest bit up
            let by_bit: Vec<String> = match down {
                false => at.clone(),
                true => at.iter().rev().cloned().collect(),
            };
            let name = format!("vb_tied_{}", &leaf[3..]);
            let conn = format!("{{{}}}", at.join(", "));
            tied_src += &host(&name, n, &format!("    {leaf} x1({conn}, c);\n"));
            let by_hand = flat(n, "x1__a") + &ties("x1__a", &range, 0, &by_bit);
            tied_twin += &host(&name, n, &by_hand);
            direct += &host(&name, n, &on_the_nets(&at));
            tied_cases.push((name, elements(&at)));
            names.push(leaf);
        }
    }
    assert_eq!(names.len(), 10);

    let cases: Vec<(&str, Vec<Element>)> =
        cases.iter().map(|(name, elements)| (name.as_str(), elements.clone())).collect();
    let front = [leaves.as_str(), leaves.as_str()];
    for (what, desc, numbers) in
        instance_twins_of_elements("inst_at_sizes", front, &src, &twin, None, &cases)?
    {
        // the bits of the bus, `c` and `d`, and no other unknown
        assert_eq!(desc.num_terminals, desc.num_nodes, "{what}");
        assert_eq!(numbers.nodes.len(), 1 + desc.num_terminals as usize, "{what}");
    }
    let tied_cases: Vec<(&str, Vec<Element>)> =
        tied_cases.iter().map(|(name, elements)| (name.as_str(), elements.clone())).collect();
    for (what, desc, numbers) in instance_twins_of_elements(
        "inst_tied_sizes",
        front,
        &tied_src,
        &tied_twin,
        Some(&direct),
        &tied_cases,
    )? {
        // every net of the instance is one node with the net that it is tied to
        assert_eq!(numbers.nodes.len(), 1 + desc.num_terminals as usize, "{what}");
    }
    Ok(())
}

// A potential contribution to the elements of a vector branch of an instance: the flow of
// an element is an unknown of the module that has the instance, with the name of the
// element of the instance: `flow(x1__bv[0])`.
// `vb_at_vsrc`: the bus port at a part of a bus, in place. `vb_tied_vsrc`: at a
// concatenation of two nets, tied. Each beside the module written by hand: the same
// library, and by hand the flow of element k, which leaves its net of the bus port and
// enters `d`, and its equation, 0.25*(k + 1) V + (k + 1) kOhm * I(bv[k]) - V(bv[k]).
pub fn potential_in_an_instance() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    const LEAF: &str = r#"
module vb_vsrc(a, c);
    inout [0:1] a;
    inout c;
    electrical [0:1] a;
    electrical c;
    branch (a, c) bv;
    analog begin
        V(bv[0]) <+ 0.25 + 1k*I(bv[0]);
        V(bv[1]) <+ 0.5 + 2k*I(bv[1]);
    end
endmodule
"#;
    let flat = |terminal: &str| {
        format!(
            "    branch ({terminal}, d) x1__bv;\n    analog begin\n        V(x1__bv[0]) <+ 0.25 + \
             1k*I(x1__bv[0]);\n        V(x1__bv[1]) <+ 0.5 + 2k*I(x1__bv[1]);\n    end\n"
        )
    };
    let src = host("vb_at_vsrc", "    vb_vsrc x1(s[4:5], d);\n")
        + &host("vb_tied_vsrc", "    vb_vsrc x1({c, p[1]}, d);\n");
    let twin = host("vb_at_vsrc", &flat("s[4:5]"))
        + &host(
            "vb_tied_vsrc",
            &(flat("x1__a") + &ties("x1__a", "[0:1]", 0, &nets(&["c", "p[1]"]))),
        );
    let check = |name: &str, what: &str, numbers: &Numbers, point: usize| {
        let at = if name == "vb_at_vsrc" { ["s[4]", "s[5]"] } else { ["c", "p[1]"] };
        let d = numbers.index("d");
        let mut into_d = 0.0;
        let mut matrix = numbers.matrix();
        for (k, net) in at.into_iter().enumerate() {
            let (net, flow) = (numbers.index(net), numbers.index(&format!("flow(x1__bv[{k}])")));
            let current = potential_at(flow, point);
            // the flow of the element leaves its net of the bus port
            assert_eq!(numbers.residual(net), (current, 0.0), "{what}: at the net of bv[{k}]");
            into_d += current;
            let (volts, ohms) = (0.25 * (k + 1) as f64, 1e3 * (k + 1) as f64);
            let across = potential_at(net, point) - potential_at(d, point);
            let (resist, react) = numbers.residual(flow);
            let equation = volts + ohms * current - across;
            assert!(close(resist, equation), "{what}: the equation of bv[{k}] is {resist:e}");
            assert_eq!(react, 0.0, "{what}: the equation of bv[{k}]");
            for (row, column, expected) in [
                (net, flow, 1.0),
                (d, flow, -1.0),
                (flow, net, -1.0),
                (flow, d, 1.0),
                (flow, flow, ohms),
            ] {
                let entry = matrix.remove(&(row, column));
                assert_eq!(entry, Some((expected, 0.0)), "{what}: an entry of bv[{k}]");
            }
        }
        assert_eq!(numbers.residual(d), (-into_d, 0.0), "{what}: at d");
        assert!(matrix.is_empty(), "{what}: more matrix entries than those of the elements");
    };
    let names = ["vb_at_vsrc", "vb_tied_vsrc"];
    for (what, desc, numbers) in
        instance_twins("inst_vsrc", [LEAF, LEAF], &src, &twin, None, &names, &check)?
    {
        // the terminals, and behind them the flows of the two elements: the unknowns of the
        // simulator. The descriptor of the tied module has the two nets of the bus of the
        // instance as well, each of which is one node with the net that it is tied to.
        let tied = if what.contains("vb_tied_vsrc") { 2 } else { 0 };
        assert_eq!(desc.num_nodes, desc.num_terminals + 2 + tied, "{what}");
        assert_eq!(numbers.nodes.len(), 1 + desc.num_terminals as usize + 2, "{what}");
        let flows = &numbers.nodes[numbers.nodes.len() - 2..];
        assert_eq!(flows, ["flow(x1__bv[0])", "flow(x1__bv[1])"], "{what}");
    }
    Ok(())
}

// A bus port whose discipline has no potential cannot be tied to its nets: the tie is a
// potential of zero. A module with a vector branch at such a port is the module of an
// instance where the port is connected to a part of one bus (`vb_at_current`, beside the
// module written by hand: `I(bg[0]) <+ V(c)` enters the leftmost net of the port, `p[1]`).
// Where the connection needs the tie (two nets in a concatenation) the instance is refused
// at the instantiation, once, with the branch, its module and the port, and no library is
// written, with `-s` and without. (Before, every instance of a module with a vector branch
// was refused there: "a vector branch is not supported in an instance".)
pub fn refused_in_an_instance() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    const LEAF: &str = r#"
module vb_leaf(a, c);
    inout [0:1] a;
    inout c;
    current [0:1] a;
    electrical c;
    branch (a) bg;
    analog begin
        I(bg[0]) <+ 1m*V(c);
        I(bg[1]) <+ 2m*V(c);
    end
endmodule
"#;
    let top = |name: &str, items: &str| {
        format!(
            "\nmodule {name}(p, c, d, e);\n    inout [0:1] p;\n    inout c, d, e;\n    \
             current [0:1] p;\n    current d, e;\n    electrical c;\n{items}endmodule\n"
        )
    };
    let by_hand = "    branch (p[1:0]) x1__bg;\n    analog begin\n        I(x1__bg[0]) <+ \
                   1m*V(c);\n        I(x1__bg[1]) <+ 2m*V(c);\n    end\n";
    let check = |_: &str, what: &str, numbers: &Numbers, point: usize| {
        let [p0, p1, c] = ["p[0]", "p[1]", "c"].map(|node| numbers.index(node));
        // 1 mS times V(c) leaves `p[1]` for the ground, 2 mS times V(c) leaves `p[0]`
        for (node, g) in [(p1, 1e-3), (p0, 2e-3)] {
            let (resist, react) = numbers.residual(node);
            let by_hand = g * potential_at(c, point);
            assert!(close(resist, by_hand), "{what}: at {} {resist:e}", numbers.nodes[node]);
            assert_eq!(react, 0.0, "{what}: at {}", numbers.nodes[node]);
        }
        let matrix = numbers.matrix();
        assert_eq!(matrix.keys().copied().collect::<Vec<_>>(), [(p0, c), (p1, c)], "{what}");
        assert!(close(matrix[&(p0, c)].0, 2e-3) && close(matrix[&(p1, c)].0, 1e-3), "{what}");
        for node in ["c", "d", "e"] {
            assert_eq!(numbers.residual(numbers.index(node)), (0.0, 0.0), "{what}: at {node}");
        }
    };
    instance_twins(
        "inst_at_current",
        [LEAF, LEAF],
        &top("vb_at_current", "    vb_leaf x1(p[1:0], c);\n"),
        &top("vb_at_current", by_hand),
        None,
        &["vb_at_current"],
        &check,
    )?;

    let src = format!(
        "`include \"disciplines.vams\"{LEAF}{}",
        top("vb_top", "    vb_leaf x1({d, e}, c);\n")
    );
    let said = ["vector branch 'bg'", "'vb_leaf'", "port 'a'", "no potential", "'x1'"];
    refused_at_the_instantiation("inst_refused", &src, &said)
}

/// A module `vb_leaf` that the module `vb_top` has an instance `x1` of, in `src`: the
/// instance is refused at the instantiation, once, with every part of `said`, and no
/// library is written, with `-s` and without. It is not said that a vector branch is not
/// supported in an instance.
fn refused_at_the_instantiation(file: &str, src: &str, said: &[&str]) -> Result<()> {
    for compact in [true, false] {
        let root_file = Utf8PathBuf::try_from(std::env::temp_dir())?
            .join(format!("openvaf_vector_branch_{file}_{compact}.va"));
        std::fs::write(&root_file, src)?;
        let lib_file = crate::lib_file_of(&root_file, compact);
        let _ = std::fs::remove_file(&lib_file);
        let error = std::panic::catch_unwind(|| refusal(&root_file, compact))
            .unwrap_or_else(|_| panic!("compact={compact} {file}: the compiler panics"))
            .unwrap_or_else(|| {
                panic!("compact={compact}: the instance of vb_leaf is not refused at the instantiation")
            });
        let what = format!("compact={compact}: {error}");
        for part in said {
            assert!(error.contains(part), "{part}: {what}");
        }
        assert!(!error.contains("not supported in an instance"), "{what}");
        assert_eq!(error.matches("-->").count(), 1, "{what}");
        let line = 1 + src.lines().position(|line| line.trim().starts_with("vb_leaf x1(")).unwrap();
        assert!(error.contains(&format!("--> {root_file}:{line}:")), "{what}");
        assert!(!lib_file.exists(), "{what}");
    }
    Ok(())
}

// An element of a vector branch of an instance whose two ends are the two nets of one tie.
// The port `a` of `vb_loop` at `{q[0], d}` is a bus of the instance, whose bit `x1__a[0]` is
// tied to `q[0]`, and the port `b` at `q` is in place: `br[0]` joins `x1__a[0]` and `q[0]`,
// which are one node. The element is a source of potential, 2 kOhm and 2 mV, beside the tie.
// Its flow is an unknown, with the equation 2 mV + 2 kOhm * I(br[0]) = 0 (-1 uA), and three
// times that flow leaves at `c`. `br[1]` is 1 mS from `d` to `q[1]`.
// `vb_across_star`: an element from a bus port to a scalar port (`branch (a, c) bs;`), whose
// bit is tied to the net that the scalar port is connected to: 1 mOhm and -3 V (3 kA), a
// ten-thousandth of it at `o`, and 1 mS from `d` to `c`.
//
// Each module is held beside the tied text written by hand (the same library, byte for
// byte, with `-s` and without) and beside the same elements on the nets themselves, where
// the element is a branch from a net to itself: the same unknowns in the three, and by hand
// the residual of every unknown and every matrix entry at two operating points.
// `vb_across_path`: the flow of the element read by a path from the module that has the
// instance (`I(x1.br[0])`), which has the same numbers.
// (Before, the flow of such an element was no unknown in the module with the instance and
// in the tied text by hand: its pair with the reference node was collapsed with the pair
// of the tie, `I(br[0])` read zero, and nothing left at `c`.)
pub fn in_an_instance_across_a_tie() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    const LEAF: &str = r#"
module vb_loop(a, b, c);
    inout [0:1] a, b;
    inout c;
    electrical [0:1] a, b;
    electrical c;
    branch (a, b) br;
    analog begin
        V(br[0]) <+ 2k*I(br[0]) + 2m;
        I(br[1]) <+ 1m*V(br[1]);
        I(c) <+ 3*I(br[0]);
    end
endmodule

module vb_spoke(a, c, o);
    inout [0:1] a;
    inout c, o;
    electrical [0:1] a;
    electrical c, o;
    branch (a, c) bs;
    analog begin
        V(bs[0]) <+ 1m*I(bs[0]) - 3;
        I(bs[1]) <+ 1m*V(bs[1]);
        I(o) <+ 1e-4*I(bs[0]);
    end
endmodule

module vb_quiet(a, b, c);
    inout [0:1] a, b;
    inout c;
    electrical [0:1] a, b;
    electrical c;
    branch (a, b) br;
    analog begin
        V(br[0]) <+ 2k*I(br[0]) + 2m;
        I(br[1]) <+ 1m*V(br[1]);
    end
endmodule
"#;
    let top = |name: &str, items: &str| {
        format!(
            "\nmodule {name}(q, c, d);\n    inout [0:1] q;\n    inout c, d;\n    \
             electrical [0:1] q;\n    electrical c, d;\n{items}endmodule\n"
        )
    };
    let star = |items: &str| {
        format!(
            "\nmodule vb_across_star(c, d, o);\n    inout c, d, o;\n    electrical c, d, o;\n\
             {items}endmodule\n"
        )
    };
    let src = top("vb_across", "    vb_loop x1({q[0], d}, q, c);\n")
        + &star("    vb_spoke x1({c, d}, c, o);\n");
    let twin = top(
        "vb_across",
        &("    branch (x1__a, q[0:1]) x1__br;\n    analog begin\n        V(x1__br[0]) <+ \
           2k*I(x1__br[0]) + 2m;\n        I(x1__br[1]) <+ 1m*V(x1__br[1]);\n        I(c) <+ \
           3*I(x1__br[0]);\n    end\n"
            .to_owned()
            + &ties("x1__a", "[0:1]", 0, &nets(&["q[0]", "d"]))),
    ) + &star(
        &("    branch (x1__a, c) x1__bs;\n    analog begin\n        V(x1__bs[0]) <+ \
           1m*I(x1__bs[0]) - 3;\n        I(x1__bs[1]) <+ 1m*V(x1__bs[1]);\n        I(o) <+ \
           1e-4*I(x1__bs[0]);\n    end\n"
            .to_owned()
            + &ties("x1__a", "[0:1]", 0, &nets(&["c", "d"]))),
    );
    let direct = top(
        "vb_across",
        "    branch (q[0], q[0]) \\x1__br[0] ;\n    branch (d, q[1]) \\x1__br[1] ;\n    analog \
         begin\n        V(\\x1__br[0] ) <+ 2k*I(\\x1__br[0] ) + 2m;\n        I(\\x1__br[1] ) <+ \
         1m*V(\\x1__br[1] );\n        I(c) <+ 3*I(\\x1__br[0] );\n    end\n",
    ) + &star(
        "    branch (c, c) \\x1__bs[0] ;\n    branch (d, c) \\x1__bs[1] ;\n    analog begin\n        \
         V(\\x1__bs[0] ) <+ 1m*I(\\x1__bs[0] ) - 3;\n        I(\\x1__bs[1] ) <+ 1m*V(\\x1__bs[1] \
         );\n        I(o) <+ 1e-4*I(\\x1__bs[0] );\n    end\n",
    );
    // `name`: the element from `tied` to `to`, with `ohms` and `volts`, `read` times its
    // flow at `at`, and 1 mS from `d` to `other`
    let check = |name: &str, what: &str, numbers: &Numbers, point: usize| {
        let (tied, at, other, flow, ohms, volts, read) = if name == "vb_across_star" {
            ("c", "o", "c", "flow(x1__bs[0])", 1e-3, -3.0, 1e-4)
        } else {
            ("q[0]", "c", "q[1]", "flow(x1__br[0])", 2e3, 2e-3, 3.0)
        };
        // the terminals and the flow of the element: the nets of the bus of the instance
        // are one node with the nets that they are tied to
        assert_eq!(numbers.nodes.len(), if name == "vb_across_star" { 5 } else { 6 }, "{what}");
        let [tied, at, other, d, flow] = [tied, at, other, "d", flow].map(|it| numbers.index(it));
        assert_eq!(flow, numbers.nodes.len() - 1, "{what}: {:?}", numbers.nodes);
        let current = potential_at(flow, point);
        let near = |val: f64, expected: f64| (val - expected).abs() <= 1e-12 * expected.abs();
        // 1 mS from d to the other net
        let through = 1e-3 * (potential_at(d, point) - potential_at(other, point));
        let mut expected = vec![0.0; numbers.nodes.len()];
        expected[d] += through;
        expected[other] -= through;
        // the flow of the element leaves the net that is tied and enters the same node
        expected[tied] += 0.0;
        expected[at] += read * current;
        // no potential is across the element
        expected[flow] += volts + ohms * current;
        for (k, node) in numbers.nodes.iter().enumerate().skip(1) {
            let (resist, react) = numbers.residual(k);
            assert!(
                near(resist, expected[k]) || (k == other && (resist - expected[k]).abs() < 1e-15),
                "{what}: the residual of {node} is {resist:e}, by hand {:e}",
                expected[k]
            );
            assert_eq!(react, 0.0, "{what}: the reactive residual of {node}");
        }
        let mut matrix = numbers.matrix();
        for (row, column, expected) in [
            (at, flow, read),
            (flow, flow, ohms),
            (d, d, 1e-3),
            (d, other, -1e-3),
            (other, d, -1e-3),
            (other, other, 1e-3),
        ] {
            let entry = matrix.remove(&(row, column));
            assert_eq!(entry, Some((expected, 0.0)), "{what}: the entry {row}, {column}");
        }
        // what leaves the one node enters it: nothing, where the two ends have entries
        for entry in [(tied, flow), (flow, tied)] {
            let found = matrix.remove(&entry).unwrap_or((0.0, 0.0));
            assert_eq!(found, (0.0, 0.0), "{what}: the entry {}, {}", entry.0, entry.1);
        }
        assert!(matrix.is_empty(), "{what}: more matrix entries than those of the elements");
    };
    let names = ["vb_across", "vb_across_star"];
    instance_twins("inst_across", [LEAF, LEAF], &src, &twin, Some(&direct), &names, &check)?;

    // the flow of the element by a path
    let by_path = format!(
        "{LEAF}{}{KEEPER}",
        top(
            "vb_across_path",
            "    vb_quiet x1({q[0], d}, q, c);\n    analog I(c) <+ 3*I(x1.br[0]);\n"
        )
    );
    for compact in [false, true] {
        let libs = compile("inst_across_path", &by_path, compact)?;
        for point in [0, 1] {
            let what = format!("vb_across_path compact={compact} point {point}");
            check(
                "vb_across_path",
                &what,
                &Numbers::at(module(libs, "vb_across_path"), point)?,
                point,
            );
        }
    }
    Ok(())
}

// A net of the module that has the instance with the name `refused`, which is the word that
// the flattening writes for the net of a connection that it has refused: a net as any other.
// `vb_refused_tied`: `vb_bank` at `{refused, p[0], refused}`, tied. `vb_refused_at`: at a
// part of a bus of that name, against its range, in place. `vb_refused_open`: the port `a`
// left open beside that bus. Each beside the module written by hand, as in
// [`in_an_instance`] and [`in_an_instance_tied`]: the same library, and the numbers worked
// out by hand.
// Then a bus port without a potential at `{refused, e}`: refused at the instantiation,
// once, as it is at `{d, e}` ([`refused_in_an_instance`]). (Before, that error was not said
// for a net of this name, and the errors were those of the flattened text.)
pub fn net_named_refused() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    // `refused` is a net, or a bus of the range `range`
    let host = |name: &str, range: &str, items: &str| {
        format!(
            "\nmodule {name}(p, q, refused);\n    inout [0:2] p, q;\n    inout {range}refused;\n    \
             electrical [0:2] p, q;\n    electrical {range}refused;\n{items}endmodule\n"
        )
    };
    let src = [
        host("vb_refused_tied", "", "    vb_bank x1({refused, p[0], refused}, q);\n"),
        host("vb_refused_at", "[0:2] ", "    vb_bank x1(refused[2:0], q);\n"),
        host("vb_refused_open", "[0:2] ", "    vb_bank x1(.b(refused));\n"),
    ]
    .concat();
    let tied = nets(&["refused", "p[0]", "refused"]);
    let twin = [
        host(
            "vb_refused_tied",
            "",
            &(bank_flat("x1", "x1__a", "q[0:2]") + &ties("x1__a", "[0:2]", 0, &tied)),
        ),
        host("vb_refused_at", "[0:2] ", &bank_flat("x1", "refused[2:0]", "q[0:2]")),
        host(
            "vb_refused_open",
            "[0:2] ",
            &(bank_flat("x1", "x1__a", "refused[0:2]") + &ties("x1__a", "[0:2]", 0, &[])),
        ),
    ]
    .concat();
    let q = ["q[0]", "q[1]", "q[2]"];
    let bits = ["refused[0]", "refused[1]", "refused[2]"];
    let against = ["refused[2]", "refused[1]", "refused[0]"];
    let open = ["x1__a[0]", "x1__a[1]", "x1__a[2]"];
    let direct = [
        host("vb_refused_tied", "", &bank_direct(["refused", "p[0]", "refused"], q)),
        host("vb_refused_at", "[0:2] ", &bank_direct(against, q)),
        host(
            "vb_refused_open",
            "[0:2] ",
            &(ties("x1__a", "[0:2]", 0, &[]) + &bank_direct(open, bits)),
        ),
    ]
    .concat();
    let cases = [
        ("vb_refused_tied", bank(["refused", "p[0]", "refused"], q)),
        ("vb_refused_at", bank(against, q)),
        ("vb_refused_open", bank(open, bits)),
    ];
    for (what, desc, numbers) in instance_twins_of_elements(
        "inst_refused_net",
        [LEAVES, LEAVES],
        &src,
        &twin,
        Some(&direct),
        &cases,
    )? {
        // the terminals, and the three nets of the port that is left open
        let own = if what.contains("vb_refused_open") { 3 } else { 0 };
        assert_eq!(numbers.nodes.len(), 1 + desc.num_terminals as usize + own, "{what}");
    }

    let src = "`include \"disciplines.vams\"\nmodule vb_leaf(a, c);\n    inout [0:1] a;\n    \
               inout c;\n    current [0:1] a;\n    electrical c;\n    branch (a) bg;\n    analog \
               begin\n        I(bg[0]) <+ 1m*V(c);\n        I(bg[1]) <+ 2m*V(c);\n    end\n\
               endmodule\n\nmodule vb_top(p, c, e, refused);\n    inout [0:1] p;\n    inout c, e, \
               refused;\n    current [0:1] p;\n    current e, refused;\n    electrical c;\n    \
               vb_leaf x1({refused, e}, c);\nendmodule\n";
    let said = ["vector branch 'bg'", "'vb_leaf'", "port 'a'", "no potential", "'x1'"];
    refused_at_the_instantiation("inst_refused_net_e7", src, &said)
}

// The rest of the declaration (Syntax 3-9): a part of a bus as a terminal
// ("net_identifier [ constant_range_expression ]") and a range on the name of the branch
// ("branch_identifier [ range ]"). The standard has the syntax of both and no sentence on
// either. A part is what it is at the port of an instance: its nets in the order that it
// is written, whatever the direction of the bus. The range names the elements: its
// leftmost index is the element of the leftmost nets.
//
// `vb_part`: a bank of conductances from the part `a[3:1]` of a bus of five nets to a bus
// of three whose range falls, under the names `br[7]` to `br[5]`. `br[7]` joins the
// leftmost nets, `a[3]` and `b[2]`, and `br[5]` joins `a[1]` and `b[0]`; `a[0]` and `a[4]`
// carry nothing. Element `br[k]` has k mS and a source of k uA, which tells its direction:
// the residuals and the matrix entries are on the nets of the part.
// `vb_part_star`: from a scalar net to a part that is written against its bus, with a range
// that rises from 1: `bs[1]` joins `c` and `a[1]`.
// `vb_part_bit`: a part of one net to the ground is a vector of one element (`bg[4]`), and
// a bit that a constant expression selects is a scalar net (`s` joins `a[3]` and `a[0]`).
pub fn part_and_named_range() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    const TWIN: &str = r#"
module vb_part_ref(a, b);
    inout [0:4] a;
    inout [2:0] b;
    electrical [0:4] a;
    electrical [2:0] b;
    parameter real g = 1m;
    branch (a[3], b[2]) \br[7] ;
    branch (a[2], b[1]) \br[6] ;
    branch (a[1], b[0]) \br[5] ;
    analog begin
        I(\br[5] ) <+ g*5*V(\br[5] ) + 1u*5;
        I(\br[6] ) <+ g*6*V(\br[6] ) + 1u*6;
        I(\br[7] ) <+ g*7*V(\br[7] ) + 1u*7;
    end
endmodule

module vb_part_star_ref(a, c);
    inout [5:0] a;
    inout c;
    electrical [5:0] a;
    electrical c;
    parameter real g = 1m;
    branch (c, a[1]) \bs[1] ;
    branch (c, a[2]) \bs[2] ;
    branch (c, a[3]) \bs[3] ;
    analog begin
        I(\bs[1] ) <+ g*1*V(\bs[1] ) + 1u*1;
        I(\bs[2] ) <+ g*2*V(\bs[2] ) + 1u*2;
        I(\bs[3] ) <+ g*3*V(\bs[3] ) + 1u*3;
    end
endmodule

module vb_part_bit_ref(a);
    inout [0:3] a;
    electrical [0:3] a;
    branch (a[2]) \bg[4] ;
    branch (a[3], a[0]) s;
    analog begin
        I(\bg[4] ) <+ 3m*V(\bg[4] ) + 3u;
        I(s) <+ 2m*V(s) + 2u;
    end
endmodule
"#;
    const SRC: &str = r#"
module vb_part(a, b);
    inout [0:4] a;
    inout [2:0] b;
    electrical [0:4] a;
    electrical [2:0] b;
    parameter real g = 1m;
    genvar i;
    branch (a[3:1], b) br[7:5];
    analog begin
        for (i = 5; i < 8; i = i + 1)
            I(br[i]) <+ g*i*V(br[i]) + 1u*i;
    end
endmodule

module vb_part_star(a, c);
    inout [5:0] a;
    inout c;
    electrical [5:0] a;
    electrical c;
    parameter real g = 1m;
    genvar i;
    branch (c, a[1:3]) bs[1:3];
    analog begin
        for (i = 1; i < 4; i = i + 1)
            I(bs[i]) <+ g*i*V(bs[i]) + 1u*i;
    end
endmodule

module vb_part_bit(a);
    inout [0:3] a;
    electrical [0:3] a;
    branch (a[2:2]) bg[4:4];
    branch (a[1+2], a[0]) s;
    analog begin
        I(bg[4]) <+ 3m*V(bg[4]) + 3u;
        I(s) <+ 2m*V(s) + 2u;
    end
endmodule
"#;
    // an element with `weight` mS and `weight` uA
    let element = |weight: i32, hi: String, lo: Option<String>| -> Element {
        (hi, lo, 1e-3 * f64::from(weight), 1e-6 * f64::from(weight))
    };
    // br[7] joins a[3] and b[2], br[6] joins a[2] and b[1], br[5] joins a[1] and b[0]
    let part = (5..8).map(|k| element(k, bit("a", k - 4), Some(bit("b", k - 5)))).collect();
    // bs[k] joins c and a[k]
    let star = (1..4).map(|k| element(k, "c".to_owned(), Some(bit("a", k)))).collect();
    let part_bit = vec![element(3, bit("a", 2), None), element(2, bit("a", 3), Some(bit("a", 0)))];
    let cases = [("vb_part", part), ("vb_part_star", star), ("vb_part_bit", part_bit)];
    // `vb_part` by hand: eight terminals in the order of the ports, and 12 matrix entries,
    // four for each element, none at a[0] and a[4]. The potentials of the unknowns 1 to 8
    // are 1/16, 1/4, 9/16, 1, 25/16, 9/4, 49/16 and 4. br[7], a[3] to b[2]: 7 mS at 1 - 4 V
    // and 7 uA; br[6], a[2] to b[1]: 6 mS at 9/16 - 49/16 V and 6 uA; br[5], a[1] to b[0]:
    // 5 mS at 1/4 - 9/4 V and 5 uA.
    let check_part = |what: &str, numbers: &Numbers| {
        let nodes = ["gnd", "a[0]", "a[1]", "a[2]", "a[3]", "a[4]", "b[0]", "b[1]", "b[2]"];
        assert_eq!(numbers.nodes, nodes, "{what}");
        assert_eq!(numbers.entries.len(), 12, "{what}");
        for (hi, lo, flow) in [
            ("a[3]", "b[2]", 7e-3 * (1.0 - 4.0) + 7e-6),
            ("a[2]", "b[1]", 6e-3 * (0.5625 - 3.0625) + 6e-6),
            ("a[1]", "b[0]", 5e-3 * (0.25 - 2.25) + 5e-6),
        ] {
            let (at_hi, at_lo) =
                (numbers.residual(numbers.index(hi)), numbers.residual(numbers.index(lo)));
            assert!(close(at_hi.0, flow), "{what} at {hi}: {:e}", at_hi.0);
            assert!(close(at_lo.0, -flow), "{what} at {lo}: {:e}", at_lo.0);
        }
        for unused in ["a[0]", "a[4]"] {
            assert_eq!(numbers.residual(numbers.index(unused)), (0.0, 0.0), "{what} at {unused}");
        }
    };
    // the twin first, which has its branches written out
    let mut twin_libs = Vec::new();
    for compact in [false, true] {
        let libs = compile("parts_ref", TWIN, compact)?;
        let twin = module(libs, "vb_part_ref");
        check_part(&format!("vb_part_ref compact={compact}"), &Numbers::of(twin)?);
        twin_libs.push((compact, libs));
    }
    // the file of the twins is compiled above: its modules are those
    let mut kept = |compact: bool| -> Result<&'static [OsdiDescriptor]> {
        Ok(twin_libs.iter().find(|it| it.0 == compact).expect("compiled above").1)
    };
    for (what, desc, numbers) in twins_of("parts", &mut kept, SRC, &cases)? {
        // no unknown but the terminals
        assert_eq!(desc.num_terminals, desc.num_nodes, "{what}");
        if what.starts_with("vb_part ") {
            check_part(&what, &numbers);
        }
    }
    Ok(())
}

// The bounds of a part of a bus are constant integer expressions, with the operators that
// the index of a bit has: a shift, a comparison and `?:` beside `+ - * / %`. A part is the
// same thing as a terminal of a branch and at the port of an instance
// ([`part_bounds_at_a_port`]), so each operator is in both places. Every module has a twin
// with the bounds written as integer literals, which is held against what the part says,
// worked out by hand; the module has the descriptor and the numbers of its twin.
//
// From the part of the bus `a` of four nets to the net `c`, element `br[k]` with k + 1 mS
// and a source of k + 1 uA, which tells its direction:
// `vb_shift`: `a[1<<1:2>>1]` is `a[2:1]`, so `br[0]` joins `a[2]` and `c`, `br[1]` joins
// `a[1]` and `c`, and `a[0]` and `a[3]` carry nothing.
// `vb_compare`: `a[1<0:(2>1)+(3>=3)]` is `a[0:2]`, three elements.
// `vb_select`: `a[(1>0)?3:0 : (1==0)?0:2]` is `a[3:2]`, behind the net `c`: `br[0]` joins
// `c` and `a[3]`.
pub fn part_bounds_by_operators() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    const TWIN: &str = r#"
module vb_shift_ref(a, c);
    inout [0:3] a;
    inout c;
    electrical [0:3] a;
    electrical c;
    branch (a[2:1], c) br;
    analog begin
        I(br[0]) <+ 1m*V(br[0]) + 1u;
        I(br[1]) <+ 2m*V(br[1]) + 2u;
    end
endmodule

module vb_compare_ref(a, c);
    inout [0:3] a;
    inout c;
    electrical [0:3] a;
    electrical c;
    branch (a[0:2], c) br;
    analog begin
        I(br[0]) <+ 1m*V(br[0]) + 1u;
        I(br[1]) <+ 2m*V(br[1]) + 2u;
        I(br[2]) <+ 3m*V(br[2]) + 3u;
    end
endmodule

module vb_select_ref(a, c);
    inout [0:3] a;
    inout c;
    electrical [0:3] a;
    electrical c;
    branch (c, a[3:2]) br;
    analog begin
        I(br[0]) <+ 1m*V(br[0]) + 1u;
        I(br[1]) <+ 2m*V(br[1]) + 2u;
    end
endmodule
"#;
    const SRC: &str = r#"
module vb_shift(a, c);
    inout [0:3] a;
    inout c;
    electrical [0:3] a;
    electrical c;
    branch (a[1<<1:2>>1], c) br;
    analog begin
        I(br[0]) <+ 1m*V(br[0]) + 1u;
        I(br[1]) <+ 2m*V(br[1]) + 2u;
    end
endmodule

module vb_compare(a, c);
    inout [0:3] a;
    inout c;
    electrical [0:3] a;
    electrical c;
    branch (a[1<0:(2>1)+(3>=3)], c) br;
    analog begin
        I(br[0]) <+ 1m*V(br[0]) + 1u;
        I(br[1]) <+ 2m*V(br[1]) + 2u;
        I(br[2]) <+ 3m*V(br[2]) + 3u;
    end
endmodule

module vb_select(a, c);
    inout [0:3] a;
    inout c;
    electrical [0:3] a;
    electrical c;
    branch (c, a[(1>0)?3:0 : (1==0)?0:2]) br;
    analog begin
        I(br[0]) <+ 1m*V(br[0]) + 1u;
        I(br[1]) <+ 2m*V(br[1]) + 2u;
    end
endmodule
"#;
    // an element with `weight` mS and `weight` uA
    let element = |weight: i32, hi: String, lo: String| -> Element {
        (hi, Some(lo), 1e-3 * f64::from(weight), 1e-6 * f64::from(weight))
    };
    let c = || "c".to_owned();
    let cases = [
        ("vb_shift", vec![element(1, bit("a", 2), c()), element(2, bit("a", 1), c())]),
        (
            "vb_compare",
            vec![
                element(1, bit("a", 0), c()),
                element(2, bit("a", 1), c()),
                element(3, bit("a", 2), c()),
            ],
        ),
        ("vb_select", vec![element(1, c(), bit("a", 3)), element(2, c(), bit("a", 2))]),
    ];
    for (what, desc, numbers) in twins("part_bounds", TWIN, SRC, &cases)? {
        // no unknown but the terminals, in the order of the ports
        assert_eq!(desc.num_terminals, desc.num_nodes, "{what}");
        assert_eq!(numbers.nodes, ["gnd", "a[0]", "a[1]", "a[2]", "a[3]", "c"], "{what}");
    }
    Ok(())
}

// The bounds of a part of a bus at the port of an instance, with the operators of
// [`part_bounds_by_operators`]. Each module has an instance of `vb_pair`, which has 1 mS and
// 1 uA from the bit `p[0]` of its port to `q` and 2 mS and 2 uA from `p[1]`, and the
// leftmost net of the part is `p[0]`. Its twin has the bounds written as integer literals
// and is held against what the part says; the module has the descriptor and the numbers of
// its twin.
// `vb_at_shift`: `a[1<<1:2>>1]` is `a[2:1]`, so `a[2]` has the 1 mS and `a[1]` the 2 mS.
// `vb_at_compare`: `a[1<0:(2>1)+(0>=1)]` is `a[0:1]`.
// `vb_at_select`: `{a[(1>0)?3:0 : (1==0)?0:2]}`, the part in a concatenation, is `a[3:2]`.
pub fn part_bounds_at_a_port() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    const PAIR: &str = r#"
module vb_pair(p, q);
    inout [0:1] p;
    inout q;
    electrical [0:1] p;
    electrical q;
    analog begin
        I(p[0], q) <+ 1m*V(p[0], q) + 1u;
        I(p[1], q) <+ 2m*V(p[1], q) + 2u;
    end
endmodule
"#;
    const AT_TWIN: &str = r#"
module vb_at_shift_ref(a, c);
    inout [0:3] a;
    inout c;
    electrical [0:3] a;
    electrical c;
    vb_pair x1(a[2:1], c);
endmodule

module vb_at_compare_ref(a, c);
    inout [0:3] a;
    inout c;
    electrical [0:3] a;
    electrical c;
    vb_pair x1(a[0:1], c);
endmodule

module vb_at_select_ref(a, c);
    inout [0:3] a;
    inout c;
    electrical [0:3] a;
    electrical c;
    vb_pair x1({a[3:2]}, c);
endmodule
"#;
    const AT_SRC: &str = r#"
module vb_at_shift(a, c);
    inout [0:3] a;
    inout c;
    electrical [0:3] a;
    electrical c;
    vb_pair x1(a[1<<1:2>>1], c);
endmodule

module vb_at_compare(a, c);
    inout [0:3] a;
    inout c;
    electrical [0:3] a;
    electrical c;
    vb_pair x1(a[1<0:(2>1)+(0>=1)], c);
endmodule

module vb_at_select(a, c);
    inout [0:3] a;
    inout c;
    electrical [0:3] a;
    electrical c;
    vb_pair x1({a[(1>0)?3:0 : (1==0)?0:2]}, c);
endmodule
"#;
    // an element with `weight` mS and `weight` uA from `a[k]` to `c`
    let element = |weight: i32, k: i32| -> Element {
        (bit("a", k), Some("c".to_owned()), 1e-3 * f64::from(weight), 1e-6 * f64::from(weight))
    };
    // the leftmost net of the part is `p[0]`, with 1 mS and 1 uA to `c`
    let at_cases = [
        ("vb_at_shift", [element(1, 2), element(2, 1)]),
        ("vb_at_compare", [element(1, 0), element(2, 1)]),
        ("vb_at_select", [element(1, 3), element(2, 2)]),
    ];
    for compact in [false, true] {
        // the twins first: the module of the instance and three modules that have one
        let twin_libs = compile("part_bounds_at_ref", &format!("{PAIR}{AT_TWIN}"), compact)?;
        assert_eq!(twin_libs.len(), 4, "compact={compact}");
        let mut expected = Vec::new();
        for (name, elements) in &at_cases {
            let twin = module(twin_libs, &format!("{name}_ref"));
            let numbers = Numbers::of(twin)?;
            holds(&format!("{name}_ref compact={compact}"), &numbers, elements);
            expected.push((twin, numbers));
        }

        let libs = compile("part_bounds_at", &format!("{PAIR}{AT_SRC}"), compact)?;
        assert_eq!(libs.len(), 4, "compact={compact}");
        for ((name, elements), (twin, twin_numbers)) in at_cases.iter().zip(expected) {
            let what = format!("{name} compact={compact}");
            let desc = module(libs, name);
            // nodes, matrix entries and their flags
            assert_eq!(format!("{desc:?}"), format!("{twin:?}"), "{what}");
            let numbers = Numbers::of(desc)?;
            holds(&what, &numbers, elements);
            assert_eq!(numbers, twin_numbers, "{what}");
            assert_eq!(numbers.nodes, ["gnd", "a[0]", "a[1]", "a[2]", "a[3]", "c"], "{what}");
        }
    }
    Ok(())
}

/// Compiles the twins and then the modules of `cases`, with `-s` and without, each time
/// behind `front`: the `others` modules that they have instances of. Each twin `<name>_ref`
/// holds against the elements of `<name>`, and `<name>` has the descriptor and the numbers
/// of its twin. A module has the bus port `a` of four nets and the port `c`, and no unknown
/// but these.
fn twins_with_instances(
    file: &str,
    front: &str,
    others: usize,
    twin_src: &str,
    src: &str,
    cases: &[(&str, Vec<Element>)],
) -> Result<()> {
    for compact in [false, true] {
        let twin_libs = compile(&format!("{file}_ref"), &format!("{front}{twin_src}"), compact)?;
        assert_eq!(twin_libs.len(), others + cases.len(), "compact={compact}");
        let mut expected = Vec::new();
        for (name, elements) in cases {
            let twin = module(twin_libs, &format!("{name}_ref"));
            let numbers = Numbers::of(twin)?;
            holds(&format!("{name}_ref compact={compact}"), &numbers, elements);
            expected.push((twin, numbers));
        }

        let libs = compile(file, &format!("{front}{src}"), compact)?;
        assert_eq!(libs.len(), others + cases.len(), "compact={compact}");
        for ((name, elements), (twin, twin_numbers)) in cases.iter().zip(expected) {
            let what = format!("{name} compact={compact}");
            let desc = module(libs, name);
            // nodes, matrix entries and their flags
            assert_eq!(format!("{desc:?}"), format!("{twin:?}"), "{what}");
            let numbers = Numbers::of(desc)?;
            holds(&what, &numbers, elements);
            assert_eq!(numbers, twin_numbers, "{what}");
            assert_eq!(numbers.nodes, ["gnd", "a[0]", "a[1]", "a[2]", "a[3]", "c"], "{what}");
        }
    }
    Ok(())
}

/// `weight` mS and `weight` uA from `a[k]` to `c`
fn to_c(weight: i32, k: i32) -> Element {
    (bit("a", k), Some("c".to_owned()), 1e-3 * f64::from(weight), 1e-6 * f64::from(weight))
}

// The index of a bit at the port of an instance, with the operators of
// [`part_bounds_by_operators`]: at a scalar port and in a concatenation. Each module has an
// instance of `vb_one`, which has 4 mS and 4 uA from `p` to `q`, and one of `vb_pair`, which
// has 1 mS and 1 uA from the bit `p[0]` of its port to `q` and 2 mS and 2 uA from `p[1]`; the
// leftmost net of the concatenation is `p[0]`. Its twin has the indices written as integer
// literals and is held against what they say; the module has the descriptor and the numbers
// of its twin.
// `vb_ix_shift`: `a[1<<1]` is `a[2]`, and `{a[6>>1], a[1>>1]}` is `{a[3], a[0]}`.
// `vb_ix_compare`: `a[1<0]` is `a[0]`, and `{a[(2>1)+(2==2)], a[0!=1]}` is `{a[2], a[1]}`.
// `vb_ix_select`: `a[(1>0)?3:0]` is `a[3]`, and `{a[(1==0)?0:1], a[1?2:3]}` is `{a[1], a[2]}`.
// `vb_ix_logic`: `a[1&&1]` is `a[1]`, and `{a[0||0], a[(1&&1)+(0||1)]}` is `{a[0], a[2]}`.
// `vb_ix_bits`: `a[7&3]` is `a[3]`, and `{a[2|0], a[(-2)~^0]}` is `{a[2], a[1]}`.
pub fn bit_index_at_a_port() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    const FRONT: &str = r#"
module vb_one(p, q);
    inout p, q;
    electrical p, q;
    analog I(p, q) <+ 4m*V(p, q) + 4u;
endmodule

module vb_pair(p, q);
    inout [0:1] p;
    inout q;
    electrical [0:1] p;
    electrical q;
    analog begin
        I(p[0], q) <+ 1m*V(p[0], q) + 1u;
        I(p[1], q) <+ 2m*V(p[1], q) + 2u;
    end
endmodule
"#;
    const TWIN: &str = r#"
module vb_ix_shift_ref(a, c);
    inout [0:3] a;
    inout c;
    electrical [0:3] a;
    electrical c;
    vb_one x1(a[2], c);
    vb_pair x2({a[3], a[0]}, c);
endmodule

module vb_ix_compare_ref(a, c);
    inout [0:3] a;
    inout c;
    electrical [0:3] a;
    electrical c;
    vb_one x1(a[0], c);
    vb_pair x2({a[2], a[1]}, c);
endmodule

module vb_ix_select_ref(a, c);
    inout [0:3] a;
    inout c;
    electrical [0:3] a;
    electrical c;
    vb_one x1(a[3], c);
    vb_pair x2({a[1], a[2]}, c);
endmodule

module vb_ix_logic_ref(a, c);
    inout [0:3] a;
    inout c;
    electrical [0:3] a;
    electrical c;
    vb_one x1(a[1], c);
    vb_pair x2({a[0], a[2]}, c);
endmodule

module vb_ix_bits_ref(a, c);
    inout [0:3] a;
    inout c;
    electrical [0:3] a;
    electrical c;
    vb_one x1(a[3], c);
    vb_pair x2({a[2], a[1]}, c);
endmodule
"#;
    const SRC: &str = r#"
module vb_ix_shift(a, c);
    inout [0:3] a;
    inout c;
    electrical [0:3] a;
    electrical c;
    vb_one x1(a[1<<1], c);
    vb_pair x2({a[6>>1], a[1>>1]}, c);
endmodule

module vb_ix_compare(a, c);
    inout [0:3] a;
    inout c;
    electrical [0:3] a;
    electrical c;
    vb_one x1(a[1<0], c);
    vb_pair x2({a[(2>1)+(2==2)], a[0!=1]}, c);
endmodule

module vb_ix_select(a, c);
    inout [0:3] a;
    inout c;
    electrical [0:3] a;
    electrical c;
    vb_one x1(a[(1>0)?3:0], c);
    vb_pair x2({a[(1==0)?0:1], a[1?2:3]}, c);
endmodule

module vb_ix_logic(a, c);
    inout [0:3] a;
    inout c;
    electrical [0:3] a;
    electrical c;
    vb_one x1(a[1&&1], c);
    vb_pair x2({a[0||0], a[(1&&1)+(0||1)]}, c);
endmodule

module vb_ix_bits(a, c);
    inout [0:3] a;
    inout c;
    electrical [0:3] a;
    electrical c;
    vb_one x1(a[7&3], c);
    vb_pair x2({a[2|0], a[(-2)~^0]}, c);
endmodule
"#;
    // `vb_one` at the first net, `p[0]` and `p[1]` of `vb_pair` at the next two
    let cases = [
        ("vb_ix_shift", vec![to_c(4, 2), to_c(1, 3), to_c(2, 0)]),
        ("vb_ix_compare", vec![to_c(4, 0), to_c(1, 2), to_c(2, 1)]),
        ("vb_ix_select", vec![to_c(4, 3), to_c(1, 1), to_c(2, 2)]),
        ("vb_ix_logic", vec![to_c(4, 1), to_c(1, 0), to_c(2, 2)]),
        ("vb_ix_bits", vec![to_c(4, 3), to_c(1, 2), to_c(2, 1)]),
    ];
    twins_with_instances("bit_index_at", FRONT, 2, TWIN, SRC, &cases)
}

// The same where the module of the instance selects the bits of its port by the genvar of a
// loop: `vb_loop` is `vb_pair` written that way. The bit that such an index selects is one
// of the bus that the port is connected to, in its order or against it, which is known only
// where each net of the concatenation is.
// `vb_lx_shift`: `{a[1<<1], a[2>>1]}` is `{a[2], a[1]}`, against the order of `a`.
// `vb_lx_compare`: `{a[1<0], a[2>=2]}` is `{a[0], a[1]}`.
// `vb_lx_select`: `{a[(1>0)?3:0], a[(1==0)?0:2]}` is `{a[3], a[2]}`.
// `vb_lx_logic`: `{a[1&&1], a[(1&&1)+(0||1)]}` is `{a[1], a[2]}`.
// `vb_lx_bits`: `{a[3&2], a[(2|1)^0]}` is `{a[2], a[3]}`.
pub fn bit_index_at_a_port_of_a_loop() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    const FRONT: &str = r#"
module vb_loop(p, q);
    inout [0:1] p;
    inout q;
    electrical [0:1] p;
    electrical q;
    genvar i;
    analog begin
        for (i = 0; i < 2; i = i + 1)
            I(p[i], q) <+ (i + 1)*1m*V(p[i], q) + (i + 1)*1u;
    end
endmodule
"#;
    const TWIN: &str = r#"
module vb_lx_shift_ref(a, c);
    inout [0:3] a;
    inout c;
    electrical [0:3] a;
    electrical c;
    vb_loop x1({a[2], a[1]}, c);
endmodule

module vb_lx_compare_ref(a, c);
    inout [0:3] a;
    inout c;
    electrical [0:3] a;
    electrical c;
    vb_loop x1({a[0], a[1]}, c);
endmodule

module vb_lx_select_ref(a, c);
    inout [0:3] a;
    inout c;
    electrical [0:3] a;
    electrical c;
    vb_loop x1({a[3], a[2]}, c);
endmodule

module vb_lx_logic_ref(a, c);
    inout [0:3] a;
    inout c;
    electrical [0:3] a;
    electrical c;
    vb_loop x1({a[1], a[2]}, c);
endmodule

module vb_lx_bits_ref(a, c);
    inout [0:3] a;
    inout c;
    electrical [0:3] a;
    electrical c;
    vb_loop x1({a[2], a[3]}, c);
endmodule
"#;
    const SRC: &str = r#"
module vb_lx_shift(a, c);
    inout [0:3] a;
    inout c;
    electrical [0:3] a;
    electrical c;
    vb_loop x1({a[1<<1], a[2>>1]}, c);
endmodule

module vb_lx_compare(a, c);
    inout [0:3] a;
    inout c;
    electrical [0:3] a;
    electrical c;
    vb_loop x1({a[1<0], a[2>=2]}, c);
endmodule

module vb_lx_select(a, c);
    inout [0:3] a;
    inout c;
    electrical [0:3] a;
    electrical c;
    vb_loop x1({a[(1>0)?3:0], a[(1==0)?0:2]}, c);
endmodule

module vb_lx_logic(a, c);
    inout [0:3] a;
    inout c;
    electrical [0:3] a;
    electrical c;
    vb_loop x1({a[1&&1], a[(1&&1)+(0||1)]}, c);
endmodule

module vb_lx_bits(a, c);
    inout [0:3] a;
    inout c;
    electrical [0:3] a;
    electrical c;
    vb_loop x1({a[3&2], a[(2|1)^0]}, c);
endmodule
"#;
    // the leftmost net of the concatenation is `p[0]`, with 1 mS and 1 uA to `c`
    let cases = [
        ("vb_lx_shift", vec![to_c(1, 2), to_c(2, 1)]),
        ("vb_lx_compare", vec![to_c(1, 0), to_c(2, 1)]),
        ("vb_lx_select", vec![to_c(1, 3), to_c(2, 2)]),
        ("vb_lx_logic", vec![to_c(1, 1), to_c(2, 2)]),
        ("vb_lx_bits", vec![to_c(1, 2), to_c(2, 3)]),
    ];
    twins_with_instances("bit_index_loop", FRONT, 1, TWIN, SRC, &cases)
}

// The replication constant of a concatenation at the port of an instance, with the same
// operators: "a joining together of that many copies of the concatenation" (Verilog-AMS
// 2023, 4.2.13), which is connected to an input port. Each module has an instance of
// `vb_in`, which has 1 mS and 1 uA from the bit `d[0]` of its input port to `q` and 2 mS and
// 2 uA from `d[1]`. Its twin has the constants written as integer literals.
// `vb_rep_shift`: `{1<<1{a[1]}}` is two copies of `a[1]`, which has both bits of the port.
// `vb_rep_compare`: `{a[0], {1>2{a[2]}}, {2>1{a[3]}}}` is `a[0]`, no copy of `a[2]` ("a
// replication with a zero replication constant ... is ignored") and one of `a[3]`.
// `vb_rep_select`: `{(1>0)?2:0{a[3]}}` is two copies of `a[3]`.
// `vb_rep_logic`: `{(1&&1)+(0||1){a[0]}}` is two copies of `a[0]`.
// `vb_rep_bits`: `{{3&1{a[2]}}, {1^0{a[1]}}}` is one copy of `a[2]` and one of `a[1]`.
pub fn replication_constant_by_operators() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    const FRONT: &str = r#"
module vb_in(d, q);
    input [0:1] d;
    inout q;
    electrical [0:1] d;
    electrical q;
    analog begin
        I(d[0], q) <+ 1m*V(d[0], q) + 1u;
        I(d[1], q) <+ 2m*V(d[1], q) + 2u;
    end
endmodule
"#;
    const TWIN: &str = r#"
module vb_rep_shift_ref(a, c);
    inout [0:3] a;
    inout c;
    electrical [0:3] a;
    electrical c;
    vb_in x1({2{a[1]}}, c);
endmodule

module vb_rep_compare_ref(a, c);
    inout [0:3] a;
    inout c;
    electrical [0:3] a;
    electrical c;
    vb_in x1({a[0], {0{a[2]}}, {1{a[3]}}}, c);
endmodule

module vb_rep_select_ref(a, c);
    inout [0:3] a;
    inout c;
    electrical [0:3] a;
    electrical c;
    vb_in x1({2{a[3]}}, c);
endmodule

module vb_rep_logic_ref(a, c);
    inout [0:3] a;
    inout c;
    electrical [0:3] a;
    electrical c;
    vb_in x1({2{a[0]}}, c);
endmodule

module vb_rep_bits_ref(a, c);
    inout [0:3] a;
    inout c;
    electrical [0:3] a;
    electrical c;
    vb_in x1({{1{a[2]}}, {1{a[1]}}}, c);
endmodule
"#;
    const SRC: &str = r#"
module vb_rep_shift(a, c);
    inout [0:3] a;
    inout c;
    electrical [0:3] a;
    electrical c;
    vb_in x1({1<<1{a[1]}}, c);
endmodule

module vb_rep_compare(a, c);
    inout [0:3] a;
    inout c;
    electrical [0:3] a;
    electrical c;
    vb_in x1({a[0], {1>2{a[2]}}, {2>1{a[3]}}}, c);
endmodule

module vb_rep_select(a, c);
    inout [0:3] a;
    inout c;
    electrical [0:3] a;
    electrical c;
    vb_in x1({(1>0)?2:0{a[3]}}, c);
endmodule

module vb_rep_logic(a, c);
    inout [0:3] a;
    inout c;
    electrical [0:3] a;
    electrical c;
    vb_in x1({(1&&1)+(0||1){a[0]}}, c);
endmodule

module vb_rep_bits(a, c);
    inout [0:3] a;
    inout c;
    electrical [0:3] a;
    electrical c;
    vb_in x1({{3&1{a[2]}}, {1^0{a[1]}}}, c);
endmodule
"#;
    // the leftmost net of the concatenation is `d[0]`, with 1 mS and 1 uA to `c`
    let cases = [
        ("vb_rep_shift", vec![to_c(1, 1), to_c(2, 1)]),
        ("vb_rep_compare", vec![to_c(1, 0), to_c(2, 3)]),
        ("vb_rep_select", vec![to_c(1, 3), to_c(2, 3)]),
        ("vb_rep_logic", vec![to_c(1, 0), to_c(2, 0)]),
        ("vb_rep_bits", vec![to_c(1, 2), to_c(2, 1)]),
    ];
    twins_with_instances("replication_constant", FRONT, 1, TWIN, SRC, &cases)
}

// The forms of the rest of the declaration compile, with `-s` and without: a range on the
// name of the branch, a part of a bus as a terminal, a bit that a constant expression
// selects. (Each was refused before: [`not_supported`] has what still is.)
//
// A module with such a vector branch is the module of an instance as any module with a
// vector branch is: the instance is the branch on the nets of the module that has it.
pub fn declaration_forms() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    let cases = [
        "branch (a, b) br[0:3];\nanalog I(br[0]) <+ 1m*V(br[0]);",
        "branch (a, b) br[4:1];\nanalog I(br[4]) <+ 1m*V(br[1]);",
        "branch (a[1:2], b[1:2]) br;\nanalog I(br[0]) <+ 1m*V(br[0]);",
        "branch (a[2:1], v) br;\nanalog V(br[1]) <+ 1k*I(br[1]);",
        "branch (a[1:2]) br[8:9];\nanalog I(br[9]) <+ 1m*V(br[8]);",
        "branch (a[2-1], b[0]) s;\nanalog I(s) <+ 1m*V(s);",
        "branch (a[2-1], v) br;\nanalog I(br[1]) <+ 1m*V(br[0]);",
    ];
    let wrong = outcomes("declaration_forms", &cases, true)?;
    assert!(wrong.is_empty(), "{} of {}:\n{}", wrong.len(), 2 * cases.len(), wrong.join("\n"));

    // An instance of a module with such a branch is that branch on the nets of the module
    // that has the instance, with its range: `br[2]` joins the leftmost nets of the two
    // parts, `a[0]` and `b[2]`, and `br[1]` joins `a[1]` and `b[1]`. The module is held
    // beside the module that is written by hand, as in [`in_an_instance`]: the same library,
    // byte for byte, and the numbers of the two elements at two operating points.
    const LEAF: &str = r#"
module vb_leaf(a, b);
    inout [0:2] a, b;
    electrical [0:2] a, b;
    branch (a[0:1], b[2:1]) br[2:1];
    analog begin
        I(br[2]) <+ 1m*V(br[2]) + 1u;
        I(br[1]) <+ 2m*V(br[1]) + 2u;
    end
endmodule
"#;
    let top = |items: &str| {
        format!(
            "\nmodule vb_top(a, b);\n    inout [0:2] a, b;\n    electrical [0:2] a, \
             b;\n{items}endmodule\n"
        )
    };
    let by_hand = "    branch (a[0:1], b[2:1]) x1__br[2:1];\n    analog begin\n        \
                   I(x1__br[2]) <+ 1m*V(x1__br[2]) + 1u;\n        I(x1__br[1]) <+ \
                   2m*V(x1__br[1]) + 2u;\n    end\n";
    let elements: Vec<Element> = vec![
        (bit("a", 0), Some(bit("b", 2)), 1e-3, 1e-6),
        (bit("a", 1), Some(bit("b", 1)), 2e-3, 2e-6),
    ];
    instance_twins_of_elements(
        "declaration_forms_instance",
        [LEAF, LEAF],
        &top("    vb_leaf x1(a, b);\n"),
        &top(by_hand),
        None,
        &[("vb_top", elements)],
    )?;
    Ok(())
}

// The branch of a bus port (3.12.1): "A port branch is a vector branch if the port
// identifier is a vector port." `branch (<t>) pb;` declares one port branch for each bit
// of the port, indexed from 0 at the leftmost bit as the port is declared, or by the range
// on its name. The flow of an element is the flow into its bit: `I(pb[k])` is what
// `I(<t[i]>)` is for that bit, an unknown of the module with the name `flow(<t[i]>)`.
//
// The twins read the flow into the bits with the port access function. `vb_port`: the bits
// `t[0]` and `t[2]` of a chain of two conductances, the flows with the weights 2 and 8 into
// `c`. `vb_port_down`: the same on a port whose range falls, with a range on the name of
// the branch: `pb[5]` is the leftmost bit, `o[3]`, and `pb[7]` is `o[1]`. Each twin holds
// against what the statements say, worked out by hand: what `c` carries, the matrix entries
// of `c` at the two flows, and the equation of each flow, which is the flow less what
// leaves the node of its bit through the module. Then the module with the branch has the
// descriptor and the numbers of its twin: the value that `I(pb[k])` reads is the value
// that `I(<t[i]>)` reads.
//
// A module that declares the branch and does not use it compiles. In an instance, the flow
// of an element is the flow into that bit of the port of the instance: what `I(<t[i]>)`
// reads there.
pub fn port_branch_of_a_bus_port() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    const TWIN: &str = r#"
module vb_port_ref(t, c);
    inout [0:2] t;
    inout c;
    electrical [0:2] t;
    electrical c;
    analog begin
        I(t[0], t[1]) <+ 1m*V(t[0], t[1]);
        I(t[1], t[2]) <+ 2m*V(t[1], t[2]);
        I(c) <+ 2.0*I(<t[0]>) + 8.0*I(<t[2]>);
    end
endmodule

module vb_port_down_ref(o, c);
    inout [3:1] o;
    inout c;
    electrical [3:1] o;
    electrical c;
    analog begin
        I(o[3], o[2]) <+ 1m*V(o[3], o[2]);
        I(o[2], o[1]) <+ 2m*V(o[2], o[1]);
        I(c) <+ 2.0*I(<o[3]>) + 8.0*I(<o[1]>);
    end
endmodule
"#;
    const SRC: &str = r#"
module vb_port(t, c);
    inout [0:2] t;
    inout c;
    electrical [0:2] t;
    electrical c;
    branch (<t>) pb;
    analog begin
        I(t[0], t[1]) <+ 1m*V(t[0], t[1]);
        I(t[1], t[2]) <+ 2m*V(t[1], t[2]);
        I(c) <+ 2.0*I(pb[0]) + 8.0*I(pb[2]);
    end
endmodule

module vb_port_down(o, c);
    inout [3:1] o;
    inout c;
    electrical [3:1] o;
    electrical c;
    branch (<o>) pb[5:7];
    analog begin
        I(o[3], o[2]) <+ 1m*V(o[3], o[2]);
        I(o[2], o[1]) <+ 2m*V(o[2], o[1]);
        I(c) <+ 2.0*I(pb[5]) + 8.0*I(pb[7]);
    end
endmodule
"#;
    // the bits of the chain from its 1 mS end: the first, the middle one and the last
    let cases = [("vb_port", ["t[0]", "t[1]", "t[2]"]), ("vb_port_down", ["o[3]", "o[2]", "o[1]"])];
    let check = |what: &str, desc: &'static OsdiDescriptor, numbers: &Numbers, bits: [&str; 3]| {
        // the four terminals and the flows into the first and the last bit
        assert_eq!((desc.num_terminals, desc.num_nodes), (4, 6), "{what}");
        let [first, middle, last] = bits.map(|bit| numbers.index(bit));
        let c = numbers.index("c");
        let into_first = numbers.index(&format!("flow(<{}>)", bits[0]));
        let into_last = numbers.index(&format!("flow(<{}>)", bits[2]));
        // `I(c) <+ 2.0*I(first) + 8.0*I(last)`
        let at_c = 2.0 * potential(into_first) + 8.0 * potential(into_last);
        assert!(close(numbers.residual(c).0, at_c), "{what} at c: {:e}", numbers.residual(c).0);
        let matrix = numbers.matrix();
        assert_eq!(matrix.get(&(c, into_first)), Some(&(2.0, 0.0)), "{what}: (c, the first flow)");
        assert_eq!(matrix.get(&(c, into_last)), Some(&(8.0, 0.0)), "{what}: (c, the last flow)");
        // what leaves the node of the first bit through the module is the 1 mS branch, and
        // what leaves that of the last bit is the 2 mS branch, against its direction
        let leaves_first = 1e-3 * (potential(first) - potential(middle));
        let leaves_last = -2e-3 * (potential(middle) - potential(last));
        for (flow, leaves, bit) in
            [(into_first, leaves_first, bits[0]), (into_last, leaves_last, bits[2])]
        {
            let (resist, react) = numbers.residual(flow);
            let equation = potential(flow) - leaves;
            assert!(
                close(resist, equation),
                "{what}: the equation of the flow into {bit}: {resist:e}"
            );
            assert_eq!(react, 0.0, "{what}: the equation of the flow into {bit}");
            assert_eq!(matrix.get(&(flow, flow)), Some(&(1.0, 0.0)), "{what}: the flow into {bit}");
        }
    };
    // the twins first, which read the flow into the bits with the port access function
    let mut expected = Vec::new();
    for compact in [false, true] {
        let twin_libs = compile("port_ref", TWIN, compact)?;
        assert_eq!(twin_libs.len(), cases.len(), "compact={compact}");
        for (name, bits) in cases {
            let twin = module(twin_libs, &format!("{name}_ref"));
            let numbers = Numbers::of(twin)?;
            check(&format!("{name}_ref compact={compact}"), twin, &numbers, bits);
            expected.push((twin, numbers));
        }
    }
    let mut expected = expected.into_iter();
    for compact in [false, true] {
        let libs = compile("port", SRC, compact)?;
        assert_eq!(libs.len(), cases.len(), "compact={compact}");
        for ((name, bits), (twin, twin_numbers)) in cases.into_iter().zip(&mut expected) {
            let what = format!("{name} compact={compact}");
            let desc = module(libs, name);
            // nodes, matrix entries and their flags
            assert_eq!(format!("{desc:?}"), format!("{twin:?}"), "{what}");
            let numbers = Numbers::of(desc)?;
            check(&what, desc, &numbers, bits);
            assert_eq!(numbers, twin_numbers, "{what}");
        }
    }

    // declared and not used, with a range on the name and with two names
    let unused = [
        "branch (<a>) pa;\nanalog I(b[0]) <+ 1m*V(b[0]);",
        "branch (<a>) pa[4:1], pb;\nanalog I(b[0]) <+ 1m*V(b[0]);",
    ];
    let wrong = outcomes("port_branch", &unused, true)?;
    assert!(wrong.is_empty(), "{} of {}:\n{}", wrong.len(), 2 * unused.len(), wrong.join("\n"));

    // An instance of a module with the branch of a bus port is the instance of the module
    // that reads the flow into the bit with the port access function: the file compiles to
    // the library of the file whose `vb_leaf` reads `I(<t[0]>)`, byte for byte, with `-s`
    // and without. That flow is the flow of the tie of the bit to its net: an unknown of
    // `vb_top` with the name `flow(x1__flow__t__0)`. By hand, at two operating points: the
    // flow leaves `a[0]` and enters the bit `x1__t[0]`, from where 1 mS leads to `a[1]`,
    // twice the flow leaves `b`, and the equation of the flow is the potential of zero of
    // the tie.
    let leaf = |branch: &str, reads: &str| {
        format!(
            "\nmodule vb_leaf(t, c);\n    inout [0:1] t;\n    inout c;\n    electrical [0:1] \
             t;\n    electrical c;\n{branch}    analog begin\n        I(t[0], t[1]) <+ 1m*V(t[0], \
             t[1]);\n        I(c) <+ 2.0*I({reads});\n    end\nendmodule\n"
        )
    };
    const TOP: &str = r#"
module vb_top(a, b);
    inout [0:1] a;
    inout b;
    electrical [0:1] a;
    electrical b;
    vb_leaf x1(a, b);
endmodule
"#;
    let check = |_: &str, what: &str, numbers: &Numbers, point: usize| {
        let at = |k: usize| potential_at(k, point);
        let unknowns = ["a[0]", "a[1]", "b", "x1__t[0]", "flow(x1__flow__t__0)"];
        assert_eq!(numbers.nodes.len(), 1 + unknowns.len(), "{what}: {:?}", numbers.nodes);
        let [a0, a1, b, t0, flow] = unknowns.map(|node| numbers.index(node));
        let through = 1e-3 * (at(t0) - at(a1));
        let by_hand = [
            (a0, at(flow)),
            (t0, through - at(flow)),
            (a1, -through),
            (b, 2.0 * at(flow)),
            (flow, at(t0) - at(a0)),
        ];
        for (node, value) in by_hand {
            let (resist, react) = numbers.residual(node);
            let node = &numbers.nodes[node];
            assert!(close(resist, value), "{what}: at {node} {resist:e}, by hand {value:e}");
            assert_eq!(react, 0.0, "{what}: at {node}");
        }
        let mut matrix = numbers.matrix();
        for (row, column, value) in [
            (a0, flow, 1.0),
            (t0, flow, -1.0),
            (t0, t0, 1e-3),
            (t0, a1, -1e-3),
            (a1, t0, -1e-3),
            (a1, a1, 1e-3),
            (b, flow, 2.0),
            (flow, a0, -1.0),
            (flow, t0, 1.0),
        ] {
            let entry = matrix.remove(&(row, column));
            let (row, column) = (&numbers.nodes[row], &numbers.nodes[column]);
            assert!(
                matches!(entry, Some((found, react)) if close(found, value) && react == 0.0),
                "{what}: ({row}, {column}) is {entry:?}, by hand {value:e}"
            );
        }
        assert!(matrix.is_empty(), "{what}: more matrix entries than by hand: {matrix:?}");
    };
    let front = [leaf("    branch (<t>) pb;\n", "pb[0]"), leaf("", "<t[0]>")];
    let front = [front[0].as_str(), front[1].as_str()];
    instance_twins("port_branch_instance", front, TOP, TOP, None, &["vb_top"], &check)?;
    Ok(())
}

/// Holds the numbers of a module at the operating point `point` against what is worked out
/// by hand from its conductances (`g` from the net `hi` to the net `lo`) and from one flow
/// that is an unknown: the flow `flow` of a branch with a potential of zero that leaves the
/// net `from` and enters the net `into`, and `weight` times that flow, which leaves the net
/// `at`. The residual of every unknown, and the matrix entries, of which there is no other.
fn holds_with_a_flow(
    what: &str,
    numbers: &Numbers,
    point: usize,
    conductances: &[(String, String, f64)],
    [flow, from, into]: [&str; 3],
    (weight, at): (f64, &str),
) {
    let value = |k: usize| potential_at(k, point);
    let mut residual = vec![0.0; numbers.nodes.len()];
    let mut matrix: BTreeMap<(usize, usize), f64> = BTreeMap::new();
    for (hi, lo, g) in conductances {
        let (hi, lo) = (numbers.index(hi), numbers.index(lo));
        let current = g * (value(hi) - value(lo));
        residual[hi] += current;
        residual[lo] -= current;
        for (row, column, sign) in [(hi, hi, 1.0), (hi, lo, -1.0), (lo, hi, -1.0), (lo, lo, 1.0)] {
            *matrix.entry((row, column)).or_insert(0.0) += sign * g;
        }
    }
    let [flow, from, into, at] = [flow, from, into, at].map(|node| numbers.index(node));
    for (node, times) in [(from, 1.0), (into, -1.0), (at, weight)] {
        residual[node] += times * value(flow);
        *matrix.entry((node, flow)).or_insert(0.0) += times;
    }
    // the equation of the flow is the potential of zero of its branch
    residual[flow] = value(into) - value(from);
    matrix.insert((flow, into), 1.0);
    matrix.insert((flow, from), -1.0);

    for (k, node) in numbers.nodes.iter().enumerate().skip(1) {
        let (resist, react) = numbers.residual(k);
        assert!(
            close(resist, residual[k]),
            "{what}: the residual of {node} is {resist:e}, by hand {:e}",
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
        "{what}: the matrix entries are those that are worked out by hand"
    );
    for (entry, by_hand) in &matrix {
        let (resist, react) = found[entry];
        assert!(
            close(resist, *by_hand),
            "{what}: {} is {resist:e}, by hand {by_hand:e}",
            name(entry)
        );
        assert_eq!(react, 0.0, "{what}: the reactive part of {}", name(entry));
    }
}

// An element of the branch of a bus port of an instance that a path reads and the module of
// the instance does not (`I(x1.po[1])`, where `vb_sense3` declares `branch (<o>) po;` and
// reads nothing). The path counts as a read of that element: its bit of the port is behind
// a branch with a potential of zero, as it is where the module of the instance reads the
// element itself, and the path is the flow of that branch. (Before, such a path was
// refused: "the module of that instance does not read its flow".)
//
// Each module is held beside the module that is written by hand without the instance, with
// the bus of the instance, the branch into the bit and the ties of the other bits written
// out: the same library, byte for byte, with `-s` and without, and the residual of every
// unknown and every matrix entry at two operating points, worked out by hand. The unknowns
// are the terminals, the net of the bit behind the branch, and the flow of that branch.
// `vb_sense3`: a chain of 1 mS, 2 mS and 4 mS from the leftmost bit `o[3]` to `c`; `po[1]`
// is the flow into `o[2]`, and five times that flow leaves `d`.
// `vb_path_bus`, `vb_path_other_way`, `vb_path_part`, `vb_path_part_against`,
// `vb_path_concat`, `vb_path_two_buses`, `vb_path_one_net`: the port at a bus, at a bus
// that runs the other way, at a part, at a part against its bus, at a concatenation of
// other nets, at bits of two buses, at one net.
// `vb_path_levels`: the instance in an instance of `vb_pmid` (`I(y1.x.po[1])`); the module
// in between, for itself, has no bit behind a branch.
// `vb_path_first`: `vb_sense2`, a port whose range rises, with a range on the name of the
// branch: `pb[7]` is the flow into the leftmost bit, `t[0]`, and twice that flow leaves `d`.
pub fn port_branch_element_by_a_path() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    const LEAVES: &str = r#"
module vb_sense3(o, c);
    inout [3:1] o;
    inout c;
    electrical [3:1] o;
    electrical c;
    branch (<o>) po;
    analog begin
        I(o[3], o[2]) <+ 1m*V(o[3], o[2]);
        I(o[2], o[1]) <+ 2m*V(o[2], o[1]);
        I(o[1], c) <+ 4m*V(o[1], c);
    end
endmodule

module vb_sense2(t, c);
    inout [0:1] t;
    inout c;
    electrical [0:1] t;
    electrical c;
    branch (<t>) pb[7:8];
    analog begin
        I(t[0], t[1]) <+ 1m*V(t[0], t[1]);
        I(t[1], c) <+ 2m*V(t[1], c);
    end
endmodule
"#;
    const MID: &str = r#"
module vb_pmid(f, c);
    inout [0:2] f;
    inout c;
    electrical [0:2] f;
    electrical c;
    vb_sense3 x(f[2:0], c);
endmodule
"#;
    // the module in between by hand: nothing reads a flow there, and the port is its nets
    const MID_BY_HAND: &str = r#"
module vb_pmid(f, c);
    inout [0:2] f;
    inout c;
    electrical [0:2] f;
    electrical c;
    analog begin
        I(f[2], f[1]) <+ 1m*V(f[2], f[1]);
        I(f[1], f[0]) <+ 2m*V(f[1], f[0]);
        I(f[0], c) <+ 4m*V(f[0], c);
    end
endmodule
"#;
    // An instance `x` of `vb_sense3` whose bits `o[3]`, `o[2]` and `o[1]` are at `nets`,
    // with the path that reads `po[1]`, written by hand: the statements on the bus of the
    // instance, the path as the flow of the branch into the bit 2, and behind them the bus,
    // the tie of the bit 1, the branch into the bit 2 and the tie of the bit 3
    let flat3 = |x: &str, [n3, n2, n1]: [&str; 3]| {
        format!(
            "    analog begin\n        I({x}__o[3], {x}__o[2]) <+ 1m*V({x}__o[3], {x}__o[2]);\n        \
             I({x}__o[2], {x}__o[1]) <+ 2m*V({x}__o[2], {x}__o[1]);\n        I({x}__o[1], c) <+ \
             4m*V({x}__o[1], c);\n    end\n    analog I(d) <+ 5.0*I({x}__flow__o__2);\n    \
             electrical [3:1] {x}__o;\n    analog V({x}__o[1], {n1}) <+ 0;\n    branch ({n2}, \
             {x}__o[2]) {x}__flow__o__2;\n    analog V({x}__flow__o__2) <+ 0;\n    analog \
             V({x}__o[3], {n3}) <+ 0;\n"
        )
    };
    // the same for `vb_sense2` at the nets `n0` and `n1`, with the path that reads `pb[7]`
    let flat2 = |[n0, n1]: [&str; 2]| {
        format!(
            "    analog begin\n        I(x1__t[0], x1__t[1]) <+ 1m*V(x1__t[0], x1__t[1]);\n        \
             I(x1__t[1], c) <+ 2m*V(x1__t[1], c);\n    end\n    analog I(d) <+ \
             2.0*I(x1__flow__t__0);\n    electrical [0:1] x1__t;\n    branch ({n0}, x1__t[0]) \
             x1__flow__t__0;\n    analog V(x1__flow__t__0) <+ 0;\n    analog V(x1__t[1], {n1}) <+ \
             0;\n"
        )
    };
    let kinds = [
        ("vb_path_bus", "p", ["p[0]", "p[1]", "p[2]"]),
        ("vb_path_other_way", "r", ["r[2]", "r[1]", "r[0]"]),
        ("vb_path_part", "s[1:3]", ["s[1]", "s[2]", "s[3]"]),
        ("vb_path_part_against", "s[4:2]", ["s[4]", "s[3]", "s[2]"]),
        ("vb_path_concat", "{d, p[0], s[5]}", ["d", "p[0]", "s[5]"]),
        ("vb_path_two_buses", "{p[0], q[1], p[2]}", ["p[0]", "q[1]", "p[2]"]),
        ("vb_path_one_net", "{d, d, d}", ["d", "d", "d"]),
    ];
    let levels = ["q[2]", "q[1]", "q[0]"];
    let first = ["q[1]", "q[2]"];
    let mut src: String = kinds
        .iter()
        .map(|(name, conn, _)| {
            let items =
                format!("    vb_sense3 x1({conn}, c);\n    analog I(d) <+ 5.0*I(x1.po[1]);\n");
            host(name, &items)
        })
        .collect();
    src +=
        &host("vb_path_levels", "    vb_pmid y1(q, c);\n    analog I(d) <+ 5.0*I(y1.x.po[1]);\n");
    src += &host(
        "vb_path_first",
        "    vb_sense2 x1(q[1:2], c);\n    analog I(d) <+ 2.0*I(x1.pb[7]);\n",
    );
    let mut twin: String =
        kinds.iter().map(|(name, _, nets)| host(name, &flat3("x1", *nets))).collect();
    twin += &host("vb_path_levels", &flat3("y1__x", levels));
    twin += &host("vb_path_first", &flat2(first));

    let check = |name: &str, what: &str, numbers: &Numbers, point: usize| {
        let owned = |hi: &str, lo: &str, g: f64| (hi.to_owned(), lo.to_owned(), g);
        if name == "vb_path_first" {
            let [n0, n1] = first;
            let conductances = [owned("x1__t[0]", n1, 1e-3), owned(n1, "c", 2e-3)];
            let flow = ["flow(x1__flow__t__0)", n0, "x1__t[0]"];
            return holds_with_a_flow(what, numbers, point, &conductances, flow, (2.0, "d"));
        }
        let (x, [n3, n2, n1]) = match kinds.iter().find(|(kind, ..)| *kind == name) {
            Some((_, _, nets)) => ("x1", *nets),
            None => ("y1__x", levels),
        };
        let bit = format!("{x}__o[2]");
        let conductances = [owned(n3, &bit, 1e-3), owned(&bit, n1, 2e-3), owned(n1, "c", 4e-3)];
        let flow = format!("flow({x}__flow__o__2)");
        holds_with_a_flow(what, numbers, point, &conductances, [&flow, n2, &bit], (5.0, "d"));
    };
    let mut names: Vec<&str> = kinds.iter().map(|(name, ..)| *name).collect();
    names.extend(["vb_path_levels", "vb_path_first"]);
    let front = [format!("{LEAVES}{MID}"), format!("{LEAVES}{MID_BY_HAND}")];
    let front = [front[0].as_str(), front[1].as_str()];
    for (what, desc, numbers) in
        instance_twins("port_branch_path", front, &src, &twin, None, &names, &check)?
    {
        // the terminals, the net of the bit behind the branch, and the flow of that branch
        assert_eq!(numbers.nodes.len(), 1 + desc.num_terminals as usize + 2, "{what}");
    }
    Ok(())
}

/// `val` is `expected`: within 1e-12 of it, and exactly zero where it is zero
fn near(val: f64, expected: f64) -> bool {
    (val - expected).abs() <= 1e-12 * expected.abs()
}

/// Holds the residuals and the matrix of `numbers` against those by hand: `rows` has the
/// residual of every unknown, resistive and reactive (the ground first), `entries` every
/// matrix entry that is not zero, and `zero` the entries that are zero whether the module
/// has them or not
fn holds_by_hand(
    what: &str,
    numbers: &Numbers,
    rows: &[(f64, f64)],
    entries: &BTreeMap<(usize, usize), (f64, f64)>,
    zero: &[(usize, usize)],
) {
    assert_eq!(rows.len(), numbers.nodes.len(), "{what}: {:?}", numbers.nodes);
    for (k, node) in numbers.nodes.iter().enumerate().skip(1) {
        let (found, by_hand) = (numbers.residual(k), rows[k]);
        assert!(
            near(found.0, by_hand.0) && near(found.1, by_hand.1),
            "{what}: the residual of {node} is {found:?}, by hand {by_hand:?}"
        );
    }
    let mut matrix = numbers.matrix();
    let name = |&(row, column): &(usize, usize)| {
        format!("({}, {})", numbers.nodes[row], numbers.nodes[column])
    };
    for (entry, by_hand) in entries {
        let found =
            matrix.remove(entry).unwrap_or_else(|| panic!("{what}: no entry {}", name(entry)));
        assert!(
            near(found.0, by_hand.0) && near(found.1, by_hand.1),
            "{what}: {} is {found:?}, by hand {by_hand:?}",
            name(entry)
        );
    }
    for entry in zero {
        let found = matrix.remove(entry).unwrap_or((0.0, 0.0));
        assert_eq!(found, (0.0, 0.0), "{what}: {}", name(entry));
    }
    let more: Vec<String> = matrix.keys().map(name).collect();
    assert!(more.is_empty(), "{what}: more matrix entries than those by hand: {more:?}");
}

/// The pairs of nodes that the descriptor has for the simulator, by the names of their
/// nodes (a flow whose unknown can be taken away is a pair with `gnd`), and those of them
/// that the set-up of an instance marks, of a model whose parameters `set` has set: both
/// sorted
fn pairs(
    desc: &'static OsdiDescriptor,
    set: &dyn Fn(&OsdiModel),
) -> Result<(Vec<String>, Vec<String>)> {
    let names: Vec<&str> = desc.nodes().iter().map(|node| unsafe { osdi_str(node.name) }).collect();
    let name = |&OsdiNodePair { node_1, node_2 }: &OsdiNodePair| {
        let lo = if node_2 == u32::MAX { "gnd" } else { names[node_2 as usize] };
        format!("({}, {lo})", names[node_1 as usize])
    };
    let model = desc.new_model();
    set(&model);
    model.process_params()?;
    let mut instance = model.new_instance();
    instance.process_params(&model, desc.num_terminals, 300.0)?;
    let mut all: Vec<String> = desc.collapsible().iter().map(name).collect();
    let on = desc.collapsible().iter().zip(instance.collapsed());
    let mut marked: Vec<String> = on.filter(|(_, on)| **on).map(|(pair, _)| name(pair)).collect();
    all.sort_unstable();
    marked.sort_unstable();
    Ok((all, marked))
}

// `$mfactor` with a vector branch between two buses: m devices in parallel as one instance.
// `br[0]` and `br[1]` are a conductance with a source of current (1 mS and 1 uA, 2 mS and
// 2 uA), `br[2]` is a source of potential (0.25 V behind 2 kOhm) whose flow is an unknown,
// and five times that flow enters at `c`. The rows of the nets, their residuals and their
// matrix entries, are m times those of one device; the row of the flow is that of one
// device, and so is the flow: "The value returned by any branch flow probe in the analog
// block, including those used in indirect assignments, shall be divided by $mfactor"
// (6.3.6). With 1, 3 and 250 devices, at two operating points, by hand, and beside the
// twin with the elements written out.
pub fn mfactor() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    const TWIN: &str = r#"
module vb_mult_ref(a, b, c);
    inout [0:2] a, b;
    inout c;
    electrical [0:2] a, b;
    electrical c;
    branch (a[0], b[0]) \br[0] ;
    branch (a[1], b[1]) \br[1] ;
    branch (a[2], b[2]) \br[2] ;
    analog begin
        I(\br[0] ) <+ 1m*V(\br[0] ) + 1u;
        I(\br[1] ) <+ 2m*V(\br[1] ) + 2u;
        V(\br[2] ) <+ 0.25 + 2k*I(\br[2] );
        I(c) <+ 5*I(\br[2] );
    end
endmodule
"#;
    const SRC: &str = r#"
module vb_mult(a, b, c);
    inout [0:2] a, b;
    inout c;
    electrical [0:2] a, b;
    electrical c;
    branch (a, b) br;
    analog begin
        I(br[0]) <+ 1m*V(br[0]) + 1u;
        I(br[1]) <+ 2m*V(br[1]) + 2u;
        V(br[2]) <+ 0.25 + 2k*I(br[2]);
        I(c) <+ 5*I(br[2]);
    end
endmodule
"#;
    const NODES: [&str; 9] =
        ["gnd", "a[0]", "a[1]", "a[2]", "b[0]", "b[1]", "b[2]", "c", "flow(br[2])"];
    // at the first operating point: the residuals of a[0], a[1], a[2] and c for 1, 3 and
    // 250 devices, and that of the flow for each of them
    const FIRST: [(f64, [f64; 4]); 3] = [
        (1.0, [-9.365e-4, -2.623e-3, 4.0, 20.0]),
        (3.0, [-2.8095e-3, -7.869e-3, 12.0, 60.0]),
        (250.0, [-0.234125, -0.65575, 1000.0, 5000.0]),
    ];
    const FIRST_FLOW: f64 = 8001.9375;

    for compact in [false, true] {
        let twin = module(compile("mult_ref", TWIN, compact)?, "vb_mult_ref");
        let desc = module(compile("mult", SRC, compact)?, "vb_mult");
        // nodes, matrix entries and their flags
        assert_eq!(format!("{desc:?}"), format!("{twin:?}"), "compact={compact}");
        assert_eq!((desc.num_terminals, desc.num_nodes), (7, 8), "compact={compact}");
        for (m, first) in FIRST {
            for point in [0, 1] {
                let what = format!("vb_mult compact={compact} $mfactor={m} point {point}");
                let devices = |desc: &'static OsdiDescriptor| {
                    let set = |model: &OsdiModel| {
                        model.set_real_param(desc.param_id("$mfactor"), m);
                    };
                    Numbers::with(desc, point, &set)
                };
                let numbers = devices(desc)?;
                assert_eq!(numbers, devices(twin)?, "{what}: the numbers of the twin");
                assert_eq!(numbers.nodes, NODES, "{what}");

                let v = |k: usize| potential_at(k, point);
                let (f0, f1) = (1e-3 * (v(1) - v(4)) + 1e-6, 2e-3 * (v(2) - v(5)) + 2e-6);
                let flow = v(8);
                let equation = 0.25 + 2e3 * flow - (v(3) - v(6));
                let rows = [
                    0.0,
                    m * f0,
                    m * f1,
                    m * flow,
                    -m * f0,
                    -m * f1,
                    -m * flow,
                    5.0 * m * flow,
                    equation,
                ]
                .map(|resist| (resist, 0.0));
                let entries: BTreeMap<(usize, usize), (f64, f64)> = [
                    (1, 1, m * 1e-3),
                    (1, 4, -m * 1e-3),
                    (4, 1, -m * 1e-3),
                    (4, 4, m * 1e-3),
                    (2, 2, m * 2e-3),
                    (2, 5, -m * 2e-3),
                    (5, 2, -m * 2e-3),
                    (5, 5, m * 2e-3),
                    (3, 8, m),
                    (6, 8, -m),
                    (7, 8, 5.0 * m),
                    (8, 3, -1.0),
                    (8, 6, 1.0),
                    (8, 8, 2e3),
                ]
                .into_iter()
                .map(|(row, column, resist)| ((row, column), (resist, 0.0)))
                .collect();
                holds_by_hand(&what, &numbers, &rows, &entries, &[]);

                if point == 0 {
                    for (k, by_hand) in [1, 2, 3, 7].into_iter().zip(first) {
                        let found = numbers.residual(k).0;
                        assert!(close(found, by_hand), "{what}: {} has {found:e}", NODES[k]);
                    }
                    assert_eq!(numbers.residual(8), (FIRST_FLOW, 0.0), "{what}: the flow");
                }
            }
        }
    }
    Ok(())
}

// `ddt` on the elements of vector branches: 1, 2 and 3 mS beside 1, 2 and 3 nF between
// `a[i]` and `b[i]`, 1, 2 and 3 pF from `a[i]` to the scalar net `c`, and on one element of
// the branch from the bus `b` to the ground a source of potential with the time derivative
// of its own flow (1 kOhm and 1 uH). Each element has its charge in the reactive residuals
// of its two nets and its capacitance in the reactive parts of its four matrix entries, and
// no other: by hand at two operating points, and beside the twin with the elements written
// out.
pub fn ddt_on_an_element() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    const TWIN: &str = r#"
module vb_cap_ref(a, b, c);
    inout [0:2] a, b;
    inout c;
    electrical [0:2] a, b;
    electrical c;
    branch (a[0], b[0]) \br[0] ;
    branch (a[1], b[1]) \br[1] ;
    branch (a[2], b[2]) \br[2] ;
    branch (a[0], c) \bs[0] ;
    branch (a[1], c) \bs[1] ;
    branch (a[2], c) \bs[2] ;
    branch (b[0]) \bl[0] ;
    branch (b[1]) \bl[1] ;
    branch (b[2]) \bl[2] ;
    analog begin
        I(\br[0] ) <+ 1m*1*V(\br[0] ) + ddt(1n*1*V(\br[0] ));
        I(\bs[0] ) <+ ddt(1p*1*V(\bs[0] ));
        I(\br[1] ) <+ 1m*2*V(\br[1] ) + ddt(1n*2*V(\br[1] ));
        I(\bs[1] ) <+ ddt(1p*2*V(\bs[1] ));
        I(\br[2] ) <+ 1m*3*V(\br[2] ) + ddt(1n*3*V(\br[2] ));
        I(\bs[2] ) <+ ddt(1p*3*V(\bs[2] ));
        V(\bl[1] ) <+ 1k*I(\bl[1] ) + ddt(1u*I(\bl[1] ));
    end
endmodule
"#;
    const SRC: &str = r#"
module vb_cap(a, b, c);
    inout [0:2] a, b;
    inout c;
    electrical [0:2] a, b;
    electrical c;
    genvar i;
    branch (a, b) br;
    branch (a, c) bs;
    branch (b) bl;
    analog begin
        for (i = 0; i < 3; i = i + 1) begin
            I(br[i]) <+ 1m*(i + 1)*V(br[i]) + ddt(1n*(i + 1)*V(br[i]));
            I(bs[i]) <+ ddt(1p*(i + 1)*V(bs[i]));
        end
        V(bl[1]) <+ 1k*I(bl[1]) + ddt(1u*I(bl[1]));
    end
endmodule
"#;
    const NODES: [&str; 9] =
        ["gnd", "a[0]", "a[1]", "a[2]", "b[0]", "b[1]", "b[2]", "c", "flow(bl[1])"];
    // at the first operating point, in the order of the unknowns
    const FIRST: [(f64, f64); 8] = [
        (-9.375e-4, -9.405e-10),
        (-2.625e-3, -2.630625e-9),
        (-5.0625e-3, -5.07e-9),
        (9.375e-4, 9.375e-10),
        (4.002625, 2.625e-9),
        (5.0625e-3, 5.0625e-9),
        (0.0, 1.6125e-11),
        (3998.4375, 4e-6),
    ];

    let check = |what: &str, desc: &'static OsdiDescriptor, numbers: &Numbers, point: usize| {
        assert_eq!((desc.num_terminals, desc.num_nodes), (7, 8), "{what}");
        assert_eq!(numbers.nodes, NODES, "{what}");
        let v = |k: usize| potential_at(k, point);
        let (c, flow) = (7, 8);
        let mut rows = vec![(0.0, 0.0); NODES.len()];
        let mut entries: BTreeMap<(usize, usize), (f64, f64)> = BTreeMap::new();
        let mut add = |row: usize, column: usize, resist: f64, react: f64| {
            let entry = entries.entry((row, column)).or_insert((0.0, 0.0));
            *entry = (entry.0 + resist, entry.1 + react);
        };
        for i in 0..3 {
            let (a, b, weight) = (1 + i, 4 + i, (i + 1) as f64);
            let (g, cap, stray) = (1e-3 * weight, 1e-9 * weight, 1e-12 * weight);
            // br[i] from a[i] to b[i], bs[i] from a[i] to c
            let (across, to_c) = (v(a) - v(b), v(a) - v(c));
            rows[a] = (g * across, cap * across + stray * to_c);
            rows[b] = (-g * across, -cap * across);
            rows[c].1 -= stray * to_c;
            for (row, column, sign) in [(a, a, 1.0), (a, b, -1.0), (b, a, -1.0), (b, b, 1.0)] {
                add(row, column, sign * g, sign * cap);
            }
            for (row, column, sign) in [(a, a, 1.0), (a, c, -1.0), (c, a, -1.0), (c, c, 1.0)] {
                add(row, column, 0.0, sign * stray);
            }
        }
        // bl[1] from b[1] to the ground: its flow leaves b[1], and its equation is
        // 1 kOhm * I + ddt(1 uH * I) - V(b[1])
        let (b1, current) = (5, v(flow));
        rows[b1].0 += current;
        rows[flow] = (1e3 * current - v(b1), 1e-6 * current);
        add(b1, flow, 1.0, 0.0);
        add(flow, b1, -1.0, 0.0);
        add(flow, flow, 1e3, 1e-6);
        assert_eq!(entries.len(), 22, "{what}");
        holds_by_hand(what, numbers, &rows, &entries, &[]);
        if point == 0 {
            for (k, by_hand) in FIRST.into_iter().enumerate() {
                let found = numbers.residual(k + 1);
                assert!(
                    close(found.0, by_hand.0) && near(found.1, by_hand.1),
                    "{what}: {} has {found:?}, by hand {by_hand:?}",
                    NODES[k + 1]
                );
            }
        }
    };

    for compact in [false, true] {
        let twin = module(compile("cap_ref", TWIN, compact)?, "vb_cap_ref");
        let desc = module(compile("cap", SRC, compact)?, "vb_cap");
        // nodes, matrix entries and their flags
        assert_eq!(format!("{desc:?}"), format!("{twin:?}"), "compact={compact}");
        for point in [0, 1] {
            let twin_numbers = Numbers::at(twin, point)?;
            check(
                &format!("vb_cap_ref compact={compact} point {point}"),
                twin,
                &twin_numbers,
                point,
            );
            let numbers = Numbers::at(desc, point)?;
            check(&format!("vb_cap compact={compact} point {point}"), desc, &numbers, point);
            assert_eq!(numbers, twin_numbers, "compact={compact} point {point}");
        }
    }
    Ok(())
}

// `V(br[i]) <+ 0;` in a loop, without a condition: every element is a potential of zero.
// The descriptor has the pair of the two nets of an element, and the set-up of an instance
// marks it; what the flow of such an element is depends on who reads it (see "The flow of a
// potential of zero" in Verilog-A.md): an element whose flow no statement of the instance
// reads is one node; one whose flow is read stays a branch, a source of 0 V with its flow as
// an unknown, and has no pair where every instance reads it; one whose flow is read under a
// parameter has the pair of its nets and the pair of its flow with the ground, which the
// set-up marks in the instances that do not read it.
// `vb_zero`: from the bus port `a` to a bus `n` of the module, with a conductance and a
// source of current from `n[i]` to `b[i]`; the flow of `br[1]` is read in every instance,
// that of `br[2]` under the parameter `sense`. By hand at two operating points: the unknowns
// of the instance, the residual of each and every matrix entry.
// `vb_zero_ports`: between the two bus ports. The simulator of these tests makes no node of
// two terminals: the pairs, the marks, and the rows of the flows that are unknowns.
// Each beside the twin with the elements written out.
pub fn potential_of_zero() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    const TWIN: &str = r#"
module vb_zero_ref(a, b, c);
    inout [0:2] a, b;
    inout c;
    electrical [0:2] a, b;
    electrical c;
    electrical [0:2] n;
    parameter integer sense = 0;
    branch (a[0], n[0]) \br[0] ;
    branch (a[1], n[1]) \br[1] ;
    branch (a[2], n[2]) \br[2] ;
    analog begin
        V(\br[0] ) <+ 0;
        I(n[0], b[0]) <+ 1m*1*V(n[0], b[0]) + 1u*1;
        V(\br[1] ) <+ 0;
        I(n[1], b[1]) <+ 1m*2*V(n[1], b[1]) + 1u*2;
        V(\br[2] ) <+ 0;
        I(n[2], b[2]) <+ 1m*3*V(n[2], b[2]) + 1u*3;
        I(c) <+ 2*I(\br[1] );
        if (sense > 0)
            I(c) <+ 5*I(\br[2] );
    end
endmodule

module vb_zero_ports_ref(a, b, c);
    inout [0:2] a, b;
    inout c;
    electrical [0:2] a, b;
    electrical c;
    parameter integer sense = 0;
    branch (a[0], b[0]) \br[0] ;
    branch (a[1], b[1]) \br[1] ;
    branch (a[2], b[2]) \br[2] ;
    analog begin
        V(\br[0] ) <+ 0;
        V(\br[1] ) <+ 0;
        V(\br[2] ) <+ 0;
        if (sense > 0)
            I(c) <+ 5*I(\br[1] );
        I(c) <+ 2*I(\br[2] );
    end
endmodule
"#;
    const SRC: &str = r#"
module vb_zero(a, b, c);
    inout [0:2] a, b;
    inout c;
    electrical [0:2] a, b;
    electrical c;
    electrical [0:2] n;
    parameter integer sense = 0;
    genvar i;
    branch (a, n) br;
    analog begin
        for (i = 0; i < 3; i = i + 1) begin
            V(br[i]) <+ 0;
            I(n[i], b[i]) <+ 1m*(i + 1)*V(n[i], b[i]) + 1u*(i + 1);
        end
        I(c) <+ 2*I(br[1]);
        if (sense > 0)
            I(c) <+ 5*I(br[2]);
    end
endmodule

module vb_zero_ports(a, b, c);
    inout [0:2] a, b;
    inout c;
    electrical [0:2] a, b;
    electrical c;
    parameter integer sense = 0;
    genvar i;
    branch (a, b) br;
    analog begin
        for (i = 0; i < 3; i = i + 1)
            V(br[i]) <+ 0;
        if (sense > 0)
            I(c) <+ 5*I(br[1]);
        I(c) <+ 2*I(br[2]);
    end
endmodule
"#;
    // A module, the bus of the module behind its elements (none: the elements join the two
    // bus ports), and for each element who reads its flow: what enters at `c` for it, and
    // whether that is under the parameter
    type Reads = [Option<(f64, bool)>; 3];
    let cases: [(&str, Option<&str>, Reads); 2] = [
        ("vb_zero", Some("n"), [None, Some((2.0, false)), Some((5.0, true))]),
        ("vb_zero_ports", None, [None, Some((5.0, true)), Some((2.0, false))]),
    ];
    const TERMINALS: [&str; 8] = ["gnd", "a[0]", "a[1]", "a[2]", "b[0]", "b[1]", "b[2]", "c"];

    let check = |what: &str,
                 desc: &'static OsdiDescriptor,
                 inner: Option<&str>,
                 reads: &Reads|
     -> Result<()> {
        // the terminals, the nets of the bus of the module, and the flows that are read
        let nodes = 7 + if inner.is_some() { 3 } else { 0 } + 2;
        assert_eq!((desc.num_terminals, desc.num_nodes), (7, nodes), "{what}");
        let far = |i: usize| bit(inner.unwrap_or("b"), i as i32);
        for sense in [0, 1] {
            let what = format!("{what} sense={sense}");
            let set = |model: &OsdiModel| model.set_int_param(desc.param_id("sense"), sense);
            // an element stays a branch where its flow is read
            let kept =
                |i: usize| reads[i].is_some_and(|(_, by_parameter)| !by_parameter || sense > 0);

            let mut all = Vec::new();
            let mut marked = Vec::new();
            for (i, read) in reads.iter().enumerate() {
                let own = [format!("(a[{i}], {})", far(i)), format!("(flow(br[{i}]), gnd)")];
                match read {
                    // read nowhere: the pair of the nets, in every instance
                    None => {
                        all.push(own[0].clone());
                        marked.push(own[0].clone());
                    }
                    // read under the parameter: both pairs, in the instances that do not read
                    Some((_, true)) => {
                        all.extend(own.clone());
                        if sense == 0 {
                            marked.extend(own);
                        }
                    }
                    // read in every instance: no pair
                    Some((_, false)) => (),
                }
            }
            all.sort_unstable();
            marked.sort_unstable();
            let found = pairs(desc, &set)?;
            assert_eq!(found.0, all, "{what}: the pairs of the descriptor");
            assert_eq!(found.1, marked, "{what}: the pairs that the set-up marks");

            for point in [0, 1] {
                let what = format!("{what} point {point}");
                let numbers = Numbers::with(desc, point, &set)?;
                assert_eq!(numbers.nodes[..8], TERMINALS, "{what}");
                // behind the terminals: the net behind an element that stays a branch, and
                // its flow
                let mut behind: Vec<String> = Vec::new();
                for i in (0..3).filter(|i| kept(*i)) {
                    behind.extend(inner.map(|bus| bit(bus, i as i32)));
                    behind.push(format!("flow(br[{i}])"));
                }
                behind.sort_unstable();
                let mut found = numbers.nodes[8..].to_vec();
                found.sort_unstable();
                assert_eq!(found, behind, "{what}: the unknowns behind the terminals");

                let v = |k: usize| potential_at(k, point);
                let c = 7;
                let mut rows = vec![(0.0, 0.0); numbers.nodes.len()];
                let mut entries: BTreeMap<(usize, usize), (f64, f64)> = BTreeMap::new();
                let mut zero = Vec::new();
                for i in 0..3 {
                    let (a, b) = (1 + i, 4 + i);
                    // where the element is one node, the net of the module is its port
                    let n = match (inner, kept(i)) {
                        (Some(bus), true) => numbers.index(&bit(bus, i as i32)),
                        (Some(_), false) => a,
                        (None, _) => b,
                    };
                    if inner.is_some() {
                        // (i + 1) mS and (i + 1) uA from the net of the module to b[i]
                        let (g, j) = (1e-3 * (i + 1) as f64, 1e-6 * (i + 1) as f64);
                        let through = g * (v(n) - v(b)) + j;
                        rows[n].0 += through;
                        rows[b].0 -= through;
                        for (row, column, sign) in
                            [(n, n, 1.0), (n, b, -1.0), (b, n, -1.0), (b, b, 1.0)]
                        {
                            entries.entry((row, column)).or_insert((0.0, 0.0)).0 += sign * g;
                        }
                    }
                    if let (true, Some((read, _))) = (kept(i), reads[i]) {
                        // a source of 0 V from a[i] to that net: its flow leaves a[i], and
                        // `read` times the flow enters at c
                        let flow = numbers.index(&format!("flow(br[{i}])"));
                        let current = v(flow);
                        rows[a].0 += current;
                        rows[n].0 -= current;
                        rows[c].0 += read * current;
                        rows[flow].0 = -(v(a) - v(n));
                        for (row, column, by_hand) in [
                            (a, flow, 1.0),
                            (n, flow, -1.0),
                            (c, flow, read),
                            (flow, a, -1.0),
                            (flow, n, 1.0),
                        ] {
                            entries.insert((row, column), (by_hand, 0.0));
                        }
                        zero.push((flow, flow));
                    }
                }
                let kept_elements = (0..3).filter(|i| kept(*i)).count();
                let by_hand =
                    if inner.is_some() { 12 + 5 * kept_elements } else { 5 * kept_elements };
                assert_eq!(entries.len(), by_hand, "{what}");
                holds_by_hand(&what, &numbers, &rows, &entries, &zero);
            }
        }
        Ok(())
    };

    for compact in [false, true] {
        let twin_libs = compile("zero_ref", TWIN, compact)?;
        let libs = compile("zero", SRC, compact)?;
        assert_eq!((twin_libs.len(), libs.len()), (2, 2), "compact={compact}");
        for (name, inner, reads) in &cases {
            let twin = module(twin_libs, &format!("{name}_ref"));
            let desc = module(libs, name);
            // nodes, matrix entries and their flags, pairs
            assert_eq!(format!("{desc:?}"), format!("{twin:?}"), "{name} compact={compact}");
            check(&format!("{name}_ref compact={compact}"), twin, *inner, reads)?;
            check(&format!("{name} compact={compact}"), desc, *inner, reads)?;
            for sense in [0, 1] {
                let set = |model: &OsdiModel| model.set_int_param(desc.param_id("sense"), sense);
                for point in [0, 1] {
                    assert_eq!(
                        Numbers::with(desc, point, &set)?,
                        Numbers::with(twin, point, &set)?,
                        "{name} compact={compact} sense={sense} point {point}"
                    );
                }
            }
        }
    }
    Ok(())
}

// Noise sources on the elements of a vector branch in the module of an instance. `vb_hiss`
// has white noise on `br[0]` beside 1 mS and flicker noise on `br[1]` beside 2 mS.
// `vb_at_hiss`: both bus ports in place, at parts of two buses (`br[0]` joins `p[2]` and
// `q[0]`). `vb_tied_hiss`: the port `a` at `{d, p[0]}`, tied (`br[0]` joins `d` and `q[1]`).
// Each has the library of the text written by hand, byte for byte. The descriptor has the
// two sources under the names that the module of the instance gives them, between the
// nodes of their elements; in the simulation each is between the two nets that its element
// joins (a net of the bus of the instance is one node with the net that it is tied to); and
// its power is 4e-21 A^2/Hz and 1e-12 A^2/Hz over the frequency, times `$mfactor`.
pub fn noise_in_an_instance() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    const LEAF: &str = r#"
module vb_hiss(a, b);
    inout [0:1] a, b;
    electrical [0:1] a, b;
    branch (a, b) br;
    analog begin
        I(br[0]) <+ 1m*V(br[0]) + white_noise(4e-21, "thermal0");
        I(br[1]) <+ 2m*V(br[1]) + flicker_noise(1e-12, 1.0, "fl1");
    end
endmodule
"#;
    let flat = |a: &str, b: &str| {
        format!(
            "    branch ({a}, {b}) x1__br;\n    analog begin\n        I(x1__br[0]) <+ \
             1m*V(x1__br[0]) + white_noise(4e-21, \"thermal0\");\n        I(x1__br[1]) <+ \
             2m*V(x1__br[1]) + flicker_noise(1e-12, 1.0, \"fl1\");\n    end\n"
        )
    };
    let src = host("vb_at_hiss", "    vb_hiss x1(p[2:1], q[0:1]);\n")
        + &host("vb_tied_hiss", "    vb_hiss x1({d, p[0]}, q[1:2]);\n");
    let twin = host("vb_at_hiss", &flat("p[2:1]", "q[0:1]"))
        + &host(
            "vb_tied_hiss",
            &(flat("x1__a", "q[1:2]") + &ties("x1__a", "[0:1]", 0, &nets(&["d", "p[0]"]))),
        );
    // the two nets of each element: 1 mS between those of br[0], 2 mS between those of br[1]
    let joined = |name: &str| {
        if name.starts_with("vb_tied_hiss") {
            [("d", "q[1]"), ("p[0]", "q[2]")]
        } else {
            [("p[2]", "q[0]"), ("p[1]", "q[1]")]
        }
    };
    let elements = |name: &str| -> Vec<Element> {
        let [first, second] = joined(name);
        vec![
            (first.0.to_owned(), Some(first.1.to_owned()), 1e-3, 0.0),
            (second.0.to_owned(), Some(second.1.to_owned()), 2e-3, 0.0),
        ]
    };
    let cases =
        [("vb_at_hiss", elements("vb_at_hiss")), ("vb_tied_hiss", elements("vb_tied_hiss"))];
    for (what, desc, numbers) in
        instance_twins_of_elements("inst_hiss", [LEAF, LEAF], &src, &twin, None, &cases)?
    {
        // no unknown behind the terminals
        assert_eq!(numbers.nodes.len(), 1 + desc.num_terminals as usize, "{what}");
        // the sources of the descriptor, by name, between the nodes of their elements
        let text = format!("{desc:?}");
        let sources = if what.starts_with("vb_tied_hiss") {
            ["noise \"thermal0\" (x1__a[0], q[1])", "noise \"fl1\" (x1__a[1], q[2])"]
        } else {
            ["noise \"thermal0\" (p[2], q[0])", "noise \"fl1\" (p[1], q[1])"]
        };
        for source in sources {
            assert_eq!(text.matches(source).count(), 1, "{what} {source}: {text}");
        }
        assert_eq!(text.matches("noise \"").count(), 2, "{what}: {text}");

        let [thermal, flicker] = joined(&what);
        for m in [1.0, 3.0] {
            let what = format!("{what} $mfactor={m}");
            let model = desc.new_model();
            model.set_real_param(desc.param_id("$mfactor"), m);
            model.process_params()?;
            let mut instance = model.new_instance();
            let mut sim = instance.mock_simulation(&model, desc.num_terminals, 300.0)?;
            instance.eval(&model, &mut sim, EvalFlags::ANALYSIS_NOISE);
            // the rows of each source: the unknowns that its two nodes are in the simulation
            let rows: Vec<(&str, &str, &str)> = desc
                .noise()
                .iter()
                .map(|source| {
                    let at = |node: u32| {
                        let unknown = match node {
                            u32::MAX => 0,
                            node => instance.node_mapping()[node as usize].get() as usize,
                        };
                        *sim.nodes.get_index(unknown).unwrap()
                    };
                    let name = unsafe { osdi_str(source.name) };
                    (name, at(source.nodes.node_1), at(source.nodes.node_2))
                })
                .collect();
            let index = |name: &str| {
                rows.iter()
                    .position(|row| row.0 == name)
                    .unwrap_or_else(|| panic!("{what}: no source {name}: {rows:?}"))
            };
            let (white, pink) = (index("thermal0"), index("fl1"));
            assert_eq!(rows[white], ("thermal0", thermal.0, thermal.1), "{what}");
            assert_eq!(rows[pink], ("fl1", flicker.0, flicker.1), "{what}");
            for freq in [1.0, 1e3, 1e6] {
                instance.load_noise(&model, &mut sim, freq);
                for (source, by_hand) in [(white, m * 4e-21), (pink, m * 1e-12 / freq)] {
                    let power = sim.noise_dense[source];
                    assert!(
                        near(power, by_hand),
                        "{what}: the power of {} at {freq:e} Hz is {power:e}, by hand {by_hand:e}",
                        rows[source].0
                    );
                }
            }
        }
    }
    Ok(())
}
