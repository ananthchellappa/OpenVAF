use rowan::TextSize;
use stdx::{impl_display, pretty};
use text_size::TextRange;

use crate::{ast, AstPtr, SyntaxKind, SyntaxNodePtr};

#[derive(Eq, PartialEq, Debug, Clone, Hash)]
pub enum SyntaxError {
    UnexpectedToken {
        expected: pretty::List<Vec<SyntaxKind>>,
        found: SyntaxKind,
        span: TextRange,
        panic_end: Option<TextSize>,
        expected_at: Option<TextRange>,
        missing_delimiter: bool,
    },
    SurplusToken {
        found: SyntaxKind,
        span: TextRange,
    },
    MissingToken {
        expected: SyntaxKind,
        span: TextRange,
        expected_at: TextRange,
    },
    IllegalRootSegment {
        path_segment: TextRange,
        prefix: Option<TextRange>,
    },
    BlockItemsAfterStmt {
        items: Vec<AstPtr<ast::BlockItem>>,
        first_stmt: TextRange,
    },
    BlockItemsWithoutScope {
        items: Vec<AstPtr<ast::BlockItem>>,
        begin_token: TextRange,
    },
    FunItemsAfterBody {
        items: Vec<AstPtr<ast::FunctionItem>>,
        body: TextRange,
    },
    MultipleFunBodys {
        additional_bodys: Vec<TextRange>,
        body: AstPtr<ast::Stmt>,
    },
    FunWithoutBody {
        fun: TextRange,
    },
    /// A case statement with more than one default: "Use of multiple default statements in
    /// one case statement is illegal." (Verilog-AMS 2023, 5.8.3). The ranges are those of
    /// the keywords of the first two.
    SecondDefault {
        first: TextRange,
        second: TextRange,
    },
    IllegalBranchNodeCnt {
        arg_list: TextRange,
        cnt: usize,
    },
    IllegalBranchNodeExpr {
        single: bool,
        illegal_nodes: Vec<TextRange>,
    },
    /// A null argument (a position of an argument list that is left empty) where the
    /// argument must be given. `pos` counts from 1.
    IllegalNullArg {
        fun: String,
        pos: usize,
        range: TextRange,
    },
    /// An array of named events (`event a[0:3];`)
    EventArray {
        name: String,
        range: TextRange,
    },
    /// A hierarchical name where a named event is triggered or waited for
    /// (`-> top.a;`, `@(top.a)`)
    HierarchicalEventName {
        range: TextRange,
    },
    /// `x[i].mid`: the index of an element of an array of instances that is not written
    /// as an integer number
    InstanceIndex {
        range: TextRange,
    },
    /// An indexed part select (`a[0+:2]`, `br[3-:4]`: "constant_base_expression +:
    /// width_constant_expression", Verilog-AMS 2023, A.8.4 `constant_range_expression`)
    /// where a part of a bus or a range is written: as a terminal of a branch, behind
    /// the name of a branch and in a port connection. It is not supported. `range` is that
    /// of the brackets.
    IndexedPartSelect {
        range: TextRange,
    },
    /// The file is nested deeper than the syntax tree can be (`parser::MAX_DEPTH` nodes in
    /// one another), which is a limit of the compiler and none of the language. `range`
    /// is the token with which the level that is one too deep begins. It is the only
    /// error of the file: the tree has no node but one error node with every token.
    NestingLimit {
        range: TextRange,
    },
    /// An attribute instance in an attribute instance: "Nesting of attribute instances is
    /// disallowed." (Verilog-AMS 2023, 2.9). `range` is that of the inner one.
    NestedAttribute {
        range: TextRange,
    },
    /// An integer with a base (`4'b1001`, Verilog-AMS 2023, 2.6.1) that has no value as an
    /// integer of the analog language: `problem` says why
    BasedNumber {
        range: TextRange,
        problem: String,
    },
    IllegalInfToken {
        range: TextRange,
    },
    /// A real number whose exponent has no digit (`1e`, `1.5e+`)
    RealExponent {
        range: TextRange,
    },
    UnitsExpectedStringLiteral {
        range: TextRange,
    },
    IllegalDisciplineAttrIdent {
        range: TextRange,
    },

