pub mod lexer;
pub mod parser;

use lexer::LiteralKind;
use lexer::TokenKind::*;
pub use parser::SyntaxKind;

pub enum LexerErrorKind {
    UnterminatedBlockComment,
    UnterminatedStr,
    UnexpectedToken,
}

/// The keyword that the simple identifier `ident` is, if it is one. `root` is none: "Verilog-AMS
/// reserves the keywords listed in Table B.1." (Verilog-AMS 2023, Annex B), and the table has
/// no such word. [`SyntaxKind::ROOT_KW`] is the token of `$root`, which the grammar names so.
pub fn keyword(ident: &str) -> Option<SyntaxKind> {
    SyntaxKind::from_keyword(ident).filter(|kind| *kind != SyntaxKind::ROOT_KW)
}

impl lexer::TokenKind {
    pub fn to_syntax(self, src: &str) -> (Option<parser::SyntaxKind>, Option<LexerErrorKind>) {
        let token = match self {
            // Combined operators
            LineComment | BlockComment { terminated: true } => SyntaxKind::COMMENT,
            BlockComment { terminated: false } => {
                return (Some(SyntaxKind::COMMENT), Some(LexerErrorKind::UnterminatedBlockComment))
            }
            Whitespace => SyntaxKind::WHITESPACE,
            SimpleIdent => keyword(src).unwrap_or(SyntaxKind::IDENT),
            EscapedIdent => SyntaxKind::IDENT,
            SystemCallIdent if src == "$root" => SyntaxKind::ROOT_KW,
            SystemCallIdent => SyntaxKind::SYSFUN,
            // the base and the digits of an integer (`'h ff`), which the lexer makes a number
            Literal { kind: LiteralKind::Int } if src.starts_with('\'') => SyntaxKind::BASED_NUMBER,
            Literal { kind: LiteralKind::Int } => SyntaxKind::INT_NUMBER,
            Literal { kind: LiteralKind::Float { has_scale_char: true } } => {
                SyntaxKind::SI_REAL_NUMBER
            }
            Literal { kind: LiteralKind::Float { has_scale_char: false } } => {
                SyntaxKind::STD_REAL_NUMBER
            }
            Literal { kind: LiteralKind::Str { terminated: true } } => SyntaxKind::STR_LIT,
            Literal { kind: LiteralKind::Str { terminated: false } } => {
                return (Some(SyntaxKind::STR_LIT), Some(LexerErrorKind::UnterminatedStr))
            }
            CompilerDirective | Define { .. } | IllegalDefine => return (None, None),
            Semi => T![;],
            Comma => T![,],
            Dot => T![.],
            OpenParen => T!['('],
            CloseParen => T![')'],
            OpenBrace => T!['{'],
            CloseBrace => T!['}'],
            OpenBracket => T!['['],
            CloseBracket => T![']'],
            At => T![@],
            Pound => T![#],
            Tilde => T![~],
            Question => T![?],
            Colon => T![:],
            Dollar => T![$],
            Eq => T![=],
            Not => T![!],
            Lt => T![<],
            Gt => T![>],
            Minus => T![-],
            And => T![&],
            Or => T![|],
            Plus => T![+],
            Star => T![*],
            Slash => T![/],
            Caret => T![^],
            Percent => T![%],
            AttrOpenParen => T!["(*"],
            AttrCloseParen => T!["*)"],
            ArrStart => T!["'{"],
            Eq2 => T![==],
            Neq => T![!=],
            Leq => T![<=],
            Geq => T![>=],
            Pipe2 => T![||],
            Amp2 => T![&&],
            Shl => T![<<],
            Shr => T![>>],
            ShlA => T![<<<],
            ShrA => T![>>>],
            Contribute => T![<+],
            Pow => T![**],
            Arrow => T![->],
            NXorL => T![~^],
            NXorR => T![^~],

            Unknown => return (None, Some(LexerErrorKind::UnexpectedToken)),
        };

        (Some(token), None)
    }
}
