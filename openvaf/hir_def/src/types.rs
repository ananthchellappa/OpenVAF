use std::iter::successors;

// use std::iter::successors;
use stdx::impl_display;
// use stdx::impl_display;
use syntax::ast;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Type {
    Err,
    Real,
    Integer,
    Bool,
    String,
    Array { ty: Box<Type>, len: u32 },
    EmptyArray,
    Void,
}

use Type::*;
impl_display! {
    match Type{
        Err => "[missing]";
        Real => "real";
        Integer => "integer";
        Bool => "integer";
        Void => "void";
        String => "string";
        EmptyArray => "_[]";
        Array{ty,len: 0} => "{}[]",ty;
        array @ Array{..} => "{}{}", array.base_type(), array.display_ranges();
    }
}

impl Type {
    /// The ranges of an array type as an array of its size could be declared, the first
    /// range first: `[0:1][0:2]` for two times three values.
    fn display_ranges(&self) -> std::string::String {
        use std::fmt::Write;
        let mut ranges = std::string::String::new();
        let mut curr = self;
        while let Type::Array { ty, len } = curr {
            write!(ranges, "[0:{}]", len.saturating_sub(1)).unwrap();
            curr = ty;
        }
        ranges
    }

    pub fn is_numeric(&self) -> bool {
        matches!(self, Type::Real | Type::Integer | Type::Bool)
    }

    pub fn is_convertible_to(&self, dst: &Type) -> bool {
        match (dst, self) {
            (Type::Real, Type::Integer | Type::Bool)
            | (Type::Integer, Type::Bool)
            | (Type::Bool, Type::Integer)
            | (Type::Err, _)
            | (_, Type::Err)
            | (Type::EmptyArray, Type::Array { len: 0, .. })
            | (Type::Array { len: 0, .. }, Type::EmptyArray) => true,

            (Type::Array { .. }, Type::Array { .. }) => {
                self.dim() == dst.dim() && self.base_type().is_convertible_to(dst.base_type())
            }
            _ => dst == self,
        }
    }

    pub fn is_semantically_equivalent(&self, dst: &Type) -> bool {
        match (dst, self) {
            (Type::Integer, Type::Bool)
            | (Type::EmptyArray, Type::Array { len: 0, .. })
            | (Type::Array { len: 0, .. }, Type::EmptyArray)
            | (Type::Bool, Type::Integer) => true,

            (Type::Array { .. }, Type::Array { .. }) => {
                self.dim() == dst.dim()
                    && self.base_type().is_semantically_equivalent(dst.base_type())
            }

            _ => dst == self,
        }
    }

    pub fn union(&self, other: &Type) -> Option<Type> {
        match (self, other) {
            (Type::Real, Type::Integer | Type::Bool) | (Type::Integer | Type::Bool, Type::Real) => {
                Some(Type::Real)
            }
            (Type::Bool, Type::Integer) | (Type::Integer, Type::Bool) => Some(Type::Integer),

            (
                Type::EmptyArray | Type::Array { len: 0, .. },
                Type::EmptyArray | Type::Array { len: 0, .. },
            ) => Some(Type::EmptyArray),

            _ if self == other => Some(self.clone()),
            // arrays of one length: the union of the types of their elements. Two types
            // that are no arrays and none of the pairs above (a number and a string) have
            // none.
            (Type::Array { ty, len }, Type::Array { ty: other, len: other_len })
                if len == other_len =>
            {
                Some(Type::Array { ty: Box::new(ty.union(other)?), len: *len })
            }
            _ => None,
        }
    }

    pub fn base_type(&self) -> &Type {
        let mut curr = self;
        while let Type::Array { ty, .. } = curr {
            curr = ty
        }
        curr
    }

    #[must_use]
    pub fn to_dim(self, dim: &[u32]) -> Type {
        let mut ty = self;
        for len in dim.iter().rev().copied() {
            ty = Type::Array { ty: Box::new(ty), len };
        }
        ty
    }

    pub fn dim(&self) -> Vec<u32> {
        if let Type::Array { ref ty, len } = *self {
            let mut dims: Vec<_> = successors(Some((ty, len)), |(ty, _)| {
                if let Type::Array { ref ty, len } = ***ty {
                    Some((ty, len))
                } else {
                    None
                }
            })
            .map(|(_, len)| len)
            .collect();
            dims.reverse();
            dims
        } else {
            vec![]
        }
    }

    pub fn is_assignable_to(&self, dst: &Type) -> bool {
        self.is_convertible_to(dst)
            || (self.base_type().is_numeric()
                && dst.base_type().is_numeric()
                && self.dim() == dst.dim())
    }
}

pub trait AsType {
    fn as_type(&self) -> Type;
}

impl AsType for ast::Type {
    fn as_type(&self) -> Type {
        if self.integer_token().is_some() {
            Type::Integer
        } else if self.real_token().is_some() {
            Type::Real
        } else if self.string_token().is_some() {
            Type::String
        } else {
            Type::Err
        }
    }
}

impl AsType for Option<ast::Type> {
    fn as_type(&self) -> Type {
        self.as_ref().map_or(Type::Err, AsType::as_type)
    }
}

#[cfg(test)]
mod tests {
    use super::Type;

    fn array(ty: Type, len: u32) -> Type {
        Type::Array { ty: Box::new(ty), len }
    }

    /// The type of a list of values: that of all of them, if there is one
    #[test]
    fn union() {
        use Type::{Bool, Integer, Real, String};
        assert_eq!(Real.union(&Integer), Some(Real));
        assert_eq!(Bool.union(&Real), Some(Real));
        assert_eq!(Integer.union(&Bool), Some(Integer));
        assert_eq!(String.union(&String), Some(String));
        // a number and a string have no type in common
        for number in [Real, Integer, Bool] {
            assert_eq!(number.union(&String), None);
            assert_eq!(String.union(&number), None);
        }
        // arrays: the types of the elements of both count, and the shape
        assert_eq!(array(Integer, 2).union(&array(Real, 2)), Some(array(Real, 2)));
        assert_eq!(array(Real, 2).union(&array(Integer, 2)), Some(array(Real, 2)));
        let nested = |ty: Type| array(array(ty, 3), 2);
        assert_eq!(nested(Integer).union(&nested(Real)), Some(nested(Real)));
        assert_eq!(array(Real, 2).union(&array(String, 2)), None);
        assert_eq!(array(String, 2).union(&array(Integer, 2)), None);
        assert_eq!(array(Real, 2).union(&array(Real, 3)), None);
        assert_eq!(array(Real, 2).union(&Real), None);
        assert_eq!(Type::EmptyArray.union(&array(Real, 0)), Some(Type::EmptyArray));
    }
}
