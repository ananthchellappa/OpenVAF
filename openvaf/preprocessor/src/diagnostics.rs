use std::io;

use stdx::impl_display;
use vfs::{InvalidTextFormatErr, VfsPath};

use crate::sourcemap::CtxSpan;

#[derive(Debug, PartialEq, Clone, Eq)]
pub enum PreprocessorDiagnostic {
    MacroArgumentCountMismatch { expected: usize, found: usize, span: CtxSpan },
    MacroNotFound { name: String, span: CtxSpan },
    MacroNotDefined { name: String, span: CtxSpan },
    MacroRecursion { name: String, span: CtxSpan },
    UnsupportedCompDir { name: String, span: CtxSpan },
    // The arguments of a directive that is read and has no effect are not what the standard
    // has for it. `span` is that of the arguments, or of the directive if it has none.
    InvalidDirectiveArguments { name: String, expected: &'static str, span: CtxSpan },
    // `begin_keywords with a version specifier that the standard does not list
    UnknownKeywordsVersion { name: String, span: CtxSpan },
    // A directive that is not the call of a macro, in the text of a macro
    DirectiveInMacro { name: String, span: CtxSpan },
    // `default_transition between module and endmodule
    DirectiveInModule { name: String, span: CtxSpan },
    // A second `else in one conditional, or an `elsif behind its `else
    DirectiveAfterElse { name: String, span: CtxSpan },
    // `else, `elsif or `endif where no conditional is open
    DirectiveWithoutIfdef { name: String, span: CtxSpan },
    // `define of a name that is a compiler directive
    MacroNamedLikeDirective { name: String, span: CtxSpan },
    // More than `limit` files that include one another
    IncludeTooDeep { limit: u32, span: CtxSpan },
    // Conditionals, macro calls and the parentheses and signs of a `default_transition that
    // are open more than `limit` levels deep at one place. `nested` names those of them
    // that are open at `span`, where the level begins that passes the limit.
    NestingTooDeep { nested: String, limit: u32, span: CtxSpan },
    FileNotFound { file: String, error: io::ErrorKind, span: Option<CtxSpan> },
    InvalidTextFormat { span: Option<CtxSpan>, file: VfsPath, err: InvalidTextFormatErr },
    UnexpectedEof { expected: &'static str, span: CtxSpan },
    MissingOrUnexpectedToken { expected: &'static str, expected_at: CtxSpan, span: CtxSpan },
    UnexpectedToken(CtxSpan),
    MacroOverwritten { old: CtxSpan, new: CtxSpan, name: String },
}

use PreprocessorDiagnostic::*;
impl_display! {
    match PreprocessorDiagnostic{
        MacroArgumentCountMismatch { expected, found, ..} => "argument mismatch expected {} but found {}!", expected, found;
        MacroNotFound{name,..} =>  "macro '`{}' has not been declared", name;
        MacroNotDefined{name,..} =>  "cannot undefine macro '`{}'", name;
        MacroRecursion { name,..} => "macro '`{}' was called recursively",name;
        UnsupportedCompDir { name,.. } => "unsupported compiler directive {}",name;
        InvalidDirectiveArguments { name, expected, .. } => "invalid arguments of {}: expected {}", name, expected;
        UnknownKeywordsVersion { name, .. } => "unknown version specifier {} of `begin_keywords", name;
        DirectiveInMacro { name, .. } => "the compiler directive {} is not supported in the text or an argument of a macro", name;
        DirectiveInModule { name, .. } => "the compiler directive {} can be used only outside of module definitions", name;
        DirectiveAfterElse { name, .. } => "{} after `else in the same conditional", name;
        DirectiveWithoutIfdef { name, .. } => "{} without `ifdef", name;
        MacroNamedLikeDirective { name, .. } => "`{} is a compiler directive: it cannot be the name of a macro", name;
        IncludeTooDeep { limit, .. } => "files are included more than {} deep", limit;
        NestingTooDeep { nested, limit, .. } => "{} are nested more than {} levels deep", nested, limit;
        FileNotFound { file, error, .. } => "failed to read '{}': {}", file, std::io::Error::from(*error);
        InvalidTextFormat {  file, ..} => "failed to read {}: file contents are not valid text", file;
        UnexpectedEof { expected ,..} => "unexpected EOF, expected {}",expected;
        MissingOrUnexpectedToken { expected, ..} => "unexpected token, expected '{}'", expected;
        UnexpectedToken(_) => "encountered unexpected token!";
        MacroOverwritten { name, .. } => "macro '`{}' was overwritten", name;
    }
}
