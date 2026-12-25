use super::*;
use crate::grammar::stmts::{STMT_ATTR_RECOVER, STMT_RECOVER, STMT_TS};

const MODULE_ITEM_RECOVERY: TokenSet = DIRECTION_TS.union(TokenSet::new(&[
    NET_TYPE,
    ANALOG_KW,
    INITIAL_KW,
    BRANCH_KW,
    STRING_KW,
    REAL_KW,
    INTEGER_KW,
    PARAMETER_KW,
    LOCALPARAM_KW,
    ENDMODULE_KW,
    EOF,
]));
pub(super) const MODULE_ITEM_OR_ATTR_RECOVERY: TokenSet =
    MODULE_ITEM_RECOVERY.union(TokenSet::unique(T!["(*"]));

pub(crate) fn module(p: &mut Parser, m: Marker) {
    p.bump(T![module]);
    name_r(p, TokenSet::new(&[T!['('], T![;]]));
    if p.at(T!['(']) {
        let m = p.start();
        p.bump(T!['(']);
        module_ports(p);
        m.complete(p, MODULE_PORTS);
    }
    p.expect(T![;]);
    module_items(p);

    p.expect(ENDMODULE_KW);

    m.complete(p, MODULE_DECL);
}

const MODULE_PORTS_RECOVERY: TokenSet = TokenSet::new(&[T![;], T![')'], ENDMODULE_KW, EOF]);

fn module_ports(p: &mut Parser) {
    const PORT_END: TokenSet = MODULE_PORTS_RECOVERY.union(TokenSet::unique(T![,]));
    while !p.at_ts(MODULE_PORTS_RECOVERY) {
        let expected = if p.at(IDENT) || p.at_ts(DIRECTION_TS) || p.at(T!["(*"]) {
            let m = p.start();
            if !eat_name(p) {
                let decl = p.start();
                attrs(p, MODULE_PORTS_RECOVERY.union(DIRECTION_TS));
                // An attribute instance stands in front of the declaration of a port
                // ("{attribute_instance} inout_declaration", Verilog-AMS 2023, A.1.3) and
                // not in front of a name of the list ("list_of_ports ::= ( port { , port } )"):
                // what follows it without a direction is an error, and is read as the list
                // goes on, so that a name stays a port. (Before, the parser ended there.)
                if !p.at_ts(DIRECTION_TS) {
                    p.error(p.unexpected_tokens_msg(vec![T![input], T![output], T![inout]]));
                    decl.abandon(p);
                    m.abandon(p);
                    continue;
                }
                port_decl::<true>(p, decl)
            }
            m.complete(p, MODULE_PORT);
            vec![T![,], T![')']]
        } else {
            vec![IDENT, T![input], T![output], T![inout]]
        };
        // Anything else (e.g. a bit-select `d[0]` or a literal) is not a port: report it
        // once and skip to the next port instead of parsing it as a port declaration.
        if !p.at_ts(PORT_END) {
            let m = p.start();
            p.error(p.unexpected_tokens_msg(expected));
            while !p.at_ts(PORT_END) {
                p.bump_any();
            }
            m.complete(p, ERROR);
        }
        if !p.at(T![')']) {
            p.expect_with(T![,], &[T![,], T![')']]);
        }
    }
    p.expect(T![')']);
}

pub(super) fn alias_parameter_decl(p: &mut Parser, m: Marker) {
    p.bump(ALIASPARAM_KW);
    name_r(p, TokenSet::new(&[T![;], T![=]]));
    p.expect(T![=]);
    if p.at(SYSFUN) {
        let m = p.start();
        p.bump_any();
        m.complete(p, SYS_FUN);
    } else if p.at_ts(paths::PATH_SEGMENT_TS) {
        path(p);
    } else {
        let err = p.unexpected_token_msg(IDENT);
        p.err_recover(err, MODULE_ITEM_OR_ATTR_RECOVERY.union(TokenSet::unique(T![;])));
    }
    // "aliasparam_declaration ::= aliasparam  parameter_identifier = parameter_identifier ;"
    // (Verilog-AMS 2023, Syntax 3-2)
    p.expect(T![;]);
    m.complete(p, ALIAS_PARAM);
}

const DIRECTION_TS: TokenSet = TokenSet::new(&[T![inout], T![output], T![input]]);
const MODULE_PORT_RECOVERY: TokenSet =
    MODULE_PORTS_RECOVERY.union(DIRECTION_TS).union(TokenSet::unique(T!["(*"]));
const NET_RECOVERY: TokenSet = TokenSet::new(&[EOF, ENDMODULE_KW, T![;]]);

