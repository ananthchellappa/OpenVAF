//! Tests of the function builder.

use lasso::Rodeo;
use mir::builder::InstBuilder;
use mir::{Block, Function, Inst, InstructionData, SourceLoc, Value, ValueDef};

use crate::{FunctionBuilder, FunctionBuilderContext, Place, RetBuilder};

/// The function that `body` builds, and what `body` returns.
fn build<T>(body: impl FnOnce(&mut FunctionBuilder) -> T) -> (Function, T) {
    let mut func = Function::default();
    let mut literals = Rodeo::new();
    let mut ctx = FunctionBuilderContext::new();
    let mut builder = FunctionBuilder::new(&mut func, &mut literals, &mut ctx, false);
    let res = body(&mut builder);
    builder.ins().ret();
    builder.finalize();
    (func, res)
}

/// Assigns to `var` the negative of what it is at the current position.
fn negate(builder: &mut FunctionBuilder, var: Place) -> Value {
    let val = builder.use_var(var);
    let val = builder.ins().fneg(val);
    builder.def_var(var, val);
    val
}

/// The instruction that defines `val`.
fn def(func: &Function, val: Value) -> Inst {
    match func.dfg.value_def(val) {
        ValueDef::Result(inst, _) => inst,
        _ => unreachable!("an instruction defines it"),
    }
}

/// The source location that is recorded for `inst`: 0 if none is.
fn loc(func: &Function, inst: Inst) -> i32 {
    func.srclocs.get(inst).map_or(0, |loc| loc.0)
}

/// The source location of an instruction is the one that was set when it was built, also
/// behind an instruction that the builder inserted by itself.
///
/// Reading a variable behind a conditional statement that assigns it inserts a phi. That
/// has no source location. The locations were appended to a list, one for each
/// instruction that was built, and read by the number of the instruction: behind the
/// first phi each one was found at the instruction in front of its own, behind the second
/// two in front, and the last ones had none.
#[test]
fn source_locations_stay_with_their_instructions() {
    let x = Place::from(0u32);
    let (func, (branch, in_then, first, second)) = build(|b| {
        let cond = b.make_param(0u32.into());
        let x0 = b.make_param(1u32.into());
        b.def_var(x, x0);
        b.set_srcloc(SourceLoc::new(11));
        let entry = b.current_block();
        let mut in_then = None;
        b.make_cond(cond, |b, then| {
            if then {
                b.set_srcloc(SourceLoc::new(12));
                in_then = Some(negate(b, x));
            }
        });
        // x is a phi here
        b.set_srcloc(SourceLoc::new(13));
        let first = negate(b, x);
        b.set_srcloc(SourceLoc::new(14));
        let second = negate(b, x);
        (entry, in_then.unwrap(), first, second)
    });
    let phi = def(&func, func.dfg.instr_args(def(&func, first))[0]);
    assert!(matches!(func.dfg.insts[phi], InstructionData::PhiNode(_)));
    let branch = func.layout.last_inst(branch).unwrap();
    let ret = func.layout.last_inst(func.layout.inst_block(def(&func, second)).unwrap()).unwrap();

    assert_eq!(loc(&func, branch), 11);
    assert_eq!(loc(&func, def(&func, in_then)), 12);
    assert_eq!(loc(&func, phi), 0);
    assert_eq!(loc(&func, def(&func, first)), 13);
    assert_eq!(loc(&func, def(&func, second)), 14);
    assert_eq!(loc(&func, ret), 14);
}

/// Reads `var` at the current position, with an instruction that uses its value.
fn read(builder: &mut FunctionBuilder, var: Place) -> Value {
    let val = builder.use_var(var);
    builder.ins().optbarrier(val)
}

/// The value that the instruction of [`read`] uses in the finished function.
fn seen(func: &Function, read: Value) -> Value {
    match func.dfg.value_def(read) {
        ValueDef::Result(inst, _) => func.dfg.instr_args(inst)[0],
        _ => unreachable!("an instruction defines it"),
    }
}

/// The edges of the phi that defines `val`, in the order of their blocks.
fn phi(func: &Function, val: Value) -> Option<Vec<(Block, Value)>> {
    let ValueDef::Result(inst, _) = func.dfg.value_def(val) else { return None };
    match &func.dfg.insts[inst] {
        InstructionData::PhiNode(phi) => edges(func.dfg.phi_edges(phi).collect()),
        _ => None,
    }
}

/// What [`phi`] returns for a phi with these edges.
fn edges(mut edges: Vec<(Block, Value)>) -> Option<Vec<(Block, Value)>> {
    edges.sort_unstable();
    Some(edges)
}

