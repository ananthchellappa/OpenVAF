use ordered_float::OrderedFloat;
use std::mem;
use std::sync::Arc;

use ahash::AHashMap;
use arena::IdxRange;
use basedb::{AstId, AstIdMap, ErasedAstId, FileId};
use syntax::ast::{self, ParamRef, PathSegmentKind};
use syntax::name::{kw, AsIdent, AsName, Name};
use syntax::{match_ast, AstNode, ConstExprValue, SyntaxKind, WalkEvent};
use typed_index_collections::TiVec;

use super::{
    ArrayDims, ArrayElem, Block, Branch, BranchElem, BranchKind, BusDecl, BusPart, Discipline,
    DisciplineAttr, DisciplineAttrKind, Domain, Function, FunctionArg, FunctionItem, Genvar,
    Instantiation, ItemTree, ItemTreeDiagnostic, ItemTreeId, Module, ModuleItem, NamedEvent,
    Nature, NatureAttr, NatureRef, NatureRefKind, Net, NoBusPart, Node, NodeTypeDecl, Param, Port,
    RangeOwner, RootItem, Var, VectorTerminal, MAX_ARRAY_LEN, MAX_ARRAY_PARAM_LEN,
};
// use tracing::trace;
use crate::db::HirDefDB;
use crate::genvar_expr::{self, NoValue};
use crate::item_tree::AliasParam;
use crate::pattern;
use crate::types::AsType;
use crate::{LocalFunctionArgId, LocalNodeId, Path, Type};

/// Tries to constant-fold a `[msb:lsb]` width clause into two integers.
/// Only literal integers (optionally unary-negated) are supported, matching
/// `ast::Expr::as_constexprval`. Returns `None` if either bound is missing or
/// not a constant integer.
fn fold_width_range(range: &ast::Range) -> Option<(i32, i32)> {
    let msb = range.start()?.as_constexprval()?;
    let lsb = range.end()?.as_constexprval()?;
    match (msb, lsb) {
        (ConstExprValue::Int(msb), ConstExprValue::Int(lsb)) => Some((msb, lsb)),
        _ => None,
    }
}

/// The range `[msb:lsb]` of a bus (a net or a port): two genvar expressions without a
/// genvar, that is integer literals and the integer operators (``[0:`W-1]``). The nodes of
/// a module are fixed when it is compiled, so a macro can set the range and a parameter
/// can not ([`genvar_expr::eval_const`]). `None` if a bound is missing, is no such
/// expression or has no value (an overflow, a division by zero).
fn fold_bus_range(range: &ast::Range) -> Option<(i32, i32)> {
    let bound = |bound: Option<ast::Expr>| genvar_expr::eval_const(&bound?).ok();
    Some((bound(range.start())?, bound(range.end())?))
}

fn is_input(direction: &Option<ast::Direction>) -> bool {
    direction.as_ref().map_or(false, |it| it.input_token().is_some() || it.inout_token().is_some())
}

fn is_output(direction: &Option<ast::Direction>) -> bool {
    direction.as_ref().map_or(false, |it| it.output_token().is_some() || it.inout_token().is_some())
}

/// What `Ctx::lower_branch` keeps of the declaration of a branch beside its `BranchKind`,
/// for the post-passes that run once the buses of the module are known
/// (`check_branch_bus_refs`, `expand_vector_branches`).
struct BranchForm {
    /// The terminals that are parts of a bus, the first and the second, each as it is
    /// before the buses of the module are known ([`BusPart::new`]). In the `BranchKind`
    /// such a terminal is the path of its base.
    parts: [Option<BusPart>; 2],
    /// The range behind the name.
    range: Option<(i32, i32)>,
    /// Of a declaration with two terminals of which one is none, which leaves the branch
    /// without terminals (`BranchKind::Missing`): the other one, at its place. It is held
    /// against its bus as it is in a declaration that has both (`check_branch_bus_refs`),
    /// so that what is wrong with a declaration does not depend on the order of its
    /// terminals.
    rest: [Option<Path>; 2],
}

pub(super) struct Ctx {
    tree: ItemTree,
    source_ast_id_map: Arc<AstIdMap>,
    /// The branches of the module that is being lowered which have a part of a bus as a
    /// terminal or a range behind their name. `expand_vector_branches` takes them all.
    branch_forms: AHashMap<ItemTreeId<Branch>, BranchForm>,
    /// The names of the branches of the module that is being lowered whose declaration
    /// was refused (`Module::refused_branches`).
    refused_branches: Vec<Name>,
}

impl Ctx {
    pub(super) fn new(db: &dyn HirDefDB, file: FileId) -> Self {
        Self {
            tree: ItemTree::default(),
            source_ast_id_map: db.ast_id_map(file),
            branch_forms: AHashMap::new(),
            refused_branches: Vec::new(),
        }
    }

    pub(super) fn lower_root_items(mut self, file: &ast::SourceFile) -> ItemTree {
        self.tree.top_level = file.items().filter_map(|it| self.lower_root_item(it)).collect();
        self.tree
    }

    fn lower_root_item(&mut self, item: ast::Item) -> Option<RootItem> {
        let item = match item {
            ast::Item::DisciplineDecl(discipline) => self.lower_discipline(discipline)?.into(),
            ast::Item::NatureDecl(nature) => self.lower_nature(nature)?.into(),
            ast::Item::ModuleDecl(module) => self.lower_module(module)?.into(),
        };
        Some(item)
    }

    fn lower_discipline(&mut self, decl: ast::DisciplineDecl) -> Option<ItemTreeId<Discipline>> {
        use kw::raw as kw;
        let name = decl.name()?.as_name();
        let ast_id = self.source_ast_id_map.ast_id(&decl);

        let mut potential = None;
        let mut flow = None;
        let mut domain = None;
        let attr_start = self.tree.data.discipline_attrs.next_key();
        // The id of an attribute is its place among those of the discipline in the item
        // tree, which leaves out an attribute that has no name of an attribute.
        let mut id = 0usize;
        for attr in decl.discipline_attrs() {
            if let Some(name) = attr.name() {
                let kind = if let Some(qual) = name.qualifier() {
                    let qual = qual.segment_token();
                    match qual.as_ref().map(|t| t.text()) {
                        Some(kw::potential) => DisciplineAttrKind::PotentialOverwrite,
                        Some(kw::flow) => DisciplineAttrKind::FlowOverwrite,
                        _ => continue,
                    }
                } else {
                    DisciplineAttrKind::UserDefined
                };

                if let Some(name) = name.segment_token().map(|t| t.as_name()) {
                    let ast_id = self.source_ast_id_map.ast_id(&attr);

                    let mut evaluated: Option<ConstExprValue> = None;
                    let mut nature = None;
                    let is_user = kind == DisciplineAttrKind::UserDefined;
                    match &*name {
                        // overrides of the bound natures' ddt_nature / idt_nature
                        kw::ddt_nature | kw::idt_nature if !is_user => {
                            if let Some(name) = attr.val().and_then(Self::lower_nature_expr) {
                                evaluated = Some(ConstExprValue::String(name.name.to_string()));
                                nature = Some(name);
                            }
                        }
                        kw::potential if is_user && potential.is_none() => {
                            if let Some(name) = attr.val().and_then(Self::lower_nature_expr) {
                                evaluated = Some(ConstExprValue::String(name.name.to_string()));
                                potential = Some((name, id.into()));
                            }
                        }
                        kw::flow if is_user && flow.is_none() => {
                            if let Some(name) = attr.val().and_then(Self::lower_nature_expr) {
                                evaluated = Some(ConstExprValue::String(name.name.to_string()));
                                flow = Some((name, id.into()))
                            }
                        }
                        kw::domain if is_user && domain.is_none() => {
                            match attr.val().and_then(|e| e.as_ident()).as_deref() {
                                Some(kw::continuous) => {
                                    evaluated =
                                        Some(ConstExprValue::String(kw::continuous.to_string()));
                                    domain = Some((Domain::Continuous, id.into()));
                                }
                                Some(kw::discrete) => {
                                    evaluated =
                                        Some(ConstExprValue::String(kw::discrete.to_string()));
                                    domain = Some((Domain::Discrete, id.into()));
                                }
                                _ => (),
                            }
                        }

                        _ => {
                            // All other attributes (overrides and user defined) - evaluate ast
                            // expression
                            evaluated = attr.val().and_then(|v| v.as_constexprval());
                        }
                    };

                    self.tree.data.discipline_attrs.push(DisciplineAttr {
                        name: name.clone(),
                        kind,
                        ast_id,
                        value: evaluated,
                        nature,
                    });
                    id += 1;
                }
            }
        }
        let attr_end = self.tree.data.discipline_attrs.next_key();
        let res = Discipline {
            ast_id,
            name,
            potential,
            flow,
            extra_attrs: IdxRange::new(attr_start..attr_end),
            domain,
        };
        Some(self.tree.data.disciplines.push_and_get_key(res))
    }

