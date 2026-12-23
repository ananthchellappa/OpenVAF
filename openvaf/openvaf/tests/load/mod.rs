use std::alloc::{alloc_zeroed, handle_alloc_error, Layout};
use std::cell::Cell;
use std::collections::hash_map::DefaultHasher;
use std::collections::BTreeMap;
use std::ffi::{c_char, CStr, CString};
use std::fmt::Debug;
use std::hash::{Hash, Hasher};
use std::mem::{align_of, size_of, swap};
use std::panic::catch_unwind;
use std::process::exit;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;
use std::{ptr, slice};

use anyhow::{bail, Result};
use bitflags::bitflags;
use camino::Utf8Path;
use libc::c_void;
use libloading::Library;
use stdx::format_to;
use stdx::iter::zip;

#[allow(warnings)]
mod osdi_0_5;

pub use osdi_0_5::*;

impl OsdiDescriptor {
    pub fn nodes(&self) -> &[OsdiNode] {
        // # SAFETY: OsdiDescriptor can only be constructed from FFI and is assumed to contain
        // valid data
        unsafe { slice::from_raw_parts(self.nodes, self.num_nodes as usize) }
    }

    pub fn params(&self) -> &[OsdiParamOpvar] {
        // # SAFETY: OsdiDescriptor can only be constructed from FFI and is assumed to contain
        // valid data
        unsafe { slice::from_raw_parts(self.param_opvar, self.num_params as usize) }
    }

    /// The output variables: they stand behind the parameters
    pub fn opvars(&self) -> &[OsdiParamOpvar] {
        // # SAFETY: OsdiDescriptor can only be constructed from FFI and is assumed to contain
        // valid data
        unsafe {
            slice::from_raw_parts(
                self.param_opvar.add(self.num_params as usize),
                self.num_opvars as usize,
            )
        }
    }

    /// The id of the output variable `name`, as `access` takes it
    pub fn opvar_id(&self, name: &str) -> u32 {
        let pos = self.opvars().iter().position(|opvar| unsafe { osdi_str(*opvar.name) } == name);
        self.num_params + pos.unwrap_or_else(|| panic!("no output variable '{name}'")) as u32
    }

    /// The id of the parameter `name`, as `access` takes it
    pub fn param_id(&self, name: &str) -> u32 {
        let pos = self.params().iter().position(|param| unsafe { osdi_str(*param.name) } == name);
        pos.unwrap_or_else(|| panic!("no parameter '{name}'")) as u32
    }

    pub fn collapsible(&self) -> &[OsdiNodePair] {
        // SAFETY: self.data is a valid allocation and the descriptor is assumed valid
        unsafe { slice::from_raw_parts(self.collapsible, self.num_collapsible as usize) }
    }

    pub fn noise(&self) -> &[OsdiNoiseSource] {
        // SAFETY: self.data is a valid allocation and the descriptor is assumed valid
        unsafe { slice::from_raw_parts(self.noise_sources, self.num_noise_src as usize) }
    }

    pub fn matrix_entries(&self) -> &[OsdiJacobianEntry] {
        // SAFETY: self.data is a valid allocation and the descriptor is assumed valid
        unsafe { slice::from_raw_parts(self.jacobian_entries, self.num_jacobian_entries as usize) }
    }

    pub fn transitions(&self) -> &[OsdiTransition] {
        if self.transition_count == 0 {
            return &[];
        }
        // SAFETY: the descriptor is assumed valid
        unsafe { slice::from_raw_parts(self.transitions, self.transition_count as usize) }
    }

    pub fn events(&self) -> &[OsdiEvent] {
        if self.event_count == 0 {
            return &[];
        }
        // SAFETY: the descriptor is assumed valid
        unsafe { slice::from_raw_parts(self.events, self.event_count as usize) }
    }

    /// The references of the stored quantities (`react_ref_off`): for every node the offset
    /// of its reference in the instance data, `u32::MAX` if the node has none. Empty for a
    /// module without `MODULEFLAG_REACT_REF`: its member has to be NULL.
    pub fn react_refs(&self) -> &[u32] {
        let name = unsafe { osdi_str(self.name) };
        if self.module_flags & MODULEFLAG_REACT_REF == 0 {
            assert!(
                self.react_ref_off.is_null(),
                "module '{name}': react_ref_off without MODULEFLAG_REACT_REF"
            );
            return &[];
        }
        assert!(
            !self.react_ref_off.is_null(),
            "module '{name}': MODULEFLAG_REACT_REF without react_ref_off"
        );
        // SAFETY: the descriptor is assumed valid
        unsafe { slice::from_raw_parts(self.react_ref_off, self.num_nodes as usize) }
    }

    pub fn check_init_result(&self, res: OsdiInitInfo) -> Result<()> {
        if (res.flags & EVAL_RET_FLAG_FATAL) != 0 {
            bail!("Verilog-A $fatal was called")
        }

        if res.num_errors != 0 {
            let mut msg = String::default();

            for i in 0..res.num_errors as usize {
                let err = unsafe { &*res.errors.add(i) };

                match err.code {
                    INIT_ERR_OUT_OF_BOUNDS => {
                        let param = unsafe { err.payload.parameter_id };
                        let param = unsafe { *self.params()[param as usize].name };
                        let param = unsafe { osdi_str(param) };
                        format_to!(msg, "value supplied for parameter '{param}' is out of bounds\n")
                    }

                    code => format_to!(msg, "unknown error: {code}\n"),
                }
            }

            msg.pop();
            bail!(msg)
        }
        Ok(())
    }

    pub fn new_model(&'static self) -> OsdiModel {
        OsdiModel {
            data: alloc(self.model_size as usize),
            descriptor: self,
            setup_paras: SetupParas::default(),
        }
    }
}

impl Drop for OsdiInitInfo {
    fn drop(&mut self) {
        // # SAFETY: this is save because OSDI api promises malloc allocated data and the struct can
        // only be constructed by FFI
        if self.num_errors != 0 && !self.errors.is_null() {
            unsafe {
                libc::free(self.errors as *mut c_void);
            }
        }
    }
}

pub(super) unsafe fn osdi_str(raw: *mut c_char) -> &'static str {
    CStr::from_ptr(raw).to_str().expect("All OSDI strings must be encoded in UTF-8")
}

#[allow(non_camel_case_types)]
type max_align_t = u128;
const MAX_ALIGN: usize = align_of::<max_align_t>();

fn aligned_size(size: usize) -> usize {
    (size + (MAX_ALIGN - 1)) / MAX_ALIGN
}

fn max_align_layout(size: usize) -> Layout {
    Layout::array::<max_align_t>(aligned_size(size)).unwrap()
}

