//! A simplified AST that only contains items.
//!
//! This is the primary IR used throughout `hir_def`. It is the input to the name resolution
//! algorithm
//!
//! One important purpose of this layer is to provide an "invalidation barrier" for incremental
//! computations: when typing inside an item body, the `ItemTree` of the modified file is typically
//! unaffected, so we don't have to recompute name resolution results or item data (see `data.rs`).
//!
//! In general, any item in the `ItemTree` stores its `AstId`, which allows mapping it back to its
//! surface syntax.

pub mod diagnostics;
mod lower;
pub mod ndatable;
mod pretty;

use std::fmt::Debug;
use std::hash::Hash;
use std::ops::Index;
use std::sync::Arc;

use ordered_float::OrderedFloat;

use ahash::AHashMap;
use arena::{Arena, Idx, IdxRange};
use basedb::{AstId, ErasedAstId, FileId};
use stdx::impl_from_typed;
use syntax::ast::{self, BlockStmt, NameRef};
use syntax::name::{AsIdent, Name};
use syntax::AstNode;
use syntax::ConstExprValue;
use typed_index_collections::TiVec;

use crate::db::HirDefDB;
use crate::genvar_expr;
use crate::{
    LocalDisciplineAttrId, LocalFunctionArgId, LocalNatureAttrId, LocalNodeId, Path, Type,
};

/// The item tree of a source file.
#[derive(Debug, Eq, PartialEq)]
pub struct ItemTree {
    pub top_level: Box<[RootItem]>,
    pub data: ItemTreeData,
    pub(crate) blocks: AHashMap<AstId<BlockStmt>, Block>,
    pub diagnostics: Vec<ItemTreeDiagnostic>,
}

/// Diagnostics produced while lowering the AST to the item tree (e.g. while
/// processing a bus/vectored-net width clause).
#[derive(Debug, Eq, PartialEq, Clone)]
pub enum ItemTreeDiagnostic {
    /// A `[msb:lsb]` width clause did not constant-fold to two integers; the
    /// declaration was treated as an ordinary (non-vectored) declaration
    /// instead. The range of a bus (a net or a port), of an array variable and of
    /// an array parameter is made of integer literals and integer operators.
    NonConstantBusWidth { ast_id: ErasedAstId, owner: RangeOwner },
    /// A branch with two vectors of different sizes as its terminals (`branch (a, b) br;`,
    /// `branch (a[0:2], b) br;`). A vector terminal goes with a scalar net or with a vector
    /// net of the same size (Verilog-AMS 2023, 3.12). `hi` and `lo` are the terminals: a
    /// bus as it is declared, or a part of a bus as it is written. Once for a declaration,
    /// whatever the number of its names.
    VectorBranchSizes { ast_id: ErasedAstId, hi: VectorTerminal, lo: VectorTerminal },
    /// The range on the name of a vector branch (`branch (a, b) br[0:2];`, Verilog-AMS
    /// 2023, Syntax 3-9: "branch_identifier [ range ]") has another number of indices than
    /// the branch has elements. The range names the elements, its leftmost index the
    /// element of the leftmost nets: it has one index for each. `range` is the range as it
    /// is written, `elements` the number of elements. For the name that has the range.
    VectorBranchRange { ast_id: ErasedAstId, name: Name, range: (i32, i32), elements: u32 },
    /// A range on the name of a branch that has no vector as a terminal: a branch between
    /// two scalar nets, from a scalar net to the ground, or of a scalar port (`branch (a[0],
    /// c) s[0:0];`). Only a vector branch has elements that a range names.
    ScalarBranchRange { ast_id: ErasedAstId, name: Name, range: (i32, i32) },
    /// A part of a bus as a terminal of a branch (`branch (a[0:p], c) br;`, Verilog-AMS
    /// 2023, Syntax 3-9: "net_identifier [ constant_range_expression ]") that is none:
    /// `why` is what is wrong with it. A part is what it is at the port of an instance,
    /// and what is wrong with it is said in the same words ([`BusPart`], [`NoBusPart`]).
    BranchPart { ast_id: ErasedAstId, why: NoBusPart },
    /// A terminal of a branch with more than one index (`branch (a[0][1], c) br;`): it is
    /// no net, a bit of a bus has one index ([`not_one_index`]). `text` is the terminal as
    /// it is written.
    BranchTerminalIndices { ast_id: ErasedAstId, text: String },
    /// A bus port that is declared with two ranges (`inout [0:3] a; electrical [3:0] a;`):
    /// "the range specification between the two declarations of a port shall be identical"
    /// (Verilog-AMS 2023, 6.5.2). The range is the same if its bounds have the same values.
    /// A `ground` declaration and a bus without a port direction declaration are not held
    /// against a range.
    /// `first` is the declaration that comes first and its range (`msb`, `lsb`), `ast_id`
    /// and `range` are those of the declaration that is reported. The bits of a bus are
    /// counted from the left of its range (the ports of an instance, the elements of a
    /// vector branch): with two ranges that would follow the order of the declarations.
    BusRanges {
        ast_id: ErasedAstId,
        name: Name,
        range: (i32, i32),
        first: ErasedAstId,
        first_range: (i32, i32),
    },
    /// A branch that is declared for a bit of a bus port (`branch (<bus[1]>) pb;`). A
    /// port branch is declared for a port: "port_branch_declaration ::= branch ( <
    /// port_identifier > ) list_of_branch_identifiers ;" (Syntax 3-9). `bit` is what
    /// stands between the angle brackets. (The branch of the bus port itself, `branch
    /// (<bus>) pb;`, is a vector branch, and `pb[1]` is the branch of that bit.)
    PortBranchOfBit { ast_id: ErasedAstId, bit: String },
    /// A `branch` declaration used a bit-select index that is no constant integer
    /// expression ("net_identifier [ constant_expression ]", Verilog-AMS 2023, Syntax
    /// 3-9): it has no value when the module is compiled (`genvar_expr::eval`).
    NonConstantBranchBitSelect { ast_id: ErasedAstId },
    /// A `branch` declaration used a bit-select index that is out of the
    /// bus's declared `[msb:lsb]` range.
    BranchBitSelectOutOfRange {
        ast_id: ErasedAstId,
        bus_name: Name,
        index: i32,
        msb: i32,
        lsb: i32,
    },
    /// An array variable with a range in front of the names and one behind a name (`real
    /// [0:1] x[0:2];`). The ranges of an array stand behind its name; the range in front
    /// was used.
    ArrayDimensions { ast_id: ErasedAstId, param: bool },
    /// An array variable with more than `MAX_ARRAY_LEN` elements (`param`: an array
    /// parameter with more than `MAX_ARRAY_PARAM_LEN`). It was declared as a single
    /// variable or parameter.
    ArrayTooLong { ast_id: ErasedAstId, len: u64, param: bool },
    /// The initial value of an array variable (`param`: the default of an array parameter)
    /// is not an assignment pattern `'{...}` (`found` is `None`) or the pattern has `found`
    /// values where the array has `expected` elements.
    ///
    /// For an array with more than one range (`rank`) this is about the pattern for its
    /// range `range` (0 is the first), which has `expected` elements: a value of the
    /// pattern for the range before it is no pattern, or it has `found` values.
    ArrayInit {
        ast_id: ErasedAstId,
        expected: u32,
        found: Option<u64>,
        param: bool,
        range: usize,
        rank: usize,
    },
    /// The count of a replication in the assignment pattern of a declaration
    /// (`'{count{...}}`, Verilog-AMS 2023, Syntax 4-2) is no positive integer that is known
    /// when the module is compiled.
    ReplicationCount { ast_id: ErasedAstId },
    /// An array parameter without a type: "A type of a parameter array shall be given in
    /// the declaration." (Verilog-AMS 2023, 3.4.4)
    ArrayParamNoType { ast_id: ErasedAstId },
    /// A parameter without a type and without a range whose default is an assignment
    /// pattern: `parameter c = '{1.0, 2.0};`. Only an array has such a value.
    ParamPatternNoRange { ast_id: ErasedAstId },
    /// An argument of an analog function with a range behind its direction (`input [0:1]
    /// a;`) whose declaration is no array with that range: `declared` is the range of the
    /// array that is declared, `None` if the argument is declared as a single variable or
    /// not at all.
    FunctionArgRange {
        ast_id: ErasedAstId,
        name: Name,
        range: (i32, i32),
        declared: Option<ArrayDims>,
    },
    /// A `[msb:lsb]` instance-array range on a module instantiation
    /// (`resistor r[0:3](...)`) did not constant-fold to two integer
    /// literals; the instantiation was treated as a single (non-arrayed)
    /// instance instead.
    NonConstantInstanceArrayWidth { ast_id: ErasedAstId },
}

