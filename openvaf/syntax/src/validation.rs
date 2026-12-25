use std::ops::Range;

use rowan::{Direction, TextRange};
use tokens::SyntaxKind;
use tokens::SyntaxKind::NET_TYPE;

use crate::ast::{
    self, support, ArgListOwner, BlockItem, ConstraintValue, Expr, FunctionItem, LiteralKind,
    ModulePortKind, ModulePorts, Name, PathSegmentKind,
};
use crate::name::{kw, kw_comp};
use crate::{match_ast, AstNode, AstPtr, SyntaxError, SyntaxNode, SyntaxNodePtr, T};

pub(crate) fn validate(root: &SyntaxNode, errors: &mut Vec<SyntaxError>) {
    for node in root.descendants() {
        match_ast! {
            match node {
                ast::Path(path) => validate_path(path,errors),
                ast::BlockStmt(block) => validate_block(block, errors),
                ast::Function(fun) => validate_function(fun, errors),
                ast::CaseStmt(case) => validate_case(case, errors),
                ast::BranchDecl(decl) => validate_branch_decl(decl, errors),
                ast::DisciplineDecl(decl) => validate_discipline_decl(decl,errors),
                ast::NatureDecl(decl) => validate_nature_decl(decl,errors),
                ast::NatureAttr(attr) => validate_nature_attr(attr,errors),
                ast::Literal(decl) => validate_literal(decl, errors),
                ast::Name(name) => validate_name(name,errors),
                ast::ModuleDecl(module) => validate_module(module,errors),
                ast::ParamDecl(param) => validate_param(param, errors),
                ast::Call(call) => validate_null_args(call, errors),
                ast::AttrList(list) => validate_attr_list(list, errors),
                ast::EventDecl(decl) => validate_event_decl(decl, errors),
                ast::TriggerStmt(trigger) => validate_event_name(trigger.event(), errors),
                ast::Event(event) => {
                    if let Some(Expr::PathExpr(name)) = event.expr() {
                        validate_event_name(Some(name), errors)
                    }
                },
                _ => validate_net_type_token(node,errors)
            }
        }
    }
}

/// "Nesting of attribute instances is disallowed. It shall be illegal to specify the value of
/// an attribute with a constant expression that contains an attribute instance."
/// (Verilog-AMS 2023, 2.9): an attribute instance in another one is reported, once for the
/// outermost of them.
fn validate_attr_list(list: ast::AttrList, errors: &mut Vec<SyntaxError>) {
    let is_list = |it: &SyntaxNode| it.kind() == SyntaxKind::ATTR_LIST;
    if list.syntax().ancestors().skip(1).filter(is_list).count() == 1 {
        errors.push(SyntaxError::NestedAttribute { range: list.syntax().text_range() })
    }
}

fn validate_param(param_decl: ast::ParamDecl, errors: &mut Vec<SyntaxError>) {
    let range_allowed =
        param_decl.ty().map_or(true, |ty| ty.integer_token().is_some() | ty.real_token().is_some());
    if range_allowed {
        return validate_range_bounds(&param_decl, errors);
    }

    for param in param_decl.paras() {
        for constraint in param.constraints() {
            if matches!(constraint.val(), Some(ConstraintValue::Range(_))) {
                if let Some(name) = param.name() {
                    errors.push(SyntaxError::RangeConstraintForNonNumericParameter {
                        param: name.text().to_owned(),
                        range: constraint.syntax().text_range(),
                        ty: param_decl.ty().unwrap().syntax().text_range(),
                    });
                }
            }
        }
    }
}

/// "The first expression in the range shall be numerically smaller than the second
/// expression in the range." (Verilog-AMS 2023, 3.4.2) Two bounds that are numbers, with
/// or without a sign, are compared here: the first one above the second is an error.
/// Equal bounds are left as they were, and so is a bound that is no number (`inf`, a
/// parameter, an expression), whose value is not known here.
fn validate_range_bounds(param_decl: &ast::ParamDecl, errors: &mut Vec<SyntaxError>) {
    let number = |bound: Option<Expr>| bound?.as_constexprval()?.as_real();
    for constraint in param_decl.paras().flat_map(|param| param.constraints()) {
        let Some(ConstraintValue::Range(range)) = constraint.val() else { continue };
        if let (Some(first), Some(second)) = (number(range.start()), number(range.end())) {
            // One number in two spellings (`3n` and `3e-9`) may be two values that differ in
            // the last place: bounds that are as close as that are equal. (A number that is
            // too large is infinite, `1e999`: it is not close to a number that is finite.)
            let close = 8.0 * f64::EPSILON * first.abs().max(second.abs()).min(f64::MAX);
            if first - second > close {
                errors.push(SyntaxError::RangeBoundsReversed { range: range.syntax().text_range() })
            }
        }
    }
}

