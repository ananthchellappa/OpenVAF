//! A SSA-building API that handles incomplete CFGs.
//!
//! The algorithm is based upon Braun M., Buchwald S., Hack S., Leißa R., Mallon C.,
//! Zwinkau A. (2013) Simple and Efficient Construction of Static Single Assignment Form.
//! In: Jhala R., De Bosschere K. (eds) Compiler Construction. CC 2013.
//! Lecture Notes in Computer Science, vol 7791. Springer, Berlin, Heidelberg
//!
//! <https://link.springer.com/content/pdf/10.1007/978-3-642-37051-9_6.pdf>

use std::{iter, slice};

use bforest::Map;
use bitset::HybridBitSet;
use mir::builder::InstBuilderBase;
use mir::cursor::{Cursor, FuncCursor};
pub(crate) use mir::ControlFlowGraph as CompleteCfg;
use mir::{Block, Function, PhiNode, Value, ValueList, GRAVESTONE};
use rustc_hash::FxHashMap;
use smallvec::SmallVec;
use stdx::iter::zip;
use stdx::packed_option::PackedOption;
use typed_index_collections::TiVec;

use crate::Place;

/// The key of the definition of `var` in `block` in `SSABuilder::variables`.
fn var_def_key(var: Place, block: Block) -> u64 {
    u64::from(u32::from(var)) << 32 | u64::from(u32::from(block))
}

pub(crate) trait ControlFlowGraph {
    type Predecessors<'a>: Iterator<Item = Block> + 'a
    where
        Self: 'a;
    type PredecessorsRev<'a>: Iterator<Item = Block> + 'a
    where
        Self: 'a;
    const NEEDS_TAG: bool;
    fn predecessors(&self, bb: Block) -> Self::Predecessors<'_>;
    fn has_single_predecessor(&self, bb: Block) -> bool;
    fn predecessors_rev(&self, bb: Block) -> Self::PredecessorsRev<'_>;
    fn sealed(&self, bb: Block) -> bool;
    fn push_undef_phis(&mut self, bb: Block, var: Place, val: Value);
    /// The block in which the variable `var`, which is not defined in `bb`, has the value
    /// that it has in `bb` (see `SSABuilder::declare_bypass` and
    /// `SSABuilder::declare_bypass_except`), if one was declared for it.
    fn bypass(&self, _bb: Block, _var: Place) -> Option<Block> {
        None
    }
}

impl<'c> ControlFlowGraph for &'c CompleteCfg {
    type Predecessors<'a>
        = mir::flowgraph::PredecessorIter<'a>
    where
        'c: 'a;
    type PredecessorsRev<'a>
        = mir::flowgraph::PredecessorRevIter<'a>
    where
        'c: 'a;

    const NEEDS_TAG: bool = false;
    fn predecessors(&self, bb: Block) -> Self::Predecessors<'_> {
        self.pred_iter(bb)
    }

    fn has_single_predecessor(&self, bb: Block) -> bool {
        self.single_predecessor(bb).is_some()
    }

    fn predecessors_rev(&self, bb: Block) -> Self::PredecessorsRev<'_> {
        self.pred_rev_iter(bb)
    }

    fn sealed(&self, _bb: Block) -> bool {
        true
    }

    fn push_undef_phis(&mut self, _bb: Block, _var: Place, _val: Value) {
        unreachable!("all blocks are sealed")
    }
}
/// Structure containing the data relevant the construction of SSA for a given function.
///
/// The parameter struct `Variable` corresponds to the way variables are represented in the
/// non-SSA language you're translating from.
///
/// The SSA building relies on information about the variables used and defined.
///
/// This SSA building module allows you to def and use variables on the fly while you are
/// constructing the CFG, no need for a separate SSA pass after the CFG is completed.
///
/// A basic block is said _filled_ if all the instruction that it contains have been translated,
/// and it is said _sealed_ if all of its predecessors have been declared. Only filled predecessors
/// can be declared.
pub(crate) struct SSABuilder<Blocks> {
    /// Records for every variable and for every relevant block, the last definition of
    /// the variable in the block.
    ///
    /// The key is `var_def_key(variable, block)`. A table for each variable with an entry
    /// for each block takes the product of the two: an array of 10 000 elements is 10 000
    /// variables in a function of some 100 000 blocks.
    variables: FxHashMap<u64, Value>,