fn alloc(size: usize) -> *mut c_void {
    if size == 0 {
        // create dangeling pointer for zero sized types
        return ptr::null_mut();
    }
    let layout = max_align_layout(size);
    // # Safety: this is save because we check for zst above
    let data = unsafe { alloc_zeroed(layout) } as *mut c_void;
    if data.is_null() {
        handle_alloc_error(layout)
    } else {
        data
    }
}

/// # Safety
/// `ptr` must be a pointer allocated by [`alloc`]
unsafe fn dealloc(ptr: *mut c_void, size: usize) {
    if ptr.is_null() {
        return;
    }

    let layout = max_align_layout(size);
    std::alloc::dealloc(ptr as *mut u8, layout)
}

/// The simulation parameters that a set-up is given (the `OsdiSimParas` of `setup_model` and
/// of `setup_instance`): the real ones and the string ones, each with its name. They are
/// not those of an evaluation, which the mock simulator has (`MockSimulation::simparams`).
/// Empty unless a test fills them: the set-up then gets two lists with nothing but their
/// end.
#[derive(Debug, Default, Clone)]
pub struct SetupParas {
    pub reals: Vec<(CString, f64)>,
    pub strs: Vec<(CString, CString)>,
}

impl SetupParas {
    /// Gives the real parameter `name` the value `val`
    pub fn set_real(&mut self, name: &str, val: f64) {
        let name = CString::new(name).unwrap();
        match self.reals.iter_mut().find(|(known, _)| *known == name) {
            Some(entry) => entry.1 = val,
            None => self.reals.push((name, val)),
        }
    }

    /// Gives the string parameter `name` the value `val`
    pub fn set_str(&mut self, name: &str, val: &str) {
        let name = CString::new(name).unwrap();
        let val = CString::new(val).unwrap();
        match self.strs.iter_mut().find(|(known, _)| *known == name) {
            Some(entry) => entry.1 = val,
            None => self.strs.push((name, val)),
        }
    }

    /// The lists as a call takes them. They point into `self`.
    fn lists(&self) -> ParaLists {
        let end = ptr::null_mut();
        let ptrs = |texts: &mut dyn Iterator<Item = &CString>| -> Vec<*mut c_char> {
            texts.map(|text| text.as_ptr() as *mut c_char).chain([end]).collect()
        };
        ParaLists {
            names: ptrs(&mut self.reals.iter().map(|(name, _)| name)),
            vals: self.reals.iter().map(|(_, val)| *val).collect(),
            names_str: ptrs(&mut self.strs.iter().map(|(name, _)| name)),
            vals_str: ptrs(&mut self.strs.iter().map(|(_, val)| val)),
        }
    }
}

/// The lists of [`SetupParas`] for one call: the names end with a null pointer
struct ParaLists {
    names: Vec<*mut c_char>,
    vals: Vec<f64>,
    names_str: Vec<*mut c_char>,
    vals_str: Vec<*mut c_char>,
}

impl ParaLists {
    /// What the call is given. Without a parameter of a kind that is what the set-up was
    /// given before there were such lists: the end of the names and no values.
    fn raw(&mut self) -> OsdiSimParas {
        let vals = if self.vals.is_empty() { ptr::null_mut() } else { self.vals.as_mut_ptr() };
        let vals_str =
            if self.vals_str.len() == 1 { ptr::null_mut() } else { self.vals_str.as_mut_ptr() };
        OsdiSimParas {
            names: self.names.as_mut_ptr(),
            vals,
            names_str: self.names_str.as_mut_ptr(),
            vals_str,
        }
    }
}

pub struct OsdiModel {
    pub descriptor: &'static OsdiDescriptor,
    pub data: *mut c_void,
    /// The simulation parameters that `setup_model()` is given
    pub setup_paras: SetupParas,
}

impl Drop for OsdiModel {
    fn drop(&mut self) {
        // SAFETY: this is save because we obtain data from `alloc`
        unsafe { dealloc(self.data, self.descriptor.model_size as usize) }
    }
}

impl OsdiModel {
    pub fn process_params(&self) -> Result<()> {
        let mut lists = self.setup_paras.lists();
        let mut sim_params = lists.raw();

        let mut res =
            OsdiInitInfo { flags: 0, num_errors: 0, errors: ptr::null_mut(), entity_seed: 0 };
        self.descriptor.setup_model(
            b"foo\0".as_ptr() as *mut c_void,
            self.data,
            &mut sim_params,
            &mut res,
        );
        self.descriptor.check_init_result(res)
    }

    pub fn set_real_param(&self, param: u32, val: f64) {
        let ptr = self.descriptor.access(ptr::null_mut(), self.data, param, ACCESS_FLAG_SET);
        let ptr = ptr as *mut f64;
        if ptr.is_null() {
            unreachable!("invalid parameter access")
        }
        unsafe { ptr.write(val) };
    }

    pub fn set_int_param(&self, param: u32, val: i32) {
        let ptr = self.descriptor.access(ptr::null_mut(), self.data, param, ACCESS_FLAG_SET);
        let ptr = ptr as *mut i32;
        if ptr.is_null() {
            unreachable!("invalid parameter access")
        }
        unsafe { ptr.write(val) };
    }

    /// Sets the array parameter `param` of the model: `vals` holds its elements from the
    /// left bound of its range to the right one, as many as the descriptor says (`len`)
    pub fn set_real_array_param(&self, param: u32, vals: &[f64]) {
        assert_eq!(self.descriptor.params()[param as usize].len as usize, vals.len());
        let ptr = self.descriptor.access(ptr::null_mut(), self.data, param, ACCESS_FLAG_SET);
        let ptr = ptr as *mut f64;
        if ptr.is_null() {
            unreachable!("invalid parameter access")
        }
        unsafe { ptr::copy_nonoverlapping(vals.as_ptr(), ptr, vals.len()) };
    }

    /// As [`OsdiModel::set_real_array_param`], for an array of integers
    pub fn set_int_array_param(&self, param: u32, vals: &[i32]) {
        assert_eq!(self.descriptor.params()[param as usize].len as usize, vals.len());
        let ptr = self.descriptor.access(ptr::null_mut(), self.data, param, ACCESS_FLAG_SET);
        let ptr = ptr as *mut i32;
        if ptr.is_null() {
            unreachable!("invalid parameter access")
        }
        unsafe { ptr::copy_nonoverlapping(vals.as_ptr(), ptr, vals.len()) };
    }

    /// The values of the array parameter `param` as the model holds them
    pub fn real_array_param(&self, param: u32) -> Vec<f64> {
        let len = self.descriptor.params()[param as usize].len as usize;
        let ptr = self.descriptor.access(ptr::null_mut(), self.data, param, 0);
        if ptr.is_null() {
            unreachable!("invalid parameter access")
        }
        unsafe { slice::from_raw_parts(ptr as *const f64, len) }.to_vec()
    }

