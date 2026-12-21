use std::hash::BuildHasherDefault;
use std::ops::{Index, IndexMut};
use std::sync::Arc;

use arena::{Arena, Idx};
use basedb::{AstIdMap, ErasedAstId, FileId};
use indexmap::IndexMap;
use once_cell::sync::Lazy;
use rustc_hash::FxHasher;
use stdx::{impl_display, impl_from, impl_from_typed};
use syntax::name::{kw, Name};
use syntax::{AstNode, Parse, SourceFile, TextRange};

use self::diagnostics::DefDiagnostic;
use crate::builtin::{insert_builtin_scope, BuiltIn, ParamSysFun};
use crate::db::HirDefDB;
use crate::item_tree::{bus_bit_name, parse_bus_bit_name, ArrayDims, ModuleItem};
use crate::nameres::diagnostics::PathResolveError;
use crate::{
    AliasParamId, BlockId, BranchId, DisciplineId, FunctionArgId, FunctionId, GenvarId,
    InstantiationId, Intern, Lookup, ModuleId, NamedEventId, NatureAttrId, NatureId, NodeId,
    ParamId, VarId,
};

mod collect;
pub mod diagnostics;
mod pretty;

#[derive(PartialEq, Eq, Clone, Debug, Copy, Hash)]
pub enum DefMapSource {
    Block(BlockId),
    Function(FunctionId),
    Root,
}

#[derive(PartialEq, Eq, Clone, Debug)]
pub struct DefMap {
    src: DefMapSource,
    scopes: Arena<Scope>,
    root_scope: LocalScopeId,
    pub diagnostics: Vec<DefDiagnostic>,
}

impl Index<LocalScopeId> for DefMap {
    type Output = Scope;

    fn index(&self, index: LocalScopeId) -> &Self::Output {
        &self.scopes[index]
    }
}

impl IndexMut<LocalScopeId> for DefMap {
    fn index_mut(&mut self, index: LocalScopeId) -> &mut Self::Output {
        &mut self.scopes[index]
    }
}

impl DefMap {
    #[inline(always)]
    pub fn entry(&self) -> LocalScopeId {
        LocalScopeId::from(0u32)
    }
    #[inline(always)]
    pub fn root(&self) -> LocalScopeId {
        self.root_scope
    }
}

#[derive(Debug, Hash, Clone, Copy, PartialEq, Eq)]
pub struct NatureAccess(pub NatureAttrId);

impl From<NatureAttrId> for NatureAccess {
    fn from(id: NatureAttrId) -> NatureAccess {
        NatureAccess(id)
    }
}

#[derive(Debug, Hash, Clone, Copy, PartialEq, Eq)]
pub enum ScopeDefItem {
    ModuleId(ModuleId),
    BlockId(BlockId),
    NatureId(NatureId),
    NatureAccess(NatureAccess),
    DisciplineId(DisciplineId),
    NodeId(NodeId),
    VarId(VarId),
    ParamId(ParamId),
    ParamSysFun(ParamSysFun),
    AliasParamId(AliasParamId),
    BranchId(BranchId),
    FunctionId(FunctionId),
    BuiltIn(BuiltIn),
    FunctionReturn(FunctionId),
    FunctionArgId(FunctionArgId),
    NatureAttrId(NatureAttrId),
    InstantiationId(InstantiationId),
    NamedEventId(NamedEventId),
    GenvarId(GenvarId),
}

