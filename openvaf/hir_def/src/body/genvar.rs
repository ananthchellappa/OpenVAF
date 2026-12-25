//! Analog for-loops with a genvar (Verilog-AMS 2023, 3.5, 5.9.3, 6.6.1).
//!
//! A `for` whose initialization assigns a genvar is unrolled here, where syntax becomes the
//! body: its statement is lowered once per pass, with the genvar standing for its value. In
//! a pass every genvar expression is replaced by its value, and an `if` whose condition is
//! a genvar expression is replaced by the branch it selects. Nothing of the loop is left:
//! the body is the one with the passes written out by hand, and no later stage knows that
//! genvars exist.
//!
//! The values of the genvar are calculated from the head of the loop before a pass is
//! lowered. So a loop that does not end, or that makes more passes than
//! [`MAX_PASSES`], costs nothing but an error.

use ahash::{AHashMap as HashMap, AHashSet as HashSet};
use basedb::diagnostics::{Diagnostic, Label, LabelStyle, Report};
use basedb::{BaseDB, FileId};
use syntax::ast::{self, AssignOp, UnaryOp};
use syntax::name::Name;
use syntax::sourcemap::SourceMap;
use syntax::{AstNode, AstPtr, Parse, SourceFile, SyntaxKind, SyntaxNodePtr, TextRange};

use super::jump::JumpScope;
use super::lower::LowerCtx;
use crate::genvar_expr::{self, NoValue};
use crate::item_tree::ItemTree;
use crate::nameres::{ResolvedPath, ScopeDefItem};
use crate::pattern;
use crate::{Expr, ExprId, GenvarId, Literal, Path, StmtId};

/// The most passes that one loop makes. The passes of a loop that stands in another loop
/// are counted over all passes of the outer loop.
pub const MAX_PASSES: usize = 10_000;

/// What the lowering of a body knows about genvars
pub(super) struct Genvars {
    /// The names of the genvars of the file. Only these names are looked up in the scope
    /// for the sake of genvars: without a genvar a body is lowered as it always was.
    names: Vec<Name>,
    /// The loops around what is lowered, the outermost first: the genvar of the loop and
    /// its value in this pass.
    active: Vec<(GenvarId, i32)>,
    /// The passes that a loop has made so far
    passes: HashMap<AstPtr<ast::Stmt>, usize>,
    /// A loop has reached [`MAX_PASSES`]: the loops around it make no further pass
    over_limit: bool,
    /// What [`LowerCtx::collect_genvar_expr`] does with an expression. The passes of a loop
    /// lower the same syntax again and again: it is looked at once.
    classes: HashMap<AstPtr<ast::Expr>, ExprClass>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ExprClass {
    /// A genvar expression in a pass of a loop: it is replaced by its value. The flag says
    /// whether it names a genvar.
    Value(bool),
    /// The name of a genvar that has no value here: it is an error
    NoValue,
    /// Anything else is lowered as it is written
    Other,
}

impl Genvars {
    pub(super) fn new(tree: &ItemTree) -> Genvars {
        Genvars {
            names: tree.data.genvars.iter().map(|genvar| genvar.name.clone()).collect(),
            active: Vec::new(),
            passes: HashMap::new(),
            over_limit: false,
            classes: HashMap::new(),
        }
    }

    /// The value of `genvar` in the pass that is lowered
    fn value(&self, genvar: GenvarId) -> Option<i32> {
        self.active.iter().rev().find(|(active, _)| *active == genvar).map(|(_, val)| *val)
    }
}

/// The head `for (name = init; ...; ...)` of an analog for-loop
pub(super) struct LoopHead {
    genvar: GenvarId,
    name: Name,
    /// `name` in the initialization
    dst: ast::PathExpr,
    init: Option<ast::Expr>,
}

fn ptr(node: &impl AstNode) -> SyntaxNodePtr {
    SyntaxNodePtr::new(node.syntax())
}

impl LowerCtx<'_> {
    /// The genvar that `path` names in the scope of what is lowered
    fn resolve_genvar(&self, path: &ast::PathExpr) -> Option<(GenvarId, Name)> {
        if self.genvars.names.is_empty() {
            return None;
        }
        let path = Path::resolve(path.path()?)?;
        let name = path.segments.last()?;
        if !self.genvars.names.contains(name) {
            return None;
        }
        match self.curr_scope.0.resolve_path(self.db, &path) {
            Ok(ResolvedPath::ScopeDefItem(ScopeDefItem::GenvarId(genvar))) => {
                Some((genvar, name.clone()))
            }
            _ => None,
        }
    }