impl Default for ItemTree {
    fn default() -> Self {
        Self {
            top_level: Default::default(),
            data: Default::default(),
            blocks: AHashMap::new(),
            diagnostics: Vec::new(),
        }
    }
}

impl ItemTree {
    pub(crate) fn file_item_tree_query(db: &dyn HirDefDB, file: FileId) -> Arc<ItemTree> {
        let syntax_tree = db.parse(file).tree();
        let ctx = lower::Ctx::new(db, file);
        let mut item_tree = ctx.lower_root_items(&syntax_tree);
        item_tree.shrink_to_fit();
        Arc::new(item_tree)
    }

    fn shrink_to_fit(&mut self) {
        let ItemTreeData {
            modules,
            disciplines,
            natures,
            nature_attrs,
            discipline_attrs,
            variables,
            parameters,
            alias_parameters,
            nets,
            ports,
            branches,
            functions,
            instantiations,
            named_events,
            genvars,
        } = &mut self.data;
        modules.shrink_to_fit();
        disciplines.shrink_to_fit();
        natures.shrink_to_fit();
        variables.shrink_to_fit();
        parameters.shrink_to_fit();
        alias_parameters.shrink_to_fit();
        nets.shrink_to_fit();
        ports.shrink_to_fit();
        ports.shrink_to_fit();
        branches.shrink_to_fit();
        functions.shrink_to_fit();
        instantiations.shrink_to_fit();
        named_events.shrink_to_fit();
        genvars.shrink_to_fit();
        nature_attrs.shrink_to_fit();
        discipline_attrs.shrink_to_fit();
    }

    pub fn block_scope(&self, block: AstId<BlockStmt>) -> &Block {
        &self.blocks[&block]
    }
}

#[derive(Default, Debug, Eq, PartialEq)]
pub struct ItemTreeData {
    pub modules: Arena<Module>,
    pub disciplines: Arena<Discipline>,
    pub natures: Arena<Nature>,
    pub nature_attrs: Arena<NatureAttr>,
    pub discipline_attrs: Arena<DisciplineAttr>,

    pub variables: Arena<Var>,
    pub parameters: Arena<Param>,
    pub alias_parameters: Arena<AliasParam>,
    pub nets: Arena<Net>,
    pub ports: Arena<Port>,
    pub branches: Arena<Branch>,
    pub functions: Arena<Function>,
    pub instantiations: Arena<Instantiation>,
    pub named_events: Arena<NamedEvent>,
    pub genvars: Arena<Genvar>,
}

/// Trait implemented by all item nodes in the item tree.
pub trait ItemTreeNode: Clone {
    type Source: AstNode;

    fn name(&self) -> &Name;

    fn ast_id(&self) -> AstId<Self::Source>;

    /// Looks up an instance of `Self` in an item tree.
    fn lookup(tree: &ItemTree, index: Idx<Self>) -> &Self;

    /// Downcasts a `ScopeItem` to a `FileItemTreeId` specific to this type.
    fn id_from_mod_item(mod_item: ScopeItem) -> Option<ItemTreeId<Self>>;

    /// Upcasts a `FileItemTreeId` to a generic `ScopeItem`.
    fn id_to_mod_item(id: ItemTreeId<Self>) -> ScopeItem;
}

pub type ItemTreeId<N> = Idx<N>;

#[derive(Debug, Copy, Clone, Eq, PartialEq, Hash)]
pub enum RootItem {
    Module(ItemTreeId<Module>),
    Nature(ItemTreeId<Nature>),
    Discipline(ItemTreeId<Discipline>),
}