    fn lower_nature_path(decl: &ast::Path) -> Option<NatureRef> {
        let mut name = decl.segment_token()?.as_name();

        let kind = match &*name {
            kw::raw::potential => NatureRefKind::DisciplinePotential,
            kw::raw::flow => NatureRefKind::DisciplineFlow,
            _ if decl.qualifier().is_none() && decl.segment_kind()? == PathSegmentKind::Name => {
                NatureRefKind::Nature
            }
            _ => return None,
        };

        if matches!(kind, NatureRefKind::DisciplineFlow | NatureRefKind::DisciplinePotential) {
            let qual = decl.qualifier()?;
            let segment = qual.segment()?;
            if segment.kind == PathSegmentKind::Root || qual.qualifier().is_some() {
                return None;
            }
            name = segment.syntax.as_name();
        }

        Some(NatureRef { name, kind })
    }

    fn lower_nature_expr(decl: ast::Expr) -> Option<NatureRef> {
        if let ast::Expr::PathExpr(path) = decl {
            Self::lower_nature_path(&path.path()?)
        } else {
            None
        }
    }

    fn lower_nature(&mut self, decl: ast::NatureDecl) -> Option<ItemTreeId<Nature>> {
        let name = decl.name()?.as_name();

        let parent = decl.parent().and_then(|it| Self::lower_nature_path(&it));
        let attr_start = self.tree.data.nature_attrs.next_key();

        let mut access = None;
        let mut ddt_nature = None;
        let mut idt_nature = None;
        let mut units = None;
        let mut abstol = None;

        // The id of an attribute is its place among those of the nature in the item tree,
        // which leaves out an attribute without a name.
        let mut id = 0usize;
        for attr in decl.nature_attrs() {
            if let Some(name) = attr.name().map(|name| name.as_name()) {
                use kw::raw as kw;

                let ast_id = self.source_ast_id_map.ast_id(&attr);
                let mut evaluated: Option<ConstExprValue> = None;
                match &*name {
                    kw::access if access.is_none() => {
                        if let Some(name) = attr.val().and_then(|e| e.as_ident()) {
                            evaluated = Some(ConstExprValue::String(name.to_string()));
                            access = Some((name, id.into()));
                        }
                    }
                    kw::ddt_nature if ddt_nature.is_none() => {
                        if let Some(name) = attr.val().and_then(Self::lower_nature_expr) {
                            evaluated = Some(ConstExprValue::String(name.name.to_string()));
                            ddt_nature = Some((name, id.into()));
                        }
                    }
                    kw::idt_nature if idt_nature.is_none() => {
                        if let Some(name) = attr.val().and_then(Self::lower_nature_expr) {
                            evaluated = Some(ConstExprValue::String(name.name.to_string()));
                            idt_nature = Some((name, id.into()));
                        }
                    }

                    kw::units if units.is_none() => {
                        if let Some(ast::LiteralKind::String(lit)) =
                            attr.val().and_then(|e| e.as_literal())
                        {
                            let a = attr.val().unwrap();
                            let b = a.as_literal();
                            let s = lit.unescaped_value();
                            evaluated = Some(ConstExprValue::String(s.clone()));
                            units = Some((s, id.into()));
                        }
                    }

                    kw::abstol if abstol.is_none() => {
                        let v1 =
                            attr.val().and_then(|v| v.as_constexprval()).and_then(|v| v.as_real());
                        if let Some(v) = v1 {
                            abstol = Some((OrderedFloat(v), id.into()));
                            evaluated = Some(ConstExprValue::Float(v.into()));
                        }
                    }
                    _ => {
                        // All other attributes - evaluate ast expression
                        evaluated = attr.val().and_then(|v| v.as_constexprval());
                    }
                };

                self.tree.data.nature_attrs.push(NatureAttr { name, ast_id, value: evaluated });
                id += 1;
            }
        }

        let attr_end = self.tree.data.nature_attrs.next_key();
        let ast_id = self.source_ast_id_map.ast_id(&decl);

        let res = Nature {
            ast_id,
            name,
            parent,
            access,
            ddt_nature,
            idt_nature,
            abstol,
            units,
            attrs: IdxRange::new(attr_start..attr_end),
        };
        Some(self.tree.data.natures.push_and_get_key(res))
    }

    fn lower_module(&mut self, decl: ast::ModuleDecl) -> Option<ItemTreeId<Module>> {
        let name = decl.name()?.as_name();
        let ast_id = self.source_ast_id_map.ast_id(&decl);

        let mut nodes = TiVec::new();
        let mut items = Vec::new();
        let mut buses = Vec::new();
        let mut var_arrays = Vec::new();
        if let Some(ports) = decl.module_ports() {
            self.lower_module_ports(ports, &mut nodes, &mut items, &mut buses);
        }

        let num_ports = nodes.len() as u32;
        self.lower_module_items(
            decl.module_items(),
            &mut nodes,
            &mut items,
            &mut buses,
            &mut var_arrays,
        );

        // A bus declared in the body for a bare module-head port (`module m(d); electrical
        // [0:3] d; input [0:3] d;`) only merges its first bit into the header placeholder.
        // The remaining bits are created by whichever declaration comes first, so a net
        // declaration preceding the direction would leave them as internal nodes. Mark
        // every bit of a bus whose first bit is a port as a port.
        for bus in &buses {
            let (lo, hi) = bus.min_max();
            let first = bus.bit_name(lo);
            if nodes.iter().any(|node| node.is_port && node.name == first) {
                for bit in lo + 1..=hi {
                    let name = bus.bit_name(bit);
                    if let Some(node) = nodes.iter_mut().find(|node| node.name == name) {
                        node.is_port = true;
                    }
                }
            }
        }

        self.check_bus_ranges(&buses, &nodes);
        self.check_branch_bus_refs(&items, &buses);
        let vector_branches = self.expand_vector_branches(&mut items, &buses, &nodes);
        let refused_branches = mem::take(&mut self.refused_branches);

        let res = Module {
            name,
            nodes,
            items,
            ast_id,
            num_ports,
            buses,
            var_arrays,
            vector_branches,
            refused_branches,
        };
        Some(self.tree.data.modules.push_and_get_key(res))
    }

    fn lower_module_items(
        &mut self,
        items: ast::AstChildren<ast::ModuleItem>,
        nodes: &mut TiVec<LocalNodeId, Node>,
        dst: &mut Vec<ModuleItem>,
        buses: &mut Vec<BusDecl>,
        var_arrays: &mut Vec<BusDecl>,
    ) {
        for item in items {
            match item {
                ast::ModuleItem::BodyPortDecl(decl) => {
                    if let Some(decl) = decl.port_decl() {
                        self.lower_port_decl(decl, nodes, dst, buses);
                    }
                }
                ast::ModuleItem::NetDecl(decl) => {
                    self.lower_net_decl(decl, nodes, dst, buses);
                }
                ast::ModuleItem::AnalogBehaviour(behaviour) => {
                    if let Some(stmt) = behaviour.stmt() {
                        self.lower_stmt(stmt, dst);
                    }
                }
                ast::ModuleItem::VarDecl(var) => {
                    self.lower_var(var, dst, Some(var_arrays));
                }
                ast::ModuleItem::ParamDecl(param) => {
                    self.lower_param(param, dst);
                }
                ast::ModuleItem::Function(fun) => {
                    self.lower_fun(fun, dst);
                }
                ast::ModuleItem::BranchDecl(branch) => self.lower_branch(branch, dst),
                ast::ModuleItem::AliasParam(alias) => self.lower_alias_param(alias, dst),
                ast::ModuleItem::Instantiation(inst) => self.lower_instantiation(inst, dst),
                ast::ModuleItem::EventDecl(decl) => self.lower_event_decl(decl, dst),
                ast::ModuleItem::GenvarDecl(decl) => self.lower_genvar_decl(decl, dst),
            };
        }
    }

    fn lower_genvar_decl(&mut self, decl: ast::GenvarDecl, dst: &mut Vec<ModuleItem>) {
        let ast_id = self.source_ast_id_map.ast_id(&decl);
        for (name_idx, name) in decl.names().enumerate() {
            let genvar = Genvar { name: name.as_name(), name_idx, ast_id };
            dst.push(self.tree.data.genvars.push_and_get_key(genvar).into());
        }
    }

    fn lower_event_decl(&mut self, decl: ast::EventDecl, dst: &mut Vec<ModuleItem>) {
        let ast_id = self.source_ast_id_map.ast_id(&decl);
        for (name_idx, name) in decl.names().enumerate() {
            let event = NamedEvent { name: name.as_name(), name_idx, ast_id };
            dst.push(self.tree.data.named_events.push_and_get_key(event).into());
        }
    }

