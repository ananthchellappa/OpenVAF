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

use std::collections::HashMap;
use std::ffi::CString;
use std::hash::BuildHasherDefault;
use std::ptr::NonNull;
use std::sync::{Arc, Mutex};

use rustc_hash::FxHasher;

use base_n::CASE_INSENSITIVE;
use camino::{Utf8Path, Utf8PathBuf};
use hir::{CompilationDB, ParamSysFun, Type};
use hir_def::db::HirDefDB;
use hir_lower::{CallBackKind, CallTooDeep, HirInterner, ParamKind, PlaceKind};
use lasso::Rodeo;
use llvm_sys::target::{LLVMABISizeOfType, LLVMDisposeTargetData};
use llvm_sys::target_machine::LLVMCodeGenOptLevel;
use mir::Function;
use mir_llvm::{CodegenCx, LLVMBackend, ModuleLlvm};
use ndatable::nda_arrays;
use salsa::ParallelDatabase;
use sim_back::{CompiledModule, ModuleInfo, NotCompiled};
// `println!` of stdx, not that of the standard library: a dump that cannot be written is no
// panic
use stdx::println;
use stdx::{impl_debug_display, impl_idx_from};
use syntax::sourcemap::FileSpan;
use target::spec::Target;
use typed_indexmap::TiSet;

use crate::compilation_unit::{
    new_codegen, OsdiCompilationUnit, OsdiModule, FILE_ENTRIES, MONITOR_ENTRY,
};
use crate::metadata::osdi_0_5::OsdiTys;
use crate::metadata::{osdi_attribute_c_align, OsdiLimFunction};

mod access;
mod bitfield;
mod compilation_unit;
mod inst_data;
mod metadata;
mod model_data;
mod param_ids;

mod eval;
mod load;
mod ndatable;
mod noise;
mod setup;
mod symbols;

const OSDI_VERSION: (u32, u32) = (0, 5);

use std::sync::Once;

use llvm_sys::target::{LLVM_InitializeNativeAsmPrinter, LLVM_InitializeNativeTarget};

static LLVM_INIT: Once = Once::new();

fn initialize_llvm() {
    LLVM_INIT.call_once(|| unsafe {
        if LLVM_InitializeNativeTarget() != 0 {
            panic!("Failed to initialize native target");
        }
        if LLVM_InitializeNativeAsmPrinter() != 0 {
            panic!("Failed to initialize native ASM printer");
        }
        // Also initialize every other target this LLVM was built with, for
        // cross compilation (--target). Targets missing from the LLVM build
        // fail later with an error from LLVMGetTargetFromTriple.
        llvm_sys::target::LLVM_InitializeAllTargetInfos();
        llvm_sys::target::LLVM_InitializeAllTargets();
        llvm_sys::target::LLVM_InitializeAllTargetMCs();
        llvm_sys::target::LLVM_InitializeAllAsmPrinters();
    });
}

/// What stops the compilation of modules whose source has no error
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CompileError {
    /// The analog block of the module has no end: a loop in it is never left, and every
    /// evaluation comes to that loop (see [`sim_back::NeverEnds`])
    NeverEnds { module: String },
    /// The range of a parameter, or the value of a local parameter, runs `$fatal` whatever
    /// the parameters are (see [`NotCompiled::AlwaysFatal`]). `param` is its name, for an
    /// element of an array that of the element.
    AlwaysFatal { module: String, param: String },
    /// The same for a loop that is never left (see [`NotCompiled::ParamNeverEnds`])
    ParamNeverEnds { module: String, param: String },
    /// The initial value of a kept variable, or the seed of a random number generator,
    /// is not known where the instance is set up (see [`NotCompiled::NoInitialValue`]).
    /// `what` names it: `'x'` for the variable `x`.
    NoInitialValue { module: String, what: String },
    /// A call of the analog function `function` stands more than
    /// [`hir_lower::MAX_CALL_DEPTH`] levels deep, counted through the functions that call
    /// it (see [`NotCompiled::CallTooDeep`]). `call` has its level and its place.
    CallTooDeep { module: String, function: String, call: CallTooDeep },
    /// An object file of the library cannot be written: the folder of the library is
    /// read-only, the disk is full, a folder has the name of the file. `reason` is what the
    /// system says. No object file is left behind.
    NotWritten { file: String, reason: String },
}

impl std::fmt::Display for CompileError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            CompileError::NeverEnds { module } => {
                write!(f, "the analog block of module '{module}' never ends")
            }
            CompileError::AlwaysFatal { module, param } => write!(
                f,
                "the value or the range of parameter '{param}' of module '{module}' always runs $fatal"
            ),
            CompileError::ParamNeverEnds { module, param } => write!(
                f,
                "the value or the range of parameter '{param}' of module '{module}' never ends"
            ),
            CompileError::NoInitialValue { module, what } => write!(
                f,
                "the initial value of {what} of module '{module}' is not known when the instance is set up"
            ),
            CompileError::CallTooDeep { module, function, .. } => {
                f.write_str(&CallTooDeep::message_of(function, module))
            }
            CompileError::NotWritten { file, reason } => {
                write!(f, "the object file {file} cannot be written: {reason}")
            }
        }
    }
}

