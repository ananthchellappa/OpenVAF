//! Various extension methods to ast Nodes, which are hard to code-generate.
//! Extensions for various expressions live in a sibling `expr_extensions` module.

use std::iter::successors;

use stdx::impl_debug;

use super::{
    AnalogBehaviour, ArgList, ArgListOwner, Assign, AstChildTokens, AstChildren, Constraint, Event,
    EventStmt, Expr, ForStmt, Function, ModulePortKind, Path, PortFlow, Range, Stmt, StrLit,
};
use crate::ast::{self, support, AstNode};
use crate::name::{kw, AsName, Name};
use crate::SyntaxKind::{IDENT, NULL_ARG, ROOT_KW};
use crate::{SyntaxNode, SyntaxToken, T};

// impl ast::PathSegment {
//     pub fn parent_path(&self) -> Option<Path> {
//         self.syntax.parent().and_then(|x| Path::cast(x))
//     }
// }

impl ast::Path {
    pub fn parent_path(&self) -> Option<ast::Path> {
        self.syntax().parent().and_then(ast::Path::cast)
    }

    #[must_use]
    pub fn first_qualifier(&self) -> ast::Path {
        successors(Some(self.clone()), ast::Path::qualifier).last().unwrap()
    }

    pub fn first_segment(&self) -> Option<ast::PathSegment> {
        self.first_qualifier().segment()
    }

    //     pub fn last_segment(&self) -> Option<ast::PathSegment> {
    //         self.top_path().segment()
    //     }

    pub fn segments(&self) -> impl Iterator<Item = ast::PathSegment> + Clone {
        successors(self.first_segment(), |p| {
            p.parent_path().and_then(|path| path.parent_path()).and_then(|p| p.segment())
        })
    }

    pub fn qualifiers(&self) -> impl Iterator<Item = ast::Path> + Clone {
        successors(self.qualifier(), |p| p.qualifier())
    }

    #[must_use]
    pub fn top_path(&self) -> ast::Path {
        successors(Some(self.clone()), ast::Path::parent_path).last().unwrap()
    }

    /// `x[0].mid`: the index of the name in front of the period, which selects one element
    /// of an array of instances. The names in front of the period are the
    /// [`qualifier`](ast::Path::qualifier).
    pub fn qualifier_index(&self) -> Option<ast::Expr> {
        self.syntax().children().find_map(ast::Expr::cast)
    }

    pub fn segment_token(&self) -> Option<SyntaxToken> {
        self.syntax()
            .children_with_tokens()
            .find(|e| matches!(e.kind(), IDENT | ROOT_KW))
            .and_then(|e| e.into_token())
    }

    pub fn segment_kind(&self) -> Option<PathSegmentKind> {
        self.syntax().children_with_tokens().find_map(|e| match e.kind() {
            IDENT => Some(PathSegmentKind::Name),
            ROOT_KW => Some(PathSegmentKind::Root),
            _ => None,
        })
    }

    pub fn segment(&self) -> Option<PathSegment> {
        self.syntax().children_with_tokens().find_map(|e| {
            let kind = match e.kind() {
                IDENT => PathSegmentKind::Name,
                ROOT_KW => PathSegmentKind::Root,
                _ => return None,
            };
            Some(PathSegment { kind, syntax: e.into_token().unwrap() })
        })
    }

    pub fn as_raw_ident(&self) -> Option<SyntaxToken> {
        let segment = self.segment()?;
        let is_valid =
            self.qualifier().is_none() && matches!(segment.kind, ast::PathSegmentKind::Name);
        is_valid.then_some(segment.syntax)
    }

    /// Whether the last name of this path is a `$root` that the syntax check reports:
    /// "hierarchical_identifier ::= [ $root . ] { identifier [ [ constant_expression ] ] . }
    /// identifier" (Verilog-AMS 2023, Syntax 6-9), so `$root` stands in front of the first
    /// name of a path. It is no name by itself (`$root`, `m.$root`), and it stands behind
    /// no name and behind no other `$root` (`zz.$root.g`, `$root.$root.g`).
    pub fn is_misplaced_root(&self) -> bool {
        self.segment_kind() == Some(PathSegmentKind::Root)
            && (self.parent_path().is_none() || self.qualifier().is_some())
    }
}
#[derive(PartialEq, Eq, Debug, Clone)]
pub struct PathSegment {
    pub syntax: SyntaxToken,
    pub kind: PathSegmentKind,
}

impl PathSegment {
    pub fn parent_path(&self) -> Option<ast::Path> {
        self.syntax.parent().and_then(ast::Path::cast)
    }
}