impl_from_typed! (
    Module(ItemTreeId<Module>),
    Nature(ItemTreeId<Nature>),
    Discipline(ItemTreeId<Discipline>) for RootItem
);

#[derive(Debug, Copy, Clone, Eq, PartialEq, Hash)]
pub enum BlockScopeItem {
    Scope(AstId<BlockStmt>),
    Parameter(ItemTreeId<Param>),
    Variable(ItemTreeId<Var>),
}

impl_from_typed! (
    Scope(AstId<BlockStmt>),
    Parameter(ItemTreeId<Param>),
    Variable(ItemTreeId<Var>) for BlockScopeItem
);

macro_rules! item_tree_nodes {
    ( $( $typ:ident in $fld:ident -> $ast:ty ),+ $(,)? ) => {
        #[derive(Debug, Copy, Clone, Eq, PartialEq, Hash)]
        pub enum ScopeItem {
            $(
                $typ(ItemTreeId<$typ>),
            )+
        }

        $(
            impl From<ItemTreeId<$typ>> for ScopeItem {
                fn from(id: ItemTreeId<$typ>) -> ScopeItem {
                    ScopeItem::$typ(id)
                }
            }
        )+

        $(
            impl ItemTreeNode for $typ {
                type Source = $ast;


                fn name(&self) -> &Name {
                    &self.name
                }

                fn ast_id(&self) -> AstId<Self::Source> {
                    self.ast_id
                }


                fn lookup(tree: &ItemTree, index: Idx<Self>) -> &Self {
                    &tree.data.$fld[index]
                }

                fn id_from_mod_item(mod_item: ScopeItem) -> Option<ItemTreeId<Self>> {
                    if let ScopeItem::$typ(id) = mod_item {
                        Some(id)
                    } else {
                        None
                    }
                }

                fn id_to_mod_item(id: ItemTreeId<Self>) -> ScopeItem {
                    ScopeItem::$typ(id)
                }
            }

            impl Index<Idx<$typ>> for ItemTree {
                type Output = $typ;

                fn index(&self, index: Idx<$typ>) -> &Self::Output {
                    &self.data.$fld[index]
                }
            }
        )+
    };
}

item_tree_nodes! {
    Module in modules -> ast::ModuleDecl,
    Discipline in disciplines -> ast::DisciplineDecl,
    Nature in natures -> ast::NatureDecl,

    Var in variables -> ast::Var,
    Param in parameters -> ast::Param,
    AliasParam in alias_parameters -> ast::AliasParam,
    Net in nets -> ast::NetDecl,
    Port in ports -> ast::PortDecl,
    Branch in branches -> ast::BranchDecl,
    Function in functions -> ast::Function,
    NatureAttr in nature_attrs -> ast::NatureAttr,
    DisciplineAttr in discipline_attrs -> ast::DisciplineAttr,
    Instantiation in instantiations -> ast::Instantiation,
    NamedEvent in named_events -> ast::EventDecl,
    Genvar in genvars -> ast::GenvarDecl,
}

#[derive(Debug, Eq, PartialEq, Clone)]
pub struct Module {
    pub name: Name,
    pub nodes: TiVec<LocalNodeId, Node>,
    pub num_ports: u32,
    pub items: Vec<ModuleItem>,
    pub ast_id: AstId<ast::ModuleDecl>,
    /// Vectored-net ("bus") declarations in this module, used to resolve
    /// bit-select expressions (`bus[i]`) and to diagnose bare references to
    /// a bus without a bit-select.
    pub buses: Vec<BusDecl>,
    /// Array-variable declarations (`real [msb:lsb] x;`) at module body
    /// scope, used to resolve bit-select expressions (`x[i]`) the same way
    /// `buses` does for nets/ports. Kept as a separate list from `buses`
    /// (rather than merged in) purely so the two declaration kinds stay
    /// distinguishable in diagnostics/debugging, even though `BusDecl`
    /// itself is reused verbatim — see `Enhancement-4.md` §3.
    pub var_arrays: Vec<BusDecl>,
    /// The vector branches of the module (`branch (a, b) br;` with a bus as a terminal,
    /// Verilog-AMS 2023, 3.12), each with the range of its elements: "If the range of the
    /// vector branch is not specified then the indexing of the vector branch shall start
    /// at 0.", so `msb` is 0 and `lsb` is the number of elements less one. A range on the
    /// name of the branch (`branch (a, b) br[4:1];`) is that range: `msb` is the index of
    /// the element of the leftmost nets. Like a bus, a vector branch is declared element
    /// by element ([`Branch::elem`]) and its name itself is in no scope; this list is what
    /// an index is held against. Every index of a range is that of an element.
    ///
    /// The branch of a bus port (`branch (<a>) pa;`) is one of them: "A port branch is a
    /// vector branch if the port identifier is a vector port." (3.12.1)
    pub vector_branches: Vec<BusDecl>,
    /// The names of the branches of the module whose declaration was refused: by the
    /// parser, for a terminal that is none (a bit or a part outside its bus, a part of no
    /// bus, an index or a bound that is no constant) or for the range on the name (of the
    /// wrong size, no constant, on a scalar branch). The declaration is the error: a use of
    /// such a name in the analog block, with an index or without one, is no error of its
    /// own, whatever is declared with the name.
    pub refused_branches: Vec<Name>,
}

/// A vectored net/port declaration (e.g. `electrical [3:0] bus;`), or an
/// array-variable declaration (e.g. `real [0:4] x;`) — both share the same
/// shape (a base name plus an `[msb:lsb]` range expanding into independent
/// scalar entries), so the same record type is reused for both; see
/// `Module::buses` / `Module::var_arrays`.
#[derive(Debug, Eq, PartialEq, Clone)]
pub struct BusDecl {
    pub base_name: Name,
    pub msb: i32,
    pub lsb: i32,
    pub ast_id: ErasedAstId,
}

/// Synthesizes the scalar node name for bit `bit` of bus `base_name` (e.g. `"bus[3]"`).
pub fn bus_bit_name(base_name: &Name, bit: i32) -> Name {
    Name::resolve(&format!("{}[{}]", base_name, bit))
}

