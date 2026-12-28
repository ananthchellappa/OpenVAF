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
pub use basedb::diagnostics::sink::{color_choice, QuietStderr};
use basedb::diagnostics::{ConsoleSink, DiagnosticSink, Label, LabelStyle, Report};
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
// `print!` and `println!` of stdx, not those of the standard library: a dump that cannot be
// written is no panic
use stdx::{print, println};
pub use target::host_triple;
pub use target::spec::{get_target_names, Target};
use termcolor::{Color, ColorSpec, WriteColor};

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

/// The most arenas that the allocator of glibc may make under a limit of the address
/// space of `address_space` bytes: one for each 256 MiB that the limit has above a
/// gibibyte, at least one. `None` without a limit: the allocator decides, as before. It
/// gives every thread an arena, which reserves 64 MiB of address space at a time: with
/// twenty workers a compile under a limit of 2 GiB ended at random. mimalloc, the
/// allocator of the code of `openvaf-r` itself, reserves a gibibyte where the limit has
/// room, so the arenas may reserve a quarter of what is above that. Fewer cost time: two
/// or three arenas under 3 GiB made some compiles with twenty workers a third longer.
/// One arena, which a limit below 1,536 MiB gets, costs the most: two or more workers
/// that share it are slower. The review of this rule measured a file of 24 modules with
/// two workers under 1,000 MiB, on a shared machine: 1.38 to 1.47 times the time of the
/// compile under that limit without the rule. One worker lost nothing.
#[cfg(all(target_os = "linux", target_env = "gnu"))]
fn arena_max(address_space: Option<u64>) -> Option<libc::c_int> {
    let arenas = address_space?.saturating_sub(1 << 30) >> 28;
    Some(arenas.clamp(1, libc::c_int::MAX as u64) as libc::c_int)
}

/// The number of arenas that the compiler tells the allocator of glibc, or `None`: it
/// tells none. `address_space` is the limit of the address space in bytes.
/// `malloc_arena_max` and `glibc_tunables` are the values of the two variables of the
/// environment with which a user sets the number (`None`: the variable is not there).
/// Without a limit there is no number. There is none either where the user has set a
/// plain number above zero, as `MALLOC_ARENA_MAX` or as the last
/// `glibc.malloc.arena_max` among the tunables of `GLIBC_TUNABLES`, which `:` separates:
/// that number stands. Any other value does not count as set, so that an empty one, `0`
/// or `abc`, which glibc ignores, does not keep the compiler from telling its number.
/// This is not in every case what glibc reads. It also takes `-1`, `0x4` and a number
/// with a blank in front, where the compiler tells its own. It takes nothing from `08`
/// and from tunables that it refuses as a whole, where the compiler tells none.
#[cfg(all(target_os = "linux", target_env = "gnu"))]
fn arena_max_to_set(
    address_space: Option<u64>,
    malloc_arena_max: Option<&str>,
    glibc_tunables: Option<&str>,
) -> Option<libc::c_int> {
    let tunable = glibc_tunables.and_then(|tunables| {
        tunables.rsplit(':').find_map(|tunable| tunable.strip_prefix("glibc.malloc.arena_max="))
    });
    let set = |value: &str| value.parse::<u64>().is_ok_and(|arenas| arenas > 0);
    if malloc_arena_max.is_some_and(set) || tunable.is_some_and(set) {
        return None;
    }
    arena_max(address_space)
}

/// Tells the allocator of glibc the number of [`arena_max_to_set`]: once in a process,
/// and before the compile makes a thread. A process that already has threads when it
/// calls [`compile`] (a test, a program that uses this library) gets the number late and
/// keeps it for its life; the threads that verilogae makes itself do not pass here.
#[cfg(all(target_os = "linux", target_env = "gnu"))]
fn limit_arenas(address_space: Option<u64>) {
    static ONCE: std::sync::Once = std::sync::Once::new();
    // a byte that is no text is no digit for glibc either
    let user = |name| std::env::var_os(name).map(|value| value.to_string_lossy().into_owned());
    let (arena_max, tunables) = (user("MALLOC_ARENA_MAX"), user("GLIBC_TUNABLES"));
    let Some(arenas) = arena_max_to_set(address_space, arena_max.as_deref(), tunables.as_deref())
    else {
        return;
    };
    // SAFETY: the call sets one number of the allocator
    ONCE.call_once(|| unsafe {
        libc::mallopt(libc::M_ARENA_MAX, arenas);
    });
}

