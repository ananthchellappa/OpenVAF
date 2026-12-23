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
use hir_lower::{CallBackKind, HirInterner, ParamKind, PlaceKind};
use lasso::Rodeo;
use llvm_sys::target::{LLVMABISizeOfType, LLVMDisposeTargetData};
use llvm_sys::target_machine::LLVMCodeGenOptLevel;
use mir_llvm::{CodegenCx, LLVMBackend, ModuleLlvm};
use ndatable::nda_arrays;
use salsa::ParallelDatabase;
use sim_back::{CompiledModule, ModuleInfo, NotCompiled};
use stdx::{impl_debug_display, impl_idx_from};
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
            CompileError::NotWritten { .. } => Vec::new(),
        }
    }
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
                let llmod = unsafe { back.new_module(&access, opt_lvl).unwrap() };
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
                    llmod.optimize();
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
            scope.spawn(move |_| {
                let name = format!("setup_model_{}", &module.sym);
                let name1 = name.clone();
                let llmod = unsafe { back.new_module(&name, opt_lvl).unwrap() };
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
                    llmod.optimize();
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
            scope.spawn(move |_| {
                let name = format!("setup_instance_{}", &module.sym);
                let name1 = name.clone();
                let llmod = unsafe { back.new_module(&name, opt_lvl).unwrap() };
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
                    llmod.optimize();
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
            scope.spawn(move |_| {
                let access = format!("eval_{}", &module.sym);
                let name1 = access.clone();
                let llmod = unsafe { back.new_module(&access, opt_lvl).unwrap() };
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
                    llmod.optimize();
                    emit_object(&llmod, path, not_written);
                }

                if dump_ir {
                    let mut irs = irs_clone.lock().unwrap();
                    irs.insert((i, name1), llmod.to_str().to_string());
                }
            });
        }

        let llmod = unsafe { back.new_module(&name, opt_lvl).unwrap() };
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
            llmod.optimize();
            // println!("{}", llmod.to_str());
            emit_object(&llmod, &main_file, not_written);
        }
    });

    if dump_unopt_ir {
        let unoptirs_clone = Arc::clone(&unoptirs);
        let unoptirs = unoptirs_clone.lock().unwrap();
        for ((i, fname), v) in unoptirs.iter() {
            println!("LLVM IR for {} in {}", fname, mnames[*i]);
            println!("{}", v);
            println!();
        }
    }

    if dump_ir {
        let irs_clone = Arc::clone(&irs);
        let irs = irs_clone.lock().unwrap();
        for ((i, fname), v) in irs.iter() {
            println!("Optimized LLVM IR for {} in {}", fname, mnames[*i]);
            println!("{}", v);
            println!();
        }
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
