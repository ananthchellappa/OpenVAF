//! HIR (previously known as descriptors) provides a high-level object oriented
//! access to Verilog-A code.
//!
//! HIR is the public API of all the compiler logic above syntax trees.
//! It is written in "OO" style. Each type is self contained (as in, it knows it's
//! parents and full context). It should be "clean code".
//!
//! `hir_*` crates are the implementation of the compiler logic.
//! They are written in "ECS" style, with relatively little abstractions.
//! Many types are not self-contained, and explicitly use local indexes, arenas, etc.

use std::sync::Arc;

use basedb::diagnostics::sink::Buffer;
pub use basedb::diagnostics::DiagnosticSink;
use basedb::diagnostics::{ConsoleSink, Report, Severity};
use basedb::{BaseDB, FileId};
pub use hir_def::body::{ConstraintValue, ParamConstraint};
use hir_def::db::HirDefDB;
pub use hir_def::expr::CaseCond;
pub use hir_def::nameres::diagnostics::PathResolveError;
use hir_def::nameres::{DefMap, LocalScopeId, ScopeDefItem};
use hir_def::{
    AliasParamId, BlockId, BlockLoc, BranchId, DefWithBodyId, DisciplineId, FunctionId,
    LocalFunctionArgId, Lookup, ModuleId, ModuleLoc, NamedEventId, NatureAttrId, NatureId, NodeId,
    ParamId, VarId,
};
pub use hir_def::{BuiltIn, Case, Literal, ParamSysFun, Path, Type};
pub use hir_ty::builtin;
use hir_ty::db::HirTyDB as HirDatabase;
use hir_ty::inference;
pub use hir_ty::inference::ScanConversion;
pub use hir_ty::table_model::{TableDim, TableLayout, TableModel, TableSource};
pub use hir_ty::validation::RandomForm;
pub use rec_declarations::RecDeclarations;
use salsa::InternKey;
use smol_str::SmolStr;
use syntax::ast;
pub use syntax::name::Name;
use syntax::sourcemap::FileSpan;

pub use crate::attributes::AstCache;
pub use crate::body::{
    ArrayAssignment, ArrayAssignmentRhs, ArrayElements, ArraySelect, ArraySelectBy,
    ArraySelectElements, AssignmentLhs, Body, BodyRef, ContributeKind, Event, Expr, ExprId,
    GlobalEvent, MonitoredEvent, Ref, ResolvedFun, Stmt, StmtId,
};
pub use crate::db::CompilationDB;
pub use crate::elaborate::InstantiationError;

mod attributes;
mod body;
mod db;
pub mod diagnostics;
mod elaborate;
mod rec_declarations;

pub mod signatures {
    pub use hir_ty::builtin::{
        ABSDELAY_MAX, ABS_INT, ABS_REAL, DDX_POT, IDTMOD_IC, IDTMOD_IC_MODULUS,
        IDTMOD_IC_MODULUS_OFFSET, IDTMOD_IC_MODULUS_OFFSET_NATURE, IDTMOD_IC_MODULUS_OFFSET_TOL,
        IDTMOD_NO_IC, IDT_IC, IDT_IC_ASSERT, IDT_IC_ASSERT_NATURE, IDT_IC_ASSERT_TOL, IDT_NO_IC,
        LIMIT_BUILTIN_FUNCTION, MAX_INT, MAX_REAL, NATURE_ACCESS_BRANCH, NATURE_ACCESS_NODES,
        NATURE_ACCESS_NODE_GND, NATURE_ACCESS_PORT_FLOW, SIMPARAM_DEFAULT, SIMPARAM_NO_DEFAULT,
    };
    pub use hir_ty::types::{Signature, BOOL_EQ, INT_EQ, INT_OP, REAL_EQ, REAL_OP, STR_EQ, STR_OP};
}

/// A root file represents a compilation root file.
/// A phsical file may be part of multiple root filer trough
/// include statements. This is however not the case here
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct CompilationUnit {
    root_file: FileId,
}

