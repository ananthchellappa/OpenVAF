//! Jump statements (Verilog-AMS 2023, 5.11): `break;`, `continue;` and `return expr;`.
//!
//! "The continue and break statements can only be used in a loop. The continue statement
//! jumps to the end of the loop and executes the loop control if present. The break
//! statement jumps out of the loop. The continue and break statements cannot be used inside
//! an analog for loop. [...] The return statement can only be used from within an analog
//! user-defined function. In a function returning a value, the return statement shall have
//! an expression of the correct type."
//!
//! Where a jump stands is known when the body is lowered, so that what is wrong with it is
//! found here ([`JumpDiagnostic`]) and the body has a jump only where it can be one: a
//! [`Stmt::Break`](crate::Stmt::Break) and a [`Stmt::Continue`](crate::Stmt::Continue) of
//! the loop around them, a [`Stmt::Return`](crate::Stmt::Return) in the body of an analog
//! function. `return expr;` is the assignment of `expr` to the name of the function, which
//! is how a function has its value (4.7.2.2), and the jump behind it: the value is
//! converted as that of the assignment is.

use basedb::diagnostics::{Diagnostic, Label, LabelStyle, Report};
use basedb::{BaseDB, FileId};
use syntax::name::Name;
use syntax::sourcemap::SourceMap;
use syntax::{Parse, SourceFile, SyntaxNodePtr, TextRange};

/// What a `break` or a `continue` would leave
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum JumpScope {
    /// `while`, `repeat`, and `for` on a variable
    Loop,
    /// `for` on a genvar: it has no pass left when the module runs
    AnalogFor,
    /// The statement of an event control. A jump is none of the statements that it can be
    /// (analog_event_statement, A.6.4): a loop inside of it has its jumps, and no jump leads
    /// out of it.
    Event,
}

/// Where the statement that is lowered stands, for its jumps
#[derive(Default)]
pub(super) struct Jumps {
    /// The name of the analog function whose body is lowered
    pub(super) function: Option<Name>,
    /// The loops and the statements of event controls around the statement, the innermost
    /// last
    pub(super) scopes: Vec<JumpScope>,
}

impl Jumps {
    pub(super) fn function(name: Name) -> Jumps {
        Jumps { function: Some(name), scopes: Vec::new() }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum JumpDiagnostic {
    /// `break;` or `continue;` with no loop around it
    OutsideLoop { keyword: &'static str, stmt: SyntaxNodePtr },
    /// `break;` or `continue;` whose loop is one on a genvar
    InAnalogFor { keyword: &'static str, stmt: SyntaxNodePtr },
    /// `break;` or `continue;` in the statement of an event control whose loop is around it
    LeavesEvent { keyword: &'static str, stmt: SyntaxNodePtr },
    /// `return` outside of an analog function
    ReturnOutsideFunction { stmt: SyntaxNodePtr },
    /// `return;` in an analog function
    ReturnWithoutValue { stmt: SyntaxNodePtr },
}

impl JumpDiagnostic {
    fn src(&self) -> &SyntaxNodePtr {
        match self {
            JumpDiagnostic::OutsideLoop { stmt, .. }
            | JumpDiagnostic::InAnalogFor { stmt, .. }
            | JumpDiagnostic::LeavesEvent { stmt, .. }
            | JumpDiagnostic::ReturnOutsideFunction { stmt }
            | JumpDiagnostic::ReturnWithoutValue { stmt } => stmt,
        }
    }

    fn message(&self) -> String {
        match self {
            JumpDiagnostic::OutsideLoop { keyword, .. } => {
                format!("the {keyword} statement is outside of a loop")
            }
            JumpDiagnostic::InAnalogFor { keyword, .. } => {
                format!("the {keyword} statement cannot be used in an analog for loop")
            }
            JumpDiagnostic::LeavesEvent { keyword, .. } => {
                format!("the {keyword} statement cannot leave the statement of an event control")
            }
            JumpDiagnostic::ReturnOutsideFunction { .. } => {
                "the return statement is outside of an analog function".to_owned()
            }
            JumpDiagnostic::ReturnWithoutValue { .. } => {
                "the return statement of an analog function has no value".to_owned()
            }
        }
    }

    fn label(&self) -> String {
        match self {
            JumpDiagnostic::OutsideLoop { .. } => "no loop is around it".to_owned(),
            JumpDiagnostic::InAnalogFor { .. } => "its loop is one on a genvar".to_owned(),
            JumpDiagnostic::LeavesEvent { .. } => {
                "its loop is around the event control".to_owned()
            }
            JumpDiagnostic::ReturnOutsideFunction { .. } => {
                "there is nothing to return from".to_owned()
            }
            JumpDiagnostic::ReturnWithoutValue { .. } => "expected an expression".to_owned(),
        }
    }

    fn help(&self) -> Vec<String> {
        let help = match self {
            JumpDiagnostic::OutsideLoop { .. } => {
                "help: break and continue stand in a while, repeat or for loop"
            }
            JumpDiagnostic::InAnalogFor { .. } => {
                "help: the passes of such a loop are known when the module is compiled; a loop \
                 on an integer variable can be left"
            }
            JumpDiagnostic::LeavesEvent { .. } => {
                "help: a loop inside of the statement of the event control can be left"
            }
            JumpDiagnostic::ReturnOutsideFunction { .. } => {
                "help: the return statement leaves an analog function with its value"
            }
            JumpDiagnostic::ReturnWithoutValue { .. } => {
                "help: an analog function has a value: return expression;"
            }
        };
        vec![help.to_owned()]
    }
}

pub struct JumpDiagnosticWrapped<'a> {
    pub diag: &'a JumpDiagnostic,
    pub parse: &'a Parse<SourceFile>,
    pub sm: &'a SourceMap,
}

impl Diagnostic for JumpDiagnosticWrapped<'_> {
    fn build_report(&self, _root_file: FileId, _db: &dyn BaseDB) -> Report {
        let range: TextRange = self.diag.src().range();
        let span = self.parse.to_file_span(range, self.sm);
        Report::error()
            .with_message(self.diag.message())
            .with_labels(vec![Label {
                style: LabelStyle::Primary,
                file_id: span.file,
                range: span.range.into(),
                message: self.diag.label(),
            }])
            .with_notes(self.diag.help())
    }
}
