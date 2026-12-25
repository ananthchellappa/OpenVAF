//! A module of very many statements is parsed like a small one: the standard has no limit
//! of the size of a module.
//!
//! The parser counts its looks at the tokens, to stop a loop of the grammar that makes no
//! progress, and sets the count back at each token that it consumes: the limit of ten
//! million looks is one of the looks without progress, not of the text. Each of the three
//! texts here, 2.4 to 2.9 megabytes, takes more looks than that in all.

mod sources;

use sources::Sources;
use syntax::ast::{self, AstNode};
use syntax::{preprocess, SourceFile};

/// A module whose analog block is `count` times the statement `stmt`: no error, and the
/// block has every statement
fn check(stmt: &str, count: usize) {
    let mut text = String::from("module m(a, b);\ninout a, b;\nreal x;\nanalog begin\n");
    for _ in 0..count {
        text.push_str(stmt);
        text.push('\n');
    }
    text.push_str("end\nendmodule\n");
    let (sources, file) = Sources::with_file("/parser_many_statements.va", &text);
    let preprocess = preprocess(&sources, file);
    let parse = SourceFile::parse(&sources, file, &preprocess);
    assert!(parse.errors().is_empty(), "{stmt}: {:?}", parse.errors().first());
    let block = parse.tree().syntax().descendants().find_map(ast::BlockStmt::cast).unwrap();
    assert_eq!(block.items().count(), count, "{stmt}");
}

/// 24 looks a statement: the limit was reached at 417,187 of them
#[test]
fn assignments() {
    if stdx::skip_slow_tests() {
        return;
    }
    check("x = 1;", 430_000);
}

/// 96 looks a statement: the limit was reached at 104,375 of them
#[test]
fn assignments_in_parentheses() {
    if stdx::skip_slow_tests() {
        return;
    }
    check("x = ((((((((1))))))));", 110_000);
}

/// About 119 looks a statement: the limit was reached at 84,687 of them
#[test]
fn contributions() {
    if stdx::skip_slow_tests() {
        return;
    }
    check("I(a, b) <+ exp(V(a, b)) * 1.0e-12;", 90_000);
}
