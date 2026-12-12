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
//!
//! A parameter of the model whose default value or range reads a parameter of the instance
//! (`ParamInfo::follows_instance`, Verilog-AMS 2023, 6.3.4) is one of the model in the
//! descriptor, where its declaration puts it, and a parameter of the data of the instance:
//! the simulator sets it for the model, and the set-up of the instance works out its value
//! and checks its range ([`OsdiModelParam::Instance`]).

use std::ops::Range;

use hir::{CompilationDB, Parameter, ParameterArray};
use sim_back::ModuleInfo;

use crate::inst_data::{OsdiInstanceData, OsdiInstanceParam};
use crate::model_data::OsdiModelData;

/// A parameter of the model in the descriptor: the parameters of the module that it stands
/// for, more than one for an array.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OsdiModelParam {
    /// Their positions in `OsdiModelData::params`.
    Model(Range<u32>),
    /// Their positions in `OsdiInstanceData::params`: a parameter that follows the
    /// instance. What the simulator sets for the model is kept where the model keeps its
    /// values of the parameters of the instance.
    Instance(Range<u32>),
}

pub struct OsdiParamIds {
    /// The parameters of the instance in the descriptor, in the order of their ids (the
    /// first has the id 0): for each the positions in `OsdiInstanceData::params` of the
    /// parameters of the module that it stands for. More than one for an array.
    pub inst: Vec<Range<u32>>,
    /// The parameters of the model in the descriptor, in the order of their ids (the first
    /// has the id `inst.len()`), which is that of their declarations.
    pub model: Vec<OsdiModelParam>,
}

impl OsdiParamIds {
    pub fn new(
        db: &CompilationDB,
        info: &ModuleInfo,
        inst_data: &OsdiInstanceData<'_>,
        model_data: &OsdiModelData<'_>,
    ) -> OsdiParamIds {
        // of the data of the instance and none of the instance in the descriptor: a local
        // parameter (`ParamInfo::is_local`) and one that follows the instance
        let inst = groups(inst_data.params.keys().map(|param| match param {
            OsdiInstanceParam::User(param) => {
                (param.is_local(db) || info.params[param].follows_instance, param.array(db))
            }
            OsdiInstanceParam::Builtin(_) => (false, None),
        }));

        let mut model: Vec<OsdiModelParam> = Vec::new();
        for (param, param_info) in &info.params {
            let entry = if param_info.follows_instance {
                let pos = inst_data.params.get_index_of(&OsdiInstanceParam::User(*param));
                let pos = pos.expect("a parameter that follows the instance is in its data") as u32;
                OsdiModelParam::Instance(pos..pos + 1)
            } else if let Some(pos) = model_data.params.get_index_of(param) {
                debug_assert!(!param_info.is_instance && !param_info.is_local);
                OsdiModelParam::Model(pos as u32..pos as u32 + 1)
            } else {
                continue;
            };
            // an element behind the first one follows the element before it
            match (param.array(db), model.last_mut(), &entry) {
                (Some(array), Some(OsdiModelParam::Model(group)), OsdiModelParam::Model(new))
                | (
                    Some(array),
                    Some(OsdiModelParam::Instance(group)),
                    OsdiModelParam::Instance(new),
                ) if array.pos != 0 => {
                    assert_eq!(
                        new.start - group.start,
                        array.pos,
                        "the elements of {}",
                        array.name
                    );
                    group.end = new.end;
                }
                (Some(array), _, _) if array.pos != 0 => {
                    panic!("the elements of {} follow each other", array.name)
                }
                _ => model.push(entry),
            }
        }
        debug_assert_eq!(
            model.iter().map(|it| it.len()).sum::<usize>(),
            model_data.params.len()
                + info.params.values().filter(|info| info.follows_instance).count()
        );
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

    /// The id in the descriptor of the parameter at `pos` in `OsdiInstanceData::params`:
    /// that of its array if it is an element of one. It is among the parameters of the
    /// model for one that follows the instance. `None` for a local parameter, which the
    /// descriptor does not have.
    pub fn inst_id(&self, pos: u32) -> Option<u32> {
        if let Some(id) = self.inst.iter().position(|group| group.contains(&pos)) {
            return Some(id as u32);
        }
        let follows = |param: &OsdiModelParam| matches!(param, OsdiModelParam::Instance(group) if group.contains(&pos));
        self.model.iter().position(follows).map(|id| (self.inst.len() + id) as u32)
    }

    /// The id in the descriptor of the parameter of the model at `pos` in
    /// `OsdiModelData::params`: that of its array if it is an element of one.
    pub fn model_id(&self, pos: u32) -> u32 {
        let is_model = |param: &OsdiModelParam| matches!(param, OsdiModelParam::Model(group) if group.contains(&pos));
        let id = self.model.iter().position(is_model).unwrap();
        (self.inst.len() + id) as u32
    }

    /// The id in the descriptor of the output variable at `pos` in
    /// `OsdiInstanceData::opvars`.
    pub fn opvar_id(&self, pos: u32) -> u32 {
        self.num_params() + pos
    }
}

impl OsdiModelParam {
    /// The number of parameters of the module that it stands for: the elements of an array.
    #[allow(clippy::len_without_is_empty)]
    pub fn len(&self) -> usize {
        match self {
            OsdiModelParam::Model(group) | OsdiModelParam::Instance(group) => group.len(),
        }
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
