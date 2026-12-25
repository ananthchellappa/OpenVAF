// Re-export the correct llvm-sys version based on feature flags
#[cfg(feature = "llvm18")]
extern crate llvm_sys_181 as llvm_sys;
#[cfg(feature = "llvm19")]
extern crate llvm_sys_191 as llvm_sys;
#[cfg(feature = "llvm20")]
extern crate llvm_sys_201 as llvm_sys;
#[cfg(feature = "llvm21")]
extern crate llvm_sys_211 as llvm_sys;
#[cfg(feature = "llvm22")]
extern crate llvm_sys_221 as llvm_sys;
#[cfg(feature = "llvm23")]
extern crate llvm_sys_231 as llvm_sys;

use std::fs::{create_dir_all, remove_file};
use std::io::Write;
use std::time::Instant;

use anyhow::{Context, Result};
use basedb::diagnostics::{ConsoleSink, DiagnosticSink, Report};
pub use basedb::lints::{builtin as builtin_lints, LintLevel};
use basedb::BaseDB;
use camino::Utf8PathBuf;
use hir::CompilationDB;
pub use hir::InstantiationError;
use linker::link;
pub use llvm_sys::target_machine::LLVMCodeGenOptLevel;
use mir_llvm::LLVMBackend;
pub use paths::AbsPathBuf;
use sim_back::{collect_modules, print_intern, print_module};
pub use target::host_triple;
pub use target::spec::{get_target_names, Target};
use termcolor::{Color, ColorChoice, ColorSpec, StandardStream, WriteColor};

mod cache;

#[derive(Debug, Clone)]
pub enum CompilationDestination {
    Path { lib_file: Utf8PathBuf },
    Cache { cache_dir: Utf8PathBuf },
}

pub enum CompilationTermination {
    Compiled { lib_file: Utf8PathBuf },
    FatalDiagnostic,
}

#[derive(Debug, Clone)]
pub struct Opts {
    pub dry_run: bool,
    pub defines: Vec<String>,
    pub codegen_opts: Vec<String>,
    pub lints: Vec<(String, LintLevel)>,
    pub input: Utf8PathBuf,
    pub output: CompilationDestination,
    pub include: Vec<AbsPathBuf>,
    pub opt_lvl: LLVMCodeGenOptLevel,
    pub target: Target,
    pub target_cpu: String,
    pub dump_mir: bool,
    pub dump_unopt_mir: bool,
    pub dump_ir: bool,
    pub dump_unopt_ir: bool,
    pub compact: bool,
    pub dump_hs: bool,
    /// IEEE 1364-2005 random number generator (not used yet)
    pub ieee1364: bool,
}
// pub fn dump_json(opts: &Opts) -> Result<CompilationTermination> {
//     let input =
//         opts.input.canonicalize().with_context(|| format!("failed to resolve {}", opts.input))?;
//     let input = AbsPathBuf::assert(input);
//     let db = CompilationDB::new_fs(input, &opts.include, &opts.defines, &opts.lints)?;
//     let modules = if let Some(modules) = collect_modules(&db, true, &mut ConsoleSink::new(&db)) {
//         modules
//     } else {
//         return Ok(CompilationTermination::FatalDiagnostic);
//     };
//     for module in modules {
//         let (func, intern, strings, cfg) = module.build_opvar_mir(&db);
//         let json = func.to_json(
//             &cfg,
//             &strings,
//             |param| match *intern.params.get_index(param).unwrap().0 {
//                 ParamKind::Param(param) => ("parameters", param.name(&db)),
//                 ParamKind::Abstime => ("sim_state", "$abstime".to_owned()),
//                 ParamKind::EnableIntegration => todo!(),
//                 ParamKind::Voltage { hi, lo: Some(lo) } => {
//                     ("voltages", format!("({}, {})", &hi.name(&db), &lo.name(&db)))
//                 }
//                 ParamKind::Voltage { hi, lo: None } => ("voltages", format!("({})", &hi.name(&db))),
//                 ParamKind::Current(hir_lower::CurrentKind::Unnamed { hi, lo: Some(lo) }) => {
//                     ("currents", format!("({}, {})", &hi.name(&db), &lo.name(&db)))
//                 }
//                 ParamKind::Current(hir_lower::CurrentKind::Unnamed { hi, lo: None }) => {
//                     ("currents", format!("({})", hi.name(&db)))
//                 }
//                 ParamKind::Current(hir_lower::CurrentKind::Branch(br)) => {
//                     ("currents", br.name(&db))
//                 }
//                 ParamKind::Temperature => ("sim_state", "$temperature".to_owned()),
//                 ParamKind::ParamGiven { param } => ("param_given", param.name(&db)),
//                 ParamKind::PortConnected { port } => ("port_connected", port.name(&db).to_string()),
//                 ParamKind::ParamSysFun(param) => ("params", format!("${param:?}")),
//                 _ => unreachable!(),
//             },
//             intern.outputs.iter().filter_map(|(kind, val)| {
//                 let name = match *kind {
//                     PlaceKind::Var(var) => var.name(&db).to_string(),
//                     _ => return None,
//                 };
//                 Some((name, val.expand()?))
//             }),
//         );
//         let path = opts.input.with_file_name(format!(
//             "{}_{}.json",
//             opts.input.file_stem().unwrap(),
//             module.module.name(&db)
//         ));
//         if !opts.dry_run {
//             std::fs::write(path, json)?;
//         }
//     }
//     Ok(CompilationTermination::Compiled { lib_file: Utf8PathBuf::default() })
// }