/// Parses a synthesized bus-bit name like `"bus[3]"` back into `("bus", 3)`.
pub(crate) fn parse_bus_bit_name(name: &Name) -> Option<(Name, i32)> {
    let s: &str = name;
    let open = s.rfind('[')?;
    if !s.ends_with(']') {
        return None;
    }
    let idx_str = &s[open + 1..s.len() - 1];
    let idx: i32 = idx_str.parse().ok()?;
    Some((Name::resolve(&s[..open]), idx))
}

/// A part of a bus (`a[1:2]`: "net_identifier [ constant_range_expression ]", Verilog-AMS
/// 2023, Syntax 3-9) as it is written, where it is a terminal of a branch and where it is
/// at the port of an instance. The standard has the syntax of a part and no sentence on
/// it. This is the rule for both places, and [`NoBusPart`] is what is said of a part that
/// is none:
///
/// - Its bounds are integers that are known when the module is compiled
///   ([`genvar_expr::eval_const`]): the nets of a module are fixed then. This is what
///   [`BusPart::new`] holds a part against.
/// - Its base is the name of a bus of the module and both of its bounds are bits of that
///   bus ([`BusPart::bus`]). That is a step of its own, because a branch is declared
///   before the buses of its module are known.
/// - Its nets are the bits from `left` to `right`, in the order that the part is written,
///   whatever the direction of the range of the bus: `a[2:1]` is `a[2]`, `a[1]`.
#[derive(Debug, Eq, PartialEq, Clone)]
pub struct BusPart {
    /// The part as it is written.
    pub text: String,
    /// The base as it is written.
    pub base: String,
    /// The name of the base. `None` for a base with a path (`x1.w[0:1]`), which names no
    /// bus of the module.
    pub name: Option<Name>,
    /// The bounds, in the order that they are written.
    pub left: i32,
    pub right: i32,
}

/// Why a part of a bus is none. Its text ([`std::fmt::Display`]) is the message, the same
/// one for a terminal of a branch and for the port of an instance.
#[derive(Debug, Eq, PartialEq, Clone)]
pub enum NoBusPart {
    /// A piece of the part is missing: the parser has reported that.
    Missing { text: String },
    /// A bound is no integer that is known when the module is compiled (`a[0:p]`).
    Bounds { text: String },
    /// The base is no bus of the module (`c[0:1]` with a scalar net `c`). `base` is the
    /// base as it is written.
    NotABus { text: String, base: String },
    /// A bound is no bit of the bus (`a[3:4]` with `electrical [0:3] a;`). `msb` and `lsb`
    /// are the range of the bus as it is declared.
    OutOfRange { text: String, bus_name: Name, msb: i32, lsb: i32 },
}

impl std::fmt::Display for NoBusPart {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            NoBusPart::Missing { text } => write!(f, "invalid bus slice '{text}'"),
            NoBusPart::Bounds { text } => {
                write!(f, "bus slice '{text}' requires constant integer bounds")
            }
            NoBusPart::NotABus { text, .. } => write!(f, "bus slice '{text}' does not name a bus"),
            NoBusPart::OutOfRange { text, bus_name, .. } => {
                write!(f, "bus slice '{text}' is outside the declared range of '{bus_name}'")
            }
        }
    }
}

impl BusPart {
    /// The part `slice` with the values of its bounds. Whether it is a part of a bus of the
    /// module is not looked at here ([`BusPart::bus`]).
    pub fn new(slice: &ast::PartSelectExpr) -> Result<BusPart, NoBusPart> {
        let text = slice.syntax().text().to_string().trim().to_owned();
        let bounds = slice.range().and_then(|range| Some((range.start()?, range.end()?)));
        let (Some(base), Some((left, right))) = (slice.base(), bounds) else {
            return Err(NoBusPart::Missing { text });
        };
        let bound = |bound: &ast::Expr| genvar_expr::eval_const(bound).ok();
        let (Some(left), Some(right)) = (bound(&left), bound(&right)) else {
            return Err(NoBusPart::Bounds { text });
        };
        let base_text = base.syntax().text().to_string().trim().to_owned();
        let name = Path::resolve(base).and_then(|base| base.as_ident());
        Ok(BusPart { text, base: base_text, name, left, right })
    }

    /// The bus that this is a part of, among the buses `buses` of the module.
    pub fn bus<'a>(&self, buses: &'a [BusDecl]) -> Result<&'a BusDecl, NoBusPart> {
        let text = self.text.clone();
        let bus =
            self.name.as_ref().and_then(|name| buses.iter().find(|bus| bus.base_name == *name));
        let Some(bus) = bus else {
            return Err(NoBusPart::NotABus { text, base: self.base.clone() });
        };
        if !bus.contains_bit(self.left) || !bus.contains_bit(self.right) {
            let bus_name = bus.base_name.clone();
            return Err(NoBusPart::OutOfRange { text, bus_name, msb: bus.msb, lsb: bus.lsb });
        }
        Ok(bus)
    }
}

/// What is said of a name with more than one index where a net is written (`a[0][1]` as a
/// terminal of a branch and at the port of an instance). `text` is what is written.
pub fn not_one_index(text: &str) -> String {
    format!("'{text}' is not a net: a bit of a bus has one index")
}

impl BusDecl {
    /// Returns the (inclusive) range bound order-independent: min..=max.
    pub fn min_max(&self) -> (i32, i32) {
        if self.msb >= self.lsb {
            (self.lsb, self.msb)
        } else {
            (self.msb, self.lsb)
        }
    }

    pub fn contains_bit(&self, bit: i32) -> bool {
        let (lo, hi) = self.min_max();
        bit >= lo && bit <= hi
    }

    pub fn bit_name(&self, bit: i32) -> Name {
        Name::resolve(&format!("{}[{}]", self.base_name, bit))
    }

    /// The number of bits.
    pub fn len(&self) -> u32 {
        self.msb.abs_diff(self.lsb) + 1
    }

    pub fn is_empty(&self) -> bool {
        false
    }
}

#[derive(Debug, Copy, Clone, Eq, PartialEq, Hash)]
pub enum ModuleItem {
    Scope(AstId<BlockStmt>),
    Parameter(ItemTreeId<Param>),
    AliasParameter(ItemTreeId<AliasParam>),
    Variable(ItemTreeId<Var>),
    Branch(ItemTreeId<Branch>),
    Node(LocalNodeId),
    Function(ItemTreeId<Function>),
    Instantiation(ItemTreeId<Instantiation>),
    NamedEvent(ItemTreeId<NamedEvent>),
    Genvar(ItemTreeId<Genvar>),
}