fn port_decl<const MODULE_HEAD: bool>(p: &mut Parser, m: Marker) {
    let direction = p.start();
    p.bump_ts(DIRECTION_TS);
    direction.complete(p, DIRECTION);

    //direction and type are both optional since only one is required
    if !p.nth_at_ts(1, MODULE_PORT_RECOVERY.union(TokenSet::unique(T![,]))) {
        eat_name_ref(p);
    }
    p.eat(NET_TYPE);
    if p.at(T!['[']) {
        width_range(p);
    }

    if MODULE_HEAD {
        decl_list(p, T![')'], module_port, MODULE_PORT_RECOVERY);
    } else {
        net_dec_list(p);
    }

    let finished = m.complete(p, PORT_DECL);
    if !MODULE_HEAD {
        let m = finished.precede(p);
        p.eat(T![;]);
        m.complete(p, BODY_PORT_DECL);
    }
}

fn module_port(p: &mut Parser) -> bool {
    name_r(p, MODULE_PORT_RECOVERY.union(TokenSet::unique(T![,])));
    !(p.at(T![,]) && p.nth_at_ts(1, MODULE_PORT_RECOVERY))
}

fn module_items(p: &mut Parser) {
    let mut error_range: Option<CompletedMarker> = None;
    while !p.at_ts(ITEM_RECOVERY_SET.union(TokenSet::unique(ENDMODULE_KW))) {
        let m = p.start();
        attrs(p, MODULE_ITEM_RECOVERY);

        match p.current() {
            ANALOG_KW if p.nth(1) == FUNCTION_KW => func_decl(p, m),
            ANALOG_KW => {
                p.bump(ANALOG_KW);
                p.eat(INITIAL_KW);
                stmt_with_attrs(p);
                m.complete(p, ANALOG_BEHAVIOUR);
            }
            NET_TYPE => {
                net_decl::<true>(p, m);
            }
            IDENT if is_event_decl(p) => {
                event_decl(p, m);
            }
            IDENT if is_genvar_decl(p) => {
                genvar_decl(p, m);
            }
            IDENT if is_instantiation(p) => {
                instantiation(p, m);
            }
            IDENT => {
                net_decl::<false>(p, m);
            }
            PARAMETER_KW | LOCALPARAM_KW => {
                parameter_decl(p, m);
            }
            ALIASPARAM_KW => {
                alias_parameter_decl(p, m);
            }
            BRANCH_KW => {
                branch_decl(p, m);
            }
            INTEGER_KW | REAL_KW | STRING_KW => var_decl(p, m),
            INPUT_KW | OUTPUT_KW | INOUT_KW => port_decl::<false>(p, m),
            _ => {
                error_range = if let Some(error_range) = error_range {
                    m.abandon(p);
                    p.bump_any();
                    while !p.at_ts(MODULE_ITEM_RECOVERY) {
                        p.bump_any();
                    }
                    Some(error_range.undo_completion(p).complete(p, ERROR))
                } else {
                    let err = p.unexpected_tokens_msg(vec![
                        FUNCTION,
                        PORT_DECL,
                        NET_DECL,
                        ANALOG_BEHAVIOUR,
                    ]);
                    p.error(err);
                    p.bump_any();
                    while !p.at_ts(MODULE_ITEM_RECOVERY) {
                        p.bump_any();
                    }
                    Some(m.complete(p, ERROR))
                }
            }
        }
    }
}

fn net_decl<const NET_TYPE_FIRST: bool>(p: &mut Parser, m: Marker) {
    //direction and type ar both optional since only one is required
    if NET_TYPE_FIRST {
        p.bump(NET_TYPE);
        if !p.nth_at_ts(1, TokenSet::new(&[T![,], T![;]])) {
            eat_name_ref(p);
        }
    } else {
        name_ref_r(p, MODULE_ITEM_OR_ATTR_RECOVERY.union(TokenSet::unique(T![;])))
    }

    if p.at(T!['[']) {
        width_range(p);
    }

    net_dec_list(p);
    p.eat(T![;]);
    m.complete(p, NET_DECL);
}

fn net_dec_list(p: &mut Parser) {
    decl_list(p, T![;], decl_name, NET_RECOVERY);
}

/// `event` starts a declaration of named events (`event name (',' name)* ;`) only
/// here: as a module item in front of a name. Everywhere else, and in front of
/// anything else, it is an identifier, as it was before named events (`event e1
/// (a, b);` stays the instantiation of a module).
fn is_event_decl(p: &Parser) -> bool {
    p.at_contextual_kw(EVENT_KW) && p.nth_at(1, IDENT) && !p.nth_at(2, T!['('])
}

