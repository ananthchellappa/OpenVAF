use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use arena::Arena;
use basedb::{AstId, ErasedAstId, FileId};
use indexmap::IndexMap;
use syntax::name::{AsName, Name};
use syntax::{ast, AstNode};

use super::diagnostics::DefDiagnostic;
use super::{
    ArrayDecl, ArrayElemId, DefMap, DefMapSource, LocalScopeId, Scope, ScopeDefItem, ScopeOrigin,
};
use crate::builtin::insert_module_builtin_scope;
use crate::db::HirDefDB;
use crate::item_tree::{
    parse_bus_bit_name, ArrayElem, BlockScopeItem, Function, FunctionItem, Instantiation, ItemTree,
    ItemTreeId, ItemTreeNode, Module, ModuleItem, Param, RootItem, Var,
};
use crate::{
    BlockId, BlockLoc, BranchId, DisciplineLoc, FunctionArgLoc, FunctionId, FunctionLoc,
    InstantiationId, Intern, ItemLoc, Lookup, ModuleId, ModuleLoc, NatureAttrLoc, NatureLoc,
    NodeLoc, ParamLoc, ScopeId, VarLoc,
};

/// The public `.name` every built-in ngspice device (`SPICEdev::DEVpublic`)
/// registers itself under -- i.e. exactly the set of strings that make a
/// same-named (case-insensitive) OSDI module's `.model` line ambiguous.
/// Collected from `.name = "..."` in every `src/spicelib/devices/*/*.c` in
/// this repo's `ngspice-46/` (see `check_reserved_module_name`); XSPICE
/// code-model names aren't included since those are opt-in and namespaced
/// differently. Deliberately best-effort, not derived at build time from
/// the actual ngspice source -- a missed/renamed entry just means no
/// warning for that one name, not a false positive.
const RESERVED_NGSPICE_DEVICE_NAMES: &[&str] = &[
    "ASRC",
    "B3SOIDD",
    "B3SOIFD",
    "B3SOIPD",
    "B4SOI",
    "BJT",
    "BSIM1",
    "BSIM2",
    "BSIM3",
    "BSIM3v0",
    "BSIM3v1",
    "BSIM3v32",
    "BSIM4",
    "BSIM4v5",
    "BSIM4v6",
    "BSIM4v7",
    "CCCS",
    "CCVS",
    "Capacitor",
    "CplLines",
    "CSwitch",
    "Diode",
    "HFET1",
    "HFET2",
    "HiSIM2",
    "HiSIMHV1",
    "HiSIMHV2",
    "Inductor",
    "Isource",
    "JFET",
    "JFET2",
    "LTRA",
    "MES",
    "MESA",
    "Mos1",
    "Mos2",
    "Mos3",
    "Mos6",
    "Mos9",
    "NBJT",
    "NBJT2",
    "NDEV",
    "NUMD",
    "NUMD2",
    "NUMOS",
    "Resistor",
    "SOI3",
    "Switch",
    "Tranline",
    "TransLine",
    "URC",
    "VBIC",
    "VCCS",
    "VCVS",
    "VDMOS",
    "Vsource",
    "hicum2",
    "mutual",
];

pub fn collect_root_def_map(db: &dyn HirDefDB, root_file: FileId) -> Arc<DefMap> {
    let tree = &db.item_tree(root_file);
    let scope_cnt = tree.data.natures.len() + tree.data.disciplines.len() + tree.data.modules.len();

    let mut collector = DefCollector {
        map: DefMap {
            scopes: Arena::with_capacity(scope_cnt),
            // nodes: Arena::with_capacity(tree.data.nets.len()),
            root_scope: LocalScopeId::from(0u32),
            src: DefMapSource::Root,
            diagnostics: Vec::new(),
        },
        tree,
        db,
        root_file,
        vector_branches: HashMap::new(),
    };

    collector.collect_root_map();

    Arc::new(collector.map)
}

pub fn collect_function_map(db: &dyn HirDefDB, function: FunctionId) -> Arc<DefMap> {
    let FunctionLoc { scope: ScopeId { root_file, local_scope, .. }, id } = function.lookup(db);
    let tree = &db.item_tree(root_file);

    let mut collector = DefCollector {
        map: DefMap {
            scopes: Arena::with_capacity(tree.data.modules.len() + 1),
            // nodes: Arena::with_capacity(tree.data.nets.len()),
            src: DefMapSource::Function(function),
            root_scope: LocalScopeId::from(0u32), // This will be changed once the scope has been created
            diagnostics: Vec::new(),
        },
        tree,
        db,
        root_file,
        vector_branches: HashMap::new(),
    };

    collector.collect_function_map(id, local_scope, function);

    Arc::new(collector.map)
}

