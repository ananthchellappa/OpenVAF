//! Linear networks made by a generator: the equations of the compiled module are those of its
//! statements.
//!
//! Each module has the terminals a and b, up to four nets of its own, and statements drawn
//! from: a conductance to the reference node or to another net, a constant flow, a flow of
//! the potential of another branch, a charge, a source of potential, and a potential of zero
//! that makes two nets one. A branch is written with its nets, the other way round, or with a
//! name, and a statement may stand under a parameter.
//!
//! With `ports`, flows depend on the flow into a terminal (`I(<a>)`), and the flow into a
//! terminal is the value of a variable of the module. "The port access function accesses the
//! flow into a port of a module." (Verilog-AMS 2023, 5.4.3) That flow is an unknown of the
//! simulation, `flow(<a>)`, and its equation says that it is what leaves the node of the
//! terminal through the statements of the module: through all of them where a potential of
//! zero makes nets of the module one node with the terminal. The equation has the rows of
//! those nets also where the potential of zero is switched off: such a net has nothing else
//! connected to it, and its row is zero at the solution. Such a module is looked at twice,
//! with the parameter of its statements on and off.
//!
//! What the module is, is worked out here from its statements: the nets that are one node,
//! the unknowns, the matrix. The potentials of the nets and the flows of the sources of
//! potential are the solution of the network with a at 1 V and b at 0.25 V; a network
//! without one solution is not used. At that solution
//!
//! - the unknowns of the simulation are the nodes of the network and the flows of its sources,
//! - the flow that leaves every node is that of the statements (none at a net of the module),
//!   and so is the charge,
//! - the matrix of the module is that of the statements, entry for entry.
//!
//! The solution is taken because of the nodes that are at zero in every large signal analysis:
//! what depends on the potential of such a node is left out of the flows, which is right
//! where that potential is zero and nowhere else.

use std::fmt::Write;

use camino::Utf8PathBuf;
use mini_harness::Result;

use crate::compile_and_load_modules;
use crate::load::{osdi_str, EvalFlags};

/// xorshift64*: the same networks in every run
pub(crate) struct Rng(u64);

impl Rng {
    pub(crate) fn new(seed: u64) -> Rng {
        Rng(seed.wrapping_add(1).wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1)
    }

    pub(crate) fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    pub(crate) fn below(&mut self, n: usize) -> usize {
        ((self.next() >> 33) % n as u64) as usize
    }

    pub(crate) fn chance(&mut self, one_in: usize) -> bool {
        self.below(one_in) == 0
    }

    pub(crate) fn pick(&mut self, values: &[f64]) -> f64 {
        values[self.below(values.len())]
    }
}

/// The nets of a branch, by their place in the declarations (a, b, n1, ...): the second one
/// is the reference node where it is `None`
pub(crate) type Pair = (usize, Option<usize>);

#[derive(Clone, Copy, Debug)]
enum Stmt {
    /// `I(to) <+ g * V(of);`, `I(to) <+ g;` without `of`, and `I(to) <+ ddt(g * V(of));`
    Flow { to: Pair, g: f64, of: Option<Pair>, charge: bool },
    /// `V(to) <+ c;`: a source of potential, and with a `c` of zero the two nets are one
    Potential { to: Pair, c: f64 },
    /// `I(to) <+ g * I(of);`: `of` is the branch of a source of potential, written as the
    /// source writes it or, with `reversed`, the other way round with `-g`
    FlowOfFlow { to: Pair, g: f64, of: Pair, reversed: bool },
    /// `I(to) <+ g * I(<port>);`: the flow into the terminal `port` (0 is a, 1 is b)
    FlowOfPort { to: Pair, g: f64, port: usize },
}

/// How a statement is written
#[derive(Clone, Copy, Debug, PartialEq)]
enum Form {
    Plain,
    /// `I(y, x) <+ -g * ...` for `I(x, y) <+ g * ...`
    ToReversed,
    /// `-g * V(v, u)` for `g * V(u, v)`
    OfReversed,
    /// `I(br) <+ ...` with `branch (x, y) br;`
    ToNamed,
    /// `... * V(br)` with `branch (u, v) br;`
    OfNamed,
}