    /// Why the name `path`, which is no genvar, has no value in a genvar expression
    fn no_genvar(&self, path: &ast::PathExpr) -> NoValue {
        let Some(resolved) = path.path().and_then(Path::resolve) else { return NoValue::Missing };
        let kind = match self.curr_scope.0.resolve_path(self.db, &resolved) {
            Ok(ResolvedPath::ScopeDefItem(item)) => Some(item.item_kind()),
            Ok(_) => Some("nature attribute"),
            Err(_) => None,
        };
        NoValue::Name { name: path.syntax().text().to_string(), kind }
    }

    /// A problem is reported once, whatever the number of passes that have it.
    fn report_genvar(&mut self, diagnostic: GenvarDiagnostic) {
        let diagnostics = &mut self.source_map.genvar_diagnostics;
        if !diagnostics.iter().any(|old| old.is_same_problem(&diagnostic)) {
            diagnostics.push(diagnostic)
        }
    }

    /// The first part and the step of the loop at run time `stmt` are assignments: "for (
    /// analog_variable_assignment ; analog_expression ;  analog_variable_assignment )"
    /// (Verilog-AMS 2023, A.6.8). An expression there is reported, and so is a contribution
    /// or an indirect branch assignment, which assign to no variable. A part that the
    /// parser reports (one that is missing too) has that error alone, and the head of a
    /// loop on a genvar has its own errors.
    pub(super) fn check_for_head(&mut self, stmt: &ast::ForStmt) {
        for (step, part) in [(false, stmt.init()), (true, stmt.incr())] {
            let no_assignment = match &part {
                Some(ast::Stmt::ExprStmt(part)) => part.expr().map(|expr| ptr(&expr)),
                Some(ast::Stmt::AssignStmt(part)) => {
                    part.assign().filter(|it| it.op() != Some(AssignOp::Assign)).map(|it| ptr(&it))
                }
                _ => None,
            };
            let reported = part.map_or(false, |part| {
                part.syntax().descendants().any(|it| it.kind() == SyntaxKind::ERROR)
            });
            if let (Some(expr), false) = (no_assignment, reported) {
                self.report_genvar(GenvarDiagnostic::NoAssignment { step, expr })
            }
        }
    }

    /// The head of the analog for-loop that `stmt` is: a `for` whose initialization assigns
    /// a genvar. Any other `for` is a loop at run time.
    pub(super) fn genvar_loop(&self, stmt: &ast::ForStmt) -> Option<LoopHead> {
        if self.genvars.names.is_empty() {
            return None;
        }
        let init = match stmt.init()? {
            ast::Stmt::AssignStmt(init) => init.assign()?,
            _ => return None,
        };
        if init.op() != Some(AssignOp::Assign) {
            return None;
        }
        let ast::Expr::PathExpr(dst) = init.lval()? else { return None };
        let (genvar, name) = self.resolve_genvar(&dst)?;
        Some(LoopHead { genvar, name, dst, init: init.rval() })
    }

    /// Lowers the passes of the analog for-loop `stmt` into `dst`: its statement once for
    /// every value that its genvar takes. A loop that makes no pass leaves nothing.
    pub(super) fn unroll(&mut self, stmt: &ast::ForStmt, head: LoopHead, dst: &mut Vec<StmtId>) {
        match self.loop_values(stmt, &head) {
            Ok(values) => {
                // without a statement a syntax error was reported
                let body = stmt.for_body();
                if values.len() > 1 {
                    self.source_map.unrolled = true;
                }
                for value in values {
                    let Some(body) = body.clone() else { break };
                    self.genvars.active.push((head.genvar, value));
                    // "The continue and break statements cannot be used inside an analog
                    // for loop." (Verilog-AMS 2023, 5.11)
                    self.jumps.scopes.push(JumpScope::AnalogFor);
                    self.collect_stmts(body, dst);
                    self.jumps.scopes.pop();
                    self.genvars.active.pop();
                    // one error, and no work on passes that are not compiled anyway
                    if self.genvars.over_limit {
                        break;
                    }
                }
            }
            Err(Some(diagnostic)) => {
                self.genvars.over_limit |=
                    matches!(diagnostic, GenvarDiagnostic::TooManyPasses { .. });
                self.report_genvar(diagnostic)
            }
            // a syntax error was reported
            Err(None) => (),
        }
        // outside all loops again: the limit has ended those around the loop that reached it
        if self.genvars.active.is_empty() {
            self.genvars.over_limit = false;
        }
    }