#[derive(PartialEq, Eq, Debug, Clone, Copy)]
pub enum PathSegmentKind {
    Root,
    Name,
}

impl ast::Expr {
    pub fn as_raw_ident(&self) -> Option<SyntaxToken> {
        self.as_path()?.as_raw_ident()
    }

    pub fn as_path(&self) -> Option<Path> {
        if let ast::Expr::PathExpr(path_expr) = self {
            path_expr.path()
        } else {
            None
        }
    }

    /// If this expression is a bus bit-select (`base[index]`), returns the base path and the
    /// (unevaluated) index expression. A bit of a bus has one index (`x[i][j]` is an
    /// element of an array with two ranges).
    pub fn as_bit_select(&self) -> Option<(Path, ast::Expr)> {
        if let ast::Expr::BitSelectExpr(bit_select) = self {
            if bit_select.indices().count() != 1 {
                return None;
            }
            Some((bit_select.base()?, bit_select.index()?))
        } else {
            None
        }
    }
}

impl ast::Range {
    // if the range bound is missing we just assume inclusive here

    pub fn start_inclusive(&self) -> bool {
        self.l_brack_token().is_some()
    }

    pub fn end_inclusive(&self) -> bool {
        self.r_brack_token().is_some()
    }

    pub fn start(&self) -> Option<ast::Expr> {
        support::children(self.syntax()).next()
    }

    pub fn end(&self) -> Option<ast::Expr> {
        support::children(self.syntax()).nth(1)
    }
}

impl ast::IfStmt {
    pub fn then_branch(&self) -> Option<ast::Stmt> {
        support::children(self.syntax()).next()
    }

    pub fn else_branch(&self) -> Option<ast::Stmt> {
        support::children(self.syntax()).nth(1)
    }
}

impl ast::ModuleDecl {
    pub fn analog_behaviour(&self) -> impl Iterator<Item = Stmt> {
        support::children::<AnalogBehaviour>(self.syntax())
            .filter(|it| it.initial_token().is_none())
            .filter_map(|it| it.stmt())
    }

    pub fn analog_initial_behaviour(&self) -> impl Iterator<Item = Stmt> {
        support::children::<AnalogBehaviour>(self.syntax())
            .filter(|it| it.initial_token().is_some())
            .filter_map(|it| it.stmt())
    }

    pub fn body_ports(&self) -> AstChildren<ast::BodyPortDecl> {
        support::children(self.syntax())
    }

    /// The names of the ports in the order of the header (`module foo(p, n, bus);`), a bus
    /// port once: the ports as an instantiation connects them, by order or by name.
    ///
    /// They are read from the header and not from the nodes of the module, where the bits
    /// of a vectored port beyond its first stand wherever its `[msb:lsb]` range is
    /// declared in the body of the module, and not at the place of the port.
    pub fn header_port_names(&self) -> Vec<Name> {
        let Some(ports) = self.module_ports() else { return Vec::new() };
        ports
            .ports()
            .flat_map(|port| match port.kind() {
                ModulePortKind::Name(name) => vec![name.as_name()],
                ModulePortKind::PortDecl(decl) => decl.names().map(|n| n.as_name()).collect(),
            })
            .collect()
    }
}

impl ast::ModulePort {
    pub fn kind(&self) -> ModulePortKind {
        support::child(&self.syntax).unwrap()
    }
}

// A name and a declaration of the list are each inside a `ModulePort` node, not children of
// the list itself.
impl ast::ModulePorts {
    pub fn declarations(&self) -> impl Iterator<Item = ast::PortDecl> {
        self.ports().filter_map(|port| support::child(port.syntax()))
    }

    pub fn names(&self) -> impl Iterator<Item = ast::Name> {
        self.ports().filter_map(|port| support::child(port.syntax()))
    }
}

#[derive(Clone, Copy, Eq, PartialEq)]
pub enum AssignOp {
    Contribute,
    Assign,
    IndirectBranch,
}

impl_debug! {
    match AssignOp{
        AssignOp::Contribute => "<+";
        AssignOp::Assign => "=";
        AssignOp::IndirectBranch => ":";
    }
}

impl Assign {
    pub fn op(&self) -> Option<AssignOp> {
        if support::token(self.syntax(), T![=]).is_some() {
            Some(AssignOp::Assign)
        } else if support::token(self.syntax(), T![<+]).is_some() {
            Some(AssignOp::Contribute)
        } else if support::token(self.syntax(), T![:]).is_some() {
            Some(AssignOp::IndirectBranch)
        } else {
            None
        }
    }