    /// Lowers a module-instantiation statement. Each comma-separated
    /// `InstanceUnit` becomes one or more `Instantiation` item-tree entries
    /// (one per array element for an arrayed instance, mirroring
    /// `expand_bus_names`'s per-bit expansion) all sharing the statement's
    /// `ast_id`, disambiguated by `unit_idx`/`array_index`. Port/parameter
    /// binding details are intentionally *not* captured here: they're read
    /// straight from the AST (via `ast_id`) by name resolution and by the
    /// elaboration pass, exactly like how `Net`/`Port` only cache their
    /// discipline here and leave the rest to the AST.
    fn lower_instantiation(&mut self, decl: ast::Instantiation, dst: &mut Vec<ModuleItem>) {
        let ast_id = self.source_ast_id_map.ast_id(&decl);
        let Some(module) = decl.module().map(|it| it.as_name()) else { return };

        for (unit_idx, unit) in decl.instance_units().enumerate() {
            let Some(name) = unit.name() else { continue };
            let base_name = name.as_name();

            let range = match unit.width() {
                Some(range) => range,
                None => {
                    let id = self.tree.data.instantiations.push_and_get_key(Instantiation {
                        name: base_name,
                        unit_idx,
                        array_index: None,
                        module: module.clone(),
                        ast_id,
                    });
                    dst.push(id.into());
                    continue;
                }
            };

            match fold_width_range(&range) {
                Some((msb, lsb)) => {
                    let (lo, hi) = if msb <= lsb { (msb, lsb) } else { (lsb, msb) };
                    for idx in lo..=hi {
                        let id = self.tree.data.instantiations.push_and_get_key(Instantiation {
                            name: super::bus_bit_name(&base_name, idx),
                            unit_idx,
                            array_index: Some(idx),
                            module: module.clone(),
                            ast_id,
                        });
                        dst.push(id.into());
                    }
                }
                None => {
                    self.tree.diagnostics.push(ItemTreeDiagnostic::NonConstantInstanceArrayWidth {
                        ast_id: ast_id.into(),
                    });
                    let id = self.tree.data.instantiations.push_and_get_key(Instantiation {
                        name: base_name,
                        unit_idx,
                        array_index: None,
                        module: module.clone(),
                        ast_id,
                    });
                    dst.push(id.into());
                }
            }
        }
    }

    fn lower_fun(&mut self, fun: ast::Function, dst: &mut Vec<ModuleItem>) {
        let mut items = Vec::new();
        let mut args: TiVec<LocalFunctionArgId, FunctionArg> = TiVec::new();
        for item in fun.function_items() {
            match item {
                ast::FunctionItem::ParamDecl(decl) => self.lower_param(decl, &mut items),
                ast::FunctionItem::VarDecl(decl) => self.lower_var(decl, &mut items, None),
                ast::FunctionItem::FunctionArg(arg) => {
                    let ast_id = self.source_ast_id_map.ast_id(&arg);
                    let is_input = is_input(&arg.direction());
                    let is_output = is_output(&arg.direction());
                    // `inout [0:1] a;`: the arguments of this declaration are arrays
                    let range = arg.width().and_then(|range| {
                        let folded = fold_bus_range(&range);
                        if folded.is_none() {
                            self.tree.diagnostics.push(ItemTreeDiagnostic::NonConstantBusWidth {
                                ast_id: ast_id.into(),
                                owner: RangeOwner::ArrayVar,
                            });
                        }
                        folded
                    });
                    for (name_idx, name) in arg.names().enumerate() {
                        let name = name.as_name();
                        if let Some(arg) = args.iter_mut().find(|arg| arg.name == name) {
                            // TODO validation
                            arg.ast_ids.push(ast_id)
                        }
                        let arg = args.push_and_get_key(FunctionArg {
                            name,
                            name_idx,
                            is_input,
                            is_output,
                            declarations: Vec::new(),
                            elems: Vec::new(),
                            range,
                            ast_ids: vec![ast_id],
                        });
                        items.push(arg.into());
                    }
                }
                ast::FunctionItem::Stmt(stmt) => self.lower_stmt(stmt, &mut items),
            }
        }

        items.retain(|decl| {
            if let FunctionItem::Variable(var) = decl {
                // An element of an array is the declaration of no argument: it has the name
                // of an argument that is written like it (`real fv[0:1];` beside `input
                // \fv[0] ;`), and was taken for its declaration, so that the array was not
                // found. The two are reported where the names of the function are collected.
                let arg = args.iter_mut().find(|arg| arg.name == self.tree[*var].name);
                if let Some(arg) = arg.filter(|_| self.tree[*var].elem.is_none()) {
                    // TODO validation
                    arg.declarations.push(*var);
                    return false;
                }
                // An element of an array with the name of an argument: the argument is that
                // array (`input a; real a[0:3];`). The elements stay variables of the
                // function, see `FunctionArg::elems`.
                if let Some(elem) = &self.tree[*var].elem {
                    if let Some(arg) = args.iter_mut().find(|arg| arg.name == elem.array) {
                        arg.elems.push(*var);
                    }
                }
            };
            true
        });

        // The range behind the direction is that of the declaration: "inout [0:1]a; input
        // [0:1]b; real a[0:1], b[0:1];" (Verilog-AMS 2023, 4.7.1). Without it the declaration
        // alone makes the argument an array.
        for arg in &args {
            let Some(range) = arg.range else { continue };
            let declared = arg
                .elems
                .first()
                .filter(|_| arg.is_array())
                .and_then(|elem| self.tree[*elem].elem.as_ref())
                .map(|elem| elem.dims.clone());
            if declared.as_ref().map(|declared| declared.ranges()) != Some(&[range][..]) {
                self.tree.diagnostics.push(ItemTreeDiagnostic::FunctionArgRange {
                    ast_id: arg.ast_ids[0].into(),
                    name: arg.name.clone(),
                    range,
                    declared,
                });
            }
        }

        if let Some(name) = fun.name() {
            let fun = Function {
                name: name.as_name(),
                ty: fun.ty().map_or(Type::Real, |ty| ty.as_type()),
                args,
                items,
                ast_id: self.source_ast_id_map.ast_id(&fun),
            };
            let fun = self.tree.data.functions.push_and_get_key(fun);
            dst.push(fun.into())
        }
    }

    /// Resolves a branch endpoint to a `Path`: a plain endpoint resolves its `ast::Path`
    /// normally (a bus named without an index makes the branch a vector branch, which the
    /// `expand_vector_branches` post-pass takes apart once all of the module's buses are
    /// known); a
    /// bit-select endpoint (`bus[2]`) constant-folds the index and synthesizes the same
    /// `"bus[2]"` path the bus's expanded scalar `Node` was declared under (see
    /// `expand_bus_names`). A non-constant index is diagnosed and fails to resolve (the
    /// branch becomes `BranchKind::Missing`).
    ///
    /// The index of a bit is a constant expression ("net_identifier [ constant_expression
    /// ]", Verilog-AMS 2023, Syntax 3-9): what the index of a bit of a bus is in the
    /// analog block, a genvar expression, here without a genvar, which has no value in a
    /// declaration (`branch (a[1+1], b[0]) s;`).
    ///
    /// A part of a bus (`bus[1:2]`, Syntax 3-9: "net_identifier [ constant_range_expression
    /// ]") makes the branch a vector branch as well. Its path is that of its base, and
    /// `part` is what it selects. A part is what it is at the port of an instance, and
    /// what is wrong with it is said in the same words ([`BusPart`]): its bounds are
    /// integers that are known when the module is compiled, which is checked here; its
    /// base is a bus of the module and both bounds are bits of that bus, which is checked
    /// once the buses of the module are known (`check_branch_bus_refs`). A part is not
    /// looked at in a declaration that the parser has reported (`malformed`).
    ///
    /// A name with more than one index (`a[0][1]`) is no net, which is reported.
    fn resolve_branch_endpoint(
        &mut self,
        endpoint: ast::BranchEndpoint,
        ast_id: ErasedAstId,
        part: &mut Option<BusPart>,
        malformed: bool,
    ) -> Option<Path> {
        match endpoint {
            ast::BranchEndpoint::Plain(path) => Path::resolve(path),
            ast::BranchEndpoint::BitSelect(base, index) => {
                // the bit of a bus of the module, or of one that a path leads to: of an
                // instance (`x1.w[1]`)
                let mut path = Path::resolve(base)?;
                let base_name = path.segments.pop()?;
                let idx = match genvar_expr::eval_const(&index) {
                    Ok(idx) => idx,
                    // a piece of the index is missing: the parser has reported that
                    Err((_, NoValue::Missing)) => return None,
                    Err(_) => {
                        self.tree
                            .diagnostics
                            .push(ItemTreeDiagnostic::NonConstantBranchBitSelect { ast_id });
                        return None;
                    }
                };
                path.segments.push(super::bus_bit_name(&base_name, idx));
                Some(path)
            }
            ast::BranchEndpoint::PartSelect(_) | ast::BranchEndpoint::Indices(_) if malformed => {
                None
            }
            ast::BranchEndpoint::PartSelect(slice) => match BusPart::new(&slice) {
                Ok(found) => {
                    let path = Path::new_ident(Name::resolve(&found.base));
                    *part = Some(found);
                    Some(path)
                }
                // a piece of the part is missing: the parser has reported that
                Err(NoBusPart::Missing { .. }) => None,
                Err(why) => {
                    self.tree.diagnostics.push(ItemTreeDiagnostic::BranchPart { ast_id, why });
                    None
                }
            },
            ast::BranchEndpoint::Indices(select) => {
                let text = select.syntax().text().to_string().trim().to_owned();
                let reported = ItemTreeDiagnostic::BranchTerminalIndices { ast_id, text };
                self.tree.diagnostics.push(reported);
                None
            }
        }
    }