/// Passes on the errors of the flattened text of a file, and none of its warnings
struct ErrorsOnly<'a, S>(&'a mut S);

impl<S: DiagnosticSink> DiagnosticSink for ErrorsOnly<'_, S> {
    fn add_report(&mut self, report: Report) {
        if matches!(report.severity, Severity::Error | Severity::Bug) {
            self.0.add_report(report)
        }
    }
}

impl CompilationUnit {
    /// The name of the file as it was written, also where the root file is the text that
    /// its instantiations were flattened to
    pub fn name(self, db: &CompilationDB) -> String {
        db.file_path(db.source_file()).name().unwrap_or_else(|| String::from("~.va"))
    }

    // Lowering AST -> HIR for module body
    //
    // What is said about a file is said about the file as it was written: every error
    // and every warning, at its place. Where the instantiations of the file were
    // flattened (`crate::elaborate`), the root file is another text. The file has no
    // error then, and its warnings would come once more from that text, at places that
    // are none of the file and once for each instance of a module: they are left out. An
    // error of that text is one that only the flattening brings about.
    pub fn diagnostics(self, db: &CompilationDB, sink: &mut impl DiagnosticSink) {
        let source_file = db.source_file();
        diagnostics::collect(db, source_file, sink);
        crate::elaborate::undeclared_nets(db, source_file, sink);
        if source_file != self.root_file {
            diagnostics::collect(db, self.root_file, &mut ErrorsOnly(sink))
        }
    }

    pub fn root_file(self) -> FileId {
        self.root_file
    }

    pub fn test_diagnostics(&self, db: &CompilationDB) -> String {
        let mut buf = Buffer::no_color();
        {
            let mut sink = ConsoleSink::buffer(db, &mut buf);
            sink.annonymize_paths();
            self.diagnostics(db, &mut sink);
        }
        let data = buf.into_inner();
        String::from_utf8(data).unwrap()
    }

    pub fn modules(self, db: &CompilationDB) -> Vec<Module> {
        let root_def_map = db.def_map(self.root_file);
        root_def_map[root_def_map.entry()]
            .declarations
            .iter()
            .filter_map(|(_, def)| {
                if let ScopeDefItem::ModuleId(id) = *def {
                    Some(Module { id })
                } else {
                    None
                }
            })
            .collect()
    }

    pub fn ast(&self, db: &CompilationDB) -> attributes::AstCache {
        attributes::AstCache::new(db, self.root_file)
    }