    /// Where the model holds the parameter `param` (`access` without a flag): inside of
    /// its data, a value of the type `T` that `ty` (`PARA_TY_*`) stands for
    fn param_slot<T>(&self, param: u32, ty: u32) -> *const T {
        let info = &self.descriptor.params()[param as usize];
        assert_eq!(info.flags & PARA_TY_MASK, ty, "the type of parameter {param}");
        let ptr = self.descriptor.access(ptr::null_mut(), self.data, param, ACCESS_FLAG_READ);
        assert!(self.holds(ptr), "parameter {param}: {ptr:?} is not in the data of the model");
        ptr as *const T
    }

    /// Whether `ptr` points into the data of this model
    pub fn holds(&self, ptr: *mut c_void) -> bool {
        let start = self.data as usize;
        (start..start + self.descriptor.model_size as usize).contains(&(ptr as usize))
    }

    /// The value of the real parameter `param` as the model holds it
    pub fn real_param(&self, param: u32) -> f64 {
        unsafe { self.param_slot::<f64>(param, PARA_TY_REAL).read() }
    }

    /// The value of the integer parameter `param` as the model holds it
    pub fn int_param(&self, param: u32) -> i32 {
        unsafe { self.param_slot::<i32>(param, PARA_TY_INT).read() }
    }

    /// The value of the string parameter `param` as the model holds it
    pub fn str_param(&self, param: u32) -> &'static str {
        unsafe { osdi_str(self.param_slot::<*mut c_char>(param, PARA_TY_STR).read()) }
    }

    /// Whether the simulator has set the parameter `param` of the model
    pub fn param_given(&self, param: u32) -> bool {
        self.descriptor.given_flag_model(self.data, param) != 0
    }

    pub fn set_str_param(&self, param: u32, val: &'static CStr) {
        let ptr = self.descriptor.access(ptr::null_mut(), self.data, param, ACCESS_FLAG_SET);
        let ptr = ptr as *mut *const c_char;
        if ptr.is_null() {
            unreachable!("invalid parameter access")
        }
        unsafe { ptr.write(val.as_ptr()) };
    }

    pub fn new_instance(&self) -> OsdiInstance {
        OsdiInstance {
            descriptor: self.descriptor,
            data: alloc(self.descriptor.instance_size as usize),
            entity_seed: 0,
            setup_paras: SetupParas::default(),
        }
    }
}

pub struct OsdiInstance {
    pub descriptor: &'static OsdiDescriptor,
    pub data: *mut c_void,
    /// Passed to `setup_instance()` (seeds the random number generators)
    pub entity_seed: u32,
    /// The simulation parameters that `setup_instance()` is given
    pub setup_paras: SetupParas,
}

impl Drop for OsdiInstance {
    fn drop(&mut self) {
        unsafe { dealloc(self.data, self.descriptor.instance_size as usize) }
    }
}

impl OsdiInstance {
    pub fn matrix_ptrs_resist(&self) -> &[Cell<*mut f64>] {
        let ptr = self.data as *mut u8;
        // SAFETY: self.data is a valid allocation and the descriptor is assumed valid
        unsafe {
            let ptr =
                ptr.add(self.descriptor.jacobian_ptr_resist_offset as usize) as *mut Cell<*mut f64>;
            slice::from_raw_parts_mut(ptr, self.descriptor.num_jacobian_entries as usize)
        }
    }

    pub fn node_mapping(&self) -> &[Cell<u32>] {
        let ptr = self.data as *mut u8;
        // SAFETY: self.data is a valid allocation and the descriptor is assumed valid
        unsafe {
            let ptr = ptr.add(self.descriptor.node_mapping_offset as usize) as *mut Cell<u32>;
            slice::from_raw_parts_mut(ptr, self.descriptor.num_nodes as usize)
        }
    }

    pub fn collapsed(&self) -> &[bool] {
        let ptr = self.data as *mut u8;
        // SAFETY: self.data is a valid allocation and the descriptor is assumed valid
        unsafe {
            let ptr = ptr.add(self.descriptor.collapsed_offset as usize) as *mut bool;
            slice::from_raw_parts(ptr, self.descriptor.num_collapsible as usize)
        }
    }

    /// The same array as its bytes, for a caller that writes it as a simulator does between
    /// two calls of the set-up: zero where the pair is not marked. The compiled set-up
    /// stores 1 where it marks a pair.
    pub fn collapsed_marks(&self) -> &[Cell<u8>] {
        let ptr = self.data as *mut u8;
        // SAFETY: self.data is a valid allocation and the descriptor is assumed valid
        unsafe {
            let ptr = ptr.add(self.descriptor.collapsed_offset as usize) as *mut Cell<u8>;
            slice::from_raw_parts(ptr, self.descriptor.num_collapsible as usize)
        }
    }

    pub fn collapse_nodes(&self, connected_terminals: u32) -> Vec<u32> {
        let collapsed = self.collapsed();
        let node_mapping = self.node_mapping();
        let collapsible = self.descriptor.collapsible();

        let mut back_map: Vec<u32> = (connected_terminals..self.descriptor.num_nodes).collect();

        //  populate nodes with themselves
        for (node, node_mapping) in node_mapping.iter().enumerate() {
            node_mapping.set(node as u32)
        }

        for (candidate, is_collapsed) in zip(collapsible, collapsed) {
            if !is_collapsed {
                continue;
            }

            let from = candidate.node_1;
            let to = candidate.node_2;

            let mut mapped_from = node_mapping[from as usize].get();
            let mut collapse_to_gnd = to == u32::MAX;
            let mut mapped_to = if collapse_to_gnd {
                u32::MAX
            } else {
                let mapped = node_mapping[to as usize].get();
                collapse_to_gnd |= mapped == u32::MAX;
                mapped
            };

            // terminals cannot be collapsed
            if mapped_from < connected_terminals
                && (collapse_to_gnd || mapped_to < connected_terminals)
            {
                continue;
            }

            // ensure that to is always the smaller node
            if !collapse_to_gnd && mapped_from < mapped_to {
                swap(&mut mapped_from, &mut mapped_to)
            }

            // replace nodes mapped to from with to and reduce the number of nodes
            for dst in node_mapping {
                let mapping = dst.get();
                if mapping == mapped_from {
                    dst.set(mapped_to)
                } else if mapping > mapped_from && mapping != u32::MAX {
                    dst.set(mapping - 1)
                }
            }
            // public nodes can not be removed to no need to track them
            back_map.remove((mapped_from - connected_terminals) as usize);
        }

        back_map
    }