impl CompileError {
    /// What to do about it, for the lines below the message
    pub fn notes(&self) -> Vec<String> {
        match self {
            CompileError::NeverEnds { .. } => vec![
                "a loop that every evaluation comes to is never left: its condition is always true, and no break statement that is reached leaves it"
                    .to_owned(),
            ],
            CompileError::AlwaysFatal { .. } => vec![
                "an analog function that it calls runs $fatal whatever the parameters are: the set-up of the model would end there"
                    .to_owned(),
            ],
            CompileError::ParamNeverEnds { .. } => vec![
                "a loop of an analog function that it calls is never left whatever the parameters are: the set-up of the model would not end"
                    .to_owned(),
            ],
            CompileError::NoInitialValue { .. } => vec![
                "with -s a variable that keeps its value gets its initial value from the set-up of the instance; assign it under @(initial_step) instead"
                    .to_owned(),
            ],
            CompileError::CallTooDeep { .. } => vec![CallTooDeep::NOTE.to_owned()],
            CompileError::NotWritten { .. } => Vec::new(),
        }
    }

    /// The place in the source that the error is about, with what to say there. Most of
    /// these errors are about a module as a whole and have none.
    pub fn place(&self) -> Option<(FileSpan, String)> {
        match self {
            CompileError::CallTooDeep { call, .. } => Some((call.call?, call.label())),
            _ => None,
        }
    }
}

/// What the compiler says about a module that it compiles
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CompileWarning {
    /// Every evaluation of the module runs `$fatal` (see [`CompiledModule::always_fatal`])
    AlwaysFatal { module: String },
}

impl std::fmt::Display for CompileWarning {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            CompileWarning::AlwaysFatal { module } => {
                write!(f, "every evaluation of module '{module}' runs $fatal")
            }
        }
    }
}

impl CompileWarning {
    /// What it means, for the lines below the message
    pub fn notes(&self) -> Vec<String> {
        match self {
            CompileWarning::AlwaysFatal { .. } => vec![
                "$fatal stands on every way through the analog block: an instance of the module ends the simulation with its text, at the set-up of the instance or in its first evaluation"
                    .to_owned(),
            ],
        }
    }
}

/// The warnings of the modules that were compiled, in the order of the modules
pub fn warnings(db: &CompilationDB, modules: &[CompiledModule<'_>]) -> Vec<CompileWarning> {
    modules
        .iter()
        .filter(|module| module.always_fatal)
        .map(|module| CompileWarning::AlwaysFatal {
            module: module.info.module.name(db).to_string(),
        })
        .collect()
}

/// Writes the object file of a module. A file that cannot be written is kept, with what
/// the system says, for the error of the compilation
fn emit_object(
    llmod: &ModuleLlvm,
    path: &Utf8Path,
    not_written: &Mutex<Vec<(Utf8PathBuf, String)>>,
) {
    if let Err(err) = llmod.emit_object(path.as_ref()) {
        not_written.lock().unwrap().push((path.to_owned(), err.to_string()));
    }
}

/// What a module of LLVM of its own is made for: the descriptors of the library, and
/// four functions of each module
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FunctionKind {
    Descriptor,
    Access,
    SetupModel,
    SetupInstance,
    Eval,
}

/// The level of the passes of LLVM and the level of its code generator
#[derive(Debug, Clone, Copy, PartialEq)]
struct Levels {
    passes: LLVMCodeGenOptLevel,
    code: LLVMCodeGenOptLevel,
}

/// The levels for the code of `kind` where the level of the compile (`-O`) is `level`.
/// Both are that level, but for the passes of the function that sets a model up: they
/// are those of the first level from the second level on.
///
/// That function tests for every parameter whether it was given, all at its start.
/// From the second level on LLVM joins these tests into one vector (the SLP
/// vectoriser), at a cost that grows with the square of the number of parameters. The
/// first level has no such pass.
fn levels_of(kind: FunctionKind, level: LLVMCodeGenOptLevel) -> Levels {
    use LLVMCodeGenOptLevel::{
        LLVMCodeGenLevelAggressive, LLVMCodeGenLevelDefault, LLVMCodeGenLevelLess,
        LLVMCodeGenLevelNone,
    };
    let passes = match kind {
        FunctionKind::SetupModel => match level {
            LLVMCodeGenLevelDefault | LLVMCodeGenLevelAggressive => LLVMCodeGenLevelLess,
            LLVMCodeGenLevelNone | LLVMCodeGenLevelLess => level,
        },
        FunctionKind::Descriptor
        | FunctionKind::Access
        | FunctionKind::SetupInstance
        | FunctionKind::Eval => level,
    };
    Levels { passes, code: level }
}

/// The longest chain of values ([`Function::value_depth`]) of a function whose code a
/// worker thread generates on its own stack, which has 2 megabytes. A function with a
/// longer chain gets a thread of its own, see [`spawn_job`].
///
/// What was measured (debug builds with LLVM 21 on two x86-64 machines): the
/// optimisation of LLVM filled the stack of a worker at 18,500 statements
/// `x = x + 1.0;` in a row, about 113 bytes a link, and at 14,103 links where each
/// statement converts to an integer and back, 149 to 159 bytes a link. The thread of a
/// longer chain has 512 bytes of stack for each link.
const WORKER_VALUE_DEPTH: usize = 4096;

/// The name of the thread that generates the code of a function with a long chain. The
/// system prints it where such a thread fills its stack.
const LONG_FUNCTION_THREAD: &str = "long-function";

/// The stack of that thread for a chain of `depth` links, in bytes: the 2 MiB of a
/// worker and 512 bytes for each link, more than three times what a link was measured
/// to take (see [`WORKER_VALUE_DEPTH`])
fn long_function_stack(depth: usize) -> usize {
    depth.saturating_mul(512).saturating_add(2 << 20)
}

/// Runs `job` on a new thread with a stack of `stack` bytes and waits for it. A panic
/// of the job goes on in this thread. Where the system makes no such thread (the
/// address space is limited, the stack has no room in it), the job runs in this thread.
fn on_new_thread(stack: usize, job: impl FnOnce() + Send) {
    // the thread that runs the job takes it: where no thread is made it is still here
    let job = Mutex::new(Some(job));
    let run = || {
        let job = job.lock().unwrap().take();
        if let Some(job) = job {
            job();
        }
    };
    let thread = std::thread::Builder::new().name(LONG_FUNCTION_THREAD.to_owned());
    std::thread::scope(|scope| match thread.stack_size(stack).spawn_scoped(scope, &run) {
        Ok(thread) => thread.join().unwrap_or_else(|panic| std::panic::resume_unwind(panic)),
        Err(_) => run(),
    })
}

/// Gives `job`, which generates the code of `func`, to a worker thread, as
/// `scope.spawn` does. Where the chain of values of `func` is longer than
/// [`WORKER_VALUE_DEPTH`], the worker that has the job runs it on a thread of its own
/// with a stack for that chain and waits for it. So as many threads generate code at a
/// time as there are workers, whatever the functions are, and nothing depends on the
/// stack of the thread that called [`compile`].
fn spawn_job<'scope>(
    scope: &rayon_core::Scope<'scope>,
    func: &'scope Function,
    job: impl FnOnce() + Send + 'scope,
) {
    scope.spawn(move |_| {
        let depth = func.value_depth();
        if depth > WORKER_VALUE_DEPTH {
            on_new_thread(long_function_stack(depth), job);
        } else {
            job();
        }
    });
}

