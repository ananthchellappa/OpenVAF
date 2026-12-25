use super::*;
use crate::grammar::expressions::{EXPR_EXPECTED, EXPR_RECOVERY_SET};
use crate::grammar::paths::{path, PATH_SEGMENT_TS};

pub(super) const STMT_TS: TokenSet = TokenSet::new(&[
    IF_KW,
    WHILE_KW,
    REPEAT_KW,
    BREAK_KW,
    CONTINUE_KW,
    RETURN_KW,
    FOR_KW,
    CASE_KW,
    BEGIN_KW,
    T![;],
    IDENT,
    SYSFUN,
    T![@],
]);
pub(super) const STMT_RECOVER: TokenSet = TokenSet::new(&[EOF, ENDMODULE_KW, T![;]]);

pub(super) const STMT_ATTR_RECOVER: TokenSet = TokenSet::new(&[
    IF_KW,
    WHILE_KW,
    REPEAT_KW,
    BREAK_KW,
    CONTINUE_KW,
    RETURN_KW,
    FOR_KW,
    CASE_KW,
    BEGIN_KW,
    T![;],
])
.union(STMT_RECOVER);

pub(super) fn stmt_with_attrs(p: &mut Parser) {
    let m = p.start();
    attrs(p, STMT_ATTR_RECOVER);
    stmt(p, m, STMT_TS, STMT_RECOVER)
}
pub(super) fn stmt(p: &mut Parser, m: Marker, expected: TokenSet, recover: TokenSet) {
    // a statement in a statement
    if !p.enter() {
        m.abandon(p);
        return;
    }
    match p.current() {
        T![;] => empty_stmt(p, m),
        IF_KW => if_stmt(p, m),
        WHILE_KW => while_stmt(p, m),
        REPEAT_KW => repeat_stmt(p, m),
        BREAK_KW => jump_stmt(p, m, BREAK_KW, BREAK_STMT),
        CONTINUE_KW => jump_stmt(p, m, CONTINUE_KW, CONTINUE_STMT),
        RETURN_KW => return_stmt(p, m),
        FOR_KW => for_stmt(p, m),
        CASE_KW => case_stmt(p, m),
        BEGIN_KW => block_stmt(p, m),
        T![@] => event_stmt(p, m),
        T![->] => trigger_stmt(p, m),
        IDENT | SYSFUN => expr_or_assign_stmt::<true>(p, m),
        _ => {
            m.abandon(p);
            let err = p.unexpected_tokens_msg(expected.iter().collect());
            p.err_recover(err, recover.union(recover));
        }
    }
    p.leave();
}

fn empty_stmt(p: &mut Parser, m: Marker) {
    p.bump(T![;]);
    m.complete(p, EMPTY_STMT);
}

fn expr_or_assign_stmt<const SEMICOLON: bool>(p: &mut Parser, m: Marker) {
    let kind = if assign_or_expr(p) { ASSIGN_STMT } else { EXPR_STMT };

    if SEMICOLON && !p.expect(T![;]) && p.at(T![->]) {
        // `->` is no operator of an expression (`x = a->b;`): what follows it is the
        // rest of this statement, not the trigger of a named event
        let rest = p.start();
        while !p.at_ts(STMT_RECOVER) {
            p.bump_any();
        }
        rest.complete(p, ERROR);
        p.eat(T![;]);
    }
    m.complete(p, kind);
}

fn assign_or_expr(p: &mut Parser) -> bool {
    let m = p.start();
    expr(p);
    if p.eat_ts(TokenSet::new(&[T![<+], T![=], T![:]])) {
        expr(p);
        m.complete(p, ASSIGN);
        true
    } else {
        m.abandon(p);
        false
    }
}

fn event_stmt(p: &mut Parser, m: Marker) {
    p.bump(T![@]);
    if p.at_ts(PATH_SEGMENT_TS) {
        // `@name`: only the name of a named event stands without parentheses
        let event = p.start();
        path(p).precede(p).complete(p, PATH_EXPR);
        event.complete(p, EVENT);
    } else {
        p.expect(T!['(']);
        // events are separated by `or` or `,`
        loop {
            event(p);
            if !(p.eat(OR_KW) || p.eat(T![,])) {
                break;
            }
        }
        p.expect(T![')']);
    }
    stmt_with_attrs(p);
    m.complete(p, EVENT_STMT);
}

/// `-> name;` triggers a named event
fn trigger_stmt(p: &mut Parser, m: Marker) {
    p.bump(T![->]);
    if p.at_ts(PATH_SEGMENT_TS) {
        path(p).precede(p).complete(p, PATH_EXPR);
    } else {
        let err = p.unexpected_token_msg(NAME);
        p.err_recover(err, STMT_RECOVER);
    }
    p.expect(T![;]);
    m.complete(p, TRIGGER_STMT);
}

/// A global event (`initial_step`, `final_step`, optionally with a list of analyses)
/// or an expression (the call of an event function, the name of a named event)
fn event(p: &mut Parser) {
    let m = p.start();
    if p.at_ts(TokenSet::new(&[INITIAL_STEP_KW, FINAL_STEP_KW])) {
        p.bump_any();
        if p.eat(T!['(']) {
            // the end of the file ends the list too: nothing is consumed there
            while !p.at_ts(TokenSet::new(&[T![')'], T![begin], ENDMODULE_KW, EOF])) {
                let mut succ = p.expect(STR_LIT);
                if !p.at(T![')']) {
                    succ |= p.expect_with(T![,], &[T![')'], T![,]]);
                    if !succ {
                        p.bump_any()
                    }
                }
            }
            p.eat(T![')']);
        }
    } else {
        expr(p);
    }
    m.complete(p, EVENT);
}