    pub fn lval(&self) -> Option<ast::Expr> {
        support::child(self.syntax())
    }

    pub fn rval(&self) -> Option<ast::Expr> {
        support::children(self.syntax()).nth(1)
    }
}

impl ForStmt {
    pub fn init(&self) -> Option<Stmt> {
        support::child(self.syntax())
    }

    pub fn incr(&self) -> Option<Stmt> {
        support::children(self.syntax()).nth(1)
    }

    pub fn for_body(&self) -> Option<Stmt> {
        support::children(self.syntax()).nth(2)
    }
}

impl EventStmt {
    /// The events of the event expression (separated by `or` or `,`)
    pub fn events(&self) -> AstChildren<Event> {
        support::children(self.syntax())
    }
}

impl Event {
    pub fn sim_phases(&self) -> AstChildTokens<StrLit> {
        support::child_token(self.syntax())
    }
}

impl ArgList {
    /// The nodes of the positions of the list: an expression, or NULL_ARG for a null
    /// argument (a position that is left empty)
    fn positions(&self) -> impl Iterator<Item = SyntaxNode> {
        self.syntax().children().filter(|arg| arg.kind() == NULL_ARG || Expr::can_cast(arg.kind()))
    }

    /// The arguments in the order of the source, `None` for a null argument as the second
    /// one of `cross(expr, , time_tol)`. [`args`](Self::args) skips the null arguments.
    pub fn args_or_null(&self) -> impl Iterator<Item = Option<Expr>> {
        self.positions().map(Expr::cast)
    }

    /// The null arguments with their positions in the list (counted from 0)
    pub fn null_args(&self) -> impl Iterator<Item = (usize, SyntaxNode)> {
        self.positions().enumerate().filter(|(_, arg)| arg.kind() == NULL_ARG)
    }

    /// The null arguments of a call of a function that takes none, with their positions
    /// in the list (counted from 0). One comma behind the last argument, as in
    /// `pow(x, 2, )`, leaves no null argument there: it is ignored, as it was before null
    /// arguments were parsed.
    pub fn null_args_but_trailing_comma(&self) -> impl Iterator<Item = (usize, SyntaxNode)> {
        let kinds: Vec<_> = self
            .syntax()
            .children_with_tokens()
            .map(|element| element.kind())
            .filter(|kind| !kind.is_trivia())
            .collect();
        // the list ends in an argument, a comma, nothing and the closing parenthesis
        let trailing_comma = match kinds[..] {
            [.., arg, T![,], NULL_ARG, T![')']] if Expr::can_cast(arg) => {
                Some(self.positions().count() - 1)
            }
            _ => None,
        };
        self.null_args().filter(move |(pos, _)| Some(*pos) != trailing_comma)
    }
}

/// A branch endpoint: a plain node reference (`gnd`), a bus bit-select (`bus[2]`) or a part
/// of a bus (`bus[1:2]`): "branch_terminal ::= net_identifier | net_identifier [
/// constant_expression ] | net_identifier [ constant_range_expression ]" (Verilog-AMS 2023,
/// Syntax 3-9). A name with more than one index (`bus[0][1]`) is none of them, and is kept
/// so that it can be reported.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BranchEndpoint {
    Plain(Path),
    BitSelect(Path, ast::Expr),
    PartSelect(ast::PartSelectExpr),
    Indices(ast::BitSelectExpr),
}