    /// The values that the genvar of the loop `stmt` takes, one per pass. They are
    /// calculated from the head alone, before a pass is lowered. `Err(None)` is a head
    /// with a piece missing, which the parser has reported.
    fn loop_values(
        &mut self,
        stmt: &ast::ForStmt,
        head: &LoopHead,
    ) -> Result<Vec<i32>, Option<GenvarDiagnostic>> {
        let name = head.name.clone();
        if self.genvars.value(head.genvar).is_some() {
            return Err(Some(GenvarDiagnostic::Nested { name, inner: ptr(&head.dst) }));
        }
        // "The loop index variable shall be declared in a genvar declaration prior to its
        // use" (6.6.1)
        let parse = self.db.parse(self.curr_scope.0.root_file);
        let declared = ScopeDefItem::from(head.genvar).text_range(self.db, self.ast_id_map, &parse);
        if declared.map_or(false, |declared| stmt.syntax().text_range().start() < declared.start())
        {
            return Err(Some(GenvarDiagnostic::UsedBeforeDeclaration {
                name,
                expr: ptr(&head.dst),
            }));
        }

        // "Both the initialization and iteration assignments in the loop generate scheme
        // shall assign to the same genvar." (6.6.1)
        let step = stmt.incr().ok_or(None)?;
        let assign = match &step {
            ast::Stmt::AssignStmt(step) => {
                step.assign().filter(|assign| assign.op() == Some(AssignOp::Assign))
            }
            _ => None,
        };
        let step = match assign.as_ref().and_then(|assign| assign.lval()) {
            Some(ast::Expr::PathExpr(dst)) => match self.resolve_genvar(&dst) {
                Some((genvar, _)) if genvar == head.genvar => {
                    assign.and_then(|assign| assign.rval()).ok_or(None)?
                }
                Some((_, step)) => {
                    return Err(Some(GenvarDiagnostic::StepsOtherGenvar {
                        name,
                        step,
                        dst: ptr(&dst),
                    }))
                }
                None => return Err(Some(GenvarDiagnostic::NoStep { name, step: ptr(&step) })),
            },
            _ => return Err(Some(GenvarDiagnostic::NoStep { name, step: ptr(&step) })),
        };
        let init = head.init.clone().ok_or(None)?;
        let cond = stmt.condition().ok_or(None)?;

        // all of the head is made of genvar expressions, whatever the passes
        self.head_value(&init, head, None, false)?;
        self.head_value(&cond, head, Some(0), false)?;
        self.head_value(&step, head, Some(0), false)?;

        let this_loop = AstPtr::new(&ast::Stmt::ForStmt(stmt.clone()));
        let passes_before = self.genvars.passes.get(&this_loop).copied().unwrap_or(0);
        let mut values = Vec::new();
        let mut seen = HashSet::new();
        let mut value = self.head_value(&init, head, None, true)?;
        while self.head_value(&cond, head, Some(value), true)? != 0 {
            // "It shall be an error if a genvar value is repeated during the evaluation of
            // the loop generate scheme." (6.6.1) The step depends on nothing but the
            // genvars, so the loop would never end.
            if !seen.insert(value) {
                return Err(Some(GenvarDiagnostic::ValueRepeated {
                    name,
                    value,
                    step: ptr(&step),
                }));
            }
            if passes_before + values.len() == MAX_PASSES {
                return Err(Some(GenvarDiagnostic::TooManyPasses { name, cond: ptr(&cond) }));
            }
            values.push(value);
            value = self.head_value(&step, head, Some(value), true)?;
        }
        self.genvars.passes.insert(this_loop, passes_before + values.len());
        Ok(values)
    }