/// Runs `job` on a thread with a stack of [`STACK_SIZE`] and the name of this thread, and
/// waits for it. A panic of the job goes on in this thread, as it did when the job ran
/// here. Where the address space is limited below [`MIN_ADDRESS_SPACE`], or the system
/// has no room for such a stack, the job runs in this thread.
fn with_stack<T: Send>(job: impl Fn() -> T + Sync) -> T {
    let address_space = address_space_limit();
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    limit_arenas(address_space);
    if !takes_large_stack(address_space) {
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
    // a line that cannot be written is dropped: no write to this stream is an error
    let mut stderr = QuietStderr::unbuffered();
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
        // an error that is only seen in the compiled module: most have no place in the
        // source
        Err(err) => {
            let mut sink = ConsoleSink::new(&db);
            let mut report = Report::error().with_message(err.to_string()).with_notes(err.notes());
            if let Some((place, what)) = err.place() {
                report = report.with_labels(vec![Label {
                    style: LabelStyle::Primary,
                    file_id: place.file,
                    range: place.range.into(),
                    message: what,
                }]);
            }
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
    // what a linker that fails has written is a message of the compiler: where it cannot
    // be written it is dropped, and the link has failed all the same
    let mut linker_output = QuietStderr::unbuffered();
    let linked = link(None, &opts.target, lib_file.as_ref(), &mut linker_output, |linker| {
        for path in &paths {
            linker.add_object(path);
        }
    });
    // no library is made of the object files: they are removed, and the error is that of
    // the link
    if linked.is_err() {
        for obj_file in &paths {
            let _ = remove_file(obj_file);
        }
    }
    linked?;

    for obj_file in paths {
        remove_file(obj_file).context("failed to delete intermediate compile artifact")?;
    }

    let seconds = Instant::elapsed(&start).as_secs_f64();
    // a line that cannot be written is dropped: no write to this stream is an error
    let mut stderr = QuietStderr::unbuffered();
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

    /// Under a limit of the address space the allocator of the C library may make one
    /// arena, and above a gibibyte one for each 256 MiB of the limit: the arenas may
    /// reserve a quarter of what the limit has above the gibibyte
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    #[test]
    fn arenas_by_the_limit_of_the_address_space() {
        use super::arena_max;
        const MIB: u64 = 1 << 20;
        const GIB: u64 = 1 << 30;
        assert_eq!(arena_max(Some(0)), Some(1));
        assert_eq!(arena_max(Some(GIB - 1)), Some(1));
        assert_eq!(arena_max(Some(GIB)), Some(1));
        assert_eq!(arena_max(Some(GIB + 256 * MIB)), Some(1));
        assert_eq!(arena_max(Some(GIB + 512 * MIB - 1)), Some(1));
        assert_eq!(arena_max(Some(GIB + 512 * MIB)), Some(2));
        assert_eq!(arena_max(Some(GIB + 512 * MIB + 1)), Some(2));
        assert_eq!(arena_max(Some(GIB + 768 * MIB - 1)), Some(2));
        assert_eq!(arena_max(Some(GIB + 768 * MIB)), Some(3));
        assert_eq!(arena_max(Some(2 * GIB - 1)), Some(3));
        assert_eq!(arena_max(Some(2 * GIB)), Some(4));
        assert_eq!(arena_max(Some(3 * GIB)), Some(8));
        assert_eq!(arena_max(Some(4 * GIB)), Some(12));
        assert_eq!(arena_max(Some(16 * GIB)), Some(60));
        // limits of the tests and of the measurements; `ulimit -v` counts in units of
        // 1024 bytes
        assert_eq!(arena_max(Some(700 * MIB)), Some(1));
        assert_eq!(arena_max(Some(1400 * MIB)), Some(1));
        assert_eq!(arena_max(Some(3000 * MIB)), Some(7));
        assert_eq!(arena_max(Some(4000 * MIB)), Some(11));
        assert_eq!(arena_max(Some(3_500_000 * 1024)), Some(9));
        // a limit beyond any memory: the largest number that the allocator takes
        assert_eq!(arena_max(Some(u64::MAX - 1)), Some(libc::c_int::MAX));
    }

    /// Without a limit the allocator gets no number: it decides, as it did before
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    #[test]
    fn no_number_of_arenas_without_a_limit() {
        assert_eq!(super::arena_max(None), None);
    }

    /// A number of arenas of the user stands where it is a plain number above zero: as
    /// `MALLOC_ARENA_MAX`, or as the last `glibc.malloc.arena_max` among the tunables of
    /// `GLIBC_TUNABLES`. In a row: `MALLOC_ARENA_MAX`, `GLIBC_TUNABLES` (`@` stands for
    /// `glibc.malloc.arena_max`), whether the number stands. Where it stands the compiler
    /// tells none, under any limit. Where it does not, the compiler tells its own: none
    /// without a limit, 1 under 700 MiB, 8 under 3 GiB. What glibc 2.43 does with the
    /// variables of each row was measured by compiles.
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    #[test]
    fn arenas_of_the_user_stand_as_a_plain_number() {
        use super::arena_max_to_set;
        const MIB: u64 = 1 << 20;
        const GIB: u64 = 1 << 30;
        let rows: &[(Option<&str>, Option<&str>, bool)] = &[
            // As glibc does: it takes the user's number in the rows with `true`, and
            // none in the others. Of two `glibc.malloc.arena_max` the last one counts.
            (None, None, false),
            (Some(""), None, false),
            (Some("0"), None, false),
            (Some("abc"), None, false),
            (Some("4 "), None, false),
            (Some("4abc"), None, false),
            (Some("18446744073709551616"), None, false),
            (Some("1"), None, true),
            (Some("64"), None, true),
            (Some("4294967297"), None, true),
            (Some("+4"), None, true),
            (Some("04"), None, true),
            (None, Some("@=4"), true),
            (None, Some("@=0"), false),
            (None, Some("@=abc"), false),
            (None, Some("glibc.malloc.tcache_count=7"), false),
            (None, Some("glibc.malloc.tcache_count=7:@=4"), true),
            (None, Some("@=2:@=4"), true),
            (None, Some("@=4:@=abc"), false),
            (Some("abc"), Some("@=4"), true),
            (Some("2"), Some("@=abc"), true),
            // Not as glibc does, first kind: glibc takes the number of these spellings,
            // and the compiler tells its own all the same. The number of the rule is
            // in the place of the user's.
            (Some("-1"), None, false),
            (Some("0x4"), None, false),
            (Some(" 4"), None, false),
            (None, Some("@=0x4"), false),
            (None, Some("@= 4"), false),
            // Not as glibc does, second kind: glibc takes no number here, and the
            // compiler tells none either. `08` is no number for glibc, which reads
            // octal after `0`, and it reads nothing of tunables whose end is no
            // `name=value`.
            (Some("08"), None, true),
            (None, Some("@=4:"), true),
            (None, Some("@=4:foo"), true),
        ];
        let mut wrong = Vec::new();
        for &(malloc_arena_max, glibc_tunables, stands) in rows {
            let glibc_tunables =
                glibc_tunables.map(|tunables| tunables.replace('@', "glibc.malloc.arena_max"));
            let found = [None, Some(700 * MIB), Some(3 * GIB)]
                .map(|limit| arena_max_to_set(limit, malloc_arena_max, glibc_tunables.as_deref()));
            let expected = if stands { [None, None, None] } else { [None, Some(1), Some(8)] };
            if found != expected {
                wrong.push(format!(
                    "{malloc_arena_max:?} {glibc_tunables:?}: {found:?}, not {expected:?}"
                ));
            }
        }
        assert!(wrong.is_empty(), "{} of {} rows: {wrong:#?}", wrong.len(), rows.len());
    }
}
