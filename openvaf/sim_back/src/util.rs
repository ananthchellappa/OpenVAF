//! various utilities used in this crate

use bitset::BitSet;
use hir_lower::{CallBackKind, HirInterner};
use mir::builder::InstBuilder;
use mir::cursor::{Cursor, FuncCursor};
use mir::{strip_optbarrier, FuncRef, Function, Inst, InstructionData, Value, ValueDef, F_ZERO};
use typed_indexmap::TiSet;

pub fn strip_optbarrier_if_const(func: impl AsRef<Function>, val: Value) -> Value {
    let func = func.as_ref();
    let stripped = strip_optbarrier(func, val);
    if func.dfg.value_def(stripped).as_const().is_some() {
        stripped
    } else {
        val
    }
}

pub fn is_op_dependent(
    func: impl AsRef<Function>,
    val: Value,
    op_dependent_insts: &BitSet<Inst>,
    intern: &HirInterner,
) -> bool {
    let func = func.as_ref();
    let param = |val| match func.dfg.value_def(val) {
        ValueDef::Param(param) => intern.params.get_index(param).unwrap().0.op_dependent(),
        _ => false,
    };
    match func.dfg.value_def(val) {
        ValueDef::Result(inst, _) => inst_op_dependent(func, op_dependent_insts, inst, &param),
        _ => param(val),
    }
}

/// Whether the instruction `inst` depends on the operating point.
///
/// `known` is what was worked out for the instructions that the function had at the time.
/// The topology adds instructions afterwards (the copy of a chain of operations that is the
/// dimension of an operator, the negated unknown of an equation) and asks about those as
/// well: they lie behind the end of `known`. Reading the set there stopped the compiler
/// where the instruction was behind its last word (a function of 64 instructions, or of a
/// multiple of 64, and the second instruction that was added), and read a bit that nothing
/// had set everywhere else: "does not depend".
///
/// An instruction that was added depends on the operating point where one of its arguments
/// does (`other` says so for an argument that is no result of an instruction). A phi that
/// was added also does where a phi that was in its block before does: that is the case in
/// which the choice between the edges depends on the operating point.
pub fn inst_op_dependent(
    func: &Function,
    known: &BitSet<Inst>,
    inst: Inst,
    other: &dyn Fn(Value) -> bool,
) -> bool {
    fn walk(
        func: &Function,
        known: &BitSet<Inst>,
        inst: Inst,
        other: &dyn Fn(Value) -> bool,
        seen: &mut Vec<Inst>,
    ) -> bool {
        if usize::from(inst) < known.domain_size() {
            return known.contains(inst);
        }
        // a phi that was added can read itself, through the other instructions
        if seen.contains(&inst) {
            return false;
        }
        seen.push(inst);
        for &arg in func.dfg.instr_args(inst) {
            let dependent = match func.dfg.value_def(arg) {
                ValueDef::Result(def, _) => walk(func, known, def, other, seen),
                ValueDef::Invalid => false,
                _ => other(arg),
            };
            if dependent {
                return true;
            }
        }
        if func.dfg.insts[inst].is_phi() {
            if let Some(block) = func.layout.inst_block(inst) {
                for phi in func.layout.block_insts(block) {
                    if !func.dfg.insts[phi].is_phi() {
                        break;
                    }
                    if usize::from(phi) < known.domain_size() && known.contains(phi) {
                        return true;
                    }
                }
            }
        }
        false
    }
    walk(func, known, inst, other, &mut Vec::new())
}

pub fn update_optbarrier(
    func: &mut Function,
    val: &mut Value,
    update: impl FnOnce(Value, &mut FuncCursor) -> Value,
) {
    if let Some(inst) = func.dfg.value_def(*val).inst() {
        let mut arg = func.dfg.instr_args(inst)[0];
        arg = update(arg, &mut FuncCursor::new(func).at_inst(inst));
        func.dfg.replace(inst).optbarrier(arg);
    } else {
        let mut cursor = FuncCursor::new(&mut *func).at_exit();
        *val = update(*val, &mut cursor);
        *val = cursor.ins().ensure_optbarrier(*val)
    }
}