    pub fn process_params(
        &mut self,
        model: &OsdiModel,
        connected_terminals: u32,
        temp: f64,
    ) -> Result<Vec<u32>> {
        let mut lists = self.setup_paras.lists();
        let mut sim_params = lists.raw();

        let mut res = OsdiInitInfo {
            flags: INIT_HIDDEN_STATE,
            num_errors: 0,
            errors: ptr::null_mut(),
            entity_seed: self.entity_seed,
        };
        self.descriptor.setup_instance(
            b"foo\0".as_ptr() as *mut c_void,
            self.data,
            model.data,
            temp,
            connected_terminals,
            &mut sim_params,
            &mut res,
        );
        self.descriptor.check_init_result(res)?;
        let internal_nodes = self.collapse_nodes(connected_terminals);
        Ok(internal_nodes)
    }

    /// Sets the instance up once more, as a simulator does before a new analysis
    /// (`init_hidden_state`: the hidden state starts afresh, `INIT_HIDDEN_STATE`) or for
    /// another temperature (the hidden state is kept). The nodes of the instance stay
    /// those of its first set-up.
    pub fn setup_again(
        &self,
        model: &OsdiModel,
        connected_terminals: u32,
        temp: f64,
        init_hidden_state: bool,
    ) -> Result<()> {
        let mut lists = self.setup_paras.lists();
        let mut sim_params = lists.raw();
        let mut res = OsdiInitInfo {
            flags: if init_hidden_state { INIT_HIDDEN_STATE } else { 0 },
            num_errors: 0,
            errors: ptr::null_mut(),
            entity_seed: self.entity_seed,
        };
        self.descriptor.setup_instance(
            b"foo\0".as_ptr() as *mut c_void,
            self.data,
            model.data,
            temp,
            connected_terminals,
            &mut sim_params,
            &mut res,
        );
        self.descriptor.check_init_result(res)
    }

    /// Sets the array parameter `param` of the instance: `vals` holds its elements from the
    /// left bound of its range to the right one, as many as the descriptor says (`len`)
    pub fn set_real_array_param(&self, param: u32, vals: &[f64]) {
        assert_eq!(self.descriptor.params()[param as usize].len as usize, vals.len());
        let flags = ACCESS_FLAG_SET | ACCESS_FLAG_INSTANCE;
        let ptr = self.descriptor.access(self.data, ptr::null_mut(), param, flags);
        let ptr = ptr as *mut f64;
        if ptr.is_null() {
            unreachable!("invalid parameter access")
        }
        unsafe { ptr::copy_nonoverlapping(vals.as_ptr(), ptr, vals.len()) };
    }

    /// Sets the parameter `param` of the instance
    pub fn set_real_param(&self, param: u32, val: f64) {
        let flags = ACCESS_FLAG_SET | ACCESS_FLAG_INSTANCE;
        let ptr = self.descriptor.access(self.data, ptr::null_mut(), param, flags);
        let ptr = ptr as *mut f64;
        if ptr.is_null() {
            unreachable!("invalid parameter access")
        }
        unsafe { ptr.write(val) };
    }

    /// Sets the integer parameter `param` of the instance
    pub fn set_int_param(&self, param: u32, val: i32) {
        let flags = ACCESS_FLAG_SET | ACCESS_FLAG_INSTANCE;
        let ptr = self.descriptor.access(self.data, ptr::null_mut(), param, flags);
        let ptr = ptr as *mut i32;
        if ptr.is_null() {
            unreachable!("invalid parameter access")
        }
        unsafe { ptr.write(val) };
    }

    /// Sets the string parameter `param` of the instance
    pub fn set_str_param(&self, param: u32, val: &'static CStr) {
        let flags = ACCESS_FLAG_SET | ACCESS_FLAG_INSTANCE;
        let ptr = self.descriptor.access(self.data, ptr::null_mut(), param, flags);
        let ptr = ptr as *mut *const c_char;
        if ptr.is_null() {
            unreachable!("invalid parameter access")
        }
        unsafe { ptr.write(val.as_ptr()) };
    }

    /// Whether the simulator has set the parameter `param` of the instance
    pub fn param_given(&self, param: u32) -> bool {
        self.descriptor.given_flag_instance(self.data, param) != 0
    }

    /// Whether `ptr` points into the data of this instance
    pub fn holds(&self, ptr: *mut c_void) -> bool {
        let start = self.data as usize;
        (start..start + self.descriptor.instance_size as usize).contains(&(ptr as usize))
    }

    /// The values of the parameter `param` that this instance works with, as `access`
    /// gives them with `ACCESS_FLAG_INSTANCE` and without `ACCESS_FLAG_SET`: those of a
    /// parameter of the instance, or of a parameter of the model that is kept for each
    /// instance (its default value or its range reads a parameter of the instance). They
    /// are valid after the set-up of the instance. `None` where `access` returns NULL: a
    /// parameter of the model that has one value, that of the model.
    ///
    /// The values lie in the data of the instance, as many as the descriptor says (`len`,
    /// one if the parameter is no array), each of the type `T` that `ty` (`PARA_TY_*`)
    /// stands for.
    fn param_values<T: Copy>(&self, model: &OsdiModel, param: u32, ty: u32) -> Option<Vec<T>> {
        let info = &self.descriptor.params()[param as usize];
        assert_eq!(info.flags & PARA_TY_MASK, ty, "the type of parameter {param}");
        let ptr = self.descriptor.access(self.data, model.data, param, ACCESS_FLAG_INSTANCE);
        if ptr.is_null() {
            return None;
        }
        let len = info.len.max(1) as usize;
        let last = (ptr as *mut u8).wrapping_add(len * size_of::<T>() - 1) as *mut c_void;
        assert!(
            self.holds(ptr) && self.holds(last),
            "parameter {param}: {ptr:?} is not in the data of the instance"
        );
        assert_eq!(ptr as usize % align_of::<T>(), 0, "parameter {param}: {ptr:?}");
        Some(unsafe { slice::from_raw_parts(ptr as *const T, len) }.to_vec())
    }

    /// The value of the real parameter `param` that this instance works with, `None` if
    /// it has none of its own (see [`OsdiInstance::param_values`])
    pub fn real_param(&self, model: &OsdiModel, param: u32) -> Option<f64> {
        self.real_array_param(model, param).map(|vals| vals[0])
    }

    /// As [`OsdiInstance::real_param`], for an integer
    pub fn int_param(&self, model: &OsdiModel, param: u32) -> Option<i32> {
        self.int_array_param(model, param).map(|vals| vals[0])
    }

