use std::ops::Deref;

use basedb::diagnostics::{Diagnostic, Label, LabelStyle, Report};
use basedb::lints::{self, Lint, LintSrc};
use basedb::{AstIdMap, BaseDB, ErasedAstId, FileId};
use stdx::{impl_display, pretty};
use syntax::name::Name;
use syntax::sourcemap::{FileSpan, SourceMap};
use syntax::{Parse, SourceFile};

use super::{ResolvedPath, ScopeDefItem};
use crate::db::HirDefDB;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PathResolveError {
    NotFound { name: Name },
    NotFoundIn { name: Name, scope: Name },
    ExpectedScope { name: Name, found: ScopeDefItem },
    ExpectedItemKind { name: Name, expected: &'static str, found: ResolvedPath },
    ExpectedNatureAttributeIdent { found: Box<[Name]> },
    // The path starts with the name of a module that is not the module of the path
    OtherModule { module: Name },
    // What a path cannot lead to through an instance: a variable
    NotReached { name: Name, found: ScopeDefItem, instance: Name },
    // "parameter declaration statements shall not make out-of-module references"
    // (Verilog-AMS 2023, 6.7.1)
    ParamDeclOutOfModule { instance: Name },
    // "$param_given ( module_parameter_identifier )", "$port_connected (
    // port_scalar_expression )" (Verilog-AMS 2023, Syntax 9-14): the hierarchy detection
    // functions say how the module of the statement was instantiated
    DetectionOfInstance { function: &'static str, instance: Name },
    // The name of an array of instances without an index: the array is no item of the
    // module, its elements are (`element` is the first one)
    ArrayOfInstances { name: Name, element: Name },
    // An index that the array of instances `array` has no element for: `elements` says
    // which ones it has
    NoElement { name: Name, array: Name, elements: String },
}

impl_display! {
    match PathResolveError{
        PathResolveError::NotFound {name} => "'{}' was not found in the current scope", name;
        PathResolveError::NotFoundIn {name, scope} => "'{}' was not found in '{}'", name, scope;
        PathResolveError::ExpectedScope {name, found} => "expected a scope but found {} '{}'", found.item_kind(), name;
        PathResolveError::ExpectedItemKind{name, expected, found} => "expected {} but found {} '{}'", expected, found, name;
        PathResolveError::ExpectedNatureAttributeIdent{found} => "expected a nature attribute identifier found path {}",  pretty::List::path(found.deref());
        PathResolveError::OtherModule {module} => "path into the module '{}': the paths of a module lead into itself and into its instances", module;
        PathResolveError::NotReached {name, found, instance} => "{} '{}' cannot be reached through the instance '{}'", found.item_kind(), name, instance;
        PathResolveError::ParamDeclOutOfModule {instance} => "the declaration of a parameter refers into the instance '{}'", instance;
        PathResolveError::DetectionOfInstance {function, instance} => "the argument of {} leads into the instance '{}': the function says how the module itself was instantiated", function, instance;
        PathResolveError::ArrayOfInstances {name, element} => "'{}' is an array of instances: a path names one of them ('{}')", name, element;
        PathResolveError::NoElement {name, array, elements} => "'{}' is no element of the array of instances '{}', {}", name, array, elements;
    }
}

impl PathResolveError {
    pub fn message(&self) -> String {
        match self {
            PathResolveError::NotFound { .. } | PathResolveError::NotFoundIn { .. } => {
                "not found".to_owned()
            }
            PathResolveError::ExpectedScope { .. }
            | PathResolveError::ExpectedNatureAttributeIdent { .. } => {
                "failed to resolve path".to_owned()
            }
            PathResolveError::ExpectedItemKind { expected, .. } => format!("expected {}", expected),
            PathResolveError::OtherModule { .. } => "not an instance".to_owned(),
            PathResolveError::NotReached { .. } => {
                "only nets, branches, parameters and analog functions can".to_owned()
            }
            PathResolveError::ParamDeclOutOfModule { .. } => "out-of-module reference".to_owned(),
            PathResolveError::DetectionOfInstance { .. } => {
                "a parameter or a port of this module is expected".to_owned()
            }
            PathResolveError::ArrayOfInstances { .. } => "without an index".to_owned(),
            PathResolveError::NoElement { .. } => "no element".to_owned(),
        }
    }
}

#[derive(Debug, PartialEq, Eq, Clone)]
pub enum DefDiagnostic {
    AlreadyDeclared {
        old: ScopeDefItem,
        new: ScopeDefItem,
        name: Name,
    },
    /// A module instantiation (`resistor r1(...)`) referenced a module name
    /// that doesn't exist anywhere at the top level of this file.
    UnknownInstantiatedModule {
        ast_id: ErasedAstId,
        module: Name,
    },
    /// A list of port connections by order is longer than the list of ports in the header
    /// of the instantiated module. A shorter one is none: "When a module is instantiated,
    /// all of its ports need not be connected." (Verilog-AMS 2023, 6.5.6)
    TooManyInstancePorts {
        ast_id: ErasedAstId,
        instance: Name,
        module: Name,
        expected: usize,
        found: usize,
    },
    /// A named port connection (`.p(net)`) named a port that the
    /// instantiated module doesn't declare.
    UnknownInstancePort {
        ast_id: ErasedAstId,
        instance: Name,
        module: Name,
        port: Name,
    },
    /// A list of port connections names a port twice (`.p(a), .p(b)`)
    InstancePortConnectedTwice {
        ast_id: ErasedAstId,
        instance: Name,
        module: Name,
        port: Name,
    },
    /// "The two types of module port connections can not be mixed; connections to the
    /// ports of a particular module instance shall be all by order or all by name."
    /// (Verilog-AMS 2023, 6.5.5)
    MixedInstancePorts {
        ast_id: ErasedAstId,
        instance: Name,
        module: Name,
    },
    /// A named parameter override (`#(.r(1e3))`) named a parameter that the
    /// instantiated module doesn't declare.
    UnknownInstanceParam {
        ast_id: ErasedAstId,
        instance: Name,
        module: Name,
        param: Name,
    },
    /// A named parameter override (`#(.twice(5m))`) names a local parameter of the
    /// instantiated module, which "cannot directly be modified [...] by the ordered or named
    /// parameter value assignment" (Verilog-AMS 2023, 3.4.5).
    LocalInstanceParam {
        ast_id: ErasedAstId,
        instance: Name,
        module: Name,
        param: Name,
    },
    /// "list_of_parameter_assignments ::= ordered_parameter_assignment { ,
    /// ordered_parameter_assignment } | named_parameter_assignment { ,
    /// named_parameter_assignment }" (Verilog-AMS 2023, Syntax 6-2): the assignments of an
    /// instantiation are all by order or all by name.
    MixedInstanceParams {
        ast_id: ErasedAstId,
        instance: Name,
        module: Name,
    },
    /// "Once a parameter is assigned a value, there shall not be another assignment to this
    /// parameter name." (Verilog-AMS 2023, 6.3.3) "When overriding parameters, it shall be
    /// an error to specify an override for a parameter by its original name and one or more
    /// aliases, or by more than one alias" (3.4.7). `first` and `second` are the names as
    /// they are written: that of the parameter or one of its aliases.
    InstanceParamAssignedTwice {
        ast_id: ErasedAstId,
        instance: Name,
        module: Name,
        param: Name,
        first: Name,
        second: Name,
    },
    /// `#(.$mfactor(2))`, or the same by an alias of the hierarchical system parameter
    /// (Verilog-AMS 2023, 6.3.6): not supported.
    InstanceSystemParam {
        ast_id: ErasedAstId,
        instance: Name,
        param: Name,
        alias: Option<Name>,
    },
    /// A positional parameter-override list is longer than the number of
    /// parameters the instantiated module declares.
    TooManyInstanceParams {
        ast_id: ErasedAstId,
        instance: Name,
        module: Name,
        expected: usize,
        found: usize,
    },
    /// Module instantiation forms a cycle (directly or transitively
    /// instantiates itself), which isn't a physically meaningful circuit
    /// and can't be flattened.
    CyclicInstantiation {
        ast_id: ErasedAstId,
        module: Name,
    },
    /// A top-level module's name collides with one of ngspice's built-in
    /// native SPICE device type names (e.g. `resistor`, case-insensitive).
    /// `.model <name> <this module>` then silently binds to ngspice's
    /// built-in device instead of the OSDI one -- a real, easy-to-hit
    /// footgun once a module is meant to be `.model`-able directly (rather
    /// than only reached through `instantiate`), so it's a lint
    /// (`reserved_module_name`, allowed by default and enabled with
    /// `--warn reserved_module_name`) rather than a hard error:
    /// nothing is actually wrong with the Verilog-A itself.
    ReservedModuleName {
        ast_id: ErasedAstId,
        module: Name,
        builtin: &'static str,
    },
}

pub struct DefDiagnosticWrapped<'a> {
    pub db: &'a dyn HirDefDB,
    pub diag: &'a DefDiagnostic,
    pub parse: &'a Parse<SourceFile>,
    pub sm: &'a SourceMap,
    pub ast_id_map: &'a AstIdMap,
}

impl Diagnostic for DefDiagnosticWrapped<'_> {
    fn build_report(&self, _root_file: FileId, _db: &dyn BaseDB) -> Report {
        match self.diag {
            DefDiagnostic::AlreadyDeclared { old, new, name } => {
                let FileSpan { range, file } = self.parse.to_file_span(
                    new.text_range(self.db, self.ast_id_map, self.parse).unwrap(),
                    self.sm,
                );

                let mut labels = vec![Label {
                    style: LabelStyle::Primary,
                    file_id: file,
                    range: range.into(),
                    message: "already declared in this scope".to_owned(),
                }];

                if let Some(def) = old.text_range(self.db, self.ast_id_map, self.parse) {
                    let FileSpan { range, file } = self.parse.to_file_span(def, self.sm);
                    labels.push(Label {
                        style: LabelStyle::Secondary,
                        file_id: file,
                        range: range.into(),
                        message: format!("help '{}' was first declared here", name),
                    })
                }
                Report::error()
                    .with_message(format!("'{}' was already declared in this scope", name))
                    .with_labels(labels)
            }
            DefDiagnostic::UnknownInstantiatedModule { ast_id, module } => {
                let range = self.ast_id_map.get_syntax(*ast_id).range();
                let span = self.parse.to_file_span(range, self.sm);
                Report::error().with_message(format!("unknown module '{module}'")).with_labels(
                    vec![Label {
                        style: LabelStyle::Primary,
                        file_id: span.file,
                        range: span.range.into(),
                        message: format!("no module named '{module}' was found in this file"),
                    }],
                )
            }
            DefDiagnostic::TooManyInstancePorts { ast_id, instance, module, expected, found } => {
                let range = self.ast_id_map.get_syntax(*ast_id).range();
                let span = self.parse.to_file_span(range, self.sm);
                Report::error()
                    .with_message(format!(
                        "instance '{instance}' of module '{module}' has {found} port \
                         connection(s), but '{module}' only declares {expected} port(s)"
                    ))
                    .with_labels(vec![Label {
                        style: LabelStyle::Primary,
                        file_id: span.file,
                        range: span.range.into(),
                        message: "too many port connections".to_owned(),
                    }])
            }
            DefDiagnostic::InstancePortConnectedTwice { ast_id, instance, module, port } => {
                let range = self.ast_id_map.get_syntax(*ast_id).range();
                let span = self.parse.to_file_span(range, self.sm);
                Report::error()
                    .with_message(format!(
                        "port '{port}' of module '{module}' is connected more than once \
                         (instance '{instance}')"
                    ))
                    .with_labels(vec![Label {
                        style: LabelStyle::Primary,
                        file_id: span.file,
                        range: span.range.into(),
                        message: format!("'{port}' is named by more than one connection"),
                    }])
            }
            DefDiagnostic::MixedInstancePorts { ast_id, instance, module } => {
                let range = self.ast_id_map.get_syntax(*ast_id).range();
                let span = self.parse.to_file_span(range, self.sm);
                Report::error()
                    .with_message(format!(
                        "instance '{instance}' of module '{module}' connects its ports by \
                         order and by name"
                    ))
                    .with_labels(vec![Label {
                        style: LabelStyle::Primary,
                        file_id: span.file,
                        range: span.range.into(),
                        message: "some connections are by order, some by name".to_owned(),
                    }])
                    .with_notes(vec![
                        "help: the connections to the ports of an instance are all by order, \
                         leaf x1(a, b);, or all by name, leaf x1(.p(a), .n(b));"
                            .to_owned(),
                    ])
            }
            DefDiagnostic::UnknownInstancePort { ast_id, instance, module, port } => {
                let range = self.ast_id_map.get_syntax(*ast_id).range();
                let span = self.parse.to_file_span(range, self.sm);
                Report::error()
                    .with_message(format!(
                        "module '{module}' has no port named '{port}' (instance '{instance}')"
                    ))
                    .with_labels(vec![Label {
                        style: LabelStyle::Primary,
                        file_id: span.file,
                        range: span.range.into(),
                        message: format!("'{port}' is not a port of '{module}'"),
                    }])
            }
            DefDiagnostic::UnknownInstanceParam { ast_id, instance, module, param } => {
                let range = self.ast_id_map.get_syntax(*ast_id).range();
                let span = self.parse.to_file_span(range, self.sm);
                Report::error()
                    .with_message(format!(
                        "module '{module}' has no parameter named '{param}' (instance '{instance}')"
                    ))
                    .with_labels(vec![Label {
                        style: LabelStyle::Primary,
                        file_id: span.file,
                        range: span.range.into(),
                        message: format!("'{param}' is not a parameter of '{module}'"),
                    }])
            }
            DefDiagnostic::LocalInstanceParam { ast_id, instance, module, param } => {
                let range = self.ast_id_map.get_syntax(*ast_id).range();
                let span = self.parse.to_file_span(range, self.sm);
                Report::error()
                    .with_message(format!(
                        "'{param}' is a local parameter of module '{module}' and cannot be set \
                         (instance '{instance}')"
                    ))
                    .with_labels(vec![Label {
                        style: LabelStyle::Primary,
                        file_id: span.file,
                        range: span.range.into(),
                        message: format!("the value of '{param}' is that of its declaration"),
                    }])
            }
            DefDiagnostic::MixedInstanceParams { ast_id, instance, module } => {
                let range = self.ast_id_map.get_syntax(*ast_id).range();
                let span = self.parse.to_file_span(range, self.sm);
                Report::error()
                    .with_message(format!(
                        "instance '{instance}' of module '{module}' assigns its parameters by \
                         order and by name"
                    ))
                    .with_labels(vec![Label {
                        style: LabelStyle::Primary,
                        file_id: span.file,
                        range: span.range.into(),
                        message: "some assignments are by order, some by name".to_owned(),
                    }])
                    .with_notes(vec![
                        "help: the parameters of an instance are assigned all by order, \
                         leaf #(1m, 2m) x1(a, b);, or all by name, leaf #(.g(1m), .h(2m)) x1(a, b);"
                            .to_owned(),
                    ])
            }
            DefDiagnostic::InstanceParamAssignedTwice {
                ast_id,
                instance,
                module,
                param,
                first,
                second,
            } => {
                let range = self.ast_id_map.get_syntax(*ast_id).range();
                let span = self.parse.to_file_span(range, self.sm);
                let names = match (first == param, second == param) {
                    (true, true) => String::new(),
                    (true, false) => format!(": as '{param}' and by its alias '{second}'"),
                    (false, true) => format!(": as '{param}' and by its alias '{first}'"),
                    (false, false) if first == second => format!(": by its alias '{first}'"),
                    (false, false) => format!(": by its aliases '{first}' and '{second}'"),
                };
                Report::error()
                    .with_message(format!(
                        "parameter '{param}' of module '{module}' is assigned more than once \
                         (instance '{instance}'){names}"
                    ))
                    .with_labels(vec![Label {
                        style: LabelStyle::Primary,
                        file_id: span.file,
                        range: span.range.into(),
                        message: format!("'{param}' is assigned by more than one assignment"),
                    }])
            }
            DefDiagnostic::InstanceSystemParam { ast_id, instance, param, alias } => {
                let range = self.ast_id_map.get_syntax(*ast_id).range();
                let span = self.parse.to_file_span(range, self.sm);
                let by = match alias {
                    Some(alias) => format!(", by its alias '{alias}'"),
                    None => String::new(),
                };
                Report::error()
                    .with_message(format!(
                        "the hierarchical system parameter '{param}' of an instance cannot be \
                         set (instance '{instance}'{by})"
                    ))
                    .with_labels(vec![Label {
                        style: LabelStyle::Primary,
                        file_id: span.file,
                        range: span.range.into(),
                        message: "not supported".to_owned(),
                    }])
                    .with_notes(vec![format!(
                        "note: an instance has the '{param}' of the module that it is in"
                    )])
            }
            DefDiagnostic::TooManyInstanceParams { ast_id, instance, module, expected, found } => {
                let range = self.ast_id_map.get_syntax(*ast_id).range();
                let span = self.parse.to_file_span(range, self.sm);
                Report::error()
                    .with_message(format!(
                        "instance '{instance}' of module '{module}' has {found} positional \
                         parameter override(s), but '{module}' only declares {expected}"
                    ))
                    .with_labels(vec![Label {
                        style: LabelStyle::Primary,
                        file_id: span.file,
                        range: span.range.into(),
                        message: "too many positional parameter overrides".to_owned(),
                    }])
            }
            DefDiagnostic::CyclicInstantiation { ast_id, module } => {
                let range = self.ast_id_map.get_syntax(*ast_id).range();
                let span = self.parse.to_file_span(range, self.sm);
                Report::error()
                    .with_message(format!(
                        "module '{module}' instantiates itself (directly or transitively)"
                    ))
                    .with_labels(vec![Label {
                        style: LabelStyle::Primary,
                        file_id: span.file,
                        range: span.range.into(),
                        message: "this instantiation creates a cycle".to_owned(),
                    }])
                    .with_notes(vec![
                        "help: a module cannot instantiate itself, directly or through a chain \
                         of other modules, since there would be no way to flatten it into a \
                         finite circuit"
                            .to_owned(),
                    ])
            }
            DefDiagnostic::ReservedModuleName { ast_id, module, builtin } => {
                let range = self.ast_id_map.get_syntax(*ast_id).range();
                let span = self.parse.to_file_span(range, self.sm);
                Report::warning()
                    .with_message(format!(
                        "module name '{module}' collides with ngspice's built-in '{builtin}' device"
                    ))
                    .with_labels(vec![Label {
                        style: LabelStyle::Primary,
                        file_id: span.file,
                        range: span.range.into(),
                        message: format!("'{module}' matches a built-in ngspice device name"),
                    }])
                    .with_notes(vec![format!(
                        "help: `.model <name> {module}` in a SPICE netlist may silently bind to \
                         ngspice's built-in '{builtin}' device instead of this OSDI module; \
                         rename '{module}' to something that doesn't collide, or only ever \
                         reach it via Verilog-A `instantiate`, never `.model` directly"
                    )])
            }
        }
    }

    fn lint(&self, _root_file: FileId, _db: &dyn BaseDB) -> Option<(Lint, LintSrc)> {
        match *self.diag {
            DefDiagnostic::ReservedModuleName { ast_id, .. } => {
                Some((lints::builtin::reserved_module_name, LintSrc::item(ast_id)))
            }
            _ => None,
        }
    }
}
