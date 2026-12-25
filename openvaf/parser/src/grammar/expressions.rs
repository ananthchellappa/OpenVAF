use super::*;
use crate::grammar::call::{call, sys_fun_call};
use crate::grammar::paths::{path, PATH_SEGMENT_TS};

pub(super) const EXPR_EXPECTED: &[SyntaxKind] =
    &[T!['('], T!["'{"], T!['{'], SYSFUN, NAME, LITERAL, T![~], T![!], T![+], T![-]];

pub(super) fn expr(p: &mut Parser) -> Option<CompletedMarker> {
    expr_bp(p, 1, false)
}

/// Port actuals additionally allow constant bus part-selects.
pub(super) fn port_expr(p: &mut Parser) -> Option<CompletedMarker> {
    expr_bp(p, 1, true)
}

/// Binding powers of operators for a Pratt parser.
///
/// See <https://www.oilshell.org/blog/2016/11/03.html>
#[rustfmt::skip]
fn current_op(p: &Parser) -> (u8, SyntaxKind) {
    const NOT_AN_OP: (u8, SyntaxKind) = (0, T![@]);
    match p.current() {
        T![?]  => (1,   T![?]),
        T![||]  => (2,   T![||]),
        
        T![&&]  => (3,   T![&&]),
        
        T![|]   => (4,   T![|]),
        
        T![^]   => (5,   T![^]),
        
        T![~^]  => (6,   T![~^]),
        T![^~]  => (6,   T![^~]),
        
        T![&]   => (7,   T![&]),
        
        T![==]  => (8,   T![==]),
        T![!=]  => (8,   T![!=]),

        T![>=]  => (9,   T![>=]),
        T![>]   => (9,   T![>]),
        T![<=]  => (9,   T![<=]),
        T![<]   => (9,   T![<]),
        
        T![<<]   => (10,  T![<<]),
        T![>>]   => (10,  T![>>]),

        T![+]    => (11,  T![+]),
        T![-]    => (11,  T![-]),
        
        T![*]    => (12,  T![*]),
        T![/]    => (12,  T![/]),

        T![%]    => (13, T![%]),

        T![**]   => (14, T![**]),

        _        => NOT_AN_OP
    }
}

// Parses expression with binding power of at least bp.
fn expr_bp(p: &mut Parser, bp: u8, port_actual: bool) -> Option<CompletedMarker> {
    // an expression in an expression: an operand, an argument, an index
    if !p.enter() {
        return None;
    }
    let expr = expr_bp_(p, bp, port_actual);
    p.leave();
    expr
}

fn expr_bp_(p: &mut Parser, bp: u8, port_actual: bool) -> Option<CompletedMarker> {
    let mut lhs = atom_expr(p, port_actual)?;
    // the operators of this chain: no call of the grammar for each, see `enter_operator`
    let mut operators = 0;

    loop {
        let (op_bp, op) = current_op(p);

        if op_bp < bp || !p.enter_operator(operators) {
            break;
        }
        operators += 1;

        if op == T![?] {
            let m = lhs.precede(p);
            p.bump(T![?]);
            // "expression1 ? { attribute_instance } expression2 : expression3" (Verilog-AMS
            // 2023, Syntax 4-1)
            attrs(p, EXPR_RECOVERY_SET);
            expr(p);
            p.expect(T![:]);
            expr(p);
            return Some(m.complete(p, SELECT_EXPR));
        }

        let m = lhs.precede(p);
        p.bump(op);
        // "expression binary_operator { attribute_instance } expression" (A.8.3)
        attrs(p, EXPR_RECOVERY_SET);

        expr_bp(p, op_bp + 1, port_actual);
        lhs = m.complete(p, BIN_EXPR);
    }
    Some(lhs)
}

pub(crate) const EXPR_RECOVERY_SET: TokenSet = TokenSet::new(&[
    T![;],
    T![endmodule],
    T![endfunction],
    T![endnature],
    T![enddiscipline],
    T![endcase],
    T![end],
]);

