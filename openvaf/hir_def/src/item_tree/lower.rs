use ordered_float::OrderedFloat;
use std::mem;
use std::sync::Arc;

use arena::IdxRange;
use basedb::{AstId, AstIdMap, ErasedAstId, FileId};
use syntax::ast::{self, ParamRef, PathSegmentKind};
use syntax::name::{kw, AsIdent, AsName, Name};
use syntax::{match_ast, AstNode, ConstExprValue, WalkEvent};
use typed_index_collections::TiVec;

use super::{
    ArrayDims, ArrayElem, Block, Branch, BranchElem, BranchKind, BusDecl, Discipline,
    DisciplineAttr, DisciplineAttrKind, Domain, Function, FunctionArg, FunctionItem, Genvar,
    Instantiation, ItemTree, ItemTreeDiagnostic, ItemTreeId, Module, ModuleItem, NamedEvent,
    Nature, NatureAttr, NatureRef, NatureRefKind, Net, Node, NodeTypeDecl, Param, Port, RangeOwner,
    RootItem, Var, MAX_ARRAY_LEN, MAX_ARRAY_PARAM_LEN,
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
/// can not. `None` if a bound is missing, is no such expression or has no value (an
/// overflow, a division by zero).
fn fold_bus_range(range: &ast::Range) -> Option<(i32, i32)> {
    let bound = |bound: Option<ast::Expr>| {
        let (val, _) = genvar_expr::eval(&bound?, &mut |_| Err(NoValue::Other)).ok()?;
        Some(val)
    };
    Some((bound(range.start())?, bound(range.end())?))
}

fn is_input(direction: &Option<ast::Direction>) -> bool {
    direction.as_ref().map_or(false, |it| it.input_token().is_some() || it.inout_token().is_some())
}

fn is_output(direction: &Option<ast::Direction>) -> bool {
    direction.as_ref().map_or(false, |it| it.output_token().is_some() || it.inout_token().is_some())
}

pub(super) struct Ctx {
    tree: ItemTree,
    source_ast_id_map: Arc<AstIdMap>,
}

impl Ctx {
    pub(super) fn new(db: &dyn HirDefDB, file: FileId) -> Self {
        Self { tree: ItemTree::default(), source_ast_id_map: db.ast_id_map(file) }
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
        for (id, attr) in decl.discipline_attrs().enumerate() {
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

        for (id, attr) in decl.nature_attrs().enumerate() {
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
        let vector_branches = self.expand_vector_branches(&mut items, &buses);

        let res =
            Module { name, nodes, items, ast_id, num_ports, buses, var_arrays, vector_branches };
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
                if let Some(arg) = args.iter_mut().find(|arg| arg.name == self.tree[*var].name) {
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
    fn resolve_branch_endpoint(
        &mut self,
        endpoint: ast::BranchEndpoint,
        ast_id: ErasedAstId,
    ) -> Option<Path> {
        match endpoint {
            ast::BranchEndpoint::Plain(path) => Path::resolve(path),
            ast::BranchEndpoint::BitSelect(base, index) => {
                // the bit of a bus of the module, or of one that a path leads to: of an
                // instance (`x1.w[1]`)
                let mut path = Path::resolve(base)?;
                let base_name = path.segments.pop()?;
                let idx = match index.as_constexprval() {
                    Some(ConstExprValue::Int(i)) => i,
                    _ => {
                        self.tree
                            .diagnostics
                            .push(ItemTreeDiagnostic::NonConstantBranchBitSelect { ast_id });
                        return None;
                    }
                };
                path.segments.push(super::bus_bit_name(&base_name, idx));
                Some(path)
            }
        }
    }

    fn lower_branch(&mut self, decl: ast::BranchDecl, dst: &mut Vec<ModuleItem>) {
        let ast_id = self.source_ast_id_map.ast_id(&decl);
        let kind = decl
            .branch_kind()
            .and_then(|kind| {
                let res = match kind {
                    ast::BranchKind::PortFlow(flow) => {
                        let port = flow.port()?;
                        if flow.indices().next().is_some() {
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
                        BranchKind::NodeGnd(self.resolve_branch_endpoint(node, ast_id.into())?)
                    }
                    ast::BranchKind::Nodes(hi, lo) => BranchKind::Nodes(
                        self.resolve_branch_endpoint(hi, ast_id.into())?,
                        self.resolve_branch_endpoint(lo, ast_id.into())?,
                    ),
                };
                Some(res)
            })
            .unwrap_or(BranchKind::Missing);
        for (name_idx, name) in decl.names().enumerate() {
            let branch =
                Branch { name: name.as_name(), kind: kind.clone(), ast_id, name_idx, elem: None };
            let id = self.tree.data.branches.push_and_get_key(branch);
            dst.push(id.into());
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
    /// endpoints that select a bit outside the range of their bus, and the branches that
    /// are declared for a bus port. A bus named without an index is the terminal of a
    /// vector branch, which `expand_vector_branches` takes apart after this pass.
    fn check_branch_bus_refs(&mut self, dst: &[ModuleItem], buses: &[BusDecl]) {
        if buses.is_empty() {
            return;
        }
        // the branches that are declared for a bus port: reported here, and without a
        // port for what follows
        let mut of_bus_port = Vec::new();
        for item in dst {
            if let ModuleItem::Branch(id) = item {
                let branch = &self.tree.data.branches[*id];
                let ast_id = branch.ast_id.into();
                if let BranchKind::PortFlow(port) = &branch.kind {
                    let bus = port
                        .as_ident()
                        .and_then(|ident| buses.iter().find(|bus| bus.base_name == ident));
                    if let Some(bus) = bus {
                        of_bus_port.push((*id, bus.base_name.clone()));
                        continue;
                    }
                }
                let endpoints: Vec<&Path> = match &branch.kind {
                    BranchKind::PortFlow(p) | BranchKind::NodeGnd(p) => vec![p],
                    BranchKind::Nodes(p1, p2) => vec![p1, p2],
                    BranchKind::Missing => vec![],
                };
                for path in endpoints {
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
                                self.tree.diagnostics.push(
                                    ItemTreeDiagnostic::BranchBitSelectOutOfRange {
                                        ast_id,
                                        bus_name: bus.base_name.clone(),
                                        index: idx,
                                        msb: bus.msb,
                                        lsb: bus.lsb,
                                    },
                                );
                            }
                        }
                    }
                }
            }
        }
        for (id, bus_name) in of_bus_port {
            let ast_id = self.tree.data.branches[id].ast_id.into();
            // once for a declaration with more than one name (`branch (<t>) p1, p2;`)
            let reported = ItemTreeDiagnostic::PortBranchOfBus { ast_id, bus_name };
            if !self.tree.diagnostics.contains(&reported) {
                self.tree.diagnostics.push(reported);
            }
            self.tree.data.branches[id].kind = BranchKind::Missing;
        }
    }

    /// Post-pass run once a module's `buses` registry is fully known: takes the vector
    /// branches apart (Verilog-AMS 2023, 3.12). A branch with a bus as a terminal, named
    /// without an index (`branch (a, b) br;`, `branch (a, c) br;`, `branch (a) br;`), is
    /// declared element by element, as a bus is declared bit by bit: one branch for each
    /// net of the bus, named `bus_bit_name(br, pos)` and indexed from 0, in the place of
    /// the declaration among the items of the module. Element `pos` joins the nets at
    /// position `pos` of two buses, counted from the left of each range as it is declared
    /// ([`BranchElem::pos`]); a terminal that is a scalar net is that of every element,
    /// and with one bus alone every element goes to the ground.
    ///
    /// Two buses of different sizes are an error, once for a declaration. The elements
    /// are declared all the same, as many as the larger bus has nets, so that a use of one
    /// is no error of its own: an element that only the larger bus has a net for is a
    /// branch from that net to the ground. (A branch without terminals,
    /// `BranchKind::Missing`, is no destination of a contribution.)
    ///
    /// Returns the vector branches of the module (`Module::vector_branches`).
    fn expand_vector_branches(
        &mut self,
        items: &mut Vec<ModuleItem>,
        buses: &[BusDecl],
    ) -> Vec<BusDecl> {
        let mut vector_branches = Vec::new();
        if buses.is_empty() {
            return vector_branches;
        }
        let bus_of = |path: &Path| {
            let ident = path.as_ident()?;
            buses.iter().find(|bus| bus.base_name == ident)
        };
        // the net of a terminal for the element at `pos`: none past the last net of a bus
        let net = |path: &Path, bus: Option<&BusDecl>, pos: u32| match bus {
            Some(bus) if pos < bus.len() => {
                let bit = super::array_index(bus.msb, bus.lsb, pos);
                Some(Path::new_ident(bus.bit_name(bit)))
            }
            Some(_) => None,
            None => Some(path.clone()),
        };

        let mut expanded = Vec::with_capacity(items.len());
        for item in mem::take(items) {
            let ModuleItem::Branch(id) = item else {
                expanded.push(item);
                continue;
            };
            let branch = self.tree.data.branches[id].clone();
            let (hi, lo) = match &branch.kind {
                BranchKind::NodeGnd(hi) => (hi, None),
                BranchKind::Nodes(hi, lo) => (hi, Some(lo)),
                // the branch of a bus port was reported (`check_branch_bus_refs`)
                BranchKind::PortFlow(_) | BranchKind::Missing => {
                    expanded.push(item);
                    continue;
                }
            };
            let hi_bus = bus_of(hi);
            let lo_bus = lo.and_then(bus_of);
            let len = match (hi_bus, lo_bus) {
                // a branch between scalar nets
                (None, None) => {
                    expanded.push(item);
                    continue;
                }
                (Some(bus), None) | (None, Some(bus)) => bus.len(),
                (Some(hi_bus), Some(lo_bus)) => {
                    if hi_bus.len() != lo_bus.len() {
                        // once for a declaration with more than one name
                        let bus = |bus: &BusDecl| (bus.base_name.clone(), bus.msb, bus.lsb);
                        let reported = ItemTreeDiagnostic::VectorBranchSizes {
                            ast_id: branch.ast_id.into(),
                            hi: bus(hi_bus),
                            lo: bus(lo_bus),
                        };
                        if !self.tree.diagnostics.contains(&reported) {
                            self.tree.diagnostics.push(reported);
                        }
                    }
                    hi_bus.len().max(lo_bus.len())
                }
            };

            let buses =
                [hi_bus.map(|bus| bus.base_name.clone()), lo_bus.map(|bus| bus.base_name.clone())];
            for pos in 0..len {
                let kind = match (net(hi, hi_bus, pos), lo.map(|lo| net(lo, lo_bus, pos))) {
                    (Some(hi), None) => BranchKind::NodeGnd(hi),
                    (Some(hi), Some(Some(lo))) => BranchKind::Nodes(hi, lo),
                    // two buses of different sizes, past the last net of the smaller one
                    (Some(net), Some(None)) | (None, Some(Some(net))) => BranchKind::NodeGnd(net),
                    (None, _) => BranchKind::Missing,
                };
                let elem = Branch {
                    name: super::bus_bit_name(&branch.name, pos as i32),
                    name_idx: branch.name_idx,
                    kind,
                    ast_id: branch.ast_id,
                    elem: Some(BranchElem {
                        vector: branch.name.clone(),
                        pos,
                        buses: buses.clone(),
                    }),
                };
                // element 0 is the branch that the declaration was lowered to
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
                msb: 0,
                lsb: len as i32 - 1,
                ast_id: branch.ast_id.into(),
            });
        }
        *items = expanded;
        vector_branches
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
