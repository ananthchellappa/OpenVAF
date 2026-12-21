use std::hash::BuildHasherDefault;

use ahash::AHashSet;
use hir::diagnostics::{BaseDB, ConsoleSink, Diagnostic, FileId, Label, LabelStyle, Report};
use hir::{
    BuiltIn, CompilationDB, CompilationUnit, DiagnosticSink, Module, ParamSysFun, Parameter,
    ResolvedAliasParameter, ScopeDef, Variable,
};
use indexmap::IndexMap;
use rustc_hash::FxHasher;
use smol_str::SmolStr;
use syntax::ast::{self, Expr};
use syntax::sourcemap::FileSpan;
use syntax::AstNode;

#[cfg(test)]
mod tests;

pub fn collect_modules(
    db: &CompilationDB,
    all_vars_opvars: bool,
    sink: &mut ConsoleSink,
) -> Option<Vec<ModuleInfo>> {
    let cu = db.compilation_unit();
    let name = cu.name(db);

    cu.diagnostics(db, sink);

    if sink.summary(&name) {
        return None;
    }

    let res = cu
        .modules(db)
        .into_iter()
        .map(|module| ModuleInfo::collect(db, cu, module, sink, all_vars_opvars))
        .collect();

    if sink.summary(&name) {
        return None;
    }

    Some(res)
}

pub struct ModuleInfo {
    pub module: Module,
    pub params: IndexMap<Parameter, ParamInfo, BuildHasherDefault<FxHasher>>,
    pub sys_fun_alias: IndexMap<ParamSysFun, Vec<SmolStr>, BuildHasherDefault<FxHasher>>,
    pub op_vars: IndexMap<Variable, OpVar, BuildHasherDefault<FxHasher>>,
}

