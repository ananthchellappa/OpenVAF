use std::cmp::min;
use std::ops::Range;

use stdx::impl_idx_math_from;
use text_size::{TextRange, TextSize};
use tokens::lexer::{LiteralKind, Token, TokenKind};
use tokens::parser::SyntaxKind;
use tokens::LexerErrorKind;
// use tracing::debug;
use typed_index_collections::{TiSlice, TiVec};
use vfs::VfsPath;

use crate::diagnostics::PreprocessorDiagnostic;
use crate::processor::ParsedToken;
use crate::sourcemap::{CtxSpan, SourceContext};
use crate::Diagnostics;

#[derive(PartialEq, Eq, PartialOrd, Ord, Clone, Copy, Debug)]
pub struct FullTokenIdx(u32);
impl_idx_math_from!(FullTokenIdx(u32));

#[derive(PartialEq, Eq, PartialOrd, Ord, Clone, Copy, Debug)]
pub struct RelevantTokenIdx(u32);
impl_idx_math_from!(RelevantTokenIdx(u32));

pub(crate) struct Parser<'a, 'd> {
    full_tokens: TiVec<FullTokenIdx, tokens::lexer::Token>,
    relevant_tokens: TiVec<RelevantTokenIdx, (PreprocessorToken, FullTokenIdx)>,
    previous_offset: TextSize,
    offset: TextSize,
    token: PreprocessorToken,
    pos: RelevantTokenIdx,
    full_token_pos: FullTokenIdx,
    src: &'a str,
    pub(crate) ctx: SourceContext,
    pub(crate) dst: &'d mut Vec<crate::Token>,
    pub(crate) working_dir: VfsPath,
}

fn mk_token(
    pos: RelevantTokenIdx,
    relevant_tokens: &TiSlice<RelevantTokenIdx, (PreprocessorToken, FullTokenIdx)>,
    file_end: FullTokenIdx,
) -> (PreprocessorToken, FullTokenIdx) {
    relevant_tokens
        .get(pos)
        .map_or((PreprocessorToken::Eof, file_end), |(token, pos)| (*token, *pos))
}

impl<'a, 'd> Parser<'a, 'd> {
    pub(crate) fn new(
        src: &'a str,
        ctx: SourceContext,
        working_dir: VfsPath,
        dst: &'d mut Vec<crate::Token>,
        err: &mut Vec<PreprocessorDiagnostic>,
    ) -> Self {
        let full_tokens = TiVec::from(lexer::tokenize(src));
        let mut relevant_tokens: TiVec<_, _> = full_tokens
            .iter_enumerated()
            .filter_map(|(pos, token)| {
                let token = match token.kind {
                    TokenKind::Define { end } => {
                        PreprocessorToken::Define { end: FullTokenIdx::from(end) }
                    }
                    TokenKind::SimpleIdent => PreprocessorToken::SimpleIdent,
                    TokenKind::OpenParen => PreprocessorToken::OpenParen,
                    TokenKind::CloseParen => PreprocessorToken::CloseParen,
                    TokenKind::Comma => PreprocessorToken::Comma,
                    TokenKind::CompilerDirective => PreprocessorToken::CompilerDirective,
                    TokenKind::Literal { kind: LiteralKind::Str { .. } } => {
                        PreprocessorToken::StrLit
                    }
                    TokenKind::Whitespace
                    | TokenKind::LineComment
                    | TokenKind::BlockComment { .. } => return None,
                    _ => PreprocessorToken::Other,
                };
                Some((token, pos))
            })
            .collect();

        relevant_tokens.push((PreprocessorToken::Eof, full_tokens.next_key()));
        dst.reserve(full_tokens.len());

        let (token, full_token_pos) =
            mk_token(RelevantTokenIdx(0), &relevant_tokens, full_tokens.next_key());

        let mut res = Self {
            relevant_tokens,
            full_tokens,
            src,
            ctx,
            dst,
            working_dir,
            previous_offset: 0.into(),
            offset: 0.into(),
            token,
            pos: RelevantTokenIdx(0),
            full_token_pos,
        };

        res.advance(true, 0u32.into(), err);
        res
    }

    pub(crate) fn before(&self, end: FullTokenIdx) -> bool {
        self.full_token_pos < end
    }

    /// Whether the current token stands behind `end`, the token that ends the text: the
    /// line end of a `define, or the last token of the file
    pub(crate) fn behind(&self, end: FullTokenIdx) -> bool {
        self.full_token_pos > end
    }

    pub(crate) fn current(&self) -> PreprocessorToken {
        self.token
    }

    pub(crate) fn current_range(&self) -> TextRange {
        TextRange::at(
            self.offset,
            self.full_tokens.get(self.full_token_pos).map_or(0.into(), |t| t.len),
        )
    }

