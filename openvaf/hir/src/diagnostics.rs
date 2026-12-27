pub use basedb::diagnostics::*;
use basedb::AstIdMap;
pub use basedb::{BaseDB, FileId};
use hir_def::body::{GenvarDiagnosticWrapped, JumpDiagnosticWrapped};
use hir_def::db::HirDefDB;
use hir_def::item_tree::diagnostics::ItemTreeDiagnosticWrapped;
use hir_def::nameres::diagnostics::{DefDiagnostic, DefDiagnosticWrapped};
use hir_def::nameres::{DefMap, LocalScopeId, ScopeDefItem, ScopeOrigin};
use hir_def::{DefWithBodyId, Lookup, ParamId};
use hir_ty::diagnostics::InferenceDiagnosticWrapped;
use hir_ty::validation::{
    self, BodyValidationDiagnostic, BodyValidationDiagnosticWrapped,
    TypeValidationDiagnosticWrapped,
};
use syntax::sourcemap::SourceMap;
use syntax::{AstNode, Parse, SourceFile};

use crate::{CompilationDB, HirDatabase};

pub(crate) fn collect(db: &CompilationDB, root_file: FileId, sink: &mut impl DiagnosticSink) {
    sink.add_diagnostics(&*db.preprocess(root_file).diagnostics, root_file, db);
    sink.add_diagnostics(db.parse(root_file).errors(), root_file, db);

    // Collect root tree items (natures, ...) AST -> HIR
    let def_map = db.def_map(root_file);
    let ast_id_map = db.ast_id_map(root_file);
    let parse = db.parse(root_file);
    let sm = db.sourcemap(root_file);
    let item_tree = db.item_tree(root_file);

    for diag in &item_tree.diagnostics {
        let diag =
            ItemTreeDiagnosticWrapped { diag, parse: &parse, sm: &sm, ast_id_map: &ast_id_map };
        sink.add_diagnostic(&diag, root_file, db);
    }

    let diagnostics = validation::TypeValidationDiagnostic::collect(db, root_file);

    for diag in diagnostics {
        let diag = TypeValidationDiagnosticWrapped {
            diag: &diag,
            parse: &parse,
            db,
            sm: &sm,
            map: &ast_id_map,
            item_tree: &item_tree,
        };
        sink.add_diagnostic(&diag, root_file, db);
    }

    // AST -> HIR lowering of modules
    let flat = root_file != db.source_file();
    collect_def_map(db, &def_map, root_file, &parse, &sm, &ast_id_map, sink, flat);
    let root_scope = def_map.root();
    // The types of the parameters of every module, before a body of any module is checked:
    // a module reads a parameter of a module that stands behind it through its instance
    // of that module (`x1.q`), in its analog block or in the initial value of a variable.
    for child in def_map[root_scope].children.values() {
        param_types(db, &def_map, *child);
    }
    for child in def_map[root_scope].children.values() {
        // the names of this module alone: what is wrong in another module of the file is said
        let mut held = Held { names: Vec::new(), flat };
        held.add(db, &def_map, *child);
        let held = &held;
        if let ScopeOrigin::Module(module) = def_map[*child].origin {
            collect_body_diagnostcs(
                db,
                sink,
                DefWithBodyId::ModuleId { initial: true, module },
                &parse,
                &sm,
                root_file,
                &ast_id_map,
                held,
            );
            collect_body_diagnostcs(
                db,
                sink,
                DefWithBodyId::ModuleId { initial: false, module },
                &parse,
                &sm,
                root_file,
                &ast_id_map,
                held,
            )
        }

        collect_scope(db, &def_map, &parse, &sm, &ast_id_map, root_file, sink, *child, held)
    }
}

/// The names of a module that a declaration has and an element of an array as well
/// ([`DefDiagnostic::ElementName`]). The declaration has the error; the name is one of the
/// two wherever it is written, so that a piece of text with it can be wrong for that alone
/// (a net where a value is read, a parameter that is assigned): an error of a body of that
/// module which marks such a piece is held back. One that is wrong by itself is among
/// them, and is reported once the name is another one.
struct Held {
    names: Vec<String>,
    /// Whether the file is the flattened text, see [`of_flat_text`]
    flat: bool,
}