/// Named events are declared one by one: an array of events is not supported.
fn validate_event_decl(decl: ast::EventDecl, errors: &mut Vec<SyntaxError>) {
    let mut name = None;
    for child in decl.syntax().children() {
        match_ast! {
            match child {
                ast::Name(it) => name = Some(it),
                ast::Range(range) => {
                    if let Some(name) = &name {
                        errors.push(SyntaxError::EventArray {
                            name: name.text().to_owned(),
                            range: range.syntax().text_range(),
                        })
                    }
                },
                _ => ()
            }
        }
    }
}

/// A named event is triggered and waited for by its name in the module that declares
/// it: a hierarchical name is not supported.
fn validate_event_name(name: Option<ast::PathExpr>, errors: &mut Vec<SyntaxError>) {
    if let Some(name) = name.and_then(|name| name.path()) {
        if name.qualifier().is_some() {
            errors.push(SyntaxError::HierarchicalEventName { range: name.syntax().text_range() })
        }
    }
}

fn validate_net_type_token(node: SyntaxNode, errors: &mut Vec<SyntaxError>) {
    if matches!(node.kind(), SyntaxKind::NET_DECL | SyntaxKind::PORT_DECL) {
        if let Some(token) = support::token(&node, NET_TYPE) {
            if token.text() != kw::raw::ground {
                errors.push(SyntaxError::IllegalNetType {
                    found: token.text().to_owned(),
                    range: token.text_range(),
                })
            }
        }
    }
}

fn validate_module(module: ast::ModuleDecl, errors: &mut Vec<SyntaxError>) {
    // A module without a list of ports (`module m;`) has no port, like one with an empty
    // list (`module m();`): of the two forms of a module (Verilog-AMS 2023, Syntax 2-5),
    // "list_of_ports ; { module_item }" has port declarations among its items and
    // "[ list_of_port_declarations ] ; { non_port_module_item }" has none. A port that the
    // body declares is reported in both, for the first one at the name of the module.
    // Such a head is `module m;`: where something else follows the name, the parser has
    // reported the head, and the ports of the body are not looked at.
    let semicolon = |name: &Name| {
        let mut next = name.syntax().siblings_with_tokens(Direction::Next).skip(1);
        next.find(|it| !it.kind().is_trivia()).map_or(false, |it| it.kind() == T![;])
    };
    let (head, ports) = match (module.module_ports(), module.name()) {
        (Some(ports), _) => (ports.syntax().text_range(), validate_module_ports(&ports, errors)),
        (None, Some(name)) if semicolon(&name) => {
            (name.syntax().text_range(), Some((false, Vec::new())))
        }
        (None, _) => return,
    };
    match ports {
        Some((true, _)) => {
            let body_ports: Vec<_> =
                module.body_ports().map(|port| port.syntax().text_range()).collect();
            if !body_ports.is_empty() {
                errors.push(SyntaxError::IllegalBodyPorts { head, body_ports })
            }
        }
        Some((false, names)) => {
            for port in module.body_ports() {
                if let Some(decl) = port.port_decl() {
                    for name in decl.names() {
                        if names.binary_search_by(|locs| locs[0].text().cmp(&name.text())).is_err()
                        {
                            errors.push(SyntaxError::PortNotDeclaredInModule {
                                head,
                                pos: name.syntax().text_range(),
                                name: name.text().to_owned(),
                            })
                        }
                    }
                }
            }
        }
        None => (),
    }
}