    /// Records the position of the basic blocks and the list of values used but not defined in the
    /// block.
    cfg: Blocks,
    // visited: BitSet<Block>,
    /// Call stack for use in the `use_var`/`predecessors_lookup` state machine.
    calls: Vec<Call>,
    /// Result stack for use in the `use_var`/`predecessors_lookup` state machine.
    results: Vec<Value>,
}

impl<'a> SSABuilder<&'a CompleteCfg> {
    /// Allocate a new blank SSA builder struct. Use the API function to interact with the struct.
    pub fn new(cfg: &'a CompleteCfg) -> Self {
        Self { variables: FxHashMap::default(), cfg, calls: Vec::new(), results: Vec::new() }
    }

    /// Clears a `SSABuilder` from all its data, letting it in a pristine state without
    /// deallocating memory.
    pub fn clear(&mut self) {
        self.variables.clear();
        debug_assert!(self.calls.is_empty());
        debug_assert!(self.results.is_empty());
    }
}

impl SSABuilder<IncompleteCfg> {
    /// Allocate a new blank SSA builder struct. Use the API function to interact with the struct.
    pub fn new() -> Self {
        Self {
            variables: FxHashMap::default(),
            cfg: IncompleteCfg { blocks: TiVec::new() },
            calls: Vec::new(),
            results: Vec::new(),
        }
    }

    /// Clears a `SSABuilder` from all its data, letting it in a pristine state without
    /// deallocating memory.
    pub fn clear(&mut self) {
        self.variables.clear();
        self.cfg.blocks.clear();
        debug_assert!(self.calls.is_empty());
        debug_assert!(self.results.is_empty());
    }

    /// Tests whether an `SSABuilder` is in a cleared state.
    pub fn is_empty(&self) -> bool {
        self.variables.is_empty()
            && self.cfg.blocks.is_empty()
            && self.calls.is_empty()
            && self.results.is_empty()
    }

    /// Declares a new basic block to construct corresponding data for SSA construction.
    /// No predecessors are declared here and the block is not sealed.
    /// Predecessors have to be added with `declare_block_predecessor`.
    pub fn declare_block(&mut self) {
        self.cfg.blocks.push(SSABlockData {
            predecessors: SmallVec::new(),
            sealed: false,
            undef_phis: Vec::new(),
            bypass: None.into(),
            bypass_except: Box::default(),
        })
    }

    /// Declares that every way to `block` leads through the end of `entry`, and that no
    /// variable is defined on any of them after `entry` and before `block`.
    ///
    /// A variable that is not defined in `block` then has the value there that it has at
    /// the end of `entry`, and that is where it is looked up: the blocks between the two
    /// are not visited. Without this the lookup goes through all of them and makes a
    /// value in each block that has more than one predecessor, for each variable that
    /// is looked up. Between the two blocks there can be as many blocks as an array has
    /// elements (the search for the element that an index selects), and the variables
    /// are the elements of every array of the module.
    pub fn declare_bypass(&mut self, block: Block, entry: Block) {
        debug_assert_ne!(block, entry);
        self.cfg.blocks[block].bypass = entry.into();
    }