    /// As [`OsdiInstance::real_param`], for a string
    pub fn str_param(&self, model: &OsdiModel, param: u32) -> Option<&'static str> {
        self.str_array_param(model, param).map(|vals| vals[0])
    }

    /// As [`OsdiInstance::real_param`], for an array of reals: its elements from the left
    /// bound of its range to the right one
    pub fn real_array_param(&self, model: &OsdiModel, param: u32) -> Option<Vec<f64>> {
        self.param_values(model, param, PARA_TY_REAL)
    }

    /// As [`OsdiInstance::real_array_param`], for an array of integers
    pub fn int_array_param(&self, model: &OsdiModel, param: u32) -> Option<Vec<i32>> {
        self.param_values(model, param, PARA_TY_INT)
    }

    /// As [`OsdiInstance::real_array_param`], for an array of strings
    pub fn str_array_param(&self, model: &OsdiModel, param: u32) -> Option<Vec<&'static str>> {
        let vals: Vec<*mut c_char> = self.param_values(model, param, PARA_TY_STR)?;
        Some(vals.into_iter().map(|val| unsafe { osdi_str(val) }).collect())
    }

    /// The value of the real output variable `opvar` (see `OsdiDescriptor::opvar_id`), as the
    /// last evaluation with `CALC_OP` left it
    pub fn real_opvar(&self, model: &OsdiModel, opvar: u32) -> f64 {
        let ptr = self.descriptor.access(self.data, model.data, opvar, ACCESS_FLAG_INSTANCE);
        if ptr.is_null() {
            unreachable!("invalid access to an output variable")
        }
        unsafe { (ptr as *mut f64).read() }
    }

    /// The value of the integer output variable `opvar`
    pub fn int_opvar(&self, model: &OsdiModel, opvar: u32) -> i32 {
        let ptr = self.descriptor.access(self.data, model.data, opvar, ACCESS_FLAG_INSTANCE);
        if ptr.is_null() {
            unreachable!("invalid access to an output variable")
        }
        unsafe { (ptr as *mut i32).read() }
    }

    /// The value of the string output variable `opvar`
    pub fn str_opvar(&self, model: &OsdiModel, opvar: u32) -> &'static str {
        let ptr = self.descriptor.access(self.data, model.data, opvar, ACCESS_FLAG_INSTANCE);
        if ptr.is_null() {
            unreachable!("invalid access to an output variable")
        }
        unsafe { osdi_str((ptr as *mut *mut c_char).read()) }
    }

    // pub fn set_real_param(&mut self, param: u32, val: f64) {
    //     let ptr =
    //         unsafe { self.descriptor.access(ptr::null_mut(), self.data, param, ACCESS_FLAG_SET) };
    //     let ptr = ptr as *mut f64;
    //     if ptr.is_null() {
    //         unreachable!("invalid parameter access")
    //     }
    //     unsafe { ptr.write(val) };
    // }
}

/// The library at `path`, loaded. The loader of the system gives the library that it already
/// has for a file name, whatever the file holds by now: a library that is built again at the
/// same place would be the one that was loaded first, and a test would look at that one. A
/// file that has changed since it was loaded here is therefore loaded from a copy with a name
/// of its own; an unchanged one is the library that is loaded already.
///
/// # Safety
/// `path` must be an OSDI 0.5 library compiled by OpenVAF
unsafe fn loaded(path: &Utf8Path) -> Result<&'static Library> {
    static LOADED: Mutex<BTreeMap<String, (u64, &'static Library)>> = Mutex::new(BTreeMap::new());
    static COPIES: AtomicUsize = AtomicUsize::new(0);

    let mut hasher = DefaultHasher::new();
    std::fs::read(path)?.hash(&mut hasher);
    let content = hasher.finish();
    let mut loaded = LOADED.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let lib = match loaded.get(path.as_str()) {
        Some((known, lib)) if *known == content => return Ok(*lib),
        None => Library::new(path.as_str())?,
        Some(_) => {
            let n = COPIES.fetch_add(1, Ordering::Relaxed);
            let copy = std::env::temp_dir()
                .join(format!("openvaf_loaded_{}_{n}.osdi", std::process::id()));
            std::fs::copy(path, &copy)?;
            let lib = Library::new(&copy);
            // the library stays loaded without its file; where the system does not let go of
            // a loaded file the copy stays
            let _ = std::fs::remove_file(&copy);
            lib?
        }
    };
    let lib: &'static Library = Box::leak(Box::new(lib));
    loaded.insert(path.as_str().to_owned(), (content, lib));
    Ok(lib)
}

pub unsafe fn load_osdi_lib(path: &Utf8Path) -> Result<&'static [OsdiDescriptor]> {
    let lib = loaded(path)?;

    let major_version: &u32 = *lib.get(b"OSDI_VERSION_MAJOR\0")?;
    let minor_version: &u32 = *lib.get(b"OSDI_VERSION_MINOR\0")?;

    if *major_version != 0 || *minor_version != 5 {
        bail!("invalid version v{major_version}.{minor_version}",);
    }

    let num_descriptors: &u32 = *lib.get(b"OSDI_NUM_DESCRIPTORS\0")?;
    let descriptors: *const OsdiDescriptor = *lib.get(b"OSDI_DESCRIPTORS\0")?;

    let descriptors: &[OsdiDescriptor] =
        slice::from_raw_parts(descriptors, *num_descriptors as usize);

    if let Ok(osdi_log_ptr) =
        lib.get::<*mut unsafe extern "C" fn(*mut c_void, *const c_char, u32)>(b"osdi_log\0")
    {
        osdi_log_ptr.write(osdi_log)
    }
    // a library that uses a file task is given the three entries, as by a simulator that
    // has them
    set_file_entries(lib, FileEntries::ALL);
    if let Ok(osdi_lim_table) = lib.get(b"OSDI_LIM_TABLE\0") {
        let lim_table_base: *mut OsdiLimFunction = *osdi_lim_table;
        let lim_table_len: &u32 = *lib.get(b"OSDI_LIM_TABLE_LEN\0")?;
        let lim_table = slice::from_raw_parts_mut(lim_table_base, *lim_table_len as usize);
        for lim_func in lim_table {
            if osdi_str(lim_func.name) == "pnjlim" {
                assert_eq!(lim_func.num_args, 2);
                let ptr: unsafe extern "C" fn(bool, *mut bool, f64, f64, f64, f64) -> f64 =
                    osdi_pnjlim;
                lim_func.func_ptr = ptr as *mut c_void;
            }
        }
    }
    Ok(descriptors)
}

/// Natures, disciplines and attributes tables of an OSDI library
pub struct NdaTables {
    pub natures: &'static [OsdiNature],
    pub disciplines: &'static [OsdiDiscipline],
    pub attributes: &'static [OsdiAttribute],
}

/// Loads the natures, disciplines and attributes tables (empty if not exported)
///
/// # Safety
/// `path` must be an OSDI 0.5 library compiled by OpenVAF
pub unsafe fn load_nda_tables(path: &Utf8Path) -> Result<NdaTables> {
    let lib = loaded(path)?;
    unsafe fn table<T>(lib: &Library, name: &[u8], len: &[u8]) -> &'static [T] {
        match (lib.get::<*const T>(name), lib.get::<*const u32>(len)) {
            (Ok(ptr), Ok(len)) => slice::from_raw_parts(*ptr, **len as usize),
            _ => &[],
        }
    }
    Ok(NdaTables {
        natures: table(lib, b"OSDI_NATURES\0", b"OSDI_NATURES_LEN\0"),
        disciplines: table(lib, b"OSDI_DISCIPLINES\0", b"OSDI_DISCIPLINES_LEN\0"),
        attributes: table(lib, b"OSDI_ATTRIBUTES\0", b"OSDI_ATTRIBUTES_LEN\0"),
    })
}