impl ScopeDefItem {
    pub fn ast_id(&self, db: &dyn HirDefDB) -> Option<ErasedAstId> {
        let id: ErasedAstId = match self {
            ScopeDefItem::ModuleId(module) => module.lookup(db).ast_id(db).into(),
            ScopeDefItem::BlockId(block) => block.lookup(db).ast.into(),
            ScopeDefItem::NatureId(nature) => nature.lookup(db).ast_id(db).into(),
            ScopeDefItem::NatureAccess(access) => access.0.lookup(db).ast_id(db).into(),
            ScopeDefItem::DisciplineId(discipline) => discipline.lookup(db).ast_id(db).into(),
            ScopeDefItem::VarId(var) => var.lookup(db).ast_id(db).into(),
            ScopeDefItem::ParamId(param) => param.lookup(db).ast_id(db).into(),
            ScopeDefItem::BranchId(branch) => branch.lookup(db).ast_id(db).into(),
            ScopeDefItem::FunctionReturn(fun) | ScopeDefItem::FunctionId(fun) => {
                fun.lookup(db).ast_id(db).into()
            }
            ScopeDefItem::FunctionArgId(arg) => arg.lookup(db).ast_id(db).into(),
            ScopeDefItem::NodeId(node) => node.lookup(db).ast_id(db),
            ScopeDefItem::BuiltIn(_) | ScopeDefItem::ParamSysFun(_) => return None,
            ScopeDefItem::AliasParamId(id) => id.lookup(db).ast_id(db).into(),
            ScopeDefItem::NatureAttrId(id) => id.lookup(db).ast_id(db).into(),
            ScopeDefItem::InstantiationId(id) => id.lookup(db).ast_id(db).into(),
            ScopeDefItem::NamedEventId(id) => id.lookup(db).ast_id(db).into(),
            ScopeDefItem::GenvarId(id) => id.lookup(db).ast_id(db).into(),
        };
        Some(id)
    }

    pub fn text_range(
        &self,
        db: &dyn HirDefDB,
        ast_id_map: &AstIdMap,
        parse: &Parse<SourceFile>,
    ) -> Option<TextRange> {
        let res = match self {
            ScopeDefItem::ModuleId(module) => ast_id_map
                .get(module.lookup(db).ast_id(db))
                .to_node(parse.tree().syntax())
                .name()?
                .syntax()
                .text_range(),
            ScopeDefItem::BlockId(block) => ast_id_map
                .get(block.lookup(db).ast)
                .to_node(parse.tree().syntax())
                .block_scope()?
                .name()?
                .syntax()
                .text_range(),
            ScopeDefItem::NatureId(nature) => ast_id_map
                .get(nature.lookup(db).ast_id(db))
                .to_node(parse.tree().syntax())
                .name()?
                .syntax()
                .text_range(),
            ScopeDefItem::NatureAccess(access) => {
                ast_id_map.get(access.0.lookup(db).ast_id(db)).range()
            }

            ScopeDefItem::DisciplineId(discipline) => ast_id_map
                .get(discipline.lookup(db).ast_id(db))
                .to_node(parse.tree().syntax())
                .name()?
                .syntax()
                .text_range(),
            ScopeDefItem::VarId(var) => ast_id_map.get(var.lookup(db).ast_id(db)).range(),

            ScopeDefItem::ParamId(param) => ast_id_map.get(param.lookup(db).ast_id(db)).range(),
            ScopeDefItem::BranchId(branch) => {
                let branch = branch.lookup(db);
                let pos = branch.item_tree(db)[branch.id].name_idx;
                ast_id_map
                    .get(branch.ast_id(db))
                    .to_node(parse.tree().syntax())
                    .names()
                    .nth(pos)?
                    .syntax()
                    .text_range()
            }
            ScopeDefItem::FunctionReturn(fun) | ScopeDefItem::FunctionId(fun) => ast_id_map
                .get(fun.lookup(db).ast_id(db))
                .to_node(parse.tree().syntax())
                .name()?
                .syntax()
                .text_range(),
            ScopeDefItem::FunctionArgId(arg) => {
                let arg = arg.lookup(db);
                let fun = arg.fun.lookup(db);
                let pos = fun.item_tree(db)[fun.id].args[arg.id].name_idx;
                ast_id_map
                    .get(arg.ast_id(db))
                    .to_node(parse.tree().syntax())
                    .names()
                    .nth(pos)?
                    .syntax()
                    .text_range()
            }
            ScopeDefItem::NodeId(node) => ast_id_map.get_syntax(node.lookup(db).ast_id(db)).range(),
            ScopeDefItem::BuiltIn(_) | ScopeDefItem::ParamSysFun(_) => return None,
            ScopeDefItem::AliasParamId(id) => ast_id_map.get(id.lookup(db).ast_id(db)).range(),
            ScopeDefItem::NatureAttrId(id) => ast_id_map.get(id.lookup(db).ast_id(db)).range(),
            ScopeDefItem::InstantiationId(id) => {
                let inst = id.lookup(db);
                let unit_idx = inst.item_tree(db)[inst.id].unit_idx;
                ast_id_map
                    .get(inst.ast_id(db))
                    .to_node(parse.tree().syntax())
                    .instance_units()
                    .nth(unit_idx)?
                    .name()?
                    .syntax()
                    .text_range()
            }
            ScopeDefItem::NamedEventId(id) => {
                let event = id.lookup(db);
                let pos = event.item_tree(db)[event.id].name_idx;
                ast_id_map
                    .get(event.ast_id(db))
                    .to_node(parse.tree().syntax())
                    .names()
                    .nth(pos)?
                    .syntax()
                    .text_range()
            }
            ScopeDefItem::GenvarId(id) => {
                let genvar = id.lookup(db);
                let pos = genvar.item_tree(db)[genvar.id].name_idx;
                ast_id_map
                    .get(genvar.ast_id(db))
                    .to_node(parse.tree().syntax())
                    .names()
                    .nth(pos)?
                    .syntax()
                    .text_range()
            }
        };

        Some(res)
    }
}

