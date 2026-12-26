use std::iter;
use std::ptr::NonNull;

use hir::{CompilationDB, TableLayout, Type};
use hir_lower::fmt::{DisplayKind, FmtArg, FmtArgKind};
use hir_lower::{CallBackKind, HiddenStateKey, HirInterner, RetFlag, TABLE_STORE_VALS};
use lasso::Rodeo;
use llvm_sys::core::{
    LLVMAddIncoming, LLVMAppendBasicBlockInContext, LLVMBuildAdd, LLVMBuildAnd,
    LLVMBuildArrayAlloca, LLVMBuildArrayMalloc, LLVMBuildBitCast, LLVMBuildBr, LLVMBuildCall2,
    LLVMBuildCondBr, LLVMBuildFCmp, LLVMBuildFMul, LLVMBuildFree, LLVMBuildICmp,
    LLVMBuildInBoundsGEP2, LLVMBuildIntCast2, LLVMBuildLoad2, LLVMBuildMemCpy, LLVMBuildPhi,
    LLVMBuildSelect, LLVMBuildStore, LLVMBuildZExt, LLVMConstInt, LLVMGetEntryBasicBlock,
    LLVMGetFirstFunction, LLVMGetFirstInstruction, LLVMGetInsertBlock, LLVMGetNextFunction,
    LLVMGetParam, LLVMInt64TypeInContext, LLVMIsDeclaration, LLVMPositionBuilderAtEnd,
    LLVMPositionBuilderBefore, LLVMSetAlignment, LLVMSetLinkage, LLVMSetUnnamedAddress,
};
use llvm_sys::{LLVMIntPredicate, LLVMLinkage, LLVMRealPredicate, LLVMUnnamedAddr, LLVMValue};
use mir::{FuncRef, Function, InstructionData};
use mir_llvm::{BuiltCallbackFun, CallbackFun, CodegenCx, LLVMBackend, ModuleLlvm, UNNAMED};
use sim_back::dae::{DaeSystem, MatrixEntryId};
use sim_back::init::Initialization;
use sim_back::node_collapse::NodeCollapse;
use sim_back::{CompiledModule, JacobianConstness, ModuleInfo};
use typed_index_collections::TiVec;
use typed_indexmap::TiSet;

use crate::inst_data::OsdiInstanceData;
use crate::metadata::osdi_0_5::{
    stdlib_bitcode, OsdiTys, LOG_FMT_ERR, LOG_LVL_DEBUG, LOG_LVL_DISPLAY, LOG_LVL_ERR,
    LOG_LVL_FATAL, LOG_LVL_INFO, LOG_LVL_WARN,
};
use crate::metadata::OsdiLimFunction;
use crate::model_data::OsdiModelData;
use crate::param_ids::OsdiParamIds;
use crate::{lltype, OsdiLimId};

fn function_iter(
    module: &llvm_sys::LLVMModule,
) -> impl Iterator<Item = *mut llvm_sys::LLVMValue> + '_ {
    let fun = unsafe { LLVMGetFirstFunction(NonNull::from(module).as_ptr()) };
    iter::successors(Some(fun), |&fun| {
        let next_fun = unsafe { LLVMGetNextFunction(fun) };
        if next_fun.is_null() {
            None
        } else {
            Some(next_fun)
        }
    })
}

pub fn new_codegen<'a, 'll>(
    back: &'a LLVMBackend,
    llmod: &'ll ModuleLlvm,
    literals: &'a Rodeo,
) -> CodegenCx<'a, 'll> {
    let cx = unsafe { back.new_ctx(literals, llmod) };
    cx.include_bitcode(stdlib_bitcode(back.target()));

    for fun in function_iter(llmod.llmod()) {
        unsafe {
            // LLVMPurgeAttrs(fun);
            if LLVMIsDeclaration(fun) != 0 as i32 {
                continue;
            }

            LLVMSetLinkage(fun, LLVMLinkage::LLVMInternalLinkage);
            LLVMSetUnnamedAddress(fun, LLVMUnnamedAddr::LLVMGlobalUnnamedAddr);
        }
    }

    let exp_table = cx.get_declared_value("EXP").expect("constant EXP missing from stdlib");
    let char_table =
        cx.get_declared_value("FMT_CHARS").expect("constant FMT_CHARS missing from stdlib");

    unsafe {
        LLVMSetLinkage(NonNull::from(exp_table).as_ptr(), LLVMLinkage::LLVMInternalLinkage);
        LLVMSetLinkage(NonNull::from(char_table).as_ptr(), LLVMLinkage::LLVMInternalLinkage);
    }

    cx
}

pub struct OsdiCompilationUnit<'a, 'b, 'll> {
    pub db: &'a CompilationDB,
    pub inst_data: OsdiInstanceData<'ll>,
    pub model_data: OsdiModelData<'ll>,
    pub tys: &'a OsdiTys<'ll>,
    pub cx: &'a CodegenCx<'b, 'll>,
    pub module: &'a OsdiModule<'b>,
    pub lim_dispatch_table: Option<&'ll llvm_sys::LLVMValue>,
    /// Which parameters of the module make up a parameter of the descriptor: an array
    /// parameter is one there
    pub param_ids: OsdiParamIds,
}

impl<'a, 'b, 'll> OsdiCompilationUnit<'a, 'b, 'll> {
    pub fn new(
        db: &'a CompilationDB,
        module: &'a OsdiModule<'b>,
        cx: &'a CodegenCx<'b, 'll>,
        tys: &'a OsdiTys<'ll>,
        eval: bool,
    ) -> OsdiCompilationUnit<'a, 'b, 'll> {
        let inst_data = OsdiInstanceData::new(db, module, cx);
        let model_data = OsdiModelData::new(db, module, cx, &inst_data);
        let lim_dispatch_table =
            if eval && !module.lim_table.is_empty() && !module.intern.lim_state.is_empty() {
                let ty = cx.ty_array(tys.osdi_lim_function, module.lim_table.len() as u32);
                let ptr = cx
                    .define_global("OSDI_LIM_TABLE", ty)
                    .unwrap_or_else(|| unreachable!("symbol OSDI_LIM_TABLE already defined"));
                unsafe {
                    llvm_sys::core::LLVMSetLinkage(
                        NonNull::from(ptr).as_ptr(),
                        llvm_sys::LLVMLinkage::LLVMExternalLinkage,
                    );
                    llvm_sys::core::LLVMSetUnnamedAddress(
                        NonNull::from(ptr).as_ptr(),
                        llvm_sys::LLVMUnnamedAddr::LLVMNoUnnamedAddr,
                    );
                    llvm_sys::core::LLVMSetDLLStorageClass(
                        NonNull::from(ptr).as_ptr(),
                        llvm_sys::LLVMDLLStorageClass::LLVMDLLExportStorageClass,
                    );
                }
                Some(ptr)
            } else {
                None
            };
        let param_ids = OsdiParamIds::new(db, &module.info, &inst_data, &model_data);
        OsdiCompilationUnit {
            db,
            inst_data,
            model_data,
            tys,
            cx,
            module,
            lim_dispatch_table,
            param_ids,
        }
    }

    pub fn lim_dispatch_table(&self) -> &'ll llvm_sys::LLVMValue {
        self.lim_dispatch_table.unwrap()
    }
}

pub struct OsdiModule<'a> {
    pub info: &'a ModuleInfo,
    pub dae_system: &'a DaeSystem,
    /// Constness of the entries in `dae_system.jacobian`
    pub jacobian_constness: &'a TiVec<MatrixEntryId, JacobianConstness>,
    pub eval: &'a Function,
    pub intern: &'a HirInterner,
    pub init: &'a Initialization,
    pub model_param_setup: &'a Function,
    pub model_param_intern: &'a HirInterner,
    pub lim_table: &'a TiSet<OsdiLimId, OsdiLimFunction>,
    pub node_collapse: &'a NodeCollapse,
    /// Values carried from one evaluation to the next
    pub hidden_state: &'a [HiddenStateKey],
    /// Compiled as a compact model (without full Verilog-A semantics, `-s`)
    pub compact: bool,
    pub sym: String,
}