pub fn compile<'a>(
    db: &'a CompilationDB,
    modules: &'a [ModuleInfo],
    dst: &'a Utf8Path,
    target: &'a Target,
    back: &'a LLVMBackend,
    emit: bool,
    opt_lvl: LLVMCodeGenOptLevel,
    dump_mir: bool,
    dump_unopt_mir: bool,
    dump_ir: bool,
    dump_unopt_ir: bool,
    compact: bool,
    dump_hs: bool,
) -> Result<(Vec<Utf8PathBuf>, Vec<CompiledModule<'a>>, Rodeo), CompileError> {
    initialize_llvm();
    let mut literals = Rodeo::new();
    let mut lim_table = TiSet::default();
    let mnames: Vec<_> = modules.iter().map(|m| m.module.name(db)).collect();
    let modules: Vec<_> = modules
        .iter()
        .map(|module| {
            let mir = CompiledModule::new(
                db,
                module,
                &mut literals,
                dump_unopt_mir,
                dump_mir,
                compact,
                dump_hs,
            )
            .map_err(|err| {
                let module = module.module.name(db).to_string();
                match err {
                    NotCompiled::NeverEnds => CompileError::NeverEnds { module },
                    NotCompiled::AlwaysFatal(param) => {
                        CompileError::AlwaysFatal { module, param: param.name(db) }
                    }
                    NotCompiled::ParamNeverEnds(param) => {
                        CompileError::ParamNeverEnds { module, param: param.name(db) }
                    }
                    NotCompiled::NoInitialValue(place) => {
                        let what = match place {
                            PlaceKind::HiddenStateInit(var) => format!("'{}'", var.name(db)),
                            _ => "the seed of a random number generator".to_owned(),
                        };
                        CompileError::NoInitialValue { module, what }
                    }
                    NotCompiled::CallTooDeep(call) => {
                        CompileError::CallTooDeep { module, function: call.function.name(db), call }
                    }
                }
            })?;
            for cb in mir.intern.callbacks.iter() {
                if let CallBackKind::BuiltinLimit { name, num_args } = *cb {
                    lim_table.ensure(OsdiLimFunction { name, num_args: num_args - 2 });
                }
            }
            Ok(mir)
        })
        .collect::<Result<_, CompileError>>()?;

    let name = dst.file_stem().expect("destination is a file").to_owned();

    let mut paths: Vec<Utf8PathBuf> = (0..modules.len() * 4)
        .map(|i| {
            let num = base_n::encode((i + 1) as u128, CASE_INSENSITIVE);
            let extension = format!("o{num}");
            dst.with_extension(extension)
        })
        .collect();

    let target_data = unsafe {
        let src = CString::new(target.data_layout.clone()).unwrap();
        &*llvm_sys::target::LLVMCreateTargetData(src.as_ptr())
    };

    let compiled_modules = modules;

    let osdi_modules: Vec<_> = compiled_modules
        .iter()
        .map(|module| {
            let unit = OsdiModule::new(db, module, &lim_table);
            unit.intern_names(&mut literals, db);
            unit
        })
        .collect();

    let db = db.snapshot();

    let main_file = dst.with_extension("o");

    let unoptirs =
        Arc::new(Mutex::new(HashMap::with_hasher(BuildHasherDefault::<FxHasher>::default())));
    let irs = Arc::new(Mutex::new(HashMap::with_hasher(BuildHasherDefault::<FxHasher>::default())));

    // Build natures, disciplines, and attributes vectors, intern strings in Rodeo
    let (natures_vec, disciplines_vec, attributes_vec) = nda_arrays(&*db, &mut literals);

    // the object files that cannot be written
    let not_written = Mutex::new(Vec::new());

    rayon_core::scope(|scope| {
        let db = db;
        let literals_ = &literals;
        let target_data_ = target_data;
        let paths = &paths;
        let not_written = &not_written;

        for (i, module) in osdi_modules.iter().enumerate() {
            let _db = db.snapshot();
            let unoptirs_clone = Arc::clone(&unoptirs);
            let irs_clone = Arc::clone(&irs);
            scope.spawn(move |_| {
                let access = format!("access_{}", &module.sym);
                let name1 = access.clone();
                let levels = levels_of(FunctionKind::Access, opt_lvl);
                let llmod = unsafe { back.new_module(&access, levels.code).unwrap() };
                let cx = new_codegen(back, &llmod, literals_);
                let tys = OsdiTys::new(&cx, NonNull::from(target_data_).as_ptr());
                let cguint = OsdiCompilationUnit::new(&_db, module, &cx, &tys, false);

                cguint.access_function();
                if dump_unopt_ir {
                    let mut unoptirs = unoptirs_clone.lock().unwrap();
                    unoptirs.insert((i, access), cx.to_str().to_string());
                }
                debug_assert!(llmod.verify_and_print());

                if emit {
                    let path = &paths[i * 4];
                    if symbols::needs_local_symbols(target) {
                        symbols::localize_symbols(&llmod);
                    }
                    llmod.optimize_at_most(levels.passes);
                    emit_object(&llmod, path, not_written);
                }

                if dump_ir {
                    let mut irs = irs_clone.lock().unwrap();
                    irs.insert((i, name1), llmod.to_str().to_string());
                }
            });

            let unoptirs_clone = Arc::clone(&unoptirs);
            let irs_clone = Arc::clone(&irs);
            let _db = db.snapshot();
            spawn_job(scope, module.model_param_setup, move || {
                let name = format!("setup_model_{}", &module.sym);
                let name1 = name.clone();
                let levels = levels_of(FunctionKind::SetupModel, opt_lvl);
                let llmod = unsafe { back.new_module(&name, levels.code).unwrap() };
                let cx = new_codegen(back, &llmod, literals_);
                let tys = OsdiTys::new(&cx, NonNull::from(target_data_).as_ptr());
                let cguint = OsdiCompilationUnit::new(&_db, module, &cx, &tys, false);

                cguint.setup_model();
                if dump_unopt_ir {
                    let mut unoptirs = unoptirs_clone.lock().unwrap();
                    unoptirs.insert((i, name), cx.to_str().to_string());
                }
                debug_assert!(llmod.verify_and_print());

                if emit {
                    let path = &paths[i * 4 + 1];
                    if symbols::needs_local_symbols(target) {
                        symbols::localize_symbols(&llmod);
                    }
                    llmod.optimize_at_most(levels.passes);
                    emit_object(&llmod, path, not_written);
                }

                if dump_ir {
                    let mut irs = irs_clone.lock().unwrap();
                    irs.insert((i, name1), llmod.to_str().to_string());
                }
            });

            let unoptirs_clone = Arc::clone(&unoptirs);
            let irs_clone = Arc::clone(&irs);
            let _db = db.snapshot();
            spawn_job(scope, &module.init.func, move || {
                let name = format!("setup_instance_{}", &module.sym);
                let name1 = name.clone();
                let levels = levels_of(FunctionKind::SetupInstance, opt_lvl);
                let llmod = unsafe { back.new_module(&name, levels.code).unwrap() };
                let cx = new_codegen(back, &llmod, literals_);
                let tys = OsdiTys::new(&cx, NonNull::from(target_data_).as_ptr());
                let mut cguint = OsdiCompilationUnit::new(&_db, module, &cx, &tys, false);

                cguint.setup_instance();
                if dump_unopt_ir {
                    let mut unoptirs = unoptirs_clone.lock().unwrap();
                    unoptirs.insert((i, name), cx.to_str().to_string());
                }
                //let _ir = llmod.to_str();
                //println!("llmod: {}", _ir);
                debug_assert!(llmod.verify_and_print());

                if emit {
                    let path = &paths[i * 4 + 2];
                    if symbols::needs_local_symbols(target) {
                        symbols::localize_symbols(&llmod);
                    }
                    llmod.optimize_at_most(levels.passes);
                    emit_object(&llmod, path, not_written);
                }

                if dump_ir {
                    let mut irs = irs_clone.lock().unwrap();
                    irs.insert((i, name1), llmod.to_str().to_string());
                }
            });

            let unoptirs_clone = Arc::clone(&unoptirs);
            let irs_clone = Arc::clone(&irs);
            let _db = db.snapshot();
            spawn_job(scope, module.eval, move || {
                let access = format!("eval_{}", &module.sym);
                let name1 = access.clone();
                let levels = levels_of(FunctionKind::Eval, opt_lvl);
                let llmod = unsafe { back.new_module(&access, levels.code).unwrap() };
                let cx = new_codegen(back, &llmod, literals_);
                let tys = OsdiTys::new(&cx, NonNull::from(target_data_).as_ptr());
                let cguint = OsdiCompilationUnit::new(&_db, module, &cx, &tys, true);

                cguint.eval();
                if dump_unopt_ir {
                    let mut unoptirs = unoptirs_clone.lock().unwrap();
                    unoptirs.insert((i, access), llmod.to_str().to_string());
                }
                debug_assert!(llmod.verify_and_print());

                if emit {
                    let path = &paths[i * 4 + 3];
                    if symbols::needs_local_symbols(target) {
                        symbols::localize_symbols(&llmod);
                    }
                    llmod.optimize_at_most(levels.passes);
                    emit_object(&llmod, path, not_written);
                }

                if dump_ir {
                    let mut irs = irs_clone.lock().unwrap();
                    irs.insert((i, name1), llmod.to_str().to_string());
                }
            });
        }

        let levels = levels_of(FunctionKind::Descriptor, opt_lvl);
        let llmod = unsafe { back.new_module(&name, levels.code).unwrap() };
        let cx = new_codegen(back, &llmod, &literals);
        let tys = OsdiTys::new(&cx, NonNull::from(target_data).as_ptr());

        let descriptors: Vec<_> = osdi_modules
            .iter()
            .map(|module| {
                let cguint = OsdiCompilationUnit::new(&db, module, &cx, &tys, false);
                let td_ptr = NonNull::from(target_data).as_ptr();
                let descriptor = cguint.descriptor(&td_ptr, &db);
                descriptor.to_ll_val(&cx, &tys)
            })
            .collect();

        cx.export_array("OSDI_DESCRIPTORS", tys.osdi_descriptor, &descriptors, true, false);
        cx.export_val(
            "OSDI_NUM_DESCRIPTORS",
            cx.ty_int(),
            cx.const_unsigned_int(descriptors.len() as u32),
            true,
        );
        cx.export_val(
            "OSDI_VERSION_MAJOR",
            cx.ty_int(),
            cx.const_unsigned_int(OSDI_VERSION.0),
            true,
        );
        cx.export_val(
            "OSDI_VERSION_MINOR",
            cx.ty_int(),
            cx.const_unsigned_int(OSDI_VERSION.1),
            true,
        );

        let descr_size: u32;
        unsafe {
            descr_size = LLVMABISizeOfType(
                NonNull::from(target_data).as_ptr(),
                NonNull::from(tys.osdi_descriptor).as_ptr(),
            ) as u32;
        }

        cx.export_val("OSDI_DESCRIPTOR_SIZE", cx.ty_int(), cx.const_unsigned_int(descr_size), true);

        // Build vector of llvm structures for natures
        let natures: Vec<_> = natures_vec.iter().map(|entry| entry.to_ll_val(&cx, &tys)).collect();
        // Export, but only if array has nonzero length
        if !natures.is_empty() {
            cx.export_array("OSDI_NATURES", tys.osdi_nature, &natures, true, false);
            cx.export_val(
                "OSDI_NATURES_LEN",
                cx.ty_int(),
                cx.const_unsigned_int(natures.len() as u32),
                true,
            );
        }

        // Build vector of llvm structures for disciplines
        let disciplines: Vec<_> =
            disciplines_vec.iter().map(|entry| entry.to_ll_val(&cx, &tys)).collect();
        // Export, but only if array has nonzero length
        if !disciplines.is_empty() {
            cx.export_array("OSDI_DISCIPLINES", tys.osdi_discipline, &disciplines, true, false);
            cx.export_val(
                "OSDI_DISCIPLINES_LEN",
                cx.ty_int(),
                cx.const_unsigned_int(disciplines.len() as u32),
                true,
            );
        }

        // Build vector of llvm structures for attributes
        let attributes: Vec<_> =
            attributes_vec.iter().map(|entry| entry.to_ll_val(&cx, &tys)).collect();
        // Export, but only if array has nonzero length
        if !attributes.is_empty() {
            let arr =
                cx.export_array("OSDI_ATTRIBUTES", tys.osdi_attribute, &attributes, true, false);
            // The LLVM type of OsdiAttribute can be less aligned than the C type
            let align = osdi_attribute_c_align(&cx, &tys, NonNull::from(target_data).as_ptr());
            unsafe { llvm_sys::core::LLVMSetAlignment(NonNull::from(arr).as_ptr(), align) };
            cx.export_val(
                "OSDI_ATTRIBUTES_LEN",
                cx.ty_int(),
                cx.const_unsigned_int(attributes.len() as u32),
                true,
            );
        }

        if !lim_table.is_empty() {
            let lim: Vec<_> = lim_table.iter().map(|entry| entry.to_ll_val(&cx, &tys)).collect();
            cx.export_array("OSDI_LIM_TABLE", tys.osdi_lim_function, &lim, false, false);
            cx.export_val(
                "OSDI_LIM_TABLE_LEN",
                cx.ty_int(),
                cx.const_unsigned_int(lim.len() as u32),
                true,
            );
        }

        let osdi_log =
            cx.get_declared_value("osdi_log").expect("symbol osdi_log missing from std lib");
        let val = cx.const_null_ptr();
        unsafe {
            llvm_sys::core::LLVMSetInitializer(
                NonNull::from(osdi_log).as_ptr(),
                NonNull::from(val).as_ptr(),
            );
            llvm_sys::core::LLVMSetLinkage(
                NonNull::from(osdi_log).as_ptr(),
                llvm_sys::LLVMLinkage::LLVMExternalLinkage,
            );
            llvm_sys::core::LLVMSetUnnamedAddress(
                NonNull::from(osdi_log).as_ptr(),
                llvm_sys::LLVMUnnamedAddr::LLVMNoUnnamedAddr,
            );
            llvm_sys::core::LLVMSetDLLStorageClass(
                NonNull::from(osdi_log).as_ptr(),
                llvm_sys::LLVMDLLStorageClass::LLVMDLLExportStorageClass,
            );
        }

        // The entries of the file tasks: null pointers that the simulator fills, as it
        // fills `osdi_log`. Only a library with a module that uses a file task has them.
        if osdi_modules.iter().any(|module| module.uses_file_tasks()) {
            for name in FILE_ENTRIES {
                cx.export_val(name, cx.ty_ptr(), cx.const_null_ptr(), false);
            }
        }
        // The entry of `$monitor` and `$fmonitor`, in the same way: only a library with a
        // module in which such a task can run in an evaluation has it.
        if osdi_modules.iter().any(|module| module.runs_monitor()) {
            cx.export_val(MONITOR_ENTRY, cx.ty_ptr(), cx.const_null_ptr(), false);
        }

        debug_assert!(llmod.verify_and_print());

        if emit {
            // println!("{}", llmod.to_str());
            if symbols::needs_local_symbols(target) {
                symbols::localize_symbols(&llmod);
            }
            llmod.optimize_at_most(levels.passes);
            // println!("{}", llmod.to_str());
            emit_object(&llmod, &main_file, not_written);
        }
    });

    // A dump has one order, whichever job ended first: module by module as the modules
    // stand in the compilation unit, and of each module `access`, `setup_model`,
    // `setup_instance` and `eval`. The name of the function ends the key, so that no two
    // entries of a table have the same one.
    let print_irs = |title: &str, irs: &Mutex<HashMap<(usize, String), String, _>>| {
        const ORDER: [&str; 4] = ["access_", "setup_model_", "setup_instance_", "eval_"];
        let irs = irs.lock().unwrap();
        let mut irs: Vec<_> = irs
            .iter()
            .map(|((i, fname), ir)| {
                let place = ORDER.iter().position(|start| fname.starts_with(start));
                ((*i, place, fname), ir)
            })
            .collect();
        irs.sort_unstable_by_key(|(key, _)| *key);
        for ((i, _, fname), ir) in irs {
            println!("{} for {} in {}", title, fname, mnames[i]);
            println!("{}", ir);
            println!();
        }
    };

    if dump_unopt_ir {
        print_irs("LLVM IR", &unoptirs);
    }

    if dump_ir {
        print_irs("Optimized LLVM IR", &irs);
    }

    paths.push(main_file);
    unsafe { LLVMDisposeTargetData(NonNull::from(target_data).as_ptr()) };

    // no library is made of a part of its object files: those that were written are removed
    let mut not_written = not_written.into_inner().unwrap();
    not_written.sort();
    if let Some((file, reason)) = not_written.into_iter().next() {
        for path in &paths {
            let _ = std::fs::remove_file(path);
        }
        return Err(CompileError::NotWritten { file: file.into_string(), reason });
    }

    Ok((paths, compiled_modules, literals))
}

