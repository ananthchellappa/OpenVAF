use std::sync::Arc;

use ahash::AHashMap as HashMap;
use arena::{Arena, ArenaMap};
pub use ast::ConstraintKind;
use basedb::lints::{Lint, LintSrc};
use basedb::{AttrDiagnostic, LintAttrs};
use genvar::Genvars;
pub use genvar::{GenvarDiagnostic, GenvarDiagnosticWrapped, MAX_PASSES};
use jump::Jumps;
pub use jump::{JumpDiagnostic, JumpDiagnosticWrapped};
use lower::LowerCtx;
use stdx::Ieee64;
use syntax::{ast, AstNode, AstPtr};

use crate::db::HirDefDB;
use crate::item_tree::{DisciplineAttr, ItemTreeId, ItemTreeNode, NatureAttr};
use crate::nameres::{DefMapSource, LocalScopeId};
use crate::pattern;
use crate::{
    DefWithBodyId, DisciplineAttrLoc, DisciplineLoc, Expr, ExprId, FunctionLoc, Literal, Lookup,
    ModuleLoc, NatureAttrLoc, NatureLoc, ParamId, ParamLoc, ScopeId, Stmt, StmtId, Type, VarLoc,
};

mod genvar;
mod jump;
mod lower;
mod pretty;

/// The body of an item
#[derive(Debug, Eq, PartialEq, Default)]
pub struct Body {
    pub exprs: Arena<Expr>,
    pub stmt_scopes: ArenaMap<Stmt, ScopeId>,
    pub stmts: Arena<Stmt>,
    pub entry_stmts: Box<[StmtId]>,
}

#[derive(Default, Debug, Eq, PartialEq)]
pub struct BodySourceMap {
    pub expr_map: HashMap<AstPtr<ast::Expr>, ExprId>,
    pub expr_map_back: ArenaMap<Expr, Option<AstPtr<ast::Expr>>>,
    pub stmt_map: HashMap<AstPtr<ast::Stmt>, StmtId>,
    pub stmt_map_back: ArenaMap<Stmt, Option<AstPtr<ast::Stmt>>>,
    lint_map: ArenaMap<Stmt, LintAttrs>,

    /// Diagnostics accumulated during body lowering. These contain `AstPtr`s and so are stored in
    /// the source map (since they're just as volatile).
    pub diagnostics: Vec<AttrDiagnostic>,

    /// What is wrong with the genvars and the analog for-loops of the body
    pub genvar_diagnostics: Vec<GenvarDiagnostic>,
    /// The jump statements of the body that stand where they cannot be one
    pub jump_diagnostics: Vec<JumpDiagnostic>,
    /// An analog for-loop has left more than one pass in the body: a piece of syntax
    /// stands for several statements, and what is wrong with it is found once per pass.
    pub unrolled: bool,
}

impl BodySourceMap {
    pub fn lint_src(&self, stmt: StmtId, lint: Lint) -> LintSrc {
        self.lint_map[stmt].lint_src(lint)
    }
}