    /// The range behind the name of a branch (`branch (a, b) br[4:1];`, Verilog-AMS 2023,
    /// Syntax 3-9: "branch_identifier [ range ]"; A.2.5: "range ::= [
    /// msb_constant_expression : lsb_constant_expression ]"). Its bounds are what those of
    /// the range of a bus are ([`fold_bus_range`]).
    ///
    /// `None` is a range without a value, and the branch is declared without it: it is
    /// reported, once for a declaration.
    fn lower_branch_range(
        &mut self,
        range: &ast::Range,
        ast_id: ErasedAstId,
    ) -> Option<(i32, i32)> {
        let range = fold_bus_range(range);
        let reported =
            ItemTreeDiagnostic::NonConstantBusWidth { ast_id, owner: RangeOwner::VectorBranch };
        if range.is_none() && !self.tree.diagnostics.contains(&reported) {
            self.tree.diagnostics.push(reported);
        }
        range
    }

    fn lower_branch(&mut self, decl: ast::BranchDecl, dst: &mut Vec<ModuleItem>) {
        let ast_id = self.source_ast_id_map.ast_id(&decl);
        // The parser has reported the declaration: an error leaves a node in its syntax
        // tree. The parts of a bus among its terminals and the ranges behind its names
        // are not looked at then, and a port branch is not held against what it is
        // declared for, so that it is that one error (`branch (a, b) br[0:1][0:1];`,
        // `branch (<a[0:1]>) pa;`). The same holds where the syntax check has reported a
        // `$root` that is no prefix in a terminal (`branch ($root, n) br;`).
        let malformed = decl.syntax().descendants().any(|node| {
            let root = ast::Path::cast(node.clone()).is_some_and(|it| it.is_misplaced_root());
            node.kind() == SyntaxKind::ERROR || root
        });
        // the terminals that are parts of a bus
        let mut parts = [None, None];
        // of two terminals of which one is none, the other one (`BranchForm::rest`)
        let mut rest = [None, None];
        let reported = self.tree.diagnostics.len();
        let kind = decl
            .branch_kind()
            .and_then(|kind| {
                let res = match kind {
                    ast::BranchKind::PortFlow(flow) => {
                        let port = flow.port()?;
                        if flow.indices().next().is_some() {
                            if malformed {
                                return None;
                            }
                            // `branch (<a[1]>) pa;`: what stands between `<` and `>`
                            let text = flow.syntax().text().to_string();
                            let bit: String = text
                                .trim_start_matches('<')
                                .trim_end_matches('>')
                                .split_whitespace()
                                .collect();
                            self.tree.diagnostics.push(ItemTreeDiagnostic::PortBranchOfBit {
                                ast_id: ast_id.into(),
                                bit,
                            });
                            return None;
                        }
                        BranchKind::PortFlow(Path::resolve(port)?)
                    }
                    ast::BranchKind::NodeGnd(node) => {
                        let part = &mut parts[0];
                        let node =
                            self.resolve_branch_endpoint(node, ast_id.into(), part, malformed)?;
                        BranchKind::NodeGnd(node)
                    }
                    ast::BranchKind::Nodes(hi, lo) => {
                        let [hi_part, lo_part] = &mut parts;
                        let ast_id = ast_id.into();
                        // both are looked at: each mistake of the declaration is reported
                        let hi = self.resolve_branch_endpoint(hi, ast_id, hi_part, malformed);
                        let lo = self.resolve_branch_endpoint(lo, ast_id, lo_part, malformed);
                        match (hi, lo) {
                            (Some(hi), Some(lo)) => BranchKind::Nodes(hi, lo),
                            (hi, lo) => {
                                rest = [hi, lo];
                                return None;
                            }
                        }
                    }
                };
                Some(res)
            })
            .unwrap_or(BranchKind::Missing);
        // A declaration that was reported, by the parser or here: a use of one of its
        // names is no error of its own. (A branch that is left without terminals and
        // without a word here is not one of them: what is said of it is said at its use.)
        let refused = malformed || self.tree.diagnostics.len() != reported;
        for (name_idx, (name, range)) in decl.names_with_ranges().enumerate() {
            let name = name.as_name();
            let branch =
                Branch { name: name.clone(), kind: kind.clone(), ast_id, name_idx, elem: None };
            let id = self.tree.data.branches.push_and_get_key(branch);
            dst.push(id.into());
            if refused {
                self.refused_branches.push(name.clone());
            }
            // a branch without terminals was reported: its range is not looked at
            if kind == BranchKind::Missing {
                if !malformed && rest.iter().any(Option::is_some) {
                    let form = BranchForm { parts: parts.clone(), range: None, rest: rest.clone() };
                    self.branch_forms.insert(id, form);
                }
                continue;
            }
            let written = range.filter(|_| !malformed);
            let range =
                written.as_ref().and_then(|range| self.lower_branch_range(range, ast_id.into()));
            if written.is_some() && range.is_none() && !refused {
                // a range without a value was reported
                self.refused_branches.push(name);
            }
            if range.is_some() || parts.iter().any(Option::is_some) {
                let form = BranchForm { parts: parts.clone(), range, rest: [None, None] };
                self.branch_forms.insert(id, form);
            }
        }
    }

    /// Post-pass run once a module's `buses` registry is fully known: a bus port has the
    /// same range in its port direction declaration and in its port type declarations.
    /// "If a port is declared as a vector, the range specification between the two
    /// declarations of a port shall be identical." (Verilog-AMS 2023, 6.5.2) Of a bus
    /// with a port direction declaration, each declaration with another range than the
    /// first one is reported. The bits of a bus are counted from the left of its range
    /// where an instance connects a bus port and where a vector branch has the bus as a
    /// terminal, and the range that is held against is that of the first declaration:
    /// with two ranges the nets would follow the order of two declarations.
    ///
    /// The sentence is about a port and its two kinds of declaration, and nothing else
    /// is held against a range here: not a `ground` declaration, which may name some of
    /// the bits of a bus (`electrical [0:3] g; ground [0:1] g;`), and not the
    /// declarations of a bus that has no port direction declaration.
    fn check_bus_ranges(&mut self, buses: &[BusDecl], nodes: &TiVec<LocalNodeId, Node>) {
        // What each entry of `buses` was made for, which is one of the declarations of
        // its bits: a port direction declaration (`Some(true)`), a declaration of a
        // discipline or of a net type (`Some(false)`), or a `ground` declaration (`None`).
        let direction: Vec<Option<bool>> = buses
            .iter()
            .map(|bus| {
                let bit = bus.bit_name(bus.min_max().0);
                let node = nodes.iter().find(|node| node.name == bit)?;
                let decl = node.decls.iter().find(|decl| decl.ast_id(&self.tree) == bus.ast_id)?;
                (!decl.is_gnd(&self.tree)).then_some(matches!(decl, NodeTypeDecl::Port(_)))
            })
            .collect();
        for (pos, bus) in buses.iter().enumerate() {
            // the declarations of this bus that are held against each other
            let of_bus = |other: &usize| {
                direction[*other].is_some() && buses[*other].base_name == bus.base_name
            };
            if !of_bus(&pos) {
                continue;
            }
            let Some(first) = (0..pos).find(of_bus).map(|first| &buses[first]) else {
                continue;
            };
            if (first.msb, first.lsb) == (bus.msb, bus.lsb) {
                continue;
            }
            // a port: one of them is a port direction declaration
            if !(0..buses.len()).filter(of_bus).any(|other| direction[other] == Some(true)) {
                continue;
            }
            self.tree.diagnostics.push(ItemTreeDiagnostic::BusRanges {
                ast_id: bus.ast_id,
                name: bus.base_name.clone(),
                range: (bus.msb, bus.lsb),
                first: first.ast_id,
                first_range: (first.msb, first.lsb),
            });
        }
    }