fn validate_module_ports(
    ports: &ModulePorts,
    errors: &mut Vec<SyntaxError>,
) -> Option<(bool, Vec<Vec<ast::Name>>)> {
    let mut names: Vec<Vec<ast::Name>> = Vec::new();
    let mut has_decl = false;
    for port in ports.ports() {
        if let ModulePortKind::Name(name) = port.kind() {
            match names.binary_search_by(|locs| locs[0].text().cmp(&name.text())) {
                Ok(pos) => names[pos].push(name.clone()),
                Err(pos) => names.insert(pos, vec![name.clone()]),
            }
        } else {
            has_decl = true
        }
    }

    if !names.is_empty() && has_decl {
        errors.push(SyntaxError::MixedModuleHead { module_ports: AstPtr::new(ports) });
        // Don't lint body ports when the head is ambiguous
        return None;
    }

    for locs in &names {
        if locs.len() == 1 {
            continue;
        }
        let name = locs[0].text().to_owned();
        errors.push(SyntaxError::DuplicatePort {
            pos: locs.iter().map(|it| it.syntax().text_range()).collect(),
            name,
        })
    }

    Some((has_decl, names))
}

fn is_valid_inf_position(s: SyntaxNode) -> bool {
    if s.kind() == SyntaxKind::RANGE {
        return true;
    }
    if s.parent().map_or(false, |parent| parent.kind() == SyntaxKind::RANGE) {
        if let Some(expr) = ast::PrefixExpr::cast(s) {
            if matches!(expr.op_kind(), Some(ast::UnaryOp::Neg) | None) {
                return true;
            }
        }
    }
    false
}

fn validate_nature_attr(attr: ast::NatureAttr, errors: &mut Vec<SyntaxError>) {
    if attr.name().map_or(false, |name| name.text() == "units") {
        if let Some(Expr::Literal(literal)) = attr.val() {
            if !matches!(literal.kind(), LiteralKind::String(_)) {
                errors.push(SyntaxError::UnitsExpectedStringLiteral {
                    range: literal.syntax().text_range(),
                })
            }
        }
    }
}

fn validate_literal(literal: ast::Literal, errors: &mut Vec<SyntaxError>) {
    if literal.kind() == ast::LiteralKind::Inf
        && !literal.syntax.parent().map_or(true, is_valid_inf_position)
    {
        errors.push(SyntaxError::IllegalInfToken { range: literal.syntax().text_range() });
    }
    if let ast::LiteralKind::StdRealNumber(number) = literal.kind() {
        if number.checked_value().is_none() {
            errors.push(SyntaxError::RealExponent { range: literal.syntax().text_range() });
        }
    }
    if let Some(Err(problem)) = literal.based_int() {
        errors.push(SyntaxError::BasedNumber { range: literal.syntax().text_range(), problem });
    }
}

fn validate_path(path: ast::Path, errors: &mut Vec<SyntaxError>) {
    // `x[0].mid`: the element of an array of instances is an instance by itself, with the
    // number that the range of the array gives it, and the nodes of a module are fixed
    // when it is compiled. The range is written with integer numbers, and so is the index:
    // as a decimal number, which is how the flattening reads it, and not with a base.
    if let Some(index) = path.qualifier_index() {
        let based = index.syntax().text().contains_char('\'');
        if based || !matches!(index.as_constexprval(), Some(ast::ConstExprValue::Int(_))) {
            errors.push(SyntaxError::InstanceIndex { range: index.syntax().text_range() })
        }
    }

    // `$root` that is no name by itself (`$root`, `m.$root`), or that stands behind a name
    // (`zz.$root.g`): the place in front of the path is where it could stand
    if path.is_misplaced_root() {
        let behind = path.parent_path().is_some();
        errors.push(SyntaxError::IllegalRootSegment {
            path_segment: path.segment_token().unwrap().text_range(),
            prefix: behind.then(|| path.top_path().syntax().text_range()),
        })
    }
}