    /// The value of the expression `expr` in the head of the loop `head`. `own` is the
    /// value of the genvar of the loop: it has none in the initialization ("The
    /// initialization assignment shall not reference the loop index variable on the
    /// right-hand side.", 6.6.1). Without `calc` the expression is only checked.
    fn head_value(
        &self,
        expr: &ast::Expr,
        head: &LoopHead,
        own: Option<i32>,
        calc: bool,
    ) -> Result<i32, Option<GenvarDiagnostic>> {
        let mut no_value = None;
        let mut genvar = |path: &ast::PathExpr| match self.resolve_genvar(path) {
            Some((genvar, name)) if genvar == head.genvar => own.ok_or_else(|| {
                no_value = Some(GenvarDiagnostic::InitReadsGenvar { name, expr: ptr(path) });
                NoValue::Reported
            }),
            Some((genvar, name)) => self.genvars.value(genvar).ok_or_else(|| {
                no_value = Some(GenvarDiagnostic::ReadOutsideLoop { name, expr: ptr(path) });
                NoValue::Reported
            }),
            None => Err(self.no_genvar(path)),
        };
        let res = if calc {
            genvar_expr::eval(expr, &mut genvar).map(|(value, _)| value)
        } else {
            genvar_expr::check(expr, &mut genvar).map(|_| 0)
        };
        res.map_err(|(at, why)| match why {
            NoValue::Reported => no_value,
            NoValue::Missing => None,
            why if why.is_arithmetic() => {
                Some(GenvarDiagnostic::Arithmetic { why, names_genvar: true, expr: ptr(&at) })
            }
            why => Some(GenvarDiagnostic::Head { name: head.name.clone(), why, expr: ptr(&at) }),
        })
    }

    /// The branch that an `if` on a genvar selects: in a pass of a loop an `if` whose
    /// condition is a genvar expression is decided here, and the branch that is not taken
    /// is not lowered. `Some(None)` is a branch that is not written, `None` an `if` that
    /// stays one: it is decided at run time.
    pub(super) fn genvar_branch(&mut self, stmt: &ast::IfStmt) -> Option<Option<ast::Stmt>> {
        if self.genvars.active.is_empty() {
            return None;
        }
        let cond = stmt.condition()?;
        let ExprClass::Value(names_genvar) = self.genvar_expr_class(&cond) else { return None };
        // a condition without a value (a division by zero) is reported and selects nothing
        let branch = match self.genvar_expr_value(&cond, names_genvar)? {
            0 => stmt.else_branch(),
            _ => stmt.then_branch(),
        };
        Some(branch)
    }

    /// In a pass of a loop a genvar is an integer constant: a genvar expression is lowered
    /// to its value. A genvar that is read outside a loop on it is an error. `None` is any
    /// other expression, which is lowered as it is written.
    pub(super) fn collect_genvar_expr(&mut self, expr: &ast::Expr) -> Option<ExprId> {
        // a literal is its value
        if self.genvars.names.is_empty() || matches!(expr, ast::Expr::Literal(_)) {
            return None;
        }
        match self.genvar_expr_class(expr) {
            ExprClass::Value(names_genvar) => {
                let expr = match self.genvar_expr_value(expr, names_genvar) {
                    Some(val) => self.alloc_value(val, expr),
                    None => self.missing_expr(),
                };
                Some(expr)
            }
            ExprClass::NoValue => Some(self.missing_expr()),
            ExprClass::Other => None,
        }
    }

    /// The value `val` of the genvar expression `expr` as it is written by hand: an integer
    /// literal, with a minus in front if it is negative.
    fn alloc_value(&mut self, val: i32, expr: &ast::Expr) -> ExprId {
        let ptr = AstPtr::new(expr);
        match val.checked_neg() {
            Some(abs) if val < 0 => {
                let abs = self.alloc_expr(Expr::Literal(Literal::Int(abs)), ptr.clone());
                self.alloc_expr(Expr::UnaryOp { expr: abs, op: UnaryOp::Neg }, ptr)
            }
            // the smallest integer has no such literal
            _ => self.alloc_expr(Expr::Literal(Literal::Int(val)), ptr),
        }
    }