    IllegalNatureIdent {
        range: TextRange,
        /// `discipline.potential` / `discipline.flow` would be allowed here (nature parent)
        slot_allowed: bool,
    },
    IllegalAttriubte {
        range: TextRange,
        attr: &'static str,
        expected: &'static str,
    },

    ReservedIdentifier {
        src: SyntaxNodePtr,
        compat: bool,
        name: String,
    },

    DuplicatePort {
        pos: Vec<TextRange>,
        name: String,
    },

    PortNotDeclaredInModule {
        head: TextRange,
        pos: TextRange,
        name: String,
    },

    MixedModuleHead {
        module_ports: AstPtr<ast::ModulePorts>,
    },

    IllegalBodyPorts {
        head: TextRange,
        body_ports: Vec<TextRange>,
    },
    IllegalNetType {
        found: String,
        range: TextRange,
    },

    RangeConstraintForNonNumericParameter {
        param: String,
        range: TextRange,
        ty: TextRange,
    },
    /// A range of the values of a parameter whose bounds are two numbers, the first one
    /// above the second (`from [2:1]`)
    RangeBoundsReversed {
        range: TextRange,
    },
}

use SyntaxError::*;

impl_display! {
    match SyntaxError{
        UnexpectedToken {expected,found,..} => "unexpected token {}; expected {}", found, expected;
        SurplusToken {found,..} => "unexpected token {}", found;
        MissingToken{expected, ..} => "unexpected token; expected {}", expected;
        IllegalRootSegment { ..} =>  "$root is only allowed as a prefix";
        BlockItemsAfterStmt{..}  => "declarations in blocks are only allowed before the first stmt";
        BlockItemsWithoutScope { ..} => "declarations in blocks require an explicit scope";
        FunItemsAfterBody{..} => "functions may not contain any items after the function body";
        MultipleFunBodys{..} => "functions may only contain one body";
        FunWithoutBody {..} => "function is missing a body";
        SecondDefault {..} => "a case statement has more than one default";
        IllegalBranchNodeCnt { cnt,..} => "branch declaration require 1 or 2 nets; found {}", cnt;
        IllegalBranchNodeExpr{..} => "illegal expr was used to declare a branch node!";
        IllegalNullArg{fun, pos, ..} => "argument {} of '{}' must be given", pos, fun;
        EventArray{name, ..} => "named event '{}' is declared as an array, which is not supported", name;
        HierarchicalEventName{..} => "a hierarchical name of a named event is not supported";
        InstanceIndex{..} => "the index of an instance in a path must be an integer number";
        IndexedPartSelect{..} => "an indexed part select (`+:`, `-:`) is not supported here; write both bounds, `[left:right]`";
        NestingLimit{..} => "the source is nested more than {} levels deep", parser::MAX_DEPTH;
        NestedAttribute{..} => "attribute instances cannot be nested";
        BasedNumber{problem, ..} => "{}", problem;
        IllegalInfToken{..} => "unexpected token 'inf'; expected an expression";
        RealExponent{..} => "the exponent of a real number has no digits";
        UnitsExpectedStringLiteral{..} => "'units' attribute must be a string literal";
        IllegalDisciplineAttrIdent{..} => "illegal discipline attribute identifier!";
        IllegalNatureIdent{..} => "illegal nature identifier";
        IllegalAttriubte{attr,..} => "illegal value provided for {} attribute", attr;
        ReservedIdentifier{name,..} => "reserved keyword '{}' was used as an identifier",name;
        DuplicatePort{name,..} => "port '{}' was declared multiple times!",name;
        MixedModuleHead{..} => "module header contains mix of port references and port declarations";
        IllegalBodyPorts{..} => "ports declared in module head and body";
        IllegalNetType{found,..} => "{} nets are currently not supported!",found;
        RangeConstraintForNonNumericParameter{param,..} => "non-numeric parameter '{}' has range bounds", param;
        RangeBoundsReversed{..} => "the first bound of the range is above the second";
        PortNotDeclaredInModule{name,..} => "port '{name}' was not declared in the module head";
    }
}