impl OsdiModule<'_> {
    fn intern_names(&self, literals: &mut Rodeo, db: &CompilationDB) {
        literals.get_or_intern(&*self.info.module.name(db));
        if !self.intern.events.is_empty() {
            literals.get_or_intern(self.events_not_scheduled_msg(db));
        }
        if self.has_idt_offset() {
            literals.get_or_intern(self.accept_not_called_msg(db));
        }
        for kind in &self.intern.callbacks.raw {
            if let CallBackKind::TableLocate { written, .. } = kind {
                literals.get_or_intern(self.table_model_call(db, written));
            }
        }
        self.intern_node_strs(literals, db);
        literals.get_or_intern_static("Multiplier (Verilog-A $mfactor)");
        literals.get_or_intern_static("deg");
        literals.get_or_intern_static("m");
        literals.get_or_intern_static("");

        for (id, param) in self.info.params.iter() {
            for alias in &param.alias {
                literals.get_or_intern(&**alias);
            }

            // the descriptor names an array parameter, not its elements
            if let Some((array, _)) = param_ids::array_name_and_len(db, *id, &param.name) {
                literals.get_or_intern(array);
            }
            if param.is_local {
                literals.get_or_intern(self.local_param_out_of_bounds_msg(db, *id));
            }
            literals.get_or_intern(&*param.name);
            literals.get_or_intern(&param.unit);
            literals.get_or_intern(&param.description);
            literals.get_or_intern(&param.group);
        }

        for (var, opvar_info) in self.info.op_vars.iter() {
            literals.get_or_intern(&*var.name(db));
            literals.get_or_intern(&opvar_info.unit);
            literals.get_or_intern(&opvar_info.description);
        }

        for alias_list in self.info.sys_fun_alias.values() {
            for alias in alias_list {
                literals.get_or_intern(&**alias);
            }
        }

        for param in ParamSysFun::iter() {
            let is_live = |intern: &HirInterner, func| {
                intern.is_param_live(func, &ParamKind::ParamSysFun(param))
            };
            if is_live(self.intern, self.eval)
                || is_live(&self.init.intern, &self.init.func)
                || is_live(self.model_param_intern, self.model_param_setup)
            {
                literals.get_or_intern(format!("${param:?}"));
            }
        }
    }
}