    fn genvar_expr_class(&mut self, expr: &ast::Expr) -> ExprClass {
        let key = AstPtr::new(expr);
        if let Some(class) = self.genvars.classes.get(&key) {
            return *class;
        }
        let mut outside = None;
        let res = genvar_expr::check(expr, &mut |path| match self.resolve_genvar(path) {
            Some((genvar, name)) => self.genvars.value(genvar).ok_or_else(|| {
                outside = Some(GenvarDiagnostic::ReadOutsideLoop { name, expr: ptr(path) });
                NoValue::Reported
            }),
            None => Err(NoValue::Other),
        });
        if let Some(outside) = outside {
            self.report_genvar(outside)
        }
        let class = match res {
            // outside a loop an expression that names no genvar is left as it is written
            Ok(names_genvar) if !self.genvars.active.is_empty() => ExprClass::Value(names_genvar),
            Err((_, NoValue::Reported)) if matches!(expr, ast::Expr::PathExpr(_)) => {
                ExprClass::NoValue
            }
            _ => ExprClass::Other,
        };
        self.genvars.classes.insert(key, class);
        class
    }

    /// The value of `expr`, which is known to be a genvar expression. An overflow and a
    /// division by zero are reported (`None`).
    fn genvar_expr_value(&mut self, expr: &ast::Expr, names_genvar: bool) -> Option<i32> {
        let res = genvar_expr::eval(expr, &mut |path| {
            let genvar =
                self.resolve_genvar(path).and_then(|(genvar, _)| self.genvars.value(genvar));
            genvar.ok_or(NoValue::Other)
        });
        match res {
            Ok((val, _)) => Some(val),
            Err((at, why)) => {
                if why.is_arithmetic() {
                    let expr = ptr(&at);
                    self.report_genvar(GenvarDiagnostic::Arithmetic { why, names_genvar, expr })
                }
                None
            }
        }
    }

    /// Lowers the index of a bit of a bus. "The index must be a constant expression, though
    /// it may include genvar variables" (5.5.2): an index that is a genvar expression,
    /// with or without a genvar, is lowered to its value. `None` is an index without a
    /// value (a division by zero), which was reported. Any other index is lowered as it is
    /// written and reported by the type inference.
    pub(super) fn collect_bus_index(&mut self, index: ast::Expr) -> Option<ExprId> {
        // A literal and a negated literal are read by the type inference. The minus of the
        // smallest integer, which has a literal with a base (`-'sh80000000`), has no value in
        // 32 bits: it is no such literal and goes the way of every other constant
        // expression, where it is the error that `-(-2147483647 - 1)` is.
        let is_literal = match &index {
            ast::Expr::Literal(_) => true,
            ast::Expr::PrefixExpr(prefix) => {
                prefix.op_kind() == Some(UnaryOp::Neg)
                    && matches!(prefix.expr(), Some(ast::Expr::Literal(_)))
                    && !matches!(genvar_expr::eval_const(&index), Err((_, NoValue::Overflow(_))))
            }
            _ => false,
        };
        if is_literal {
            return Some(self.collect_expr(index));
        }
        let names_genvar =
            genvar_expr::check(&index, &mut |path| match self.resolve_genvar(path) {
                Some((genvar, _)) => self.genvars.value(genvar).ok_or(NoValue::Reported),
                None => Err(NoValue::Other),
            });
        match names_genvar {
            Ok(names_genvar) => {
                let val = self.genvar_expr_value(&index, names_genvar)?;
                Some(self.alloc_value(val, &index))
            }
            // a genvar that has no value here: lowering the index reports it
            Err((_, NoValue::Reported)) => {
                self.collect_expr(index);
                None
            }
            Err(_) => Some(self.collect_expr(index)),
        }
    }

    /// The count of a replication in an assignment pattern (`'{count{a, b}}`, Verilog-AMS
    /// 2023, Syntax 4-2: "'{ constant_expression { expression { , expression } } }"): a
    /// positive integer that is known when the module is compiled, so a genvar expression,
    /// with or without a genvar. `None` is anything else, which is reported.
    pub(super) fn replication_count(&mut self, count: &ast::Expr) -> Option<u32> {
        let res = genvar_expr::eval(count, &mut |path| {
            let genvar =
                self.resolve_genvar(path).and_then(|(genvar, _)| self.genvars.value(genvar));
            genvar.ok_or(NoValue::Other)
        });
        let repeat = res.ok().and_then(|(val, _)| pattern::positive(val));
        if repeat.is_none() {
            self.report_genvar(GenvarDiagnostic::ReplicationCount { expr: ptr(count) })
        }
        repeat
    }

