mod cursor;

#[cfg(test)]
mod tests;

use tokens::lexer::LiteralKind::{self, *};
use tokens::lexer::Token;
use tokens::lexer::TokenKind::{self, *};

use crate::cursor::Cursor;

/// Creates an iterator that produces tokens from the input string.
pub fn tokenize(input: &str) -> Vec<Token> {
    let mut cursor = Cursor::new(input);
    while !cursor.is_eof() {
        cursor.advance_token();
    }
    cursor.finish()
}

/// True if `c` is considered a whitespace according to Rust language definition.
/// See [Rust language reference](https://doc.rust-lang.org/reference/whitespace.html)
/// for definitions of these classes.
///
/// Technically the the VAMS standard only considers ASCII.
/// For better compatibility unicode is also allowed here (same whitespace definition as rust is
/// used)
pub fn is_whitespace(c: char) -> bool {
    // This is Pattern_White_Space.
    //
    // Note that this set is stable (ie, it doesn't change with different
    // Unicode versions), so it's ok to just hard-code the values.
    matches!(
        c,
        // Usual ASCII suspects
        '\u{0009}'   // \t
        | '\u{000A}' // \n
        | '\u{000B}' // vertical tab
        | '\u{000C}' // form feed
        | '\u{000D}' // \r
        | '\u{0020}' // space

        // NEXT LINE from latin1
        | '\u{0085}'

        // Bidi markers
        | '\u{200E}' // LEFT-TO-RIGHT MARK
        | '\u{200F}' // RIGHT-TO-LEFT MARK

        // Dedicated whitespace characters from Unicode
        | '\u{2028}' // LINE SEPARATOR
        | '\u{2029}' // PARAGRAPH SEPARATOR
    )
}

/// True if 'c' is allowed in an identifier after the first token
pub fn is_ident_char(c: char) -> bool {
    matches!(c,'a'..='z'|'A'..='Z'|'_'|'$'|'0'..='9')
}

/// The base format characters of an integer: "Legal base specifications are d, D, h, H, o,
/// O, b, or B, for the bases decimal, hexadecimal, octal, and binary respectively."
/// (Verilog-AMS 2023, 2.6.1)
const BASES: &str = "dDhHoObB";

/// True if 'c' is allowed in an identifier at the first token (or later)
pub fn is_ident_start_char(c: char) -> bool {
    matches!(c,'a'..='z'|'A'..='Z'|'_')
}