#[derive(PartialEq, Eq, PartialOrd, Ord, Clone, Copy, Hash)]
pub struct OsdiLimId(u32);
impl_idx_from!(OsdiLimId(u32));
impl_debug_display! {match OsdiLimId{OsdiLimId(id) => "lim{id}";}}

fn ty_len(ty: &Type) -> Option<u32> {
    match ty {
        Type::Array { ty, len } => Some(len * ty_len(ty).unwrap_or(1)),
        Type::EmptyArray => Some(0),
        _ => None,
    }
}

fn lltype<'ll>(ty: &Type, cx: &CodegenCx<'_, 'll>) -> &'ll llvm_sys::LLVMType {
    let llty = match ty.base_type() {
        Type::Real => cx.ty_double(),
        Type::Integer => cx.ty_int(),
        Type::String => cx.ty_ptr(),
        Type::EmptyArray => cx.ty_array(cx.ty_int(), 0),
        Type::Bool => cx.ty_c_bool(),
        Type::Void => cx.ty_void(),
        Type::Err | Type::Array { .. } => unreachable!(),
    };

    if let Some(len) = ty_len(ty) {
        cx.ty_array(llty, len)
    } else {
        llty
    }
}

#[derive(PartialEq, Eq, PartialOrd, Ord, Clone, Copy, Hash)]
pub struct Offset(u32);
impl_idx_from!(Offset(u32));
impl_debug_display! {match Offset{Offset(id) => "lim{id}";}}