struct Network {
    nets: usize,
    stmts: Vec<(Stmt, Form, bool)>,
    /// the terminals whose flow is the value of a variable (`ia = I(<a>);`)
    observed: Vec<usize>,
}

pub(crate) fn net(index: usize) -> String {
    match index {
        0 => "a".to_owned(),
        1 => "b".to_owned(),
        _ => format!("n{}", index - 1),
    }
}

pub(crate) fn nets((hi, lo): Pair) -> String {
    match lo {
        Some(lo) => format!("{}, {}", net(hi), net(lo)),
        None => net(hi),
    }
}

/// The group of nets that a net is one node with: the first of them
fn first(group: &[usize], mut index: usize) -> usize {
    while group[index] != index {
        index = group[index];
    }
    index
}

impl Network {
    /// With `probes`, flows that depend on the flow of a source of potential are added; with
    /// `ports`, flows that depend on the flow into a terminal, and variables with that flow
    fn new(rng: &mut Rng, probes: bool, ports: bool) -> Network {
        let inner = 1 + rng.below(4);
        let nets = 2 + inner;
        let mut stmts = Vec::new();
        let coefficients = [0.5, 1.0, 2.0, 0.25, 4.0, 1.5];
        let any = |rng: &mut Rng| rng.below(nets);
        let own = |rng: &mut Rng| 2 + rng.below(inner);

        // potentials of zero: no two terminals become one node, and none the reference node
        let mut group: Vec<usize> = (0..nets).collect();
        let mut fixed: Vec<bool> = (0..nets).map(|index| index < 2).collect();
        let mut taken: Vec<(usize, Option<usize>)> = Vec::new();
        for _ in 0..[0, 0, 0, 1, 1, 2][rng.below(6)] {
            let hi = own(rng);
            let lo = if rng.chance(6) { None } else { Some(any(rng)) };
            let first_hi = first(&group, hi);
            match lo {
                None if !fixed[first_hi] => fixed[first_hi] = true,
                Some(lo) if first(&group, lo) != first_hi => {
                    let first_lo = first(&group, lo);
                    if fixed[first_hi] && fixed[first_lo] {
                        continue;
                    }
                    let (keep, drop) = (first_hi.min(first_lo), first_hi.max(first_lo));
                    group[drop] = keep;
                    fixed[keep] = fixed[first_hi] || fixed[first_lo];
                }
                _ => continue,
            }
            let to = match lo {
                Some(lo) if rng.chance(2) => (lo, Some(hi)),
                _ => (hi, lo),
            };
            taken.push((hi, lo));
            stmts.push((Stmt::Potential { to, c: 0.0 }, Form::Plain, rng.chance(4)));
        }

        // sources of potential, between nets that are not one node
        for _ in 0..[0, 0, 1, 1, 2][rng.below(5)] {
            let hi = own(rng);
            let lo = if rng.chance(4) { None } else { Some(any(rng)) };
            if lo.is_some_and(|lo| first(&group, lo) == first(&group, hi))
                || taken.iter().any(|&(x, y)| (x, y) == (hi, lo) || Some(x) == lo && y == Some(hi))
            {
                continue;
            }
            let c = rng.pick(&[0.5, -0.25, 0.75, -1.0]);
            let to = match lo {
                Some(lo) if rng.chance(2) => (lo, Some(hi)),
                _ => (hi, lo),
            };
            taken.push((hi, lo));
            // a source that is switched off is not looked at: with `ports` it is always on
            let guarded = rng.chance(5) && !ports;
            stmts.push((Stmt::Potential { to, c }, Form::Plain, guarded));
        }

        // flows, on branches without a potential
        let free = |to: Pair, taken: &[(usize, Option<usize>)]| {
            !taken.iter().any(|&(x, y)| (x, y) == to || Some(x) == to.1 && y == Some(to.0))
        };
        let pair = |rng: &mut Rng| loop {
            let hi = any(rng);
            let lo = if rng.chance(3) { None } else { Some(any(rng)) };
            if lo != Some(hi) {
                break (hi, lo);
            }
        };
        // a conductance at every net of the module, most of the time
        for hi in 2..nets {
            if rng.chance(5) {
                continue;
            }
            let to = (hi, if rng.chance(2) { None } else { Some(any(rng)) });
            if to.1 != Some(hi) && free(to, &taken) {
                stmts.push((
                    Stmt::Flow { to, g: rng.pick(&coefficients), of: Some(to), charge: false },
                    Form::Plain,
                    false,
                ));
            }
        }
        for _ in 0..2 + rng.below(6) {
            let to = pair(rng);
            if !free(to, &taken) {
                continue;
            }
            let g = rng.pick(&coefficients) * if rng.chance(3) { -1.0 } else { 1.0 };
            let stmt = match rng.below(8) {
                0 | 1 => Stmt::Flow { to, g: g.abs(), of: Some(to), charge: false },
                2 => Stmt::Flow { to, g, of: None, charge: false },
                3 => Stmt::Flow { to, g: g.abs(), of: Some(to), charge: true },
                4 => Stmt::Flow { to, g, of: Some(pair(rng)), charge: true },
                _ => Stmt::Flow { to, g, of: Some(pair(rng)), charge: false },
            };
            let two = |pair: Option<Pair>| pair.is_some_and(|pair| pair.1.is_some());
            let Stmt::Flow { of, .. } = stmt else { unreachable!() };
            let form = match rng.below(8) {
                0 if two(Some(to)) => Form::ToReversed,
                1 if two(of) => Form::OfReversed,
                2 => Form::ToNamed,
                3 if of.is_some() => Form::OfNamed,
                _ => Form::Plain,
            };
            stmts.push((stmt, form, rng.chance(6)));
        }
        // flows of the flow of a source of potential: "There shall be at most one unnamed
        // branch between any two nets" (Verilog-AMS 2023, 3.12), so the flow from lo to hi
        // is the negative of the one from hi to lo, in front of the source and behind it
        let sources: Vec<Pair> = stmts
            .iter()
            .filter_map(|(stmt, ..)| match stmt {
                Stmt::Potential { to, c } if *c != 0.0 => Some(*to),
                _ => None,
            })
            .collect();
        if probes && !sources.is_empty() {
            for _ in 0..1 + rng.below(3) {
                let to = pair(rng);
                if !free(to, &taken) {
                    continue;
                }
                let of = sources[rng.below(sources.len())];
                let g = rng.pick(&coefficients) * if rng.chance(3) { -1.0 } else { 1.0 };
                let reversed = of.1.is_some() && rng.chance(2);
                stmts.push((Stmt::FlowOfFlow { to, g, of, reversed }, Form::Plain, rng.chance(6)));
            }
        }
        // flows of the flow into a terminal, and that flow as the value of a variable
        let mut observed = Vec::new();
        if ports {
            for _ in 0..rng.below(4) {
                let to = pair(rng);
                if !free(to, &taken) {
                    continue;
                }
                let g = rng.pick(&coefficients) * if rng.chance(3) { -1.0 } else { 1.0 };
                let port = rng.below(2);
                stmts.push((Stmt::FlowOfPort { to, g, port }, Form::Plain, rng.chance(4)));
            }
            observed.extend((0..2).filter(|_| rng.chance(2)));
            let read = stmts.iter().any(|(stmt, ..)| matches!(stmt, Stmt::FlowOfPort { .. }));
            if !read && observed.is_empty() {
                observed.push(rng.below(2));
            }
        }
        // in any order
        for last in (1..stmts.len()).rev() {
            stmts.swap(last, rng.below(last + 1));
        }
        Network { nets, stmts, observed }
    }