impl_from! {
    ModuleId,
    BlockId,
    NatureId,
    NatureAccess,
    DisciplineId,
    NodeId,
    VarId,
    ParamId,
    BranchId,
    FunctionId,
    NatureAttrId,
    AliasParamId,
    ParamSysFun,
    // DisciplineAttrId,
    FunctionArgId,
    BuiltIn,
    InstantiationId,
    NamedEventId,
    GenvarId

    for ScopeDefItem
}

pub trait ScopeDefItemKind: TryFrom<ScopeDefItem> {
    const NAME: &'static str;
}

macro_rules! scope_item_kinds {
    ($($ty: ident => $name:literal),*) => {
        $(impl ScopeDefItemKind for $ty{const NAME: &'static str = $name;})*
        impl ScopeDefItem {
            pub const fn item_kind(&self) -> &'static str {
                match self {
                    $(ScopeDefItem::$ty(_) => $ty::NAME,)*
                    ScopeDefItem::FunctionReturn(_) => VarId::NAME
                }
            }
        }

    };
}

scope_item_kinds! {
    ModuleId => "module",
    BlockId => "block scope",
    NatureId => "nature",
    DisciplineId => "discipline",
    NatureAccess => "nature access function",
    NatureAttrId => "nature attribute",
    NodeId => "node",
    VarId => "variable",
    ParamId => "parameter",
    ParamSysFun => "hierarchical parameter system function",
    AliasParamId => "parameter",
    BranchId => "branch",
    FunctionId => "function",
    BuiltIn => "function",
    FunctionArgId => "function argument",
    InstantiationId => "instance",
    NamedEventId => "named event",
    GenvarId => "genvar"
}

#[derive(PartialEq, Eq, Hash, Clone, Copy, Debug)]
pub enum ScopeOrigin {
    Root,
    Module(ModuleId),
    // Nature(NatureId),
    // Discipline(DisciplineId),
    Block(BlockId),
    Function(FunctionId),
}

pub type LocalScopeId = Idx<Scope>;

impl_from_typed! {
    Module(ModuleId),
    // Nature(NatureId),
    // Discipline(DisciplineId),
    Block(BlockId),
    Function(FunctionId)
    for ScopeOrigin
}

static BUILTIN_SCOPE: Lazy<IndexMap<Name, ScopeDefItem, BuildHasherDefault<FxHasher>>> =
    Lazy::new(|| {
        let mut scope = IndexMap::default();
        insert_builtin_scope(&mut scope);
        scope
    });

#[derive(PartialEq, Eq, Clone, Debug)]
pub struct Scope {
    pub origin: ScopeOrigin,
    parent: Option<LocalScopeId>,
    pub children: IndexMap<Name, LocalScopeId, BuildHasherDefault<FxHasher>>,
    pub declarations: IndexMap<Name, ScopeDefItem, BuildHasherDefault<FxHasher>>,
    /// The array variables and array parameters declared in this scope by the name of the
    /// array. Their elements are among the `declarations`, each a variable or a parameter
    /// with the name `bus_bit_name(array, index)`; the name of the array itself is not.
    pub arrays: IndexMap<Name, ArrayDecl, BuildHasherDefault<FxHasher>>,
}

/// An array variable (`real x[left:right];`, Verilog-AMS 2023, 3.2) or an array parameter
/// (`parameter real c[left:right] = '{...};`, 3.4.4) of a scope.
#[derive(PartialEq, Eq, Clone, Debug)]
pub struct ArrayDecl {
    /// The ranges of the array, one or more (`real x[0:1][0:2];`).
    pub dims: ArrayDims,
    /// The element at the left bound, of every range.
    pub first: ArrayElemId,
}

/// An element of an array: a variable or a parameter.
#[derive(PartialEq, Eq, Clone, Copy, Debug)]
pub enum ArrayElemId {
    Var(VarId),
    Param(ParamId),
}

impl From<ArrayElemId> for ScopeDefItem {
    fn from(elem: ArrayElemId) -> ScopeDefItem {
        match elem {
            ArrayElemId::Var(var) => var.into(),
            ArrayElemId::Param(param) => param.into(),
        }
    }
}

/// The elements of an array from its left bound to its right one.
#[derive(PartialEq, Eq, Clone, Debug)]
pub enum ArrayElems {
    Vars(Vec<VarId>),
    Params(Vec<ParamId>),
}

impl ArrayElems {
    pub fn len(&self) -> usize {
        match self {
            ArrayElems::Vars(elems) => elems.len(),
            ArrayElems::Params(elems) => elems.len(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// The variables of an array variable; none for an array parameter.
    pub fn vars(&self) -> &[VarId] {
        match self {
            ArrayElems::Vars(elems) => elems,
            ArrayElems::Params(_) => &[],
        }
    }
}

impl ArrayDecl {
    /// The number of elements.
    pub fn len(&self) -> u32 {
        self.dims.len()
    }

    pub fn is_empty(&self) -> bool {
        false
    }

    /// The elements from the left bound to the right one: the order of the values of an
    /// assignment pattern. With more than one range the last range runs first
    /// ([`ArrayDims`]).
    pub fn elements(&self, db: &dyn HirDefDB) -> ArrayElems {
        match self.first {
            ArrayElemId::Var(first) => {
                let first = first.lookup(db);
                let first_idx = u32::from(first.id);
                ArrayElems::Vars(
                    (0..self.len())
                        .map(|pos| {
                            crate::VarLoc { scope: first.scope, id: (first_idx + pos).into() }
                                .intern(db)
                        })
                        .collect(),
                )
            }
            ArrayElemId::Param(first) => {
                let first = first.lookup(db);
                let first_idx = u32::from(first.id);
                ArrayElems::Params(
                    (0..self.len())
                        .map(|pos| {
                            crate::ParamLoc { scope: first.scope, id: (first_idx + pos).into() }
                                .intern(db)
                        })
                        .collect(),
                )
            }
        }
    }
}

/// The variables of an analog function in the order of their declarations: its own, the
/// elements of its arguments that are arrays, and those of its named blocks.
pub fn function_vars(db: &dyn HirDefDB, fun: FunctionId) -> Vec<VarId> {
    fn vars_of(db: &dyn HirDefDB, map: &DefMap, vars: &mut Vec<VarId>) {
        for decl in map[map.entry()].declarations.values() {
            match *decl {
                ScopeDefItem::VarId(var) => vars.push(var),
                ScopeDefItem::BlockId(block) => {
                    if let Some(map) = db.block_def_map(block) {
                        vars_of(db, &map, vars)
                    }
                }
                _ => (),
            }
        }
    }
    let mut vars = Vec::new();
    vars_of(db, &db.function_def_map(fun), &mut vars);
    vars
}

/// The analog function that the variable `var` is declared in, itself or in one of its
/// named blocks; `None` for a variable of a module.
pub fn var_function(db: &dyn HirDefDB, var: VarId) -> Option<FunctionId> {
    let mut src = var.lookup(db).scope.src;
    loop {
        match src {
            DefMapSource::Function(fun) => return Some(fun),
            DefMapSource::Block(block) => src = block.lookup(db).parent.src,
            DefMapSource::Root => return None,
        }
    }
}

impl DefMap {
    pub fn def_map_query(db: &dyn HirDefDB, root_file: FileId) -> Arc<DefMap> {
        collect::collect_root_def_map(db, root_file)
    }

    pub fn block_def_map_query(db: &dyn HirDefDB, block: BlockId) -> Option<Arc<DefMap>> {
        collect::collect_block_map(db, block)
    }

    pub fn function_def_map_query(db: &dyn HirDefDB, fun: FunctionId) -> Arc<DefMap> {
        collect::collect_function_map(db, fun)
    }

    pub fn resolve_local_name_in_scope(
        &self,
        mut scope: LocalScopeId,
        name: &Name,
    ) -> Result<ScopeDefItem, PathResolveError> {
        loop {
            if let Some(decl) = self.scopes[scope].declarations.get(name) {
                return Ok(*decl);
            }

            match self[scope].parent {
                Some(parent) => scope = parent,
                None => return Err(PathResolveError::NotFound { name: name.clone() }),
            }
        }
    }

    /// The array `name` (of variables or of parameters) as seen from `scope`: that of the
    /// innermost scope that declares one, unless a scope further in declares something
    /// else with that name. An analog function sees the array parameters of its module
    /// as it sees the parameters (`collect_function_map` copies them).
    pub fn resolve_array_in_scope(
        &self,
        mut scope: LocalScopeId,
        name: &Name,
        db: &dyn HirDefDB,
    ) -> Option<ArrayDecl> {
        let mut arc;
        let mut current_map = self;
        loop {
            if let Some(array) = current_map.scopes[scope].arrays.get(name) {
                return Some(array.clone());
            }
            if current_map.scopes[scope].declarations.contains_key(name) {
                return None;
            }
            match current_map[scope].parent {
                Some(parent) => scope = parent,
                None => match current_map.src {
                    DefMapSource::Block(block) => {
                        let block = block.lookup(db);
                        arc = block.parent.def_map(db);
                        current_map = &*arc;
                        scope = block.parent.local_scope;
                    }
                    DefMapSource::Root | DefMapSource::Function(_) => return None,
                },
            }
        }
    }

    pub fn resolve_local_item_in_scope<T: ScopeDefItemKind>(
        &self,
        scope: LocalScopeId,
        name: &Name,
    ) -> Result<T, PathResolveError> {
        let res = self.resolve_local_name_in_scope(scope, name)?;
        res.try_into().map_err(|_| PathResolveError::ExpectedItemKind {
            name: name.clone(),
            expected: T::NAME,
            found: res.into(),
        })
    }

    pub fn resolve_normal_item_path_in_scope<T: ScopeDefItemKind>(
        &self,
        scope: LocalScopeId,
        path: &[Name],
        db: &dyn HirDefDB,
    ) -> Result<T, PathResolveError> {
        let resolved_path = self.resolve_normal_path_in_scope(scope, path, db)?;
        let res: Result<ScopeDefItem, _> = resolved_path.clone().try_into();
        if let Ok(res) = res {
            if let Ok(res) = res.try_into() {
                return Ok(res);
            }
        }
        Err(PathResolveError::ExpectedItemKind {
            name: path.last().unwrap().clone(),
            expected: T::NAME,
            found: resolved_path,
        })
    }

    pub fn resolve_normal_path_in_scope(
        &self,
        mut scope: LocalScopeId,
        path: &[Name],
        db: &dyn HirDefDB,
    ) -> Result<ResolvedPath, PathResolveError> {
        let mut arc;
        let mut current_map = self;
        let start = scope;

        let name = &path[0];
        // "nature_attribute_reference ::= net_identifier . potential_or_flow .
        // nature_attribute_identifier" (Verilog-AMS 2023, A.8.9): the attribute of the nature
        // of the potential of a net, or of that of its flow (`a.potential.abstol`, 5.5.3)
        let attribute = path.len() == 3 && (path[1] == kw::potential || path[1] == kw::flow);

        let decl = loop {
            let declarations = &current_map.scopes[scope].declarations;
            // A bus by its name is one of its bits there: they have one discipline. What
            // declares the name in a scope further in is found first.
            let bus = |bit: &&Name| parse_bus_bit_name(bit).is_some_and(|it| &it.0 == name);
            let net = |bit: &&Name| matches!(declarations[*bit], ScopeDefItem::NodeId(_));
            let bit = || attribute.then(|| declarations.keys().find(|bit| bus(bit) && net(bit)))?;
            if let Some(decl) = declarations.get(name).or_else(|| Some(&declarations[bit()?])) {
                break *decl;
            }

            match current_map[scope].parent {
                Some(parent) => scope = parent,
                None => match current_map.src {
                    DefMapSource::Block(block) => {
                        let block = block.lookup(db);
                        arc = block.parent.def_map(db);
                        current_map = &*arc;
                        scope = block.parent.local_scope;
                    }
                    DefMapSource::Root => {
                        if let Some(builtin) = BUILTIN_SCOPE.get(name) {
                            break *builtin;
                        }

                        let array = self
                            .module_of(start, db)
                            .and_then(|module| array_of_instances(module, name, db));
                        return Err(array
                            .unwrap_or_else(|| PathResolveError::NotFound { name: name.clone() }));
                    }
                    DefMapSource::Function(_fun) => {
                        if let Some(builtin) = BUILTIN_SCOPE.get(name) {
                            break *builtin;
                        }

                        // let parent = fun.lookup(db).scope;
                        //parent.def_map(db).resolve_normal_path_in_scope(scope, path, db); TODO
                        //give hint if found in full def map

                        return Err(PathResolveError::NotFound { name: name.clone() });
                    }
                },
            }
        };

        if path.len() == 1 {
            return Ok(decl.into());
        }

        let mut instance = None;
        scope = match decl {
            // a net by its name, or a bus: an element of a bus is no net_identifier
            ScopeDefItem::NodeId(node) if attribute && parse_bus_bit_name(name).is_none() => {
                return Ok(ResolvedPath::NatureAttribute(node, path[1].clone(), path[2].clone()));
            }
            // "The complete path name to any object starts at a top-level module. This path
            // name can be used from any level in the description." (Verilog-AMS 2023, 6.7)
            // A compiled module is the top of what it has: another module of the file is
            // no part of it, unless it is the module of one of its instances, and then the
            // path has the name of the instance.
            ScopeDefItem::ModuleId(module) if self.module_of(start, db) != Some(module) => {
                return Err(PathResolveError::OtherModule { module: name.clone() })
            }
            // the scope of the module in the map where its name was found: the map of a
            // function has its own scopes of the modules
            ScopeDefItem::ModuleId(module) => current_map.scopes[current_map.root_scope]
                .children
                .get(name)
                .copied()
                .unwrap_or_else(|| module.lookup(db).scope.local_scope),

            ScopeDefItem::InstantiationId(inst) => match current_map.instance_scope(inst, db) {
                Some(module) => {
                    instance = Some(name);
                    module
                }
                None => {
                    return Err(PathResolveError::NotFoundIn {
                        name: path[1].clone(),
                        scope: path[0].clone(),
                    })
                }
            },

            ScopeDefItem::BlockId(block) => match db.block_def_map(block) {
                Some(block_map) => {
                    arc = block_map;
                    current_map = &*arc;
                    current_map.entry()
                }
                None => {
                    return Err(PathResolveError::NotFoundIn {
                        name: path[1].clone(),
                        scope: path[0].clone(),
                    })
                }
            },

            _ => return Err(PathResolveError::ExpectedScope { name: name.clone(), found: decl }),
        };

        current_map.resolve_names_in(scope, name, &path[1..], instance, db)
    }

    /// The module that `scope` of this map is in: none for the scope of the file
    pub(crate) fn module_of(&self, mut scope: LocalScopeId, db: &dyn HirDefDB) -> Option<ModuleId> {
        let mut arc;
        let mut map = self;
        loop {
            if let ScopeOrigin::Module(module) = map.scopes[scope].origin {
                return Some(module);
            }
            match map.scopes[scope].parent {
                Some(parent) => scope = parent,
                None => match map.src {
                    DefMapSource::Block(block) => {
                        let block = block.lookup(db);
                        arc = block.parent.def_map(db);
                        map = &*arc;
                        scope = block.parent.local_scope;
                    }
                    DefMapSource::Root | DefMapSource::Function(_) => return None,
                },
            }
        }
    }

    /// The scope of the module that `inst` is an instance of: a scope of this map, which
    /// is the map of the file (an instantiation is an item of a module)
    fn instance_scope(&self, inst: InstantiationId, db: &dyn HirDefDB) -> Option<LocalScopeId> {
        let loc = inst.lookup(db);
        let module = &loc.item_tree(db)[loc.id].module;
        self.scopes[self.root_scope].children.get(module).copied()
    }

    pub fn resolve_root_path(
        &self,
        segments: &[Name],
        db: &dyn HirDefDB,
    ) -> Result<ResolvedPath, PathResolveError> {
        debug_assert!(matches!(self.src, DefMapSource::Function(_) | DefMapSource::Root));
        self.resolve_names_in(self.root(), &kw::root, segments, None, db)
    }

    pub fn resolve_root_item_path<T: ScopeDefItemKind>(
        &self,
        segments: &[Name],
        db: &dyn HirDefDB,
    ) -> Result<T, PathResolveError> {
        let resolved_path = self.resolve_root_path(segments, db)?;
        let res: Result<ScopeDefItem, _> = resolved_path.clone().try_into();
        if let Ok(res) = res {
            if let Ok(res) = res.try_into() {
                return Ok(res);
            }
        }
        Err(PathResolveError::ExpectedItemKind {
            name: segments.last().unwrap().clone(),
            expected: T::NAME,
            found: resolved_path,
        })
    }

    /// `path` from `scope`, a scope of this map with the name `scope_name`. `instance` is
    /// the name of the instance that the path has led into already, if it has.
    fn resolve_names_in<'a>(
        &self,
        mut scope: LocalScopeId,
        mut scope_name: &'a Name,
        path: &'a [Name],
        mut instance: Option<&'a Name>,
        db: &dyn HirDefDB,
    ) -> Result<ResolvedPath, PathResolveError> {
        let (segments, name) =
            if let [segments @ .., name] = path { (segments, name) } else { unreachable!() };

        let mut arc;
        let mut current_map = self;

        for (i, segment) in segments.iter().enumerate() {
            match current_map.scopes[scope].children.get(segment) {
                Some(child) => scope = *child,
                None => match current_map.scopes[scope].declarations.get(segment) {
                    Some(ScopeDefItem::BlockId(block)) => match db.block_def_map(*block) {
                        Some(block_map) => {
                            arc = block_map;
                            current_map = &*arc;
                            scope = current_map.entry();
                        }
                        None => {
                            return Err(PathResolveError::NotFoundIn {
                                name: path[i + 1].clone(),
                                scope: segment.clone(),
                            })
                        }
                    },
                    // "Inside any module, each module instance and named begin-end block
                    // define a new branch of the hierarchy." (Verilog-AMS 2023, 6.7)
                    Some(ScopeDefItem::InstantiationId(inst)) => {
                        match current_map.instance_scope(*inst, db) {
                            Some(module) => {
                                scope = module;
                                instance = Some(segment);
                            }
                            None => {
                                return Err(PathResolveError::NotFoundIn {
                                    name: path[i + 1].clone(),
                                    scope: segment.clone(),
                                })
                            }
                        }
                    }
                    Some(ScopeDefItem::BranchId(branch))
                        if path.get(i + 1) == Some(&kw::potential) =>
                    {
                        let rem = &path[(i + 1)..];
                        if let [name] = rem {
                            return Ok(ResolvedPath::PotentialAttribute {
                                branch: *branch,
                                name: name.clone(),
                            });
                        } else {
                            return Err(PathResolveError::ExpectedNatureAttributeIdent {
                                found: rem.to_owned().into_boxed_slice(),
                            });
                        }
                    }

                    Some(ScopeDefItem::BranchId(branch)) if path.get(i + 1) == Some(&kw::flow) => {
                        let rem = &path[(i + 1)..];
                        if let [name] = rem {
                            return Ok(ResolvedPath::FlowAttriubte {
                                branch: *branch,
                                name: name.clone(),
                            });
                        } else {
                            return Err(PathResolveError::ExpectedNatureAttributeIdent {
                                found: rem.to_owned().into_boxed_slice(),
                            });
                        }
                    }

                    Some(found) => {
                        return Err(PathResolveError::ExpectedScope {
                            name: segment.clone(),
                            found: *found,
                        });
                    }
                    None => return Err(current_map.not_found_in(scope, segment, scope_name, db)),
                },
            }

            scope_name = segment;
        }

        // the scope is one of the map that the names of the path have led to: the map of
        // the last named block of them
        match current_map.scopes[scope].declarations.get(name) {
            Some(res) => {
                // "Potential and flow access for named and unnamed branches (including port
                // branches) can be done hierarchically." "Access of parameters can be done
                // hierarchically." "Analog user-defined functions can be accessed
                // hierarchically." "It shall be an error to access analog variables
                // hierarchically." "It shall be an error to assign to an analog variable
                // using hierarchical notation." (Verilog-AMS 2023, 6.7.1)
                let reached = matches!(
                    res,
                    ScopeDefItem::NodeId(_)
                        | ScopeDefItem::BranchId(_)
                        | ScopeDefItem::ParamId(_)
                        | ScopeDefItem::AliasParamId(_)
                        | ScopeDefItem::FunctionId(_)
                        | ScopeDefItem::BlockId(_)
                        | ScopeDefItem::InstantiationId(_)
                );
                match instance {
                    Some(instance) if !reached => Err(PathResolveError::NotReached {
                        name: name.clone(),
                        found: *res,
                        instance: instance.clone(),
                    }),
                    _ => Ok(ResolvedPath::ScopeDefItem(*res)),
                }
            }
            None => Err(current_map.not_found_in(scope, name, scope_name, db)),
        }
    }

    /// What is wrong with a name that the scope `scope` of this map, with the name
    /// `scope_name`, does not have
    fn not_found_in(
        &self,
        scope: LocalScopeId,
        name: &Name,
        scope_name: &Name,
        db: &dyn HirDefDB,
    ) -> PathResolveError {
        let array = match self.scopes[scope].origin {
            ScopeOrigin::Module(module) => array_of_instances(module, name, db),
            _ => None,
        };
        array.unwrap_or_else(|| PathResolveError::NotFoundIn {
            name: name.clone(),
            scope: scope_name.clone(),
        })
    }
}

/// What is wrong with `name`, which `module` has no item for, if it is about an array of
/// instances of the module. The array is no item of the module: its elements are, each
/// with the name `bus_bit_name(array, index)` (`x[0]`). `name` is the array without an
/// index (`x`), or the array with an index that it has no element for (`x[2]`).
fn array_of_instances(
    module: ModuleId,
    name: &Name,
    db: &dyn HirDefDB,
) -> Option<PathResolveError> {
    let loc = module.lookup(db);
    let tree = loc.item_tree(db);
    // the numbers of the elements of the array `array`, in rising order
    let elements = |array: &Name| -> Vec<i32> {
        let mut found: Vec<i32> = tree[loc.id]
            .items
            .iter()
            .filter_map(|item| match *item {
                ModuleItem::Instantiation(id) => {
                    let index = tree[id].array_index?;
                    (tree[id].name == bus_bit_name(array, index)).then_some(index)
                }
                _ => None,
            })
            .collect();
        found.sort_unstable();
        found
    };

    if let Some(first) = elements(name).first() {
        let element = bus_bit_name(name, *first);
        return Some(PathResolveError::ArrayOfInstances { name: name.clone(), element });
    }

    let (array, index) = name.strip_suffix(']')?.rsplit_once('[')?;
    index.parse::<i32>().ok()?;
    let array = Name::resolve(array);
    let found = elements(&array);
    let (low, high) = (*found.first()?, *found.last()?);
    let elements = match low == high {
        true => format!("whose one element is '{}'", bus_bit_name(&array, low)),
        false => format!(
            "whose elements are '{}' to '{}'",
            bus_bit_name(&array, low),
            bus_bit_name(&array, high)
        ),
    };
    Some(PathResolveError::NoElement { name: name.clone(), array, elements })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ResolvedPath {
    FlowAttriubte { branch: BranchId, name: Name },
    PotentialAttribute { branch: BranchId, name: Name },
    NatureAttribute(NodeId, Name, Name),
    ScopeDefItem(ScopeDefItem),
}

impl_display! {
    match ResolvedPath{
        ResolvedPath::FlowAttriubte{..}  => "nature attribute";
        ResolvedPath::PotentialAttribute{..} => "nature attribute";
        ResolvedPath::NatureAttribute(..) => "nature attribute";
        ResolvedPath::ScopeDefItem(item) => "{}", item.item_kind();
    }
}

impl_from!(ScopeDefItem for ResolvedPath);
