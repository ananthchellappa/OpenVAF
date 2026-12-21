use stdx::{impl_debug, pretty};
use syntax::ast::{self, ConstExprValue, PathSegmentKind};
use syntax::name::{AsIdent, AsName, Name};

use crate::item_tree::bus_bit_name;

#[derive(PartialEq, Eq, Clone, Hash)]
pub struct Path {
    pub is_root_path: bool,
    pub segments: Vec<Name>,
}

impl Path {
    pub fn new_ident(ident: Name) -> Path {
        Path { is_root_path: false, segments: vec![ident] }
    }

    /// The path that `syntax` is. `$root` by itself is none, and a path with a `$root`
    /// behind a name is none (`zz.$root.g` is not `g`): "hierarchical_identifier ::= [
    /// $root . ] { identifier [ [ constant_expression ] ] . } identifier" (Verilog-AMS
    /// 2023, Syntax 6-9). The syntax check reports both (`$root is only allowed as a
    /// prefix`).
    pub fn resolve(syntax: ast::Path) -> Option<Path> {
        let behind_name = syntax.qualifiers().any(|qual| qual.is_misplaced_root());
        Path::resolve_names(syntax).filter(|path| !behind_name && !path.segments.is_empty())
    }

    /// The names of `syntax`. For `$root` by itself that is the path without a name, which
    /// the names behind it are added to.
    fn resolve_names(syntax: ast::Path) -> Option<Path> {
        let prefix =
            if let Some(qual) = syntax.qualifier() { Path::resolve_names(qual) } else { None };

        let segment = syntax.segment()?;

        match (prefix, segment.kind) {
            (Some(_), PathSegmentKind::Root) => None,
            (None, PathSegmentKind::Root) => Some(Path { is_root_path: true, segments: vec![] }),
            (None, PathSegmentKind::Name) => {
                Some(Path { is_root_path: false, segments: vec![segment.as_name()] })
            }

            (Some(mut prefix), PathSegmentKind::Name) => {
                // `x[0].mid`: the element 0 of the array of instances `x` is an instance
                // with the name `x[0]`, as the item tree has it. An index that is not
                // written as an integer number is a syntax error.
                if let Some(index) = syntax.qualifier_index() {
                    let ConstExprValue::Int(index) = index.as_constexprval()? else { return None };
                    let array = prefix.segments.pop()?;
                    prefix.segments.push(bus_bit_name(&array, index));
                }
                prefix.segments.push(segment.as_name());
                Some(prefix)
            }
        }
    }
}

impl AsIdent for Path {
    fn as_ident(&self) -> Option<Name> {
        match self.segments.as_slice() {
            [name] if !self.is_root_path => Some(name.clone()),
            _ => None,
        }
    }
}

impl_debug!(match Path{
    Path{is_root_path: false, segments} => "{}", pretty::List::path(segments.as_slice());
    Path{is_root_path: true, segments} => "$root.{}", pretty::List::path(segments.as_slice());
});