impl<'a> OsdiModule<'a> {
    pub fn new(
        db: &'a CompilationDB,
        module: &'a CompiledModule,
        lim_table: &'a TiSet<OsdiLimId, OsdiLimFunction>,
    ) -> Self {
        let sym = base_n::encode(module.info.module.uuid(db) as u128, base_n::CASE_INSENSITIVE);
        let CompiledModule {
            info,
            dae_system,
            jacobian_constness,
            eval,
            intern,
            init,
            model_param_setup,
            model_param_intern,
            node_collapse,
            hidden_state,
            compact,
            ..
        } = module;
        OsdiModule {
            sym,
            lim_table,
            info,
            dae_system,
            jacobian_constness,
            eval,
            intern,
            init,
            model_param_setup,
            model_param_intern,
            node_collapse,
            hidden_state,
            compact: *compact,
        }
    }

    /// What a module with monitored events reports if it is evaluated by a simulator
    /// that does not schedule them (see `events_not_scheduled` in stdlib.c)
    pub fn events_not_scheduled_msg(&self, db: &CompilationDB) -> String {
        format!(
            "module '{}': this simulator does not schedule monitored events (cross, above, \
             timer, absdelta, named events); the statements they guard never run\n",
            self.info.module.name(db)
        )
    }

    /// How a message of the module names the call of `$table_model` that is written at
    /// `written`, `file:line` (see `table_locate` in stdlib.c)
    pub fn table_model_call(&self, db: &CompilationDB, written: &str) -> String {
        format!("module '{}', {written}", self.info.module.name(db))
    }

    /// What a module reports if the local parameter `param` (`ParamInfo::is_local`) has a
    /// value outside of its range of values (see `local_param_out_of_bounds` in stdlib.c):
    /// with its name, that of the array for an element of one
    pub fn local_param_out_of_bounds_msg(
        &self,
        db: &CompilationDB,
        param: hir::Parameter,
    ) -> String {
        let name = &self.info.params[&param].name;
        let name = crate::param_ids::array_name_and_len(db, param, name)
            .map_or_else(|| name.to_string(), |(name, _)| name);
        format!("local parameter {name} is out of bounds\n")
    }

    /// Whether a function of the module calls an entry of the file tasks
    /// ([`FILE_ENTRIES`]): the library has the three pointers then
    pub fn uses_file_tasks(&self) -> bool {
        [self.intern, &self.init.intern, self.model_param_intern].iter().any(|intern| {
            intern.callbacks.iter().any(|kind| {
                matches!(
                    kind,
                    CallBackKind::FileOpen { .. }
                        | CallBackKind::FileClose
                        | CallBackKind::FileWrite { .. }
                )
            })
        })
    }

    /// Whether a `$monitor` or `$fmonitor` can run in an evaluation: the library has the
    /// pointer [`MONITOR_ENTRY`] then, and such a task calls what it points to. A monitor
    /// that the set-up of the instance runs (its arguments are known there) is none: it
    /// gives its text through `osdi_log`, as `$strobe` does.
    pub fn runs_monitor(&self) -> bool {
        let func = self.eval;
        func.layout.blocks().any(|bb| {
            func.layout.block_insts(bb).any(|inst| match func.dfg.insts[inst] {
                InstructionData::Call { func_ref, .. } => {
                    self.intern.callbacks[func_ref].monitor_site().is_some()
                }
                _ => false,
            })
        })
    }

    /// The module keeps the offset of an `idt(expr, ic, assert)` call site, which is
    /// hidden state in a compact model too
    pub fn has_idt_offset(&self) -> bool {
        self.hidden_state.iter().any(|key| matches!(key, HiddenStateKey::IdtOffset(_)))
    }

    /// What a module with an idt() that has a reset reports if it is evaluated by a
    /// simulator that does not call `accept()` (see `accept_not_called` in stdlib.c)
    pub fn accept_not_called_msg(&self, db: &CompilationDB) -> String {
        format!(
            "module '{}': this simulator does not call accept(), so the module keeps \
             nothing from one time point to the next; idt(expr, ic, assert) goes on \
             from the value it had before the reset when a reset ends\n",
            self.info.module.name(db)
        )
    }
}

/// The callbacks of `$table_model` (Verilog-AMS 2023, 9.21) for a function that has the
/// instance: stdlib functions with what the instance keeps for the call as their first
/// argument.
///
/// The values of the arrays are written while the samples are not captured
/// (`table_store`), in the set-up of an instance and in an evaluation alike. The set-up
/// says when they are not ([`OsdiInstanceData::tables_of_the_setup`]).
#[allow(clippy::too_many_arguments)]
pub fn table_callbacks<'ll>(
    module: &OsdiModule<'_>,
    db: &CompilationDB,
    intern: &HirInterner,
    builder: &mut mir_llvm::Builder<'_, '_, 'll>,
    inst_data: &OsdiInstanceData<'ll>,
    instance: &'ll llvm_sys::LLVMValue,
    ret_flags: &'ll llvm_sys::LLVMValue,
    handle: &'ll llvm_sys::LLVMValue,
) {
    let cx = builder.cx;
    let (ptr, int, real) = (cx.ty_ptr(), cx.ty_int(), cx.ty_double());
    let mut tables: std::collections::HashMap<u32, &'ll llvm_sys::LLVMValue> =
        std::collections::HashMap::new();
    for (func, kind) in intern.callbacks.iter_enumerated() {
        let site = match *kind {
            CallBackKind::TableStore { site, .. }
            | CallBackKind::TableInput { site, .. }
            | CallBackKind::TableLocate { site, .. }
            | CallBackKind::TableCoeff { site, .. } => site,
            _ => continue,
        };
        let table = *tables
            .entry(site)
            .or_insert_with(|| inst_data.table_ptr(builder.llbuilder, instance, site));
        let uint = |val: u32| cx.const_unsigned_int(val);
        let (name, params, state) = match kind {
            CallBackKind::TableStore { at, count, .. } => {
                let name = "table_store";
                let mut params = vec![ptr, int, int, real];
                params.resize(4 + TABLE_STORE_VALS, real);
                (name, params, vec![table, uint(*at), uint(*count)])
            }
            CallBackKind::TableInput { at, .. } => {
                ("table_input", vec![ptr, int, real, real], vec![table, uint(*at)])
            }
            CallBackKind::TableLocate { dims, points, file, written, noise, .. } => {
                let layout =
                    TableLayout::new(dims, *points).expect("the limits of a table are checked");
                let ctrl: Vec<_> = dims.iter().map(|dim| uint(dim.encode())).collect();
                let ctrl = cx.const_arr_ptr(int, &ctrl);
                let call = cx.const_str_uninterned(&module.table_model_call(db, written));
                let ndim = uint(dims.len() as u32);
                match (noise, file) {
                    // the pairs of a noise table: the token follows, and the name of a file
                    (Some(log), None) => {
                        let log = uint(u32::from(*log));
                        let state = vec![
                            table,
                            uint(layout.size),
                            uint(*points),
                            log,
                            handle,
                            ret_flags,
                            call,
                        ];
                        let params = vec![ptr, int, int, int, ptr, ptr, ptr, real];
                        ("table_noise_locate", params, state)
                    }
                    (Some(log), Some(_)) => {
                        let log = uint(u32::from(*log));
                        let state = vec![table, uint(layout.size), log, handle, ret_flags, call];
                        let params = vec![ptr, int, int, ptr, ptr, ptr, real, ptr];
                        ("table_noise_locate_file", params, state)
                    }
                    (None, None) => {
                        let state = vec![
                            table,
                            uint(layout.size),
                            uint(*points),
                            ndim,
                            ctrl,
                            handle,
                            ret_flags,
                            call,
                        ];
                        let params = vec![ptr, int, int, int, ptr, ptr, ptr, ptr, real];
                        ("table_locate", params, state)
                    }
                    // the token and the name of the file follow
                    (None, Some(columns)) => {
                        let columns: Vec<_> = columns.iter().map(|&column| uint(column)).collect();
                        let columns = cx.const_arr_ptr(int, &columns);
                        let state = vec![
                            table,
                            uint(layout.size),
                            ndim,
                            ctrl,
                            columns,
                            handle,
                            ret_flags,
                            call,
                        ];
                        let params = vec![ptr, int, int, ptr, ptr, ptr, ptr, ptr, real, ptr];
                        ("table_locate_file", params, state)
                    }
                }
            }
            CallBackKind::TableCoeff { at, .. } => {
                ("table_coeff", vec![ptr, int, real], vec![table, uint(*at)])
            }
            _ => unreachable!("a callback of $table_model"),
        };
        let fun = cx
            .get_func_by_name(name)
            .unwrap_or_else(|| panic!("stdlib function {name} is missing"));
        let fun_ty = cx.ty_func(&params, real);
        builder.callbacks[func] = Some(CallbackFun::Prebuilt(BuiltCallbackFun {
            fun_ty,
            fun,
            state: state.into_boxed_slice(),
            num_state: 0,
        }));
    }
}