impl Body {
    pub fn body_with_sourcemap_query(
        db: &dyn HirDefDB,
        id: DefWithBodyId,
    ) -> (Arc<Body>, Arc<BodySourceMap>) {
        let mut body = Body::default();
        let mut source_map = BodySourceMap::default();

        let root_file = id.file(db);
        let tree = db.item_tree(root_file);
        let ast_id_map = db.ast_id_map(root_file);
        let ast = db.parse(root_file).tree();
        let registry = db.lint_registry();

        match id {
            DefWithBodyId::ParamId(param) => {
                let (body, sm, _) = db.param_body_with_sourcemap(param);
                return (body, sm);
            }
            DefWithBodyId::ModuleId { initial, module } => {
                let ModuleLoc { scope, id: item_tree } = module.lookup(db);

                let ast_id = tree[item_tree].ast_id();
                let ast = ast_id_map.get(ast_id).to_node(ast.syntax());
                let curr_scope = (scope, ast_id.into());

                let mut ctx = LowerCtx {
                    db,
                    source_map: &mut source_map,
                    body: &mut body,
                    ast_id_map: &ast_id_map,
                    curr_scope,
                    registry: &registry,
                    genvars: Genvars::new(&tree),
                    jumps: Jumps::default(),
                };
                // an analog for-loop that is the statement of an analog block leaves its
                // passes here
                let mut entry_stmts = Vec::new();
                if initial {
                    for stmt in ast.analog_initial_behaviour() {
                        ctx.collect_stmts(stmt, &mut entry_stmts)
                    }
                } else {
                    for stmt in ast.analog_behaviour() {
                        ctx.collect_stmts(stmt, &mut entry_stmts)
                    }
                }
                body.entry_stmts = entry_stmts.into_boxed_slice();
            }

            DefWithBodyId::FunctionId(id) => {
                let FunctionLoc { id: item_tree, .. } = id.lookup(db);

                let scope = ScopeId {
                    root_file,
                    local_scope: LocalScopeId::from(0u32),
                    src: DefMapSource::Function(id),
                };
                debug_assert_eq!(scope.local_scope, db.function_def_map(id).entry());

                let ast_id = tree[item_tree].ast_id();
                let ast = ast_id_map.get(ast_id).to_node(ast.syntax());
                let curr_scope = (scope, ast_id.into());

                let mut ctx = LowerCtx {
                    db,
                    source_map: &mut source_map,
                    body: &mut body,
                    ast_id_map: &ast_id_map,
                    curr_scope,
                    registry: &registry,
                    genvars: Genvars::new(&tree),
                    jumps: Jumps::function(tree[item_tree].name.clone()),
                };
                body.entry_stmts = ast.body().map(|stmt| ctx.collect_stmt(stmt)).collect();
            }
            DefWithBodyId::VarId(var) => {
                let VarLoc { scope, id: item_tree } = var.lookup(db);

                let ast_id = tree[item_tree].ast_id();
                let ast = ast_id_map.get(ast_id).to_node(ast.syntax());

                let curr_scope = (scope, ast_id.into());
                let mut ctx = LowerCtx {
                    db,
                    source_map: &mut source_map,
                    body: &mut body,
                    ast_id_map: &ast_id_map,
                    curr_scope,
                    registry: &registry,
                    genvars: Genvars::new(&tree),
                    jumps: Jumps::default(),
                };

                // the initial value of an element of an array is its value in the
                // assignment pattern of the declaration (`real x[0:1] = '{1.0, 2.0};`); a
                // pattern of another length and anything else were reported with the
                // declaration
                let default = match (ast.default(), &tree[item_tree].elem) {
                    (Some(ast::Expr::ArrayExpr(pattern)), Some(elem)) => {
                        Some(pattern::value_at(&pattern, &elem.dims.shape(), elem.pos as usize))
                    }
                    (Some(_), Some(_)) => Some(None),
                    (Some(default), None) => Some(Some(default)),
                    (None, _) => None,
                };
                let expr = if let Some(expr) = default {
                    ctx.collect_opt_expr(expr)
                } else {
                    let default_val = match db.var_data(var).ty {
                        Type::Real => Literal::Float(Ieee64::with_float(0.0)),
                        Type::Integer => Literal::Int(0),
                        // the empty string (Verilog-AMS 2023, 3.3)
                        Type::String => Literal::String("".into()),
                        _ => unreachable!("invalid var type (TODO arrays)"),
                    };
                    ctx.alloc_expr_desugared(Expr::Literal(default_val))
                };
                let stmt = ctx.alloc_stmt_desugared(Stmt::Expr(expr));
                body.entry_stmts = vec![stmt].into_boxed_slice();
            }
            DefWithBodyId::NatureAttrId(attr) => {
                let NatureAttrLoc { nature, id } = attr.lookup(db);
                let NatureLoc { root_file, id: discipline_id } = nature.lookup(db);

                let nature = &tree[discipline_id];
                let idx = usize::from(nature.attrs.start()) + usize::from(id);
                let attr = &tree[ItemTreeId::<NatureAttr>::from(idx)];

                let ast = ast_id_map.get(attr.ast_id).to_node(ast.syntax());
                let curr_scope = (ScopeId::root(root_file), attr.ast_id.into());

                let mut ctx = LowerCtx {
                    db,
                    source_map: &mut source_map,
                    body: &mut body,
                    ast_id_map: &ast_id_map,
                    curr_scope,
                    registry: &registry,
                    genvars: Genvars::new(&tree),
                    jumps: Jumps::default(),
                };
                let expr = ctx.collect_opt_expr(ast.val());
                let stmt = ctx.alloc_stmt_desugared(Stmt::Expr(expr));
                body.entry_stmts = vec![stmt].into_boxed_slice();
            }
            DefWithBodyId::DisciplineAttrId(attr) => {
                let DisciplineAttrLoc { discipline, id } = attr.lookup(db);
                let DisciplineLoc { root_file, id: discipline_id } = discipline.lookup(db);

                let discipline = &tree[discipline_id];
                let idx = usize::from(discipline.extra_attrs.start()) + usize::from(id);
                let attr = &tree[ItemTreeId::<DisciplineAttr>::from(idx)];
                let ast = ast_id_map.get(attr.ast_id).to_node(ast.syntax());
                let curr_scope = (ScopeId::root(root_file), attr.ast_id.into());

                let mut ctx = LowerCtx {
                    db,
                    source_map: &mut source_map,
                    body: &mut body,
                    ast_id_map: &ast_id_map,
                    curr_scope,
                    registry: &registry,
                    genvars: Genvars::new(&tree),
                    jumps: Jumps::default(),
                };
                let expr = ctx.collect_opt_expr(ast.val());
                let stmt = ctx.alloc_stmt_desugared(Stmt::Expr(expr));
                body.entry_stmts = vec![stmt].into_boxed_slice();
            }
        }

        (Arc::new(body), Arc::new(source_map))
    }