/// The stack of the thread that compiles. The parser, the lowering and the type checking
/// call themselves once for each level of the nesting of the source, and a source has up
/// to 10,000 levels (`parser::MAX_DEPTH`). The stack of the thread that calls, 8 megabytes
/// or less, is full at 800 to 4,000 of them. All of it is address space that the thread
/// reserves; memory is taken for the pages that are used only.
const STACK_SIZE: usize = 256 * 1024 * 1024;

/// The smallest limit of the address space under which the stack of [`STACK_SIZE`] is
/// taken. Under a smaller one it is too large a share of what the compile has: the code
/// generation finds no room, for models that compile on the stack of the caller.
const MIN_ADDRESS_SPACE: u64 = 4 << 30;

/// Whether the compile runs on a thread with a stack of [`STACK_SIZE`], by the limit of
/// the address space of the process in bytes (`None`: there is none)
fn takes_large_stack(address_space: Option<u64>) -> bool {
    address_space.map_or(true, |limit| limit >= MIN_ADDRESS_SPACE)
}

/// The limit of the address space of this process (`RLIMIT_AS`, which `ulimit -v` sets)
#[cfg(unix)]
fn address_space_limit() -> Option<u64> {
    let mut limit = libc::rlimit { rlim_cur: 0, rlim_max: 0 };
    // SAFETY: `limit` is the place for the two numbers that the call writes
    let read = unsafe { libc::getrlimit(libc::RLIMIT_AS, &mut limit) } == 0;
    (read && limit.rlim_cur != libc::RLIM_INFINITY).then_some(limit.rlim_cur as u64)
}

#[cfg(not(unix))]
fn address_space_limit() -> Option<u64> {
    None
}

/// Runs `job` on a thread with a stack of [`STACK_SIZE`] and the name of this thread, and
/// waits for it. A panic of the job goes on in this thread, as it did when the job ran
/// here. Where the address space is limited below [`MIN_ADDRESS_SPACE`], or the system
/// has no room for such a stack, the job runs in this thread.
fn with_stack<T: Send>(job: impl Fn() -> T + Sync) -> T {
    if !takes_large_stack(address_space_limit()) {
        return job();
    }
    let mut thread = std::thread::Builder::new().stack_size(STACK_SIZE);
    if let Some(name) = std::thread::current().name() {
        thread = thread.name(name.to_owned());
    }
    std::thread::scope(|scope| match thread.spawn_scoped(scope, &job) {
        Ok(thread) => thread.join().unwrap_or_else(|panic| std::panic::resume_unwind(panic)),
        Err(_) => job(),
    })
}

pub fn expand(opts: &Opts) -> Result<CompilationTermination> {
    with_stack(|| expand_(opts))
}