fn validate_block(block: ast::BlockStmt, errors: &mut Vec<SyntaxError>) {
    if block.block_scope().is_some() {
        let mut items = block.items();

        let first_stmt = loop {
            match items.next() {
                Some(BlockItem::Stmt(stmt)) => break stmt,
                Some(BlockItem::ParamDecl(_) | BlockItem::VarDecl(_)) => (),
                None => return,
            }
        };

        let misplaced_items: Vec<_> = items
            .filter_map(|item| {
                matches!(item, ast::BlockItem::VarDecl(_) | ast::BlockItem::ParamDecl(_))
                    .then(|| AstPtr::new(&item))
            })
            .collect();

        if !misplaced_items.is_empty() {
            errors.push(SyntaxError::BlockItemsAfterStmt {
                items: misplaced_items,
                first_stmt: first_stmt.syntax().text_range(),
            })
        }
    } else {
        let items: Vec<_> = block
            .items()
            .filter_map(|item| {
                matches!(item, ast::BlockItem::VarDecl(_) | ast::BlockItem::ParamDecl(_))
                    .then(|| AstPtr::new(&item))
            })
            .collect();

        if !items.is_empty() {
            if let Some(begin_token) = block.begin_token() {
                errors.push(SyntaxError::BlockItemsWithoutScope {
                    items,
                    begin_token: begin_token.text_range(),
                })
            }
        }
    }
}

fn validate_function(fun: ast::Function, errors: &mut Vec<SyntaxError>) {
    let mut items = fun.function_items();

    let body = loop {
        match items.next() {
            Some(FunctionItem::Stmt(stmt)) => break stmt,
            None => {
                errors.push(SyntaxError::FunWithoutBody { fun: fun.syntax().text_range() });
                return;
            }
            _ => (),
        }
    };

    let illegal_items: Vec<_> = items
        .clone()
        .filter(|item| !matches!(item, FunctionItem::Stmt(_)))
        .map(|item| AstPtr::new(&item))
        .collect();

    if !illegal_items.is_empty() {
        errors.push(SyntaxError::FunItemsAfterBody {
            items: illegal_items,
            body: body.syntax().text_range(),
        })
    }

    let additional_bodys: Vec<_> = items
        .filter_map(|item| {
            if let FunctionItem::Stmt(stmt) = item {
                Some(stmt.syntax().text_range())
            } else {
                None
            }
        })
        .collect();

    if !additional_bodys.is_empty() {
        errors.push(SyntaxError::MultipleFunBodys { additional_bodys, body: AstPtr::new(&body) })
    }
}

/// "The default statement is optional. Use of multiple default statements in one case
/// statement is illegal." (Verilog-AMS 2023, 5.8.3) One error for the statement, at its
/// second default.
fn validate_case(case: ast::CaseStmt, errors: &mut Vec<SyntaxError>) {
    let mut defaults = case.cases().filter_map(|case| case.default_token());
    if let (Some(first), Some(second)) = (defaults.next(), defaults.next()) {
        errors.push(SyntaxError::SecondDefault {
            first: first.text_range(),
            second: second.text_range(),
        })
    }
}

fn validate_name(name: Name, errors: &mut Vec<SyntaxError>) {
    if let Some(ident) = name.ident_token() {
        let parent = name.syntax().parent();
        let p = parent.as_ref();

        let compat = match ident.text() {
            kw::raw::units if p.map_or(false, |p| p.kind() == SyntaxKind::ATTR) => return,
            kw::raw::units
            | kw::raw::idt_nature
            | kw::raw::ddt_nature
            | kw::raw::abstol
            | kw::raw::access
                if p.map_or(false, |p| p.kind() == SyntaxKind::NATURE_ATTR) =>
            {
                return
            }
            kw::raw::domain | kw::raw::potential | kw::raw::flow
                if p.map_or(false, |p| p.kind() == SyntaxKind::DISCIPLINE_ATTR) =>
            {
                return
            }
            ident if kw::is_reserved(ident) => false,
            ident if kw_comp::is_reserved(ident) => true,
            _ => return,
        };

        errors.push(SyntaxError::ReservedIdentifier {
            src: SyntaxNodePtr::new(name.syntax()),
            compat,
            name: ident.text().to_owned(),
        })
    }
}