/// Which of the three entries of the file tasks (Verilog-AMS 2023, 9.5) a library is given,
/// or has: `osdi_fopen`, `osdi_fclose` and `osdi_fwrite`, global pointers of a library that
/// uses a file task. A simulator sets those that it has and leaves the others null.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FileEntries {
    pub open: bool,
    pub close: bool,
    pub write: bool,
}

impl FileEntries {
    pub const ALL: FileEntries = FileEntries { open: true, close: true, write: true };
    pub const NONE: FileEntries = FileEntries { open: false, close: false, write: false };
}

type OsdiFopen = unsafe extern "C" fn(*mut c_void, *const c_char, *const c_char) -> u32;
type OsdiFclose = unsafe extern "C" fn(*mut c_void, u32);
type OsdiFwrite = unsafe extern "C" fn(*mut c_void, u32, *mut c_char, u32);

/// Gives `lib` the entries of `given` and makes the others null. Returns which of the
/// three symbols the library has.
unsafe fn set_file_entries(lib: &Library, given: FileEntries) -> FileEntries {
    let mut has = FileEntries::NONE;
    if let Ok(ptr) = lib.get::<*mut Option<OsdiFopen>>(b"osdi_fopen\0") {
        ptr.write(given.open.then_some(osdi_fopen as OsdiFopen));
        has.open = true;
    }
    if let Ok(ptr) = lib.get::<*mut Option<OsdiFclose>>(b"osdi_fclose\0") {
        ptr.write(given.close.then_some(osdi_fclose as OsdiFclose));
        has.close = true;
    }
    if let Ok(ptr) = lib.get::<*mut Option<OsdiFwrite>>(b"osdi_fwrite\0") {
        ptr.write(given.write.then_some(osdi_fwrite as OsdiFwrite));
        has.write = true;
    }
    has
}

/// Gives the library at `path`, which is loaded, the entries of `given` and makes the
/// others null, as a simulator that has only those. Returns which of the three symbols
/// the library has.
///
/// # Safety
/// `path` must be an OSDI 0.5 library compiled by OpenVAF
pub unsafe fn provide_file_entries(path: &Utf8Path, given: FileEntries) -> Result<FileEntries> {
    let lib = loaded(path)?;
    Ok(set_file_entries(lib, given))
}

/// A call of one of the three entries of the file tasks, as a module made it
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FileCall {
    /// `osdi_fopen(handle, name, type)`: `ty` is `None` for a null pointer, `returned` is
    /// what the mock simulator answered
    Open { handle: String, name: String, ty: Option<String>, returned: u32 },
    /// `osdi_fclose(handle, descriptor)`
    Close { handle: String, descriptor: u32 },
    /// `osdi_fwrite(handle, descriptor, msg, lvl)`
    Write { handle: String, descriptor: u32, text: String, lvl: u32 },
}

/// The calls of the file entries since [`record_files`], and what `osdi_fopen` answers
struct FileRecord {
    calls: Vec<FileCall>,
    answers: Vec<u32>,
    opened: usize,
}

static FILES: Mutex<Option<FileRecord>> = Mutex::new(None);

/// Starts to record the calls of the entries of the file tasks, in their order.
/// `osdi_fopen` answers with `answers` in turn, and with the last of them once they are
/// used up (0 if there is none; 0 also while nothing is recorded).
pub fn record_files(answers: &[u32]) {
    *FILES.lock().unwrap() =
        Some(FileRecord { calls: Vec::new(), answers: answers.to_vec(), opened: 0 });
}

/// The number of calls recorded since [`record_files`]
pub fn files_recorded() -> usize {
    FILES.lock().unwrap().as_ref().map_or(0, |record| record.calls.len())
}

/// Returns the calls recorded since [`record_files`] and stops recording
pub fn take_files() -> Vec<FileCall> {
    FILES.lock().unwrap().take().map_or_else(Vec::new, |record| record.calls)
}

unsafe fn handle_name(handle: *mut c_void) -> String {
    CStr::from_ptr(handle as *const c_char).to_string_lossy().into_owned()
}

unsafe extern "C" fn osdi_fopen(
    handle: *mut c_void,
    name: *const c_char,
    ty: *const c_char,
) -> u32 {
    let call = catch_unwind(|| {
        let text = |ptr: *const c_char| CStr::from_ptr(ptr).to_string_lossy().into_owned();
        let mut files = FILES.lock().unwrap();
        let Some(record) = files.as_mut() else { return 0 };
        let returned = match record.answers.get(record.opened) {
            Some(&answer) => answer,
            None => record.answers.last().copied().unwrap_or(0),
        };
        record.opened += 1;
        record.calls.push(FileCall::Open {
            handle: handle_name(handle),
            name: text(name),
            ty: (!ty.is_null()).then(|| text(ty)),
            returned,
        });
        returned
    });
    call.unwrap_or(0)
}

unsafe extern "C" fn osdi_fclose(handle: *mut c_void, descriptor: u32) {
    let _ = catch_unwind(|| {
        if let Some(record) = FILES.lock().unwrap().as_mut() {
            record.calls.push(FileCall::Close { handle: handle_name(handle), descriptor });
        }
    });
}

unsafe extern "C" fn osdi_fwrite(handle: *mut c_void, descriptor: u32, msg: *mut c_char, lvl: u32) {
    let _ = catch_unwind(|| {
        let text = CStr::from_ptr(msg).to_string_lossy().into_owned();
        if let Some(calls) = CALLS.lock().unwrap().as_mut() {
            let text = text.clone();
            calls.push(SimCall::Write { handle: handle_name(handle), descriptor, lvl, text });
        }
        if let Some(record) = FILES.lock().unwrap().as_mut() {
            record.calls.push(FileCall::Write {
                handle: handle_name(handle),
                descriptor,
                text,
                lvl,
            });
        }
    });
    // The text is the simulator's, as that of `osdi_log` without LOG_FMT_ERR: allocated
    // with malloc by the module, freed here. Not on Windows, see `osdi_log`.
    if cfg!(not(windows)) {
        libc::free(msg as *mut c_void);
    }
}

/// A text that a library handed the mock simulator, through `osdi_log`, `osdi_fwrite` or
/// `osdi_monitor`
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SimCall {
    /// `osdi_log(handle, msg, lvl)`
    Log { handle: String, lvl: u32, text: String },
    /// `osdi_fwrite(handle, descriptor, msg, lvl)`
    Write { handle: String, descriptor: u32, lvl: u32, text: String },
    /// `osdi_monitor(handle, file, descriptor, msg, site, key, key_len)`: `key` holds the
    /// `key_len` bytes
    Monitor { handle: String, file: u32, descriptor: u32, text: String, site: u32, key: Vec<u8> },
}