fn atom_expr(p: &mut Parser, port_actual: bool) -> Option<CompletedMarker> {
    // if let Some(m) = literal(p) {
    //     return Some(m);
    // }

    let done = match p.current() {
        T!['('] => paren_expr(p),
        T!["'{"] | T!['{'] => array_expr_(p, true, port_actual),
        T![~] | T![!] | T![-] | T![+] => {
            let m = p.start();
            p.bump_ts(TokenSet::new(&[T![~], T![!], T![-], T![+]]));
            // "unary_operator { attribute_instance } primary" (A.8.3)
            attrs(p, EXPR_RECOVERY_SET);
            // an operand that begins with a unary operator itself
            if p.enter() {
                atom_expr(p, port_actual);
                p.leave();
            }
            m.complete(p, PREFIX_EXPR)
        }
        IDENT | ROOT_KW => {
            let m = path(p);
            // "analog_function_identifier { attribute_instance } ( analog_expression { ,
            // analog_expression } )" (Syntax 4-6): an attribute instance behind a name is
            // followed by the arguments of a call, and anything else there is an error
            let attr = p.at(T!["(*"]);
            attrs(p, EXPR_RECOVERY_SET);
            if p.at(T!('(')) || attr && p.expect(T!['(']) {
                call(p, m)
            } else if port_actual && p.at_indexed_part_select() {
                // `a[0+:2]`, `a[3-:2]`: a part that is not supported, with its own error
                let m = m.precede(p);
                p.err_brackets(SyntaxError::IndexedPartSelect);
                m.complete(p, PART_SELECT_EXPR)
            } else if p.at(T!['[']) {
                let m = m.precede(p);
                let range = p.start();
                p.bump(T!['[']);
                expr(p);
                if port_actual && p.eat(T![:]) {
                    expr(p);
                    p.expect(T![']']);
                    range.complete(p, RANGE);
                    m.complete(p, PART_SELECT_EXPR)
                } else {
                    p.expect(T![']']);
                    range.abandon(p);
                    // an element of an array with more than one range: `x[i][j]`
                    while p.at(T!['[']) {
                        p.bump(T!['[']);
                        expr(p);
                        p.expect(T![']']);
                    }
                    m.complete(p, BIT_SELECT_EXPR)
                }
            } else {
                let m = m.precede(p);
                m.complete(p, PATH_EXPR)
            }
        }
        SYSFUN => sys_fun_call(p),
        T![<] => port_flow(p),
        INT_NUMBER | BASED_NUMBER | SI_REAL_NUMBER | STD_REAL_NUMBER | STR_LIT | INF_KW => {
            let m = p.start();
            // the size of an integer with a base (`8 'hff`) is a token of its own
            if p.at(INT_NUMBER) && p.nth_at(1, BASED_NUMBER) {
                p.bump_any();
            }
            p.bump_any();
            m.complete(p, LITERAL)
        }
        _ => {
            p.err_recover(p.unexpected_tokens_msg(EXPR_EXPECTED.to_owned()), EXPR_RECOVERY_SET);
            return None;
        }
    };
    Some(done)
}

fn port_flow(p: &mut Parser) -> CompletedMarker {
    let m = p.start();
    p.bump(T![<]);
    if p.at_ts(PATH_SEGMENT_TS) {
        path(p);
    } else {
        let err = p.unexpected_token_msg(IDENT);
        p.err_recover(err, EXPR_RECOVERY_SET);
    }
    // a bit of a bus port: `<a[1]>` ("port_identifier [ constant_expression ]", Verilog-AMS
    // 2023, Syntax 5-3). A second index is parsed as that of a bit-select is, and reported
    // as that one is.
    while p.at(T!['[']) {
        p.bump(T!['[']);
        expr(p);
        p.expect(T![']']);
    }
    p.expect(T![>]);
    m.complete(p, PORT_FLOW)
}

fn paren_expr(p: &mut Parser) -> CompletedMarker {
    let m = p.start();
    p.bump(T!['(']);

    let mut empty = true;
    while !p.at(EOF) && !p.at(T![')']) {
        empty = false;
        // test tuple_attrs
        // const A: (i64, i64) = (1, #[cfg(test)] 2);
        if expr(p).is_none() {
            break;
        }

        if !p.at(T![')']) {
            p.expect(T![,]);
        }
    }
    // an expression stands between the parentheses: `()` has none
    if empty && p.at(T![')']) {
        p.error(p.unexpected_tokens_msg(EXPR_EXPECTED.to_owned()));
    }
    p.expect(T![')']);
    m.complete(p, PAREN_EXPR)
}

/// An assignment pattern: `'{a, b, c}`, or `'{count{a, b}}` where the list in the inner
/// braces stands `count` times (Verilog-AMS 2023, Syntax 4-2:
/// "'{ constant_expression { expression { , expression } } }"). The count and its list
/// are a REPLICATION, the only thing in the pattern; the list is an ARRAY_EXPR that
/// cannot hold a replication itself.
///
/// Without the apostrophe the braces are a concatenation, and with a count in front of
/// inner braces a replication (4.2.13). In a port connection its operands are nets: "a
/// vector net formed as a result of the concatenation operator" (6.5.5), so that a
/// part-select is one of them there, as it is a port connection by itself.
fn array_expr_(p: &mut Parser, replication: bool, port_actual: bool) -> CompletedMarker {
    let m = p.start();
    p.bump_ts(TokenSet::new(&[T!["'{"], T!['{']]));
    let mut first = true;
    while !p.at(EOF) && !p.at(T!['}']) {
        let Some(val) = expr_bp(p, 1, port_actual) else { break };
        if first && replication && p.at(T!['{']) {
            let replication = val.precede(p);
            array_expr_(p, false, port_actual);
            replication.complete(p, REPLICATION);
            break;
        }
        first = false;

        if !p.at(T!['}']) && !p.expect(T![,]) {
            break;
        }
    }
    p.expect(T!['}']);

    m.complete(p, ARRAY_EXPR)
}