    pub(crate) fn current_span(&self) -> CtxSpan {
        CtxSpan { range: self.current_range(), ctx: self.ctx }
    }

    pub(crate) fn current_text(&self) -> &'a str {
        &self.src[self.current_range()]
    }

    pub(crate) fn end(&self) -> FullTokenIdx {
        self.full_tokens.next_key() - 1u32
    }

    pub(crate) fn end_pos(&self, end: FullTokenIdx) -> TextSize {
        let pos = self.relevant_tokens[self.pos].1;
        let len: TextSize = self.full_tokens[end..pos].iter().map(|t| t.len).sum();
        self.offset - len
    }

    pub(crate) fn previous_range(&self) -> TextRange {
        let pos =
            self.relevant_tokens.get(self.pos - 1u32).map_or(self.full_token_pos, |(_, pos)| *pos);
        let len = self.full_tokens[pos].len;
        TextRange::at(self.previous_offset, len)
    }

    pub(crate) fn followed_by_bracket_without_space(&self) -> bool {
        // nothing follows the end of the file (a `define that is its last token)
        self.relevant_tokens.get(self.pos + 1u32).map_or(false, |&(token, idx)| {
            token == PreprocessorToken::OpenParen && idx == (self.full_token_pos + 1u32)
        })
    }

    /// Whether the current token is a string that has no end: the file ends in it
    pub(crate) fn at_unterminated_str(&self) -> bool {
        let token = self.full_tokens.get(self.full_token_pos);
        matches!(
            token.map(|token| token.kind),
            Some(TokenKind::Literal { kind: LiteralKind::Str { terminated: false } })
        )
    }

    fn do_bump(&mut self, save: bool, err: &mut Vec<PreprocessorDiagnostic>) {
        // trace!(token = display(self.current()), save = save_token, "bump");

        if self.token == PreprocessorToken::Eof {
            return;
        }

        self.previous_offset = self.offset;
        let start = self.full_token_pos;

        let (token, full_token_pos) =
            mk_token(self.pos + 1u32, &self.relevant_tokens, self.full_tokens.next_key());
        self.token = token;
        self.full_token_pos = full_token_pos;
        self.pos += 1u32;
        self.advance(save, start, err);
    }

    fn advance(&mut self, save: bool, start: FullTokenIdx, err: &mut Vec<PreprocessorDiagnostic>) {
        let range = start..self.full_token_pos;
        if save {
            self.dst.extend(self.full_tokens[range].iter().filter_map(|token| {
                let res = Self::convert_lexer_token(*token, self.offset, self.src, err, self.ctx);
                self.offset += token.len;
                let (kind, range) = res?;
                Some(crate::Token { span: CtxSpan { range, ctx: self.ctx }, kind })
            }))
        } else {
            let len: TextSize = self.full_tokens[range].iter().map(|token| token.len).sum();
            self.offset += len;
        }
    }

    fn convert_lexer_token(
        token: Token,
        offset: TextSize,
        src: &str,
        err: &mut Vec<PreprocessorDiagnostic>,
        ctx: SourceContext,
    ) -> Option<(SyntaxKind, TextRange)> {
        let range = TextRange::at(offset, token.len);
        let (syntax, error) = token.kind.to_syntax(&src[range]);
        if let Some(error) = error {
            let span = CtxSpan { range, ctx };
            match error {
                LexerErrorKind::UnterminatedStr => {
                    err.push(PreprocessorDiagnostic::UnexpectedEof { expected: "\"", span })
                }
                LexerErrorKind::UnexpectedToken => {
                    err.push(PreprocessorDiagnostic::UnexpectedToken(span))
                }
                LexerErrorKind::UnterminatedBlockComment => {
                    err.push(PreprocessorDiagnostic::UnexpectedEof { expected: "*/", span })
                }
            }
        }

        syntax.map(|kind| (kind, range))
    }
    fn save_tokens_to_macro(
        &mut self,
        range: Range<FullTokenIdx>,
        dst: &mut Vec<ParsedToken<'a>>,
        err: &mut Vec<PreprocessorDiagnostic>,
    ) {
        dst.extend(self.full_tokens[range].iter().filter_map(|token| {
            let res = Self::convert_lexer_token(*token, self.offset, self.src, err, self.ctx);
            self.offset += token.len;
            let (kind, range) = res?;
            Some(ParsedToken { kind: kind.into(), range })
        }))
    }

    /// The blanks and comments between the token that was consumed last and the current
    /// one, as far as they stand in front of `end`: where they are among the tokens of the
    /// lexer, and where the first of them begins in the text.
    ///
    /// The call of a macro and an argument in the text of a macro are consumed without
    /// them ([`Parser::bump`]). They belong behind what the call or the argument stands
    /// for: `` `T `N `` is `real x` and not `realx`.
    fn trivia_behind_previous(&self, end: FullTokenIdx) -> (Range<FullTokenIdx>, TextSize) {
        let first = self.relevant_tokens[self.pos - 1u32].1 + 1u32;
        let len: TextSize =
            self.full_tokens[first..self.full_token_pos].iter().map(|token| token.len).sum();
        (first..min(end, self.full_token_pos).max(first), self.offset - len)
    }

    /// Writes the blanks and comments behind the token that was consumed last to the
    /// tokens that leave the preprocessor (see [`Parser::trivia_behind_previous`])
    pub(crate) fn save_trivia_behind_previous(&mut self, err: &mut Vec<PreprocessorDiagnostic>) {
        let (range, mut offset) = self.trivia_behind_previous(self.full_token_pos);
        self.dst.extend(self.full_tokens[range].iter().filter_map(|token| {
            let res = Self::convert_lexer_token(*token, offset, self.src, err, self.ctx);
            offset += token.len;
            let (kind, range) = res?;
            Some(crate::Token { span: CtxSpan { range, ctx: self.ctx }, kind })
        }))
    }

    /// Writes the blanks and comments behind the token that was consumed last to the text
    /// of a macro or of an argument that ends at `end` (see
    /// [`Parser::trivia_behind_previous`])
    pub(crate) fn save_trivia_behind_previous_to_macro(
        &mut self,
        dst: &mut Vec<ParsedToken<'a>>,
        end: FullTokenIdx,
        err: &mut Vec<PreprocessorDiagnostic>,
    ) {
        let (range, mut offset) = self.trivia_behind_previous(end);
        dst.extend(self.full_tokens[range].iter().filter_map(|token| {
            let res = Self::convert_lexer_token(*token, offset, self.src, err, self.ctx);
            offset += token.len;
            let (kind, range) = res?;
            Some(ParsedToken { kind: kind.into(), range })
        }))
    }

    pub(crate) fn bump_to_macro(
        &mut self,
        dst: &mut Vec<ParsedToken<'a>>,
        end: FullTokenIdx,
        err: &mut Vec<PreprocessorDiagnostic>,
    ) {
        if self.token == PreprocessorToken::Eof {
            return;
        }

        self.previous_offset = self.offset;
        let start = self.full_token_pos;

        let (token, full_token_pos) =
            mk_token(self.pos + 1u32, &self.relevant_tokens, self.full_tokens.next_key());
        self.token = token;
        self.full_token_pos = full_token_pos;
        self.pos += 1u32;
        let macro_end = min(end, self.full_token_pos);
        self.save_tokens_to_macro(start..macro_end, dst, err);
        self.advance(true, macro_end, err)
    }

    pub(crate) fn expect(
        &mut self,
        token: PreprocessorToken,
        expected: &'static str,
        errors: &mut Diagnostics,
    ) -> bool {
        if !self.eat(token) {
            // debug!("syntax error: expected {:?} but found {:?}", token, self.current());
            errors.push(PreprocessorDiagnostic::MissingOrUnexpectedToken {
                expected,
                expected_at: CtxSpan { range: self.previous_range(), ctx: self.ctx },
                span: CtxSpan { range: self.current_range(), ctx: self.ctx },
            });
            // self.eat(RawToken::Unexpected); // Only report lexer errors once
            false
        } else {
            true
        }
    }

    pub(crate) fn at(&self, token: PreprocessorToken) -> bool {
        self.current() == token
    }

    pub(crate) fn ctx(&self) -> SourceContext {
        self.ctx
    }

    /// The text of the file that is read
    pub(crate) fn src(&self) -> &'a str {
        self.src
    }

    /// Consume the next token if `kind` matches.
    pub(crate) fn eat(&mut self, token: PreprocessorToken) -> bool {
        if !self.at(token) {
            return false;
        }
        self.do_bump(false, &mut Vec::new());
        true
    }

    /// Consume the next token if `kind` matches.
    pub(crate) fn bump(&mut self) {
        self.do_bump(false, &mut Vec::new())
    }

    // pub(crate) fn bump(&mut self) {
    //     self.do_bump(false);
    // }

    /// Advances the parser by one token
    pub(crate) fn save_token(&mut self, err: &mut Vec<PreprocessorDiagnostic>) {
        self.do_bump(true, err)
    }

    /// Whether the current token is an argument of the compiler directive that the token
    /// consumed last belongs to: it is on its line, and is no directive but the call of a
    /// macro (an `endif on the same line is not an argument).
    pub(crate) fn at_directive_argument(&self) -> bool {
        if self.at(PreprocessorToken::Eof)
            || matches!(self.current(), PreprocessorToken::Define { .. })
        {
            return false;
        }
        let gap = TextRange::new(self.previous_range().end(), self.offset);
        if self.src[gap].contains('\n') {
            return false;
        }
        !self.at(PreprocessorToken::CompilerDirective)
            || self.compiler_directive() == CompilerDirective::Macro
    }

    /// Consumes the tokens that follow on the line of the token that was consumed last: the
    /// arguments of a compiler directive. It stops in front of a directive that is not the
    /// call of a macro (an `endif on the same line is not an argument).
    ///
    /// Returns the texts of the tokens, the range from the first to the last (empty and at
    /// the end of the directive if there is none) and whether a macro is called among them:
    /// its text is not known here.
    pub(crate) fn bump_rest_of_line(&mut self) -> (Vec<&'a str>, TextRange, bool) {
        let mut texts = Vec::new();
        let mut range = TextRange::empty(self.previous_range().end());
        let mut calls_macro = false;
        while !self.at(PreprocessorToken::Eof) {
            let gap = TextRange::new(self.previous_range().end(), self.offset);
            if self.src[gap].contains('\n') {
                break;
            }
            if self.at(PreprocessorToken::CompilerDirective) {
                if self.compiler_directive() != CompilerDirective::Macro {
                    break;
                }
                calls_macro = true;
            } else if matches!(self.current(), PreprocessorToken::Define { .. }) {
                break;
            }
            let token = self.current_range();
            range = if texts.is_empty() { token } else { range.cover(token) };
            texts.push(self.current_text());
            self.bump();
        }
        (texts, range, calls_macro)
    }

    pub(crate) fn compiler_directive(&self) -> CompilerDirective {
        // the text of the token begins with the accent grave
        CompilerDirective::of(&self.current_text()[1..])
    }
}