fn if_stmt(p: &mut Parser, m: Marker) {
    p.bump(IF_KW);
    p.expect(T!['(']);
    expr(p);
    p.expect(T![')']);
    stmt_with_attrs(p);
    if p.eat(ELSE_KW) {
        stmt_with_attrs(p)
    }
    m.complete(p, IF_STMT);
}

fn while_stmt(p: &mut Parser, m: Marker) {
    p.bump(WHILE_KW);
    p.expect(T!['(']);
    expr(p);
    p.expect(T![')']);
    stmt_with_attrs(p);
    m.complete(p, WHILE_STMT);
}

/// `repeat (count) statement`
fn repeat_stmt(p: &mut Parser, m: Marker) {
    p.bump(REPEAT_KW);
    p.expect(T!['(']);
    expr(p);
    p.expect(T![')']);
    stmt_with_attrs(p);
    m.complete(p, REPEAT_STMT);
}

/// `break;` and `continue;` (Verilog-AMS 2023, 5.11)
fn jump_stmt(p: &mut Parser, m: Marker, keyword: SyntaxKind, stmt: SyntaxKind) {
    p.bump(keyword);
    p.expect(T![;]);
    m.complete(p, stmt);
}

/// `return [ expression ] ;` (Verilog-AMS 2023, 5.11)
fn return_stmt(p: &mut Parser, m: Marker) {
    p.bump(RETURN_KW);
    if !p.at(T![;]) {
        expr(p);
    }
    p.expect(T![;]);
    m.complete(p, RETURN_STMT);
}

fn for_stmt(p: &mut Parser, m: Marker) {
    p.bump(FOR_KW);

    p.expect(T!['(']);

    // init. An attribute instance in front of it and of the step is read as in front of a
    // statement: with a name in the set that ends it, one with a name ended at that name.
    let stmt = p.start();
    attrs(p, STMT_ATTR_RECOVER);
    expr_or_assign_stmt::<true>(p, stmt);

    // condition
    expr(p);
    p.expect(T![;]);

    // incr
    let stmt = p.start();
    attrs(p, STMT_ATTR_RECOVER);
    expr_or_assign_stmt::<false>(p, stmt);

    p.expect(T![')']);

    stmt_with_attrs(p);

    m.complete(p, FOR_STMT);
}

const CASE_ITEM_RECOVERY: TokenSet = TokenSet::new(&[EOF, ENDCASE_KW, ENDMODULE_KW]);
fn case_stmt(p: &mut Parser, m: Marker) {
    p.bump(CASE_KW);
    p.expect(T!['(']);
    expr(p);
    p.expect(T![')']);

    while !p.at_ts(CASE_ITEM_RECOVERY) {
        case_item(p)
    }

    p.expect(ENDCASE_KW);

    m.complete(p, CASE_STMT);
}

const CASE_COND_RECOVERY: TokenSet = TokenSet::new(&[ENDCASE_KW, EOF, T![:], ENDMODULE_KW]);

fn case_item(p: &mut Parser) {
    let m = p.start();
    vals_or_default(p);
    stmt_with_attrs(p);
    m.complete(p, CASE);
}

fn vals_or_default(p: &mut Parser) {
    if p.eat(DEFAULT_KW) {
        p.eat(T![:]);
    } else {
        // "analog_expression { , analog_expression } : analog_statement_or_null" (Verilog-AMS
        // 2023, Syntax 5-9): an item that is not the default has a value
        if p.at(T![:]) {
            let mut expected = vec![DEFAULT_KW];
            expected.extend_from_slice(EXPR_EXPECTED);
            p.error(p.unexpected_tokens_msg(expected));
        }
        while !p.at_ts(CASE_COND_RECOVERY) {
            // `expr` reports a token that ends a statement or a block and leaves it where
            // it is: the values end there
            if expr(p).is_none() && p.at_ts(EXPR_RECOVERY_SET) {
                break;
            }
            if !p.at(T![:]) {
                p.expect_with(T![,], &[T![:], T![,]]);
            }
        }
        p.expect(T![:]);
    }
}

const BLOCK_RECOVER: TokenSet = TokenSet::new(&[END_KW, EOF, ENDMODULE_KW]);
const BLOCK_STMT_TS: TokenSet =
    STMT_TS.union(TYPE_TS).union(TokenSet::new(&[PARAMETER_KW, LOCALPARAM_KW]));
const BLOCK_ATTR_RECOVER: TokenSet =
    STMT_ATTR_RECOVER.union(TYPE_TS).union(TokenSet::new(&[PARAMETER_KW, LOCALPARAM_KW]));
fn block_stmt(p: &mut Parser, m: Marker) {
    p.bump(BEGIN_KW);
    if p.at(T![:]) {
        let m = p.start();
        p.bump(T![:]);
        name(p);
        m.complete(p, BLOCK_SCOPE);
    }

    while !p.at_ts(BLOCK_RECOVER) {
        let m = p.start();
        attrs(p, BLOCK_RECOVER.union(BLOCK_ATTR_RECOVER));
        if p.at_ts(TYPE_TS) {
            var_decl(p, m);
        } else if p.at_ts(TokenSet::new(&[PARAMETER_KW, LOCALPARAM_KW])) {
            parameter_decl(p, m);
        } else {
            stmt(p, m, BLOCK_STMT_TS, BLOCK_RECOVER)
        }
    }
    p.expect(END_KW);
    m.complete(p, BLOCK_STMT);
}