impl Cursor<'_> {
    /// Parses a token from the input string.
    fn advance_token(&mut self) {
        let first_char = self.bump().unwrap();
        let token_kind = match first_char {
            // Slash, comment or block comment.
            '/' => match self.first() {
                '/' => self.line_comment(),
                '*' => self.block_comment(),
                _ => Slash,
            },

            '\n' => {
                self.finish_marker();
                self.whitespace()
            }
            // Whitespace sequence.
            c if is_whitespace(c) => self.whitespace(),

            '\\' if self.first() == '\n' => {
                self.bump();
                self.whitespace()
            }
            '`' if is_ident_start_char(self.first()) => self.compiler_directive(),

            // Identifier (this should be checked after other variant that can
            // start as identifier).
            '\\' if !is_whitespace(self.first()) => {
                self.eat_while(|c| !is_whitespace(c));
                EscapedIdent
            }

            // Identifier (this should be checked after other variant that can
            // start as identifier).
            c if is_ident_start_char(c) => {
                self.eat_identifier();
                SimpleIdent
            }

            '$' if is_ident_start_char(self.first()) => {
                self.bump();
                self.eat_identifier();
                SystemCallIdent
            }

            // Numeric literal.
            '0'..='9' => {
                let literal_kind = self.number();
                TokenKind::Literal { kind: literal_kind }
            }

            // Three Symbol tokens
            '<' if self.first() == '<' && self.second() == '<' => {
                self.bump();
                ShlA
            }

            '>' if self.first() == '>' && self.second() == '>' => {
                self.bump();
                ShrA
            }

            // Two Symbol tokens
            '(' if self.first() == '*' => {
                self.bump();
                AttrOpenParen
            }
            '*' if self.first() == ')' => {
                self.bump();
                AttrCloseParen
            }

            '\'' if self.first() == '{' => {
                self.bump();
                ArrStart
            }

            // An integer with a base (`'h 837FF`, `'sb1`): "an apostrophe character (', ASCII
            // 0x27) followed by a base format character, and the digits representing the
            // value of the number" (Verilog-AMS 2023, 2.6.1) are one token. The size, if
            // there is one, is the number in front of it. Blanks may stand in front of the
            // digits, which follow in the line: a line that has a compiler directive is read
            // as a line. A letter that is no digit of the base is taken with the digits, so
            // that the number is reported and not a name behind it. A `?` behind a digit
            // character of a decimal number is not: such a number is "[ size ] decimal_base
            // unsigned_number" or one x or z digit ("[ size ] decimal_base z_digit { _ }",
            // Syntax 2-2), so that the `?` of `'d1?2.0:1.0` is the conditional operator.
            '\'' if BASES.contains(self.first())
                || matches!(self.first(), 's' | 'S') && BASES.contains(self.second()) =>
            {
                let base = if BASES.contains(self.first()) { self.first() } else { self.second() };
                if !BASES.contains(self.bump().unwrap()) {
                    self.bump();
                }
                let blank = |c: char| is_whitespace(c) && c != '\n';
                let digit = |c: char| c.is_ascii_alphanumeric() || c == '_' || c == '?';
                if self.rest().trim_start_matches(blank).starts_with(digit) {
                    self.eat_while(blank);
                    self.bump();
                    self.eat_while(|c| digit(c) && !(c == '?' && matches!(base, 'd' | 'D')));
                }
                Literal { kind: Int }
            }
            '=' if self.first() == '=' => {
                self.bump();
                Eq2
            }

            '!' if self.first() == '=' => {
                self.bump();
                Neq
            }

            '<' if self.first() == '=' => {
                self.bump();
                Leq
            }

            '>' if self.first() == '=' => {
                self.bump();
                Geq
            }

            '|' if self.first() == '|' => {
                self.bump();
                Pipe2
            }

            '&' if self.first() == '&' => {
                self.bump();
                Amp2
            }

            '<' if self.first() == '<' => {
                self.bump();
                Shl
            }

            '>' if self.first() == '>' => {
                self.bump();
                Shr
            }

            '<' if self.first() == '+' => {
                self.bump();
                Contribute
            }

            '*' if self.first() == '*' => {
                self.bump();
                Pow
            }

            '-' if self.first() == '>' => {
                self.bump();
                Arrow
            }

            '~' if self.first() == '^' => {
                self.bump();
                NXorL
            }

            '^' if self.first() == '~' => {
                self.bump();
                NXorR
            }

            // One-symbol tokens.
            ';' => Semi,
            ',' => Comma,
            '.' => Dot,
            '(' => OpenParen,
            ')' => CloseParen,
            '{' => OpenBrace,
            '}' => CloseBrace,
            '[' => OpenBracket,
            ']' => CloseBracket,
            '@' => At,
            '#' => Pound,
            '~' => Tilde,
            '?' => Question,
            ':' => Colon,
            '$' => Dollar,
            '=' => Eq,
            '!' => Not,
            '<' => Lt,
            '>' => Gt,
            '-' => Minus,
            '&' => And,
            '|' => Or,
            '+' => Plus,
            '*' => Star,
            '^' => Caret,
            '%' => Percent,

            // String literal.
            '"' => {
                let terminated = self.double_quoted_string();
                Literal { kind: Str { terminated } }
            }
            _ => Unknown,
        };
        self.finish_token(token_kind)
    }

    fn compiler_directive(&mut self) -> TokenKind {
        let mut is_define = true;
        for e in ['d', 'e', 'f', 'i', 'n', 'e'] {
            if self.first() != e {
                is_define = false;
                break;
            }
            self.bump();
        }

        if !is_define || is_ident_char(self.first()) {
            self.eat_while(is_ident_char);
            CompilerDirective
        } else {
            self.set_marker()
        }
    }

    fn line_comment(&mut self) -> TokenKind {
        debug_assert!(self.prev() == '/' && self.first() == '/');
        self.bump();

        loop {
            match self.first() {
                '\n' => break,
                '\\' if self.second() == '\n' => break,
                // the comment ends the text: a file without a newline at its end. From
                // here on `first()` is the character that stands for the end, and nothing
                // is left to go on with
                _ if self.is_eof() => break,
                _ => self.bump(),
            };
        }
        debug_assert!(!(self.prev() == '\\' && self.first() == '\n'));
        debug_assert!(self.prev() != '\n');
        LineComment
    }

    fn block_comment(&mut self) -> TokenKind {
        debug_assert!(self.prev() == '/' && self.first() == '*');
        self.bump();

        while let Some(c) = self.bump() {
            match c {
                '*' if self.first() == '/' => {
                    self.bump();
                    return BlockComment { terminated: true };
                }
                _ => (),
            }
        }

        BlockComment { terminated: false }
    }

    fn whitespace(&mut self) -> TokenKind {
        loop {
            match self.first() {
                '\n' if self.finish_marker() => {
                    break;
                }
                '\\' if self.second() == '\n' => {
                    self.bump();
                }
                c if c.is_whitespace() => (),
                _ => break,
            }
            self.bump();
        }
        Whitespace
    }

    fn number(&mut self) -> LiteralKind {
        debug_assert!('0' <= self.prev() && self.prev() <= '9');
        // let mut base = Base::Decimal; TODO decimal with different base
        // if first_digit == '0' {
        //     // Attempt to parse encoding base.
        //     let has_digits = match self.first() {
        //         'b' => {
        //             base = Base::Binary;
        //             self.bump();
        //             self.eat_decimal_digits()
        //         }
        //         'o' => {
        //             base = Base::Octal;
        //             self.bump();
        //             self.eat_decimal_digits()
        //         }
        //         'x' => {
        //             base = Base::Hexadecimal;
        //             self.bump();
        //             self.eat_hexadecimal_digits()
        //         }
        //         // Not a base prefix.
        //         '0'..='9' | '_' | '.' | 'e' | 'E' => {
        //             self.eat_decimal_digits();
        //             true
        //         }
        //         // Just a 0.
        //         _ => return Int { base, empty_int: false },
        //     };
        //     // Base prefix was provided, but there were no digits
        //     // after it, e.g. "0x".
        //     if !has_digits {
        //         return Int { base, empty_int: true };
        //     }
        // } else {
        // No base prefix, parse number in the usual way.
        self.eat_decimal_digits();
        // };

        match self.first() {
            '.' => {
                self.bump();
                let mut has_scale_char = false;
                if self.first().is_ascii_digit() {
                    self.eat_decimal_digits();
                    match self.first() {
                        'e' | 'E' => {
                            self.bump();
                            self.eat_float_exponent();
                        }

                        'T' | 'G' | 'M' | 'K' | 'k' | 'm' | 'u' | 'n' | 'p' | 'f' | 'a' => {
                            self.bump();
                            has_scale_char = true;
                        }
                        _ => (),
                    }
                }
                Float { has_scale_char }
            }

            'T' | 'G' | 'M' | 'K' | 'k' | 'm' | 'u' | 'n' | 'p' | 'f' | 'a' => {
                self.bump();
                Float { has_scale_char: true }
            }
            'e' | 'E' => {
                self.bump();
                self.eat_float_exponent();
                Float { has_scale_char: false }
            }
            _ => Int,
        }
    }
    /// Eats double-quoted string and returns true
    /// if string is terminated.
    fn double_quoted_string(&mut self) -> bool {
        debug_assert!(self.prev() == '"');
        while let Some(c) = self.bump() {
            match c {
                '"' => {
                    return true;
                }
                '\\' if self.first() == '\\' || self.first() == '"' => {
                    // Bump again to skip escaped character.
                    self.bump();
                }
                _ => (),
            }
        }
        // End of file reached.
        false
    }

    fn eat_decimal_digits(&mut self) -> bool {
        let mut has_digits = false;
        loop {
            match self.first() {
                '_' => {
                    self.bump();
                }
                '0'..='9' => {
                    has_digits = true;
                    self.bump();
                }
                _ => break,
            }
        }
        has_digits
    }

    // fn eat_hexadecimal_digits(&mut self) -> bool {
    //     let mut has_digits = false;
    //     loop {
    //         match self.first() {
    //             '_' => {
    //                 self.bump();
    //             }
    //             '0'..='9' | 'a'..='f' | 'A'..='F' => {
    //                 has_digits = true;
    //                 self.bump();
    //             }
    //             _ => break,
    //         }
    //     }
    //     has_digits
    // }

    /// Eats the float exponent. Returns true if at least one digit was met,
    /// and returns false otherwise.
    fn eat_float_exponent(&mut self) -> bool {
        debug_assert!(self.prev() == 'e' || self.prev() == 'E');
        if self.first() == '-' || self.first() == '+' {
            self.bump();
        }
        self.eat_decimal_digits()
    }

    // Eats the identifier.
    fn eat_identifier(&mut self) {
        // debug_assert!(is_ident_char(self.first()));
        // self.bump();
        self.eat_while(is_ident_char);
    }

    /// Eats symbols while predicate returns true or until the end of file is reached.
    fn eat_while(&mut self, mut predicate: impl FnMut(char) -> bool) {
        while predicate(self.first()) && !self.is_eof() {
            self.bump();
        }
    }
}