/// The texts of the three entries since [`record_calls`], in the order of the calls
static CALLS: Mutex<Option<Vec<SimCall>>> = Mutex::new(None);

/// Starts to record the texts that modules hand over through `osdi_log`, `osdi_fwrite` and
/// `osdi_monitor`, in the order of the calls
pub fn record_calls() {
    *CALLS.lock().unwrap() = Some(Vec::new());
}

/// The number of texts recorded since [`record_calls`]
pub fn calls_recorded() -> usize {
    CALLS.lock().unwrap().as_ref().map_or(0, Vec::len)
}

/// Returns the texts recorded since [`record_calls`] and stops recording
pub fn take_calls() -> Vec<SimCall> {
    CALLS.lock().unwrap().take().unwrap_or_default()
}

type OsdiMonitor =
    unsafe extern "C" fn(*mut c_void, u32, u32, *mut c_char, u32, *const c_void, u32);

/// Gives the library at `path`, which is loaded, the entry `osdi_monitor` of the mock
/// simulator if `given`, and makes the pointer null otherwise, as a simulator that knows
/// nothing of it leaves it. Returns whether the library has the symbol: a library in which
/// a `$monitor` or `$fmonitor` can run in an evaluation has it (see the header).
///
/// # Safety
/// `path` must be an OSDI 0.5 library compiled by OpenVAF
pub unsafe fn provide_monitor(path: &Utf8Path, given: bool) -> Result<bool> {
    let lib = loaded(path)?;
    let Ok(ptr) = lib.get::<*mut Option<OsdiMonitor>>(b"osdi_monitor\0") else {
        return Ok(false);
    };
    ptr.write(given.then_some(osdi_monitor as OsdiMonitor));
    Ok(true)
}

/// The entry of `$monitor` and `$fmonitor` of the mock simulator: it records the call. It
/// compares nothing and shows nothing.
unsafe extern "C" fn osdi_monitor(
    handle: *mut c_void,
    file: u32,
    descriptor: u32,
    msg: *mut c_char,
    site: u32,
    key: *const c_void,
    key_len: u32,
) {
    let _ = catch_unwind(|| {
        if let Some(calls) = CALLS.lock().unwrap().as_mut() {
            // with a length of 0 the pointer may be null
            let key = match key_len {
                0 => Vec::new(),
                len => slice::from_raw_parts(key as *const u8, len as usize).to_vec(),
            };
            calls.push(SimCall::Monitor {
                handle: handle_name(handle),
                file,
                descriptor,
                text: CStr::from_ptr(msg).to_string_lossy().into_owned(),
                site,
                key,
            });
        }
    });
    // the text is the simulator's in every case, as that of `osdi_fwrite`
    if cfg!(not(windows)) {
        libc::free(msg as *mut c_void);
    }
}

/// A message that a module passed to `osdi_log`
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LogMessage {
    /// What the handle of the logging function points to (the mock simulator passes a name)
    pub handle: String,
    /// `LOG_LVL_*`, with `LOG_FMT_ERR` if the module could not format the message
    pub lvl: u32,
    pub msg: String,
}

/// The messages of all threads since [`record_log`], `None` while nothing is recorded
static LOG: Mutex<Option<Vec<LogMessage>>> = Mutex::new(None);

/// Starts to record the messages that modules pass to `osdi_log`
pub fn record_log() {
    *LOG.lock().unwrap() = Some(Vec::new());
}

/// Returns the messages recorded since [`record_log`] and stops recording
pub fn take_log() -> Vec<LogMessage> {
    LOG.lock().unwrap().take().unwrap_or_default()
}

unsafe extern "C" fn osdi_log(handle: *mut c_void, msg: *const c_char, lvl: u32) {
    let _ = catch_unwind(|| osdi_log_impl(handle, msg, lvl));
    // A message without LOG_FMT_ERR was allocated with malloc for the simulator, which frees
    // it (VACASK does). With LOG_FMT_ERR it is a string literal of the module.
    // Not on Windows: a module is linked against the UCRT, while this test binary may use
    // another C runtime (msvcrt in the MINGW64 environment), whose free() must not get it.
    if cfg!(not(windows)) && lvl & LOG_FMT_ERR == 0 {
        libc::free(msg as *mut c_void);
    }
}

unsafe extern "C" fn osdi_pnjlim(
    init: bool,
    check: *mut bool,
    vnew: f64,
    vold: f64,
    vt: f64,
    vcrit: f64,
) -> f64 {
    if let Ok((res, check_)) = catch_unwind(|| osdi_pnjlim_impl(init, vnew, vold, vt, vcrit)) {
        if check_ {
            *check = true;
        }
        res
    } else {
        exit(-1)
    }
}

// an incorrect implementation of pnjlim that makes testing easy
fn osdi_pnjlim_impl(init: bool, vnew: f64, vold: f64, vt: f64, vcrit: f64) -> (f64, bool) {
    if init {
        (vcrit, true)
    } else if vnew > vcrit && (vnew - vold).abs() > vt + vt {
        (vold + (vnew - vold) / 2.0, true)
    } else {
        (vnew, false)
    }
}

unsafe fn osdi_log_impl(handle: *mut c_void, msg: *const c_char, lvl: u32) {
    let instance = handle as *const c_char;
    let instance = CStr::from_ptr(instance).to_str().expect("all OSDI strings must be valid utf-8");
    let msg = CStr::from_ptr(msg).to_str().expect("all OSDI strings must be valid utf-8");
    if let Some(log) = LOG.lock().unwrap().as_mut() {
        log.push(LogMessage { handle: instance.to_owned(), lvl, msg: msg.to_owned() });
    }
    if let Some(calls) = CALLS.lock().unwrap().as_mut() {
        calls.push(SimCall::Log { handle: instance.to_owned(), lvl, text: msg.to_owned() });
    }

    if (lvl & LOG_FMT_ERR) == 0 {
        match lvl & LOG_LVL_MASK {
            LOG_LVL_DEBUG => println!("debug {instance} - {msg}"),
            LOG_LVL_DISPLAY => println!("display {instance} - {msg}"),
            LOG_LVL_INFO => println!("info {instance} - {msg}"),
            LOG_LVL_WARN => println!("warn {instance} - {msg}"),
            LOG_LVL_ERR => println!("err {instance} - {msg}"),
            LOG_LVL_FATAL => println!("fatal {instance} - FATAL {msg}"),
            _ => println!("{instance} - UNKNOWN_LOG_LVL {msg}"),
        }
    } else {
        println!("{instance} - failed to format\"{msg}\"")
    }
}