impl ModuleInfo {
    fn collect(
        db: &CompilationDB,
        cu: CompilationUnit,
        module: Module,
        sink: &mut ConsoleSink,
        all_vars_opvars: bool,
    ) -> ModuleInfo {
        let mut params: IndexMap<Parameter, ParamInfo, BuildHasherDefault<FxHasher>> =
            IndexMap::default();
        let mut sys_fun_alias: IndexMap<ParamSysFun, Vec<SmolStr>, BuildHasherDefault<FxHasher>> =
            IndexMap::default();
        let mut op_vars: IndexMap<Variable, OpVar, BuildHasherDefault<FxHasher>> =
            IndexMap::default();
        let ast = cu.ast(db);

        let mut resolved_attrs = AHashSet::new();
        let mut declarations = module.rec_declarations(db);
        let mut add_diagnostic = |attr: ast::Attr, diag: &dyn Diagnostic| {
            if resolved_attrs.insert(attr.syntax().text_range()) {
                sink.add_diagnostic(diag, cu.root_file(), db)
            }
        };
        while let Some((name, dec)) = declarations.next() {
            match dec {
                ScopeDef::Variable(var) => {
                    // 3.2.1 Output variables
                    //
                    // operating point variables must fulfill two properties
                    // * have a description or units attribute
                    // * belong to a module (not a block/function)
                    //
                    // "Units and descriptions specified for block-level variables shall be
                    // ignored by the simulator, but can be used for documentation purposes."
                    if declarations.in_block() {
                        continue;
                    }

                    // check for units or description
                    let units = var.get_attr(db, &ast, "units");
                    let desc = var.get_attr(db, &ast, "desc");
                    if units.is_none() && desc.is_none() && !all_vars_opvars {
                        continue;
                    }
                    let units = units
                        .and_then(|attr| {
                            let lit = attr.val().and_then(|e| e.as_str_literal());
                            if lit.is_none() {
                                add_diagnostic(attr.clone(), &IllegalAttr { attr });
                            }
                            lit
                        })
                        .unwrap_or_default();
                    let desc = desc
                        .and_then(|attr| {
                            let lit = attr.val().and_then(|e| e.as_str_literal());
                            if lit.is_none() {
                                add_diagnostic(attr.clone(), &IllegalAttr { attr });
                            }
                            lit
                        })
                        .unwrap_or_default();
                    op_vars.insert(var, OpVar { unit: units, description: desc });
                }

                ScopeDef::Parameter(param) => {
                    let units = param
                        .get_attr(db, &ast, "units")
                        .and_then(|attr| {
                            let lit = attr.val().and_then(|e| e.as_str_literal());
                            if lit.is_none() {
                                add_diagnostic(attr.clone(), &IllegalAttr { attr });
                            }
                            lit
                        })
                        .unwrap_or_default();

                    let desc = param
                        .get_attr(db, &ast, "desc")
                        .and_then(|attr| {
                            let lit = attr.val().and_then(|e| e.as_str_literal());
                            if lit.is_none() {
                                add_diagnostic(attr.clone(), &IllegalAttr { attr });
                            }
                            lit
                        })
                        .unwrap_or_default();

                    let group = param
                        .get_attr(db, &ast, "group")
                        .and_then(|attr| {
                            let lit = attr.val().and_then(|e| e.as_str_literal());
                            if lit.is_none() {
                                add_diagnostic(attr.clone(), &IllegalAttr { attr });
                            }
                            lit
                        })
                        .unwrap_or_default();

                    let type_attr = param.get_attr(db, &ast, "type");
                    let type_ = param.get_attr(db, &ast, "type").and_then(|attr| {
                        let lit = attr.val().and_then(|e| e.as_str_literal());
                        if lit.is_none() {
                            add_diagnostic(attr.clone(), &IllegalAttr { attr });
                        }
                        lit
                    });
                    let is_instance = match type_.as_deref() {
                        Some("instance") => true,
                        Some("model") | None => false,
                        Some(found) => {
                            let attr = type_attr.unwrap();
                            add_diagnostic(
                                attr.clone(),
                                &UnknownType { expr: attr.val().unwrap(), found },
                            );
                            false
                        }
                    };

                    // A local parameter has the value of its expression, with the
                    // parameters as the instance has them: `localparam real area = w * l;`
                    // with w and l of the instance. So it is one of the instance, whatever
                    // its attribute says. Its name is for a message only, with its blocks.
                    let is_local = param.is_local(db);
                    let name = if is_local {
                        declarations.to_block_path(&name)
                    } else {
                        declarations.to_path(name)
                    };
                    params.insert(
                        param,
                        ParamInfo {
                            name,
                            alias: Vec::new(),
                            unit: units,
                            description: desc,
                            group,
                            is_instance: is_instance || is_local,
                            is_local,
                            follows_instance: false,
                            of_model_only: false,
                        },
                    );
                }

                ScopeDef::AliasParameter(alias) => match alias.resolve(db).unwrap() {
                    ResolvedAliasParameter::Parameter(param) => {
                        params.entry(param).or_default().alias.push(declarations.to_path(name))
                    }
                    ResolvedAliasParameter::SystemParameter(sys_fun) => {
                        sys_fun_alias.entry(sys_fun).or_default().push(declarations.to_path(name))
                    }
                },

                _ => (),
            }
        }

        Self::follow_the_instance(db, &mut params);

        // Functions that pass the type check and that have no equations here. They are
        // refused at this point because the lowering has no way to report them.
        let no_equations = |function| matches!(function, BuiltIn::ac_stim);
        for (function, span) in module.builtin_calls(db, no_equations) {
            sink.add_diagnostic(&NoEquations { function, span }, cu.root_file(), db)
        }

        ModuleInfo { module, params, op_vars, sys_fun_alias }
    }

    /// "Since gate_cap depends on the value of gate_width and gate_length, a modification
    /// of gate_width or gate_length changes the value of gate_cap." (Verilog-AMS 2023,
    /// 6.3.4, Parameter dependence)
    ///
    /// The simulator sets a parameter of the instance for each instance. A parameter of
    /// the model whose default value or range reads such a parameter, directly, through
    /// other parameters or in an analog function that it calls, or one of the hierarchical
    /// system parameters (`$mfactor`, 6.3.6), has a value for each instance too
    /// (`ParamInfo::follows_instance`): where it is not given, the value of its expression
    /// with the parameters as the instance has them, and its range is that of the
    /// instance. Worked out once for the model, it had the value and the range that the
    /// model's values of those parameters give, for every instance.
    ///
    /// It stays one of the model for the simulator: the kind of a parameter in the
    /// descriptor is what its declaration says.
    ///
    /// A local parameter is one of the instance in any case, but does not make a parameter
    /// that reads it follow: only what it reads itself does (`localparam real twice = 2 *
    /// g;` with `g` of the model is the same for every instance).
    fn follow_the_instance(
        db: &CompilationDB,
        params: &mut IndexMap<Parameter, ParamInfo, BuildHasherDefault<FxHasher>>,
    ) {
        let reads: Vec<_> = params.keys().map(|param| param.init(db).params_read(db)).collect();
        // the parameters whose value the instance decides
        let mut follows: Vec<bool> =
            params.values().map(|info| info.is_instance && !info.is_local).collect();
        loop {
            let mut changed = false;
            for (i, (read, sys_fun)) in reads.iter().enumerate() {
                if follows[i] {
                    continue;
                }
                let reads_instance = |param: &Parameter| {
                    params.get_index_of(param).map_or(false, |pos| follows[pos])
                };
                if *sys_fun || read.iter().any(reads_instance) {
                    follows[i] = true;
                    changed = true;
                }
            }
            // an array parameter is one parameter: all of its elements, or none
            let arrays: Vec<_> = params
                .keys()
                .zip(&follows)
                .filter(|(_, follows)| **follows)
                .filter_map(|(param, _)| param.array(db).map(|array| array.name))
                .collect();
            for (i, param) in params.keys().enumerate() {
                if !follows[i] && param.array(db).map_or(false, |it| arrays.contains(&it.name)) {
                    follows[i] = true;
                    changed = true;
                }
            }
            if !changed {
                break;
            }
        }
        for (info, follows) in params.values_mut().zip(follows) {
            // a parameter of the instance and a local one are what they were
            if follows && !info.is_instance {
                info.is_instance = true;
                info.follows_instance = true;
            }
            info.of_model_only = info.is_local && !follows;
        }
    }
}

