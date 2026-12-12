//! The parameters of a module as the simulator sees them.
//!
//! An array parameter (`parameter real c[0:3] = '{...};`, Verilog-AMS 2023, 3.4.4) is taken
//! apart where the declarations are read: in the module, and in the data of the model and
//! of the instance, every element is a parameter of its own, one after the other in the
//! order of the range. The descriptor puts the elements together again. There the array is
//! one parameter with `len` values (`OsdiParamOpvar::len`), `access` returns the address of
//! its first element, behind which the others follow, and the array is given as a whole.
//!
//! [`OsdiParamIds`] holds which parameters of the module make up a parameter of the
//! descriptor. Without an array every parameter of the descriptor is one parameter of the
//! module, and the id of a parameter is its position, as it was before arrays.
//!
//! A local parameter (`localparam`, Verilog-AMS 2023, 3.4.5, or a parameter of a named
//! block, 5.3.2) is a parameter of the module and of the data of the instance like any
//! other, and none of the descriptor: the simulator does not see it and cannot set it, so
//! that it is never given and always has the value of its expression.

use std::ops::Range;

use hir::{CompilationDB, Parameter, ParameterArray};

use crate::inst_data::{OsdiInstanceData, OsdiInstanceParam};
use crate::model_data::OsdiModelData;

pub struct OsdiParamIds {
    /// The parameters of the instance in the descriptor, in the order of their ids (the
    /// first has the id 0): for each the positions in `OsdiInstanceData::params` of the
    /// parameters of the module that it stands for. More than one for an array.
    pub inst: Vec<Range<u32>>,
    /// The parameters of the model in the descriptor, in the order of their ids (the first
    /// has the id `inst.len()`): for each the positions in `OsdiModelData::params`.
    pub model: Vec<Range<u32>>,
}

impl OsdiParamIds {
    pub fn new(
        db: &CompilationDB,
        inst_data: &OsdiInstanceData<'_>,
        model_data: &OsdiModelData<'_>,
    ) -> OsdiParamIds {
        let inst = groups(inst_data.params.keys().map(|param| match param {
            OsdiInstanceParam::User(param) => (param.is_local(db), param.array(db)),
            OsdiInstanceParam::Builtin(_) => (false, None),
        }));
        // a local parameter is one of the instance (`ParamInfo::is_local`)
        let model = groups(model_data.params.keys().map(|param| {
            debug_assert!(!param.is_local(db));
            (false, param.array(db))
        }));
        OsdiParamIds { inst, model }
    }

    /// The number of parameters of the instance in the descriptor.
    pub fn num_instance_params(&self) -> u32 {
        self.inst.len() as u32
    }

    /// The number of parameters in the descriptor, without the output variables.
    pub fn num_params(&self) -> u32 {
        (self.inst.len() + self.model.len()) as u32
    }

    /// The id in the descriptor of the parameter of the instance at `pos` in
    /// `OsdiInstanceData::params`: that of its array if it is an element of one. `None`
    /// for a local parameter, which the descriptor does not have.
    pub fn inst_id(&self, pos: u32) -> Option<u32> {
        self.inst.iter().position(|group| group.contains(&pos)).map(|id| id as u32)
    }

    /// The id in the descriptor of the parameter of the model at `pos` in
    /// `OsdiModelData::params`: that of its array if it is an element of one.
    pub fn model_id(&self, pos: u32) -> u32 {
        let group = self.model.iter().position(|group| group.contains(&pos)).unwrap();
        (self.inst.len() + group) as u32
    }

    /// The id in the descriptor of the output variable at `pos` in
    /// `OsdiInstanceData::opvars`.
    pub fn opvar_id(&self, pos: u32) -> u32 {
        self.num_params() + pos
    }
}

/// The name in the descriptor and the number of elements of the array that `param` is an
/// element of. `name` is the name of `param` with the path of its scope (`ParamInfo::name`):
/// the name of the array stands where that of its element does, `block.c` for
/// `block.c[0]`.
pub fn array_name_and_len(
    db: &CompilationDB,
    param: Parameter,
    name: &str,
) -> Option<(String, u32)> {
    let array = param.array(db)?;
    let scope = &name[..name.len() - param.name(db).len()];
    Some((format!("{scope}{}", array.name), array.len))
}

/// Puts the elements of each array together: `params` says for every parameter of a list
/// whether it is a local one, which is in no group, and whether it is an element of an
/// array and which.
fn groups(params: impl Iterator<Item = (bool, Option<ParameterArray>)>) -> Vec<Range<u32>> {
    let mut groups: Vec<Range<u32>> = Vec::new();
    // the array whose elements are still to come
    let mut open: Option<ParameterArray> = None;
    for (pos, (is_local, array)) in params.enumerate() {
        if is_local {
            // all elements of an array are local or none is
            assert!(open.is_none(), "the elements of an array follow each other");
            continue;
        }
        let pos = pos as u32;
        match array {
            Some(array) if array.pos != 0 => {
                // an element behind the first one follows the element before it
                let group = groups.last_mut().expect("an array starts with its first element");
                let first = open.take().expect("an array starts with its first element");
                assert_eq!(first.name, array.name, "the elements of an array follow each other");
                assert_eq!(pos - group.start, array.pos, "the elements of {}", array.name);
                group.end = pos + 1;
                if array.pos + 1 != array.len {
                    open = Some(array);
                }
            }
            _ => {
                assert!(open.is_none(), "the elements of an array follow each other");
                groups.push(pos..pos + 1);
                open = array.filter(|array| array.len > 1);
            }
        }
    }
    assert!(open.is_none(), "the elements of an array follow each other");
    groups
}