fn expand_(opts: &Opts) -> Result<CompilationTermination> {
    let start = Instant::now();

    let input =
        opts.input.canonicalize().with_context(|| format!("failed to resolve {}", opts.input))?;
    let input = AbsPathBuf::assert(input);
    let db = CompilationDB::new_fs(input, &opts.include, &opts.defines, &opts.lints)?;
    let cu = db.compilation_unit();

    let preprocess = cu.preprocess(&db);
    for token in preprocess.ts.iter() {
        // `__FILE__ and `__LINE__ are the name and the number, which stand in no file
        let (text, range) = match preprocess.sm.made_text(token.span.ctx) {
            Some(made) => (made.clone(), token.span.range),
            None => {
                let span = token.span.to_file_span(&preprocess.sm);
                (db.file_text(span.file).unwrap(), span.range)
            }
        };
        match token.kind {
            tokens::parser::SyntaxKind::COMMENT => {
                // Block comments are ok
                // Line comments should be dumped with a newline
                if !text[range].starts_with("/*") {
                    println!("{}", &text[range])
                } else {
                    print!("{}", &text[range])
                }
            }
            _ => {
                // Add a space after each token
                print!("{} ", &text[range])
            }
        };
    }
    println!();

    let mut sink = ConsoleSink::new(&db);
    sink.add_diagnostics(&*preprocess.diagnostics, cu.root_file(), &db);

    if sink.summary(&opts.input.file_name().unwrap()) {
        return Ok(CompilationTermination::FatalDiagnostic);
    }

    let seconds = Instant::elapsed(&start).as_secs_f64();
    let mut stderr = StandardStream::stderr(ColorChoice::Auto);
    stderr.set_color(ColorSpec::new().set_fg(Some(Color::Green)).set_bold(true))?;
    write!(&mut stderr, "Finished")?;
    stderr.set_color(&ColorSpec::new())?;
    writeln!(&mut stderr, " preprocessing {} in {:.2}s", opts.input.file_name().unwrap(), seconds)?;

    Ok(CompilationTermination::Compiled { lib_file: Utf8PathBuf::default() })
}

pub fn compile(opts: &Opts) -> Result<CompilationTermination> {
    with_stack(|| compile_(opts))
}