fn validate_branch_decl(decl: ast::BranchDecl, errors: &mut Vec<SyntaxError>) {
    if let Some(arg_list) = decl.arg_list() {
        match arg_list.args().count() {
            1 => {
                let arg = arg_list.args().next().unwrap();
                match arg {
                    ast::Expr::PortFlow(_) => (),
                    ast::Expr::PathExpr(path)
                        if path.path().map_or(true, |path| path.qualifier().is_none()) => {}
                    ast::Expr::BitSelectExpr(_) | ast::Expr::PartSelectExpr(_) => (),
                    _ => errors.push(SyntaxError::IllegalBranchNodeExpr {
                        single: true,
                        illegal_nodes: vec![arg.syntax().text_range()],
                    }),
                }
            }
            2 => {
                let arg1 = arg_list.args().next().unwrap();
                let arg2 = arg_list.args().nth(1).unwrap();

                let mut illegal_nodes = Vec::new();

                let is_valid_endpoint = |e: &ast::Expr| {
                    e.as_path().is_some()
                        || matches!(e, ast::Expr::BitSelectExpr(_) | ast::Expr::PartSelectExpr(_))
                };

                if !is_valid_endpoint(&arg1) {
                    illegal_nodes.push(arg1.syntax().text_range())
                }

                if !is_valid_endpoint(&arg2) {
                    illegal_nodes.push(arg2.syntax().text_range())
                }

                if !illegal_nodes.is_empty() {
                    errors.push(SyntaxError::IllegalBranchNodeExpr { single: false, illegal_nodes })
                }
            }
            cnt => errors.push(SyntaxError::IllegalBranchNodeCnt {
                cnt,
                arg_list: arg_list.syntax().text_range(),
            }),
        }
    }
}

/// A null argument (a position of the argument list that is left empty) is an error
/// unless the function takes one there.
fn validate_null_args(call: ast::Call, errors: &mut Vec<SyntaxError>) {
    let (Some(fun), Some(arg_list)) = (call.function_ref(), call.arg_list()) else { return };
    let illegal: Vec<_> = match (nullable_args(&call), call.null_display_args()) {
        // A position behind the last argument of the function is not an argument that
        // must be given: the list is too long, which the check of the argument count
        // reports.
        (Some((nullable, num_args)), _) => arg_list
            .null_args()
            .filter(|(pos, _)| !nullable.contains(pos) && *pos < num_args)
            .collect(),
        // any argument of a display task may be null: it is one space. The string that
        // `$swrite` gives the text stands in front of them and must be given.
        (None, Some(first)) => arg_list.null_args().filter(|(pos, _)| *pos < first).collect(),
        // one comma behind the last argument is ignored
        (None, None) => {
            let zeros = call.takes_null_zeros().then_some(1);
            arg_list.null_args_but_trailing_comma().filter(|(pos, _)| Some(*pos) != zeros).collect()
        }
    };
    for (pos, arg) in illegal {
        errors.push(SyntaxError::IllegalNullArg {
            fun: fun.syntax().text().to_string(),
            pos: pos + 1,
            range: null_arg_range(&arg),
        })
    }
}

/// The positions (counted from 0) of the arguments of `call` that may be null and the
/// number of arguments of its function. `None` if the function takes no null argument.
///
/// Verilog-AMS 2023, Syntax 5-13: only the optional arguments before `enable` of an
/// event function, which is one only as an event of an event expression:
///
/// ```text
/// cross    ( expr [ , dir|null [ , time_tol|null [ , expr_tol|null [ , enable ] ] ] ] )
/// above    ( expr [ , time_tol|null [ , expr_tol|null [ , enable ] ] ] )
/// timer    ( start [ , period|null [ , time_tol|null [ , enable ] ] ] )
/// absdelta ( expr , delta [ , time_tol|null [ , expr_tol|null [ , enable ] ] ] )
/// ```
fn nullable_args(call: &ast::Call) -> Option<(Range<usize>, usize)> {
    let is_event =
        call.syntax().parent().map_or(false, |parent| parent.kind() == SyntaxKind::EVENT);
    let fun = match call.function_ref() {
        Some(ast::FunctionRef::Path(path)) if is_event && path.qualifier().is_none() => {
            path.segment_token()
        }
        _ => None,
    };
    match fun.as_ref().map(|fun| fun.text()) {
        Some(kw::raw::cross) => Some((1..4, 5)),
        Some(kw::raw::above | kw::raw::timer) => Some((1..3, 4)),
        Some(kw::raw::absdelta) => Some((2..4, 5)),
        _ => None,
    }
}

/// The place of a null argument, which has no text of its own: from the `(` or `,`
/// before it to the `,` or `)` behind it.
fn null_arg_range(arg: &SyntaxNode) -> TextRange {
    let separator = |direction| {
        arg.siblings_with_tokens(direction)
            .skip(1)
            .find(|sibling| !sibling.kind().is_trivia())
            .map_or_else(|| arg.text_range(), |separator| separator.text_range())
    };
    separator(Direction::Prev).cover(separator(Direction::Next))
}

