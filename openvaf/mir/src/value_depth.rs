//! The longest chain of values of a function

use typed_index_collections::TiVec;

use crate::{Function, Value};

impl Function {
    /// The number of links of the longest chain of values of this function, where the
    /// result of an instruction is one link further than the furthest of its operands
    /// (a phi is an instruction like any other). `x = x + 1.0;` a thousand times is a
    /// chain of a thousand links, and so is one sum of a thousand terms.
    ///
    /// The instructions are read once, in the order of the layout: an operand that is
    /// the result of an instruction further down (such as the value that the body of a
    /// loop gives the head of the loop) counts as a parameter does, not at all.
    pub fn value_depth(&self) -> usize {
        let mut depth: TiVec<Value, u32> = vec![0; self.dfg.num_values()].into();
        let mut longest = 0;
        for block in self.layout.blocks() {
            for inst in self.layout.block_insts(block) {
                let operands = self.dfg.instr_args(inst).iter().map(|&arg| depth[arg]);
                let links = operands.max().unwrap_or(0) + 1;
                for &result in self.dfg.inst_results(inst) {
                    depth[result] = links;
                    longest = longest.max(links);
                }
            }
        }
        longest as usize
    }
}

#[cfg(test)]
mod tests {
    use crate::builder::InstBuilder;
    use crate::cursor::{Cursor, FuncCursor};
    use crate::Function;

    #[test]
    fn value_depth_of_a_chain() {
        // an empty function, and one with a parameter and a constant and nothing else
        assert_eq!(Function::new().value_depth(), 0);
        let mut func = Function::new();
        let block = func.layout.append_new_block();
        let param = func.dfg.make_param(0u32.into());
        let one = func.dfg.f64const(1.0);
        assert_eq!(func.value_depth(), 0);

        // 1,000 additions, each to the sum before it
        let mut cursor = FuncCursor::new(&mut func).at_bottom(block);
        let mut sum = param;
        for _ in 0..1000 {
            sum = cursor.ins().fadd(sum, one);
        }
        assert_eq!(func.value_depth(), 1000);
        // 1,000 more that do not make the chain longer: each reads the parameter
        let mut cursor = FuncCursor::new(&mut func).at_bottom(block);
        for _ in 0..1000 {
            cursor.ins().fadd(param, one);
        }
        cursor.ins().exit();
        assert_eq!(func.value_depth(), 1000);

        // a phi counts: the sum, one more in a block of its own, the phi, one more
        let mut func = Function::new();
        let blocks = [(); 3].map(|_| func.layout.append_new_block());
        let param = func.dfg.make_param(0u32.into());
        let cond = func.dfg.make_param(1u32.into());
        let one = func.dfg.f64const(1.0);
        let mut cursor = FuncCursor::new(&mut func).at_bottom(blocks[0]);
        let first = cursor.ins().fadd(param, one);
        cursor.ins().br(cond, blocks[1], blocks[2]);
        cursor.goto_bottom(blocks[1]);
        let second = cursor.ins().fadd(first, one);
        cursor.ins().jump(blocks[2]);
        cursor.goto_bottom(blocks[2]);
        let phi = cursor.ins().phi(&[(blocks[0], first), (blocks[1], second)]);
        cursor.ins().fadd(phi, one);
        cursor.ins().exit();
        assert_eq!(func.value_depth(), 4);

        // a loop ends: the phi at its head reads a value of its body, which stands
        // behind it and does not count; the sum, the phi, one more
        let mut func = Function::new();
        let blocks = [(); 4].map(|_| func.layout.append_new_block());
        let param = func.dfg.make_param(0u32.into());
        let cond = func.dfg.make_param(1u32.into());
        let one = func.dfg.f64const(1.0);
        let mut cursor = FuncCursor::new(&mut func).at_bottom(blocks[0]);
        let first = cursor.ins().fadd(param, one);
        cursor.ins().jump(blocks[1]);
        cursor.goto_bottom(blocks[2]);
        let in_body = cursor.ins().fadd(one, one);
        cursor.ins().jump(blocks[1]);
        cursor.goto_bottom(blocks[1]);
        let phi = cursor.ins().phi(&[(blocks[0], first), (blocks[2], in_body)]);
        cursor.ins().br_loop(cond, blocks[2], blocks[3]);
        let add = cursor.func.layout.first_inst(blocks[2]).unwrap();
        cursor.func.dfg.replace(add).fadd(phi, one);
        cursor.goto_bottom(blocks[3]);
        cursor.ins().fadd(phi, one);
        cursor.ins().exit();
        assert_eq!(func.value_depth(), 3);
    }
}