fn event_decl(p: &mut Parser, m: Marker) {
    p.bump_contextual_kw(EVENT_KW);
    decl_list(p, T![;], event_name, MODULE_ITEM_OR_ATTR_RECOVERY);
    p.eat(T![;]);
    m.complete(p, EVENT_DECL);
}

/// A range behind the name declares an array of events. It is parsed here and
/// rejected by the validation of the syntax tree.
fn event_name(p: &mut Parser) -> bool {
    name_r(p, TokenSet::new(&[T![,], T![;], T!['[']]));
    if p.at(T!['[']) {
        width_range(p);
    }
    true
}

/// `genvar` starts a declaration of genvars (`genvar name (',' name)* ;`) only here: as
/// a module item in front of a name. Everywhere else it is the reserved word it was,
/// which no source can use as a name.
fn is_genvar_decl(p: &Parser) -> bool {
    p.at_contextual_kw(GENVAR_KW) && p.nth_at(1, IDENT) && !p.nth_at(2, T!['('])
}

fn genvar_decl(p: &mut Parser, m: Marker) {
    p.bump_contextual_kw(GENVAR_KW);
    decl_list(p, T![;], decl_name, MODULE_ITEM_OR_ATTR_RECOVERY);
    p.eat(T![;]);
    m.complete(p, GENVAR_DECL);
}

const FUNCTION_RECOVER: TokenSet = TokenSet::new(&[EOF, ENDMODULE_KW, ENDFUNCTION_KW]);
const FUN_ITEM_TS: TokenSet = TokenSet::new(&[PARAMETER_KW, LOCALPARAM_KW])
    .union(TYPE_TS)
    .union(STMT_RECOVER)
    .union(DIRECTION_TS)
    .union(STMT_TS);
/// The tokens that end an attribute instance in front of an item of a function: those
/// with which an item begins, without the ones with which an attribute or its value
/// begins (a name among them, which [`FUN_ITEM_TS`] has for the statements)
const FUN_ATTR_RECOVER: TokenSet = TokenSet::new(&[PARAMETER_KW, LOCALPARAM_KW])
    .union(TYPE_TS)
    .union(STMT_ATTR_RECOVER)
    .union(DIRECTION_TS)
    .union(FUNCTION_RECOVER);

fn func_decl(p: &mut Parser, m: Marker) {
    p.bump(T![analog]);
    p.bump(T![function]);
    eat_ty(p);
    name_r(p, TokenSet::unique(T![;]));
    p.expect(T![;]);

    while !p.at_ts(FUNCTION_RECOVER) {
        let m = p.start();
        // "{ attribute_instance } real_declaration" (Verilog-AMS 2023, A.2.8), and the
        // same in front of the statement (A.6.4)
        attrs(p, FUN_ATTR_RECOVER);
        if p.at_ts(TYPE_TS) {
            var_decl(p, m)
        } else if p.at_ts(TokenSet::new(&[PARAMETER_KW, LOCALPARAM_KW])) {
            parameter_decl(p, m)
        } else if p.at_ts(DIRECTION_TS) {
            func_arg(p, m);
        } else {
            stmt(p, m, FUN_ITEM_TS, FUNCTION_RECOVER)
        }
    }
    p.expect(ENDFUNCTION_KW);
    m.complete(p, FUNCTION);
}

const FUNC_ARG_RECOVER: TokenSet = TokenSet::new(&[EOF, ENDMODULE_KW]);
/// `input a, b;` or, for arguments that are arrays, `inout [0:1] a;` (Verilog-AMS 2023,
/// 4.7.1: "inout [0:1]a; input [0:1]b; real a[0:1], b[0:1];").
fn func_arg(p: &mut Parser, m: Marker) {
    let direction = p.start();
    p.bump_ts(DIRECTION_TS);
    direction.complete(p, DIRECTION);
    if p.at(T!['[']) {
        width_range(p);
    }

    decl_list(p, T![;], decl_name, FUNC_ARG_RECOVER);
    p.eat(T![;]);
    m.complete(p, FUNCTION_ARG);
}

fn branch_decl(p: &mut Parser, m: Marker) {
    p.bump(BRANCH_KW);
    if !p.at(T!['(']) {
        p.error(p.unexpected_token_msg(T!['(']));
    }
    branch_terminals(p, MODULE_ITEM_OR_ATTR_RECOVERY);
    decl_list(p, T![;], branch_name, MODULE_ITEM_OR_ATTR_RECOVERY);
    p.eat(T![;]);
    m.complete(p, BRANCH_DECL);
}