fn validate_nature_decl(nature: ast::NatureDecl, errors: &mut Vec<SyntaxError>) {
    if let Some(parent) = nature.parent() {
        check_nature_path(&parent, true, errors)
    }
    for attr in nature.nature_attrs() {
        if let (Some(name), Some(val)) = (attr.name(), attr.val()) {
            let name_text = name.syntax().text();
            if name_text == "ddt_nature" || name_text == "idt_nature" {
                check_nature_ref_attr(&val, false, errors)
            } else if name_text == "access" && val.as_raw_ident().is_none() {
                errors.push(SyntaxError::IllegalAttriubte {
                    attr: "access",
                    expected: "an identifier",
                    range: val.syntax().text_range(),
                })
            }
        }
    }
}

/// A nature reference is a nature identifier. If `slot_allowed` (nature parent) it can also be
/// `discipline.potential` / `discipline.flow`.
fn check_nature_path(path: &ast::Path, slot_allowed: bool, errors: &mut Vec<SyntaxError>) {
    let is_name = |path: &ast::Path| path.segment_kind() == Some(PathSegmentKind::Name);
    let legal = match path.qualifier() {
        None => is_name(path),
        Some(qual) => {
            slot_allowed
                && qual.qualifier().is_none()
                && is_name(&qual)
                && path
                    .segment_token()
                    .map_or(false, |segment| matches!(segment.text(), "potential" | "flow"))
        }
    };
    if !legal {
        errors.push(SyntaxError::IllegalNatureIdent {
            range: path.syntax().text_range(),
            slot_allowed,
        })
    }
}

fn check_nature_ref_attr(val: &Expr, slot_allowed: bool, errors: &mut Vec<SyntaxError>) {
    if let Expr::PathExpr(path) = val {
        if let Some(path) = path.path() {
            check_nature_path(&path, slot_allowed, errors)
        }
    } else if val.syntax().children_with_tokens().all(|t| t.kind() != SyntaxKind::ERROR) {
        errors.push(SyntaxError::IllegalNatureIdent {
            range: val.syntax().text_range(),
            slot_allowed,
        })
    }
}

fn validate_discipline_decl(discipline: ast::DisciplineDecl, errors: &mut Vec<SyntaxError>) {
    for attr in discipline.discipline_attrs() {
        if let Some(name) = attr.name() {
            let is_overwrite = match name.qualifier() {
                Some(qual)
                    if (qual.syntax().text() == "potential" || qual.syntax.text() == "flow")
                        && qual.qualifier().is_none() =>
                {
                    true
                }
                None => false,
                _ => {
                    errors.push(SyntaxError::IllegalDisciplineAttrIdent {
                        range: name.syntax().text_range(),
                    });
                    continue;
                }
            };

            let name_text = name.syntax().text().to_string();
            match &*name_text {
                "domain" | "potential" | "flow" => {
                    if let Some(tok) = attr.eq_token() {
                        errors.push(SyntaxError::SurplusToken {
                            found: T![=],
                            span: tok.text_range(),
                        })
                    }
                }
                _ if attr.eq_token().is_none() => {
                    if let Some(val) = attr.val() {
                        errors.push(SyntaxError::MissingToken {
                            expected: T![=],
                            span: val.syntax().text_range(),
                            expected_at: TextRange::at(name.syntax().text_range().end(), 0.into()),
                        })
                    }
                }
                _ => (),
            }

            if let Some(val) = attr.val() {
                let segment_text = name
                    .segment_token()
                    .map(|segment| segment.text().to_owned())
                    .unwrap_or_default();
                match &*name_text {
                    "potential" | "flow" => check_nature_ref_attr(&val, false, errors),
                    _ if is_overwrite && matches!(&*segment_text, "idt_nature" | "ddt_nature") => {
                        check_nature_ref_attr(&val, false, errors)
                    }

                    "domain" => {
                        let src = val.syntax().text();
                        if src != "continuous" && src != "discrete" {
                            errors.push(SyntaxError::IllegalAttriubte {
                                attr: "domain",
                                expected: "continuous or discrete",
                                range: val.syntax().text_range(),
                            })
                        }
                    }

                    _ => (),
                }
            }
        }
    }
}