    fn source(&self, name: &str) -> String {
        let mut decls = String::new();
        let mut body = String::new();
        for (pos, &(stmt, form, guarded)) in self.stmts.iter().enumerate() {
            let guard = if guarded { "if (sw > 0.5) " } else { "" };
            let line = match stmt {
                Stmt::Potential { to, c } => format!("V({}) <+ {c:?};", nets(to)),
                Stmt::FlowOfFlow { to, g, of, reversed } => {
                    let (of, g) = match of {
                        (hi, Some(lo)) if reversed => ((lo, Some(hi)), -g),
                        of => (of, g),
                    };
                    format!("I({}) <+ {g:?} * I({});", nets(to), nets(of))
                }
                Stmt::FlowOfPort { to, g, port } => {
                    format!("I({}) <+ {g:?} * I(<{}>);", nets(to), net(port))
                }
                Stmt::Flow { to, g, of, charge } => {
                    let reversed = |(hi, lo): Pair| (lo.unwrap(), Some(hi));
                    let (to, g) = match form {
                        Form::ToReversed => (nets(reversed(to)), -g),
                        Form::ToNamed => {
                            writeln!(decls, "    branch ({}) br{pos};", nets(to)).unwrap();
                            (format!("br{pos}"), g)
                        }
                        _ => (nets(to), g),
                    };
                    let (of, g) = match (of, form) {
                        (Some(of), Form::OfReversed) => (Some(nets(reversed(of))), -g),
                        (Some(of), Form::OfNamed) => {
                            writeln!(decls, "    branch ({}) br{pos};", nets(of)).unwrap();
                            (Some(format!("br{pos}")), g)
                        }
                        (of, _) => (of.map(nets), g),
                    };
                    let value = match of {
                        Some(of) => format!("{g:?} * V({of})"),
                        None => format!("{g:?}"),
                    };
                    if charge {
                        format!("I({to}) <+ ddt({value});")
                    } else {
                        format!("I({to}) <+ {value};")
                    }
                }
            };
            writeln!(body, "        {guard}{line}").unwrap();
        }
        for &port in &self.observed {
            let port = net(port);
            writeln!(decls, "    (* desc = \"the flow into {port}\" *) real i{port};").unwrap();
            writeln!(body, "        i{port} = I(<{port}>);").unwrap();
        }
        let own: Vec<String> = (2..self.nets).map(net).collect();
        format!(
            "module {name}(a, b);\n    inout a, b;\n    electrical a, b;\n    electrical {};\n{decls}    \
             parameter real sw = 1.0;\n    analog begin\n{body}    end\nendmodule\n",
            own.join(", ")
        )
    }