impl CompilerDirective {
    /// `name` is the directive without its accent grave. `` `define `` is a token of its own
    /// and is not among them.
    pub(crate) fn of(name: &str) -> CompilerDirective {
        match name {
            "include" => CompilerDirective::Include,
            "ifdef" => CompilerDirective::IfDef,
            "ifndef" => CompilerDirective::IfNotDef,
            "else" => CompilerDirective::Else,
            "elsif" => CompilerDirective::ElseIf,
            "endif" => CompilerDirective::EndIf,
            "undef" => CompilerDirective::Undef,
            "resetall"
            | "celldefine"
            | "endcelldefine"
            | "nounconnected_drive"
            | "end_keywords" => CompilerDirective::Ignored,
            "timescale" => CompilerDirective::IgnoredLine(LineDirective::Timescale),
            "default_nettype" => CompilerDirective::IgnoredLine(LineDirective::DefaultNettype),
            "default_discipline" => {
                CompilerDirective::IgnoredLine(LineDirective::DefaultDiscipline)
            }
            "unconnected_drive" => CompilerDirective::IgnoredLine(LineDirective::UnconnectedDrive),
            "pragma" => CompilerDirective::IgnoredLine(LineDirective::Pragma),
            "line" => CompilerDirective::IgnoredLine(LineDirective::Line),
            "begin_keywords" => CompilerDirective::IgnoredLine(LineDirective::BeginKeywords),
            "default_transition" => {
                CompilerDirective::IgnoredLine(LineDirective::DefaultTransition)
            }
            _ => CompilerDirective::Macro,
        }
    }
}