    pub fn preprocess(&self, db: &CompilationDB) -> syntax::Preprocess {
        db.preprocess(self.root_file)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct Module {
    id: ModuleId,
}

stdx::impl_debug! {
    match Module{
        Module{ id } => "{id:?}";
    }
}

impl Module {
    pub fn name(self, db: &CompilationDB) -> String {
        db.module_data(self.id).name.to_string()
    }

    pub fn uuid(self, _db: &CompilationDB) -> u32 {
        self.id.as_intern_id().as_u32()
    }

    fn lookup(self, db: &CompilationDB) -> ModuleLoc {
        self.id.lookup(db)
    }

    /// The transition time of the `` `default_transition `` directive that precedes this
    /// module: "For all transition filters which follow this directive and do not have rise
    /// time and fall time arguments specified, transition_time is used as the default rise
    /// and fall time values." (Verilog-AMS 2023, 10.3). The directive stands outside of
    /// every module, so that the filters of a module have the one that precedes the module.
    ///
    /// `None` where the simulator decides: "If a `default_transition directive is not used
    /// in the description, transition_time is controlled by the simulator." A time of zero
    /// says the same, since a rise time of zero is the one that the directive replaces.
    pub fn default_transition(self, db: &CompilationDB) -> Option<f64> {
        let loc = self.lookup(db);
        let start = loc.ast_ptr(db).range().start();
        db.preprocess(loc.scope.root_file).default_transition(start).filter(|time| *time > 0.0)
    }

    /// list of all child scopes.
    pub fn child_scopes(self, db: &CompilationDB) -> Vec<Scope> {
        Scope::Module(self).children(db)
    }

    /// list of all declarations.
    pub fn declarations(self, db: &CompilationDB) -> Vec<Scope> {
        Scope::Module(self).children(db)
    }

    pub fn internal_nodes(self, db: &CompilationDB) -> Vec<Node> {
        db.module_data(self.id).internal_nodes.iter().map(|&id| Node { id }).collect()
    }

    pub fn ports(self, db: &CompilationDB) -> Vec<Node> {
        db.module_data(self.id).ports.iter().map(|&id| Node { id }).collect()
    }

    pub fn rec_declarations(self, db: &CompilationDB) -> RecDeclarations<'_> {
        RecDeclarations::new(Scope::Module(self), db)
    }

    pub fn analog_initial_block(&self, db: &CompilationDB) -> Body {
        Body::new(DefWithBodyId::ModuleId { initial: true, module: self.id }, db)
    }

    pub fn analog_block(&self, db: &CompilationDB) -> Body {
        Body::new(DefWithBodyId::ModuleId { initial: false, module: self.id }, db)
    }

    /// The calls to the built-in functions selected by `which` in the analog
    /// blocks and the analog functions of this module, with their place in
    /// the source
    pub fn builtin_calls(
        &self,
        db: &CompilationDB,
        which: impl Fn(BuiltIn) -> bool,
    ) -> Vec<(BuiltIn, FileSpan)> {
        let mut calls = Vec::new();
        let (scope, def_map) = Scope::Module(*self).def_map_and_scope(db);
        for def in def_map[scope].declarations.values() {
            if let ScopeDefItem::FunctionId(function) = *def {
                calls.extend(builtin_calls(db, function.into(), &which));
            }
        }
        for initial in [true, false] {
            let def = DefWithBodyId::ModuleId { initial, module: self.id };
            calls.extend(builtin_calls(db, def, &which));
        }
        calls
    }

    // todo: just temporary for VAE, this needs to be cleaned up
    pub fn lookup_var(
        &self,
        db: &CompilationDB,
        path: &Path,
    ) -> Result<Variable, PathResolveError> {
        let scope = self.id.lookup(db).scope;
        scope.resolve_item_path(db, path).map(|id| Variable { id })
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct Block {
    id: BlockId,
}

stdx::impl_debug! {
    match Block{
        Block{ id } => "{id:?}";
    }
}

impl Block {
    pub fn name(self, db: &CompilationDB) -> String {
        self.lookup(db).name(db).to_string()
    }

    fn lookup(self, db: &CompilationDB) -> BlockLoc {
        self.id.lookup(db)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct Function {
    id: FunctionId,
}

stdx::impl_debug! {
    match Function{
        Function{ id } => "{id:?}";
    }
}

impl Function {
    pub fn name(self, db: &CompilationDB) -> String {
        db.function_data(self.id).name.to_string()
    }

    pub fn return_ty(self, db: &CompilationDB) -> Type {
        db.function_data(self.id).return_ty.clone()
    }

    pub fn arg(self, idx: usize, db: &CompilationDB) -> FunctionArg {
        // AB: debug assertion should be > because length>index
        debug_assert!(db.function_data(self.id).args.len() > idx);
        FunctionArg { fun_id: self.id, arg_id: idx.into() }
    }
    pub fn args(self, db: &CompilationDB) -> impl Iterator<Item = FunctionArg> + Clone {
        let args = db.function_data(self.id).args.len();
        (0..args).map(move |i| FunctionArg { fun_id: self.id, arg_id: i.into() })
    }

    pub fn body(&self, db: &CompilationDB) -> Body {
        Body::new(self.id.into(), db)
    }

    /// The variables of the function in the order of their declarations, with the
    /// elements of its arguments that are arrays and the variables of its named blocks.
    /// Where the value of a parameter calls the function, each call starts with their
    /// initial values: the set-up of a model or an instance has kept nothing for them.
    pub fn variables(self, db: &CompilationDB) -> Vec<Variable> {
        let vars = hir_def::nameres::function_vars(db, self.id);
        vars.into_iter().map(|id| Variable { id }).collect()
    }
}

/// The calls to the built-in functions selected by `which` in a body, in the
/// order of the source
fn builtin_calls(
    db: &CompilationDB,
    def: DefWithBodyId,
    which: &dyn Fn(BuiltIn) -> bool,
) -> Vec<(BuiltIn, FileSpan)> {
    let root_file = db.compilation_unit().root_file();
    let parse = db.parse(root_file);
    let sm = db.sourcemap(root_file);
    let body_sm = db.body_source_map(def);
    let mut calls: Vec<_> = db
        .inference_result(def)
        .resolved_calls
        .iter()
        .filter_map(|(&expr, fun)| match fun {
            inference::ResolvedFun::BuiltIn(builtin) if which(*builtin) => {
                let src = body_sm.expr_map_back[expr].as_ref()?;
                Some((*builtin, parse.to_file_span(src.range(), &sm)))
            }
            _ => None,
        })
        .collect();
    calls.sort_by_key(|(_, span)| (span.file, span.range.start()));
    calls
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct FunctionArg {
    fun_id: FunctionId,
    arg_id: LocalFunctionArgId,
}

impl FunctionArg {
    pub fn function(self) -> Function {
        Function { id: self.fun_id }
    }

    pub fn name(self, db: &CompilationDB) -> String {
        db.function_data(self.fun_id).args[self.arg_id].name.to_string()
    }

    pub fn ty(self, db: &CompilationDB) -> Type {
        db.function_data(self.fun_id).args[self.arg_id].ty.clone()
    }

    pub fn is_input(self, db: &CompilationDB) -> bool {
        db.function_data(self.fun_id).args[self.arg_id].is_input
    }

    pub fn is_output(self, db: &CompilationDB) -> bool {
        db.function_data(self.fun_id).args[self.arg_id].is_output
    }

    /// The elements of an argument that is an array (`input a; real a[0:3];`, Verilog-AMS
    /// 2023, 4.7.1), from its left bound to its right one; `None` for an argument that is
    /// a single value. The elements are variables of the function: a call gives them the
    /// values of its array before the statements of the function, and writes those of an
    /// `output` or `inout` argument back behind them.
    pub fn array(self, db: &CompilationDB) -> Option<Vec<Variable>> {
        let array = db.function_data(self.fun_id).arg_array(db, self.fun_id, self.arg_id)?;
        match array.elements(db) {
            hir_def::nameres::ArrayElems::Vars(elems) => {
                Some(elems.into_iter().map(|id| Variable { id }).collect())
            }
            hir_def::nameres::ArrayElems::Params(_) => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Copy, Hash)]
pub enum BranchWrite {
    Named(Branch),
    Unnamed { hi: Node, lo: Option<Node> },
}

impl BranchWrite {
    pub fn nodes(self, db: &CompilationDB) -> (Node, Option<Node>) {
        match self {
            BranchWrite::Named(branch) => match branch.kind(db) {
                BranchKind::Nodes(hi, lo) => (hi, Some(lo)),
                BranchKind::NodeGnd(hi) => (hi, None),
                BranchKind::PortFlow(_) => unreachable!(),
            },
            BranchWrite::Unnamed { hi, lo } => (hi, lo),
        }
    }
}

impl From<inference::BranchWrite> for BranchWrite {
    #[inline]
    fn from(inner: inference::BranchWrite) -> Self {
        match inner {
            inference::BranchWrite::Named(branch) => BranchWrite::Named(Branch { id: branch }),
            inference::BranchWrite::Unnamed { hi, lo } => {
                BranchWrite::Unnamed { hi: Node { id: hi }, lo: lo.map(|id| Node { id }) }
            }
        }
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Scope {
    Module(Module),
    Block(Block),
    Function(Function),
}

impl Scope {
    fn def_map_and_scope(self, db: &CompilationDB) -> (LocalScopeId, Arc<DefMap>) {
        match self {
            Scope::Module(module) => {
                let id = module.lookup(db);
                (id.scope.local_scope, id.def_map(db))
            }
            Scope::Block(block) => {
                let def_map = db.block_def_map(block.id).expect("block is named");
                (def_map.entry(), def_map)
            }
            Scope::Function(func) => {
                let def_map = db.function_def_map(func.id);
                (def_map.entry(), def_map)
            }
        }
    }

    /// Iterates over all child modules.
    pub fn children(self, db: &CompilationDB) -> Vec<Scope> {
        let (scope, def_map) = self.def_map_and_scope(db);
        def_map[scope]
            .children
            .values()
            .map(|&scope| match def_map[scope].origin {
                hir_def::nameres::ScopeOrigin::Root => {
                    unreachable!("Root scope can not be a child scope")
                }
                hir_def::nameres::ScopeOrigin::Module(id) => Scope::Module(Module { id }),
                hir_def::nameres::ScopeOrigin::Block(id) => Scope::Block(Block { id }),
                hir_def::nameres::ScopeOrigin::Function(id) => Scope::Function(Function { id }),
            })
            .collect()
    }

    /// Iterates over all child modules.
    pub fn declarations(self, db: &CompilationDB) -> Vec<(Name, ScopeDef)> {
        let (scope, def_map) = self.def_map_and_scope(db);
        def_map[scope]
            .declarations
            .iter()
            .filter_map(|(name, &def)| {
                let res = match def {
                    ScopeDefItem::ModuleId(id) => ScopeDef::ModuleInstance(Module { id }),
                    ScopeDefItem::BlockId(id) => ScopeDef::Block(Block { id }),
                    ScopeDefItem::NodeId(id) => ScopeDef::Node(Node { id }),
                    ScopeDefItem::VarId(id) => ScopeDef::Variable(Variable { id }),
                    ScopeDefItem::ParamId(id) => ScopeDef::Parameter(Parameter { id }),
                    ScopeDefItem::AliasParamId(id) => {
                        ScopeDef::AliasParameter(AliasParameter { id })
                    }
                    ScopeDefItem::BranchId(id) => ScopeDef::Branch(Branch { id }),
                    ScopeDefItem::FunctionId(id) => ScopeDef::Function(Function { id }),
                    // implementation details
                    // NOTE: `InstantiationId` (a module-instantiation site)
                    // deliberately has no `hir`-level wrapper yet -- nothing
                    // consumes instantiations through this friendlier API;
                    // the elaboration pass works directly against
                    // `hir_def::ItemTree`/`DefMap`. Add a `ScopeDef`
                    // variant here if IDE-facing tooling needs it later.
                    ScopeDefItem::BuiltIn(_)
                    | ScopeDefItem::NatureId(_)
                    | ScopeDefItem::NatureAccess(_)
                    | ScopeDefItem::DisciplineId(_)
                    | ScopeDefItem::ParamSysFun(_)
                    | ScopeDefItem::FunctionReturn(_)
                    | ScopeDefItem::FunctionArgId(_)
                    | ScopeDefItem::NatureAttrId(_)
                    | ScopeDefItem::InstantiationId(_)
                    | ScopeDefItem::NamedEventId(_)
                    | ScopeDefItem::GenvarId(_) => return None,
                };
                Some((name.to_owned(), res))
            })
            .collect()
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct Node {
    id: NodeId,
}

stdx::impl_debug! {
    match Node{
        Node{ id } => "{id:?}";
    }
}

impl Node {
    #[inline]
    pub fn name(self, db: &CompilationDB) -> SmolStr {
        db.node_data(self.id).name.clone().into()
    }

    #[inline]
    pub fn discipline(self, db: &CompilationDB) -> Discipline {
        let id = db.node_discipline(self.id).unwrap();
        Discipline { id }
    }

    #[inline]
    pub fn is_input(self, db: &CompilationDB) -> bool {
        db.node_data(self.id).is_input
    }

    #[inline]
    pub fn is_output(self, db: &CompilationDB) -> bool {
        db.node_data(self.id).is_output
    }

    #[inline]
    pub fn is_port(self, db: &CompilationDB) -> bool {
        db.node_data(self.id).is_port()
    }

    #[inline]
    pub fn is_gnd(self, db: &CompilationDB) -> bool {
        db.node_data(self.id).is_gnd
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct Variable {
    id: VarId,
}

stdx::impl_debug! {
    match Variable{
        Variable{ id } => "{id:?}";
    }
}

impl Variable {
    pub fn name(self, db: &CompilationDB) -> SmolStr {
        db.var_data(self.id).name.clone().into()
    }

    pub fn ty(self, db: &CompilationDB) -> Type {
        db.var_data(self.id).ty.clone()
    }

    pub fn init(self, db: &CompilationDB) -> Body {
        Body::new(self.id.into(), db)
    }

    pub fn get_attr(&self, db: &CompilationDB, ast: &AstCache, name: &str) -> Option<ast::Attr> {
        ast.resolve_attribute(name, self.id.lookup(db).ast_id(db).erased())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Parameter {
    id: ParamId,
}

/// What an element of an array parameter (`parameter real c[0:3] = '{...};`) knows of its
/// array.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParameterArray {
    /// The name of the array.
    pub name: String,
    /// The position of the element in the array, counted from the left bound of its range.
    pub pos: u32,
    /// The number of elements of the array.
    pub len: u32,
}

impl Parameter {
    /// The name of the parameter: for an element of an array that of the element, `c[2]`.
    pub fn name(self, db: &CompilationDB) -> String {
        db.param_data(self.id).name.to_string()
    }

    /// `Some` for an element of an array parameter. In the module every element is a
    /// parameter of its own; the elements of an array follow each other in the order of
    /// its range, from the left bound to the right one.
    pub fn array(self, db: &CompilationDB) -> Option<ParameterArray> {
        let data = db.param_data(self.id);
        let elem = data.elem.as_ref()?;
        Some(ParameterArray { name: elem.array.to_string(), pos: elem.pos, len: elem.dims.len() })
    }

    /// Whether the parameter cannot be set from outside of its module: a `localparam`
    /// (Verilog-AMS 2023, 3.4.5) or a parameter of a named block (5.3.2). Its value is that
    /// of its expression, always.
    pub fn is_local(self, db: &CompilationDB) -> bool {
        db.param_data(self.id).is_local
    }

    pub fn default(self, db: &CompilationDB) -> ExprId {
        db.param_exprs(self.id).default
    }

    pub fn bounds(self, db: &CompilationDB) -> Arc<[ParamConstraint]> {
        db.param_exprs(self.id).bounds
    }

    pub fn init(self, db: &CompilationDB) -> Body {
        Body::new(self.id.into(), db)
    }

    pub fn ty(self, db: &CompilationDB) -> Type {
        db.param_ty(self.id)
    }

    pub fn get_attr(&self, db: &CompilationDB, ast: &AstCache, name: &str) -> Option<ast::Attr> {
        ast.resolve_attribute(name, self.id.lookup(db).ast_id(db).erased())
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct AliasParameter {
    id: AliasParamId,
}

stdx::impl_debug! {
    match AliasParameter{
        AliasParameter{ id } => "{id:?}";
    }
}

impl AliasParameter {
    pub fn name(self, db: &CompilationDB) -> String {
        db.alias_data(self.id).name.to_string()
    }
    pub fn resolve(self, db: &CompilationDB) -> Option<ResolvedAliasParameter> {
        db.resolve_alias(self.id).and_then(|alias| match alias {
            hir_ty::db::Alias::Cycel => None,
            hir_ty::db::Alias::Param(id) => {
                Some(ResolvedAliasParameter::Parameter(Parameter { id }))
            }
            hir_ty::db::Alias::ParamSysFun(param) => {
                Some(ResolvedAliasParameter::SystemParameter(param))
            }
        })
    }
}

#[derive(Debug, PartialEq, Eq, Clone, Copy, Hash)]
pub enum ResolvedAliasParameter {
    Parameter(Parameter),
    SystemParameter(ParamSysFun),
}

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum BranchKind {
    PortFlow(Node),
    NodeGnd(Node),
    Nodes(Node, Node),
}
impl BranchKind {
    pub fn unwrap_hi_node(self) -> Node {
        match self {
            BranchKind::NodeGnd(hi) | BranchKind::Nodes(hi, _) => hi,
            BranchKind::PortFlow(_) => unreachable!(),
        }
    }

    pub fn lo_node(self) -> Option<Node> {
        match self {
            BranchKind::Nodes(_, lo) => Some(lo),
            _ => None,
        }
    }
}

/// A named event (`event name;`): it is triggered by `-> name;` and waited for by
/// `@(name)`. It has no value.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct NamedEvent {
    id: NamedEventId,
}

stdx::impl_debug! {
    match NamedEvent{
        NamedEvent{ id } => "{id:?}";
    }
}

impl NamedEvent {
    pub fn name(self, db: &CompilationDB) -> Name {
        self.id.lookup(db).name(db)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct Branch {
    id: BranchId,
}

stdx::impl_debug! {
    match Branch{
        Branch{ id } => "{id:?}";
    }
}

impl Branch {
    pub fn name(self, db: &CompilationDB) -> String {
        db.branch_data(self.id).name.to_string()
    }

    pub fn discipline(self, db: &CompilationDB) -> Discipline {
        let id = db.branch_info(self.id).unwrap().discipline;
        Discipline { id }
    }

    pub fn kind(self, db: &CompilationDB) -> BranchKind {
        match db.branch_info(self.id).unwrap().kind {
            hir_ty::lower::BranchKind::PortFlow(node) => BranchKind::PortFlow(Node { id: node }),
            hir_ty::lower::BranchKind::NodeGnd(node) => BranchKind::NodeGnd(Node { id: node }),
            hir_ty::lower::BranchKind::Nodes(hi, lo) => {
                BranchKind::Nodes(Node { id: hi }, Node { id: lo })
            }
        }
    }

    pub fn get_attr(&self, db: &CompilationDB, ast: &AstCache, name: &str) -> Option<ast::Attr> {
        ast.resolve_attribute(name, self.id.lookup(db).ast_id(db).erased())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Discipline {
    id: DisciplineId,
}

impl Discipline {
    pub fn name(self, db: &CompilationDB) -> String {
        db.discipline_data(self.id).name.to_string()
    }

    pub fn potential(&self, db: &CompilationDB) -> Option<Nature> {
        db.discipline_info(self.id).potential.map(|id| Nature { id })
    }

    pub fn flow(&self, db: &CompilationDB) -> Option<Nature> {
        db.discipline_info(self.id).flow.map(|id| Nature { id })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Nature {
    id: NatureId,
}

impl Nature {
    pub fn name(self, db: &CompilationDB) -> String {
        db.nature_data(self.id).name.to_string()
    }

    /// Units (inherited from the base nature)
    pub fn units(self, db: &CompilationDB) -> String {
        db.nature_info(hir_ty::lower::NatureKey::Decl(self.id)).units.clone().unwrap_or_default()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct NatureAttribute {
    id: NatureAttrId,
}

impl NatureAttribute {
    pub fn value(&self, db: &CompilationDB) -> Body {
        Body::new(self.id.into(), db)
    }
}

impl NatureAttribute {
    pub fn name(self, db: &CompilationDB) -> String {
        let loc = self.id.lookup(db);
        db.nature_data(loc.nature).attrs[loc.id].name.to_string()
    }
}

#[non_exhaustive]
#[derive(Debug)]
pub enum ScopeDef {
    Block(Block),
    ModuleInstance(Module),
    Node(Node),
    Variable(Variable),
    Parameter(Parameter),
    AliasParameter(AliasParameter),
    Branch(Branch),
    Function(Function),
}
