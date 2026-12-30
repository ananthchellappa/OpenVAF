/*
 *  ******************************************************************************************
 *  Copyright (c) 2021 Pascal Kuthe. This file is part of the frontend project.
 *  It is subject to the license terms in the LICENSE file found in the top-level directory
 *  of this distribution and at  https://gitlab.com/DSPOM/OpenVAF/blob/master/LICENSE.
 *  No part of frontend, including this file, may be copied, modified, propagated, or
 *  distributed except according to the terms contained in the LICENSE file.
 *  *****************************************************************************************
 */

use text_size::TextRange;
use tokens::parser::SyntaxKind;
// use tracing::{debug, trace, trace_span};
use typed_index_collections::TiVec;

use crate::diagnostics::PreprocessorDiagnostic::{self, UnexpectedEof};
use crate::parser::{CompilerDirective, FullTokenIdx, LineDirective, Parser, PreprocessorToken};
use crate::processor::{
    Level, Macro, MacroArg, MacroCall, Nesting, ParsedToken, ParsedTokenKind, Processor,
};
use crate::sourcemap::CtxSpan;
use crate::Diagnostics;

/// A level of the nesting begins at the token that `p` stands at ([`Nesting::enter`]).
///
/// A function of its own: the functions that read a level call themselves once for each
/// level, and what the count needs (the place of the token) does not stand in their
/// frames.
fn enter(p: &Parser<'_, '_>, err: &mut Diagnostics, nesting: &mut Nesting, level: Level) -> bool {
    nesting.enter(level, p.current_span(), err)
}

/// A conditional up to its `` `endif ``. `p` stands at its `` `ifdef `` or `` `ifndef ``
/// (`inverted`).
pub(crate) fn parse_condition<'a>(
    p: &mut Parser<'a, '_>,
    err: &mut Diagnostics,
    processor: &mut Processor<'a>,
    mut inverted: bool,
) {
    // let tspan = trace_span!("parsing macro condition");
    // let _tspan = tspan.enter();

    // The conditional is a level of the nesting: a conditional in the text that is read
    // of it is read by this function again
    if !enter(p, err, &mut processor.nesting, Level::Conditional) {
        return;
    }
    p.bump();
    loop {
        let name = p.current_text();

        let elsif = if p.expect(PreprocessorToken::SimpleIdent, "an identifier", err) {
            // trace!(name = name, "condition");
            if processor.is_macro_defined(name) != inverted {
                parse_if_body::<true, false>(p, err, processor, false) // condition is true
            } else {
                parse_if_body::<false, true>(p, err, processor, false) // condition is false. find an else or endif
            }
        } else {
            // Just try to skip to the end of the if
            parse_if_body::<false, false>(p, err, processor, false)
        };
        // An `elsif behind the parts that were skipped was passed: its condition is read as
        // that of the `ifdef was. However many of them follow one another, they are read
        // here one after the other, and are no nesting.
        if !elsif {
            break;
        }
        inverted = false;
    }
    processor.nesting.leave(Level::Conditional);
}

// `after_else`: the `else of this conditional was passed. A conditional has one, and no
// `elsif behind it: such a directive is an error, and its text is skipped as it was.
//
// Returns whether it has stopped behind an `elsif of this conditional whose condition is
// to be read (`CONSIDER_ELSE`): the caller reads it. Otherwise the conditional has ended,
// or the file, or the nesting has passed its limit.
fn parse_if_body<'a, const PROCESS: bool, const CONSIDER_ELSE: bool>(
    p: &mut Parser<'a, '_>,
    err: &mut Diagnostics,
    processor: &mut Processor<'a>,
    mut after_else: bool,
) -> bool {
    // The conditionals that are open in a part that is skipped, and whether the `else of
    // each was passed: what is skipped is read for its conditionals, as it is for an
    // `ifdef without its `endif. They are kept in this list and are no levels of the
    // nesting: however deep they stand in one another, this loop reads them.
    let mut inner: Vec<bool> = Vec::new();
    loop {
        match p.current() {
            PreprocessorToken::CompilerDirective => match p.compiler_directive() {
                CompilerDirective::IfDef | CompilerDirective::IfNotDef if !PROCESS => {
                    inner.push(false)
                }

                CompilerDirective::EndIf if inner.is_empty() => {
                    p.bump();
                    break;
                }

                // the part that was processed ends here: the directive is read again,
                // as one of a part that is skipped
                CompilerDirective::Else | CompilerDirective::ElseIf if PROCESS => {
                    parse_if_body::<false, false>(p, err, processor, after_else);
                    return false;
                }

                directive @ (CompilerDirective::Else | CompilerDirective::ElseIf) => {
                    let own = inner.is_empty();
                    let after_else = inner.last_mut().unwrap_or(&mut after_else);
                    if *after_else {
                        err.push(PreprocessorDiagnostic::DirectiveAfterElse {
                            name: p.current_text().to_owned(),
                            span: p.current_span(),
                        });
                    } else if directive == CompilerDirective::Else {
                        *after_else = true;
                        if CONSIDER_ELSE && own {
                            p.bump();
                            parse_if_body::<true, false>(p, err, processor, true);
                            break;
                        }
                    } else if CONSIDER_ELSE && own {
                        p.bump();
                        return true;
                    }
                }

                CompilerDirective::EndIf => {
                    inner.pop();
                }
                _ => (),
            },
            PreprocessorToken::Eof => {
                err.push(UnexpectedEof { expected: "`endif", span: p.current_span() });
                break;
            }
            _ => (),
        }

        if PROCESS {
            processor.process_token(p, err);
            if processor.nesting.passed() {
                break;
            }
        } else {
            // ignore tokens
            p.bump()
        }
    }
    false
}