    /// Declares that every way to `block` leads through the end of `entry`, and that no
    /// variable but those of `defined` (in ascending order) is defined on any of them
    /// after `entry` and before `block`.
    ///
    /// As [`declare_bypass`](Self::declare_bypass), for every variable that is not one of
    /// `defined`: one of those is looked up through the predecessors of `block` as it is
    /// without this. That is a conditional statement: `entry` ends with its condition,
    /// `block` is where its branches meet, and `defined` is what the branches assign. A
    /// variable that neither branch assigns has behind the statement the value that it
    /// has in front of it. Without this the lookup makes a value in `block` for it, looks
    /// it up through both branches, finds the same value twice and drops the one it made:
    /// one value for every variable that is read behind every conditional statement
    /// between its assignment and the place where it is read. A module with many
    /// variables and many conditional statements had a thousand times more values than
    /// instructions.
    pub fn declare_bypass_except(&mut self, block: Block, entry: Block, defined: Box<[Place]>) {
        debug_assert_ne!(block, entry);
        debug_assert!(defined.windows(2).all(|pair| pair[0] < pair[1]));
        self.cfg.blocks[block].bypass = entry.into();
        self.cfg.blocks[block].bypass_except = defined;
    }

    /// Declares a new predecessor for a `Block`
    ///
    /// The precedent `Block` must be filled before added as predecessor.
    /// Note that you must provide no jump arguments to the branch
    /// instruction when you create it since `SSABuilder` will fill them for you.
    ///
    /// Callers are expected to avoid adding the same predecessor more than once in the case
    /// of a jump table.
    pub fn declare_block_predecessor(&mut self, block: Block, pred: Block) {
        debug_assert!(!self.is_sealed(block));
        self.cfg.blocks[block].add_predecessor(pred)
    }

    ///// Remove a previously declared Block predecessor
    /////
    ///// Note: use only when you know what you are doing, this might break the SSA building problem
    //pub fn remove_block_predecessor(&mut self, block: Block) {
    //    debug_assert!(!self.is_sealed(block));
    //    self.ssa_blocks[block].remove_predecessor(block);
    //}

    /// Completes the global value numbering for a `Block`, all of its predecessors having been
    /// already sealed.
    ///
    /// This method modifies the function's `Layout` by adding arguments to the `Block`s to
    /// take into account the Phi function placed by the SSA algorithm.
    pub fn seal_block(&mut self, block: Block, func: &mut Function) {
        self.seal_one_block(block, func);
    }

    /// Completes the global value numbering for all unsealed `Block`s in `func`.
    ///
    /// It's more efficient to seal `Block`s as soon as possible, during
    /// translation, but for frontends where this is impractical to do, this
    /// function can be used at the end of translating all blocks to ensure
    /// that everything is sealed.
    pub fn seal_all_blocks(&mut self, func: &mut Function) {
        // Seal all `Block`s currently in the function. This can entail splitting
        // and creation of new blocks, however such new blocks are sealed on
        // the fly, so we don't need to account for them here.
        for block in self.cfg.blocks.keys() {
            if !self.is_sealed(block) {
                self.seal_one_block(block, func);
            }
        }
    }

    /// Helper function for `seal_block` and
    /// `seal_all_blocks`.
    fn seal_one_block(&mut self, block: Block, func: &mut Function) {
        let block_data = &mut self.cfg.blocks[block];
        debug_assert!(!block_data.sealed, "Attempting to seal {} which is already sealed.", block);

        // Extract the undef_variables data from the block so that we
        // can iterate over it without borrowing the whole builder.
        let undef_vars = std::mem::take(&mut block_data.undef_phis);

        // For each undef var we look up values in the predecessors and create a block parameter
        // only if necessary.
        for (var, val) in undef_vars {
            self.predecessors_lookup(func, val, var, block);
        }
        self.mark_block_sealed(block);
    }