fn compile_(opts: &Opts) -> Result<CompilationTermination> {
    let start = Instant::now();

    let input =
        opts.input.canonicalize().with_context(|| format!("failed to resolve {}", opts.input))?;
    let input = AbsPathBuf::assert(input);
    let mut db = CompilationDB::new_fs(input, &opts.include, &opts.defines, &opts.lints)?;
    db.set_full_semantics_flag(!opts.compact)?;
    db.set_ieee1364_flag(opts.ieee1364);

    let lib_file = match &opts.output {
        CompilationDestination::Cache { cache_dir } => {
            let file_name = cache::file_name(&db, opts);
            let lib_file = cache_dir.join(file_name);
            if cfg!(not(debug_assertions)) && lib_file.exists() {
                return Ok(CompilationTermination::Compiled { lib_file });
            }
            create_dir_all(cache_dir).context("failed to create cache directory")?;
            lib_file
        }
        CompilationDestination::Path { lib_file } => lib_file.clone(),
    };

    // Lowering of natures from AST into HIR happens here
    let modules = if let Some(modules) = collect_modules(&db, false, &mut ConsoleSink::new(&db)) {
        modules
    } else {
        return Ok(CompilationTermination::FatalDiagnostic);
    };

    let back = LLVMBackend::new(&opts.codegen_opts, &opts.target, opts.target_cpu.clone(), &[]);
    if opts.dry_run {
        return Ok(CompilationTermination::Compiled { lib_file });
    }
    // HIR lowering into MIR happens here
    let compiled = osdi::compile(
        &db,
        &modules,
        &lib_file,
        &opts.target,
        &back,
        true,
        opts.opt_lvl,
        opts.dump_mir,
        opts.dump_unopt_mir,
        opts.dump_ir,
        opts.dump_unopt_ir,
        opts.compact,
        opts.dump_hs,
    );
    let (paths, compiled_modules, literals) = match compiled {
        Ok(compiled) => compiled,
        // the library cannot be written: that is no error of the source
        Err(err @ osdi::CompileError::NotWritten { .. }) => anyhow::bail!("{err}"),
        // an error that is only seen in the compiled module: it has no place in the source
        Err(err) => {
            let mut sink = ConsoleSink::new(&db);
            let report = Report::error().with_message(err.to_string()).with_notes(err.notes());
            sink.add_report(report);
            sink.summary(&db.compilation_unit().name(&db));
            return Ok(CompilationTermination::FatalDiagnostic);
        }
    };

    // Dump natures, disciplines, and their attributes
    /*
    let cu = db.compilation_unit();
    let nda_table = db.nda_table(cu.root_file());
    for (i, nature) in nda_table.natures.iter_enumerated() {
        println!("{:?}: {}", i, nature.name);
        println!("  parent: {:?}", nature.parent);
        println!("  ddt: {:?}", nature.ddt_nature);
        println!("  idt: {:?}", nature.idt_nature);
        for ndx in nature.attr_range.clone() {
            let attr = &nda_table.attributes[ndx];
            println!("  attr {:?} = {:?}", attr.name, attr.value);
        }
    }
    for (i, discipline) in nda_table.disciplines.iter_enumerated() {
        println!("{:?}: {}", i, discipline.name);
        println!("  flow: {:?}", discipline.flow_nature);
        println!("  potential: {:?}", discipline.potential_nature);
        for ndx in discipline.attr_range.clone() {
            let attr = &nda_table.attributes[ndx];
            println!("  attr {:?} = {:?}", attr.name, attr.value);
        }
    }
    */

    // Dump MIR of compiled modules
    if opts.dump_mir || opts.dump_unopt_mir {
        let cu = db.compilation_unit();
        println!("Compilation unit: {}", cu.name(&db));
        println!("");

        println!("Literals:");
        for (k, v) in literals.iter() {
            println!("  {:?} -> '{}'", k, v);
        }
        println!("");

        for (module, cmodule) in modules.iter().zip(compiled_modules.iter()) {
            print_module("  ", &db, &module, &cmodule.dae_system, &cmodule.init);
            println!("");

            println!("Model setup HIR interner of {}", module.module.name(&db));
            print_intern("  ", &db, &cmodule.model_param_intern);
            println!("");

            println!("Instance setup HIR interner of {}", module.module.name(&db));
            print_intern("  ", &db, &cmodule.init.intern);
            println!("");

            println!("Evaluation HIR interner of {}", module.module.name(&db));
            print_intern("  ", &db, &cmodule.intern);
            println!("");
        }
    }

    // TODO configure linker
    link(None, &opts.target, lib_file.as_ref(), |linker| {
        for path in &paths {
            linker.add_object(path);
        }
    })?;

    for obj_file in paths {
        remove_file(obj_file).context("failed to delete intermediate compile artifact")?;
    }

    let seconds = Instant::elapsed(&start).as_secs_f64();
    let mut stderr = StandardStream::stderr(ColorChoice::Auto);
    stderr.set_color(ColorSpec::new().set_fg(Some(Color::Green)).set_bold(true))?;
    write!(&mut stderr, "Finished")?;
    stderr.set_color(&ColorSpec::new())?;
    writeln!(&mut stderr, " building {} in {:.2}s", opts.input.file_name().unwrap(), seconds)?;

    Ok(CompilationTermination::Compiled { lib_file })
}

#[cfg(test)]
mod tests {
    use super::takes_large_stack;

    /// The large stack is taken where the address space has no limit, or one of 4 GiB
    /// and more: under a smaller one it is too large a share of what a compile has
    #[test]
    fn large_stack_by_the_limit_of_the_address_space() {
        const GIB: u64 = 1 << 30;
        assert!(takes_large_stack(None));
        assert!(takes_large_stack(Some(4 * GIB)));
        assert!(takes_large_stack(Some(u64::MAX - 1)));
        assert!(!takes_large_stack(Some(4 * GIB - 1)));
        assert!(!takes_large_stack(Some(0)));
        // `ulimit -v` counts in units of 1024 bytes
        assert!(takes_large_stack(Some(4_500_000 * 1024)));
        assert!(takes_large_stack(Some(4_194_304 * 1024)));
        assert!(!takes_large_stack(Some(4_000_000 * 1024)));
        assert!(!takes_large_stack(Some(1_500_000 * 1024)));
    }
}