    /// The unknowns of the simulation by their names, the matrices of the flows and of the
    /// charges over them, the flows that depend on no unknown, and the values of the unknowns
    /// at the solution; `None` for a network without one solution. Without `on`, the
    /// statements under the parameter are not there: the unknowns are those of the module all
    /// the same, less the nets that a potential of zero no longer makes one node.
    fn solved(&self, on: bool) -> Option<Solved> {
        let is_on = |guarded: bool| on || !guarded;
        // the nets that are one node, and those that are the reference node
        let mut group: Vec<usize> = (0..self.nets).collect();
        let mut reference = vec![false; self.nets];
        let mut used = vec![false; self.nets];
        for &(stmt, _, guarded) in &self.stmts {
            let (to, of) = match stmt {
                Stmt::Potential { to, .. } => (to, None),
                Stmt::Flow { to, of, .. } => (to, of),
                Stmt::FlowOfFlow { to, of, .. } => (to, Some(of)),
                Stmt::FlowOfPort { to, .. } => (to, None),
            };
            for (hi, lo) in [Some(to), of].into_iter().flatten() {
                used[hi] = true;
                if let Some(lo) = lo {
                    used[lo] = true;
                }
            }
            if let Stmt::Potential { to: (hi, lo), c } = stmt {
                if c != 0.0 || !is_on(guarded) {
                    continue;
                }
                let first_hi = first(&group, hi);
                match lo {
                    None => reference[first_hi] = true,
                    Some(lo) => {
                        let first_lo = first(&group, lo);
                        let (keep, drop) = (first_hi.min(first_lo), first_hi.max(first_lo));
                        group[drop] = keep;
                        reference[keep] = reference[first_hi] || reference[first_lo];
                    }
                }
            }
        }
        // a net that nothing is connected to is no unknown
        for index in 2..self.nets {
            if !used[index] {
                reference[index] = true;
            }
        }

        let mut names = Vec::new();
        let mut unknown: Vec<Option<usize>> = vec![None; self.nets];
        for index in 0..self.nets {
            let first = first(&group, index);
            if reference[first] {
                continue;
            }
            if first == index {
                names.push(net(index));
                unknown[index] = Some(names.len() - 1);
            } else {
                unknown[index] = unknown[first];
            }
        }
        let nodes = names.len();
        // the unknown of the flow of each source of potential
        let mut flow_of: Vec<(Pair, usize)> = Vec::new();
        for &(stmt, ..) in &self.stmts {
            if let Stmt::Potential { to, c } = stmt {
                if c != 0.0 {
                    names.push(format!("flow({})", nets(to).replace(", ", ",")));
                    flow_of.push((to, names.len() - 1));
                }
            }
        }
        // the unknown of the flow into each terminal that is read
        let mut port_flow: Vec<(usize, usize)> = Vec::new();
        for port in 0..2 {
            let read = self.observed.contains(&port)
                || self.stmts.iter().any(
                    |(stmt, ..)| matches!(stmt, Stmt::FlowOfPort { port: of, .. } if *of == port),
                );
            if read {
                names.push(format!("flow(<{}>)", net(port)));
                port_flow.push((port, names.len() - 1));
            }
        }

        let size = names.len();
        let mut flows = vec![vec![0.0; size]; size];
        let mut charges = vec![vec![0.0; size]; size];
        let mut constant = vec![0.0; size];
        let ends = |(hi, lo): Pair| [(unknown[hi], 1.0), (lo.and_then(|lo| unknown[lo]), -1.0)];
        let mut source = nodes;
        for &(stmt, _, guarded) in &self.stmts {
            if !is_on(guarded) {
                continue;
            }
            match stmt {
                Stmt::Flow { to, g, of, charge } => {
                    for (row, into) in ends(to) {
                        let Some(row) = row else { continue };
                        match of {
                            None => constant[row] += into * g,
                            Some(of) => {
                                for (col, sign) in ends(of) {
                                    let Some(col) = col else { continue };
                                    let matrix = if charge { &mut charges } else { &mut flows };
                                    matrix[row][col] += into * sign * g;
                                }
                            }
                        }
                    }
                }
                // the flow of the source leaves its first net, and its equation is the
                // potential that is contributed less the potential of the branch
                Stmt::Potential { to, c } if c != 0.0 => {
                    for (node, sign) in ends(to) {
                        let Some(node) = node else { continue };
                        flows[node][source] += sign;
                        flows[source][node] -= sign;
                    }
                    constant[source] += c;
                    source += 1;
                }
                Stmt::Potential { .. } => (),
                // the flow of the source, from its first net to its second one, times g
                Stmt::FlowOfFlow { to, g, of, .. } => {
                    let col = flow_of.iter().find(|(pair, _)| *pair == of).unwrap().1;
                    for (row, into) in ends(to) {
                        let Some(row) = row else { continue };
                        flows[row][col] += into * g;
                    }
                }
                // the flow into the terminal times g
                Stmt::FlowOfPort { to, g, port } => {
                    let col = port_flow.iter().find(|(of, _)| *of == port).unwrap().1;
                    for (row, into) in ends(to) {
                        let Some(row) = row else { continue };
                        flows[row][col] += into * g;
                    }
                }
            }
        }
        // The flow into a terminal is what leaves its node through the statements: the
        // equation of its unknown is the unknown less the row of that node, and less the
        // rows of the nets of the module that a potential of zero can make one node with the
        // terminal, whether that potential is switched on in this instance or not. A net
        // that is a node of its own has nothing else connected to it: its row is zero at the
        // solution.
        for &(port, row) in &port_flow {
            let mut nets_of_port = vec![port];
            let mut next = 0;
            while let Some(&net) = nets_of_port.get(next) {
                next += 1;
                for &(stmt, ..) in &self.stmts {
                    let Stmt::Potential { to: (hi, Some(lo)), c } = stmt else { continue };
                    let other = if hi == net {
                        lo
                    } else if lo == net {
                        hi
                    } else {
                        continue;
                    };
                    if c == 0.0 && other >= 2 && !nets_of_port.contains(&other) {
                        nets_of_port.push(other);
                    }
                }
            }
            let mut nodes: Vec<usize> =
                nets_of_port.iter().filter_map(|&net| unknown[net]).collect();
            nodes.sort_unstable();
            nodes.dedup();
            for col in 0..size {
                flows[row][col] = -nodes.iter().map(|&node| flows[node][col]).sum::<f64>();
                charges[row][col] = -nodes.iter().map(|&node| charges[node][col]).sum::<f64>();
            }
            flows[row][row] += 1.0;
            constant[row] = -nodes.iter().map(|&node| constant[node]).sum::<f64>();
        }

        // a at 1 V, b at 0.25 V; the other unknowns from their equations
        let mut values = vec![0.0; size];
        let given: Vec<usize> = [0, 1].into_iter().filter_map(|index| unknown[index]).collect();
        for (&index, value) in given.iter().zip([1.0, 0.25]) {
            values[index] = value;
        }
        let open: Vec<usize> = (0..size).filter(|index| !given.contains(index)).collect();
        let mut system: Vec<Vec<f64>> = open
            .iter()
            .map(|&row| {
                let rhs = -constant[row]
                    - given.iter().map(|&col| flows[row][col] * values[col]).sum::<f64>();
                open.iter().map(|&col| flows[row][col]).chain([rhs]).collect()
            })
            .collect();
        let count = open.len();
        for col in 0..count {
            let pivot = (col..count)
                .max_by(|&x, &y| system[x][col].abs().total_cmp(&system[y][col].abs()))?;
            if system[pivot][col].abs() < 1e-6 {
                return None;
            }
            system.swap(col, pivot);
            for row in col + 1..count {
                let factor = system[row][col] / system[col][col];
                if factor != 0.0 {
                    for k in col..=count {
                        system[row][k] -= factor * system[col][k];
                    }
                }
            }
        }
        for row in (0..count).rev() {
            let known: f64 = (row + 1..count).map(|col| system[row][col] * values[open[col]]).sum();
            values[open[row]] = (system[row][count] - known) / system[row][row];
            if values[open[row]].abs() > 100.0 {
                return None;
            }
        }
        Some(Solved { names, flows, charges, constant, values, port_flow })
    }
}