#[cfg(test)]
mod thread_tests {
    use std::panic::{catch_unwind, AssertUnwindSafe};
    use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};
    use std::sync::Mutex;
    use std::thread;
    use std::time::{Duration, Instant};

    use mir::builder::InstBuilder;
    use mir::cursor::{Cursor, FuncCursor};
    use mir::Function;

    use super::{
        long_function_stack, on_new_thread, spawn_job, LONG_FUNCTION_THREAD, WORKER_VALUE_DEPTH,
    };

    /// Runs each job as the code generation of the function beside it, in one scope,
    /// and waits for all of them. `workers` is the number of workers of a pool that is
    /// made for these jobs; `None`: the pool of the process.
    fn run<'a>(workers: Option<usize>, jobs: Vec<(&'a Function, Job<'a>)>) {
        let spawn_all = move |scope: &rayon_core::Scope<'a>| {
            for (func, job) in jobs {
                spawn_job(scope, func, job);
            }
        };
        match workers {
            Some(workers) => {
                let pool = rayon_core::ThreadPoolBuilder::new().num_threads(workers);
                pool.build().unwrap().scope(spawn_all)
            }
            None => rayon_core::scope(spawn_all),
        }
    }

    type Job<'a> = Box<dyn FnOnce() + Send + 'a>;

    /// A function whose longest chain of values has `links` links
    fn chain(links: usize) -> Function {
        let mut func = Function::new();
        let block = func.layout.append_new_block();
        let mut sum = func.dfg.make_param(0u32.into());
        let one = func.dfg.f64const(1.0);
        let mut cursor = FuncCursor::new(&mut func).at_bottom(block);
        for _ in 0..links {
            sum = cursor.ins().fadd(sum, one);
        }
        func
    }

    /// The job of a function with a chain of [`WORKER_VALUE_DEPTH`] links runs on a
    /// worker thread. That of a function with one link more runs on a thread of its
    /// own, which is no worker and not the thread that waits for the scope, and which
    /// has the name of such a thread.
    #[test]
    fn job_of_a_long_chain_runs_on_a_thread_of_its_own() {
        let (short, long) = (chain(WORKER_VALUE_DEPTH), chain(WORKER_VALUE_DEPTH + 1));
        let empty = Function::new();
        assert_eq!(short.value_depth(), WORKER_VALUE_DEPTH);
        let here = thread::current().id();
        let ran = Mutex::new(Vec::new());
        let note = |name: &'static str| -> Job<'_> {
            let ran = &ran;
            Box::new(move || {
                let thread = thread::current();
                let on_worker = rayon_core::current_thread_index().is_some();
                let named = thread.name() == Some(LONG_FUNCTION_THREAD);
                ran.lock().unwrap().push((name, on_worker, thread.id() == here, named));
            })
        };
        run(None, vec![(&short, note("short")), (&long, note("long")), (&empty, note("empty"))]);
        let mut ran = ran.into_inner().unwrap();
        ran.sort();
        // the name, on a worker, on this thread, with the name of a thread of its own
        let expected = [
            ("empty", true, false, false),
            ("long", false, false, true),
            ("short", true, false, false),
        ];
        assert_eq!(ran, expected);
    }

    /// The stack of that thread: the 2 MiB of a worker and 512 bytes for each link
    #[test]
    fn stack_of_a_long_function_grows_with_its_chain() {
        assert_eq!(long_function_stack(WORKER_VALUE_DEPTH + 1), (2 << 20) + 512 * 4097);
        assert_eq!(long_function_stack(1_000_000), 2 * 1024 * 1024 + 512_000_000);
        // a number that has no place in a `usize` is the largest one, not a small one
        assert_eq!(long_function_stack(usize::MAX / 512), usize::MAX);
        assert_eq!(long_function_stack(usize::MAX), usize::MAX);
    }

    /// With one worker one job runs at a time, whether its chain is long or not: the
    /// worker waits for the thread of a long function. Six jobs, three of them long,
    /// each stays 30 ms.
    #[test]
    fn one_worker_runs_one_job_at_a_time() {
        let (short, long) = (chain(1), chain(WORKER_VALUE_DEPTH + 1));
        let (running, most, done) = (AtomicUsize::new(0), AtomicUsize::new(0), AtomicUsize::new(0));
        let job = || -> Job<'_> {
            let (running, most, done) = (&running, &most, &done);
            Box::new(move || {
                most.fetch_max(running.fetch_add(1, SeqCst) + 1, SeqCst);
                thread::sleep(Duration::from_millis(30));
                running.fetch_sub(1, SeqCst);
                done.fetch_add(1, SeqCst);
            })
        };
        let funcs = [&short, &long, &long, &short, &long, &short];
        run(Some(1), funcs.into_iter().map(|func| (func, job())).collect());
        assert_eq!(done.load(SeqCst), 6);
        assert_eq!(most.load(SeqCst), 1, "the largest number of jobs that ran at a time");
    }

    /// With two workers two long jobs run at the same time: each one stays until the
    /// other one has started, for five seconds at most
    #[test]
    fn two_workers_run_two_long_jobs_at_a_time() {
        let long = chain(WORKER_VALUE_DEPTH + 1);
        let (started, met) = (AtomicUsize::new(0), AtomicUsize::new(0));
        let job = || -> Job<'_> {
            let (started, met) = (&started, &met);
            Box::new(move || {
                started.fetch_add(1, SeqCst);
                let limit = Instant::now() + Duration::from_secs(5);
                while started.load(SeqCst) < 2 && Instant::now() < limit {
                    thread::sleep(Duration::from_millis(1));
                }
                // the first job that started says whether the two ran at a time
                if started.load(SeqCst) == 2 {
                    met.fetch_add(1, SeqCst);
                }
            })
        };
        run(Some(2), vec![(&long, job()), (&long, job())]);
        assert_eq!(started.load(SeqCst), 2);
        assert_eq!(met.load(SeqCst), 2, "the jobs that saw the other one start");
    }

    /// Where the system makes the thread, the job runs once, on that thread. Where it
    /// does not (a stack of half the address space of the processor, for which no
    /// system has room), the job runs once, on the thread that asked.
    #[test]
    fn job_runs_once_with_and_without_a_thread() {
        let here = thread::current().id();
        let stack = long_function_stack(WORKER_VALUE_DEPTH + 1);
        for (stack, on_this_thread) in [(stack, false), (usize::MAX / 2 + 1, true)] {
            let ran = Mutex::new(Vec::new());
            on_new_thread(stack, || ran.lock().unwrap().push(thread::current().id() == here));
            assert_eq!(ran.into_inner().unwrap(), [on_this_thread], "a stack of {stack} bytes");
        }
    }

    /// A job that panics ends the scope with its panic, whether it runs on a thread of
    /// its own or on a worker, and the other jobs have all run by then
    #[test]
    fn panic_of_a_job_leaves_the_scope() {
        let (short, long) = (chain(1), chain(WORKER_VALUE_DEPTH + 1));
        for (panics, workers) in [(&long, None), (&short, None), (&long, Some(1))] {
            let done = AtomicUsize::new(0);
            let count = || -> Job<'_> {
                let done = &done;
                Box::new(move || {
                    done.fetch_add(1, SeqCst);
                })
            };
            let mut jobs: Vec<(&Function, Job<'_>)> = Vec::new();
            for func in [&short, &long, &short, &short] {
                jobs.push((func, count()));
            }
            jobs.push((panics, Box::new(|| panic!("the job that panics"))));
            for func in [&short, &long, &short, &short] {
                jobs.push((func, count()));
            }
            let panic = catch_unwind(AssertUnwindSafe(|| run(workers, jobs))).unwrap_err();
            assert_eq!(panic.downcast_ref::<&str>(), Some(&"the job that panics"));
            assert_eq!(done.load(SeqCst), 8);
        }
    }
}