/// `module` is the name of the module, which `%m` prints where the simulator passes no
/// name of the instance (see [`print_callback`]). `monitor` is whether a `$monitor` or
/// `$fmonitor` of the function calls the entry of the simulator: in the evaluation of a
/// module with such a task ([`OsdiModule::runs_monitor`]).
pub fn general_callbacks<'ll>(
    intern: &HirInterner,
    builder: &mut mir_llvm::Builder<'_, '_, 'll>,
    ret_flags: &'ll llvm_sys::LLVMValue,
    handle: &'ll llvm_sys::LLVMValue,
    simparam: &'ll llvm_sys::LLVMValue,
    module: &str,
    monitor: bool,
) -> TiVec<FuncRef, Option<CallbackFun<'ll>>> {
    let ptr_ty = builder.cx.ty_ptr();
    intern
        .callbacks
        .raw
        .iter()
        .map(|call| {
            let cb = match call {
                CallBackKind::SimParam { .. } => {
                    let fun = builder
                        .cx
                        .get_func_by_name("simparam")
                        .expect("stdlib function simparam is missing");
                    let fun_ty = builder.cx.ty_func(
                        &[ptr_ty, ptr_ty, ptr_ty, builder.cx.ty_ptr()],
                        builder.cx.ty_double(),
                    );
                    CallbackFun::Prebuilt(BuiltCallbackFun {
                        fun_ty,
                        fun,
                        state: vec![simparam, handle, ret_flags].into_boxed_slice(),
                        num_state: 0,
                    })
                }
                CallBackKind::SimParamOpt { .. } => {
                    let fun = builder
                        .cx
                        .get_func_by_name("simparam_opt")
                        .expect("stdlib function simparam_opt is missing");
                    let fun_ty = builder.cx.ty_func(
                        &[ptr_ty, builder.cx.ty_ptr(), builder.cx.ty_double()],
                        builder.cx.ty_double(),
                    );
                    CallbackFun::Prebuilt(BuiltCallbackFun {
                        fun_ty,
                        fun,
                        state: vec![simparam].into_boxed_slice(),
                        num_state: 0,
                    })
                }
                CallBackKind::SimParamStr { .. } => {
                    let fun = builder
                        .cx
                        .get_func_by_name("simparam_str")
                        .expect("stdlib function simparam_str is missing");
                    let fun_ty = builder.cx.ty_func(
                        &[ptr_ty, ptr_ty, ptr_ty, builder.cx.ty_ptr()],
                        builder.cx.ty_ptr(),
                    );
                    CallbackFun::Prebuilt(BuiltCallbackFun {
                        fun_ty,
                        fun,
                        state: vec![simparam, handle, ret_flags].into_boxed_slice(),
                        num_state: 0,
                    })
                }
                // If these derivative were non zero they would have been removed
                CallBackKind::Derivative(_) | CallBackKind::NodeDerivative(_) => {
                    let zero = builder.cx.const_real(0.0);
                    CallbackFun::Prebuilt(
                        builder.cx.const_callback(&[builder.cx.ty_double()], zero),
                    )
                }
                CallBackKind::ParamInfo(_, _)
                | CallBackKind::CollapseHint(_, _)
                | CallBackKind::BuiltinLimit { .. }
                | CallBackKind::StoreLimit(_)
                | CallBackKind::Discontinuity { .. }
                | CallBackKind::Analysis
                | CallBackKind::NoiseTable(_)
                | CallBackKind::WhiteNoise { .. }
                | CallBackKind::FlickerNoise { .. }
                | CallBackKind::TimeDerivative
                // see `table_callbacks`
                | CallBackKind::TableStore { .. }
                | CallBackKind::TableInput { .. }
                | CallBackKind::TableLocate { .. }
                | CallBackKind::TableCoeff { .. } => return None,

                CallBackKind::RandomNext { gen, .. } | CallBackKind::RandomValue { gen, .. } => {
                    // the state is an integer, the arguments and the value are real or
                    // integer (RandomGen::is_real), next returns the state
                    let sig = call.signature();
                    let name = sig.name;
                    let fun = builder
                        .cx
                        .get_func_by_name(&name)
                        .unwrap_or_else(|| panic!("stdlib function {name} is missing"));
                    let ty_int = builder.cx.ty_int();
                    let ty_val = if gen.is_real() { builder.cx.ty_double() } else { ty_int };
                    let mut params = vec![ty_val; sig.params as usize];
                    params[0] = ty_int;
                    let ret = match call {
                        CallBackKind::RandomValue { .. } => ty_val,
                        _ => ty_int,
                    };
                    let fun_ty = builder.cx.ty_func(&params, ret);
                    CallbackFun::Prebuilt(BuiltCallbackFun {
                        fun_ty,
                        fun,
                        state: Box::new([]),
                        num_state: 0,
                    })
                }
                // The display tasks, and the file tasks that write: the function of the
                // latter calls the entry of the simulator with the handle of the function
                // that is built, if the simulator has the entry. A text with `%m` also
                // takes the simulation parameters of that function, for the name.
                CallBackKind::Print { kind, arg_tys }
                | CallBackKind::FileWrite { kind, arg_tys } => {
                    let file = matches!(call, CallBackKind::FileWrite { .. });
                    let site = call.monitor_site().filter(|_| monitor);
                    let (fun, fun_ty) =
                        print_callback(builder.cx, *kind, arg_tys, file, module, site);
                    let state = if has_instance_name(arg_tys) {
                        vec![handle, simparam]
                    } else {
                        vec![handle]
                    };
                    CallbackFun::Prebuilt(BuiltCallbackFun {
                        fun_ty,
                        fun,
                        state: state.into_boxed_slice(),
                        num_state: 0,
                    })
                }
                // The text of `$swrite` and `$sformat` is a value: the function returns
                // it and tells the simulator nothing, so it takes no handle. A text with
                // `%m` takes the simulation parameters, as a display task does.
                CallBackKind::StrFormat { arg_tys } => {
                    let (fun, fun_ty) = text_callback(builder.cx, arg_tys, module);
                    let state = if has_instance_name(arg_tys) { vec![simparam] } else { vec![] };
                    CallbackFun::Prebuilt(BuiltCallbackFun {
                        fun_ty,
                        fun,
                        state: state.into_boxed_slice(),
                        num_state: 0,
                    })
                }
                // `$sscanf`: functions of stdlib.c, which take the string, the format
                // and, but for the count, the number of the conversion
                CallBackKind::ScanCount
                | CallBackKind::ScanInt
                | CallBackKind::ScanReal
                | CallBackKind::ScanStr => {
                    let name = call.signature().name;
                    let fun = builder
                        .cx
                        .get_func_by_name(&name)
                        .unwrap_or_else(|| panic!("stdlib function {name} is missing"));
                    let ty_int = builder.cx.ty_int();
                    let (params, ret) = match call {
                        CallBackKind::ScanCount => (vec![ptr_ty, ptr_ty], ty_int),
                        CallBackKind::ScanInt => (vec![ptr_ty, ptr_ty, ty_int], ty_int),
                        CallBackKind::ScanReal => {
                            (vec![ptr_ty, ptr_ty, ty_int], builder.cx.ty_double())
                        }
                        _ => (vec![ptr_ty, ptr_ty, ty_int], ptr_ty),
                    };
                    let fun_ty = builder.cx.ty_func(&params, ret);
                    CallbackFun::Prebuilt(BuiltCallbackFun {
                        fun_ty,
                        fun,
                        state: Box::new([]),
                        num_state: 0,
                    })
                }
                CallBackKind::FileOpen { .. } | CallBackKind::FileClose => {
                    let typed = match call {
                        CallBackKind::FileOpen { typed } => Some(*typed),
                        _ => None,
                    };
                    let (fun, fun_ty) = file_callback(builder.cx, typed);
                    CallbackFun::Prebuilt(BuiltCallbackFun {
                        fun_ty,
                        fun,
                        state: Box::new([handle]),
                        num_state: 0,
                    })
                }
                CallBackKind::SetRetFlag(flag) => {
                    let fun = if *flag == RetFlag::Abort {
                        // Fatal
                        builder
                            .cx
                            .get_func_by_name("set_ret_flag_fatal")
                            .expect("stdlib function set_ret_flag_fatal is missing")
                    } else if *flag == RetFlag::Finish {
                        // Finish
                        builder
                            .cx
                            .get_func_by_name("set_ret_flag_finish")
                            .expect("stdlib function set_ret_flag_finish is missing")
                    } else if *flag == RetFlag::Stop {
                        // Stop
                        builder
                            .cx
                            .get_func_by_name("set_ret_flag_stop")
                            .expect("stdlib function set_ret_flag_stop is missing")
                    } else {
                        panic!("Unsupported RetFlag encountered.");
                    };
                    let fun_ty = builder.cx.ty_func(&[ptr_ty], builder.cx.ty_void());
                    CallbackFun::Prebuilt(BuiltCallbackFun {
                        fun_ty,
                        fun,
                        state: Box::new([ret_flags]),
                        num_state: 0,
                    })
                }
            };
            Some(cb)
        })
        .collect()
}
/* This was very useful for debugging
fn print_module_ir(cx: &CodegenCx, message: &str) {
    unsafe {
        let ir_ptr = llvm_sys::core::LLVMPrintModuleToString(NonNull::from(cx.llmod).as_ptr());
        if !ir_ptr.is_null() {
            let ir = std::ffi::CStr::from_ptr(ir_ptr).to_string_lossy().into_owned();
            let lines: Vec<&str> = ir.lines().collect();
            let mut found = false;
            let mut count = 0;
            let mut output_lines = Vec::new();

            for line in lines {
                if found {
                    output_lines.push(line);
                    count += 1;
                    if count >= 35 {
                        break;
                    }
                } else if line.contains("internal fastcc void @cb.2(ptr %0, ptr %1) unnamed_addr") {
                    found = true;
                    output_lines.push(line);
                    count += 1;
                }
            }

            let output_str = output_lines.join("\n");
            println!("{}:\n{}", message, output_str);
            llvm_sys::core::LLVMDisposeMessage(ir_ptr);
        }
    }
}*/