    /// Set the `sealed` flag for `block`.
    fn mark_block_sealed(&mut self, block: Block) {
        // Then we mark the block as sealed.
        let block_data = &mut self.cfg.blocks[block];
        debug_assert!(!block_data.sealed);
        debug_assert!(block_data.undef_phis.is_empty());
        block_data.sealed = true;

        // We could call data.predecessors.shrink_to_fit() here, if
        // important, because no further predecessors will be added
        // to this block.
    }
    /// Returns whether the given Block has any predecessor or not.
    pub fn has_any_predecessors(&self, block: Block) -> bool {
        !self.cfg.blocks[block].predecessors.is_empty()
    }
}

impl Default for SSABuilder<IncompleteCfg> {
    fn default() -> Self {
        Self::new()
    }
}

/// Small enum used for clarity in some functions.
#[derive(Debug)]
enum ZeroOneOrMore<T> {
    Zero,
    One(T),
    More,
}

#[derive(Debug)]
/// States for the `use_var`/`predecessors_lookup` state machine.
enum Call {
    UseVar(Block),
    FinishSealedOnePredecessor(Block),
    FinishPredecessorsLookup(Value, Block),
}

/// The following methods are the API of the SSA builder. Here is how it should be used when
/// translating to MIR:
///
/// - for each basic block, create a corresponding data for SSA construction with `declare_block`;
///
/// - while traversing a basic block and translating instruction, use `def_var` and `use_var`
///   to record definitions and uses of variables, these methods will give you the corresponding
///   SSA values;
///
/// - when all the instructions in a basic block have translated, the block is said _filled_ and
///   only then you can add it as a predecessor to other blocks with `declare_block_predecessor`;
///
/// - when you have constructed all the predecessor to a basic block,
///   call `seal_block` on it with the `Function` that you are building.
///
/// This API will give you the correct SSA values to use as arguments of your instructions,
/// as well as modify the jump instruction and `Block` parameters to account for the SSA
/// Phi functions.
///
impl<C: ControlFlowGraph> SSABuilder<C> {
    /// Declares a new definition of a variable in a given basic block.
    /// The SSA value is passed as an argument because it should be created with
    /// `ir::DataFlowGraph::append_result`.
    pub fn def_var(&mut self, var: Place, val: Value, block: Block) {
        self.variables.insert(var_def_key(var, block), val);
    }

    /// Declares a use of a variable in a given basic block. Returns the SSA value corresponding
    /// to the current SSA definition of this variable and a list of newly created Blocks that
    /// are the results of critical edge splitting for `br_table` with arguments.
    ///
    /// If the variable has never been defined in this blocks or recursively in its predecessors,
    /// this method will silently create an initializer that might contain invalid data. You are
    /// responsible for making sure that you initialize your variables.
    pub fn use_var(&mut self, func: &mut Function, var: Place, block: Block) -> Value {
        // First, try Local Value Numbering (Algorithm 1 in the paper).
        // If the variable already has a known Value in this block, use that.
        if let Some(&val) = self.variables.get(&var_def_key(var, block)) {
            return val;
        }

        // Otherwise, use Global Value Numbering (Algorithm 2 in the paper).
        // This resolves the Value with respect to its predecessors.
        debug_assert!(self.calls.is_empty());
        debug_assert!(self.results.is_empty());

        // Prepare the 'calls' and 'results' stacks for the state machine.
        self.use_var_nonlocal(func, var, block);

        self.run_state_machine(func, var)
    }

    /// There are two conditions for being able to optimize the lookup of a non local var:
    ///  * The block must have a single predecessor
    ///  * The block cannot be part of a predecessor loop
    ///
    /// To check for these conditions we perform a graph search over block predecessors
    /// marking visited blocks and aborting if we find a previously seen block.
    /// We stop the search if we find a block with multiple predecessors since the
    /// original algorithm can handle these cases.
    fn can_optimize_var_lookup(&mut self, block: Block, block_cnt: usize) -> bool {
        // Check that the initial block only has one predecessor. This is only a requirement
        // for the first block.
        if !self.cfg.has_single_predecessor(block) {
            return false;
        }

        let mut visited = HybridBitSet::new_empty();
        let mut current = block;
        loop {
            // We haven't found the original block and we have either reached the entry
            // block, or we found the end of this line of dead blocks, either way we are
            // safe to optimize this line of lookups.
            // We can stop the search here, the algorithm can handle these cases, even if they are
            // in an undefined island.
            if !self.cfg.has_single_predecessor(block) {
                return true;
            }

            if visited.contains(current) {
                return false;
            }

            let next = self.cfg.predecessors(block).next().unwrap();
            visited.insert(current, block_cnt);
            current = next;
        }
    }