impl_from_typed! (
    Scope(AstId<BlockStmt>),
    Parameter(ItemTreeId<Param>),
    AliasParameter(ItemTreeId<AliasParam>),
    Variable(ItemTreeId<Var>),
    Branch(ItemTreeId<Branch>),
    Node(LocalNodeId),
    Function(ItemTreeId<Function>),
    Instantiation(ItemTreeId<Instantiation>),
    NamedEvent(ItemTreeId<NamedEvent>),
    Genvar(ItemTreeId<Genvar>) for ModuleItem
);

/// A named event (Verilog-AMS 2023, 5.10.4). `event a, b;` declares two: like nets
/// they share the `ast_id` of the declaration and are told apart by `name_idx`.
#[derive(Debug, Eq, PartialEq, Clone)]
pub struct NamedEvent {
    pub name: Name,
    pub name_idx: usize,
    pub ast_id: AstId<ast::EventDecl>,
}

/// A genvar (Verilog-AMS 2023, 3.5). `genvar i, j;` declares two: like named events they
/// share the `ast_id` of the declaration and are told apart by `name_idx`. A genvar is the
/// index of an analog for-loop, which is unrolled where the body is lowered (`body::genvar`).
#[derive(Debug, Eq, PartialEq, Clone)]
pub struct Genvar {
    pub name: Name,
    pub name_idx: usize,
    pub ast_id: AstId<ast::GenvarDecl>,
}

/// A single instantiated unit of a sub-module (`Instantiation` AST item may
/// declare several comma-separated instances, or expand into several via an
/// instance-array range — one `Instantiation` item-tree entry is created per
/// unit, mirroring how `Net`/`Var`/`Param` handle comma-separated
/// declarations: all units from the same source statement share one
/// `ast_id` and are disambiguated by `name_idx`/`array_index`).
#[derive(Debug, Eq, PartialEq, Clone)]
pub struct Instantiation {
    /// The instance name. For an arrayed instance (`resistor r[0:3](...)`)
    /// this is the per-element synthesized name (`"r[2]"`, mirroring
    /// `bus_bit_name`); the base name and declared range are kept in
    /// `array` for diagnostics.
    pub name: Name,
    /// Index of this unit among the comma-separated `InstanceUnit`s of the
    /// same `Instantiation` statement (i.e. which `InstanceUnit` this is).
    pub unit_idx: usize,
    /// `Some(index)` if this entry is one element of an instance array,
    /// giving its position (not bounded to msb/lsb order).
    pub array_index: Option<i32>,
    /// The (unresolved) name of the module being instantiated.
    pub module: Name,
    pub ast_id: AstId<ast::Instantiation>,
}

#[derive(Debug, Eq, PartialEq, Clone)]
pub struct Port {
    pub name: Name,
    pub discipline: Option<Name>,
    pub is_gnd: bool,
    pub is_input: bool,
    pub is_output: bool,

    pub name_idx: usize,
    pub ast_id: AstId<ast::PortDecl>,
}

#[derive(Debug, Eq, PartialEq, Clone)]
pub struct Net {
    pub name: Name,
    pub discipline: Option<Name>,
    pub is_gnd: bool,

    pub name_idx: usize,
    pub ast_id: AstId<ast::NetDecl>,
}

#[derive(Debug, Eq, PartialEq, Clone)]
pub struct Var {
    pub name: Name,
    pub ty: Type,
    pub ast_id: AstId<ast::Var>,
    /// `Some` for an element of an array (`real x[0:3];`, Verilog-AMS 2023, 3.2). An array
    /// is taken apart here: every element is a variable of its own with the name
    /// `bus_bit_name(array, index)`, and nothing behind the item tree sees an array.
    pub elem: Option<ArrayElem>,
}

/// What a range that is no constant belongs to ([`ItemTreeDiagnostic::NonConstantBusWidth`]).
#[derive(Debug, Eq, PartialEq, Clone, Copy)]
pub enum RangeOwner {
    /// a net or a port
    Bus,
    ArrayVar,
    ArrayParam,
    /// the range on the name of a vector branch (`branch (a, b) br[0:3];`); the branch
    /// was declared without it
    VectorBranch,
}

/// What an element of an array variable or of an array parameter knows of its array.
#[derive(Debug, Eq, PartialEq, Clone)]
pub struct ArrayElem {
    /// The name of the array.
    pub array: Name,
    /// The ranges of the array as declared: `real x[left:right];`, or more than one.
    pub dims: ArrayDims,
    /// The position of the element counted from the left bound (of every range, see
    /// [`ArrayDims`]): that of its initial value in the assignment pattern `'{...}` of
    /// the declaration.
    pub pos: u32,
    /// The value of the element in the assignment pattern is one that an element before
    /// it has: the list of a replication `'{count{...}}` that starts over. It is lowered
    /// from the same piece of syntax, and what is wrong with it was reported there.
    pub repeated: bool,
}

/// The index of the element at position `pos` (counted from the left bound) of an array
/// declared with `[left:right]`.
pub fn array_index(left: i32, right: i32, pos: u32) -> i32 {
    if left <= right {
        left + pos as i32
    } else {
        left - pos as i32
    }
}

/// The ranges of an array as they are declared, the first one first: `real x[0:1][0:2];`
/// (Verilog-AMS 2023, 3.2: `integer flag_array[0:8][0:3];`) has `(0, 1)` and `(0, 2)`.
///
/// The elements of the array stand in the order of the values of its assignment pattern,
/// `'{'{x[0][0], x[0][1], x[0][2]}, '{x[1][0], x[1][1], x[1][2]}}`: every range runs from
/// its left bound to its right one and the last range runs first. The position of an
/// element is its place in that order.
#[derive(Debug, Eq, PartialEq, Clone, Hash)]
pub struct ArrayDims(Arc<[(i32, i32)]>);

