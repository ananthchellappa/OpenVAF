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
use crate::item_tree::diagnostics::ordinal;
use crate::item_tree::ArrayDims;
use crate::pattern::{self, ShapeError, REPLICATION_COUNT_HELP};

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
    // "This syntax shall not be used for the access, ddt_nature, or idt_nature attributes of
    // a nature, nor any other attribute whose value is not a constant expression."
    // (Verilog-AMS 2023, 5.5.3) `why` says that it is such an attribute, or that a
    // discipline overrides the attribute (3.6.2), which is not supported.
    NatureAttrNotRead { name: Name, why: &'static str },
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
        PathResolveError::NatureAttrNotRead {name, why} => "the attribute '{}' of the nature of a net cannot be read: {}", name, why;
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
            PathResolveError::NatureAttrNotRead { .. } => "failed to resolve path".to_owned(),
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

/// What is wrong with the value that an instantiation assigns to a parameter. An array
/// parameter is assigned an assignment pattern ("Parameter array assignment in an
/// instantiation", Verilog-AMS 2023, 4.2.14) "of the exact size of the parameter array, as
/// determined by its declaration" (3.4.4), and a pattern is the value of nothing else.
#[derive(Debug, PartialEq, Eq, Clone)]
pub enum InstanceParamValueError {
    /// The pattern for the range `range` of an array with `rank` ranges (0 is the first)
    /// has `found` values for `expected` elements. `found` is `None` for a value that is no
    /// pattern where the pattern of that range is expected.
    Size { range: usize, rank: usize, expected: u32, found: Option<u64> },
    /// The count of a replication is no positive integer constant.
    ReplicationCount,
    /// The value of an array with `rank` ranges, whose first one has `expected` elements,
    /// is no assignment pattern.
    NoPattern { expected: u32, rank: usize },
    /// An assignment pattern for a parameter that is no array.
    Pattern,
}

impl InstanceParamValueError {
    /// What is wrong with the value `val` for a parameter with the ranges `dims` (`None`
    /// for a parameter that is no array), `None` if nothing is.
    ///
    /// A pattern in parentheses, however many there are, is no value for a parameter that
    /// is no array either (`.g(('{1.0, 2.0}))`). For an array it is no assignment pattern,
    /// as in the declaration of an array.
    pub(crate) fn of(dims: Option<&ArrayDims>, val: &syntax::ast::Expr) -> Option<Self> {
        use syntax::ast::Expr::{ArrayExpr, ParenExpr};
        match (dims, val) {
            (None, ArrayExpr(_)) => Some(InstanceParamValueError::Pattern),
            (None, ParenExpr(val)) => Self::of(None, &val.expr()?),
            (None, _) => None,
            (Some(dims), ArrayExpr(val)) => match pattern::check_shape(val, &dims.shape()) {
                Ok(()) => None,
                Err(ShapeError::Values { range, expected, found }) => {
                    Some(InstanceParamValueError::Size {
                        range,
                        rank: dims.rank(),
                        expected,
                        found,
                    })
                }
                Err(ShapeError::ReplicationCount) => {
                    Some(InstanceParamValueError::ReplicationCount)
                }
            },
            (Some(dims), _) => Some(InstanceParamValueError::NoPattern {
                expected: dims.shape()[0],
                rank: dims.rank(),
            }),
        }
    }
}

/// The two scopes of a name and of an array with an element that is spelled like it, as a
/// message names them (`module 'top'`, `block 'blk'`, `function 'f'`), and whether the
/// array is the one that is declared in the inner scope.
#[derive(Debug, PartialEq, Eq, Clone)]
pub struct ElementScopes {
    pub name: String,
    pub array: String,
    pub array_inside: bool,
}

#[derive(Debug, PartialEq, Eq, Clone)]
pub enum DefDiagnostic {
    AlreadyDeclared {
        old: ScopeDefItem,
        new: ScopeDefItem,
        name: Name,
    },
    /// The declaration `decl` has a name that is spelled like the element `elem` of the
    /// array `array` of its scope (`\arr[0] ` beside `arr[0:1]`). "Neither the leading
    /// backslash character nor the terminating white space is considered to be part of the
    /// identifier." (Verilog-AMS 2023, 2.8.1): the name is `arr[0]`, and an element of an
    /// array is known here by the name of the array and its index. In front of the array
    /// the name was the element, without a word.
    ///
    /// `decl` can be the first element of an array that has the name itself (`\arr[0]
    /// [0:1]`), and it is an element of the array `decl_array` where the elements of two
    /// arrays are spelled alike (`\c[0] [0:1]` beside `c[0:1][0:1]`). The two are declared
    /// in two scopes where `scopes` says so: the inner one sees the names of the outer one,
    /// and inside it the one that it declares was found for both.
    ElementName {
        decl: ScopeDefItem,
        elem: ScopeDefItem,
        name: Name,
        array: Name,
        decl_array: Option<Name>,
        scopes: Option<ElementScopes>,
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
    /// The value that an instantiation assigns to the parameter `param` is none for it: see
    /// [`InstanceParamValueError`].
    InstanceParamValue {
        ast_id: ErasedAstId,
        instance: Name,
        module: Name,
        param: Name,
        error: InstanceParamValueError,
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

impl DefDiagnostic {
    /// The error of the declaration `decl` whose name `name` is spelled like the element
    /// `elem` of the array `array`, see [`DefDiagnostic::ElementName`]
    pub(super) fn element_name(
        decl: ScopeDefItem,
        elem: ScopeDefItem,
        name: Name,
        array: Name,
        scopes: Option<ElementScopes>,
    ) -> DefDiagnostic {
        DefDiagnostic::ElementName { decl, elem, name, array, decl_array: None, scopes }
    }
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
            DefDiagnostic::ElementName { decl, elem, name, array, decl_array, scopes } => {
                // the declaration of the inner scope has the error
                let array_inside = scopes.as_ref().is_some_and(|scopes| scopes.array_inside);
                let label = |item: &ScopeDefItem, style, message: String| {
                    let range = item.text_range(self.db, self.ast_id_map, self.parse)?;
                    let FileSpan { range, file } = self.parse.to_file_span(range, self.sm);
                    Some(Label { style, file_id: file, range: range.into(), message })
                };
                let (at_name, at_array) = match (decl_array, array_inside) {
                    (Some(_), _) => (
                        format!("has elements that are spelled like elements of '{array}'"),
                        format!("the array '{array}' is declared here"),
                    ),
                    (None, false) => (
                        format!("spelled like an element of '{array}'"),
                        format!("the array '{array}' is declared here"),
                    ),
                    (None, true) => (
                        format!("the name '{name}' is declared here"),
                        format!("an element of '{array}' is spelled like the name '{name}'"),
                    ),
                };
                let (name_style, array_style) = match array_inside {
                    true => (LabelStyle::Secondary, LabelStyle::Primary),
                    false => (LabelStyle::Primary, LabelStyle::Secondary),
                };
                let labels = [label(decl, name_style, at_name), label(elem, array_style, at_array)];
                let what = match decl_array {
                    Some(of) => format!("the element '{name}' of the array '{of}'"),
                    None => format!("the name '{name}'"),
                };
                let (of, declared, sees) = match scopes {
                    Some(ElementScopes { name, array, array_inside }) => {
                        let (inner, outer) =
                            if *array_inside { (array, name) } else { (name, array) };
                        (
                            format!(" of {name}"),
                            array.clone(),
                            format!(", and {inner} sees the names of {outer}"),
                        )
                    }
                    None => (String::new(), "the same scope".to_owned(), String::new()),
                };
                let help = match decl_array {
                    Some(of) => format!(
                        "help: an element of an array is known by the name of the array and its \
                         index: '{name}' is an element of '{of}' and of '{array}'{sees}: rename one of \
                         the two arrays"
                    ),
                    None => format!(
                        "help: an element of an array is known by the name of the array and its \
                         index ('{name}'), which this name is as well{sees}: rename it or the array"
                    ),
                };
                Report::error()
                    .with_message(format!(
                        "{what}{of} is spelled like an element of the array '{array}', which is \
                         declared in {declared}"
                    ))
                    .with_labels(labels.into_iter().flatten().collect())
                    .with_notes(vec![help])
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
            DefDiagnostic::InstanceParamValue { ast_id, instance, module, param, error } => {
                let range = self.ast_id_map.get_syntax(*ast_id).range();
                let span = self.parse.to_file_span(range, self.sm);
                let count = |count: u64, what: &str| match count {
                    1 => format!("1 {what}"),
                    _ => format!("{count} {what}s"),
                };
                let array = format!("the array parameter '{param}' of module '{module}'");
                let exact_size =
                    "help: \"An array assigned to an instance of a module to override \
                                  the default value of an array parameter shall be of the exact \
                                  size of the parameter array, as determined by its \
                                  declaration.\" (Verilog-AMS 2023, 3.4.4)";
                let (message, label, help) = match *error {
                    InstanceParamValueError::Size {
                        rank: 1, expected, found: Some(found), ..
                    } => (
                        format!(
                            "{array} has {} and is assigned {} (instance '{instance}')",
                            count(expected.into(), "element"),
                            count(found, "value")
                        ),
                        format!("expected {}", count(expected.into(), "value")),
                        Some(exact_size),
                    ),
                    InstanceParamValueError::Size {
                        range, expected, found: Some(found), ..
                    } => (
                        format!(
                            "{array} has {} in its {} range and is assigned {} there (instance \
                             '{instance}')",
                            count(expected.into(), "element"),
                            ordinal(range),
                            count(found, "value")
                        ),
                        format!(
                            "expected {} for the {} range",
                            count(expected.into(), "value"),
                            ordinal(range)
                        ),
                        Some(exact_size),
                    ),
                    InstanceParamValueError::Size { range, expected, found: None, .. } => (
                        format!(
                            "a value for an element of the {} range of {array} is not an \
                             assignment pattern (instance '{instance}')",
                            ordinal(range.saturating_sub(1))
                        ),
                        format!(
                            "expected '{{...}} with {} for the {} range",
                            count(expected.into(), "value"),
                            ordinal(range)
                        ),
                        Some(
                            "help: an array parameter with more than one range is assigned a \
                             pattern of patterns, one for each element of its first range: `leaf \
                             #(.c('{'{1.0, 2.0}, '{3.0, 4.0}})) x1(a, b);`",
                        ),
                    ),
                    InstanceParamValueError::ReplicationCount => (
                        format!(
                            "the replication count of the pattern that is assigned to {array} is \
                             not a positive integer constant (instance '{instance}')"
                        ),
                        "'{count{...}} with such a count".to_owned(),
                        Some(REPLICATION_COUNT_HELP),
                    ),
                    InstanceParamValueError::NoPattern { expected, rank } => (
                        format!(
                            "{array} is assigned a value that is not an assignment pattern \
                             (instance '{instance}')"
                        ),
                        format!(
                            "expected '{{...}} with {}",
                            count(expected.into(), if rank == 1 { "value" } else { "pattern" })
                        ),
                        Some(
                            "help: an array parameter of an instance is assigned an assignment \
                             pattern with one value per element, `leaf #(.arr('{1.0, 2.0})) x1(a, \
                             b);`; an array of the module that has the instance is written \
                             element by element, `'{parr[0], parr[1]}`",
                        ),
                    ),
                    InstanceParamValueError::Pattern => (
                        format!(
                            "parameter '{param}' of module '{module}' is not an array and is \
                             assigned an assignment pattern (instance '{instance}')"
                        ),
                        "expected one value".to_owned(),
                        None,
                    ),
                };
                let report = Report::error().with_message(message).with_labels(vec![Label {
                    style: LabelStyle::Primary,
                    file_id: span.file,
                    range: span.range.into(),
                    message: label,
                }]);
                match help {
                    Some(help) => report.with_notes(vec![help.to_owned()]),
                    None => report,
                }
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