#[test]
fn condition_keeps_what_it_does_not_assign() {
    let [x, y] = [0u32, 1].map(Place::from);
    let (func, (x0, y0, x1, then_bb, else_bb, x_read, y_read)) = build(|b| {
        let cond = b.make_param(0u32.into());
        let x0 = b.make_param(1u32.into());
        let y0 = b.make_param(2u32.into());
        b.def_var(x, x0);
        b.def_var(y, y0);
        let mut x1 = None;
        let ((then_bb, ()), (else_bb, ())) = b.make_cond(cond, |b, then| {
            if then {
                x1 = Some(negate(b, x));
            }
        });
        // the one that neither branch assigns is what it was, and no value is made for it
        let values = b.func.dfg.num_values();
        assert_eq!(b.use_var(y), y0);
        assert_eq!(b.func.dfg.num_values(), values);
        (x0, y0, x1.unwrap(), then_bb, else_bb, read(b, x), read(b, y))
    });
    assert_eq!(phi(&func, seen(&func, x_read)), edges(vec![(then_bb, x1), (else_bb, x0)]));
    assert_eq!(seen(&func, y_read), y0);
}

#[test]
fn nested_conditions() {
    let [w, x, y, z] = [0u32, 1, 2, 3].map(Place::from);
    let (func, res) = build(|b| {
        let entry = b.current_block();
        let outer_cond = b.make_param(0u32.into());
        let inner_cond = b.make_param(1u32.into());
        let init = [2u32, 3, 4, 5].map(|param| b.make_param(param.into()));
        for (var, val) in [w, x, y].into_iter().zip(init) {
            b.def_var(var, val);
        }
        let mut inner = None;
        let mut y1 = None;
        let ((outer_then, ()), (outer_else, ())) = b.make_cond(outer_cond, |b, then| {
            if then {
                let mut assigned = None;
                let ((inner_then, ()), (inner_else, ())) = b.make_cond(inner_cond, |b, then| {
                    if !then {
                        // z has its first value here, at the entry of the function (as
                        // a place that is declared where it is used first), and the
                        // two are not assigned in the order of their numbers
                        b.def_var_at(z, init[3], entry);
                        let z1 = negate(b, z);
                        let x1 = negate(b, x);
                        assigned = Some((x1, z1));
                    }
                });
                // behind the inner one, inside the outer one
                assert_eq!(b.use_var(w), init[0]);
                assert_eq!(b.use_var(y), init[2]);
                let reads = [x, z].map(|var| read(b, var));
                inner = Some((inner_then, inner_else, assigned.unwrap(), reads));
            } else {
                y1 = Some(negate(b, y));
            }
        });
        assert_eq!(b.use_var(w), init[0]);
        let reads = [w, x, y, z].map(|var| read(b, var));
        (init, inner.unwrap(), y1.unwrap(), outer_then, outer_else, reads)
    });
    let (init, (inner_then, inner_else, (x1, z1), inner_reads), y1, outer_then, outer_else, reads) =
        res;
    let [w0, x0, y0, z0] = init;
    let [x_inner, z_inner] = inner_reads.map(|read| seen(&func, read));
    let [w_end, x_end, y_end, z_end] = reads.map(|read| seen(&func, read));

    assert_eq!(phi(&func, x_inner), edges(vec![(inner_then, x0), (inner_else, x1)]));
    assert_eq!(phi(&func, z_inner), edges(vec![(inner_then, z0), (inner_else, z1)]));

    assert_eq!(w_end, w0);
    assert_eq!(phi(&func, x_end), edges(vec![(outer_then, x_inner), (outer_else, x0)]));
    assert_eq!(phi(&func, y_end), edges(vec![(outer_then, y0), (outer_else, y1)]));
    assert_eq!(phi(&func, z_end), edges(vec![(outer_then, z_inner), (outer_else, z0)]));
}

/// The number of values of a function with `vars` variables that are read at its end, and
/// in front of that `conds` conditional statements, one after the other, none of which
/// assigns one of them.
fn conditions_size(vars: u32, conds: u32) -> usize {
    let (func, ()) = build(|b| {
        let cond = b.make_param(0u32.into());
        let counter = Place::from(vars);
        for var in 0..=vars {
            let val = b.make_param((var + 1).into());
            b.def_var(var.into(), val);
        }
        for _ in 0..conds {
            b.make_cond(cond, |b, then| {
                if then {
                    negate(b, counter);
                }
            });
        }
        for var in 0..=vars {
            read(b, var.into());
        }
    });
    func.dfg.num_values()
}

/// Without `FunctionBuilder::declare_bypass_except` every variable took one value for
/// every conditional statement between its assignment and the place where it is read.
#[test]
fn conditions_are_linear() {
    let few = conditions_size(40, 40);
    let more_vars = conditions_size(160, 40);
    let more_conds = conditions_size(40, 160);
    let both = conditions_size(160, 160);
    assert!(
        both + few <= more_vars + more_conds,
        "{few} values with 40 variables and 40 conditions, {more_vars} with 160 variables, \
         {more_conds} with 160 conditions, {both} with 160 of both"
    );
}