impl ArrayDims {
    /// `ranges` is not empty and the array has at most `u32::MAX` elements.
    pub fn new(ranges: Vec<(i32, i32)>) -> ArrayDims {
        debug_assert!(!ranges.is_empty());
        debug_assert!(array_len(&ranges) <= u64::from(u32::MAX));
        ArrayDims(ranges.into())
    }

    pub fn one(left: i32, right: i32) -> ArrayDims {
        ArrayDims::new(vec![(left, right)])
    }

    /// The ranges `(left, right)`, the first one first.
    pub fn ranges(&self) -> &[(i32, i32)] {
        &self.0
    }

    /// The number of ranges.
    pub fn rank(&self) -> usize {
        self.0.len()
    }

    /// The number of elements.
    pub fn len(&self) -> u32 {
        array_len(&self.0) as u32
    }

    pub fn is_empty(&self) -> bool {
        false
    }

    /// The number of elements of each range.
    pub fn shape(&self) -> Vec<u32> {
        self.0.iter().map(|&(left, right)| left.abs_diff(right) + 1).collect()
    }

    /// The position of the element with `indices`, one for each range. `None` if an index
    /// is outside of its range.
    pub fn pos(&self, indices: &[i32]) -> Option<u32> {
        debug_assert_eq!(indices.len(), self.rank());
        let mut pos = 0;
        for (&(left, right), &index) in self.0.iter().zip(indices) {
            if index < left.min(right) || index > left.max(right) {
                return None;
            }
            pos = pos * (left.abs_diff(right) + 1) + left.abs_diff(index);
        }
        Some(pos)
    }

    /// The indices of the element at position `pos`, one for each range.
    pub fn indices(&self, pos: u32) -> Vec<i32> {
        let mut indices = vec![0; self.rank()];
        let mut rest = pos;
        for (index, &(left, right)) in indices.iter_mut().zip(&*self.0).rev() {
            let len = left.abs_diff(right) + 1;
            *index = array_index(left, right, rest % len);
            rest /= len;
        }
        indices
    }

    /// The name of the element with `indices` of the array `array`: `x[1][2]`.
    pub fn elem_name(array: &Name, indices: &[i32]) -> Name {
        use std::fmt::Write;
        let mut name = array.to_string();
        for index in indices {
            write!(name, "[{index}]").unwrap();
        }
        Name::resolve(&name)
    }

    /// The ranges as they are declared: `[0:1][0:2]`.
    pub fn display(&self) -> String {
        self.0.iter().map(|(left, right)| format!("[{left}:{right}]")).collect()
    }
}

/// The number of elements of an array with `ranges`; `u64::MAX` if that is more.
pub fn array_len(ranges: &[(i32, i32)]) -> u64 {
    ranges
        .iter()
        .fold(1u64, |len, &(left, right)| len.saturating_mul(u64::from(left.abs_diff(right)) + 1))
}

/// The largest number of elements of an array variable. Every element is a variable of
/// its own and an index that is not constant selects among all of them.
pub const MAX_ARRAY_LEN: u32 = 100_000;

/// The largest number of elements of an array parameter. Every element is a parameter of
/// its own, and what the code generator needs to compile the functions that set up the
/// parameters of a module grows with the square of their number (measured with LLVM 21
/// for 1000, 2000 and 4000 parameters, of an array or not: 3 s, 10 s and 45 s).
pub const MAX_ARRAY_PARAM_LEN: u32 = 4_096;

/// The largest number of elements of an array of which an element is read or assigned
/// with an index that is known only when the module runs (`x[i]`). Every element is a
/// value of its own in the compiled module: such an index selects among all of them, and
/// an assignment gives each of them a new value (`hir_lower`: `read_array_element`,
/// `write_array_element`). What the code generator needs for so many values that are in
/// use at once grows with the square of their number. Measured with LLVM 21 for a delay
/// line that a loop shifts in the statement of an event, compiled with `-s`: 1024
/// elements 6 s and 0.5 GB, 2048 elements 23 s and 1.2 GB, 4096 elements more than 6 GB.
pub const MAX_ARRAY_INDEX_LEN: u32 = 2_048;

#[derive(Debug, Eq, PartialEq, Clone)]
pub struct Param {
    pub name: Name,
    pub ty: Option<Type>,
    pub is_local: bool,
    pub ast_id: AstId<ast::Param>,
    /// `Some` for an element of an array (`parameter real c[0:3] = '{...};`, Verilog-AMS
    /// 2023, 3.4.4). An array is taken apart here like an array variable ([`Var::elem`]):
    /// every element is a parameter of its own with the name `bus_bit_name(array, index)`.
    /// The descriptor of the compiled module puts the elements together again: there the
    /// array is one parameter with as many values as it has elements.
    pub elem: Option<ArrayElem>,
}

impl Param {
    /// The name that the declaration of the parameter has, once for each declaration: the
    /// name of a parameter that is no array, and the name of the array for the element at
    /// its left bound. `None` for the other elements of an array. An array is one parameter
    /// to an instantiation (Verilog-AMS 2023, 3.4.4), which gives all of its values or none.
    pub fn declared_name(&self) -> Option<&Name> {
        match &self.elem {
            None => Some(&self.name),
            Some(elem) if elem.pos == 0 => Some(&elem.array),
            Some(_) => None,
        }
    }
}

#[derive(Debug, Eq, PartialEq, Clone, Hash)]
pub struct AliasParam {
    pub name: Name,
    pub src: Option<Path>,
    pub ast_id: AstId<ast::AliasParam>,
}

#[derive(Debug, Eq, PartialEq, Clone, Hash)]
pub struct NatureRef {
    pub name: Name,
    pub kind: NatureRefKind,
}
#[derive(Debug, Eq, PartialEq, Clone, Hash, Copy)]
pub enum NatureRefKind {
    Nature,
    DisciplinePotential,
    DisciplineFlow,
}

/// The potential or flow slot of a discipline
#[derive(Debug, Eq, PartialEq, Clone, Hash, Copy, PartialOrd, Ord)]
pub enum DisciplineSlot {
    Potential,
    Flow,
}

impl DisciplineSlot {
    pub fn name(self) -> &'static str {
        match self {
            DisciplineSlot::Potential => "potential",
            DisciplineSlot::Flow => "flow",
        }
    }
}

