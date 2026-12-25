use std::fmt::Debug;

use stdx::pretty;

use crate::Token;

#[derive(Debug, Clone)]
pub enum SyntaxError {
    // #[error("{name} was already declared in this Scope!")]
    // AlreadyDeclaredInThisScope { declaration: Span, other_declaration: Span, name: Box<str> },
    //
    // #[error("Unexpected Token!")]
    // MissingOrUnexpectedToken { expected: Token, expected_at: Span, span: Span },
    //
    // #[error("Reached 'endmodule' while still expecting an 'end' delimiter!")]
    // MismatchedDecimeters { start: Span, end: Span },
    //
    // #[error("Unexpected EOF! Expected {expected}")]
    // UnrecognizedEof { expected: ListFormatter<Vec<String>>, span: Span },
    // #[display(fmt = "unexpected token {}; expected {}", "found", "expected")]
    UnexpectedToken {
        expected: pretty::List<Vec<Token>>,
        found: Token,
    },
    /// An indexed part select (`[0+:2]`, `[3-:2]`: "constant_base_expression +:
    /// width_constant_expression", Verilog-AMS 2023, A.8.4 `constant_range_expression`)
    /// where a part of a bus or a range is written, which is not supported. The node of
    /// the error holds the brackets with all that is between them.
    IndexedPartSelect,
    /// The file is nested deeper than [`MAX_DEPTH`](crate::MAX_DEPTH) allows. The error
    /// stands in front of the token with which the level that is one too deep begins.
    NestingLimit,
    // ExtraToken { span: Span, token: Token },
    //
    // #[error("Unexpected Token!")]
    // UnexpectedToken { span: Span, ignored: Option<Span> },
}