    /// "The genvar variable i can only be assigned within the for-loop control." (3.5)
    /// Reports the assignment `assign` if its destination is a genvar: it is not the
    /// initialization or the step of a loop on that genvar, which are never lowered.
    pub(super) fn assigns_genvar(&mut self, assign: &ast::Assign) -> bool {
        let Some(ast::Expr::PathExpr(dst)) = assign.lval() else { return false };
        let Some((_, name)) = self.resolve_genvar(&dst) else { return false };
        self.report_genvar(GenvarDiagnostic::Assigned { name, dst: ptr(&dst) });
        true
    }
}

/// What is wrong with a genvar or with an analog for-loop. Each names a piece of syntax.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GenvarDiagnostic {
    /// An assignment to a genvar that is not the initialization or the step of a loop on it
    Assigned { name: Name, dst: SyntaxNodePtr },
    /// A genvar that is read where no loop on it is around
    ReadOutsideLoop { name: Name, expr: SyntaxNodePtr },
    /// A loop on a genvar that is declared further down
    UsedBeforeDeclaration { name: Name, expr: SyntaxNodePtr },
    /// `for (name = ...; ...; step = ...)`
    StepsOtherGenvar { name: Name, step: Name, dst: SyntaxNodePtr },
    /// The step of the loop is no assignment to its genvar
    NoStep { name: Name, step: SyntaxNodePtr },
    /// The first part or the step (`step`) of a loop at run time is an expression, a
    /// contribution or an indirect branch assignment. It is no genvar matter: it is found
    /// where such a loop is told from a loop on a genvar.
    NoAssignment { step: bool, expr: SyntaxNodePtr },
    /// The initialization of the loop reads the genvar that it assigns
    InitReadsGenvar { name: Name, expr: SyntaxNodePtr },
    /// A loop on a genvar in a loop on the same genvar
    Nested { name: Name, inner: SyntaxNodePtr },
    /// The genvar has a value a second time: the loop would never end
    ValueRepeated { name: Name, value: i32, step: SyntaxNodePtr },
    /// More than [`MAX_PASSES`] passes
    TooManyPasses { name: Name, cond: SyntaxNodePtr },
    /// A piece of the head of a loop that is no genvar expression
    Head { name: Name, why: NoValue, expr: SyntaxNodePtr },
    /// A genvar expression whose calculation fails: an overflow, a division by zero.
    /// Without `names_genvar` it is the index of a bus that names no genvar.
    Arithmetic { why: NoValue, names_genvar: bool, expr: SyntaxNodePtr },
    /// The count of a replication in an assignment pattern (`'{count{...}}`) that is no
    /// positive integer known when the module is compiled. It is no genvar matter, but
    /// like one it is about a piece of syntax that has to have a value here.
    ReplicationCount { expr: SyntaxNodePtr },
}

impl GenvarDiagnostic {
    /// The piece of syntax that the diagnostic is about
    fn src(&self) -> SyntaxNodePtr {
        match self {
            GenvarDiagnostic::Assigned { dst: src, .. }
            | GenvarDiagnostic::ReadOutsideLoop { expr: src, .. }
            | GenvarDiagnostic::UsedBeforeDeclaration { expr: src, .. }
            | GenvarDiagnostic::StepsOtherGenvar { dst: src, .. }
            | GenvarDiagnostic::NoStep { step: src, .. }
            | GenvarDiagnostic::NoAssignment { expr: src, .. }
            | GenvarDiagnostic::InitReadsGenvar { expr: src, .. }
            | GenvarDiagnostic::Nested { inner: src, .. }
            | GenvarDiagnostic::ValueRepeated { step: src, .. }
            | GenvarDiagnostic::TooManyPasses { cond: src, .. }
            | GenvarDiagnostic::Head { expr: src, .. }
            | GenvarDiagnostic::Arithmetic { expr: src, .. }
            | GenvarDiagnostic::ReplicationCount { expr: src } => src.clone(),
        }
    }