#[derive(Debug, Eq, PartialEq, Clone)]
pub struct Nature {
    pub name: Name,
    pub parent: Option<NatureRef>,
    pub access: Option<(Name, LocalNatureAttrId)>,
    pub ddt_nature: Option<(NatureRef, LocalNatureAttrId)>,
    pub idt_nature: Option<(NatureRef, LocalNatureAttrId)>,
    pub abstol: Option<(OrderedFloat<f64>, LocalNatureAttrId)>,
    pub units: Option<(String, LocalNatureAttrId)>,
    pub attrs: IdxRange<NatureAttr>,
    pub ast_id: AstId<ast::NatureDecl>,
}

#[derive(Debug, Eq, PartialEq, Clone)]
pub struct NatureAttr {
    pub name: Name,
    pub ast_id: AstId<ast::NatureAttr>,
    pub value: Option<ConstExprValue>,
}

#[derive(Debug, Eq, PartialEq, Clone, Hash, Copy)]
pub enum DisciplineAttrKind {
    FlowOverwrite,
    PotentialOverwrite,
    UserDefined,
}

#[derive(Debug, Eq, PartialEq, Clone)]
pub struct DisciplineAttr {
    pub name: Name,
    pub kind: DisciplineAttrKind,
    pub ast_id: AstId<ast::DisciplineAttr>,
    pub value: Option<ConstExprValue>,
    /// The nature given by a `potential.ddt_nature` / `flow.idt_nature` (...) override
    pub nature: Option<NatureRef>,
}

impl DisciplineAttrKind {
    pub fn slot(self) -> Option<DisciplineSlot> {
        match self {
            DisciplineAttrKind::PotentialOverwrite => Some(DisciplineSlot::Potential),
            DisciplineAttrKind::FlowOverwrite => Some(DisciplineSlot::Flow),
            DisciplineAttrKind::UserDefined => None,
        }
    }
}

#[derive(Debug, Eq, PartialEq, Clone, Copy)]
pub enum Domain {
    Discrete,
    Continuous,
}

#[derive(Debug, Eq, PartialEq, Clone)]
pub struct Discipline {
    pub name: Name,

    pub potential: Option<(NatureRef, LocalDisciplineAttrId)>,
    pub flow: Option<(NatureRef, LocalDisciplineAttrId)>,
    pub domain: Option<(Domain, LocalDisciplineAttrId)>,

    pub extra_attrs: IdxRange<DisciplineAttr>,

    pub ast_id: AstId<ast::DisciplineDecl>,
}

#[derive(PartialEq, Eq, Clone, Debug)]
pub enum BranchKind {
    PortFlow(Path),
    NodeGnd(Path),
    Nodes(Path, Path),
    Missing,
}

#[derive(Debug, Eq, PartialEq, Clone)]
pub struct Branch {
    pub name: Name,
    pub name_idx: usize,
    pub kind: BranchKind,
    pub ast_id: AstId<ast::BranchDecl>,
    /// `Some` for an element of a vector branch (`branch (a, b) br;` with a bus or a part
    /// of a bus as a terminal, Verilog-AMS 2023, 3.12). A vector branch is taken apart
    /// here as a bus is: every element is a branch of its own between two nets (or from
    /// one net to the ground) with the name `bus_bit_name(vector, index)`, and nothing
    /// behind the item tree sees a vector branch. The elements of one vector branch share
    /// `name_idx` and `ast_id` and follow each other in the items of the module, the
    /// element of the leftmost nets first ([`BranchElem::pos`] 0).
    ///
    /// The branch of a bus port (`branch (<a>) pa;`, 3.12.1) is taken apart in the same
    /// way: every element is the port branch of one bit of the port
    /// ([`BranchKind::PortFlow`] of that bit), the leftmost bit of the port first.
    pub elem: Option<BranchElem>,
}

/// What an element of a vector branch knows of its vector branch.
#[derive(Debug, Eq, PartialEq, Clone)]
pub struct BranchElem {
    /// The name of the vector branch: `br` for the element `br[2]`.
    pub vector: Name,
    /// The position of the element, counted from 0 at the leftmost nets of the terminals.
    /// It is the index of the element of a vector branch without a range on its name,
    /// which is indexed from 0 ("If the range of the vector branch is not specified then
    /// the indexing of the vector branch shall start at 0.", Verilog-AMS 2023, 3.12). With
    /// a range (`ranged`) the element has the index at this position of the range,
    /// counted from its left: `br[4]` is at position 0 of `branch (a, b) br[4:1];`.
    ///
    /// Two vectors are paired by position, from left to right of each as it is declared
    /// (a bus) or written (a part of a bus): element `pos` joins the nets at position
    /// `pos` of both, so the first element joins the leftmost nets. (The standard has the
    /// elements join the nets of the two buses that correspond, and does not say which
    /// ones do when the two ranges run in opposite directions: this is a choice.) A
    /// terminal that is a scalar net is that of every element.
    pub pos: u32,
    /// The terminals of the vector branch that are vectors, the first and the second, each
    /// as the declaration has it where the element has a bit: the name of a bus, or a part
    /// of a bus as it is written (`a[1:2]`). The branch of a bus port has the port as its
    /// first and only one.
    pub buses: [Option<Name>; 2],
    /// The name of the vector branch has a range in its declaration.
    pub ranged: bool,
}

/// A terminal of a branch that is a vector: a bus, or a part of a bus (`a[1:2]`,
/// Verilog-AMS 2023, Syntax 3-9: "net_identifier [ constant_range_expression ]").
#[derive(Debug, Eq, PartialEq, Clone)]
pub struct VectorTerminal {
    /// The name of the bus.
    pub bus: Name,
    /// The indices of the first and of the last net of the terminal, from its left: the
    /// range of the bus as it is declared, or the bounds of the part as they are written.
    /// The nets of a part are taken in the order of the part, whatever the direction of
    /// the bus is, as they are at the port of an instance: `a[2:1]` is `a[2]`, `a[1]`.
    pub left: i32,
    pub right: i32,
    /// The part as it is written, `None` for a bus.
    pub part: Option<String>,
}