#[cfg(test)]
mod level_tests {
    use super::LLVMCodeGenOptLevel::{
        LLVMCodeGenLevelAggressive as O3, LLVMCodeGenLevelDefault as O2,
        LLVMCodeGenLevelLess as O1, LLVMCodeGenLevelNone as O0,
    };
    use super::{levels_of, FunctionKind, Levels};

    /// Every kind of function at every level of `-O`: the level of its passes and the
    /// level of its code generator. Both are the level of `-O`, but for the passes of
    /// the function that sets a model up, which are those of the first level from the
    /// second level on.
    #[test]
    fn levels_of_every_kind_at_every_level() {
        use FunctionKind::{Access, Descriptor, Eval, SetupInstance, SetupModel};
        // for `-O 0` to `-O 3`: the level of the passes and that of the code generator
        let expected = [
            (Descriptor, [(O0, O0), (O1, O1), (O2, O2), (O3, O3)]),
            (Access, [(O0, O0), (O1, O1), (O2, O2), (O3, O3)]),
            (SetupModel, [(O0, O0), (O1, O1), (O1, O2), (O1, O3)]),
            (SetupInstance, [(O0, O0), (O1, O1), (O2, O2), (O3, O3)]),
            (Eval, [(O0, O0), (O1, O1), (O2, O2), (O3, O3)]),
        ];
        for (kind, at_level) in expected {
            for (level, (passes, code)) in [O0, O1, O2, O3].into_iter().zip(at_level) {
                assert_eq!(
                    levels_of(kind, level),
                    Levels { passes, code },
                    "{kind:?} at {level:?}"
                );
            }
        }
    }
}