/// The entries that a simulator provides for the file tasks (Verilog-AMS 2023, 9.5):
/// global pointers of a library that uses a file task, null until the simulator fills
/// them, as it fills `osdi_log` (see the header)
///
///     uint32_t (*osdi_fopen)(void *handle, const char *name, const char *type);
///     void (*osdi_fclose)(void *handle, uint32_t descriptor);
///     void (*osdi_fwrite)(void *handle, uint32_t descriptor, char *msg, uint32_t lvl);
pub const FILE_ENTRIES: [&str; 3] = ["osdi_fopen", "osdi_fclose", "osdi_fwrite"];

/// The entry that a simulator provides for `$monitor` and `$fmonitor` (Verilog-AMS 2023,
/// 9.4.1): a global pointer of a library in which such a task can run in an evaluation
/// ([`OsdiModule::runs_monitor`]), null until the simulator fills it (see the header)
///
///     void (*osdi_monitor)(void *handle, uint32_t file, uint32_t descriptor, char *msg,
///                          uint32_t site, const void *key, uint32_t key_len);
pub const MONITOR_ENTRY: &str = "osdi_monitor";

/// What the entry `name` of [`FILE_ENTRIES`], or [`MONITOR_ENTRY`], points to, read in
/// the block of `llbuilder`, and whether it is null. The pointer is declared in the module
/// that calls it; the library defines it once (`compile`).
unsafe fn load_file_entry(
    cx: &CodegenCx<'_, '_>,
    llbuilder: *mut llvm_sys::LLVMBuilder,
    name: &str,
) -> (*mut LLVMValue, *mut LLVMValue) {
    let global = cx.get_declared_value(name).unwrap_or_else(|| {
        cx.define_global(name, cx.ty_ptr()).unwrap_or_else(|| unreachable!("{name} is defined"))
    });
    let entry = LLVMBuildLoad2(
        llbuilder,
        NonNull::from(cx.ty_ptr()).as_ptr(),
        NonNull::from(global).as_ptr(),
        UNNAMED,
    );
    let is_null = LLVMBuildICmp(
        llbuilder,
        LLVMIntPredicate::LLVMIntEQ,
        entry,
        NonNull::from(cx.const_null_ptr()).as_ptr(),
        UNNAMED,
    );
    (entry, is_null)
}

/// The function of `$fopen(name)` (`typed` is `Some(false)`), of `$fopen(name, type)`
/// (`Some(true)`) and of `$fclose(descriptor)` (`None`), with the handle in front of the
/// arguments. It calls `osdi_fopen(handle, name, type)`, with a null pointer for the type
/// that is not given, or `osdi_fclose(handle, descriptor)`. Where the simulator left the
/// entry null it calls nothing, and `$fopen` is 0: "a zero is returned for the mcd or fd"
/// of a file that cannot be opened (9.5.1).
fn file_callback<'ll>(
    cx: &CodegenCx<'_, 'll>,
    typed: Option<bool>,
) -> (&'ll llvm_sys::LLVMValue, &'ll llvm_sys::LLVMType) {
    let (ptr, int) = (cx.ty_ptr(), cx.ty_int());
    let (fun_ty, entry_ty) = match typed {
        Some(true) => (cx.ty_func(&[ptr, ptr, ptr], int), cx.ty_func(&[ptr, ptr, ptr], int)),
        Some(false) => (cx.ty_func(&[ptr, ptr], int), cx.ty_func(&[ptr, ptr, ptr], int)),
        None => (cx.ty_func(&[ptr, int], cx.ty_void()), cx.ty_func(&[ptr, int], cx.ty_void())),
    };
    let name = cx.local_callback_name();
    let fun = cx.declare_int_fn(&name, fun_ty);
    unsafe {
        let llfun = NonNull::from(fun).as_ptr();
        let block =
            || LLVMAppendBasicBlockInContext(NonNull::from(cx.llcx).as_ptr(), llfun, UNNAMED);
        let (entry_bb, call_bb, exit_bb) = (block(), block(), block());
        let llbuilder = llvm_sys::core::LLVMCreateBuilderInContext(NonNull::from(cx.llcx).as_ptr());

        LLVMPositionBuilderAtEnd(llbuilder, entry_bb);
        let entry_name = if typed.is_some() { FILE_ENTRIES[0] } else { FILE_ENTRIES[1] };
        let (entry, is_null) = load_file_entry(cx, llbuilder, entry_name);
        LLVMBuildCondBr(llbuilder, is_null, exit_bb, call_bb);

        LLVMPositionBuilderAtEnd(llbuilder, call_bb);
        let mut args = vec![LLVMGetParam(llfun, 0), LLVMGetParam(llfun, 1)];
        match typed {
            Some(true) => args.push(LLVMGetParam(llfun, 2)),
            Some(false) => args.push(NonNull::from(cx.const_null_ptr()).as_ptr()),
            None => (),
        }
        let res = LLVMBuildCall2(
            llbuilder,
            NonNull::from(entry_ty).as_ptr(),
            entry,
            args.as_mut_ptr(),
            args.len() as u32,
            UNNAMED,
        );
        LLVMBuildBr(llbuilder, exit_bb);

        LLVMPositionBuilderAtEnd(llbuilder, exit_bb);
        if typed.is_some() {
            let descriptor = LLVMBuildPhi(llbuilder, NonNull::from(int).as_ptr(), UNNAMED);
            let mut vals = [NonNull::from(cx.const_int(0)).as_ptr(), res];
            let mut blocks = [entry_bb, call_bb];
            LLVMAddIncoming(descriptor, vals.as_mut_ptr(), blocks.as_mut_ptr(), 2);
            llvm_sys::core::LLVMBuildRet(llbuilder, descriptor);
        } else {
            llvm_sys::core::LLVMBuildRetVoid(llbuilder);
        }
        llvm_sys::core::LLVMDisposeBuilder(llbuilder);
    }
    (fun, fun_ty)
}