    pub fn param_body_with_sourcemap_query(
        db: &dyn HirDefDB,
        id: ParamId,
    ) -> (Arc<Body>, Arc<BodySourceMap>, ParamExprs) {
        let mut body = Body::default();
        let mut source_map = BodySourceMap::default();
        let root_file = id.lookup(db).scope.root_file;

        let tree = db.item_tree(root_file);
        let ast_id_map = db.ast_id_map(root_file);
        let ast = db.parse(root_file).tree();

        let ParamLoc { id: item_tree, scope } = id.lookup(db);
        let ast_id = tree[item_tree].ast_id();
        let ast = ast_id_map.get(ast_id).to_node(ast.syntax());

        let registry = db.lint_registry();
        let mut ctx = LowerCtx {
            db,
            source_map: &mut source_map,
            body: &mut body,
            ast_id_map: &ast_id_map,
            curr_scope: (scope, ast_id.into()),
            registry: &registry,
            genvars: Genvars::new(&tree),
            jumps: Jumps::default(),
        };

        // the default of an element of an array is its value in the assignment pattern of
        // the declaration (`parameter real c[0:1] = '{1.0, 2.0};`); a pattern of another
        // length and anything else were reported with the declaration
        let default = match (ast.default(), &tree[item_tree].elem) {
            (Some(ast::Expr::ArrayExpr(pattern)), Some(elem)) => {
                pattern::value_at(&pattern, &elem.dims.shape(), elem.pos as usize)
            }
            (Some(_), Some(_)) => None,
            (default, None) => default,
            (None, Some(_)) => None,
        };
        let default = ctx.collect_opt_expr(default);
        let mut entry_stmts = vec![ctx.alloc_stmt_desugared(Stmt::Expr(default))];

        // A list of values, `from '{"a", "b"}`, is one constraint for every value of it.
        let mut bounds = Vec::new();
        for constraint in ast.constraints() {
            let Some(kind) = constraint.kind() else { continue };
            for val in constraint.vals() {
                let val = match val {
                    ast::ConstraintValue::Val(val) => {
                        let val = ctx.collect_expr(val);
                        let stmt = ctx.alloc_stmt_desugared(Stmt::Expr(val));
                        entry_stmts.push(stmt);
                        ConstraintValue::Value(val)
                    }
                    ast::ConstraintValue::Range(range) => {
                        let start = ctx.collect_opt_expr(range.start());
                        let stmt = ctx.alloc_stmt_desugared(Stmt::Expr(start));
                        entry_stmts.push(stmt);

                        let end = ctx.collect_opt_expr(range.end());
                        let stmt = ctx.alloc_stmt_desugared(Stmt::Expr(end));
                        entry_stmts.push(stmt);

                        ConstraintValue::Range(Range {
                            start,
                            start_inclusive: range.start_inclusive(),
                            end,
                            end_inclusive: range.end_inclusive(),
                        })
                    }
                };
                bounds.push(ParamConstraint { kind, val });
            }
        }
        let bounds: Arc<[ParamConstraint]> = bounds.into();

        body.entry_stmts = entry_stmts.into_boxed_slice();

        (Arc::new(body), Arc::new(source_map), ParamExprs { default, bounds })
    }
}

#[derive(Debug, Eq, PartialEq, Clone)]
pub struct ParamExprs {
    pub default: ExprId,
    pub bounds: Arc<[ParamConstraint]>,
}

#[derive(Debug, Eq, PartialEq, Clone, Copy)]
pub struct Range {
    pub start: ExprId,
    pub start_inclusive: bool,
    pub end: ExprId,
    pub end_inclusive: bool,
}

#[derive(Debug, Eq, PartialEq, Clone, Copy)]
pub enum ConstraintValue {
    Value(ExprId),
    Range(Range),
}

#[derive(Debug, Eq, PartialEq, Clone, Copy)]
pub struct ParamConstraint {
    pub kind: ConstraintKind,
    pub val: ConstraintValue,
}