/// "branch_identifier [ range ]" (Verilog-AMS 2023, Syntax 3-9): a range behind the name
/// of a branch names the elements of a vector branch. Only a name has one behind it. A
/// range has both of its bounds: one that is written as an indexed part select
/// (`br[0+:4]`) is reported as that.
fn branch_name(p: &mut Parser) -> bool {
    let named = p.at(IDENT);
    decl_name(p);
    if named && p.at_indexed_part_select() {
        p.err_brackets(SyntaxError::IndexedPartSelect);
    } else if named && p.at(T!['[']) {
        width_range(p);
    }
    true
}

/// Disambiguates a module-instantiation statement (`module_name [#(...)]
/// instance_name [range] (ports);`) from an ordinary net declaration
/// (`discipline_name name (',' name)* ;`), both of which start with a bare
/// `IDENT`. A `#` right after the first identifier is an unambiguous
/// instantiation marker; otherwise, a second `IDENT` followed by `(` or `[`
/// (instance ports / an instance-array range) means instantiation, while a
/// second `IDENT` followed by `,`/`;` means an (possibly single-net) net
/// declaration.
fn is_instantiation(p: &Parser) -> bool {
    p.nth_at(1, T![#]) || (p.nth_at(1, IDENT) && (p.nth_at(2, T!['(']) || p.nth_at(2, T!['['])))
}

fn instantiation(p: &mut Parser, m: Marker) {
    name_ref_r(p, TokenSet::new(&[T![#], IDENT, T!['(']]));

    if p.at(T![#]) {
        let m = p.start();
        p.bump(T![#]);
        p.expect(T!['(']);
        if !p.at(T![')']) {
            param_assign(p);
            while p.eat(T![,]) {
                param_assign(p);
            }
        }
        p.expect(T![')']);
        m.complete(p, PARAM_OVERRIDES);
    }

    instance_unit(p);
    while p.eat(T![,]) {
        instance_unit(p);
    }
    // "module_instance { , module_instance } ;" (Verilog-AMS 2023, A.4.1)
    p.expect(T![;]);
    m.complete(p, INSTANTIATION);
}

/// "named_parameter_assignment ::= . parameter_identifier ( [ mintypmax_expression ] )
/// | . system_parameter_identifier ( [ constant_expression ] )" (Verilog-AMS 2023, Syntax
/// 6-2). "The parameter expression is optional so the instantiating module can document the
/// existence of a parameter without assigning anything to it. The parentheses are
/// required" (6.3.3).
fn param_assign(p: &mut Parser) {
    let m = p.start();
    if p.eat(T![.]) {
        if p.at(SYSFUN) {
            let m = p.start();
            p.bump_any();
            m.complete(p, SYS_FUN);
        } else {
            name_r(p, TokenSet::unique(T!['(']));
        }
        p.expect(T!['(']);
        if !p.at(T![')']) {
            expr(p);
        }
        p.expect(T![')']);
    } else {
        expr(p);
    }
    m.complete(p, PARAM_ASSIGN);
}

fn instance_unit(p: &mut Parser) {
    let m = p.start();
    name_r(p, TokenSet::new(&[T!['['], T!['(']]));
    if p.at(T!['[']) {
        width_range(p);
    }
    port_conns(p);
    m.complete(p, INSTANCE_UNIT);
}

fn port_conns(p: &mut Parser) {
    let m = p.start();
    p.expect(T!['(']);
    if !p.at(T![')']) {
        port_conn(p);
        while p.eat(T![,]) {
            port_conn(p);
        }
    }
    p.expect(T![')']);
    m.complete(p, PORT_CONNS);
}

/// A single port actual: named (`.p(net)`), positional (`net`), or an empty
/// slot (an open/unconnected port, e.g. the middle of `inst(a, , c)`).
///
/// "ordered_port_connection ::= { attribute_instance } [ expression ]",
/// "named_port_connection ::= { attribute_instance } . port_identifier ( [ expression ] )"
/// (Verilog-AMS 2023, Syntax 2-9): the attribute instances in front of it are read and have
/// no effect.
fn port_conn(p: &mut Parser) {
    let m = p.start();
    attrs(p, super::super::expressions::EXPR_RECOVERY_SET);
    if p.at(T![,]) || p.at(T![')']) {
        // open port: emit an empty PORT_CONN node, don't consume anything
    } else if p.eat(T![.]) {
        name_r(p, TokenSet::unique(T!['(']));
        p.expect(T!['(']);
        if !p.at(T![')']) {
            super::super::expressions::port_expr(p);
        }
        p.expect(T![')']);
    } else {
        super::super::expressions::port_expr(p);
    }
    m.complete(p, PORT_CONN);
}
