//! Between parentheses stands an expression. `(1)` is the 1; `()` where an expression
//! stands is the error of an expression that is missing, as `x = ;` gives it, marked at
//! the parenthesis that closes.

mod sources;

use sources::Sources;
use syntax::ast::{self, ArgListOwner, AstNode};
use syntax::sourcemap::FileSpan;
use syntax::{preprocess, Parse, Preprocess, SourceFile, SyntaxError};
use syntax::{TextRange, TextSize};

/// A module whose analog block is `stmt`
fn module(stmt: &str) -> String {
    format!("module m(a);\ninout a;\nreal x;\ninteger i;\nanalog {stmt}\nendmodule\n")
}

fn parse(text: &str) -> (Parse<SourceFile>, Preprocess) {
    let (sources, file) = Sources::with_file("/parser_parentheses.va", text);
    let preprocess = preprocess(&sources, file);
    (SourceFile::parse(&sources, file, &preprocess), preprocess)
}

/// The errors of the parser for `text`: the message of each and where it is marked
fn errors(text: &str) -> Vec<(String, TextRange)> {
    let (parse, preprocess) = parse(text);
    parse
        .errors()
        .iter()
        .map(|err| {
            let SyntaxError::UnexpectedToken { span, .. } = err else {
                panic!("{err:?} is no error of the parser")
            };
            let FileSpan { range, .. } = parse.to_file_span(*span, &preprocess.sm);
            (err.to_string(), range)
        })
        .collect()
}

/// `(1)` and `((1))` are the literal, in one and in two pairs of parentheses
#[test]
fn value_in_parentheses() {
    for (expr, depth) in [("(1)", 1), ("((1))", 2)] {
        let (parse, _) = parse(&module(&format!("x = {expr};")));
        assert!(parse.errors().is_empty(), "{expr}: {:?}", parse.errors());
        let parens: Vec<_> =
            parse.tree().syntax().descendants().filter_map(ast::ParenExpr::cast).collect();
        assert_eq!(parens.len(), depth, "{expr}");
        for outer in &parens[..depth - 1] {
            assert!(matches!(outer.expr(), Some(ast::Expr::ParenExpr(_))), "{expr}");
        }
        let Some(ast::Expr::Literal(literal)) = parens[depth - 1].expr() else {
            panic!("{expr}: {:?}", parens[depth - 1].expr())
        };
        assert_eq!(literal.syntax().text().to_string(), "1", "{expr}");
    }
}

/// The parentheses of a call without arguments are no expression
#[test]
fn call_without_arguments() {
    let (parse, _) = parse(&module("x = $abstime();"));
    assert!(parse.errors().is_empty(), "{:?}", parse.errors());
    let call = parse.tree().syntax().descendants().find_map(ast::Call::cast).unwrap();
    assert_eq!(call.arg_list().map(|list| list.args().count()), Some(0));
    assert_eq!(parse.tree().syntax().descendants().filter_map(ast::ParenExpr::cast).count(), 0);
}

/// `()` where an expression stands: one error, the one of `x = ;` with the parenthesis for
/// the semicolon, marked at the parenthesis
#[test]
fn empty_parentheses() {
    let missing = errors(&module("x = ;"));
    assert_eq!(missing.len(), 1, "{missing:?}");
    let message = missing[0].0.replace("';'", "')'");
    assert!(message.starts_with("unexpected token ')'; expected '(', "), "{message}");
    for stmt in [
        "x = ();",
        "x = 2*();",
        "x = abs(());",
        "$strobe(());",
        "for (() = 0; i < 2; i = i + 1) x = 1.0;",
        "V(a) : () ;",
        "@(()) x = 1.0;",
    ] {
        let text = module(stmt);
        let closing = TextSize::of(&text[..text.find("()").unwrap()]) + TextSize::from(1);
        let expected = [(message.clone(), TextRange::at(closing, 1.into()))];
        assert_eq!(errors(&text), expected, "{stmt}");
    }
}