    /// Resolve the minimal SSA Value of `var` in `block` by traversing predecessors.
    ///
    /// This function sets up state for `run_state_machine()` but does not execute it.
    fn use_var_nonlocal(&mut self, func: &mut Function, var: Place, block: Block) {
        if let Some(entry) = self.cfg.bypass(block, var) {
            // The variable is not defined between the end of `entry` and `block`: as with
            // one predecessor, no param is needed.
            self.calls.push(Call::FinishSealedOnePredecessor(block));
            self.calls.push(Call::UseVar(entry));
            return;
        }
        let optimize_var_lookup = self.can_optimize_var_lookup(block, func.layout.num_blocks());
        if self.cfg.sealed(block) {
            // Optimize the common case of one predecessor: no param needed.
            if optimize_var_lookup {
                let pred = self.cfg.predecessors(block).next().unwrap();
                self.calls.push(Call::FinishSealedOnePredecessor(block));
                self.calls.push(Call::UseVar(pred));
            } else {
                // Break potential cycles by eagerly adding a sentinel value
                let val = func.dfg.make_invalid_value();
                if C::NEEDS_TAG {
                    func.dfg.set_tag(val, Some(u32::from(var).into()));
                }

                // Define the operandless param added above to prevent lookup cycles.
                self.def_var(var, val, block);

                // Look up a use_var for each predecessor.
                self.begin_predecessors_lookup(val, block);
            }
        } else {
            let val = func.dfg.make_invalid_value();
            if C::NEEDS_TAG {
                func.dfg.set_tag(val, Some(u32::from(var).into()));
            }
            self.cfg.push_undef_phis(block, var, val);
            // Define the operandless param added above to prevent lookup cycles.
            self.def_var(var, val, block);

            // Nothing more can be known at this point.
            self.results.push(val);
        };
    }

    /// For blocks with a single predecessor, once we've determined the value,
    /// record a local def for it for future queries to find.
    fn finish_sealed_one_predecessor(&mut self, var: Place, block: Block) {
        let val = *self.results.last().unwrap();
        self.def_var(var, val, block);
    }

    /// Given the local SSA Value of a Variable in a Block, perform a recursive lookup on
    /// predecessors to determine if it is redundant with another Value earlier in the CFG.
    ///
    /// If such a Value exists and is redundant, the local Value is replaced by the
    /// corresponding non-local Value. If the original Value was a Block parameter,
    /// the parameter may be removed if redundant. Parameters are placed eagerly by callers
    /// to avoid infinite loops when looking up a Value for a Block that is in a CFG loop.
    ///
    /// Doing this lookup for each Value in each Block preserves SSA form during construction.
    ///
    /// Returns the chosen Value.
    ///
    /// ## Arguments
    ///
    /// `sentinel` is a dummy Block parameter inserted by `use_var_nonlocal()`.
    /// Its purpose is to allow detection of CFG cycles while traversing predecessors.
    ///
    /// The `sentinel: Value` and the `ty: Type` are describing the `var: Variable`
    /// that is being looked up.
    fn predecessors_lookup(
        &mut self,
        func: &mut Function,
        sentinel: Value,
        var: Place,
        block: Block,
    ) -> Value {
        debug_assert!(self.calls.is_empty());
        debug_assert!(self.results.is_empty());
        self.begin_predecessors_lookup(sentinel, block);
        self.run_state_machine(func, var)
    }