impl VectorTerminal {
    /// The number of nets.
    pub fn len(&self) -> u32 {
        self.left.abs_diff(self.right) + 1
    }

    pub fn is_empty(&self) -> bool {
        false
    }

    /// The name of the net at position `pos`, counted from the left. `None` past the
    /// last net.
    pub fn net(&self, pos: u32) -> Option<Name> {
        (pos < self.len()).then(|| bus_bit_name(&self.bus, array_index(self.left, self.right, pos)))
    }

    /// The terminal as the declaration has it: the name of the bus, or the part.
    pub fn written(&self) -> &str {
        self.part.as_deref().unwrap_or(&self.bus)
    }
}

#[derive(Debug, Eq, PartialEq, Clone)]
pub struct Block {
    pub name: Option<Name>,
    pub scope_items: Vec<BlockScopeItem>,
}

#[derive(Debug, Eq, PartialEq, Clone)]
pub struct Function {
    pub name: Name,
    pub ty: Type,
    pub args: TiVec<LocalFunctionArgId, FunctionArg>,
    pub items: Vec<FunctionItem>,
    pub ast_id: AstId<ast::Function>,
}

#[derive(Debug, Copy, Clone, Eq, PartialEq, Hash)]
pub enum FunctionItem {
    Scope(AstId<BlockStmt>),
    Parameter(ItemTreeId<Param>),
    Variable(ItemTreeId<Var>),
    FunctionArg(LocalFunctionArgId),
}

impl_from_typed! (
    Scope(AstId<BlockStmt>),
    Parameter(ItemTreeId<Param>),
    Variable(ItemTreeId<Var>),
    FunctionArg(LocalFunctionArgId) for FunctionItem
);

#[derive(Debug, Eq, PartialEq, Clone)]
pub struct FunctionArg {
    pub name: Name,
    pub name_idx: usize,
    pub is_input: bool,
    pub is_output: bool,
    pub declarations: Vec<ItemTreeId<Var>>,
    /// The elements of an argument that is an array (`input a; real a[0:3];`, Verilog-AMS
    /// 2023, 4.7.1), from its left bound to its right one. Unlike `declarations` they stay
    /// items of the function: inside the function the argument is an array variable of the
    /// function like any other, and a call copies the values of its array in before the
    /// statements of the function and, for an `output` or `inout` argument, out behind them
    /// (4.7.2.4: "inout arguments are not “pass by reference”, but more closely related to
    /// “copy in” and “copy out”").
    pub elems: Vec<ItemTreeId<Var>>,
    /// The range behind the direction: `inout [0:1] a;`.
    pub range: Option<(i32, i32)>,
    pub ast_ids: Vec<AstId<ast::FunctionArg>>,
}

impl FunctionArg {
    /// The type of the argument, of its elements if it is an array.
    pub fn ty(&self, tree: &ItemTree) -> Type {
        let decl = self.declarations.first().or(self.elems.first());
        decl.map_or(Type::Err, |decl| tree[*decl].ty.clone())
    }

    /// The argument is an array: its declaration is that of an array variable.
    pub fn is_array(&self) -> bool {
        self.declarations.is_empty() && !self.elems.is_empty()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Copy, Hash)]
pub enum NodeTypeDecl {
    Net(ItemTreeId<Net>),
    Port(ItemTreeId<Port>),
}

impl NodeTypeDecl {
    pub fn discipline(self, tree: &ItemTree) -> &Option<Name> {
        match self {
            NodeTypeDecl::Net(net) => &tree[net].discipline,
            NodeTypeDecl::Port(port) => &tree[port].discipline,
        }
    }

    pub fn discipline_src(self, db: &dyn HirDefDB, root_file: FileId) -> Option<NameRef> {
        let ast_id_map = db.ast_id_map(root_file);
        let tree = db.item_tree(root_file);
        let ast = db.parse(root_file).syntax_node();
        match self {
            NodeTypeDecl::Net(net) => ast_id_map.get(tree[net].ast_id).to_node(&ast).discipline(),
            NodeTypeDecl::Port(port) => {
                ast_id_map.get(tree[port].ast_id).to_node(&ast).discipline()
            }
        }
    }

    pub fn is_gnd(self, tree: &ItemTree) -> bool {
        match self {
            NodeTypeDecl::Net(net) => tree[net].is_gnd,
            NodeTypeDecl::Port(port) => tree[port].is_gnd,
        }
    }

    pub fn direction(self, tree: &ItemTree) -> Option<(bool, bool)> {
        match self {
            NodeTypeDecl::Port(port) => Some((tree[port].is_input, tree[port].is_output)),
            NodeTypeDecl::Net(_) => None,
        }
    }

    pub fn ast_id(self, tree: &ItemTree) -> ErasedAstId {
        match self {
            NodeTypeDecl::Net(net) => tree[net].ast_id.into(),
            NodeTypeDecl::Port(port) => tree[port].ast_id.into(),
        }
    }
}

impl_from_typed!(
    Net(ItemTreeId<Net>),
    Port(ItemTreeId<Port>) for NodeTypeDecl
);

impl NodeTypeDecl {
    pub fn name<'a>(&self, tree: &'a ItemTree) -> &'a Name {
        match *self {
            NodeTypeDecl::Net(net) => &tree[net].name,
            NodeTypeDecl::Port(port) => &tree[port].name,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Node {
    pub name: Name,
    pub is_port: bool,
    pub ast_id: ErasedAstId,
    // TODO small vec?
    pub decls: Vec<NodeTypeDecl>,
}

impl Node {
    pub fn direction(&self, tree: &ItemTree) -> (bool, bool) {
        match self.decls.iter().find_map(|decl| decl.direction(tree)) {
            Some(direction) => direction,
            // default to inout to avoid confusing error messages
            // and to allow omitting direction specification
            // for backwards compatibility with cadence, see #40
            None if self.is_port => (true, true),
            None => (false, false),
        }
    }

    pub fn is_gnd(&self, tree: &ItemTree) -> bool {
        self.decls.iter().any(|decl| decl.is_gnd(tree))
    }

    pub fn discipline(&self, tree: &ItemTree) -> Option<Name> {
        self.decls.iter().find_map(|decl| decl.discipline(tree).clone())
    }
}