    /// Post-pass run once a module's `buses` registry is fully known: diagnoses branch
    /// endpoints that select a bit outside the range of their bus and the parts of a bus
    /// that are none (`branch (a[3:4], c) br;`). A bus named without an index and a part
    /// of a bus are terminals of a vector branch, and the branch of a bus port (`branch
    /// (<a>) pa;`) is one as well: `expand_vector_branches` takes them apart after this
    /// pass.
    ///
    /// A part is what it is at the port of an instance, in the same words
    /// ([`BusPart::bus`]): its base is a bus of the module, and both of its bounds are bits
    /// of that bus, in either direction.
    ///
    /// Each terminal of a declaration is held against its bus, in the order that they are
    /// written, also the one that is left where the other one was refused before
    /// (`BranchForm::rest`): what is wrong with each is reported, once for a declaration
    /// whatever the number of its names, and the first terminal in front of the second
    /// one, also where the second one was reported before. A branch with a terminal that
    /// is reported here is left without terminals (`BranchKind::Missing`), so that
    /// nothing else is said of a net that is not there, and it is one of the
    /// `refused_branches`.
    fn check_branch_bus_refs(&mut self, dst: &[ModuleItem], buses: &[BusDecl]) {
        if buses.is_empty() && self.branch_forms.is_empty() {
            return;
        }
        for item in dst {
            let ModuleItem::Branch(id) = item else { continue };
            let branch = &self.tree.data.branches[*id];
            let ast_id = branch.ast_id.into();
            let form = self.branch_forms.get(id);
            // the terminals, each with its place in the declaration
            let endpoints: Vec<(usize, &Path)> = match &branch.kind {
                BranchKind::PortFlow(p) | BranchKind::NodeGnd(p) => vec![(0, p)],
                BranchKind::Nodes(p1, p2) => vec![(0, p1), (1, p2)],
                BranchKind::Missing => form
                    .into_iter()
                    .flat_map(|form| form.rest.iter().enumerate())
                    .filter_map(|(pos, path)| Some((pos, path.as_ref()?)))
                    .collect(),
            };
            let parts = form.map(|form| &form.parts);
            // the second terminal was refused where the declaration was lowered
            let second_refused = branch.kind == BranchKind::Missing
                && form.map_or(false, |form| form.rest[1].is_none());
            // what is wrong with the terminals
            let mut reported = Vec::new();
            for (pos, path) in endpoints {
                if let Some(part) = parts.and_then(|parts| parts[pos].as_ref()) {
                    if let Err(why) = part.bus(buses) {
                        reported.push(ItemTreeDiagnostic::BranchPart { ast_id, why });
                    }
                    continue;
                }
                let Some(ident) = path.as_ident() else { continue };
                if buses.iter().any(|b| b.base_name == ident) {
                    // a bus without a bit-select: the branch is a vector branch
                    continue;
                }
                // a synthesized "base[idx]" bit-select path: range-check it against
                // the bus's declared width, if its base matches a known bus.
                if let Some((base, idx)) = super::parse_bus_bit_name(&ident) {
                    if let Some(bus) = buses.iter().find(|b| b.base_name == base) {
                        if !bus.contains_bit(idx) {
                            reported.push(ItemTreeDiagnostic::BranchBitSelectOutOfRange {
                                ast_id,
                                bus_name: bus.base_name.clone(),
                                index: idx,
                                msb: bus.msb,
                                lsb: bus.lsb,
                            });
                        }
                    }
                }
            }
            if reported.is_empty() {
                continue;
            }
            let name = branch.name.clone();
            // in front of what was said of the second terminal of this declaration
            let second = self.tree.diagnostics.iter().position(|diag| match diag {
                ItemTreeDiagnostic::NonConstantBranchBitSelect { ast_id: of }
                | ItemTreeDiagnostic::BranchTerminalIndices { ast_id: of, .. }
                | ItemTreeDiagnostic::BranchPart { ast_id: of, why: NoBusPart::Bounds { .. } } => {
                    second_refused && *of == ast_id
                }
                _ => false,
            });
            for reported in reported {
                // once for a declaration with more than one name (`branch (a[3:4], c) p1, p2;`)
                if !self.tree.diagnostics.contains(&reported) {
                    match second {
                        Some(second) => self.tree.diagnostics.insert(second, reported),
                        None => self.tree.diagnostics.push(reported),
                    }
                }
            }
            self.tree.data.branches[*id].kind = BranchKind::Missing;
            self.branch_forms.remove(id);
            if !self.refused_branches.contains(&name) {
                self.refused_branches.push(name);
            }
        }
    }

    /// Post-pass run once a module's `buses` registry is fully known: takes the vector
    /// branches apart (Verilog-AMS 2023, 3.12). A branch with a vector as a terminal, which
    /// is a bus named without an index or a part of a bus (`branch (a, b) br;`, `branch
    /// (a[1:2], c) br;`, `branch (a) br;`), is declared element by element, as a bus is
    /// declared bit by bit: one branch for each net of the vector, in the place of the
    /// declaration among the items of the module. Element `pos` joins the nets at position
    /// `pos` of two vectors, counted from the left of each: of the range of a bus as it is
    /// declared, and of a part as it is written ([`BranchElem::pos`]); a terminal that is
    /// a scalar net is that of every element, and with one vector alone every element goes
    /// to the ground.
    ///
    /// The elements are named `bus_bit_name(br, index)`. Without a range on the name of
    /// the branch the index is the position: a vector branch is indexed from 0. With a
    /// range (`branch (a, b) br[4:1];`) it is the index at that position of the range,
    /// counted from its left: the leftmost index names the leftmost nets. The range has
    /// one index for each element. A range of another size is an error, for the name that
    /// has it; the elements are named by it as far as both go. A range on a branch without
    /// a vector as a terminal is an error, and the branch is the scalar branch that it is
    /// without the range. (A use of a name with such a range is no error of its own.)
    ///
    /// Two vectors of different sizes are an error, once for a declaration. The elements
    /// are declared all the same, as many as the larger vector has nets, so that a use of
    /// one is no error of its own: an element that only the larger vector has a net for is
    /// a branch from that net to the ground. (A branch without terminals,
    /// `BranchKind::Missing`, is no destination of a contribution.)
    ///
    /// The branch of a bus port (`branch (<a>) pa;`) is taken apart in the same way: "A
    /// port branch is a vector branch if the port identifier is a vector port." (3.12.1)
    /// Each element is the port branch of one bit of the port
    /// (`BranchKind::PortFlow(a[i])`), which is what the branch of a scalar port is, so
    /// that its flow is the flow into that bit (`I(<a[i]>)`). Element 0 is the branch of
    /// the leftmost bit of the port as it is declared, and a range on the name names the
    /// elements as it does for a vector branch between nets. Whether the bus is a port is
    /// checked where that is checked for the branch of a scalar port (`verify_branch` in
    /// hir_ty).
    ///
    /// A range on the name is held against the terminals that the declaration has, and
    /// not against what is reported of them elsewhere: a range on a branch between two
    /// scalar terminals is no error where one of them is no net of the module (`branch
    /// (nosuch, c) br[0:3];`: that it is not found is the error), and a range of the wrong
    /// size is none on the branch of a bus that is no port. A name with a range that is
    /// reported is one of the `refused_branches`.
    ///
    /// Returns the vector branches of the module (`Module::vector_branches`).
    fn expand_vector_branches(
        &mut self,
        items: &mut Vec<ModuleItem>,
        buses: &[BusDecl],
        nodes: &TiVec<LocalNodeId, Node>,
    ) -> Vec<BusDecl> {
        let mut vector_branches = Vec::new();
        // what the branches of this module have beside their terminals
        let mut forms = mem::take(&mut self.branch_forms);
        if buses.is_empty() && forms.is_empty() {
            return vector_branches;
        }
        // A terminal that is a vector: a part of a bus, which `check_branch_bus_refs` has
        // held against its bus, or a bus that is named without an index.
        let vector_of = |path: &Path, part: Option<&BusPart>| match part {
            Some(part) => Some(VectorTerminal {
                bus: part.name.clone()?,
                left: part.left,
                right: part.right,
                part: Some(part.text.clone()),
            }),
            None => {
                let ident = path.as_ident()?;
                let bus = buses.iter().find(|bus| bus.base_name == ident)?;
                let (left, right) = (bus.msb, bus.lsb);
                Some(VectorTerminal { bus: bus.base_name.clone(), left, right, part: None })
            }
        };
        // the net of a terminal for the element at `pos`: none past the last net of a
        // vector
        let net = |path: &Path, terminal: Option<&VectorTerminal>, pos: u32| match terminal {
            Some(terminal) => terminal.net(pos).map(Path::new_ident),
            None => Some(path.clone()),
        };

        let mut expanded = Vec::with_capacity(items.len());
        for item in mem::take(items) {
            let ModuleItem::Branch(id) = item else {
                expanded.push(item);
                continue;
            };
            let branch = self.tree.data.branches[id].clone();
            let form = forms.remove(&id);
            let part = |pos: usize| form.as_ref().and_then(|form| form.parts[pos].as_ref());
            let range = form.as_ref().and_then(|form| form.range);
            // the terminals, and whether the branch is that of a port
            let (hi, lo, of_port) = match &branch.kind {
                BranchKind::NodeGnd(hi) => (hi, None, false),
                BranchKind::Nodes(hi, lo) => (hi, Some(lo), false),
                // the branch of a port: a vector branch if the port is a bus
                BranchKind::PortFlow(port) => (port, None, true),
                // a branch without terminals was reported where it lost them
                BranchKind::Missing => {
                    expanded.push(item);
                    continue;
                }
            };
            let hi_vector = vector_of(hi, part(0));
            let lo_vector = lo.and_then(|lo| vector_of(lo, part(1)));
            // the number of elements, and whether two vectors have different sizes
            let (len, sizes_differ) = match (&hi_vector, &lo_vector) {
                // a branch between scalar nets, or of a scalar port
                (None, None) => {
                    // a terminal that is a name is a net of the module: what else it is, or
                    // that it is not found, is reported for the terminal
                    let is_net = |path: &Path| {
                        path.as_ident().map_or(true, |name| nodes.iter().any(|it| it.name == name))
                    };
                    if let Some(range) = range.filter(|_| is_net(hi) && lo.map_or(true, is_net)) {
                        self.scalar_branch_range(&branch, range);
                    }
                    expanded.push(item);
                    continue;
                }
                (Some(vector), None) | (None, Some(vector)) => (vector.len(), false),
                (Some(hi_vector), Some(lo_vector)) => {
                    let sizes_differ = hi_vector.len() != lo_vector.len();
                    if sizes_differ {
                        // once for a declaration with more than one name
                        let reported = ItemTreeDiagnostic::VectorBranchSizes {
                            ast_id: branch.ast_id.into(),
                            hi: hi_vector.clone(),
                            lo: lo_vector.clone(),
                        };
                        if !self.tree.diagnostics.contains(&reported) {
                            self.tree.diagnostics.push(reported);
                        }
                    }
                    (hi_vector.len().max(lo_vector.len()), sizes_differ)
                }
            };

            // The indices of the elements, from the element of the leftmost nets, and the
            // number of elements that have one: all of them, unless the range is too small.
            // The branch of a bus that is no port is reported as that, where the branch
            // of a scalar net that is no port is (`verify_branch` in hir_ty): a net is a
            // port by its direction.
            let no_port = of_port
                && hi_vector.as_ref().and_then(|bus| bus.net(0)).map_or(false, |bit| {
                    let bit = nodes.iter().find(|node| node.name == bit);
                    bit.map_or(false, |bit| bit.direction(&self.tree) == (false, false))
                });
            let (msb, lsb, named) = match range {
                Some((msb, lsb)) => {
                    let indices = u64::from(msb.abs_diff(lsb)) + 1;
                    // (two vectors of different sizes are the error of this declaration,
                    // and so is a bus that is no port)
                    if indices != u64::from(len) && !sizes_differ {
                        if !no_port {
                            self.tree.diagnostics.push(ItemTreeDiagnostic::VectorBranchRange {
                                ast_id: branch.ast_id.into(),
                                name: branch.name.clone(),
                                range: (msb, lsb),
                                elements: len,
                            });
                        }
                        // the range of the elements is not the one that is written
                        self.refused_branches.push(branch.name.clone());
                    }
                    let named = indices.min(u64::from(len)) as u32;
                    (msb, super::array_index(msb, lsb, named - 1), named)
                }
                None => (0, len as i32 - 1, len),
            };

            // the terminals that are vectors, as the declaration has them
            let written = |terminal: &Option<VectorTerminal>| {
                Some(Name::resolve(terminal.as_ref()?.written()))
            };
            let vectors = [written(&hi_vector), written(&lo_vector)];
            for pos in 0..named {
                let hi_net = net(hi, hi_vector.as_ref(), pos);
                let kind = match (hi_net, lo.map(|lo| net(lo, lo_vector.as_ref(), pos))) {
                    // the port branch of the bit at `pos` of a bus port
                    (Some(bit), None) if of_port => BranchKind::PortFlow(bit),
                    (Some(hi), None) => BranchKind::NodeGnd(hi),
                    (Some(hi), Some(Some(lo))) => BranchKind::Nodes(hi, lo),
                    // two vectors of different sizes, past the last net of the smaller one
                    (Some(net), Some(None)) | (None, Some(Some(net))) => BranchKind::NodeGnd(net),
                    (None, _) => BranchKind::Missing,
                };
                let elem = Branch {
                    name: super::bus_bit_name(&branch.name, super::array_index(msb, lsb, pos)),
                    name_idx: branch.name_idx,
                    kind,
                    ast_id: branch.ast_id,
                    elem: Some(BranchElem {
                        vector: branch.name.clone(),
                        pos,
                        buses: vectors.clone(),
                        ranged: range.is_some(),
                    }),
                };
                // the first element is the branch that the declaration was lowered to
                let id = if pos == 0 {
                    self.tree.data.branches[id] = elem;
                    id
                } else {
                    self.tree.data.branches.push_and_get_key(elem)
                };
                expanded.push(id.into());
            }
            vector_branches.push(BusDecl {
                base_name: branch.name.clone(),
                msb,
                lsb,
                ast_id: branch.ast_id.into(),
            });
        }
        *items = expanded;
        vector_branches
    }