    /// Set up state for `run_state_machine()` to initiate non-local use lookups
    /// in all predecessors of `dest_block`, and arrange for a call to
    /// `finish_predecessors_lookup` once they complete.
    fn begin_predecessors_lookup(&mut self, sentinel: Value, dest_block: Block) {
        self.calls.push(Call::FinishPredecessorsLookup(sentinel, dest_block));
        // Iterate over the predecessors.
        let mut calls = std::mem::take(&mut self.calls);
        calls.extend(self.cfg.predecessors_rev(dest_block).map(Call::UseVar));
        self.calls = calls;
    }

    /// Examine the values from the predecessors and compute a result value, creating
    /// block parameters as needed.
    fn finish_predecessors_lookup(
        &mut self,
        func: &mut Function,
        sentinel: Value,
        dest_block: Block,
    ) {
        let mut pred_values: ZeroOneOrMore<Value> = ZeroOneOrMore::Zero;

        // Determine how many predecessors are yielding unique, non-temporary Values.
        let num_predecessors = self.cfg.predecessors(dest_block).count();
        for &pred_val in self.results.iter().rev().take(num_predecessors) {
            match pred_values {
                ZeroOneOrMore::Zero => {
                    if pred_val != sentinel {
                        pred_values = ZeroOneOrMore::One(pred_val);
                    }
                }
                ZeroOneOrMore::One(old_val) => {
                    if pred_val != sentinel && pred_val != old_val {
                        pred_values = ZeroOneOrMore::More;
                        break;
                    }
                }
                ZeroOneOrMore::More => {
                    break;
                }
            }
        }

        // Those predecessors' Values have been examined: pop all their results.

        let result_val = match pred_values {
            ZeroOneOrMore::Zero => {
                // The variable is used but never defined before. This is an irregularity in the
                // code, but rather than throwing an error we silently initialize the variable to
                // 0. This will have no effect since this situation happens in unreachable code.
                func.dfg.values.make_alias_at(GRAVESTONE, sentinel);
                GRAVESTONE
            }
            ZeroOneOrMore::One(mut pred_val) => {
                // Here all the predecessors use a single value to represent our variable
                // so we don't need to have it as a block argument.
                // We need to replace all the occurrences of val with pred_val but since
                // we can't afford a re-writing pass right now we just declare an alias.
                if sentinel == pred_val {
                    // Cycle detected. Break it by creating a GRAVESTONE
                    pred_val = GRAVESTONE;
                }

                func.dfg.values.make_alias_at(pred_val, sentinel);
                pred_val
            }
            ZeroOneOrMore::More => {
                // There is disagreement in the predecessors on which value to use so we have
                // to create a phi

                let mut args = ValueList::new();
                let mut blocks = Map::new();

                let vals = &self.results[self.results.len() - num_predecessors..];
                let iter =
                    zip(self.cfg.predecessors(dest_block), vals).map(|(pred_block, pred_val)| {
                        // We already did a full `use_var` above, so we can do just the fast path.
                        let i = args.push(*pred_val, &mut func.dfg.insts.value_lists) as u32;
                        (pred_block, i)
                    });

                blocks.insert_sorted_iter(iter, &mut func.dfg.phi_forest, &(), |old, it| {
                    debug_assert_eq!(old, None);
                    it
                });

                FuncCursor::new(func)
                    .at_first_insertion_point(dest_block)
                    .ins()
                    .with_result(sentinel)
                    .build(PhiNode { blocks, args }.into());

                sentinel
            }
        };

        self.results.truncate(self.results.len() - num_predecessors);
        self.results.push(result_val);
    }

    /// Returns `true` if and only if `seal_block` has been called on the argument.
    pub fn is_sealed(&self, block: Block) -> bool {
        self.cfg.sealed(block)
    }