pub fn add(cursor: &mut FuncCursor, dst: &mut Value, val: Value, negate: bool) {
    // Create MIR instruction that takes the destination value and adds or subtracts val.
    // Returns the resulting value produced by fadd/fsub.
    // Sets dst to this new value.
    match (*dst, val) {
        // val is zero, nothing to do
        (_, F_ZERO) => (),
        // dst is zero, negate val by creating "fneg val"
        (F_ZERO, _) if negate => *dst = cursor.ins().fneg(val),
        // dst is zero, no negate, create optbarrier
        // If not a node with only a voltage noise contribution will produce a singular Jacobian
        // The KCL entry of the node in the Jacobian will be missing the branch current contribution
        // (F_ZERO, _) => *dst = val,
        (F_ZERO, _) => *dst = cursor.ins().optbarrier(val),
        // negate, create "fsub dst, val"
        (old, _) if negate => *dst = cursor.ins().fsub(old, val),
        // do not negate, create "fadd dst, val"
        (old, _) => *dst = cursor.ins().fadd(old, val),
    }
}

#[cfg(test)]
mod tests {
    use bitset::BitSet;
    use mir::builder::InstBuilder;
    use mir::cursor::{Cursor, FuncCursor};
    use mir::{Block, Function, Inst, Value};
    use mir_reader::parse_function;

    use super::inst_op_dependent;

    /// `v20` and the phi `v22` depend on the operating point, `v21` and the phi `v23` (in a
    /// block of its own) do not. `more` instructions without a use are in front of them.
    fn function(more: usize) -> (Function, BitSet<Inst>) {
        let mut raw = "function %bar(v10, v11, v12) {\nblock0:\n".to_owned();
        for k in 0..more {
            raw.push_str(&format!("    v{} = fmul v11, v11\n", 100 + k));
        }
        raw.push_str(
            "    v20 = fadd v10, v11
    v21 = fmul v11, v11
    br v12, block1, block2
block1:
    jmp block3
block2:
    jmp block3
block3:
    v22 = phi [v20, block1], [v21, block2]
    jmp block4
block4:
    br v12, block5, block6
block5:
    jmp block7
block6:
    jmp block7
block7:
    v23 = phi [v21, block5], [v21, block6]
}
",
        );
        let (func, _) = parse_function(&raw).unwrap();
        let mut known = BitSet::new_empty(func.dfg.num_insts());
        for val in [20u32, 22] {
            known.insert(func.dfg.value_def(Value::from(val)).unwrap_inst());
        }
        (func, known)
    }

    /// What is asked about an instruction that was added after the set was made: with 11
    /// instructions in the set (the instruction is behind its end and inside its last word)
    /// and with 64 (behind its last word, where reading the set stops the program).
    #[test]
    fn instruction_behind_the_end_of_the_set() {
        for more in [0, 53] {
            let (mut func, known) = function(more);
            assert_eq!(known.domain_size(), 11 + more);
            let v = |val: u32| Value::from(val);
            let block = |block: u32| Block::from(block);
            let last = |func: &Function, block: Block| func.layout.last_inst(block).unwrap();

            let at = last(&func, block(7));
            let mut cursor = FuncCursor::new(&mut func).after_inst(at);
            let of_dependent = cursor.ins().fneg(v(20));
            let of_independent = cursor.ins().fneg(v(21));
            let of_parameter = cursor.ins().fneg(v(11));
            let of_both = cursor.ins().fadd(of_independent, of_dependent);
            let of_neither = cursor.ins().fadd(of_independent, of_independent);
            let of_phi = cursor.ins().fneg(v(22));
            // a phi of two values that do not depend, beside a phi that depends: the choice
            // between the edges depends
            let at = func.dfg.value_def(v(22)).unwrap_inst();
            let beside_dependent = FuncCursor::new(&mut func)
                .after_inst(at)
                .ins()
                .phi(&[(block(1), v(21)), (block(2), v(21))]);
            let at = func.dfg.value_def(v(23)).unwrap_inst();
            let beside_independent = FuncCursor::new(&mut func)
                .after_inst(at)
                .ins()
                .phi(&[(block(5), v(21)), (block(6), v(21))]);

            let ask = |val: Value, parameter: bool| {
                let inst = func.dfg.value_def(val).unwrap_inst();
                inst_op_dependent(&func, &known, inst, &|val| parameter && val == v(11))
            };
            // the instructions that the set knows
            assert!(ask(v(20), false));
            assert!(!ask(v(21), false));
            assert!(ask(v(22), false));
            assert!(!ask(v(23), false));
            // the ones that were added
            for val in [of_dependent, of_independent, of_parameter, beside_dependent] {
                assert!(usize::from(func.dfg.value_def(val).unwrap_inst()) >= known.domain_size());
            }
            assert!(ask(of_dependent, false), "{more}");
            assert!(!ask(of_independent, false), "{more}");
            assert!(!ask(of_parameter, false), "{more}");
            assert!(ask(of_parameter, true), "{more}");
            assert!(ask(of_both, false), "{more}");
            assert!(!ask(of_neither, false), "{more}");
            assert!(ask(of_phi, false), "{more}");
            assert!(ask(beside_dependent, false), "{more}");
            assert!(!ask(beside_independent, false), "{more}");
        }
    }
}