impl BranchEndpoint {
    fn from_expr(expr: &ast::Expr) -> Option<BranchEndpoint> {
        if let Some(path) = expr.as_path() {
            Some(BranchEndpoint::Plain(path))
        } else if let Some((base, index)) = expr.as_bit_select() {
            Some(BranchEndpoint::BitSelect(base, index))
        } else if let ast::Expr::PartSelectExpr(part) = expr {
            Some(BranchEndpoint::PartSelect(part.clone()))
        } else {
            match expr {
                ast::Expr::BitSelectExpr(select) if select.indices().count() > 1 => {
                    Some(BranchEndpoint::Indices(select.clone()))
                }
                _ => None,
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BranchKind {
    PortFlow(PortFlow),
    NodeGnd(BranchEndpoint),
    Nodes(BranchEndpoint, BranchEndpoint),
}

impl ast::BranchDecl {
    /// The names of the declaration, each with the range that is written behind it:
    /// "branch_identifier [ range ]" (Verilog-AMS 2023, Syntax 3-9). The parser has a
    /// range right behind its name.
    pub fn names_with_ranges(&self) -> impl Iterator<Item = (ast::Name, Option<ast::Range>)> {
        self.names().map(|name| {
            let range = name.syntax().next_sibling().and_then(ast::Range::cast);
            (name, range)
        })
    }

    pub fn branch_kind(&self) -> Option<BranchKind> {
        let nodes = self.arg_list()?;
        let node1 = nodes.args().next()?;
        let node2 = nodes.args().nth(1);

        let kind = match node2 {
            Some(node2) => BranchKind::Nodes(
                BranchEndpoint::from_expr(&node1)?,
                BranchEndpoint::from_expr(&node2)?,
            ),
            None => {
                if let Some(node) = BranchEndpoint::from_expr(&node1) {
                    BranchKind::NodeGnd(node)
                } else if let ast::Expr::PortFlow(port_flow) = node1 {
                    BranchKind::PortFlow(port_flow)
                } else {
                    return None;
                }
            }
        };

        Some(kind)
    }
}

#[derive(Debug, Eq, PartialEq, Clone, Copy)]
pub enum ConstraintKind {
    Exclude,
    From,
}

#[derive(Debug, Eq, PartialEq)]
pub enum ConstraintValue {
    Range(Range),
    Val(Expr),
}

impl Constraint {
    pub fn kind(&self) -> Option<ConstraintKind> {
        if self.from_token().is_some() {
            Some(ConstraintKind::From)
        } else if self.exclude_token().is_some() {
            Some(ConstraintKind::Exclude)
        } else {
            None
        }
    }

    pub fn val(&self) -> Option<ConstraintValue> {
        if let Some(range) = self.range() {
            Some(ConstraintValue::Range(range))
        } else {
            Some(ConstraintValue::Val(self.expr()?))
        }
    }

    /// The values of the constraint: a range, one value, or every value of a list. The
    /// values of a string parameter are given by a list, `from '{"a", "b"}` (Verilog-AMS
    /// 2023, 3.4.2), whose strings are the children of this node.
    pub fn vals(&self) -> Vec<ConstraintValue> {
        if let Some(range) = self.range() {
            vec![ConstraintValue::Range(range)]
        } else {
            support::children::<Expr>(self.syntax()).map(ConstraintValue::Val).collect()
        }
    }
}

impl Function {
    pub fn body(&self) -> AstChildren<Stmt> {
        support::children(self.syntax())
    }
}

impl ast::Call {
    /// Whether this is a call of a Laplace transform filter whose zeros may be a null
    /// argument, `laplace_zp` or `laplace_zd`. The zeros are the argument at position 1.
    ///
    /// Verilog-AMS 2023, 4.5.11: "The zeros argument may be represented as a null
    /// argument."
    pub fn takes_null_zeros(&self) -> bool {
        let fun = match self.function_ref() {
            Some(ast::FunctionRef::Path(path)) if path.qualifier().is_none() => {
                path.segment_token()
            }
            _ => None,
        };
        matches!(
            fun.as_ref().map(|fun| fun.text()),
            Some(kw::raw::laplace_zp | kw::raw::laplace_zd)
        )
    }

    /// The position of the first argument of this call that is an argument of a display
    /// task, any of which may be a null argument: 0 in a call of a display task. `None` in
    /// any other call.
    ///
    /// Verilog-AMS 2023, 9.4.1: "Each argument can be a quoted string, an expression
    /// which returns a value, or a null argument." and "Any null argument produces a
    /// single space character in the display."
    ///
    /// So for the file tasks that write, which "accept the same type of arguments as the
    /// tasks upon which they are based, with one exception: The first argument shall be
    /// either a multichannel descriptor or a file descriptor" (9.5.2): a null argument in
    /// the place of the descriptor is a string where an integer is expected.
    ///
    /// And for `$swrite`, which "is based on the $fwrite family of tasks and accepts the
    /// same type of arguments as the tasks upon which it is based, with one exception: The
    /// first argument to $swrite shall be a string variable to which the resulting string
    /// shall be written" (9.5.3). That variable must be given: the arguments behind it may
    /// be null. `$sformat` takes no null argument: its second argument is the format, and
    /// each conversion of the format takes a value.
    pub fn null_display_args(&self) -> Option<usize> {
        let fun = match self.function_ref() {
            Some(ast::FunctionRef::SysFun(fun)) => fun.sysfun_token(),
            _ => None,
        };
        match fun.as_ref().map(|fun| fun.text()) {
            Some(
                "$strobe" | "$display" | "$write" | "$monitor" | "$debug" | "$fdisplay" | "$fwrite"
                | "$fstrobe" | "$fmonitor" | "$fdebug",
            ) => Some(0),
            Some("$swrite") => Some(1),
            _ => None,
        }
    }
}
