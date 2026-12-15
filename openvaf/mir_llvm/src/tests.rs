use std::ffi::CStr;
use std::os::raw::{c_char, c_uint};

use lasso::Rodeo;
use llvm_sys::core::*;
use mir::builder::InstBuilder;
use mir::cursor::{Cursor, FuncCursor};
use mir::{Function, SourceLoc};
use target::spec::Target;

use crate::{Builder, BuilderVal, LLVMBackend, LLVMCodeGenOptLevel, PARTIAL_FAST_MATH};

/// A multiplication with the fast-math flags `flags`, as LLVM prints it.
fn fmul_with(flags: c_uint) -> String {
    fn name(text: &'static [u8]) -> *const c_char {
        text.as_ptr() as *const c_char
    }
    unsafe {
        let ctx = LLVMContextCreate();
        let module = LLVMModuleCreateWithNameInContext(name(b"m\0"), ctx);
        let double = LLVMDoubleTypeInContext(ctx);
        let mut params = [double, double];
        let ty = LLVMFunctionType(double, params.as_mut_ptr(), 2, 0);
        let func = LLVMAddFunction(module, name(b"f\0"), ty);
        let bb = LLVMAppendBasicBlockInContext(ctx, func, name(b"entry\0"));
        let builder = LLVMCreateBuilderInContext(ctx);
        LLVMPositionBuilderAtEnd(builder, bb);
        let val =
            LLVMBuildFMul(builder, LLVMGetParam(func, 0), LLVMGetParam(func, 1), name(b"x\0"));
        LLVMSetFastMathFlags(val, flags);
        LLVMBuildRet(builder, val);
        let text = LLVMPrintValueToString(val);
        let res = CStr::from_ptr(text).to_str().unwrap().trim().to_owned();
        LLVMDisposeMessage(text);
        LLVMDisposeBuilder(builder);
        LLVMDisposeModule(module);
        LLVMContextDispose(ctx);
        res
    }
}

/// A derivative is compiled with the flags that only change how a result is rounded: the
/// operands of a sum or a product in another order, a division as a multiplication with
/// the reciprocal, a product and a sum as one operation. Not with one that lets the
/// optimiser assume that no NaN and no infinity occurs: with those a NaN is a value that
/// it may replace by any other.
///
/// The flags were written as the number `0x01 | 0x02 | 0x10` with the comment "Reassoc |
/// Reciprocal | Contract". In llvm-c/Core.h bit 1 is "no NaNs", bit 4 the reciprocal and
/// bit 5 the contraction.
#[test]
fn partial_fast_math_changes_rounding_only() {
    assert_eq!(fmul_with(PARTIAL_FAST_MATH), "%x = fmul reassoc arcp contract double %0, %1");
}

/// The code generator compiles an instruction with a negative source location, which is
/// what the automatic differentiation gives a derivative, with those flags, and an
/// instruction with any other location with none.
#[test]
fn a_derivative_is_compiled_with_the_partial_flags() {
    let mut func = Function::default();
    let block = func.layout.append_new_block();
    let a = func.dfg.make_param(0u32.into());
    let b = func.dfg.make_param(1u32.into());
    let mut cursor = FuncCursor::new(&mut func).at_bottom(block);
    let product = cursor.ins().fmul(a, b);
    let sum = cursor.ins().fadd(product, b);
    cursor.ins().fsub(sum, a);
    // the product is an expression of the module, the sum its derivative, and the
    // difference was made without a location
    func.srclocs = vec![SourceLoc::new(3), SourceLoc::new(-3)].into();

    assert_eq!(unsafe { llvm_sys::target::LLVM_InitializeNativeTarget() }, 0);
    let target = Target::host_target().unwrap();
    let back = LLVMBackend::new(&[], &target, "generic".to_owned(), &[]);
    let literals = Rodeo::new();
    let text = unsafe {
        let module = back.new_module("flags", LLVMCodeGenOptLevel::LLVMCodeGenLevelNone).unwrap();
        let cx = back.new_ctx(&literals, &module);
        let ty = cx.ty_func(&[cx.ty_double(), cx.ty_double()], cx.ty_int());
        let llfunc = cx.declare_int_fn("f", ty);
        let mut builder = Builder::new(&cx, &func, llfunc, Some(cx.ty_int()), false);
        builder.params = (0..2)
            .map(|param| BuilderVal::Eager(&*LLVMGetParam(llfunc as *const _ as *mut _, param)))
            .collect();
        builder.build_consts();
        builder.build_func();
        builder.select_bb(block);
        builder.ret();
        module.to_str().to_string()
    };
    let insts: Vec<&str> = text
        .lines()
        .map(str::trim)
        .filter(|line| ["fmul", "fadd", "fsub"].iter().any(|op| line.contains(&format!("= {op} "))))
        .collect();
    let [product, sum, difference] = insts[..] else { panic!("{text}") };
    assert!(product.contains("= fmul double "), "{product}");
    assert!(sum.contains("= fadd reassoc arcp contract double "), "{sum}");
    assert!(difference.contains("= fsub double "), "{difference}");
}