    /// Reports the range `range` behind the name of `branch`, which has no vector as a
    /// terminal: a range names the elements of a vector branch.
    fn scalar_branch_range(&mut self, branch: &Branch, range: (i32, i32)) {
        self.tree.diagnostics.push(ItemTreeDiagnostic::ScalarBranchRange {
            ast_id: branch.ast_id.into(),
            name: branch.name.clone(),
            range,
        });
        self.refused_branches.push(branch.name.clone());
    }

    fn lower_module_ports(
        &mut self,
        ports: ast::ModulePorts,
        nodes: &mut TiVec<LocalNodeId, Node>,
        dst: &mut Vec<ModuleItem>,
        buses: &mut Vec<BusDecl>,
    ) {
        for port in ports.ports() {
            let ast_id = self.source_ast_id_map.ast_id(&port);
            match port.kind() {
                ast::ModulePortKind::Name(name) => {
                    let name = name.as_name();
                    if nodes.iter().all(|node| node.name != name) {
                        let node = nodes.push_and_get_key(Node {
                            name,
                            is_port: true,
                            ast_id: ast_id.into(),
                            decls: Vec::new(),
                        });
                        dst.push(node.into())
                    }
                }
                ast::ModulePortKind::PortDecl(decl) => {
                    self.lower_port_decl(decl, nodes, dst, buses);
                }
            }
        }
    }

    /// Expands a (possibly vectored) declaration's name list into the list of
    /// scalar names to actually declare, registering a `BusDecl` (and
    /// diagnosing non-constant widths) as needed. Each entry is
    /// `(name, name_idx)` where `name_idx` mirrors the original `enumerate()`
    /// index of the *declared* (un-expanded) name, matching existing
    /// multi-declaration semantics.
    /// Like the result of expansion, but additionally marks the *first* synthesized bit of
    /// each bus with the original (un-expanded) base name. This lets callers merge a bus's
    /// first bit into a pre-existing module-head port placeholder declared under the bare
    /// base name (e.g. `module m(in, out); output [3:0] out;` — the header's bare `out`
    /// placeholder has to become `out[0]`, not be left dangling), without disturbing the
    /// stable `LocalNodeId` indices any other declaration may already reference.
    fn expand_bus_names(
        &mut self,
        width: Option<ast::Range>,
        names: ast::AstChildren<ast::Name>,
        ast_id: ErasedAstId,
        buses: &mut Vec<BusDecl>,
    ) -> Vec<(Name, usize, Option<Name>)> {
        let Some(width) = width else {
            return names.enumerate().map(|(idx, name)| (name.as_name(), idx, None)).collect();
        };

        let mut res = Vec::new();
        for (name_idx, name) in names.enumerate() {
            let base_name = name.as_name();
            match fold_bus_range(&width) {
                Some((msb, lsb)) => {
                    buses.push(BusDecl { base_name: base_name.clone(), msb, lsb, ast_id });
                    let (lo, hi) = if msb >= lsb { (lsb, msb) } else { (msb, lsb) };
                    // declare from lsb to msb (ascending), matching natural bit order;
                    // direction of the original [msb:lsb] only affects range checks
                    for bit in lo..=hi {
                        let merge_base = if bit == lo { Some(base_name.clone()) } else { None };
                        res.push((super::bus_bit_name(&base_name, bit), name_idx, merge_base));
                    }
                }
                None => {
                    self.tree.diagnostics.push(ItemTreeDiagnostic::NonConstantBusWidth {
                        ast_id,
                        owner: RangeOwner::Bus,
                    });
                    // fall back to a scalar declaration so compilation proceeds
                    res.push((base_name, name_idx, None));
                }
            }
        }
        res
    }