pub(crate) fn parse_include<'a>(
    p: &mut Parser<'a, '_>,
    err: &mut Diagnostics,
) -> Option<(&'a str, TextRange)> {
    // let tspan = trace_span!("parsing `include");
    // let _tspan = tspan.enter();

    let start = p.current_range().start();
    p.bump();
    let path = p.current_text();
    if p.at_unterminated_str() {
        // The file ends in the string, which names no file. The error is the one of the
        // lexer, which is reported for a token that is saved.
        err.push(UnexpectedEof { expected: "\"", span: p.current_span() });
        p.bump();
        return None;
    }
    if p.expect(PreprocessorToken::StrLit, "a string literal", err) {
        Some((&path[1..path.len() - 1], TextRange::new(start, p.previous_range().end())))
    } else {
        None
    }
}

// const MACRO_ARG_DEF_TERMINATOR_SET: TokenSet =
//     TokenSet::new(&[RawToken::ParenClose]).union(MACRO_TERMINATOR_SET);

// const MACRO_TERMINATOR_SET: TokenSet = TokenSet::new(&[RawToken::Eof, RawToken::Newline]);

pub(crate) fn parse_define<'a>(
    p: &mut Parser<'a, '_>,
    err: &mut Diagnostics,
    nesting: &mut Nesting,
    end: FullTokenIdx,
) -> Option<(&'a str, Macro<'a>)> {
    let start = p.current_range();
    p.bump();
    let name = p.current_text();
    // let tspan = trace_span!("parsing `define", name = name);
    // let _tspan = tspan.enter();

    let followed_by_bracket = p.followed_by_bracket_without_space();
    let mut success = p.expect(PreprocessorToken::SimpleIdent, "an identifier", err);
    // the list of parameters stands behind the name: without a name there is none
    let args = if followed_by_bracket && success {
        debug_assert!(p.at(PreprocessorToken::OpenParen));
        p.bump();
        let mut args = Vec::new();
        loop {
            if !p.before(end) {
                success = false;
                err.push(UnexpectedEof {
                    expected: ")",
                    span: CtxSpan { ctx: p.ctx(), range: p.current_range() },
                });
                break;
            }
            args.push(p.current_text());
            if !p.expect(PreprocessorToken::SimpleIdent, "an identifier", err) {
                success = false;
                // A token that is neither a name nor a part of the list (`define A(1)) is
                // passed over: the loop goes on behind it.
                if !p.at(PreprocessorToken::CloseParen) && !p.at(PreprocessorToken::Comma) {
                    p.bump();
                }
            }

            if !p.before(end) {
                success = false;
                err.push(UnexpectedEof {
                    expected: ")",
                    span: CtxSpan { ctx: p.ctx(), range: p.current_range() },
                });
                break;
            }

            if p.eat(PreprocessorToken::CloseParen) {
                break;
            } else {
                let expect = p.expect(PreprocessorToken::Comma, ")", err);
                success &= expect;
            }
        }
        args
    } else {
        Vec::new()
    };

    let head = p.previous_range().end() - start.start();

    let mut body = Vec::new();

    while p.before(end) {
        parse_macro_token(p, err, &args, &mut body, nesting, end);
        if nesting.passed() {
            // in the calls of the text: it is not read to its end, and is no macro
            return None;
        }
    }
    // p.bump();

    let range = TextRange::new(start.start(), p.end_pos(end));
    if success {
        Some((
            name,
            Macro { head, body, arg_cnt: args.len(), span: p.current_span().with_range(range) },
        ))
    } else {
        None
    }
}