#[derive(PartialEq, Eq, Clone, Copy, Debug)]
pub enum PreprocessorToken {
    Define { end: FullTokenIdx },
    StrLit,
    SimpleIdent,
    OpenParen,
    CloseParen,
    CompilerDirective,
    Comma,
    Other,
    Eof,
}

#[derive(PartialEq, Eq, Clone, Copy, Debug)]
pub enum CompilerDirective {
    Include,
    IfDef,
    IfNotDef,
    Else,
    ElseIf,
    EndIf,
    Undef,
    /// A directive without arguments that changes nothing of what this compiler reads:
    /// `celldefine, `endcelldefine, `nounconnected_drive, `end_keywords; and `resetall,
    /// which ends a `default_transition
    Ignored,
    /// A directive whose arguments are the rest of its line
    IgnoredLine(LineDirective),
    Macro,
}

/// The directives with arguments that are read and have no effect on an analog block
/// (Verilog-AMS 2023, 10.1 lists them)
#[derive(PartialEq, Eq, Clone, Copy, Debug)]
pub enum LineDirective {
    Timescale,
    DefaultNettype,
    DefaultDiscipline,
    UnconnectedDrive,
    Pragma,
    Line,
    BeginKeywords,
    /// The one with an effect on an analog block: the times of a `transition()` without
    /// them
    DefaultTransition,
}
