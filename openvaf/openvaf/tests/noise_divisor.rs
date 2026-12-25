//! A noise source as a divisor (`I(a, b) <+ V(a, b) / white_noise(1.0, "n");`) is an
//! expression that the syntax allows (Verilog-AMS 2023, Syntax 4-4), and the module
//! compiles. A division by the value of a source is not linear in that value: the source
//! is an unknown of the module, as it is for `exp(white_noise(...))`.
//!
//! The compiler moves the contributions that are linear in a source out of the equations.
//! A quotient is linear in its dividend and not in its divisor, so a source in a divisor
//! stays an unknown.

// the loader and the mock simulator of the tests in `integration.rs`, which use more of them
#[allow(dead_code)]
mod load;
#[allow(dead_code)]
mod mock_sim;

use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::Mutex;

use camino::Utf8PathBuf;
use load::{load_osdi_lib, osdi_str, EvalFlags, OsdiDescriptor};
use openvaf::{CompilationDestination, CompilationTermination, LLVMCodeGenOptLevel};
use target::spec::Target;

/// One compile at a time
static COMPILER: Mutex<()> = Mutex::new(());

const TEMPERATURE: f64 = 300.0;
/// The potentials of a and b
const TERMINALS: [f64; 2] = [0.5, 0.125];
const FREQUENCY: f64 = 1e3;

/// The module `m(a, b)` with the variable `n`, the parameter `r` and the statements
fn source(stmts: &str) -> String {
    format!(
        "`include \"disciplines.vams\"\nmodule m(a, b);\ninout a, b;\nelectrical a, b;\n\
         parameter real r = 2.0;\nreal n;\nanalog begin\n{stmts}\nend\nendmodule\n"
    )
}

/// The module with the statements, compiled (`compact`: without `-s`) and loaded
fn compile(name: &str, stmts: &str, compact: bool) -> &'static OsdiDescriptor {
    let _one = COMPILER.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let dir = Utf8PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("noise_divisor");
    std::fs::create_dir_all(&dir).unwrap();
    let input = dir.join(format!("{name}.va"));
    std::fs::write(&input, source(stmts)).unwrap();
    let lib_file = input.with_extension(if compact { "osdi" } else { "full.osdi" });
    let opts = openvaf::Opts {
        defines: Vec::new(),
        codegen_opts: Vec::new(),
        lints: Vec::new(),
        input,
        output: CompilationDestination::Path { lib_file },
        include: Vec::new(),
        opt_lvl: LLVMCodeGenOptLevel::LLVMCodeGenLevelAggressive,
        target: Target::host_target().unwrap(),
        target_cpu: "native".to_owned(),
        dry_run: false,
        dump_mir: false,
        dump_unopt_mir: false,
        dump_ir: false,
        dump_unopt_ir: false,
        compact,
        dump_hs: false,
        ieee1364: false,
    };
    let lib_file = match openvaf::compile(&opts).unwrap() {
        CompilationTermination::Compiled { lib_file } => lib_file,
        CompilationTermination::FatalDiagnostic => panic!("{stmts} is refused"),
    };
    let libs = unsafe { load_osdi_lib(&lib_file).unwrap() };
    libs.iter().find(|desc| unsafe { osdi_str(desc.name) } == "m").unwrap()
}