/// The level of the text of a display task or of a file task
fn log_level(kind: DisplayKind) -> u32 {
    match kind {
        DisplayKind::Debug => LOG_LVL_DEBUG,
        DisplayKind::Display | DisplayKind::Monitor(_) => LOG_LVL_DISPLAY,
        DisplayKind::Info => LOG_LVL_INFO,
        DisplayKind::Warn => LOG_LVL_WARN,
        DisplayKind::Error => LOG_LVL_ERR,
        DisplayKind::Fatal => LOG_LVL_FATAL,
    }
}

/// Whether the text of a display task has `%m` ([`FmtArgKind::InstanceName`])
fn has_instance_name(arg_tys: &[FmtArg]) -> bool {
    arg_tys.iter().any(|arg| arg.kind == FmtArgKind::InstanceName)
}

/// The function that makes the text of a format with the values `arg_tys`, and its type.
/// Both functions take the block, its size, the format and the values, and return the
/// length of the text.
///
/// Where a value is real it is `fmt_text` of stdlib.c: `snprintf` of the C library writes
/// a real by the locale of the process that loaded the library (`1,5` under a locale with
/// a decimal comma), and the text of a module is the same in every process. A format
/// without a real value goes to `snprintf`, as before.
fn text_fn<'ll>(
    cx: &CodegenCx<'_, 'll>,
    arg_tys: &[FmtArg],
) -> (&'ll llvm_sys::LLVMType, &'ll LLVMValue) {
    if arg_tys.iter().any(|arg| arg.ty == Type::Real) {
        let fun = cx.get_func_by_name("fmt_text").expect("fmt_text missing from stdlib");
        let ty = cx.ty_variadic_func(&[cx.ty_ptr(), cx.ty_size(), cx.ty_ptr()], cx.ty_int());
        (ty, fun)
    } else {
        cx.intrinsic("snprintf").unwrap()
    }
}