struct Solved {
    names: Vec<String>,
    flows: Vec<Vec<f64>>,
    charges: Vec<Vec<f64>>,
    constant: Vec<f64>,
    values: Vec<f64>,
    /// the terminals whose flow is read, each with its unknown
    port_flow: Vec<(usize, usize)>,
}

/// `count` networks with one solution each, from the seed `seed` on, in one file: what is
/// wrong with the compiled modules, a line for each. With `ports`, a network that has a
/// statement under the parameter is looked at with the parameter off as well, where it has
/// one solution then.
fn wrong(seed: u64, count: usize, compact: bool, probes: bool, ports: bool) -> Result<Vec<String>> {
    let mut rng = Rng::new(seed);
    let mut networks = Vec::new();
    let mut text = "`include \"disciplines.vams\"\n".to_owned();
    while networks.len() < count {
        let network = Network::new(&mut rng, probes, ports);
        if let Some(solved) = network.solved(true) {
            let name = format!("net{}", networks.len());
            text.push_str(&network.source(&name));
            let guarded = network.stmts.iter().any(|&(.., guarded)| guarded);
            let off = if ports && guarded { network.solved(false) } else { None };
            networks.push((name, network, solved, off));
        }
    }
    let root_file = Utf8PathBuf::try_from(std::env::temp_dir())?
        .join(format!("openvaf_networks_{seed}_{compact}_{probes}.va"));
    std::fs::write(&root_file, text)?;
    let libs = compile_and_load_modules(&root_file, compact);

    let mut wrong = Vec::new();
    let runs = networks.iter().flat_map(|(name, network, solved, off)| {
        [(name, network, Some(solved), 1.0), (name, network, off.as_ref(), 0.0)]
    });
    for (name, network, solved, sw) in runs {
        let Some(solved) = solved else { continue };
        let mut said = |what: String| {
            wrong.push(format!(
                "seed {seed}, compact={compact}, sw={sw}, {what}\n{}",
                network.source(name)
            ))
        };
        let desc = libs
            .iter()
            .find(|desc| unsafe { osdi_str(desc.name) } == name)
            .unwrap_or_else(|| panic!("module {name} was compiled"));
        let model = desc.new_model();
        if sw != 1.0 {
            model.set_real_param(desc.param_id("sw"), sw);
        }
        model.process_params()?;
        let mut instance = model.new_instance();
        // a set-up that stops is reported with its network
        let set_up = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            instance.mock_simulation(&model, desc.num_terminals, 300.0)
        }));
        let Ok(sim) = set_up else {
            said("the set-up of the instance stopped".to_owned());
            continue;
        };
        let mut sim = sim?;

        let mut found: Vec<&str> =
            sim.nodes.iter().copied().filter(|node| *node != "gnd").collect();
        found.sort_unstable();
        let mut expected: Vec<&str> = solved.names.iter().map(String::as_str).collect();
        expected.sort_unstable();
        // The flow of a source has the direction of the first statement that names it: with
        // probes of the flow that can be the reverse of the source's, and the unknown is
        // then the negative one, with the name the other way round.
        let reverse = |name: &str| -> Option<String> {
            let (hi, lo) = name.strip_prefix("flow(")?.strip_suffix(')')?.split_once(',')?;
            Some(format!("flow({lo},{hi})"))
        };
        let unknowns: Vec<Option<(String, f64)>> = solved
            .names
            .iter()
            .map(|name| {
                if found.contains(&name.as_str()) {
                    return Some((name.clone(), 1.0));
                }
                let reversed = reverse(name).filter(|it| probes && found.contains(&it.as_str()));
                reversed.map(|name| (name, -1.0))
            })
            .collect();
        if found.len() != expected.len() || unknowns.iter().any(Option::is_none) {
            said(format!("the unknowns are {found:?}, expected {expected:?}"));
            continue;
        }
        let unknowns: Vec<(String, f64)> = unknowns.into_iter().flatten().collect();
        for ((unknown, sign), value) in unknowns.iter().zip(&solved.values) {
            sim.set_voltage(unknown, sign * value);
        }
        instance.eval(&model, &mut sim, EvalFlags::ANALYSIS_DC | EvalFlags::CALC_OP);
        instance.load_dae(&model, &mut sim);

        let near =
            |found: f64, expected: f64| (found - expected).abs() <= 1e-9 * (1.0 + expected.abs());
        // the variable that is the flow into a terminal
        for &(port, row) in &solved.port_flow {
            if !network.observed.contains(&port) {
                continue;
            }
            let port = net(port);
            let found = instance.real_opvar(&model, desc.opvar_id(&format!("i{port}")));
            if !near(found, solved.values[row]) {
                said(format!("I(<{port}>) is {found:e}, expected {:e}", solved.values[row]));
            }
        }
        let at = |matrix: &[Vec<f64>], row: usize| -> f64 {
            matrix[row].iter().zip(&solved.values).map(|(entry, value)| entry * value).sum()
        };
        for (row, (unknown, sign)) in unknowns.iter().enumerate() {
            let flow = sign * (at(&solved.flows, row) + solved.constant[row]);
            let charge = sign * at(&solved.charges, row);
            let (resist, react) = sim.read_residual(unknown);
            if !near(resist, flow) {
                said(format!("{resist:e} leaves {unknown}, expected {flow:e}"));
            }
            if !near(react, charge) {
                said(format!("the charge at {unknown} is {react:e}, expected {charge:e}"));
            }
            for (col, (other, other_sign)) in unknowns.iter().enumerate() {
                let (resist, react) = sim.read_jacobian_entry(unknown, other).unwrap_or((0.0, 0.0));
                let both = sign * other_sign;
                let (flow, charge) =
                    (both * solved.flows[row][col], both * solved.charges[row][col]);
                if !near(resist, flow) || !near(react, charge) {
                    said(format!(
                        "the entry ({unknown}, {other}) of the matrix is {resist:e} and {react:e}, \
                         expected {flow:e} and {charge:e}"
                    ));
                }
            }
        }
    }
    Ok(wrong)
}