/// How the instructions that use a value depend on it, for a value that is zero in every
/// large signal analysis: the value of a noise source, the potential of a net that carries
/// nothing but noise.
pub struct Readers {
    /// The instructions that read the value through operations alone, and not through the
    /// result of a function
    pub direct: BitSet<Inst>,
    /// The instructions that read it through a `ddx`: the derivative of a value with the
    /// source in it has the source in it (`ddx(white_noise(4.0) * V(a), V(a))` is
    /// `white_noise(4.0)`).
    pub derived: BitSet<Inst>,
}

impl Readers {
    /// `uses` are the instructions that depend on the value, each before the ones whose
    /// results it reads, and `is_source` says whether a value is the one asked about.
    ///
    /// The result of any other function has nothing of the source in it: its arguments are
    /// read at the operating point, where the source is zero (the power of a second noise
    /// source, an argument of `$limit`). An instruction that reads the source through such
    /// a result alone is in neither set. The time derivative is no such function: it stands
    /// for an operation on its argument.
    pub fn new(
        func: &Function,
        callbacks: &TiSet<FuncRef, CallBackKind>,
        uses: &[Inst],
        is_source: &dyn Fn(Value) -> bool,
    ) -> Readers {
        let mut direct = BitSet::new_empty(func.dfg.num_insts());
        let mut derived = BitSet::new_empty(func.dfg.num_insts());
        // a phi can read a value that stands behind it: until nothing is added
        loop {
            let mut changed = false;
            for &inst in uses.iter().rev() {
                let mut reads_direct = false;
                let mut reads_derived = false;
                for &arg in func.dfg.instr_args(inst) {
                    if is_source(arg) {
                        reads_direct = true;
                    } else if let Some(def) = func.dfg.value_def(arg).inst() {
                        reads_direct |= direct.contains(def);
                        reads_derived |= derived.contains(def);
                    }
                }
                let (is_direct, is_derived) = match func.dfg.insts[inst] {
                    InstructionData::Call { func_ref, .. } => match callbacks[func_ref] {
                        CallBackKind::Derivative(_) | CallBackKind::NodeDerivative(_) => {
                            (false, reads_direct || reads_derived)
                        }
                        CallBackKind::TimeDerivative => (reads_direct, reads_derived),
                        _ => (false, false),
                    },
                    _ => (reads_direct, reads_derived),
                };
                if is_direct {
                    changed |= direct.insert(inst);
                }
                if is_derived {
                    changed |= derived.insert(inst);
                }
            }
            if !changed {
                break;
            }
        }
        Readers { direct, derived }
    }
}