/// The function of a display task: it makes the text ([`text_fn`]) and passes it to
/// `osdi_log`.
///
/// With `file` that of a file task that writes ([`CallBackKind::FileWrite`]): the
/// descriptor stands behind the format, and the text goes to
/// `osdi_fwrite(handle, descriptor, text, level)`, allocated with malloc for the simulator
/// as that of `osdi_log`. Nothing is made and nothing is called where the simulator left
/// the entry null, and nothing is called where the text cannot be made.
///
/// A text with `%m` ([`has_instance_name`]): the simulation parameters of the function of
/// the library that calls stand behind the handle, and the name is what `instance_name`
/// of stdlib.c finds in them, or `module`, the name of the module. The task passes no
/// value for it.
///
/// With `site` that of a `$monitor` or `$fmonitor` of an evaluation, the task of that
/// number: where the simulator has set [`MONITOR_ENTRY`], the text goes to it and to
/// nothing else, with what the simulator compares ([`monitor_call`]). Where that pointer
/// is null, and where the text cannot be made, the function does what it does without
/// `site`: the call of `$strobe` or `$fstrobe`.
fn print_callback<'ll>(
    cx: &CodegenCx<'_, 'll>,
    kind: hir_lower::fmt::DisplayKind,
    arg_tys: &[FmtArg],
    file: bool,
    module: &str,
    site: Option<u32>,
) -> (&'ll llvm_sys::LLVMValue, &'ll llvm_sys::LLVMType) {
    let mut args = vec![cx.ty_ptr()];
    if has_instance_name(arg_tys) {
        args.push(cx.ty_ptr());
    }
    let fmt_idx = args.len() as u32;
    args.push(cx.ty_ptr());
    if file {
        args.push(cx.ty_int());
    }
    // the values of the format stand behind the handle, the format and the descriptor
    let first_val = args.len() as u32;
    let values = arg_tys.iter().filter(|arg| arg.kind != FmtArgKind::InstanceName);
    args.extend(values.map(|arg| lltype(&arg.ty, cx)));
    let fun_ty = cx.ty_func(&args, cx.ty_void());
    let name = cx.local_callback_name();
    let fun = cx.declare_int_fn(&name, fun_ty);

    // Print IR before starting the function
    //print_module_ir(cx, "Before starting the function");

    unsafe {
        let entry_bb = LLVMAppendBasicBlockInContext(
            NonNull::from(cx.llcx).as_ptr(),
            NonNull::from(fun).as_ptr(),
            UNNAMED,
        );
        let alloc_bb = LLVMAppendBasicBlockInContext(
            NonNull::from(cx.llcx).as_ptr(),
            NonNull::from(fun).as_ptr(),
            UNNAMED,
        );
        let write_bb = LLVMAppendBasicBlockInContext(
            NonNull::from(cx.llcx).as_ptr(),
            NonNull::from(fun).as_ptr(),
            UNNAMED,
        );
        let free_bb = LLVMAppendBasicBlockInContext(
            NonNull::from(cx.llcx).as_ptr(),
            NonNull::from(fun).as_ptr(),
            UNNAMED,
        );
        let err_bb = LLVMAppendBasicBlockInContext(
            NonNull::from(cx.llcx).as_ptr(),
            NonNull::from(fun).as_ptr(),
            UNNAMED,
        );
        let exit_bb = LLVMAppendBasicBlockInContext(
            NonNull::from(cx.llcx).as_ptr(),
            NonNull::from(fun).as_ptr(),
            UNNAMED,
        );
        let llbuilder = llvm_sys::core::LLVMCreateBuilderInContext(NonNull::from(cx.llcx).as_ptr());

        // the function that is built (`fun` is another one further down)
        let built = NonNull::from(fun).as_ptr();
        let block =
            || LLVMAppendBasicBlockInContext(NonNull::from(cx.llcx).as_ptr(), built, UNNAMED);
        LLVMPositionBuilderAtEnd(llbuilder, entry_bb);
        // a monitor: its number, the entry of the simulator, and whether that is null
        let monitor = site.map(|site| (site, load_file_entry(cx, llbuilder, MONITOR_ENTRY)));
        // a file task: the entry of the simulator, and the block that returns without it
        let file_entry = if file {
            let (fmt_bb, none_bb) = (block(), block());
            let (entry, mut is_null) = load_file_entry(cx, llbuilder, FILE_ENTRIES[2]);
            if let Some((_, (_, no_monitor))) = monitor {
                // the text is made for either entry
                is_null = LLVMBuildAnd(llbuilder, is_null, no_monitor, UNNAMED);
            }
            LLVMBuildCondBr(llbuilder, is_null, none_bb, fmt_bb);
            LLVMPositionBuilderAtEnd(llbuilder, none_bb);
            llvm_sys::core::LLVMBuildRetVoid(llbuilder);
            LLVMPositionBuilderAtEnd(llbuilder, fmt_bb);
            Some((entry, none_bb, LLVMGetParam(NonNull::from(fun).as_ptr(), fmt_idx + 1)))
        } else {
            None
        };
        let handle = LLVMGetParam(NonNull::from(fun).as_ptr(), 0);
        let fmt_lit = LLVMGetParam(NonNull::from(fun).as_ptr(), fmt_idx);
        let mut args = vec![cx.const_null_ptr(), cx.const_usize(0), &*fmt_lit];

        let (free, compared) =
            fmt_call_values(cx, llbuilder, fun, 1, first_val, arg_tys, module, &mut args);
        let (fun_ty, fun) = text_fn(cx, arg_tys);
        // Convert Vec<&LLVMValue> to Vec<*mut LLVMValue>
        let mut raw_args: Vec<*mut LLVMValue> =
            args.iter().map(|&arg| NonNull::from(arg).as_ptr()).collect();

        let len = LLVMBuildCall2(
            llbuilder,
            NonNull::from(fun_ty).as_ptr(),
            NonNull::from(fun).as_ptr(),
            raw_args.as_mut_ptr(),
            raw_args.len() as u32,
            UNNAMED,
        );

        let is_err = LLVMBuildICmp(
            llbuilder,
            LLVMIntPredicate::LLVMIntSLT,
            len,
            NonNull::from(cx.const_int(0)).as_ptr(),
            UNNAMED,
        );
        LLVMBuildCondBr(llbuilder, is_err, err_bb, alloc_bb);

        // Print IR after building the conditional branch
        //print_module_ir(cx, "After building the conditional branch");

        LLVMPositionBuilderAtEnd(llbuilder, alloc_bb);
        let data_len =
            LLVMBuildAdd(llbuilder, len, NonNull::from(cx.const_int(1)).as_ptr(), UNNAMED);
        let ptr = LLVMBuildArrayMalloc(
            llbuilder,
            NonNull::from(cx.ty_char()).as_ptr(),
            data_len,
            UNNAMED,
        );
        let null_ptr = cx.const_null_ptr();
        let is_err = LLVMBuildICmp(
            llbuilder,
            llvm_sys::LLVMIntPredicate::LLVMIntEQ,
            NonNull::from(null_ptr).as_ptr(),
            ptr,
            UNNAMED,
        );
        LLVMBuildCondBr(llbuilder, is_err, err_bb, write_bb);

        // Print IR after building the malloc and conditional branch
        //print_module_ir(cx, "After building the malloc and conditional branch");

        LLVMPositionBuilderAtEnd(llbuilder, write_bb);
        let data_len =
            LLVMBuildAdd(llbuilder, len, NonNull::from(cx.const_int(1)).as_ptr(), UNNAMED);
        // LLVM value data_len is i32, we need size_t because snprintf needs it. Zero extend to get size_t
        let data_len =
            LLVMBuildZExt(llbuilder, data_len, NonNull::from(cx.ty_size()).as_ptr(), UNNAMED);
        raw_args[0] = ptr;
        raw_args[1] = data_len;
        let len = LLVMBuildCall2(
            llbuilder,
            NonNull::from(fun_ty).as_ptr(),
            NonNull::from(fun).as_ptr(),
            raw_args.as_mut_ptr(),
            raw_args.len() as u32,
            UNNAMED,
        );
        let is_err = LLVMBuildICmp(
            llbuilder,
            LLVMIntPredicate::LLVMIntSLT,
            len,
            NonNull::from(cx.const_int(0)).as_ptr(),
            UNNAMED,
        );
        // the texts of the %b numbers are in the message now
        for alloc in free.iter() {
            LLVMBuildFree(llbuilder, *alloc);
        }
        // the block that the text comes from to the call of `osdi_log` or `osdi_fwrite`
        let mut text_bb = write_bb;
        match monitor {
            // a monitor asks first whether the simulator has its entry
            Some((site, (entry, is_null))) => {
                let (ask_bb, key_bb) = (block(), block());
                LLVMBuildCondBr(llbuilder, is_err, free_bb, ask_bb);
                LLVMPositionBuilderAtEnd(llbuilder, ask_bb);
                LLVMBuildCondBr(llbuilder, is_null, exit_bb, key_bb);
                LLVMPositionBuilderAtEnd(llbuilder, key_bb);
                let descriptor = file_entry.map(|(.., descriptor)| descriptor);
                monitor_call(
                    cx, llbuilder, built, entry, handle, descriptor, ptr, site, &compared, free_bb,
                );
                text_bb = ask_bb;
            }
            None => {
                LLVMBuildCondBr(llbuilder, is_err, free_bb, exit_bb);
            }
        }

        // Writing failed: the format string is logged instead of the message (with LOG_FMT_ERR,
        // the simulator does not free it), so the message buffer must be freed here
        LLVMPositionBuilderAtEnd(llbuilder, free_bb);
        LLVMBuildFree(llbuilder, ptr);
        LLVMBuildBr(llbuilder, err_bb);

        // Print IR after building the write block
        //print_module_ir(cx, "After building the write block");

        LLVMPositionBuilderAtEnd(llbuilder, err_bb);
        if let Some((entry, none_bb, descriptor)) = file_entry {
            // no text: nothing is written. The text of the simulator is always one that
            // it frees, so the format is not passed in its place as to `osdi_log`.
            LLVMBuildBr(llbuilder, none_bb);

            // osdi_fwrite(handle, descriptor, text, level)
            LLVMPositionBuilderAtEnd(llbuilder, exit_bb);
            let (ptr_ty, int) = (cx.ty_ptr(), cx.ty_int());
            let entry_ty = cx.ty_func(&[ptr_ty, int, ptr_ty, int], cx.ty_void());
            let lvl = NonNull::from(cx.const_unsigned_int(log_level(kind))).as_ptr();
            let mut args = [handle, descriptor, ptr, lvl];
            LLVMBuildCall2(
                llbuilder,
                NonNull::from(entry_ty).as_ptr(),
                entry,
                args.as_mut_ptr(),
                4,
                UNNAMED,
            );
        } else {
            LLVMBuildBr(llbuilder, exit_bb);

            // Print IR after building the error block
            //print_module_ir(cx, "After building the error block");

            LLVMPositionBuilderAtEnd(llbuilder, exit_bb);
            let flags = LLVMBuildPhi(llbuilder, NonNull::from(cx.ty_int()).as_ptr(), UNNAMED);
            let lvl = log_level(kind);
            let lvl_and_err = lvl | LOG_FMT_ERR;
            let lvl = cx.const_unsigned_int(lvl);
            let lvl_and_err = cx.const_unsigned_int(lvl_and_err);

            let lvl_val = lvl as *const llvm_sys::LLVMValue as *mut _;
            let lvl_and_err_val = lvl_and_err as *const llvm_sys::LLVMValue as *mut _;
            let mut incoming_values: [*mut llvm_sys::LLVMValue; 2] = [lvl_val, lvl_and_err_val];
            let incoming_values_ptr = &mut incoming_values as *mut [*mut llvm_sys::LLVMValue]
                as *mut *mut llvm_sys::LLVMValue;

            let mut incoming_blocks = [text_bb, err_bb];
            LLVMAddIncoming(flags, incoming_values_ptr, incoming_blocks.as_mut_ptr(), 2);

            let msg = LLVMBuildPhi(llbuilder, NonNull::from(cx.ty_ptr()).as_ptr(), UNNAMED);
            //  print_module_ir(cx, "After building the PHI block");

            // Fix for second LLVMAddIncoming call
            let mut incoming_values = [ptr, fmt_lit];
            let mut incoming_blocks = [text_bb, err_bb];
            LLVMAddIncoming(msg, incoming_values.as_mut_ptr(), incoming_blocks.as_mut_ptr(), 2);

            let fun_ptr = cx.get_declared_value("osdi_log").expect("symbol osdi_log is missing");
            let fun_ty = cx.ty_func(&[cx.ty_ptr(), cx.ty_ptr(), cx.ty_int()], cx.ty_void());
            let fun = LLVMBuildLoad2(
                llbuilder,
                NonNull::from(cx.ty_ptr()).as_ptr(),
                NonNull::from(fun_ptr).as_ptr(),
                UNNAMED,
            );

            // Fix for LLVMBuildCall2
            let mut args = [handle, msg, flags];
            LLVMBuildCall2(
                llbuilder,
                NonNull::from(fun_ty).as_ptr(),
                fun,
                args.as_mut_ptr(),
                3,
                UNNAMED,
            );
        }
        llvm_sys::core::LLVMBuildRetVoid(llbuilder);
        llvm_sys::core::LLVMDisposeBuilder(llbuilder);
    }

    // Print IR at the end of the function
    //print_module_ir(cx, "Final IR after building the function");

    (fun, fun_ty)
}