impl Held {
    /// The names of `def_map` that `scope` declares, and those of the functions and the
    /// named blocks of `scope`
    fn add(&mut self, db: &CompilationDB, def_map: &DefMap, scope: LocalScopeId) {
        let own = |item: &ScopeDefItem| def_map[scope].declarations.values().any(|def| def == item);
        for diag in def_map.diagnostics.iter().filter(|diag| !of_flat_text(diag, self.flat)) {
            if let DefDiagnostic::ElementName { decl, elem, name, .. } = diag {
                if own(decl) || own(elem) {
                    self.names.push(name.to_string())
                }
            }
        }
        for def in def_map[scope].declarations.values() {
            let inner = match def {
                ScopeDefItem::FunctionId(fun) => Some(db.function_def_map(*fun)),
                ScopeDefItem::BlockId(block) => db.block_def_map(*block),
                _ => None,
            };
            if let Some(inner) = inner {
                self.add(db, &inner, inner.entry())
            }
        }
    }

    /// Whether `report` is an error that marks a piece of text with one of the names
    fn holds(&self, report: &Report, db: &dyn BaseDB) -> bool {
        let marks = |label: &Label| {
            let Ok(text) = db.file_text(label.file_id) else { return false };
            let marked: String = text
                .get(label.range.clone())
                .map_or(String::new(), |text| text.split_whitespace().collect());
            self.names.iter().any(|name| {
                marked.match_indices(&**name).any(|(at, _)| {
                    let before = marked[..at].chars().next_back();
                    !before.is_some_and(|c| c.is_ascii_alphanumeric() || c == '_' || c == '$')
                })
            })
        };
        report.severity == Severity::Error
            && report.labels.iter().any(|label| label.style == LabelStyle::Primary && marks(label))
    }
}

/// Asks for the type of each parameter of `scope`, of its functions and of its named
/// blocks that has no declared one, in the order of the declarations.
///
/// Such a parameter has the type of its value, and the value reads parameters that are
/// declared before it ("[...] constant numbers and previously defined parameters.",
/// Verilog-AMS 2023, 3.4): asked for in this order, each type is found from types that
/// are known. The bodies of a module are checked before its declarations, and where an
/// analog block read the last parameter of a chain (`parameter q1 = q0;`,
/// `parameter q2 = q1;` and so on), the types were asked for from the last one down to
/// the first, each inside the one before: 20,000 of them filled the stack on which a
/// source is checked. The analog block can be that of another module, which has an
/// instance of this one: the types are asked for before any body of the file is checked.
fn param_types(db: &CompilationDB, def_map: &DefMap, scope: LocalScopeId) {
    fn untyped(db: &CompilationDB, def_map: &DefMap, scope: LocalScopeId, dst: &mut Vec<ParamId>) {
        for def in def_map[scope].declarations.values() {
            let inner = match def {
                ScopeDefItem::ParamId(param) => {
                    if db.param_data(*param).ty.is_none() {
                        dst.push(*param)
                    }
                    continue;
                }
                ScopeDefItem::FunctionId(fun) => Some(db.function_def_map(*fun)),
                ScopeDefItem::BlockId(block) => db.block_def_map(*block),
                _ => None,
            };
            if let Some(inner) = inner {
                untyped(db, &inner, inner.entry(), dst)
            }
        }
    }

    let mut params = Vec::new();
    untyped(db, def_map, scope, &mut params);
    // the order by which a parameter is one that is declared before another
    params.sort_by_key(|param| param.lookup(db).id);
    for param in params {
        db.param_ty(param);
    }
}

// FIXME bundle required syntax info into struct in BaseDB
#[allow(clippy::too_many_arguments)]
fn collect_scope(
    db: &CompilationDB,
    def_map: &DefMap,
    parse: &Parse<SourceFile>,
    sm: &SourceMap,
    ast_id_map: &AstIdMap,
    root_file: FileId,
    dst: &mut impl DiagnosticSink,
    scope: LocalScopeId,
    held: &Held,
) {
    for def in def_map[scope].declarations.values() {
        if let Ok(def) = (*def).try_into() {
            // The value of an element that a replication repeats ('{4{0.0}}) is lowered
            // from the syntax of the value of an element before it: what is wrong with it
            // was reported there.
            let repeated = match def {
                DefWithBodyId::VarId(var) => db.var_data(var).repeated,
                DefWithBodyId::ParamId(param) => {
                    db.param_data(param).elem.as_ref().map_or(false, |elem| elem.repeated)
                }
                _ => false,
            };
            if !repeated {
                collect_body_diagnostcs(db, dst, def, parse, sm, root_file, ast_id_map, held);
            }
        }

        let def_map = match def {
            ScopeDefItem::FunctionId(fun) => db.function_def_map(*fun),
            ScopeDefItem::BlockId(block) => {
                if let Some(def_map) = db.block_def_map(*block) {
                    def_map
                } else {
                    continue;
                }
            }
            _ => continue,
        };

        collect_scope(db, &def_map, parse, sm, ast_id_map, root_file, dst, def_map.entry(), held);
        collect_def_map(db, &def_map, root_file, parse, sm, ast_id_map, dst, held.flat);
    }
}