pub fn collect_block_map(db: &dyn HirDefDB, block: BlockId) -> Option<Arc<DefMap>> {
    let BlockLoc { ast, parent } = block.lookup(db);

    let tree = &db.item_tree(parent.root_file);
    let items = &tree.block_scope(ast).scope_items;

    if items.is_empty() {
        return None;
    }

    let mut collector = DefCollector {
        map: DefMap {
            scopes: Arena::with_capacity(1),
            src: DefMapSource::Block(block),
            root_scope: LocalScopeId::from(0u32),
            diagnostics: Vec::new(),
        },
        tree,
        db,
        root_file: parent.root_file,
        vector_branches: HashMap::new(),
    };

    collector.collect_block_map(block, items);

    Some(Arc::new(collector.map))
}

struct DefCollector<'a> {
    map: DefMap,
    tree: &'a ItemTree,
    db: &'a dyn HirDefDB,
    root_file: FileId,
    /// The vector branches that are declared so far (`branch (a, b) br;` with a bus as a
    /// terminal, Verilog-AMS 2023, 3.12), by their scope and their name, each with its
    /// first element. A vector branch is declared element by element (`br[0]`, `br[1]`): its
    /// name itself is in no scope, and is declared once in its scope all the same.
    vector_branches: HashMap<(LocalScopeId, Name), BranchId>,
}