/// What `snprintf` takes behind the format for the values of a display task, put behind
/// `args` in the block of `llbuilder`: one argument for each conversion of `arg_tys`, two
/// for `%r`. The values are the parameters of the function `fun` from `first_val` on; the
/// name of the instance (`%m`) is read from the simulation parameters, its parameter
/// `name_idx`, and is the name of the module `module` without one. Returns the texts of
/// the `%b` numbers, which the caller frees, and the values that a monitor compares.
#[allow(clippy::too_many_arguments)]
unsafe fn fmt_call_values<'ll, 'a>(
    cx: &CodegenCx<'_, 'll>,
    llbuilder: *mut llvm_sys::LLVMBuilder,
    fun: &'ll llvm_sys::LLVMValue,
    name_idx: u32,
    first_val: u32,
    arg_tys: &'a [FmtArg],
    module: &str,
    args: &mut Vec<&'ll llvm_sys::LLVMValue>,
) -> (Vec<*mut LLVMValue>, Vec<(*mut LLVMValue, &'a Type)>) {
    let exp_table = cx.get_declared_value("EXP").expect("constant EXP missing from stdlib");
    let exp_table_ty = cx.ty_array(cx.ty_double(), 11);
    let char_table =
        cx.get_declared_value("FMT_CHARS").expect("constant FMT_CHARS missing from stdlib");
    let char_table_ty = cx.ty_array(cx.ty_char(), 11);
    let fmt_char_idx =
        cx.get_func_by_name("fmt_char_idx").expect("fmt_char_idx missing from stdlib");
    let fmt_char_idx_ty = cx.ty_func(&[cx.ty_double()], cx.ty_int());
    let fmt_binary = cx.get_func_by_name("fmt_binary").expect("fmt_binary missing from stdlib");
    let fmt_binary_ty = cx.ty_func(&[cx.ty_int(), cx.ty_int()], cx.ty_ptr());
    let mut free = Vec::new();
    // the values that the simulator compares for a monitor
    let mut compared = Vec::new();

    let mut next_val = first_val;
    for arg in arg_tys.iter() {
        if arg.kind == FmtArgKind::InstanceName {
            let instance_name =
                cx.get_func_by_name("instance_name").expect("instance_name missing from stdlib");
            let instance_name_ty = cx.ty_func(&[cx.ty_ptr(), cx.ty_ptr()], cx.ty_ptr());
            let mut vals = [
                LLVMGetParam(NonNull::from(fun).as_ptr(), name_idx),
                NonNull::from(cx.const_str_uninterned(module)).as_ptr(),
            ];
            let name = LLVMBuildCall2(
                llbuilder,
                NonNull::from(instance_name_ty).as_ptr(),
                NonNull::from(instance_name).as_ptr(),
                vals.as_mut_ptr(),
                2,
                UNNAMED,
            );
            args.push(&*name);
            continue;
        }
        let val = LLVMGetParam(NonNull::from(fun).as_ptr(), next_val);
        next_val += 1;
        if !arg.time {
            compared.push((val, &arg.ty));
        }
        match arg.kind {
            FmtArgKind::Binary { min_digits } => {
                let min_digits = NonNull::from(cx.const_int(min_digits as i32)).as_ptr();
                let mut val_array = [val, min_digits];
                let formatted_str = LLVMBuildCall2(
                    llbuilder,
                    NonNull::from(fmt_binary_ty).as_ptr(),
                    NonNull::from(fmt_binary).as_ptr(),
                    val_array.as_mut_ptr(),
                    2,
                    UNNAMED,
                );
                free.push(formatted_str);
                // the text of the number is the argument of the %s that stands for %b
                args.push(&*formatted_str);
            }
            FmtArgKind::EngineerReal => {
                let mut val_array = [val];
                let idx = LLVMBuildCall2(
                    llbuilder,
                    NonNull::from(fmt_char_idx_ty).as_ptr(),
                    NonNull::from(fmt_char_idx).as_ptr(),
                    val_array.as_mut_ptr(),
                    1,
                    UNNAMED,
                );
                let mut idx_array = vec![cx.const_int(0), &*idx];
                let exp = LLVMBuildInBoundsGEP2(
                    llbuilder,
                    NonNull::from(exp_table_ty).as_ptr(),
                    NonNull::from(exp_table).as_ptr(),
                    idx_array.as_mut_ptr() as *mut *mut _,
                    2,
                    UNNAMED,
                );
                let exp =
                    LLVMBuildLoad2(llbuilder, NonNull::from(cx.ty_double()).as_ptr(), exp, UNNAMED);
                let num = LLVMBuildFMul(llbuilder, val, exp, UNNAMED);
                args.push(&*num);
                let mut idx_array = vec![cx.const_int(0), &*idx];
                let scale_char = LLVMBuildInBoundsGEP2(
                    llbuilder,
                    NonNull::from(char_table_ty).as_ptr(),
                    NonNull::from(char_table).as_ptr(),
                    idx_array.as_mut_ptr() as *mut *mut _,
                    2,
                    UNNAMED,
                );
                // %c takes the character itself, promoted to int as C passes a
                // char to a variadic function, not its address in FMT_CHARS
                let scale_char = LLVMBuildLoad2(
                    llbuilder,
                    NonNull::from(cx.ty_char()).as_ptr(),
                    scale_char,
                    UNNAMED,
                );
                let scale_char = LLVMBuildZExt(
                    llbuilder,
                    scale_char,
                    NonNull::from(cx.ty_int()).as_ptr(),
                    UNNAMED,
                );
                args.push(&*scale_char);
            }
            FmtArgKind::Other => args.push(&*val),
            FmtArgKind::InstanceName => unreachable!("it has no value"),
        }
    }
    (free, compared)
}

/// The function of `$swrite` and `$sformat` ([`CallBackKind::StrFormat`]): it makes the
/// text of the format and its values as [`print_callback`] does and returns it as a string
/// of the module:
///
///     len = snprintf(NULL, 0, format, values...)
///     text = str_alloc(len)
///     if (text != NULL) made = snprintf(text, len + 1, format, values...)
///     return str_intern(text, made)
///
/// `snprintf` stands for the function of [`text_fn`]: with a real value it is `fmt_text` of
/// stdlib.c. `str_alloc` and `str_intern` of stdlib.c own the memory: a text that the table
/// of this part of the library has already is that block, and where the text cannot be made
/// (the format fails, there is no memory) the string is empty. The simulator is told nothing.
/// A text with `%m` takes the simulation parameters of the function of the library that
/// calls, in front of the format.
fn text_callback<'ll>(
    cx: &CodegenCx<'_, 'll>,
    arg_tys: &[FmtArg],
    module: &str,
) -> (&'ll llvm_sys::LLVMValue, &'ll llvm_sys::LLVMType) {
    let mut params = Vec::new();
    if has_instance_name(arg_tys) {
        params.push(cx.ty_ptr());
    }
    let fmt_idx = params.len() as u32;
    params.push(cx.ty_ptr());
    let first_val = params.len() as u32;
    let values = arg_tys.iter().filter(|arg| arg.kind != FmtArgKind::InstanceName);
    params.extend(values.map(|arg| lltype(&arg.ty, cx)));
    let fun_ty = cx.ty_func(&params, cx.ty_ptr());
    let name = cx.local_callback_name();
    let fun = cx.declare_int_fn(&name, fun_ty);
    let str_alloc = cx.get_func_by_name("str_alloc").expect("str_alloc missing from stdlib");
    let str_alloc_ty = cx.ty_func(&[cx.ty_int()], cx.ty_ptr());
    let str_intern = cx.get_func_by_name("str_intern").expect("str_intern missing from stdlib");
    let str_intern_ty = cx.ty_func(&[cx.ty_ptr(), cx.ty_int()], cx.ty_ptr());
    let (make_ty, make) = text_fn(cx, arg_tys);

    unsafe {
        let built = NonNull::from(fun).as_ptr();
        let block =
            || LLVMAppendBasicBlockInContext(NonNull::from(cx.llcx).as_ptr(), built, UNNAMED);
        let (entry_bb, write_bb, done_bb) = (block(), block(), block());
        let llbuilder = llvm_sys::core::LLVMCreateBuilderInContext(NonNull::from(cx.llcx).as_ptr());
        LLVMPositionBuilderAtEnd(llbuilder, entry_bb);
        let fmt_lit = LLVMGetParam(built, fmt_idx);
        let mut args = vec![cx.const_null_ptr(), cx.const_usize(0), &*fmt_lit];
        let (free, _) =
            fmt_call_values(cx, llbuilder, fun, 0, first_val, arg_tys, module, &mut args);
        let mut raw_args: Vec<*mut LLVMValue> =
            args.iter().map(|&arg| NonNull::from(arg).as_ptr()).collect();
        let call =
            |ty: &'ll llvm_sys::LLVMType, fun: &'ll LLVMValue, args: &mut [*mut LLVMValue]| {
                LLVMBuildCall2(
                    llbuilder,
                    NonNull::from(ty).as_ptr(),
                    NonNull::from(fun).as_ptr(),
                    args.as_mut_ptr(),
                    args.len() as u32,
                    UNNAMED,
                )
            };
        let len = call(make_ty, make, &mut raw_args);
        // NULL where the format failed (a negative length) and without memory
        let text = call(str_alloc_ty, str_alloc, &mut [len]);
        let none = LLVMBuildICmp(
            llbuilder,
            LLVMIntPredicate::LLVMIntEQ,
            text,
            NonNull::from(cx.const_null_ptr()).as_ptr(),
            UNNAMED,
        );
        LLVMBuildCondBr(llbuilder, none, done_bb, write_bb);

        LLVMPositionBuilderAtEnd(llbuilder, write_bb);
        let size = LLVMBuildAdd(llbuilder, len, NonNull::from(cx.const_int(1)).as_ptr(), UNNAMED);
        let size = LLVMBuildZExt(llbuilder, size, NonNull::from(cx.ty_size()).as_ptr(), UNNAMED);
        raw_args[0] = text;
        raw_args[1] = size;
        let written = call(make_ty, make, &mut raw_args);
        LLVMBuildBr(llbuilder, done_bb);

        LLVMPositionBuilderAtEnd(llbuilder, done_bb);
        let made = LLVMBuildPhi(llbuilder, NonNull::from(cx.ty_int()).as_ptr(), UNNAMED);
        let mut vals = [NonNull::from(cx.const_int(-1)).as_ptr(), written];
        let mut blocks = [entry_bb, write_bb];
        LLVMAddIncoming(made, vals.as_mut_ptr(), blocks.as_mut_ptr(), 2);
        // the texts of the %b numbers are in the text now
        for alloc in free {
            LLVMBuildFree(llbuilder, alloc);
        }
        let res = call(str_intern_ty, str_intern, &mut [text, made]);
        llvm_sys::core::LLVMBuildRet(llbuilder, res);
        llvm_sys::core::LLVMDisposeBuilder(llbuilder);
    }
    (fun, fun_ty)
}

