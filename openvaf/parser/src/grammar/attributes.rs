use super::*;
use crate::grammar::expressions::expr;

pub(super) fn attrs(p: &mut Parser, recovery: TokenSet) {
    while p.at(T!["(*"]) {
        attr_list(p, recovery)
    }
}

fn attr_list(p: &mut Parser, recovery: TokenSet) {
    let m = p.start();
    p.bump(T!["(*"]);

    while !p.at_ts(TokenSet::new(&[EOF, T!["*)"]]).union(recovery)) {
        // "Nesting of attribute instances is disallowed." (Verilog-AMS 2023, 2.9): an
        // attribute instance in this one is read as one, and the validation of the syntax
        // tree reports it. (Before, the parser did not get past it.)
        if p.at(T!["(*"]) {
            if p.enter() {
                attr_list(p, recovery);
                p.leave();
            }
            continue;
        }
        attr(p, recovery);

        if !p.at_ts(TokenSet::new(&[T!["*)"], T!["(*"]])) {
            p.expect_with(T![,], &[T![,], T!["*)"]]);
        }
    }

    // "attribute_instance ::= (* attr_spec { , attr_spec } *)" (Verilog-AMS 2023, Syntax
    // 2-4): an instance that is not closed is an error at the token that follows it
    p.expect(T!["*)"]);
    m.complete(p, ATTR_LIST);
}

const ATTR_RECOVERY_SET: TokenSet = TokenSet::new(&[T!["(*"], T!["*)"], T![=], T![,]]);

fn attr(p: &mut Parser, recovery: TokenSet) {
    let m = p.start();

    name_r(p, ATTR_RECOVERY_SET.union(recovery));
    if p.eat(T![=]) {
        expr(p);
    }
    m.complete(p, ATTR);
}