impl DefCollector<'_> {
    fn collect_function_map(
        &mut self,
        item_tree: ItemTreeId<Function>,
        parent_module: LocalScopeId,
        id: FunctionId,
    ) {
        debug_assert_eq!(self.map.src, DefMapSource::Function(id));

        let root_def_map = self.db.def_map(self.root_file);

        // parent is a placeholder here...
        let scope = self.new_scope(ScopeOrigin::Function(id), LocalScopeId::from(0u32));
        assert_eq!(scope, self.map.entry());

        self.map[scope]
            .declarations
            .insert(self.tree[item_tree].name.clone(), ScopeDefItem::FunctionReturn(id));

        for item in &self.tree[item_tree].items {
            match *item {
                FunctionItem::Scope(ast) => self.collect_block_scope(scope, ast),

                FunctionItem::Parameter(id) => self.insert_param_decl(scope, id),
                FunctionItem::Variable(id) => self.insert_var_decl(scope, id),
                FunctionItem::FunctionArg(arg) => {
                    // an argument that is an array: its name is that of the array of its
                    // elements, which are variables of the function
                    // (`item_tree::FunctionArg::elems`)
                    if self.tree[item_tree].args[arg].is_array() {
                        continue;
                    }
                    let id = FunctionArgLoc { fun: id, id: arg }.intern(self.db);
                    self.insert_decl(scope, self.tree[item_tree].args[arg].name.clone(), id)
                }
            }
        }

        let root = self.new_root_scope(ScopeOrigin::Root);
        self.map.root_scope = root;
        debug_assert_eq!(self.map.root(), root);

        // Copy the modules and their parameters since these are the only declarations outside
        // of the function itself that are accessible insdie an analog function
        let main_root_scope = &root_def_map.scopes[root_def_map.root()];

        let mut parent_module_ = None;

        for (module_name, scope_id) in main_root_scope.children.iter() {
            let scope = &root_def_map[*scope_id];

            if let ScopeOrigin::Module(module) = scope.origin {
                let declarations = scope
                    .declarations
                    .iter()
                    .filter_map(|(name, decl)| {
                        matches!(decl, ScopeDefItem::ParamId(_) | ScopeDefItem::FunctionId(_))
                            .then(|| (name.clone(), *decl))
                    })
                    .collect();

                debug_assert_eq!(scope.parent, Some(root_def_map.root()));

                let scope = Scope {
                    origin: scope.origin,
                    parent: Some(root),
                    children: IndexMap::default(),
                    declarations,
                    // a function sees the parameters of its module, so their arrays, and
                    // not its variables
                    arrays: scope
                        .arrays
                        .iter()
                        .filter(|(_, array)| matches!(array.first, ArrayElemId::Param(_)))
                        .map(|(name, array)| (name.clone(), array.clone()))
                        .collect(),
                };

                debug_assert_eq!(scope.parent, Some(root));
                let scope = self.map.scopes.push_and_get_key(scope);

                if *scope_id == parent_module {
                    parent_module_ = Some(scope);
                }

                self.map.scopes[root].children.insert(module_name.clone(), scope);
                self.map.scopes[root].declarations.insert(module_name.clone(), module.into());
            }
        }

        assert!(parent_module_.is_some(), "parent module was not among the root modules");
        self.map[scope].parent = parent_module_;
    }

    fn collect_block_map(&mut self, id: BlockId, items: &[BlockScopeItem]) {
        let scope = self.new_root_scope(id.into());
        debug_assert_eq!(scope, self.map.entry());
        for item in items {
            match *item {
                BlockScopeItem::Scope(ast) => {
                    if let Some(name) = &self.tree.block_scope(ast).name {
                        let loc = BlockLoc {
                            ast,
                            parent: ScopeId {
                                root_file: self.root_file,
                                local_scope: scope,
                                src: self.map.src,
                            },
                        };
                        let id = loc.intern(self.db);
                        self.insert_decl(scope, name.clone(), id);
                    } else {
                        debug_assert!(false)
                    }
                }
                BlockScopeItem::Parameter(id) => self.insert_param_decl(scope, id),
                BlockScopeItem::Variable(id) => self.insert_var_decl(scope, id),
            }
        }
    }

    // Verilog-ams standard does not specify any way to access user-defined discipline attributes
    // I am guessing this is an oversight but until this is clarified we are not adding this
    // TODO talk to committee about discipline attributes

    fn collect_root_map(&mut self) {
        let root_scope = self.new_root_scope(ScopeOrigin::Root);

        debug_assert_eq!(root_scope, self.map.entry());
        debug_assert_eq!(root_scope, self.map.root());

        // Pass 1: predeclare every module's name (and open its scope)
        // before looking at any module's internal items, so a module
        // instantiation can forward-reference a module declared later in
        // the same file (module declaration order is not significant in
        // Verilog-A, unlike this collector's original single forward pass).
        let mut modules = Vec::new();
        for item in &*self.tree.top_level {
            match *item {
                RootItem::Module(module) => {
                    let (module_id, scope) = self.predeclare_module(module, root_scope);
                    modules.push((module, module_id, scope));
                }
                RootItem::Nature(nature) => {
                    let id = NatureLoc { root_file: self.root_file, id: nature }.intern(self.db);
                    self.insert_decl(root_scope, self.tree[nature].name.clone(), id);
                    if let Some((name, attr)) = self.tree[nature].access.clone() {
                        self.insert_decl(
                            root_scope,
                            name,
                            ScopeDefItem::NatureAccess(
                                NatureAttrLoc { nature: id, id: attr }.intern(self.db).into(),
                            ),
                        )
                    }
                }
                RootItem::Discipline(discipline) => {
                    self.insert_decl(
                        root_scope,
                        self.tree[discipline].name.clone(),
                        DisciplineLoc { root_file: self.root_file, id: discipline }.intern(self.db),
                    );
                }
            }
        }

        // Pass 2: now that every module name in the file is resolvable,
        // check for instantiation cycles and collect each module's
        // internal items (including resolving/diagnosing its
        // instantiations).
        self.check_instantiation_cycles(&modules);
        for &(item_tree, module_id, scope) in &modules {
            self.collect_module_items(item_tree, module_id, scope, root_scope);
        }
    }

    fn predeclare_module(
        &mut self,
        item_tree: ItemTreeId<Module>,
        parent_scope: LocalScopeId,
    ) -> (crate::ModuleId, LocalScopeId) {
        let module_id = ModuleLoc { id: item_tree, scope: self.next_scope() }.intern(self.db);
        let scope = self.new_scope(ScopeOrigin::Module(module_id), parent_scope);
        let module = &self.tree[item_tree];
        self.insert_scope(parent_scope, scope, module.name.clone(), module_id);
        insert_module_builtin_scope(&mut self.map.scopes[scope].declarations);
        self.check_reserved_module_name(module);
        (module_id, scope)
    }

    /// Warns (via the `reserved_module_name` lint, off by default, enabled
    /// with `--warn reserved_module_name`) when a
    /// module's name collides case-insensitively with one of ngspice's
    /// built-in native SPICE device type names -- `.model <name>
    /// <this module>` in a netlist then silently binds to ngspice's
    /// built-in device instead of the OSDI one, a real (and otherwise
    /// silent) footgun. See `RESERVED_NGSPICE_DEVICE_NAMES`'s doc comment
    /// for how this list was derived.
    fn check_reserved_module_name(&mut self, module: &Module) {
        let name = module.name.to_string();
        if let Some(&builtin) =
            RESERVED_NGSPICE_DEVICE_NAMES.iter().find(|b| b.eq_ignore_ascii_case(&name))
        {
            self.map.diagnostics.push(DefDiagnostic::ReservedModuleName {
                ast_id: module.ast_id.into(),
                module: module.name.clone(),
                builtin,
            });
        }
    }

    /// DFS over the file's module-instantiation graph, diagnosing any cycle
    /// (a module directly or transitively instantiating itself) instead of
    /// letting the elaboration pass recurse forever trying to flatten it.
    fn check_instantiation_cycles(
        &mut self,
        modules: &[(ItemTreeId<Module>, ModuleId, LocalScopeId)],
    ) {
        #[derive(Clone, Copy, PartialEq)]
        enum Color {
            White,
            Gray,
            Black,
        }

        let mut color: std::collections::HashMap<ItemTreeId<Module>, Color> =
            modules.iter().map(|&(id, ..)| (id, Color::White)).collect();
        let by_name: std::collections::HashMap<Name, ItemTreeId<Module>> =
            modules.iter().map(|&(id, ..)| (self.tree[id].name.clone(), id)).collect();

        fn instantiated_modules<'a>(
            tree: &'a ItemTree,
            module: ItemTreeId<Module>,
            by_name: &'a std::collections::HashMap<Name, ItemTreeId<Module>>,
        ) -> impl Iterator<Item = (ItemTreeId<Module>, ErasedAstId)> + 'a {
            tree[module].items.iter().filter_map(move |item| match *item {
                ModuleItem::Instantiation(id) => {
                    let inst = &tree[id];
                    by_name.get(&inst.module).map(|&target| (target, inst.ast_id.into()))
                }
                _ => None,
            })
        }

        fn visit(
            tree: &ItemTree,
            module: ItemTreeId<Module>,
            by_name: &std::collections::HashMap<Name, ItemTreeId<Module>>,
            color: &mut std::collections::HashMap<ItemTreeId<Module>, Color>,
            diagnostics: &mut Vec<DefDiagnostic>,
        ) {
            color.insert(module, Color::Gray);
            for (target, ast_id) in instantiated_modules(tree, module, by_name) {
                match color.get(&target).copied().unwrap_or(Color::Black) {
                    Color::Gray => diagnostics.push(DefDiagnostic::CyclicInstantiation {
                        ast_id,
                        module: tree[target].name.clone(),
                    }),
                    Color::White => visit(tree, target, by_name, color, diagnostics),
                    Color::Black => (),
                }
            }
            color.insert(module, Color::Black);
        }

        for &(id, ..) in modules {
            if color.get(&id).copied() == Some(Color::White) {
                visit(self.tree, id, &by_name, &mut color, &mut self.map.diagnostics);
            }
        }
    }

    fn collect_module_items(
        &mut self,
        item_tree: ItemTreeId<Module>,
        module_id: crate::ModuleId,
        scope: LocalScopeId,
        root_scope: LocalScopeId,
    ) {
        let module = &self.tree[item_tree];
        let mut seen_instantiations = HashSet::new();

        // The name of a vector branch is declared once in its scope, like any other name,
        // and what is declared twice is reported once, with that name: not once for each
        // element `br[0]`, `br[1]` that has the name of a bit of a bus, of an element of an
        // array or of another vector branch. For that the buses and the arrays of
        // instances that are declared so far are kept here by their names, each with its
        // first bit or instance: they are declared piece by piece as well, and their names
        // themselves are in no scope. (Only a module with a vector branch needs them.)
        let has_vector_branches = !module.vector_branches.is_empty();
        let mut pieces: HashMap<Name, ScopeDefItem> = HashMap::new();
        // the buses that have the name of a vector branch and were reported
        let mut reported_buses = HashSet::new();
        // the vector branch whose elements are being declared has its error
        let mut vector_reported = false;

        for item in &module.items {
            match *item {
                ModuleItem::Scope(ast) => self.collect_block_scope(scope, ast),

                ModuleItem::Node(id) => {
                    let name = module.nodes[id].name.clone();
                    let node = NodeLoc { module: module_id, id }.intern(self.db);
                    // the bus that the node is a bit of
                    let bus = parse_bus_bit_name(&name)
                        .filter(|_| has_vector_branches)
                        .filter(|(base, bit)| {
                            module
                                .buses
                                .iter()
                                .any(|bus| bus.base_name == *base && bus.contains_bit(*bit))
                        })
                        .map(|(base, _)| base);
                    let Some(bus) = bus else {
                        self.insert_decl(scope, name, node);
                        continue;
                    };
                    match self.vector_branches.get(&(scope, bus.clone())) {
                        // A bus with the name of a vector branch: reported once for the
                        // bus. Its bits are declared without a word: that some of them
                        // have the names of elements of the vector branch is the same
                        // error.
                        Some(&vector) => {
                            if reported_buses.insert(bus.clone()) {
                                self.map.diagnostics.push(DefDiagnostic::AlreadyDeclared {
                                    old: vector.into(),
                                    new: node.into(),
                                    name: bus.clone(),
                                });
                            }
                            self.map.scopes[scope].declarations.insert(name, node.into());
                        }
                        None => self.insert_decl(scope, name, node),
                    }
                    pieces.entry(bus).or_insert_with(|| node.into());
                }
                ModuleItem::Branch(id) => match &self.tree[id].elem {
                    None => self.insert_item_decl(scope, self.tree[id].name.clone(), id),
                    // an element of a vector branch
                    Some(elem) => {
                        let branch: BranchId = self.item_id(scope, id);
                        if elem.pos == 0 {
                            let declared = &self.map.scopes[scope];
                            let old = (declared.declarations.get(&elem.vector).copied())
                                .or_else(|| {
                                    declared.arrays.get(&elem.vector).map(|it| it.first.into())
                                })
                                .or_else(|| {
                                    let vector = (scope, elem.vector.clone());
                                    self.vector_branches.get(&vector).map(|&first| first.into())
                                });
                            // a bus or an array of instances
                            let piece = pieces.get(&elem.vector).filter(|_| old.is_none());
                            // A bus port has its first bit where the head of the module
                            // names it and its other bits where its range is declared:
                            // those that follow are of the bus that is reported here.
                            if let Some(ScopeDefItem::NodeId(_)) = piece {
                                reported_buses.insert(elem.vector.clone());
                            }
                            let old = old.or(piece.copied());
                            vector_reported = old.is_some();
                            if let Some(old) = old {
                                self.map.diagnostics.push(DefDiagnostic::AlreadyDeclared {
                                    old,
                                    new: branch.into(),
                                    name: elem.vector.clone(),
                                });
                            }
                            self.vector_branches.insert((scope, elem.vector.clone()), branch);
                        }
                        let name = self.tree[id].name.clone();
                        let declarations = &mut self.map.scopes[scope].declarations;
                        let old = declarations.insert(name.clone(), branch.into());
                        // An element with a name that is declared where the name of the
                        // vector branch is not: that of an escaped identifier (`\br[0] `).
                        // Once for the vector branch as well.
                        if let (Some(old), false) = (old, vector_reported) {
                            vector_reported = true;
                            self.map.diagnostics.push(DefDiagnostic::AlreadyDeclared {
                                old,
                                new: branch.into(),
                                name,
                            });
                        }
                    }
                },
                ModuleItem::Parameter(id) => self.insert_param_decl(scope, id),
                ModuleItem::Variable(id) => self.insert_var_decl(scope, id),
                ModuleItem::Function(id) => {
                    self.insert_item_decl(scope, self.tree[id].name.clone(), id)
                }
                ModuleItem::AliasParameter(id) => {
                    self.insert_item_decl(scope, self.tree[id].name.clone(), id)
                }
                ModuleItem::Instantiation(id) => {
                    let inst = &self.tree[id];
                    // Every array element of the same `InstanceUnit` shares
                    // one AST node; only cross-check it against the target
                    // module once (still declare each element's name).
                    let first_for_unit = seen_instantiations.insert((inst.ast_id, inst.unit_idx));
                    // the array of instances that the instance is one of
                    let array = inst
                        .array_index
                        .filter(|_| has_vector_branches)
                        .and_then(|index| inst.name.strip_suffix(&format!("[{index}]")))
                        .map(Name::resolve);
                    let Some(array) = array else {
                        self.collect_instantiation(id, scope, root_scope, first_for_unit, true);
                        continue;
                    };
                    let instance: InstantiationId = self.item_id(scope, id);
                    let vector = self.vector_branches.get(&(scope, array.clone())).copied();
                    // An array of instances with the name of a vector branch: reported once
                    // for the array, as for a bus.
                    if let Some(vector) = vector {
                        if first_for_unit {
                            self.map.diagnostics.push(DefDiagnostic::AlreadyDeclared {
                                old: vector.into(),
                                new: instance.into(),
                                name: array.clone(),
                            });
                        }
                        let declarations = &mut self.map.scopes[scope].declarations;
                        declarations.insert(inst.name.clone(), instance.into());
                    }
                    let declare = vector.is_none();
                    self.collect_instantiation(id, scope, root_scope, first_for_unit, declare);
                    pieces.entry(array).or_insert_with(|| instance.into());
                }
                ModuleItem::NamedEvent(id) => {
                    self.insert_item_decl(scope, self.tree[id].name.clone(), id)
                }
                ModuleItem::Genvar(id) => {
                    self.insert_item_decl(scope, self.tree[id].name.clone(), id)
                }
            }
        }

        // A bus is declared bit by bit (`n[0]`, `n[1]`): its name itself is in no scope.
        // "A name that is a genvar and something else is an error": a genvar with the
        // name of one is declared twice. As with any other name, the one that comes second
        // is reported. (The name of an array variable is known to its scope:
        // `insert_var_decl`.)
        let mut reported = HashSet::new();
        for bus in &module.buses {
            let declarations = &self.map.scopes[scope].declarations;
            let Some((genvar_pos, _, genvar @ ScopeDefItem::GenvarId(_))) =
                declarations.get_full(&bus.base_name)
            else {
                continue;
            };
            let Some((bit_pos, _, bit)) = declarations.get_full(&bus.bit_name(bus.min_max().0))
            else {
                continue;
            };
            // a bus that is declared as a port and as a net is in the list twice
            if !reported.insert(&bus.base_name) {
                continue;
            }
            let (old, new) = if genvar_pos < bit_pos { (*genvar, *bit) } else { (*bit, *genvar) };
            self.map.diagnostics.push(DefDiagnostic::AlreadyDeclared {
                old,
                new,
                name: bus.base_name.clone(),
            })
        }
    }

    fn collect_instantiation(
        &mut self,
        id: ItemTreeId<Instantiation>,
        scope: LocalScopeId,
        root_scope: LocalScopeId,
        check_against_target: bool,
        declare: bool,
    ) {
        let inst = self.tree[id].clone();
        let ast_id: ErasedAstId = inst.ast_id.into();

        // Insert the instance name into the module's own scope so
        // "duplicate declaration" diagnostics fire consistently with other
        // item kinds; hierarchical dot-access into an instance is not
        // supported. (`declare` is false for one of an array of instances with the name
        // of a vector branch, which is declared and reported where the items of the
        // module are collected.)
        if declare {
            self.insert_item_decl(scope, inst.name.clone(), id);
        }

        let target = match self.map.scopes[root_scope].declarations.get(&inst.module) {
            Some(ScopeDefItem::ModuleId(target)) => *target,
            _ => {
                self.map.diagnostics.push(DefDiagnostic::UnknownInstantiatedModule {
                    ast_id,
                    module: inst.module.clone(),
                });
                return;
            }
        };

        if !check_against_target {
            return;
        }

        let target_tree_id = target.lookup(self.db).id;
        let target_module = &self.tree[target_tree_id];
        // "Local parameter declarations are not considered when assigning by order"
        // (Verilog-AMS 2023, 6.3.2), and a local parameter cannot be assigned by name
        // (3.4.5).
        let params_of = |local: bool| -> Vec<Name> {
            target_module
                .items
                .iter()
                .filter_map(|item| match item {
                    ModuleItem::Parameter(p) if self.tree[*p].is_local == local => {
                        Some(self.tree[*p].name.clone())
                    }
                    _ => None,
                })
                .collect()
        };
        let expected_params = params_of(false);
        let local_params = params_of(true);
        let ast_id_map = self.db.ast_id_map(self.root_file);
        let root = self.db.parse(self.root_file).tree();
        let ast = ast_id_map.get(inst.ast_id).to_node(root.syntax());
        let Some(unit) = ast.instance_units().nth(inst.unit_idx) else { return };

        // The ports as the header of the module lists them, a bus port once: an
        // instantiation connects a port, not its bits (Verilog-AMS 2023, 6.5.4 and 6.5.5:
        // "The name of port cannot be a bit select or a part select").
        let port_names: Vec<Name> =
            ast_id_map.get(target_module.ast_id).to_node(root.syntax()).header_port_names();

        if let Some(port_conns) = unit.port_conns() {
            let conns: Vec<_> = port_conns.port_conns().collect();
            let by_name = conns.iter().filter(|conn| conn.name().is_some()).count();
            if by_name != 0 && by_name != conns.len() {
                // "The two types of module port connections can not be mixed; connections
                // to the ports of a particular module instance shall be all by order or
                // all by name." (6.5.5)
                self.map.diagnostics.push(DefDiagnostic::MixedInstancePorts {
                    ast_id,
                    instance: inst.name.clone(),
                    module: inst.module.clone(),
                });
            } else if by_name == 0 {
                // "When a module is instantiated, all of its ports need not be connected."
                // (6.5.6): a list by order may be shorter than that of the ports
                if conns.len() > port_names.len() {
                    self.map.diagnostics.push(DefDiagnostic::TooManyInstancePorts {
                        ast_id,
                        instance: inst.name.clone(),
                        module: inst.module.clone(),
                        expected: port_names.len(),
                        found: conns.len(),
                    });
                }
            } else {
                let mut connected: Vec<Name> = Vec::new();
                let mut twice: Vec<Name> = Vec::new();
                for name in conns.iter().filter_map(|conn| conn.name()) {
                    let name = name.as_name();
                    if !port_names.contains(&name) {
                        // "The name of port shall be the name specified in the module
                        // definition." (6.5.5)
                        self.map.diagnostics.push(DefDiagnostic::UnknownInstancePort {
                            ast_id,
                            instance: inst.name.clone(),
                            module: inst.module.clone(),
                            port: name,
                        });
                    } else if !connected.contains(&name) {
                        connected.push(name);
                    } else if !twice.contains(&name) {
                        self.map.diagnostics.push(DefDiagnostic::InstancePortConnectedTwice {
                            ast_id,
                            instance: inst.name.clone(),
                            module: inst.module.clone(),
                            port: name.clone(),
                        });
                        twice.push(name);
                    }
                }
            }
        }

        if let Some(overrides) = ast.param_overrides() {
            let assigns: Vec<_> = overrides.param_assigns().collect();
            let by_name = assigns.iter().filter(|assign| assign.dot_token().is_some()).count();
            if by_name != 0 && by_name != assigns.len() {
                // "list_of_parameter_assignments ::= ordered_parameter_assignment { ,
                // ordered_parameter_assignment } | named_parameter_assignment { ,
                // named_parameter_assignment }" (Syntax 6-2). What stands by order beside a
                // name was dropped without a word.
                self.map.diagnostics.push(DefDiagnostic::MixedInstanceParams {
                    ast_id,
                    instance: inst.name.clone(),
                    module: inst.module.clone(),
                });
            } else if by_name == 0 {
                if assigns.len() > expected_params.len() {
                    self.map.diagnostics.push(DefDiagnostic::TooManyInstanceParams {
                        ast_id,
                        instance: inst.name.clone(),
                        module: inst.module.clone(),
                        expected: expected_params.len(),
                        found: assigns.len(),
                    });
                }
            } else {
                // An alias "allows an alternate name to be used when overriding module
                // parameter values" (3.4.7): the name and what it stands for, a parameter or
                // a hierarchical system parameter (`aliasparam m = $mfactor;`)
                let aliases: Vec<(Name, Option<Name>)> = target_module
                    .items
                    .iter()
                    .filter_map(|item| match item {
                        ModuleItem::AliasParameter(alias) => {
                            let alias = &self.tree[*alias];
                            let src =
                                alias.src.as_ref().and_then(|path| match &path.segments[..] {
                                    [name] if !path.is_root_path => Some(name.clone()),
                                    _ => None,
                                });
                            Some((alias.name.clone(), src))
                        }
                        _ => None,
                    })
                    .collect();
                // the parameters that are named, each with the name that is written
                let mut named: Vec<(Name, Name)> = Vec::new();
                let mut twice: Vec<Name> = Vec::new();
                for assign in &assigns {
                    if let Some(param) = assign.sys_fun() {
                        self.map.diagnostics.push(DefDiagnostic::InstanceSystemParam {
                            ast_id,
                            instance: inst.name.clone(),
                            param: param.as_name(),
                            alias: None,
                        });
                        continue;
                    }
                    let Some(name) = assign.name() else { continue };
                    let name = name.as_name();
                    let param = match aliases.iter().find(|(alias, _)| *alias == name) {
                        Some((_, Some(param))) => param.clone(),
                        // its declaration has the error
                        Some((_, None)) => continue,
                        None => name.clone(),
                    };
                    if param.starts_with('$') {
                        self.map.diagnostics.push(DefDiagnostic::InstanceSystemParam {
                            ast_id,
                            instance: inst.name.clone(),
                            param,
                            alias: Some(name),
                        });
                    } else if local_params.contains(&param) {
                        self.map.diagnostics.push(DefDiagnostic::LocalInstanceParam {
                            ast_id,
                            instance: inst.name.clone(),
                            module: inst.module.clone(),
                            param: name,
                        });
                    } else if !expected_params.contains(&param) {
                        self.map.diagnostics.push(DefDiagnostic::UnknownInstanceParam {
                            ast_id,
                            instance: inst.name.clone(),
                            module: inst.module.clone(),
                            param: name,
                        });
                    } else if let Some((_, first)) = named.iter().find(|(it, _)| *it == param) {
                        // "Once a parameter is assigned a value, there shall not be another
                        // assignment to this parameter name." (6.3.3); by its name and by an
                        // alias, or by two aliases (3.4.7). The last one was taken.
                        if !twice.contains(&param) {
                            self.map.diagnostics.push(DefDiagnostic::InstanceParamAssignedTwice {
                                ast_id,
                                instance: inst.name.clone(),
                                module: inst.module.clone(),
                                param: param.clone(),
                                first: first.clone(),
                                second: name,
                            });
                            twice.push(param);
                        }
                    } else {
                        named.push((param, name));
                    }
                }
            }
        }
    }

    fn collect_block_scope(&mut self, scope: LocalScopeId, ast: AstId<ast::BlockStmt>) {
        let loc = BlockLoc {
            ast,
            parent: ScopeId { root_file: self.root_file, local_scope: scope, src: self.map.src },
        };
        let id = loc.intern(self.db);
        self.insert_decl(
            scope,
            self.tree
                .block_scope(ast)
                .name
                .clone()
                .expect("Item tree must only contain named blocks"),
            id,
        );
    }

    fn next_scope(&self) -> ScopeId {
        ScopeId {
            root_file: self.root_file,
            local_scope: self.map.scopes.next_key(),
            src: self.map.src,
        }
    }

    fn new_scope(&mut self, origin: ScopeOrigin, parent: LocalScopeId) -> LocalScopeId {
        self.map.scopes.push_and_get_key(Scope {
            origin,
            parent: Some(parent),
            children: IndexMap::default(),
            declarations: IndexMap::default(),
            arrays: IndexMap::default(),
        })
    }

    fn new_root_scope(&mut self, origin: ScopeOrigin) -> LocalScopeId {
        self.map.scopes.push_and_get_key(Scope {
            origin,
            parent: None,
            children: IndexMap::default(),
            declarations: IndexMap::default(),
            arrays: IndexMap::default(),
        })
    }

    fn insert_scope(
        &mut self,
        parent: LocalScopeId,
        scope: LocalScopeId,
        name: Name,
        id: impl Into<ScopeDefItem>,
    ) {
        self.insert_decl(parent, name.clone(), id);
        self.map.scopes[parent].children.entry(name).or_insert(scope);
    }

    fn insert_item_decl<N>(&mut self, dst: LocalScopeId, name: Name, item_tree: ItemTreeId<N>)
    where
        N: ItemTreeNode,
        ItemLoc<N>: Intern,
        <ItemLoc<N> as Intern>::ID: Into<ScopeDefItem>,
    {
        let decl = self.item_id(dst, item_tree);
        self.insert_decl(dst, name, decl)
    }

    /// The id of the item `item_tree` as it is declared in the scope `dst`.
    fn item_id<N>(&self, dst: LocalScopeId, item_tree: ItemTreeId<N>) -> <ItemLoc<N> as Intern>::ID
    where
        N: ItemTreeNode,
        ItemLoc<N>: Intern,
    {
        ItemLoc {
            scope: ScopeId { root_file: self.root_file, local_scope: dst, src: self.map.src },
            id: item_tree,
        }
        .intern(self.db)
    }

    /// Declares a variable. The element at the left bound of an array (`real x[0:3];`)
    /// declares the array as well, under the name of the array.
    fn insert_var_decl(&mut self, dst: LocalScopeId, item_tree: ItemTreeId<Var>) {
        let var = &self.tree[item_tree];
        let name = var.name.clone();
        let array = var.elem.as_ref().filter(|elem| elem.pos == 0).cloned();
        let id = VarLoc {
            scope: ScopeId { root_file: self.root_file, local_scope: dst, src: self.map.src },
            id: item_tree,
        }
        .intern(self.db);
        if var.elem.is_some() {
            // an element is declared twice only if its array is, which is reported for the
            // name of the array
            self.map.scopes[dst].declarations.insert(name, id.into());
        } else {
            self.insert_decl(dst, name, id);
        }
        if let Some(elem) = array {
            self.insert_array_decl(dst, elem, ArrayElemId::Var(id));
        }
    }

    /// Declares a parameter. The element at the left bound of an array (`parameter real
    /// c[0:3] = '{...};`) declares the array as well, under the name of the array.
    fn insert_param_decl(&mut self, dst: LocalScopeId, item_tree: ItemTreeId<Param>) {
        let param = &self.tree[item_tree];
        let name = param.name.clone();
        let array = param.elem.as_ref().filter(|elem| elem.pos == 0).cloned();
        let id = ParamLoc {
            scope: ScopeId { root_file: self.root_file, local_scope: dst, src: self.map.src },
            id: item_tree,
        }
        .intern(self.db);
        if param.elem.is_some() {
            // as for the element of an array variable
            self.map.scopes[dst].declarations.insert(name, id.into());
        } else {
            self.insert_decl(dst, name, id);
        }
        if let Some(elem) = array {
            self.insert_array_decl(dst, elem, ArrayElemId::Param(id));
        }
    }

    /// Declares the array of the element `first`, which stands at its left bound.
    fn insert_array_decl(&mut self, dst: LocalScopeId, elem: ArrayElem, first: ArrayElemId) {
        let ArrayElem { array, dims, .. } = elem;
        // the name of the array is declared twice if it names something else or another
        // array of this scope; the array that comes second is the one that an index
        // selects from
        let scope = &mut self.map.scopes[dst];
        let other = scope.declarations.get(&array).copied();
        let old_array = scope.arrays.insert(array.clone(), ArrayDecl { dims, first });
        // or a vector branch of this scope, which is declared element by element as well
        let vector = self.vector_branch_named(dst, &array);
        if let Some(old) = other.or(old_array.map(|old| old.first.into())).or(vector) {
            self.map.diagnostics.push(DefDiagnostic::AlreadyDeclared {
                new: first.into(),
                old,
                name: array,
            })
        }
    }

    /// The first element of the vector branch `name` of the scope `dst`, for a declaration that
    /// takes the name. The vector branch stays one of the scope: what is declared with its
    /// name later has that name twice as well, also a bus and an array of instances, whose
    /// names themselves are in no scope.
    fn vector_branch_named(&self, dst: LocalScopeId, name: &Name) -> Option<ScopeDefItem> {
        if self.vector_branches.is_empty() {
            return None;
        }
        self.vector_branches.get(&(dst, name.clone())).map(|&first| first.into())
    }

    fn insert_decl(&mut self, dst: LocalScopeId, name: Name, decl: impl Into<ScopeDefItem>) {
        let decl = decl.into();
        // The name of a vector branch of this scope: declared twice. The elements of the
        // vector branch keep their names. A declaration that has taken the name since (a
        // third one of the name) is what is reported below, once.
        if let Some(vector) = self.vector_branch_named(dst, &name) {
            let scope = &self.map.scopes[dst];
            if !scope.declarations.contains_key(&name) && !scope.arrays.contains_key(&name) {
                self.map.diagnostics.push(DefDiagnostic::AlreadyDeclared {
                    new: decl,
                    old: vector,
                    name: name.clone(),
                });
            }
        }
        // the name of an array of this scope: declared twice. Without an index the name
        // is what is declared here.
        if let Some(array) = self.map.scopes[dst].arrays.get(&name) {
            self.map.diagnostics.push(DefDiagnostic::AlreadyDeclared {
                new: decl,
                old: array.first.into(),
                name: name.clone(),
            });
        }
        if let Some(old_decl) = self.map.scopes[dst].declarations.insert(name.clone(), decl) {
            self.map.diagnostics.push(DefDiagnostic::AlreadyDeclared {
                new: decl,
                old: old_decl,
                name,
            })
        }
    }
}