    /// The main algorithm is naturally recursive: when there's a `use_var` in a
    /// block with no corresponding local defs, it recurses and performs a
    /// `use_var` in each predecessor. To avoid risking running out of callstack
    /// space, we keep an explicit stack and use a small state machine rather
    /// than literal recursion.
    fn run_state_machine(&mut self, func: &mut Function, var: Place) -> Value {
        // Process the calls scheduled in `self.calls` until it is empty.
        while let Some(call) = self.calls.pop() {
            match call {
                Call::UseVar(ssa_block) => {
                    // First we lookup for the current definition of the variable in this block
                    if let Some(&val) = self.variables.get(&var_def_key(var, ssa_block)) {
                        let val = func.dfg.resolve_alias(val);
                        self.results.push(val);
                        continue;
                    }
                    self.use_var_nonlocal(func, var, ssa_block);
                }
                Call::FinishSealedOnePredecessor(ssa_block) => {
                    self.finish_sealed_one_predecessor(var, ssa_block);
                }
                Call::FinishPredecessorsLookup(sentinel, dest_block) => {
                    self.finish_predecessors_lookup(func, sentinel, dest_block);
                }
            }
        }
        debug_assert_eq!(self.results.len(), 1);
        self.results.pop().unwrap()
    }
}

pub(crate) struct IncompleteCfg {
    blocks: TiVec<Block, SSABlockData>,
}

impl ControlFlowGraph for IncompleteCfg {
    type Predecessors<'a> = iter::Copied<slice::Iter<'a, Block>>;
    type PredecessorsRev<'a> = iter::Copied<iter::Rev<slice::Iter<'a, Block>>>;
    const NEEDS_TAG: bool = true;

    fn predecessors(&self, bb: Block) -> Self::Predecessors<'_> {
        self.blocks[bb].predecessors.iter().copied()
    }

    fn has_single_predecessor(&self, bb: Block) -> bool {
        self.blocks[bb].predecessors.len() == 1
    }

    fn predecessors_rev(&self, bb: Block) -> Self::PredecessorsRev<'_> {
        self.blocks[bb].predecessors.iter().rev().copied()
    }

    fn sealed(&self, bb: Block) -> bool {
        self.blocks[bb].sealed
    }

    fn push_undef_phis(&mut self, bb: Block, var: Place, val: Value) {
        self.blocks[bb].undef_phis.push((var, val));
    }

    fn bypass(&self, bb: Block, var: Place) -> Option<Block> {
        let entry = self.blocks[bb].bypass.expand()?;
        if self.blocks[bb].bypass_except.binary_search(&var).is_ok() {
            None
        } else {
            Some(entry)
        }
    }
}

#[derive(Clone, Default)]
struct SSABlockData {
    // The predecessors of the Block with the block and branch instruction.
    // The elements of this array MUST be kept in order.
    // Ideally only `add_predecessor` is used to modify it
    predecessors: SmallVec<[Block; 4]>,
    // A block is sealed if all of its predecessors have been declared.
    sealed: bool,
    // List of current phis for which an earlier def has not been found yet.
    undef_phis: Vec<(Place, Value)>,
    // The block in which the variables that are not defined in this block are looked
    // up (`SSABuilder::declare_bypass`).
    bypass: PackedOption<Block>,
    // The variables that are looked up through the predecessors all the same, in
    // ascending order (`SSABuilder::declare_bypass_except`).
    bypass_except: Box<[Place]>,
}

impl SSABlockData {
    fn add_predecessor(&mut self, new_pred: Block) {
        debug_assert!(!self.sealed, "sealed blocks cannot accept new predecessors");
        if let Some(i) = self.predecessors.iter().position(|&e| e >= new_pred) {
            debug_assert_ne!(self.predecessors[i], new_pred);
            self.predecessors.insert(i, new_pred);
        } else {
            // `elem` is larger than all existing elements.
            self.predecessors.push(new_pred);
        };
    }
}