struct IllegalAttr {
    attr: ast::Attr,
}

impl Diagnostic for IllegalAttr {
    fn build_report(&self, root_file: FileId, db: &dyn BaseDB) -> Report {
        let FileSpan { range, file } = db
            .parse(root_file)
            .to_file_span(self.attr.syntax().text_range(), &db.sourcemap(root_file));
        Report::error()
            .with_message(format!(
                "illegal expression supplied to '{}' attribute; expected a string literal",
                self.attr.name().unwrap(),
            ))
            .with_labels(vec![Label {
                style: LabelStyle::Primary,
                file_id: file,
                range: range.into(),
                message: "expected a string literal".to_owned(),
            }])
    }
}

struct NoEquations {
    function: BuiltIn,
    span: FileSpan,
}

impl Diagnostic for NoEquations {
    fn build_report(&self, _root_file: FileId, _db: &dyn BaseDB) -> Report {
        let why = match self.function {
            BuiltIn::ac_stim => "OSDI has no small-signal stimulus that a module could set",
            _ => "it cannot be compiled into equations",
        };
        Report::error()
            .with_message(format!(
                "function '{:?}' is currently not supported by OpenVAF",
                self.function
            ))
            .with_labels(vec![Label {
                style: LabelStyle::Primary,
                file_id: self.span.file,
                range: self.span.range.into(),
                message: "unsupported function".to_owned(),
            }])
            .with_notes(vec![format!("help: {why}")])
    }
}

struct UnknownType<'a> {
    expr: Expr,
    found: &'a str,
}

impl Diagnostic for UnknownType<'_> {
    fn build_report(&self, root_file: FileId, db: &dyn BaseDB) -> Report {
        let FileSpan { range, file } = db.parse(root_file).to_file_span(
            self.expr.syntax().parent().unwrap().text_range(),
            &db.sourcemap(root_file),
        );
        Report::warning()
            .with_message(format!(
                "unknown type \"{}\" expected \"model\" or \"instance\"",
                self.found
            ))
            .with_labels(vec![Label {
                style: LabelStyle::Primary,
                file_id: file,
                range: range.into(),
                message: "unknown type".to_owned(),
            }])
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ParamInfo {
    pub name: SmolStr,
    pub alias: Vec<SmolStr>,
    pub unit: String,
    pub description: String,
    pub group: String,
    pub is_instance: bool,
    /// A parameter that the simulator does not see and cannot set: a `localparam`
    /// (Verilog-AMS 2023, 3.4.5), a parameter of a named block (5.3.2) or one of an analog
    /// function (4.7.1). It is none of the descriptor. `name` has the names of its blocks
    /// then, `block.p`, or that of its function, `f.p`.
    pub is_local: bool,
    /// A parameter that the simulator sets for the model, and whose default value or
    /// range reads a parameter that has a value for each instance ("Parameter
    /// dependence", Verilog-AMS 2023, 6.3.4). Its value is worked out for each instance:
    /// `is_instance` is set for it, and it has its place in the data of the instance. In
    /// the descriptor it is one of the model, as its declaration says.
    pub follows_instance: bool,
    /// A local parameter (`is_local`) whose value and range read nothing that has a value
    /// for each instance, directly or through what they read: it has one value for the
    /// model and all of its instances, and a parameter of the model that reads it does
    /// not follow the instance. The set-up of the model works it out as it does a
    /// parameter of the model, with its system tasks and ended by its `$fatal`, before
    /// what reads it there; the set-up of each instance works it out again.
    pub of_model_only: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpVar {
    pub unit: String,
    pub description: String,
}