/// Whether `diag` is one that the flattened text (`flat`) alone has: a name and an array
/// of two scopes, of which the inner one sees the outer one. The file as it was written
/// has no such pair, a file with an error is not flattened. The two are an item of an
/// instance and a name that a function of the module above or a block of another instance
/// declares: no path into the instance can be written there, and the name is found in its
/// own scope as before. A named block of the module above is where a path can be written,
/// and the flattening has refused the name in it, as it has refused a name of a block or
/// of a function of an instance that an item of that instance gets.
fn of_flat_text(diag: &DefDiagnostic, flat: bool) -> bool {
    flat && matches!(diag, DefDiagnostic::ElementName { scopes: Some(_), .. })
}

#[allow(clippy::too_many_arguments)]
fn collect_def_map(
    db: &dyn HirDatabase,
    def_map: &DefMap,
    root_file: FileId,
    parse: &Parse<SourceFile>,
    sm: &SourceMap,
    ast_id_map: &AstIdMap,
    dst: &mut impl DiagnosticSink,
    flat: bool,
) {
    for diag in &def_map.diagnostics {
        if of_flat_text(diag, flat) {
            continue;
        }
        let diag = DefDiagnosticWrapped { db: db.upcast(), diag, parse, sm, ast_id_map };
        dst.add_diagnostic(&diag, root_file, db.upcast())
    }
}

#[allow(clippy::too_many_arguments)]
fn collect_body_diagnostcs(
    db: &dyn HirDatabase,
    dst: &mut impl DiagnosticSink,
    def: DefWithBodyId,
    parse: &Parse<SourceFile>,
    sm: &SourceMap,
    root_file: FileId,
    ast_id_map: &AstIdMap,
    held: &Held,
) {
    let body_sm = db.body_source_map(def);
    let def_db: &dyn HirDefDB = db.upcast();
    let base_db: &dyn BaseDB = def_db.upcast();

    // what is wrong with the genvars and the analog for-loops of the body
    for diag in &body_sm.genvar_diagnostics {
        let diag = GenvarDiagnosticWrapped { diag, parse, sm };
        dst.add_diagnostic(&diag, root_file, base_db)
    }

    // the jump statements that stand where they cannot be one
    for diag in &body_sm.jump_diagnostics {
        let diag = JumpDiagnosticWrapped { diag, parse, sm };
        dst.add_diagnostic(&diag, root_file, base_db)
    }

    // The passes of an analog for-loop are lowered from the same syntax: what is wrong with
    // a piece of it is found in every pass and reported once.
    let mut reported: Vec<Report> = Vec::new();
    let mut add_diagnostic = |diag: &dyn Diagnostic| {
        if !body_sm.unrolled && held.names.is_empty() {
            return dst.add_diagnostic(diag, root_file, base_db);
        }
        if let Some(report) = diag.to_report(root_file, base_db) {
            let repeated = body_sm.unrolled && reported.contains(&report);
            if !repeated && !held.holds(&report, base_db) {
                reported.push(report.clone());
                dst.add_report(report)
            }
        }
    };

    let diagnostics = &db.inference_result(def).diagnostics;
    for diag in diagnostics {
        add_diagnostic(&InferenceDiagnosticWrapped { body_sm: &body_sm, diag, parse, db, sm })
    }

    let diagnostics = BodyValidationDiagnostic::collect(db, def);
    for diag in diagnostics {
        // An access function with the same net twice (the lint `access_same_net`) is not
        // reported in the text that the flattening makes (two ports of an instance that are
        // connected to one net). In the text as it is written it is reported where each of
        // the two nets is a name (`a`) or an element of a bus by integer literals (`w[1]`):
        // the parts of such a net (its name, its indices) have nothing below them in the
        // syntax tree. A part that has is a name with a period, where the text as it is
        // written does not say which instance is meant (`x1.mid` and `x2.mid` are one item
        // of one module there), or an index that is no literal: a genvar expression has
        // another value in each pass of its loop.
        if let BodyValidationDiagnostic::SameNetTwice(expr, _) = diag {
            let call = body_sm.expr_map_back[expr].as_ref().unwrap().to_node(parse.tree().syntax());
            let nets = call.syntax().last_child().into_iter().flat_map(|args| args.children());
            let mut parts = nets.flat_map(|net| net.children());
            if held.flat || parts.any(|part| part.first_child().is_some()) {
                continue;
            }
        }
        add_diagnostic(&BodyValidationDiagnosticWrapped {
            body_sm: &body_sm,
            diag: &diag,
            parse,
            db,
            sm,
            map: ast_id_map,
        })
    }
}