/// 240 networks, with `-s` and without: six seeds of 40 networks each. `NETWORK_SEEDS=n` in
/// the environment takes n seeds.
pub fn linear() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }
    let seeds = std::env::var("NETWORK_SEEDS").ok().and_then(|it| it.parse().ok()).unwrap_or(6);
    let mut wrong_ones = Vec::new();
    for seed in 0..seeds {
        for compact in [true, false] {
            wrong_ones.extend(wrong(seed, 40, compact, false, false)?);
        }
    }
    assert!(
        wrong_ones.is_empty(),
        "{} differences, the first of them:\n{}",
        wrong_ones.len(),
        wrong_ones[..wrong_ones.len().min(6)].join("\n")
    );
    Ok(())
}

/// 240 networks in which flows depend on the flow of a source of potential, read in the
/// direction of the source or against it, in front of the source or behind it; with `-s` and
/// without: six seeds of 40 networks each. `NETWORK_SEEDS=n` in the environment takes n seeds.
pub fn flow_probes() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }
    let seeds = std::env::var("NETWORK_SEEDS").ok().and_then(|it| it.parse().ok()).unwrap_or(6);
    let mut wrong_ones = Vec::new();
    for seed in 1000..1000 + seeds {
        for compact in [true, false] {
            wrong_ones.extend(wrong(seed, 40, compact, true, false)?);
        }
    }
    assert!(
        wrong_ones.is_empty(),
        "{} differences, the first of them:\n{}",
        wrong_ones.len(),
        wrong_ones[..wrong_ones.len().min(6)].join("\n")
    );
    Ok(())
}

/// 240 networks in which flows depend on the flow into a terminal (`I(<a>)`) and variables
/// have that flow as their value, beside the flows of sources of potential; with `-s` and
/// without, with the parameter of the statements on and off: six seeds of 40 networks each.
/// `NETWORK_SEEDS=n` in the environment takes n seeds.
pub fn port_flows() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }
    let seeds = std::env::var("NETWORK_SEEDS").ok().and_then(|it| it.parse().ok()).unwrap_or(6);
    let mut wrong_ones = Vec::new();
    for seed in 2000..2000 + seeds {
        for compact in [true, false] {
            wrong_ones.extend(wrong(seed, 40, compact, true, true)?);
        }
    }
    assert!(
        wrong_ones.is_empty(),
        "{} differences, the first of them:\n{}",
        wrong_ones.len(),
        wrong_ones[..wrong_ones.len().min(6)].join("\n")
    );
    Ok(())
}