    /// The same kind of problem with the same piece of syntax: what the passes of a loop
    /// find again and again
    fn is_same_problem(&self, other: &GenvarDiagnostic) -> bool {
        std::mem::discriminant(self) == std::mem::discriminant(other) && self.src() == other.src()
    }

    fn message(&self) -> String {
        match self {
            GenvarDiagnostic::Assigned { name, .. } => {
                format!("genvar '{name}' is assigned outside the head of its loop")
            }
            GenvarDiagnostic::ReadOutsideLoop { name, .. } => {
                format!("genvar '{name}' is read outside a loop on it")
            }
            GenvarDiagnostic::UsedBeforeDeclaration { name, .. } => {
                format!("genvar '{name}' is used before its declaration")
            }
            GenvarDiagnostic::StepsOtherGenvar { name, step, .. } => {
                format!("the loop starts genvar '{name}' and steps genvar '{step}'")
            }
            GenvarDiagnostic::NoStep { name, .. } => {
                format!("the step of the loop on genvar '{name}' does not assign '{name}'")
            }
            GenvarDiagnostic::NoAssignment { step: false, .. } => {
                "the first part of a for loop must be an assignment".to_owned()
            }
            GenvarDiagnostic::NoAssignment { step: true, .. } => {
                "the step of a for loop must be an assignment".to_owned()
            }
            GenvarDiagnostic::InitReadsGenvar { name, .. } => {
                format!("the initialization of the loop on genvar '{name}' reads '{name}'")
            }
            GenvarDiagnostic::Nested { name, .. } => {
                format!("nested loops on the same genvar '{name}'")
            }
            GenvarDiagnostic::ValueRepeated { name, value, .. } => format!(
                "the loop on genvar '{name}' does not terminate: the value {value} comes a second time"
            ),
            GenvarDiagnostic::TooManyPasses { name, .. } => {
                format!("the loop on genvar '{name}' makes more than {MAX_PASSES} passes")
            }
            GenvarDiagnostic::Head { name, why, .. } => {
                let (what, why) = match why {
                    NoValue::Name { name, kind: Some("parameter") } => (
                        format!("parameter '{name}'"),
                        "its value is not known when the module is compiled",
                    ),
                    NoValue::Name { name, kind: Some(kind) } => {
                        (format!("{kind} '{name}'"), "it has no value when the module is compiled")
                    }
                    NoValue::Name { name, kind: None } => {
                        (format!("'{name}'"), "it was not found in the current scope")
                    }
                    NoValue::Real => {
                        ("a real number".to_owned(), "a genvar expression is made of integers")
                    }
                    NoValue::String => {
                        ("a string".to_owned(), "a genvar expression is made of integers")
                    }
                    NoValue::BigInt(number) => {
                        (format!("the number {number}"), "it does not fit in 32 bits")
                    }
                    NoValue::Call(fun) => {
                        (format!("the call of '{fun}'"), "a genvar expression calls no function")
                    }
                    NoValue::Power => ("the operator '**'".to_owned(), "its result is a real"),
                    _ => ("an expression".to_owned(), "it is no genvar expression"),
                };
                format!("{what} in the head of the loop on genvar '{name}': {why}")
            }
            GenvarDiagnostic::Arithmetic { why, names_genvar, .. } => {
                let expr = if *names_genvar { "genvar" } else { "constant" };
                match why {
                    NoValue::DivisionByZero(operation) => {
                        format!("division by zero in a {expr} expression: {operation}")
                    }
                    NoValue::Shift(count) => format!(
                        "shift by {count} in a {expr} expression: a shift moves by 0 to 31 bits"
                    ),
                    NoValue::Overflow(operation) => format!(
                        "integer overflow in a {expr} expression: {operation} does not fit in 32 bits"
                    ),
                    _ => format!("a {expr} expression without a value"),
                }
            }
            GenvarDiagnostic::ReplicationCount { .. } => pattern::REPLICATION_COUNT.to_owned(),
        }
    }