impl Debug for OsdiDescriptor {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        macro_rules! w {
            ($($tt: tt)*) => {
                write!(f, $($tt)*)?;
            };
        }
        macro_rules! wn {
            ($($tt: tt)*) => {
                writeln!(f, $($tt)*)?;
            };
        }

        unsafe {
            for param in self.params() {
                w!("param ");
                for i in 0..=param.num_alias {
                    if i != 0 {
                        w!(", ");
                    }
                    w!("{:?}", osdi_str(*param.name.add(i as usize)));
                }
                wn!();
                let desc = osdi_str(param.description);
                let units = osdi_str(param.units);
                let ty = ParameterFlags::from_bits(param.flags).unwrap();
                wn!("units = {units:?}, desc = {desc:?}, flags = {ty:?}");
                // an array parameter: the number of its values
                if param.len != 0 {
                    wn!("len = {}", param.len);
                }
            }

            wn!();
            wn!("{} terminals", self.num_terminals);
            for node in self.nodes() {
                let flow = if node.is_flow { "(flow)" } else { "" };
                wn!(
                    "node{flow} {:?} units = {:?}, runits = {:?}",
                    osdi_str(node.name),
                    osdi_str(node.units),
                    osdi_str(node.residual_units)
                );
                // Residual offsets are arch-specific (depend on struct alignment)
                // so we omit them from snapshots to allow cross-platform testing
            }
            // the nodes with a reference of their stored quantity (the offsets are
            // arch-specific), nothing for a module without one
            for (node, &offset) in zip(self.nodes(), self.react_refs()) {
                if offset != u32::MAX {
                    wn!("reference {:?}", osdi_str(node.name));
                }
            }
            for matrix_entry in self.matrix_entries() {
                let hi = self.nodes()[matrix_entry.nodes.node_1 as usize].name;
                let lo = self.nodes()[matrix_entry.nodes.node_2 as usize].name;
                wn!(
                    "jacobian ({}, {}) {:?}",
                    osdi_str(hi),
                    osdi_str(lo),
                    JacobianFlags::from_bits(matrix_entry.flags).unwrap(),
                );
                // react_ptr offset is arch-specific, omitted for cross-platform testing
            }
            for OsdiNodePair { node_1, node_2 } in self.collapsible() {
                let hi = self.nodes()[*node_1 as usize].name;
                let lo = if *node_2 == u32::MAX {
                    "gnd"
                } else {
                    osdi_str(self.nodes()[*node_2 as usize].name)
                };
                wn!("collapsible ({}, {})", osdi_str(hi), lo);
            }
            for OsdiNoiseSource { name, nodes: OsdiNodePair { node_1, node_2 } } in self.noise() {
                let hi = self.nodes()[*node_1 as usize].name;
                let lo = if *node_2 == u32::MAX {
                    "gnd"
                } else {
                    osdi_str(self.nodes()[*node_2 as usize].name)
                };
                wn!("noise {:?} ({}, {})", osdi_str(*name), osdi_str(hi), lo);
            }
            wn!("{} states", self.num_states);
            wn!("has bound_step {}", self.bound_step_offset != u32::MAX);
            // instance_size and model_size are arch-specific (depend on struct alignment)
            // so we omit them from snapshots to allow cross-platform testing
            Ok(())
        }
    }
}

bitflags! {
    #[derive(Copy, Clone, PartialEq, Eq, Debug)]
    pub struct JacobianFlags: u32 {
        const JACOBIAN_ENTRY_RESIST = JACOBIAN_ENTRY_RESIST;
        const JACOBIAN_ENTRY_REACT = JACOBIAN_ENTRY_REACT;
        const JACOBIAN_ENTRY_RESIST_CONST = JACOBIAN_ENTRY_RESIST_CONST;
        const JACOBIAN_ENTRY_REACT_CONST = JACOBIAN_ENTRY_REACT_CONST;
        const JACOBIAN_ENTRY_RESIST_WEAK_CONST = JACOBIAN_ENTRY_RESIST_WEAK_CONST;
        const JACOBIAN_ENTRY_REACT_WEAK_CONST = JACOBIAN_ENTRY_REACT_WEAK_CONST;
    }
}

bitflags! {
    #[derive(Copy, Clone, PartialEq, Eq, Debug)]
    pub struct ParameterFlags: u32 {
        const PARA_TY_REAL  = PARA_TY_REAL;
        const PARA_TY_INT  = PARA_TY_INT;
        const PARA_TY_STR  = PARA_TY_STR;
        const PARA_KIND_MODEL  = PARA_KIND_MODEL;
        const PARA_KIND_INST  = PARA_KIND_INST;
        const PARA_KIND_OPVAR  = PARA_KIND_OPVAR;
    }
}

bitflags! {
    #[derive(Copy, Clone, PartialEq, Eq, Debug)]
    pub struct EvalFlags: u32 {
        const CALC_RESIST_RESIDUAL = CALC_RESIST_RESIDUAL;
        const CALC_REACT_RESIDUAL = CALC_REACT_RESIDUAL;
        const CALC_RESIST_JACOBIAN = CALC_RESIST_JACOBIAN;
        const CALC_REACT_JACOBIAN = CALC_REACT_JACOBIAN;
        const CALC_NOISE = CALC_NOISE;
        const CALC_OP = CALC_OP;
        const CALC_RESIST_LIM_RHS = CALC_RESIST_LIM_RHS;
        const CALC_REACT_LIM_RHS = CALC_REACT_LIM_RHS;
        const ENABLE_LIM = ENABLE_LIM;
        const INIT_LIM = INIT_LIM;
        const ANALYSIS_NOISE = ANALYSIS_NOISE;
        const ANALYSIS_DC = ANALYSIS_DC;
        const ANALYSIS_AC = ANALYSIS_AC;
        const ANALYSIS_TRAN = ANALYSIS_TRAN;
        const ANALYSIS_IC = ANALYSIS_IC;
        const ANALYSIS_STATIC = ANALYSIS_STATIC;
        const ANALYSIS_NODESET = ANALYSIS_NODESET;
        const INITIAL_STEP = INITIAL_STEP;
        const FINAL_STEP = FINAL_STEP;
        const SCHEDULES_EVENTS = SCHEDULES_EVENTS;
    }
}

bitflags! {
    #[derive(Copy, Clone, PartialEq, Eq, Debug)]
    pub struct EvalRetFlags: u32 {
        const EVAL_RET_FLAG_LIM = EVAL_RET_FLAG_LIM;
        const EVAL_RET_FLAG_FATAL = EVAL_RET_FLAG_FATAL;
        const EVAL_RET_FLAG_FINISH = EVAL_RET_FLAG_FINISH;
        const EVAL_RET_FLAG_STOP = EVAL_RET_FLAG_STOP;
    }
}
