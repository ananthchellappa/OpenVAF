use std::iter::once;
use std::mem::transmute;
use std::ops::Deref;
use std::sync::Arc;

use hir_def::nameres::{self, DefMap, LocalScopeId, ScopeDefItem};
use smol_str::SmolStr;
use syntax::name::Name;

use crate::{
    AliasParameter, Block, Branch, CompilationDB, Function, HirDefDB, Module, Node, Parameter,
    ScopeDef, Variable,
};

struct Scope {
    _def_map: Arc<DefMap>,
    iter: indexmap::map::Iter<'static, Name, nameres::ScopeDefItem>,
    def: Option<(Name, ScopeDef)>,
}
impl Scope {
    fn new(def_map: Arc<DefMap>, scope: LocalScopeId, block: Option<(Name, ScopeDef)>) -> Scope {
        // safety: def_map is a immutable/an arc that will live at least as long as the scope
        let iter: indexmap::map::Iter<'_, Name, nameres::ScopeDefItem> =
            def_map[scope].declarations.iter();
        let iter = unsafe { transmute(iter) };
        Scope { _def_map: def_map, iter, def: block }
    }
}

pub struct RecDeclarations<'a> {
    path: Vec<Name>,
    stack: Vec<Scope>,
    db: &'a CompilationDB,
}

impl<'a> RecDeclarations<'a> {
    pub(super) fn new(scope: super::Scope, db: &'a CompilationDB) -> RecDeclarations<'a> {
        let (scope_id, def_map) = scope.def_map_and_scope(db);
        RecDeclarations { path: Vec::new(), stack: vec![Scope::new(def_map, scope_id, None)], db }
    }

    /// crates a path in the current scope with the final
    /// component given by `name`
    pub fn to_path(&self, name: Name) -> SmolStr {
        if self.path.is_empty() {
            // fast path
            return name.into();
        }
        self.path.iter().flat_map(|path| [path, "."]).chain(once(name.deref())).collect()
    }

    /// The names of the named blocks around the declaration that `next` returned last, the
    /// outermost first, and `name`: `outer.inner.name`. Without a block it is `name`. For a
    /// parameter of an analog function the function is the outermost: `f.name`.
    pub fn to_block_path(&self, name: &Name) -> SmolStr {
        let blocks = self.stack.iter().filter_map(|scope| scope.def.as_ref());
        blocks.flat_map(|(block, _)| [block.deref(), "."]).chain(once(name.deref())).collect()
    }

    /// Whether the declaration that `next` returned last stands in a named block, and not at
    /// the scope of the module. `to_path` does not tell: no block is ever part of its path.
    pub fn in_block(&self) -> bool {
        self.stack.len() > 1
    }

    pub fn current_path(&self) -> &[Name] {
        &self.path
    }
}

impl Iterator for RecDeclarations<'_> {
    type Item = (Name, ScopeDef);

    fn next(&mut self) -> Option<Self::Item> {
        loop {
            // Of an analog function the parameters alone are declarations of the module
            // ("analog_block_item_declaration ::= { attribute_instance }
            // parameter_declaration ;", Verilog-AMS 2023, Syntax 4-5): such a parameter is
            // a value of the instance, as that of a named block is. The arguments and
            // the variables of the function are of its calls.
            let is_function = |scope: &Scope| matches!(scope.def, Some((_, ScopeDef::Function(_))));
            let in_function = self.stack.iter().any(is_function);
            let scope = self.stack.last_mut()?;
            if let Some((name, &item)) = scope.iter.next() {
                let def = match item {
                    ScopeDefItem::BlockId(id) => {
                        if let Some(def_map) = self.db.block_def_map(id) {
                            let entry = def_map.entry();
                            self.stack.push(Scope::new(
                                def_map,
                                entry,
                                Some((name.clone(), ScopeDef::Block(Block { id }))),
                            ))
                        }
                        continue;
                    }
                    ScopeDefItem::FunctionId(id) => {
                        let def_map = self.db.function_def_map(id);
                        let entry = def_map.entry();
                        let def = ScopeDef::Function(Function { id });
                        self.stack.push(Scope::new(def_map, entry, Some((name.clone(), def))));
                        continue;
                    }
                    ScopeDefItem::ParamId(id) => ScopeDef::Parameter(Parameter { id }),
                    _ if in_function => continue,
                    ScopeDefItem::ModuleId(id) => ScopeDef::ModuleInstance(Module { id }),
                    ScopeDefItem::NodeId(id) => ScopeDef::Node(Node { id }),
                    ScopeDefItem::VarId(id) => ScopeDef::Variable(Variable { id }),
                    ScopeDefItem::AliasParamId(id) => {
                        ScopeDef::AliasParameter(AliasParameter { id })
                    }
                    ScopeDefItem::BranchId(id) => ScopeDef::Branch(Branch { id }),
                    _ => continue,
                };
                return Some((name.clone(), def));
            } else {
                self.path.pop();
                let scope = self.stack.pop()?;
                if let Some(def) = scope.def {
                    return Some(def);
                }
                continue;
            }
        }
    }
}