/// The call of the simulator's entry for a `$monitor` or `$fmonitor` of an evaluation, in
/// the block of `llbuilder`, which ends with it:
///
///     entry(handle, file, descriptor, text, site, key, key_len)
///
/// `file` is 1 with the `descriptor` of an `$fmonitor`, and 0 with 0 for a `$monitor`.
/// The key is what the simulator compares with the key of the last accepted call of the
/// task (see `osdi_monitor` in the header). It is made here: `vals`, the values of the
/// argument list in their order without those that are `$abstime` itself
/// ([`FmtArg::time`]), behind the 4 bytes of the descriptor. A real is its 8 bytes with -0
/// as +0 and every NaN as one NaN, so that equal values have equal bytes; an integer is its
/// 4 bytes; a string is its bytes and its NUL (a null pointer is the empty string).
/// Nothing stands between them.
///
/// Without a string the length of the key is known here, and the key stands on the stack
/// of `fun`, the function that is built. With a string it is known when the task runs: the
/// key is allocated, and freed behind the call. Where there is no memory for it, the task
/// goes on at `no_mem`, as where there is none for the text.
#[allow(clippy::too_many_arguments)]
unsafe fn monitor_call(
    cx: &CodegenCx<'_, '_>,
    llbuilder: *mut llvm_sys::LLVMBuilder,
    fun: *mut LLVMValue,
    entry: *mut LLVMValue,
    handle: *mut LLVMValue,
    descriptor: Option<*mut LLVMValue>,
    text: *mut LLVMValue,
    site: u32,
    vals: &[(*mut LLVMValue, &Type)],
    no_mem: *mut llvm_sys::LLVMBasicBlock,
) {
    let llcx = NonNull::from(cx.llcx).as_ptr();
    let (int, char) = (NonNull::from(cx.ty_int()).as_ptr(), NonNull::from(cx.ty_char()).as_ptr());
    let long = LLVMInt64TypeInContext(llcx);
    let uint = |val: u32| NonNull::from(cx.const_unsigned_int(val)).as_ptr();
    let null = NonNull::from(cx.const_null_ptr()).as_ptr();

    // the parts of the key: the value, its type, and its length in bytes
    let mut parts = Vec::new();
    if let Some(descriptor) = descriptor {
        parts.push((descriptor, &Type::Integer, uint(4)));
    }
    let mut allocated = false;
    for &(val, ty) in vals {
        match ty {
            Type::Real => parts.push((val, ty, uint(8))),
            Type::Integer => parts.push((val, ty, uint(4))),
            Type::String => {
                let is_null =
                    LLVMBuildICmp(llbuilder, LLVMIntPredicate::LLVMIntEQ, val, null, UNNAMED);
                let empty = NonNull::from(cx.const_str_uninterned("")).as_ptr();
                let val = LLVMBuildSelect(llbuilder, is_null, empty, val, UNNAMED);
                let (strlen_ty, strlen) = cx.intrinsic("strlen").expect("strlen is declared");
                let len = LLVMBuildCall2(
                    llbuilder,
                    NonNull::from(strlen_ty).as_ptr(),
                    NonNull::from(strlen).as_ptr(),
                    [val].as_mut_ptr(),
                    1,
                    UNNAMED,
                );
                let len = LLVMBuildIntCast2(llbuilder, len, int, 0, UNNAMED);
                parts.push((val, ty, LLVMBuildAdd(llbuilder, len, uint(1), UNNAMED)));
                allocated = true;
            }
            _ => unreachable!("a value of a display task is a real, an integer or a string"),
        }
    }
    let key_len =
        parts.iter().fold(uint(0), |sum, &(.., len)| LLVMBuildAdd(llbuilder, sum, len, UNNAMED));

    let key = if parts.is_empty() {
        null
    } else if allocated {
        let key = LLVMBuildArrayMalloc(llbuilder, char, key_len, UNNAMED);
        let no_key = LLVMBuildICmp(llbuilder, LLVMIntPredicate::LLVMIntEQ, key, null, UNNAMED);
        let fill_bb = LLVMAppendBasicBlockInContext(llcx, fun, UNNAMED);
        LLVMBuildCondBr(llbuilder, no_key, no_mem, fill_bb);
        LLVMPositionBuilderAtEnd(llbuilder, fill_bb);
        key
    } else {
        // in the first block, where the stack of a function has its fixed part
        let here = LLVMGetInsertBlock(llbuilder);
        LLVMPositionBuilderBefore(llbuilder, LLVMGetFirstInstruction(LLVMGetEntryBasicBlock(fun)));
        let key = LLVMBuildArrayAlloca(llbuilder, char, key_len, UNNAMED);
        LLVMPositionBuilderAtEnd(llbuilder, here);
        key
    };

    let mut at = uint(0);
    for &(val, ty, len) in &parts {
        let dst = LLVMBuildInBoundsGEP2(llbuilder, char, key, [at].as_mut_ptr(), 1, UNNAMED);
        match ty {
            Type::Real => {
                // the bits of the value; those of +0 for a zero, those of one NaN for a NaN
                let zero = NonNull::from(cx.const_real(0.0)).as_ptr();
                let is_zero =
                    LLVMBuildFCmp(llbuilder, LLVMRealPredicate::LLVMRealOEQ, val, zero, UNNAMED);
                let is_nan =
                    LLVMBuildFCmp(llbuilder, LLVMRealPredicate::LLVMRealUNO, val, val, UNNAMED);
                let bits = LLVMBuildBitCast(llbuilder, val, long, UNNAMED);
                let bits =
                    LLVMBuildSelect(llbuilder, is_zero, LLVMConstInt(long, 0, 0), bits, UNNAMED);
                let nan = LLVMConstInt(long, f64::NAN.to_bits(), 0);
                let bits = LLVMBuildSelect(llbuilder, is_nan, nan, bits, UNNAMED);
                LLVMSetAlignment(LLVMBuildStore(llbuilder, bits, dst), 1);
            }
            Type::String => {
                LLVMBuildMemCpy(llbuilder, dst, 1, val, 1, len);
            }
            _ => LLVMSetAlignment(LLVMBuildStore(llbuilder, val, dst), 1),
        }
        at = LLVMBuildAdd(llbuilder, at, len, UNNAMED);
    }

    let (ptr_ty, int_ty) = (cx.ty_ptr(), cx.ty_int());
    let entry_ty =
        cx.ty_func(&[ptr_ty, int_ty, int_ty, ptr_ty, int_ty, ptr_ty, int_ty], cx.ty_void());
    let file = uint(u32::from(descriptor.is_some()));
    let mut args = [handle, file, descriptor.unwrap_or(uint(0)), text, uint(site), key, key_len];
    LLVMBuildCall2(
        llbuilder,
        NonNull::from(entry_ty).as_ptr(),
        entry,
        args.as_mut_ptr(),
        7,
        UNNAMED,
    );
    if allocated {
        LLVMBuildFree(llbuilder, key);
    }
    llvm_sys::core::LLVMBuildRetVoid(llbuilder);
}