    /// Finds the node a declared name should attach to: an exact match, or (for the first bit
    /// of a bus) a still-unresolved module-head port placeholder declared under the bus's bare
    /// base name.
    fn find_node_for_decl<'n>(
        nodes: &'n mut TiVec<LocalNodeId, Node>,
        name: &Name,
        merge_base: &Option<Name>,
    ) -> Option<&'n mut Node> {
        if nodes.iter().any(|node| &node.name == name) {
            return nodes.iter_mut().find(|node| &node.name == name);
        }
        let base = merge_base.as_ref()?;
        let node = nodes.iter_mut().find(|node| &node.name == base && node.decls.is_empty())?;
        node.name = name.clone();
        Some(node)
    }

    fn lower_port_decl(
        &mut self,
        decl: ast::PortDecl,
        nodes: &mut TiVec<LocalNodeId, Node>,
        dst: &mut Vec<ModuleItem>,
        buses: &mut Vec<BusDecl>,
    ) {
        let discipline = decl.discipline().map(|it| it.as_name());
        let direction = decl.direction();

        let is_gnd = decl.net_type_token().map_or(false, |it| it.text() == kw::raw::ground);
        let ast_id = self.source_ast_id_map.ast_id(&decl);
        let names = self.expand_bus_names(decl.width(), decl.names(), ast_id.into(), buses);
        for (name, name_idx, merge_base) in names {
            let id = self.tree.data.ports.push_and_get_key(Port {
                name: name.clone(),
                discipline: discipline.clone(),
                is_input: is_input(&direction),
                is_output: is_output(&direction),
                ast_id,
                name_idx,
                is_gnd,
            });

            match Self::find_node_for_decl(nodes, &name, &merge_base) {
                Some(node) => node.decls.push(id.into()),
                None => {
                    let node = nodes.push_and_get_key(Node {
                        name,
                        is_port: true,
                        ast_id: ast_id.into(),
                        decls: vec![id.into()],
                    });
                    dst.push(node.into())
                }
            }
        }
    }

    fn lower_net_decl(
        &mut self,
        decl: ast::NetDecl,
        nodes: &mut TiVec<LocalNodeId, Node>,
        dst: &mut Vec<ModuleItem>,
        buses: &mut Vec<BusDecl>,
    ) {
        let discipline = decl.discipline().map(|it| it.as_name());
        let ast_id = self.source_ast_id_map.ast_id(&decl);

        let is_gnd = decl.net_type_token().map_or(false, |it| it.text() == kw::raw::ground);
        let names = self.expand_bus_names(decl.width(), decl.names(), ast_id.into(), buses);
        for (name, name_idx, merge_base) in names {
            let id = self.tree.data.nets.push_and_get_key(Net {
                name: name.clone(),
                discipline: discipline.clone(),
                ast_id,
                is_gnd,
                name_idx,
            });

            match Self::find_node_for_decl(nodes, &name, &merge_base) {
                Some(node) => node.decls.push(id.into()),
                None => {
                    let node = nodes.push_and_get_key(Node {
                        name,
                        is_port: false,
                        ast_id: ast_id.into(),
                        decls: vec![id.into()],
                    });
                    dst.push(node.into());
                }
            }
        }
    }

    fn lower_stmt<
        T: From<ItemTreeId<Param>> + From<ItemTreeId<Var>> + From<AstId<ast::BlockStmt>>,
    >(
        &mut self,
        stmt: ast::Stmt,
        parent_scope: &mut Vec<T>,
    ) {
        let mut block_stack = Vec::new();
        let mut block_scope_stack = Vec::new();
        let mut blocks = mem::take(&mut self.tree.blocks);

        for event in stmt.syntax().preorder() {
            match event {
                WalkEvent::Enter(node) => {
                    match_ast! {
                        match node {
                            ast::BlockStmt(block) => {
                                let ast_id = self.source_ast_id_map.ast_id(&block);
                                // A label that is no identifier (a keyword: `begin : repeat`) is a
                                // syntax error: the block is then a block without a name.
                                let name = block.block_scope().and_then(|it| Some(it.name()?.as_name()));
                                let is_scope = name.is_some();
                                let block_info = Block { name, scope_items: Vec::new()};
                                if is_scope {
                                    match block_scope_stack.last() {
                                        Some(block) => {
                                            let block = blocks.get_mut(block).unwrap();
                                             block.scope_items.push(ast_id.into());
                                        }
                                        None =>  parent_scope.push(ast_id.into()),
                                    };

                                    block_scope_stack.push(ast_id);
                                }

                                blocks.insert(ast_id, block_info);
                                block_stack.push(ast_id);
                            },
                            ast::VarDecl(var) => {
                              match block_stack.last() {
                                    Some(block) => {
                                        let block = blocks.get_mut(block).unwrap();
                                        self.lower_var(var, &mut block.scope_items, None)
                                    }
                                    None => self.lower_var(var, parent_scope, None),
                                }
                            },
                            ast::ParamDecl(param) => {
                              match block_stack.last() {
                                    Some(block) => {
                                        let block = blocks.get_mut(block).unwrap();
                                        self.lower_param(param, &mut block.scope_items)
                                    }
                                 None => self.lower_param(param, parent_scope),
                                }
                            },
                            _ => ()
                        }
                    }
                }
                WalkEvent::Leave(node) => {
                    if let Some(block) = ast::BlockStmt::cast(node) {
                        block_stack.pop();
                        if block.block_scope().and_then(|it| it.name()).is_some() {
                            block_scope_stack.pop();
                        }
                    }
                }
            }
        }

        self.tree.blocks = blocks;
    }

    /// Holds the initial value of an array variable (`param`: the default of an array
    /// parameter) against the `shape` of the array: one value per element, and with more
    /// than one range a pattern of patterns.
    fn check_array_init(
        &mut self,
        default: Option<ast::Expr>,
        shape: &[u32],
        ast_id: ErasedAstId,
        param: bool,
    ) {
        let rank = shape.len();
        let err = match default {
            // a parameter without a default is a syntax error
            None => return,
            Some(ast::Expr::ArrayExpr(pattern)) => match pattern::check_shape(&pattern, shape) {
                Ok(()) => return,
                Err(err) => err,
            },
            Some(_) => pattern::ShapeError::Values { range: 0, expected: shape[0], found: None },
        };
        self.tree.diagnostics.push(match err {
            pattern::ShapeError::Values { range, expected, found } => {
                ItemTreeDiagnostic::ArrayInit { ast_id, expected, found, param, range, rank }
            }
            pattern::ShapeError::ReplicationCount => {
                ItemTreeDiagnostic::ReplicationCount { ast_id }
            }
        });
    }

    /// Lowers a `VarDecl`. An array (`real x[0:3];`, Verilog-AMS 2023, 3.2, or with the
    /// range in front of the names, `real [0:3] x;`) is taken apart: one variable per
    /// element, in the order of the declared range from its left bound to its right one,
    /// which is the order of the values in an assignment pattern. `var_arrays` is `Some`
    /// in the body of a module and lists its arrays.
    fn lower_var<T: From<ItemTreeId<Var>>>(
        &mut self,
        decl: ast::VarDecl,
        dst: &mut Vec<T>,
        mut var_arrays: Option<&mut Vec<BusDecl>>,
    ) {
        let ty = decl.ty().as_type();
        let width = decl.width();

        for var in decl.vars() {
            let Some(name) = var.name() else { continue };
            let base_name = name.as_name();
            let ast_id = self.source_ast_id_map.ast_id(&var);

            // the ranges of an array stand behind its name, one or more: "real_identifier {
            // dimension }" (Syntax 3-1)
            let dimensions: Vec<ast::Range> = var.dimensions().collect();
            let ranges = match (width.clone(), dimensions.is_empty()) {
                (None, _) => dimensions,
                (Some(range), true) => vec![range],
                (Some(range), false) => {
                    self.tree.diagnostics.push(ItemTreeDiagnostic::ArrayDimensions {
                        ast_id: ast_id.into(),
                        param: false,
                    });
                    vec![range]
                }
            };

            let mut scalar = |this: &mut Self| {
                let var = Var { name: base_name.clone(), ast_id, ty: ty.clone(), elem: None };
                let id = this.tree.data.variables.push_and_get_key(var);
                dst.push(id.into());
            };

            if ranges.is_empty() {
                // ordinary (non-array) variable declaration
                scalar(self);
                continue;
            }

            let folded: Option<Vec<(i32, i32)>> = ranges.iter().map(fold_bus_range).collect();
            let Some(folded) = folded else {
                self.tree.diagnostics.push(ItemTreeDiagnostic::NonConstantBusWidth {
                    ast_id: ast_id.into(),
                    owner: RangeOwner::ArrayVar,
                });
                // fall back to a scalar declaration so compilation proceeds
                scalar(self);
                continue;
            };

            let len = super::array_len(&folded);
            if len > u64::from(MAX_ARRAY_LEN) {
                self.tree.diagnostics.push(ItemTreeDiagnostic::ArrayTooLong {
                    ast_id: ast_id.into(),
                    len,
                    param: false,
                });
                scalar(self);
                continue;
            }
            let len = len as u32;
            let dims = ArrayDims::new(folded);
            let shape = dims.shape();

            // "real_identifier { dimension } [ = constant_assignment_pattern ]" (Syntax 3-1):
            // one value per element; with more than one range a pattern of patterns
            self.check_array_init(var.default(), &shape, ast_id.into(), false);

            if let Some(var_arrays) = var_arrays.as_deref_mut() {
                // the name of the array, for the module that instantiates this one; an array
                // is no port, so that its range is of no use there
                let (left, right) = dims.ranges()[0];
                var_arrays.push(BusDecl {
                    base_name: base_name.clone(),
                    msb: left,
                    lsb: right,
                    ast_id: ast_id.into(),
                });
            }
            let repeated = match var.default() {
                Some(ast::Expr::ArrayExpr(pattern)) => array_repeats(&pattern, &shape),
                _ => ArrayRepeats::None,
            };
            for pos in 0..len {
                let var = Var {
                    name: ArrayDims::elem_name(&base_name, &dims.indices(pos)),
                    ast_id,
                    ty: ty.clone(),
                    elem: Some(ArrayElem {
                        array: base_name.clone(),
                        dims: dims.clone(),
                        pos,
                        repeated: repeated.at(pos),
                    }),
                };
                let id = self.tree.data.variables.push_and_get_key(var);
                dst.push(id.into());
            }
        }
    }

    /// Lowers the parameters of one declaration. An array (`parameter real c[0:3] = '{1.0,
    /// 2.0, 3.0, 4.0};`, Verilog-AMS 2023, 3.4.4) is taken apart like an array variable
    /// (`lower_var`): one parameter per element, declared from the left bound of the range
    /// to the right one, which is the order of the values in the assignment pattern.
    fn lower_param<T: From<ItemTreeId<Param>>>(&mut self, decl: ast::ParamDecl, dst: &mut Vec<T>) {
        let ty = decl.ty().map(|ty| ty.as_type());
        let is_local = decl.localparam_token().is_some();
        for param in decl.paras() {
            let Some(name) = param.name() else { continue };
            let base_name = name.as_name();
            let ast_id = self.source_ast_id_map.ast_id(&param);

            let mut scalar = |this: &mut Self| {
                let param =
                    Param { name: base_name.clone(), is_local, ty: ty.clone(), ast_id, elem: None };
                let id = this.tree.data.parameters.push_and_get_key(param);
                dst.push(id.into());
            };

            // more than one range: `parameter real c[0:2][0:2] = '{'{...}, ...};` (3.4.8)
            let ranges: Vec<ast::Range> = param.dimensions().collect();
            if ranges.len() > 1 {
                if ty.is_none() {
                    self.tree
                        .diagnostics
                        .push(ItemTreeDiagnostic::ArrayParamNoType { ast_id: ast_id.into() });
                }
                // Ranges that cannot be used are reported; so that the rest of the module
                // is checked without errors that follow from it, the array then has the
                // ranges that its default has values for.
                let recover = match param.default() {
                    Some(ast::Expr::ArrayExpr(pattern)) => {
                        pattern::own_shape(&pattern, ranges.len())
                    }
                    _ => None,
                }
                .map(|shape| shape.iter().map(|&len| (0, len as i32 - 1)).collect::<Vec<_>>())
                .filter(|ranges| super::array_len(ranges) <= u64::from(MAX_ARRAY_PARAM_LEN));
                let folded: Option<Vec<(i32, i32)>> = ranges.iter().map(fold_bus_range).collect();
                let folded = match folded {
                    Some(folded) => {
                        let len = super::array_len(&folded);
                        if len <= u64::from(MAX_ARRAY_PARAM_LEN) {
                            Some(folded)
                        } else {
                            self.tree.diagnostics.push(ItemTreeDiagnostic::ArrayTooLong {
                                ast_id: ast_id.into(),
                                len,
                                param: true,
                            });
                            recover
                        }
                    }
                    None => {
                        self.tree.diagnostics.push(ItemTreeDiagnostic::NonConstantBusWidth {
                            ast_id: ast_id.into(),
                            owner: RangeOwner::ArrayParam,
                        });
                        recover
                    }
                };
                let Some(folded) = folded else {
                    // fall back to a scalar declaration so compilation proceeds
                    scalar(self);
                    continue;
                };
                let len = super::array_len(&folded);
                let dims = ArrayDims::new(folded);
                let shape = dims.shape();
                self.check_array_init(param.default(), &shape, ast_id.into(), true);
                let repeated = match param.default() {
                    Some(ast::Expr::ArrayExpr(pattern)) => array_repeats(&pattern, &shape),
                    _ => ArrayRepeats::None,
                };
                for pos in 0..len as u32 {
                    let param = Param {
                        name: ArrayDims::elem_name(&base_name, &dims.indices(pos)),
                        is_local,
                        ty: ty.clone(),
                        ast_id,
                        elem: Some(ArrayElem {
                            array: base_name.clone(),
                            dims: dims.clone(),
                            pos,
                            repeated: repeated.at(pos),
                        }),
                    };
                    let id = self.tree.data.parameters.push_and_get_key(param);
                    dst.push(id.into());
                }
                continue;
            }

            let mut dimensions = ranges.into_iter();
            let Some(range) = dimensions.next() else {
                // ordinary (non-array) parameter. A pattern is no value of it: with a type
                // that is a type mismatch, without one there is no type to hold it against
                if ty.is_none() && matches!(param.default(), Some(ast::Expr::ArrayExpr(_))) {
                    self.tree
                        .diagnostics
                        .push(ItemTreeDiagnostic::ParamPatternNoRange { ast_id: ast_id.into() });
                }
                scalar(self);
                continue;
            };
            // "A type of a parameter array shall be given in the declaration." (3.4.4)
            if ty.is_none() {
                self.tree
                    .diagnostics
                    .push(ItemTreeDiagnostic::ArrayParamNoType { ast_id: ast_id.into() });
            }

            // A range that cannot be used is reported; so that the rest of the module is
            // checked without errors that follow from it, the array then has as many
            // elements as its default has values.
            let values = match param.default() {
                Some(ast::Expr::ArrayExpr(pattern)) => pattern::len(&pattern).unwrap_or(0),
                _ => 0,
            };
            let recover = (1..=u64::from(MAX_ARRAY_PARAM_LEN)).contains(&values);
            // an array that is too long and has a default of as many values: declared with
            // its first elements, which take the first values
            let mut cut = false;
            let (left, right) = match fold_bus_range(&range) {
                Some((left, right)) => {
                    let len = (i64::from(left) - i64::from(right)).unsigned_abs() + 1;
                    if len <= u64::from(MAX_ARRAY_PARAM_LEN) {
                        (left, right)
                    } else {
                        self.tree.diagnostics.push(ItemTreeDiagnostic::ArrayTooLong {
                            ast_id: ast_id.into(),
                            len,
                            param: true,
                        });
                        if recover {
                            (0, values as i32 - 1)
                        } else if values == len {
                            cut = true;
                            (left, super::array_index(left, right, MAX_ARRAY_PARAM_LEN - 1))
                        } else {
                            scalar(self);
                            continue;
                        }
                    }
                }
                None => {
                    self.tree.diagnostics.push(ItemTreeDiagnostic::NonConstantBusWidth {
                        ast_id: ast_id.into(),
                        owner: RangeOwner::ArrayParam,
                    });
                    if !recover {
                        // fall back to a scalar declaration so compilation proceeds
                        scalar(self);
                        continue;
                    }
                    (0, values as i32 - 1)
                }
            };
            let len = left.abs_diff(right) + 1;

            // "parameter_identifier range = constant_assignment_pattern { value_range }"
            // (Syntax 3-2): one value per element
            match param.default() {
                // a parameter without a default is a syntax error
                None => (),
                Some(_) if cut => (),
                Some(ast::Expr::ArrayExpr(pattern)) => match pattern::len(&pattern) {
                    Some(found) if found == u64::from(len) => (),
                    Some(found) => self.tree.diagnostics.push(ItemTreeDiagnostic::ArrayInit {
                        ast_id: ast_id.into(),
                        expected: len,
                        found: Some(found),
                        param: true,
                        range: 0,
                        rank: 1,
                    }),
                    None => self
                        .tree
                        .diagnostics
                        .push(ItemTreeDiagnostic::ReplicationCount { ast_id: ast_id.into() }),
                },
                Some(_) => self.tree.diagnostics.push(ItemTreeDiagnostic::ArrayInit {
                    ast_id: ast_id.into(),
                    expected: len,
                    found: None,
                    param: true,
                    range: 0,
                    rank: 1,
                }),
            }

            let repeats_from = match param.default() {
                Some(ast::Expr::ArrayExpr(pattern)) => pattern::repeats_from(&pattern),
                _ => None,
            };
            let dims = ArrayDims::one(left, right);
            for pos in 0..len {
                let repeated = repeats_from.map_or(false, |from| pos as usize >= from);
                let param = Param {
                    name: super::bus_bit_name(&base_name, super::array_index(left, right, pos)),
                    is_local,
                    ty: ty.clone(),
                    ast_id,
                    elem: Some(ArrayElem {
                        array: base_name.clone(),
                        dims: dims.clone(),
                        pos,
                        repeated,
                    }),
                };
                let id = self.tree.data.parameters.push_and_get_key(param);
                dst.push(id.into());
            }
        }
    }

    fn lower_alias_param<T: From<ItemTreeId<AliasParam>>>(
        &mut self,
        decl: ast::AliasParam,
        dst: &mut Vec<T>,
    ) {
        let name = decl.name();
        let src = decl.src();

        if let (Some(name), Some(src)) = (name, src) {
            let src = match src {
                ParamRef::Path(path) => Path::resolve(path),
                ParamRef::SysFun(fun) => Some(Path::new_ident(fun.as_name())),
            };
            let param = AliasParam {
                name: name.as_name(),
                src,
                ast_id: self.source_ast_id_map.ast_id(&decl),
            };
            let param = self.tree.data.alias_parameters.push_and_get_key(param);
            dst.push(param.into())
        }
    }
}

/// Which places of the pattern of a declaration have a value that a place before them
/// has (`ArrayElem::repeated`).
enum ArrayRepeats {
    None,
    /// An array with one range: the places from this one on.
    From(usize),
    /// An array with more than one range: place by place.
    Places(Vec<bool>),
}

impl ArrayRepeats {
    fn at(&self, pos: u32) -> bool {
        match self {
            ArrayRepeats::None => false,
            ArrayRepeats::From(from) => pos as usize >= *from,
            ArrayRepeats::Places(places) => places.get(pos as usize).copied().unwrap_or(false),
        }
    }
}

fn array_repeats(pattern: &ast::ArrayExpr, shape: &[u32]) -> ArrayRepeats {
    if shape.len() == 1 {
        pattern::repeats_from(pattern).map_or(ArrayRepeats::None, ArrayRepeats::From)
    } else {
        ArrayRepeats::Places(pattern::repeated_places(pattern, shape))
    }
}