fn parse_macro_token<'a>(
    p: &mut Parser<'a, '_>,
    err: &mut Diagnostics,
    args: &[&'a str],
    dst: &mut Vec<ParsedToken<'a>>,
    nesting: &mut Nesting,
    end: FullTokenIdx,
) {
    // trace!(token = display(p.current()), "parse macro token");

    if p.at(PreprocessorToken::SimpleIdent) {
        if let Some(arg) = args.iter().position(|x| *x == p.current_text()) {
            // debug!(name = p.current_text(), idx = arg, "macro arg reference");
            p.bump();
            dst.push(ParsedToken {
                range: p.current_range(),
                kind: ParsedTokenKind::ArgumentReference(MacroArg::from(arg)),
            });
            // `nam=def from[lwr:upr]`: the blank behind the argument is text of the macro
            p.save_trivia_behind_previous_to_macro(dst, end, err);
            return;
        }
    }

    if p.at(PreprocessorToken::CompilerDirective) {
        match p.compiler_directive() {
            CompilerDirective::Macro => {
                // where the nesting has passed its limit, the caller drops what is read
                let (call, range) = parse_macro_call(p, err, args, nesting, end);
                dst.push(ParsedToken { range, kind: ParsedTokenKind::MacroCall(call) });
                p.save_trivia_behind_previous_to_macro(dst, end, err);
            }
            // A directive that is read and has no effect has none here either: nothing of
            // it becomes text of the macro. Its arguments may name those of the macro, so
            // they are not checked. `resetall has an effect and is refused below.
            CompilerDirective::Ignored if p.current_text() != "`resetall" => p.bump(),
            CompilerDirective::IgnoredLine(directive) => {
                let name = p.current_text();
                let span = p.current_span();
                p.bump();
                p.bump_rest_of_line();
                if directive == LineDirective::DefaultTransition {
                    // it changes the modules that follow it: it is not dropped without a
                    // word. As a directive it would be read where the macro is called,
                    // which the text of a macro is not read for.
                    err.push(PreprocessorDiagnostic::DirectiveInMacro {
                        name: name.to_owned(),
                        span,
                    });
                }
            }
            // `ifdef, `else, `elsif, `endif, `include, `undef, `resetall: the text of a macro
            // is not read for them. The directive is skipped: left where it is, the loop of
            // the caller would come back to it for ever.
            _ => {
                err.push(PreprocessorDiagnostic::DirectiveInMacro {
                    name: p.current_text().to_owned(),
                    span: CtxSpan { ctx: p.ctx, range: p.current_range() },
                });
                p.bump();
            }
        }
        return;
    }

    p.bump_to_macro(dst, end, err)
}
/// The call of a macro with its arguments. Where the nesting passes its limit, in this
/// call or in one among its arguments ([`Nesting::passed`]), the call is not read to its
/// end, and what is returned is no call.
pub(crate) fn parse_macro_call<'a>(
    p: &mut Parser<'a, '_>,
    err: &mut Diagnostics,
    args: &[&'a str],
    nesting: &mut Nesting,
    end: FullTokenIdx,
) -> (MacroCall<'a>, TextRange) {
    // let tspan = trace_span!("parsing macro call");
    // let _tspan = tspan.enter();

    let start = p.current_range();
    let name = &p.current_text()[1..];
    // The call is a level of the nesting: a call among its arguments is read by this
    // function again. Where it is one level too many, nothing but its name is read.
    let entered = enter(p, err, nesting, Level::MacroCall);
    let followed = entered && p.followed_by_bracket_without_space();
    p.bump();
    // the parentheses and the commas of the list, for a macro that takes none of it
    let mut list = Vec::new();
    let arg_bindings = if followed {
        list.push((SyntaxKind::L_PAREN, p.current_range()));
        p.bump();
        let mut arg_bindings = TiVec::<MacroArg, _>::with_capacity(4);
        'outer: loop {
            // a token behind the end of the text of a macro is no part of the call
            if p.at(PreprocessorToken::CloseParen) && !p.behind(end) {
                list.push((SyntaxKind::R_PAREN, p.current_range()));
                p.bump();
                break;
            }
            let mut dst = Vec::with_capacity(18);
            let start = p.current_range().start();

            let mut depth = 0; // allow for nested brackets inside macros
            loop {
                match p.current() {
                    PreprocessorToken::OpenParen if !p.behind(end) => depth += 1,
                    PreprocessorToken::CloseParen | PreprocessorToken::Comma
                        if depth == 0 && !p.behind(end) =>
                    {
                        break;
                    }
                    PreprocessorToken::CloseParen if !p.behind(end) => depth -= 1,
                    _ if p.before(end) => (),
                    // the text ends in the argument
                    _ => {
                        // An argument without a token is empty: with a blank or a line end
                        // in front of the end of the text it begins behind the token before it
                        let end = p.previous_range().end().max(start);
                        arg_bindings.push((dst, TextRange::new(start, end)));
                        err.push(UnexpectedEof {
                            expected: ")",
                            span: CtxSpan { ctx: p.ctx(), range: p.current_range() },
                        });
                        break 'outer;
                    }
                }
                parse_macro_token(p, err, args, &mut dst, nesting, end);
                if nesting.passed() {
                    break 'outer;
                }
            }

            if p.at(PreprocessorToken::Comma) {
                list.push((SyntaxKind::COMMA, p.current_range()));
                p.bump();
            }

            let end = p.previous_range().end();
            arg_bindings.push((dst, TextRange::new(start, end)));
        }
        arg_bindings
    } else {
        TiVec::new()
    };

    if entered {
        nesting.leave(Level::MacroCall);
    }
    let span = start.cover(p.previous_range());
    (MacroCall { name, arg_bindings, list }, span)
}