/// What a compiled module is in a noise analysis at the potentials of [`TERMINALS`]
struct Noise {
    /// The unknowns of the module: a, b and those it has made
    unknowns: Vec<&'static str>,
    /// The entries of the matrix that the module has, by row and column: the resistive part
    matrix: Vec<(&'static str, &'static str, f64)>,
    /// The noise sources: the name, the two unknowns it is between, the density
    sources: Vec<(&'static str, &'static str, &'static str, f64)>,
}

fn noise(desc: &'static OsdiDescriptor) -> Noise {
    let model = desc.new_model();
    model.process_params().unwrap();
    let mut instance = model.new_instance();
    let mut sim = instance.mock_simulation(&model, desc.num_terminals, TEMPERATURE).unwrap();
    let unknowns: Vec<&str> = sim.nodes.iter().copied().filter(|node| *node != "gnd").collect();
    // every unknown beside a and b is zero
    for (node, potential) in [("a", TERMINALS[0]), ("b", TERMINALS[1])] {
        sim.set_voltage(node, potential);
    }
    instance.eval(&model, &mut sim, EvalFlags::ANALYSIS_NOISE);
    instance.load_dae(&model, &mut sim);
    let mut matrix = Vec::new();
    for row in &unknowns {
        for col in &unknowns {
            if let Some((resist, _)) = sim.read_jacobian_entry(row, col) {
                matrix.push((*row, *col, resist));
            }
        }
    }
    instance.load_noise(&model, &mut sim, FREQUENCY);
    let name_of = |node: u32| match node {
        u32::MAX => "gnd",
        node => {
            *sim.nodes.get_index(instance.node_mapping()[node as usize].get() as usize).unwrap()
        }
    };
    let sources = desc
        .noise()
        .iter()
        .enumerate()
        .map(|(index, source)| {
            let name = unsafe { osdi_str(source.name) };
            let (hi, lo) = (name_of(source.nodes.node_1), name_of(source.nodes.node_2));
            (name, hi, lo, sim.noise_dense[index])
        })
        .collect();
    Noise { unknowns, matrix, sources }
}

/// Every form in which a noise source alone is the divisor compiles, with `-s` and without
#[test]
fn noise_source_as_a_divisor_compiles() {
    let forms = [
        ("signal", "I(a, b) <+ V(a, b) / white_noise(1.0, \"n\");"),
        ("parameter", "I(a, b) <+ r / white_noise(1.0, \"n\");"),
        ("number", "I(a, b) <+ 1.0 / white_noise(1.0, \"n\");"),
        ("variable", "n = white_noise(1.0, \"n\"); I(a, b) <+ V(a, b) / n;"),
        ("flicker", "I(a, b) <+ V(a, b) / flicker_noise(1.0, 1.0, \"f\");"),
        ("potential", "V(a, b) <+ I(a, b) / white_noise(1.0, \"n\");"),
        ("ddt", "I(a, b) <+ ddt(V(a, b) / white_noise(1.0, \"n\"));"),
        ("two_sources", "I(a, b) <+ white_noise(1.0, \"n1\") / white_noise(1.0, \"n2\");"),
        // these compiled before
        ("second_use", "n = white_noise(1.0, \"n\"); I(a, b) <+ V(a, b) / n + n;"),
        ("divisor_sum", "I(a, b) <+ V(a, b) / (1.0 + white_noise(1.0, \"n\"));"),
        ("dividend", "I(a, b) <+ white_noise(1.0, \"n\") / V(a, b);"),
    ];
    let mut failed = Vec::new();
    for (name, stmts) in forms {
        for compact in [true, false] {
            let compiled = catch_unwind(AssertUnwindSafe(|| {
                compile(&format!("compiles_{name}"), stmts, compact);
            }));
            if compiled.is_err() {
                failed.push(format!("compact={compact} {stmts}"));
            }
        }
    }
    assert!(failed.is_empty(), "{} do not compile:\n{}", failed.len(), failed.join("\n"));
}

impl Noise {
    /// The densities of the noise of the flows into a and into b, with both held at
    /// their potentials: the unknowns that the module has made are eliminated. `None` if
    /// their equations have no solution or a number is not finite.
    fn at_terminals(&self) -> Option<[f64; 2]> {
        let inner = &self.unknowns[2..];
        let entry = |row: &str, col: &str| {
            let found = self.matrix.iter().find(|entry| entry.0 == row && entry.1 == col);
            found.map_or(0.0, |entry| entry.2)
        };
        let mut densities = [0.0; 2];
        for &(_, hi, lo, density) in &self.sources {
            // a unit of the source leaves `hi` and enters `lo`
            let put = |node: &str| (node == hi) as u8 as f64 - (node == lo) as u8 as f64;
            // the equations of the inner unknowns: matrix * x + put = 0
            let mut rows: Vec<Vec<f64>> = inner
                .iter()
                .map(|row| inner.iter().map(|col| entry(row, col)).chain([-put(row)]).collect())
                .collect();
            let n = inner.len();
            for k in 0..n {
                let pivot =
                    (k..n).max_by(|&i, &j| rows[i][k].abs().total_cmp(&rows[j][k].abs()))?;
                rows.swap(k, pivot);
                if rows[k][k] == 0.0 || !rows[k][k].is_finite() {
                    return None;
                }
                for i in 0..n {
                    if i != k {
                        let factor = rows[i][k] / rows[k][k];
                        for j in k..=n {
                            rows[i][j] -= factor * rows[k][j];
                        }
                    }
                }
            }
            let x: Vec<f64> = (0..n).map(|k| rows[k][n] / rows[k][k]).collect();
            for (terminal, name) in ["a", "b"].into_iter().enumerate() {
                let through: f64 = inner.iter().zip(&x).map(|(col, x)| entry(name, col) * x).sum();
                let flow = through + put(name);
                densities[terminal] += density * flow * flow;
            }
        }
        densities.iter().all(|density| density.is_finite()).then_some(densities)
    }

    fn print(&self, what: &str) {
        println!("{what} unknowns: {:?}", self.unknowns);
        println!("{what} matrix: {:?}", self.matrix);
        println!("{what} sources: {:?}", self.sources);
        println!("{what} densities of the flows into a and b: {:?}", self.at_terminals());
    }
}

/// A source as a factor: the density of the noise of the flow from a to b is that of
/// the source times the square of the factor. That is what it was.
#[test]
fn noise_source_as_a_factor() {
    for compact in [true, false] {
        let desc = compile("factor", "I(a, b) <+ V(a, b) * white_noise(2.0, \"n\");", compact);
        let noise = noise(desc);
        noise.print(&format!("factor compact={compact}"));
        let factor = TERMINALS[0] - TERMINALS[1];
        let density = 2.0 * factor * factor;
        assert_eq!(noise.at_terminals(), Some([density, density]), "compact={compact}");
    }
}

/// A source as the divisor: the module loads and is evaluated in a noise analysis. What
/// it gives there is printed, not compared: the standard does not say what the noise of
/// such a flow is, and outside a noise analysis the divisor is zero.
#[test]
fn noise_source_as_the_divisor_is_evaluated() {
    for compact in [true, false] {
        let desc = compile("divisor", "I(a, b) <+ V(a, b) / white_noise(1.0, \"n\");", compact);
        let noise = noise(desc);
        noise.print(&format!("divisor compact={compact}"));
        assert_eq!(noise.unknowns[..2], ["a", "b"], "compact={compact}");
    }
}