    fn label(&self) -> String {
        match self {
            GenvarDiagnostic::Assigned { .. } => "assignment to a genvar".to_owned(),
            GenvarDiagnostic::ReadOutsideLoop { name, .. } => format!("'{name}' has no value here"),
            GenvarDiagnostic::UsedBeforeDeclaration { name, .. } => {
                format!("'{name}' is declared further down")
            }
            GenvarDiagnostic::StepsOtherGenvar { name, .. } => format!("expected '{name}'"),
            GenvarDiagnostic::NoStep { name, .. } => format!("expected '{name} = ...'"),
            GenvarDiagnostic::NoAssignment { .. } => "expected an assignment".to_owned(),
            GenvarDiagnostic::InitReadsGenvar { name, .. } => {
                format!("'{name}' has no value before the loop")
            }
            GenvarDiagnostic::Nested { name, .. } => {
                format!("stands in a loop on '{name}'")
            }
            GenvarDiagnostic::ValueRepeated { .. } => "leads back to a value".to_owned(),
            GenvarDiagnostic::TooManyPasses { .. } => {
                format!("still true after {MAX_PASSES} passes")
            }
            GenvarDiagnostic::Head { .. } => "no genvar expression".to_owned(),
            GenvarDiagnostic::Arithmetic { .. } => "has no value".to_owned(),
            GenvarDiagnostic::ReplicationCount { .. } => "the count".to_owned(),
        }
    }

    fn help(&self) -> Vec<String> {
        const UNROLLED: &str = "help: a loop on a genvar is unrolled when the module is compiled: its head is made of integer literals, genvars and integer operators";
        let help = match self {
            GenvarDiagnostic::Assigned { name, .. } => format!(
                "help: only the head of a loop assigns a genvar: for ({name} = ...; ...; {name} = ...)"
            ),
            GenvarDiagnostic::ReadOutsideLoop { name, .. } => format!(
                "help: a genvar has a value in the statement and in the head of a loop on it: for ({name} = ...; ...; {name} = ...)"
            ),
            GenvarDiagnostic::UsedBeforeDeclaration { name, .. } => {
                format!("help: declare 'genvar {name};' above the loop")
            }
            GenvarDiagnostic::StepsOtherGenvar { .. } | GenvarDiagnostic::NoStep { .. } => {
                "help: the initialization and the step of the loop assign the same genvar"
                    .to_owned()
            }
            GenvarDiagnostic::NoAssignment { .. } => return Vec::new(),
            GenvarDiagnostic::InitReadsGenvar { .. } => {
                "help: the initialization gives the genvar its first value".to_owned()
            }
            GenvarDiagnostic::Nested { .. } => {
                "help: use a genvar of its own for the inner loop".to_owned()
            }
            GenvarDiagnostic::ValueRepeated { .. } => {
                "help: the step depends on nothing but genvars, so the same values would follow forever"
                    .to_owned()
            }
            GenvarDiagnostic::TooManyPasses { .. } => {
                return vec![
                    format!("help: the limit is {MAX_PASSES} passes of one loop; every pass is compiled like a statement of its own"),
                    "help: the passes of a loop in another loop are counted over all passes of the outer loop".to_owned(),
                ]
            }
            GenvarDiagnostic::Head { why: NoValue::Name { kind: Some("parameter"), .. }, .. } => {
                return vec![
                    UNROLLED.to_owned(),
                    "help: a parameter gets its value in the simulator; a macro can set the bound (`define, or -D on the command line)".to_owned(),
                ]
            }
            GenvarDiagnostic::Head { .. } => UNROLLED.to_owned(),
            GenvarDiagnostic::Arithmetic { .. } => {
                "help: it is calculated when the module is compiled, in 32-bit integer arithmetic"
                    .to_owned()
            }
            GenvarDiagnostic::ReplicationCount { .. } => pattern::REPLICATION_COUNT_HELP.to_owned(),
        };
        vec![help]
    }
}

pub struct GenvarDiagnosticWrapped<'a> {
    pub diag: &'a GenvarDiagnostic,
    pub parse: &'a Parse<SourceFile>,
    pub sm: &'a SourceMap,
}

impl Diagnostic for GenvarDiagnosticWrapped<'_> {
    fn build_report(&self, _root_file: FileId, _db: &dyn BaseDB) -> Report {
        let range: TextRange = self.diag.src().range();
        let span = self.parse.to_file_span(range, self.sm);
        Report::error()
            .with_message(self.diag.message())
            .with_labels(vec![Label {
                style: LabelStyle::Primary,
                file_id: span.file,
                range: span.range.into(),
                message: self.diag.label(),
            }])
            .with_notes(self.diag.help())
    }
}
