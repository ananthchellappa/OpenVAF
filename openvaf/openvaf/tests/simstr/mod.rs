//! The value of `$simparam$str` is the library's own copy of the text.
//!
//! "$simparam$str is similar to $simparam. However it is used for returning string-valued
//! simulation parameters." (Verilog-AMS 2023, 9.15) The simulator hands the text to one
//! call of the library: the set-up of the model, the set-up of the instance or an
//! evaluation. A module keeps the string longer than that: as the first value of a
//! variable, in a variable of the `analog initial` block (with `-s` the block runs at the
//! set-up), in a variable that keeps its value from one evaluation to the next (`-s`), in
//! an output variable, as the value of a string parameter whose default has the call. How
//! long the simulator keeps the text where it was is its own matter, so the library keeps
//! a copy in its table of texts (the one of `$swrite`): equal texts are one entry, and
//! nothing is freed while the library is loaded.
//!
//! The simulator of these tests has its texts in a memory of its own ([`Heap`]) and does
//! with a text what it likes once the call has returned ([`Way`]): it keeps it, writes
//! another text over it, frees it, or frees it and gives the next text at the same
//! address. At the end of a row it gives the whole memory back to the system. The module
//! reads its string after that. The sources are in `openvaf/test_data/simstr`; each is
//! compiled without `-s`, with it, and with `-O 0` in both ([`MODES`]). What is expected
//! is written by hand.

use std::alloc::{alloc, dealloc, Layout};
use std::collections::{BTreeMap, BTreeSet};
use std::ffi::{c_char, CStr, CString};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::Mutex;
use std::time::Instant;
use std::{ptr, thread};

use anyhow::{anyhow, bail};
use camino::Utf8PathBuf;
use libc::c_void;
use mini_harness::Result;
use openvaf::{CompilationTermination, LLVMCodeGenOptLevel};
use stdx::openvaf_test_data;

use crate::compile_opts;
use crate::file_tasks::{report, same};
use crate::load::{
    load_osdi_lib, osdi_str, record_log, take_log, EvalFlags, LogMessage, OsdiDescriptor,
    OsdiInitInfo, OsdiInstance, OsdiModel, OsdiSimInfo, OsdiSimParas, ACCESS_FLAG_INSTANCE,
    EVAL_RET_FLAG_FATAL, INIT_HIDDEN_STATE, LOG_LVL_FATAL,
};
use crate::mock_sim::MockSimulation;

/// Without `-s`, with it, and both with `-O 0`: what it is called, `compact`, and whether
/// the code is not optimized
const MODES: [(&str, bool, bool); 4] = [
    ("", true, false),
    (" (-s)", false, false),
    (" (-O 0)", true, true),
    (" (-s -O 0)", false, true),
];

type Libs = &'static [OsdiDescriptor];

/// What a step of a test gives, or why it could not be made
type Res<T = ()> = anyhow::Result<T>;

/// The modules of the source `file` of `openvaf/test_data/simstr`, compiled in the mode
/// `mode` of [`MODES`] and loaded. A source is compiled once for each mode.
fn load(file: &str, mode: usize) -> Res<Libs> {
    static COMPILED: Mutex<BTreeMap<(String, usize), Utf8PathBuf>> = Mutex::new(BTreeMap::new());
    let key = (file.to_owned(), mode);
    let mut compiled = COMPILED.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some(lib_file) = compiled.get(&key) {
        return Ok(unsafe { load_osdi_lib(lib_file)? });
    }
    let (flag, compact, unoptimized) = MODES[mode];
    let source = Utf8PathBuf::try_from(openvaf_test_data("simstr"))?.join(format!("{file}.va"));
    // the library goes to the folder of the temporary files, not beside the source
    let copy =
        Utf8PathBuf::try_from(std::env::temp_dir())?.join(format!("openvaf_{file}_{mode}.va"));
    std::fs::copy(&source, &copy)?;
    let mut opts = compile_opts(&copy, compact);
    if unoptimized {
        opts.opt_lvl = LLVMCodeGenOptLevel::LLVMCodeGenLevelNone;
    }
    let lib_file = match catch_unwind(AssertUnwindSafe(|| openvaf::compile(&opts))) {
        Ok(Ok(CompilationTermination::Compiled { lib_file })) => lib_file,
        Ok(Ok(CompilationTermination::FatalDiagnostic)) => bail!("{file} is refused{flag}"),
        Ok(Err(err)) => bail!("{file} is refused{flag}: {err:#}"),
        Err(_) => bail!("{file}{flag}: the compiler ends with a panic"),
    };
    let libs = unsafe { load_osdi_lib(&lib_file)? };
    compiled.insert(key, lib_file);
    Ok(libs)
}

/// The module `name` of `libs`
fn find(libs: Libs, name: &str) -> Res<&'static OsdiDescriptor> {
    libs.iter()
        .find(|desc| unsafe { osdi_str(desc.name) } == name)
        .ok_or_else(|| anyhow!("no module {name}"))
}

/// What the memory allocator of the process has given out, in bytes
#[cfg(all(target_os = "linux", target_env = "gnu"))]
fn allocated() -> usize {
    let info = unsafe { libc::mallinfo2() };
    info.uordblks + info.hblkhd
}

/// Whether [`allocated`] counts
const COUNTS_MEMORY: bool = cfg!(all(target_os = "linux", target_env = "gnu"));

#[cfg(not(all(target_os = "linux", target_env = "gnu")))]
fn allocated() -> usize {
    0
}

/// The memory in which the simulator of these tests has the texts of its string
/// parameters: one block of the system, which the simulator gives out in blocks of its
/// own. A text of the simulator is nowhere else, so that a string of a module that lies in
/// here ([`holds`](Self::holds)) is the simulator's pointer and not a copy. The memory goes
/// back to the system when the heap is dropped.
struct Heap {
    base: *mut u8,
    size: usize,
    /// The first byte that no block has had yet
    top: usize,
    /// The blocks in use: where they start, and their size
    used: BTreeMap<usize, usize>,
    /// The blocks that were freed, the last one freed last
    freed: Vec<(usize, usize)>,
}

impl Heap {
    /// A heap of `size` bytes
    fn new(size: usize) -> Heap {
        let base = unsafe { alloc(Heap::layout(size)) };
        assert!(!base.is_null(), "no memory for the heap of the simulator");
        Heap { base, size, top: 0, used: BTreeMap::new(), freed: Vec::new() }
    }

    fn layout(size: usize) -> Layout {
        Layout::from_size_align(size, 16).unwrap()
    }

    /// A block with `text` in it: sixteen bytes or a multiple of that. With `reuse` it is
    /// the block that was freed last, if the text fits into it; otherwise a block that no
    /// text has had yet.
    fn give(&mut self, text: &str, reuse: bool) -> *mut c_char {
        let need = (text.len() + 16) & !15;
        let (at, size) = match self.freed.last() {
            Some(&(at, size)) if reuse && size >= need => {
                self.freed.pop();
                (at, size)
            }
            _ => {
                let at = self.top;
                self.top += need;
                assert!(self.top <= self.size, "the heap of the simulator is full");
                (at, need)
            }
        };
        self.used.insert(at, size);
        // SAFETY: the block lies in the heap
        let block = unsafe { self.base.add(at) } as *mut c_char;
        self.write(block, text);
        block
    }

    /// Writes `text` over the text of the block at `at`
    fn write(&mut self, at: *mut c_char, text: &str) {
        let size = self.used[&(at as usize - self.base as usize)];
        assert!(text.len() < size, "the text does not fit into its block");
        // SAFETY: the block is `size` bytes of the heap
        unsafe {
            ptr::copy_nonoverlapping(text.as_ptr(), at as *mut u8, text.len());
            (at as *mut u8).add(text.len()).write(0);
        }
    }

    /// Frees the block at `at`. This allocator writes over a block that it gets back, as
    /// those of the systems do where they keep their lists in the freed blocks: `#` in
    /// every byte, and the end of a text.
    fn free(&mut self, at: *mut c_char) {
        let start = at as usize - self.base as usize;
        let size = self.used.remove(&start).expect("a block of the heap that is in use");
        // SAFETY: the block is `size` bytes of the heap
        unsafe {
            ptr::write_bytes(at as *mut u8, b'#', size - 1);
            (at as *mut u8).add(size - 1).write(0);
        }
        self.freed.push((start, size));
    }

    /// Whether the address `at` lies in the heap
    fn holds(&self, at: usize) -> bool {
        (self.base as usize..self.base as usize + self.size).contains(&at)
    }
}

impl Drop for Heap {
    fn drop(&mut self) {
        // SAFETY: `base` is from `alloc` with this layout
        unsafe { dealloc(self.base, Heap::layout(self.size)) }
    }
}

/// What the simulator does with a text when the call that was given it has returned
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Way {
    /// Nothing: the text stays where it is, as it is
    Keep,
    /// It writes another text of the same length over it (one character over the empty
    /// text)
    Overwrite,
    /// It frees the block
    Free,
    /// It frees the block and gives the next text that it has at the same address
    Reuse,
}

const WAYS: [Way; 4] = [Way::Keep, Way::Overwrite, Way::Free, Way::Reuse];

impl Way {
    fn after(self, heap: &mut Heap, at: *mut c_char, text: &str) {
        match self {
            Way::Keep => {}
            Way::Overwrite => heap.write(at, &"!".repeat(text.len().max(1))),
            Way::Free | Way::Reuse => heap.free(at),
        }
    }
}

/// The simulation parameters of one call: the string parameters `strs`, each a name and
/// where the simulator has its text, and no real parameter. The lists end with a null
/// pointer.
struct Paras {
    names: Vec<*mut c_char>,
    vals: Vec<*mut c_char>,
    end: *mut c_char,
}

impl Paras {
    fn new(strs: &[(&'static CStr, *mut c_char)]) -> Paras {
        let end = ptr::null_mut();
        Paras {
            names: strs.iter().map(|(name, _)| name.as_ptr() as *mut c_char).chain([end]).collect(),
            vals: strs.iter().map(|&(_, at)| at).chain([end]).collect(),
            end,
        }
    }

    /// The string parameter "cwd" with the text at `at`
    fn cwd(at: *mut c_char) -> Paras {
        Paras::new(&[(c"cwd", at)])
    }

    fn raw(&mut self) -> OsdiSimParas {
        OsdiSimParas {
            names: &mut self.end,
            vals: ptr::null_mut(),
            names_str: self.names.as_mut_ptr(),
            vals_str: self.vals.as_mut_ptr(),
        }
    }
}

/// The handle of every call, which the mock simulator reads as a name
const HANDLE: &CStr = c"foo";

/// What an evaluation at 1 V from a to b gave: the flow from a to b and its derivative by
/// the potential of a, and the lines of its display tasks
#[derive(Debug)]
struct Seen {
    flow: (f64, f64),
    lines: Vec<String>,
}

/// A model and one instance of it
struct Device {
    desc: &'static OsdiDescriptor,
    model: OsdiModel,
    instance: OsdiInstance,
    /// The nodes and the matrix, once the instance is set up
    sim: Option<MockSimulation>,
    time: f64,
}

impl Device {
    /// A model of `desc` and an instance of it. Neither is set up.
    fn new(desc: &'static OsdiDescriptor) -> Device {
        let model = desc.new_model();
        let instance = model.new_instance();
        Device { desc, model, instance, sim: None, time: 0.0 }
    }

    /// Gives the string parameter `want` of the model the text `text`. The text of a
    /// parameter is the simulator's, and this one stays.
    fn want(&self, text: &str) {
        let text: &'static CStr = Box::leak(CString::new(text).unwrap().into_boxed_c_str());
        self.model.set_str_param(self.desc.param_id("want"), text);
    }

    /// `setup_model` with the simulation parameters `paras`
    fn setup_model(&self, paras: &mut Paras) -> Res {
        let mut raw = paras.raw();
        let mut res =
            OsdiInitInfo { flags: 0, num_errors: 0, errors: ptr::null_mut(), entity_seed: 0 };
        self.desc.setup_model(HANDLE.as_ptr() as *mut c_void, self.model.data, &mut raw, &mut res);
        self.desc.check_init_result(res)
    }

    /// `setup_instance` with the simulation parameters `paras`
    fn setup_instance(&mut self, paras: &mut Paras) -> Res {
        let desc = self.desc;
        let mut raw = paras.raw();
        let mut res = OsdiInitInfo {
            flags: INIT_HIDDEN_STATE,
            num_errors: 0,
            errors: ptr::null_mut(),
            entity_seed: 0,
        };
        desc.setup_instance(
            HANDLE.as_ptr() as *mut c_void,
            self.instance.data,
            self.model.data,
            300.0,
            desc.num_terminals,
            &mut raw,
            &mut res,
        );
        desc.check_init_result(res)?;
        if self.sim.is_none() {
            let terminals = desc.num_terminals;
            let nodes = self.instance.collapse_nodes(terminals);
            self.sim = Some(self.instance.mock_nodes(terminals, nodes));
        }
        Ok(())
    }

    /// Both set-ups with the string parameter "cwd" at `at`
    fn setup(&mut self, at: *mut c_char) -> Res {
        self.setup_model(&mut Paras::cwd(at))?;
        self.setup_instance(&mut Paras::cwd(at))
    }

    /// `eval` of a transient analysis at 1 V from a to b with the simulation parameters
    /// `paras`, at the first point of the analysis if `first`: what it returned
    fn call(&mut self, paras: &mut Paras, first: bool) -> Res<u32> {
        let sim = self.sim.as_mut().ok_or_else(|| anyhow!("the instance is not set up"))?;
        sim.clear();
        sim.set_voltage("a", 1.0);
        sim.set_voltage("b", 0.0);
        let mut flags = EvalFlags::ANALYSIS_TRAN
            | EvalFlags::CALC_OP
            | EvalFlags::CALC_RESIST_RESIDUAL
            | EvalFlags::CALC_RESIST_JACOBIAN
            | EvalFlags::CALC_RESIST_LIM_RHS
            | EvalFlags::CALC_REACT_RESIDUAL
            | EvalFlags::CALC_REACT_JACOBIAN
            | EvalFlags::CALC_REACT_LIM_RHS;
        if first {
            flags |= EvalFlags::INITIAL_STEP;
        }
        let mut info = OsdiSimInfo {
            paras: paras.raw(),
            abstime: self.time,
            prev_solve: sim.solve.as_ptr() as *mut f64,
            prev_state: sim.state_1.as_mut_ptr(),
            next_state: sim.state_2.as_mut_ptr(),
            flags: flags.bits(),
            dt: 1e-9,
        };
        let handle = HANDLE.as_ptr() as *mut c_void;
        Ok(self.desc.eval(handle, self.instance.data, self.model.data, &mut info))
    }

    /// `times` evaluations as [`call`](Self::call), one after the other, with nothing in
    /// between: the flags that they returned, all in one
    fn repeat(&mut self, paras: &mut Paras, times: usize) -> Res<u32> {
        let sim = self.sim.as_mut().ok_or_else(|| anyhow!("the instance is not set up"))?;
        sim.clear();
        sim.set_voltage("a", 1.0);
        sim.set_voltage("b", 0.0);
        let flags = EvalFlags::ANALYSIS_TRAN
            | EvalFlags::CALC_OP
            | EvalFlags::CALC_RESIST_RESIDUAL
            | EvalFlags::CALC_RESIST_JACOBIAN;
        let mut info = OsdiSimInfo {
            paras: paras.raw(),
            abstime: self.time,
            prev_solve: sim.solve.as_ptr() as *mut f64,
            prev_state: sim.state_1.as_mut_ptr(),
            next_state: sim.state_2.as_mut_ptr(),
            flags: flags.bits(),
            dt: 1e-9,
        };
        let handle = HANDLE.as_ptr() as *mut c_void;
        let (instance, model) = (self.instance.data, self.model.data);
        let mut ret = 0;
        for _ in 0..times {
            ret |= self.desc.eval(handle, instance, model, &mut info);
        }
        Ok(ret)
    }

    /// An evaluation as [`call`](Self::call) that the simulator accepts
    fn eval(&mut self, paras: &mut Paras, first: bool) -> Res<Seen> {
        record_log();
        let ret = self.call(paras, first);
        let log = take_log();
        let ret = ret?;
        if ret != 0 {
            bail!("the evaluation returned {ret:#x}");
        }
        let sim = self.sim.as_mut().unwrap();
        self.instance.load_dae(&self.model, sim);
        let flow = (sim.read_residual("a").0, sim.read_jacobian("a", "a").0);
        self.time += 1e-9;
        self.instance.accept(&self.model, self.time, 1e-9);
        Ok(Seen { flow, lines: log.into_iter().map(|line| line.msg).collect() })
    }

    /// Where the text of the string output variable `name` is: 0 for a null pointer
    fn at(&self, name: &str) -> usize {
        let id = self.desc.opvar_id(name);
        let slot = self.desc.access(self.instance.data, self.model.data, id, ACCESS_FLAG_INSTANCE);
        assert!(!slot.is_null(), "no access to the output variable {name}");
        unsafe { (slot as *mut *mut c_char).read() as usize }
    }

    /// The string output variable `name`
    fn text(&self, name: &str) -> &'static str {
        self.instance.str_opvar(&self.model, self.desc.opvar_id(name))
    }

    /// The string parameter `name` as the model has it, or as the instance has it
    fn param(&self, name: &str, of_instance: bool) -> Res<&'static str> {
        let id = self.desc.param_id(name);
        if of_instance {
            let text = self.instance.str_param(&self.model, id);
            text.ok_or_else(|| anyhow!("the instance has no value of {name}"))
        } else {
            Ok(self.model.str_param(id))
        }
    }
}

/// The text at the address `at`
fn text_at(at: usize) -> &'static str {
    unsafe { osdi_str(at as *mut c_char) }
}

/// Both numbers of an evaluation are `val`
fn both(val: f64) -> (f64, f64) {
    (val, val)
}

/// A text as a message shows it: a long one by its start and its length
fn shown(text: &str) -> String {
    if text.len() <= 60 {
        format!("{text:?}")
    } else {
        let start: String = text.chars().take(40).collect();
        format!("{start:?}... ({} characters)", text.len())
    }
}

/// As `same`, for a text that may be too long to print
fn same_text(what: &str, found: &str, hand: &str, wrong: &mut Vec<String>) {
    if found != hand {
        wrong.push(format!("{what}:\n   found {}\n by hand {}", shown(found), shown(hand)));
    }
}

/// The checks of a test by group: how many are not as expected, and how many there are
#[derive(Default)]
struct Groups(BTreeMap<String, (usize, usize)>);

impl Groups {
    fn add(&mut self, group: String, wrong: usize, all: usize) {
        let entry = self.0.entry(group).or_default();
        entry.0 += wrong;
        entry.1 += all;
    }

    /// Prints the groups of `test` if a check of them is not as expected
    fn print(&self, test: &str) {
        if self.0.values().any(|(wrong, _)| *wrong != 0) {
            eprintln!("{test}: the checks that are not as expected, by group");
            for (group, (wrong, all)) in &self.0 {
                eprintln!("  {group}: {wrong} of {all}");
            }
        }
    }
}

/// Which call of the simulator gives a module the text that it has in an evaluation
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Answer {
    /// The set-up of the model
    Model,
    /// The set-up of the instance
    Instance,
    /// The evaluation of the first point of the analysis
    First,
    /// The evaluation itself
    Each,
}

impl Answer {
    /// The number of the call that answers for the second evaluation, of the four calls of
    /// a row: the two set-ups, the first evaluation and the second
    fn call(self) -> usize {
        match self {
            Answer::Model => 0,
            Answer::Instance => 1,
            Answer::First => 2,
            Answer::Each => 3,
        }
    }
}

/// How the text of a module is read
#[derive(Clone, Copy)]
struct Readers {
    /// The output variables `o_sw` and `o_sf` and a line of `$strobe`
    texts: bool,
    /// The parameter `p`, of the instance if `Some(true)`
    param: Option<bool>,
}

/// One row: a model and an instance of `desc`, whose text X is that of the call `answer`.
/// That call is given `text`, each other call a text of its own. The simulator treats each
/// text in the way `way` when its call has returned. The module is read in each
/// evaluation (the flow, the line of `$strobe`) and after the second one, when every text
/// of the simulator is gone or is another one (the output variables, the parameter).
///
/// Then the simulator gives its memory back to the system and evaluates once more with a
/// text in new memory. A row that is wrong by then keeps the memory: such a library still
/// reads there. Returns the number of checks.
fn row(
    desc: &'static OsdiDescriptor,
    answer: Answer,
    text: &str,
    way: Way,
    readers: Readers,
    what: &str,
    wrong: &mut Vec<String>,
) -> Res<usize> {
    let before = wrong.len();
    let mut given =
        ["/model".to_owned(), "/instance".to_owned(), "/first".to_owned(), "/second".to_owned()];
    given[answer.call()] = text.to_owned();
    // X in the first evaluation, in the second and in the third, by hand
    let x: [&str; 3] = match answer {
        Answer::Each => [&given[2], &given[3], "/third"],
        _ => [text; 3],
    };
    // the parameter `want` is `text`
    let flow = |at: usize| both(if x[at] == text { 3.0 } else { 5.0 });
    let line = |at: usize| vec![format!("c={} at 1\n", x[at])];

    let mut heap = Heap::new(2 * text.len() + 1024);
    let mut dev = Device::new(desc);
    dev.want(text);
    let mut seen = Vec::new();
    let mut blocks = Vec::new();
    for (call, text) in given.iter().enumerate() {
        let at = heap.give(text, way == Way::Reuse);
        let mut paras = Paras::cwd(at);
        match call {
            0 => dev.setup_model(&mut paras)?,
            1 => dev.setup_instance(&mut paras)?,
            _ => seen.push(dev.eval(&mut paras, call == 2)?),
        }
        way.after(&mut heap, at, text);
        blocks.push(at);
    }
    if way == Way::Reuse {
        // the next text of the simulator is where the text of the call that answers was
        blocks.push(heap.give("another", true));
        assert_eq!(blocks[answer.call() + 1], blocks[answer.call()], "the heap of the simulator");
    }

    let mut count = 2;
    same(&format!("{what}: the flows"), &[seen[0].flow, seen[1].flow], &[flow(0), flow(1)], wrong);
    same_text(&format!("{what}: o"), dev.text("o"), x[1], wrong);
    if readers.texts {
        for at in 0..2 {
            let what = format!("{what}: the line of evaluation {}", at + 1);
            same_text(&what, &seen[at].lines.concat(), &line(at).concat(), wrong);
        }
        same_text(&format!("{what}: o_sw"), dev.text("o_sw"), &format!("<{}>1", x[1]), wrong);
        same_text(&format!("{what}: o_sf"), dev.text("o_sf"), &format!("[{}]1", x[1]), wrong);
        count += 4;
    }
    if let Some(of_instance) = readers.param {
        same_text(&format!("{what}: the parameter"), dev.param("p", of_instance)?, text, wrong);
        count += 1;
    }

    let mut heap = if way != Way::Keep && wrong.len() == before {
        drop(heap);
        Heap::new(64)
    } else {
        heap
    };
    let at = heap.give("/third", false);
    let third = dev.eval(&mut Paras::cwd(at), false)?;
    way.after(&mut heap, at, "/third");
    let what = format!("{what}, the third evaluation");
    same(&format!("{what}: the flow"), &third.flow, &flow(2), wrong);
    same_text(&format!("{what}: o"), dev.text("o"), x[2], wrong);
    count += 2;
    if readers.texts {
        same_text(&format!("{what}: the line"), &third.lines.concat(), &line(2).concat(), wrong);
        same_text(&format!("{what}: o_sw"), dev.text("o_sw"), &format!("<{}>1", x[2]), wrong);
        same_text(&format!("{what}: o_sf"), dev.text("o_sf"), &format!("[{}]1", x[2]), wrong);
        count += 3;
    }
    if let Some(of_instance) = readers.param {
        same_text(&format!("{what}: the parameter"), dev.param("p", of_instance)?, text, wrong);
        count += 1;
    }
    Ok(count)
}

/// Where a module has the text: the module of `simstr_places.va`, the call that answers
/// with `-s` and without, and whether the text is a parameter `p` (of the instance if
/// `Some(true)`).
///
/// With `-s` the `analog initial` block runs at the set-up of the instance and a variable
/// keeps what `@(initial_step)` gave it; without `-s` both are a part of every evaluation.
/// The first value of a variable is that of the set-up of the instance in both, the
/// default of a parameter is that of the set-up of the model or of the instance, and a
/// call in the analog block is answered by its evaluation.
const PLACES: [(&str, Answer, Answer, Option<bool>); 6] = [
    ("ss_first", Answer::Instance, Answer::Instance, None),
    ("ss_block", Answer::Instance, Answer::Each, None),
    ("ss_step", Answer::First, Answer::Each, None),
    ("ss_call", Answer::Each, Answer::Each, None),
    ("ss_param", Answer::Model, Answer::Model, Some(false)),
    ("ss_iparam", Answer::Instance, Answer::Instance, Some(true)),
];

/// The call in each place of [`PLACES`], with a text of 0, 1, 2 and 1000 characters, in
/// each way of [`WAYS`]: the module has the text of the call that answers, in the output
/// variable, as an operand of `$swrite` and of `$sformat`, as an argument of `$strobe` and
/// compared with `==`, whatever the simulator does with its text afterwards.
pub fn places() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }
    let texts = [String::new(), "w".to_owned(), "/w".to_owned(), "w".repeat(1000)];
    let (mut wrong, mut count) = (Vec::new(), 0);
    let mut groups = Groups::default();
    for (mode, (flag, compact, _)) in MODES.into_iter().enumerate() {
        let libs = load("simstr_places", mode)?;
        for (name, full, without, param) in PLACES {
            let desc = find(libs, name)?;
            let answer = if compact { without } else { full };
            let readers = Readers { texts: true, param };
            for text in &texts {
                for way in WAYS {
                    let what = format!("{name}{flag}, {} characters, {way:?}", text.len());
                    let before = wrong.len();
                    let checks = match row(desc, answer, text, way, readers, &what, &mut wrong) {
                        Ok(checks) => checks,
                        Err(err) => {
                            wrong.push(format!("{what}: {err:#}"));
                            1
                        }
                    };
                    groups.add(format!("{name}{flag}, {way:?}"), wrong.len() - before, checks);
                    count += checks;
                }
            }
        }
    }
    groups.print("simstr_places");
    report(&wrong, count);
    Ok(())
}

/// A text of 100000 characters, kept from the set-up (`ss_keep`) and of each evaluation
/// (`ss_each`), in each way of [`WAYS`]
pub fn long() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }
    // no part of it comes again where a block of the heap or of the table would put it
    let mut state = 12345u32;
    let text: String = (0..100000)
        .map(|_| {
            state = state.wrapping_mul(1103515245).wrapping_add(12345);
            char::from(b'a' + ((state >> 16) % 26) as u8)
        })
        .collect();
    let readers = Readers { texts: false, param: None };
    let (mut wrong, mut count) = (Vec::new(), 0);
    let mut groups = Groups::default();
    for (mode, (flag, ..)) in MODES.into_iter().enumerate() {
        let libs = load("simstr_plain", mode)?;
        for (name, answer) in [("ss_keep", Answer::Instance), ("ss_each", Answer::Each)] {
            let desc = find(libs, name)?;
            for way in WAYS {
                let what = format!("{name}{flag}, 100000 characters, {way:?}");
                let before = wrong.len();
                let done = match name {
                    "ss_keep" => row(desc, answer, &text, way, readers, &what, &mut wrong),
                    _ => each_long(desc, &text, way, &what, &mut wrong),
                };
                let checks = match done {
                    Ok(checks) => checks,
                    Err(err) => {
                        wrong.push(format!("{what}: {err:#}"));
                        1
                    }
                };
                groups.add(format!("{name}{flag}, {way:?}"), wrong.len() - before, checks);
                count += checks;
            }
        }
    }
    groups.print("simstr_long");
    report(&wrong, count);
    Ok(())
}

/// `ss_each` with `text` as "cwd" of an evaluation and "tran" as its "analysis_type": the
/// two output variables after the simulator has treated both texts in the way `way`.
/// Returns the number of checks.
fn each_long(
    desc: &'static OsdiDescriptor,
    text: &str,
    way: Way,
    what: &str,
    wrong: &mut Vec<String>,
) -> Res<usize> {
    let mut heap = Heap::new(2 * text.len() + 1024);
    let mut dev = Device::new(desc);
    let at = heap.give("/setup", false);
    dev.setup(at)?;
    way.after(&mut heap, at, "/setup");
    let cwd = heap.give(text, way == Way::Reuse);
    let kind = heap.give("tran", false);
    dev.eval(&mut Paras::new(&[(c"cwd", cwd), (c"analysis_type", kind)]), true)?;
    way.after(&mut heap, kind, "tran");
    way.after(&mut heap, cwd, text);
    if way == Way::Reuse {
        assert_eq!(heap.give("another", true), cwd, "the heap of the simulator");
    }
    same_text(&format!("{what}: o"), dev.text("o"), text, wrong);
    same_text(&format!("{what}: o_type"), dev.text("o_type"), "tran", wrong);
    Ok(2)
}

/// The simulator of the tests of many calls: it has one buffer for "cwd", into which it
/// writes the text of each call, and "tran" as the "analysis_type"
struct OneBuffer {
    heap: Heap,
    cwd: *mut c_char,
    paras: Paras,
}

impl OneBuffer {
    fn new() -> OneBuffer {
        let mut heap = Heap::new(4096);
        let cwd = heap.give(&" ".repeat(200), false);
        let kind = heap.give("tran", false);
        OneBuffer { heap, cwd, paras: Paras::new(&[(c"cwd", cwd), (c"analysis_type", kind)]) }
    }

    /// An instance of `desc`, set up with "/setup" in the buffer
    fn device(&mut self, desc: &'static OsdiDescriptor) -> Res<Device> {
        let mut dev = Device::new(desc);
        self.heap.write(self.cwd, "/setup");
        dev.setup_model(&mut self.paras)?;
        dev.setup_instance(&mut self.paras)?;
        Ok(dev)
    }

    /// An evaluation of `dev` with `text` in the buffer
    fn eval(&mut self, dev: &mut Device, text: &str) -> Res {
        self.heap.write(self.cwd, text);
        match dev.call(&mut self.paras, false)? {
            0 => Ok(()),
            ret => bail!("the evaluation returned {ret:#x}"),
        }
    }
}

/// 10000 different texts, one for each evaluation of an instance of `ss_each`, each given
/// in the one buffer of the simulator: afterwards the output variable of every evaluation
/// still has its text, each in a place of its own outside of the simulator's memory, and
/// the "analysis_type" of all of them is one text. The table grows: a text takes its
/// length and at most 160 bytes (counted where the allocator of the system tells: glibc):
/// 96 in the table of texts, and 64 in the index of `simparam_str`. The index makes its
/// first array (64 places, 520 bytes) with the first text, so it takes at most 64 bytes a
/// text only from 9 texts on (31.9 to 64.0 from 4096 texts on; the arrays that it replaced
/// are not freed and are together smaller than the one in use). The bound holds from 9
/// texts on; a text takes more where there are fewer.
pub fn different() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }
    const TEXTS: usize = 10000;
    let text = |n: usize| format!("text {n} of ten thousand{}", "+".repeat(n % 40));
    let (mut wrong, mut count) = (Vec::new(), 0);
    for (mode, (flag, ..)) in MODES.into_iter().enumerate() {
        let desc = find(load("simstr_plain", mode)?, "ss_each")?;
        let what = format!("ss_each{flag}");
        let mut sim = OneBuffer::new();
        let mut dev = sim.device(desc)?;
        // where the two output variables are after each evaluation
        let mut places = Vec::with_capacity(TEXTS);
        let before = allocated();
        let mut chars = 0;
        for n in 0..TEXTS {
            let text = text(n);
            chars += text.len();
            sim.eval(&mut dev, &text)?;
            places.push((dev.at("o"), dev.at("o_type")));
        }
        let grown = allocated().saturating_sub(before);
        sim.heap.write(sim.cwd, "!");

        let lost = (0..TEXTS).filter(|&n| text_at(places[n].0) != text(n)).count();
        same(
            &format!("{what}: texts that are not those of their evaluation"),
            &lost,
            &0,
            &mut wrong,
        );
        let inside = places.iter().filter(|(at, _)| sim.heap.holds(*at)).count();
        same(&format!("{what}: texts in the memory of the simulator"), &inside, &0, &mut wrong);
        let own: BTreeSet<usize> = places.iter().map(|(at, _)| *at).collect();
        same(&format!("{what}: the places of the texts"), &own.len(), &TEXTS, &mut wrong);
        let kinds: BTreeSet<usize> = places.iter().map(|(_, at)| *at).collect();
        let kinds: Vec<(&str, bool)> =
            kinds.into_iter().map(|at| (text_at(at), sim.heap.holds(at))).collect();
        same(&format!("{what}: the analysis types"), &kinds, &vec![("tran", false)], &mut wrong);
        count += 4;
        if COUNTS_MEMORY {
            let each = grown / TEXTS;
            let mean = chars / TEXTS;
            eprintln!("{what}: a text of {mean} characters takes {each} bytes");
            let fits = each > mean && each <= mean + 160;
            same(&format!("{what}: {each} bytes a text of {mean}"), &fits, &true, &mut wrong);
            count += 1;
        }
    }
    report(&wrong, count);
    Ok(())
}

/// The same text 10000 times, given in the one buffer of the simulator and, every second
/// time, in a block of its own: the output variable is one text for all of them, outside
/// of the simulator's memory, and the 10000 evaluations take no memory (at most 256 bytes,
/// counted where the allocator of the system tells: glibc).
pub fn repeated() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }
    const EVALS: usize = 10000;
    let text = "/home/user/a project/run 7";
    let (mut wrong, mut count) = (Vec::new(), 0);
    for (mode, (flag, ..)) in MODES.into_iter().enumerate() {
        let desc = find(load("simstr_plain", mode)?, "ss_each")?;
        let what = format!("ss_each{flag}");
        let mut sim = OneBuffer::new();
        let mut dev = sim.device(desc)?;
        sim.eval(&mut dev, text)?;
        let first = dev.at("o");
        // the blocks of the texts that are not given in the buffer, and the parameters
        // with them: nothing of the test is allocated while the memory is counted
        let mut blocks = Heap::new(EVALS * 32);
        let own: Vec<*mut c_char> = (0..EVALS / 2).map(|_| blocks.give(text, false)).collect();
        let mut paras = Paras::new(&[(c"cwd", own[0]), (c"analysis_type", sim.paras.vals[1])]);
        let before = allocated();
        let (mut moved, mut inside, mut lost) = (0, 0, 0);
        for n in 0..EVALS {
            if n % 2 == 0 {
                sim.eval(&mut dev, text)?;
                sim.heap.write(sim.cwd, "!");
            } else {
                paras.vals[0] = own[n / 2];
                if dev.call(&mut paras, false)? != 0 {
                    return Err(format!("{what}: an evaluation returned a flag").into());
                }
                blocks.write(own[n / 2], "!");
            }
            let at = dev.at("o");
            moved += usize::from(at != first);
            inside += usize::from(sim.heap.holds(at) || blocks.holds(at));
            lost += usize::from(text_at(at) != text);
        }
        let grown = allocated().saturating_sub(before);
        let found = [("elsewhere", moved), ("of the simulator", inside), ("another text", lost)];
        let hand = [("elsewhere", 0), ("of the simulator", 0), ("another text", 0)];
        same(&format!("{what}: evaluations whose text is"), &found, &hand, &mut wrong);
        count += 1;
        if COUNTS_MEMORY {
            same(
                &format!("{what}: {grown} bytes are over 256"),
                &(grown > 256),
                &false,
                &mut wrong,
            );
            count += 1;
        }
    }
    report(&wrong, count);
    Ok(())
}

/// One million evaluations of an instance of `ss_each` with the same two texts, as a
/// transient analysis gives them: the two output variables are where they were after the
/// first one, and the evaluations take no memory. The time that they take is printed.
pub fn million() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }
    const EVALS: usize = 1_000_000;
    let (mut wrong, mut count) = (Vec::new(), 0);
    for (mode, (flag, ..)) in MODES.into_iter().enumerate() {
        let desc = find(load("simstr_plain", mode)?, "ss_each")?;
        let what = format!("ss_each{flag}");
        let mut sim = OneBuffer::new();
        let mut dev = sim.device(desc)?;
        sim.eval(&mut dev, "/home/user/a project/run 7")?;
        let first = [dev.at("o"), dev.at("o_type")];
        let before = allocated();
        let start = Instant::now();
        let flags = dev.repeat(&mut sim.paras, EVALS)?;
        let secs = start.elapsed().as_secs_f64();
        let grown = allocated().saturating_sub(before);
        eprintln!("simstr_million{flag}: {EVALS} evaluations in {secs:.3} s");
        same(&format!("{what}: the flags of the evaluations"), &flags, &0, &mut wrong);
        let found = [dev.at("o"), dev.at("o_type")];
        same(&format!("{what}: where the texts are"), &found, &first, &mut wrong);
        let inside = found.map(|at| sim.heap.holds(at));
        same(&format!("{what}: in the memory of the simulator"), &inside, &[false; 2], &mut wrong);
        sim.heap.write(sim.cwd, "!");
        let texts = [dev.text("o"), dev.text("o_type")];
        same(
            &format!("{what}: the texts"),
            &texts,
            &["/home/user/a project/run 7", "tran"],
            &mut wrong,
        );
        count += 4;
        if COUNTS_MEMORY {
            same(
                &format!("{what}: {grown} bytes are over 256"),
                &(grown > 256),
                &false,
                &mut wrong,
            );
            count += 1;
        }
    }
    report(&wrong, count);
    Ok(())
}

/// A descriptor is constant data and code of a loaded library, threads may share it
struct Shared(&'static OsdiDescriptor);
// SAFETY: a descriptor is not written to
unsafe impl Sync for Shared {}

impl Shared {
    fn desc(&self) -> &'static OsdiDescriptor {
        self.0
    }
}

/// Eight threads, each with an instance of `ss_each` and a simulator of its own, ask for
/// the same fifty texts over and over at the same time: every evaluation has its text, and
/// a text is one block for all threads, outside of the memory of every simulator.
pub fn threads() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }
    const THREADS: usize = 8;
    const EVALS: usize = 4000;
    for (mode, (flag, ..)) in MODES.into_iter().enumerate() {
        let shared = Shared(find(load("simstr_plain", mode)?, "ss_each")?);
        let found: Vec<BTreeMap<usize, usize>> = thread::scope(|scope| {
            let running: Vec<_> = (0..THREADS)
                .map(|id| {
                    let shared = &shared;
                    scope.spawn(move || {
                        let mut sim = OneBuffer::new();
                        let Ok(mut dev) = sim.device(shared.desc()) else {
                            panic!("thread {id}: the set-up fails")
                        };
                        // the number of a text, and where it is
                        let mut places = BTreeMap::new();
                        for step in 0..EVALS {
                            let n = (step * 7 + id) % 50;
                            let text = format!("text {n} of fifty");
                            assert!(sim.eval(&mut dev, &text).is_ok(), "thread {id}");
                            sim.heap.write(sim.cwd, "!");
                            assert_eq!(dev.text("o"), text, "thread {id}, step {step}{flag}");
                            assert_eq!(dev.text("o_type"), "tran", "thread {id}{flag}");
                            let at = dev.at("o");
                            assert!(!sim.heap.holds(at), "thread {id}: the simulator's{flag}");
                            assert_eq!(*places.entry(n).or_insert(at), at, "text {n} moved");
                        }
                        places
                    })
                })
                .collect();
            running.into_iter().map(|running| running.join().unwrap()).collect()
        });
        for places in &found {
            assert_eq!(places.len(), 50, "ss_each{flag}");
            assert_eq!(places, &found[0], "ss_each{flag}: one block for each text");
        }
    }
    Ok(())
}

/// Two modules in one file, each with the call (`ss_keep` at the set-up, `ss_each` in the
/// evaluation), and two instances of each. The simulator has one buffer for all of its
/// texts. Each instance has the text of its own call when the buffer holds another one,
/// and two instances of a module that were given equal texts have one text.
pub fn two_modules() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }
    let (mut wrong, mut count) = (Vec::new(), 0);
    for (mode, (flag, ..)) in MODES.into_iter().enumerate() {
        let libs = load("simstr_plain", mode)?;
        let (keep, each) = (find(libs, "ss_keep")?, find(libs, "ss_each")?);
        let mut sim = OneBuffer::new();
        let mut kept = Vec::new();
        for text in ["/one", "/two"] {
            let mut dev = Device::new(keep);
            dev.want(text);
            sim.heap.write(sim.cwd, "/model");
            dev.setup_model(&mut sim.paras)?;
            sim.heap.write(sim.cwd, text);
            dev.setup_instance(&mut sim.paras)?;
            kept.push(dev);
        }
        let mut asked = Vec::new();
        for text in ["/one", "/three", "/one"] {
            let mut dev = sim.device(each)?;
            sim.eval(&mut dev, text)?;
            asked.push(dev);
        }
        let mut flows = Vec::new();
        for dev in &mut kept {
            sim.heap.write(sim.cwd, "/later");
            flows.push(dev.eval(&mut sim.paras, false)?.flow);
        }
        sim.heap.write(sim.cwd, "!");
        same(&format!("ss_keep{flag}: the flows"), &flows, &vec![both(3.0); 2], &mut wrong);
        let found: Vec<&str> = kept.iter().chain(&asked).map(|dev| dev.text("o")).collect();
        let hand = vec!["/one", "/two", "/one", "/three", "/one"];
        same(&format!("ss_keep and ss_each{flag}: the texts"), &found, &hand, &mut wrong);
        let inside: Vec<bool> =
            kept.iter().chain(&asked).map(|dev| sim.heap.holds(dev.at("o"))).collect();
        let what = format!("ss_keep and ss_each{flag}: in the memory of the simulator");
        same(&what, &inside, &vec![false; 5], &mut wrong);
        let what = format!("ss_each{flag}: the equal texts of two instances are one");
        same(&what, &(asked[0].at("o") == asked[2].at("o")), &true, &mut wrong);
        count += 4;
    }
    report(&wrong, count);
    Ok(())
}

/// A module with the call below the top (`ss_top` has two instances of `ss_leaf`, the
/// second with ten times the flow, and a call of its own in the analog block). The set-up
/// is given "/below" and the evaluation "/above", and the simulator treats each text in
/// each way of [`WAYS`]. The first value of the leaf is the text of the set-up in every
/// mode, the variable of its `analog initial` block with `-s`; without `-s` that one is
/// the text of the evaluation. By hand, with 3 S where a text is what the module compares
/// it with and 5 S where it is not: (1 + 10) * (3 + 3) + 300 with `-s`, (1 + 10) * (3 + 5)
/// + 300 without.
pub fn below() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }
    let (mut wrong, mut count) = (Vec::new(), 0);
    for (mode, (flag, compact, _)) in MODES.into_iter().enumerate() {
        let desc = find(load("simstr_below", mode)?, "ss_top")?;
        let hand = both(if compact { 388.0 } else { 366.0 });
        for way in WAYS {
            let what = format!("ss_top{flag}, {way:?}");
            let mut heap = Heap::new(1024);
            let mut dev = Device::new(desc);
            let at = heap.give("/below", false);
            dev.setup(at)?;
            way.after(&mut heap, at, "/below");
            let mut flows = Vec::new();
            for first in [true, false] {
                let at = heap.give("/above", way == Way::Reuse);
                flows.push(dev.eval(&mut Paras::cwd(at), first)?.flow);
                way.after(&mut heap, at, "/above");
            }
            if way == Way::Reuse {
                heap.give("another", true);
            }
            same(&format!("{what}: the flows"), &flows, &vec![hand; 2], &mut wrong);
            same_text(&format!("{what}: o"), dev.text("o"), "/above", &mut wrong);
            count += 2;
        }
    }
    report(&wrong, count);
    Ok(())
}

/// What stays as it was. A name that the simulator does not have ends the call with the
/// fatal flag and the message of the library, word for word, in the set-up (the first
/// value of `ss_nosuch_first`) and in the evaluation (`ss_nosuch_call`), and the string is
/// the literal of the library for that. Where the simulator has the name, the string is
/// its text. A null pointer in the place of a text is not the string of the module, and
/// nothing is read through it: the string is the empty one (`simstr_null_text`).
pub fn as_before() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }
    let said = |text: &str| {
        vec![LogMessage { handle: "foo".to_owned(), lvl: LOG_LVL_FATAL, msg: text.to_owned() }]
    };
    let (mut wrong, mut count) = (Vec::new(), 0);
    for (mode, (flag, ..)) in MODES.into_iter().enumerate() {
        let libs = load("simstr_unknown", mode)?;
        let mut heap = Heap::new(1024);
        let cwd = heap.give("/w", false);
        let nosuch = heap.give("it is there", false);

        let desc = find(libs, "ss_nosuch_first")?;
        let what = format!("ss_nosuch_first{flag}");
        let mut dev = Device::new(desc);
        dev.setup_model(&mut Paras::cwd(cwd))?;
        record_log();
        let done = dev.setup_instance(&mut Paras::cwd(cwd));
        let log = take_log();
        let found = (done.err().map(|err| err.to_string()), log);
        let hand =
            (Some("Verilog-A $fatal was called".to_owned()), said("unknown $simparam_strnosuch"));
        same(&format!("{what}: the set-up without the name"), &found, &hand, &mut wrong);
        let mut dev = Device::new(desc);
        dev.setup_model(&mut Paras::cwd(cwd))?;
        record_log();
        let done = dev.setup_instance(&mut Paras::new(&[(c"cwd", cwd), (c"nosuch", nosuch)]));
        let log = take_log();
        done?;
        same(
            &format!("{what}: the log of the set-up with the name"),
            &log,
            &Vec::new(),
            &mut wrong,
        );
        dev.eval(&mut Paras::cwd(cwd), true)?;
        same_text(&format!("{what}: o with the name"), dev.text("o"), "it is there", &mut wrong);

        let desc = find(libs, "ss_nosuch_call")?;
        let what = format!("ss_nosuch_call{flag}");
        let mut dev = Device::new(desc);
        dev.setup(cwd)?;
        record_log();
        let ret = dev.call(&mut Paras::cwd(cwd), true);
        let log = take_log();
        let found = (ret?, log, dev.text("o"));
        let hand = (EVAL_RET_FLAG_FATAL, said("unknown $simparam_strnosuch"), "\u{fffd}");
        same(&format!("{what}: the evaluation without the name"), &found, &hand, &mut wrong);
        record_log();
        let ret = dev.call(&mut Paras::new(&[(c"cwd", cwd), (c"nosuch", nosuch)]), false);
        let log = take_log();
        let found = (ret?, log, dev.text("o"));
        let hand = (0, Vec::new(), "it is there");
        same(&format!("{what}: the evaluation with the name"), &found, &hand, &mut wrong);

        // a null pointer in the place of the text of "cwd"
        let desc = find(load("simstr_plain", mode)?, "ss_each")?;
        let what = format!("ss_each{flag}: a null pointer as \"cwd\"");
        let mut dev = Device::new(desc);
        dev.setup(cwd)?;
        let kind = heap.give("tran", false);
        let mut paras = Paras::new(&[(c"cwd", ptr::null_mut()), (c"analysis_type", kind)]);
        let found = (dev.call(&mut paras, true)?, dev.at("o") == 0, dev.text("o_type"));
        same(&what, &found, &(0, false, "tran"), &mut wrong);
        count += 6;
    }
    report(&wrong, count);
    Ok(())
}

// The quick path of `simparam_str`. The tests below came with it.
//
// The library remembers texts that it returned (they are texts of its table) and a call
// first compares the simulator's text with one of them: if the two are equal, the
// remembered one is the string, and the call needs neither the lock of the table nor
// memory. A remembered text may be one that another name, another instance or another
// thread asked for. So these tests give the simulator's texts in every order, at changing
// places and from several threads at once, and hold what must not depend on any of that:
// the string of a call is the text that the simulator had for the name in that call, a
// text has one place in the library for good, and that place is not the simulator's.

/// The simulator of the tests of the quick path: buffers for its texts, in a memory of its
/// own
struct Buffers {
    heap: Heap,
    at: Vec<*mut c_char>,
    /// What it writes over a text
    bangs: String,
}

impl Buffers {
    /// `count` buffers, each with room for a text of `room` characters
    fn new(count: usize, room: usize) -> Buffers {
        let mut heap = Heap::new(count * (room + 32) + 64);
        let blank = " ".repeat(room);
        let at = (0..count).map(|_| heap.give(&blank, false)).collect();
        Buffers { heap, at, bangs: "!".repeat(room.max(1)) }
    }

    /// Writes `text` into the buffer `n`
    fn put(&mut self, n: usize, text: &str) {
        self.heap.write(self.at[n], text);
    }

    /// Writes another text of the same length over the text `text` of the buffer `n` (one
    /// character over the empty text)
    fn spoil(&mut self, n: usize, text: &str) {
        self.heap.write(self.at[n], &self.bangs[..text.len().max(1)]);
    }
}

/// What the strings of many evaluations were, in numbers
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Tally {
    /// Strings that are not the text of their evaluation
    lost: usize,
    /// Strings at another place than the same text had before
    moved: usize,
    /// Strings in the memory of the simulator
    inside: usize,
}

/// Where the library has the texts of a test: the place of the text number `n`, 0 until an
/// evaluation has had that text. A text has one place. Nothing is allocated while the
/// strings of the evaluations are looked at.
struct Library {
    at: Vec<usize>,
    tally: Tally,
}

impl Library {
    /// For `texts` texts
    fn new(texts: usize) -> Library {
        Library { at: vec![0; texts], tally: Tally::default() }
    }

    /// The string at `at` is that of an evaluation which was given the text number `n`,
    /// `text`. `inside` says whether it lies in the memory of the simulator.
    fn see(&mut self, n: usize, text: &str, at: usize, inside: bool) {
        if self.at[n] == 0 {
            self.at[n] = at;
        }
        self.tally.lost += usize::from(at == 0 || text_at(at) != text);
        self.tally.moved += usize::from(self.at[n] != at);
        self.tally.inside += usize::from(inside);
    }

    /// The number of places that the texts have
    fn places(&self) -> usize {
        self.at.iter().filter(|&&at| at != 0).collect::<BTreeSet<_>>().len()
    }
}

/// Two names that share a remembered text. `ss_each` asks for "cwd" and for
/// "analysis_type" in every evaluation. The simulator has two buffers and eight texts
/// (among them the empty text, texts that are the start of another one, and two of 1000
/// and 999 characters) and gives each name each text: in the one buffer and in the other,
/// with either name first in its list and with 0, 16 or 64 other names between the two,
/// and both names in one buffer where their texts are equal. So a text that was
/// remembered for one name, for one place of the list or for one address is met by a call
/// that has another. After every evaluation the simulator writes over both buffers.
///
/// By hand: each output variable is the text that its name had in the evaluation; a text
/// has one place in the library in all evaluations, whichever name it was given for, so
/// the eight texts have eight places, none of them in the simulator's memory; and once
/// every text was given, the evaluations take no memory (at most 256 bytes, counted where
/// the allocator of the system tells: glibc).
pub fn shared() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }
    const ROUNDS: usize = 3;
    const PADS: [usize; 3] = [0, 16, 64];
    let long = "w".repeat(1000);
    let texts: [&str; 8] =
        ["", "a", "ab", "abc", "/home/user/run", "/home/user/run 7", &long, &long[..999]];
    let others: Vec<&'static CStr> = (0..64)
        .map(|n| &*Box::leak(CString::new(format!("other{n}")).unwrap().into_boxed_c_str()))
        .collect();
    let (mut wrong, mut count) = (Vec::new(), 0);
    for (mode, (flag, ..)) in MODES.into_iter().enumerate() {
        let desc = find(load("simstr_plain", mode)?, "ss_each")?;
        let what = format!("ss_each{flag}");
        let mut sim = Buffers::new(3, 1000);
        sim.put(2, "/setup");
        let mut dev = Device::new(desc);
        dev.setup(sim.at[2])?;
        sim.put(2, "other");
        // the lists of the simulator, and where "cwd" and "analysis_type" are in each
        let mut lists = Vec::new();
        for pad in PADS {
            for cwd_first in [true, false] {
                let (first, last) =
                    if cwd_first { (c"cwd", c"analysis_type") } else { (c"analysis_type", c"cwd") };
                let mut names = vec![(first, sim.at[0])];
                names.extend(others[..pad].iter().map(|&name| (name, sim.at[2])));
                names.push((last, sim.at[1]));
                let (cwd, kind) = if cwd_first { (0, pad + 1) } else { (pad + 1, 0) };
                lists.push((Paras::new(&names), cwd, kind));
            }
        }
        let mut lib = Library::new(texts.len());
        let mut before = 0;
        for round in 0..ROUNDS {
            if round == 1 {
                before = allocated();
            }
            for (c, cwd_text) in texts.into_iter().enumerate() {
                for (k, kind_text) in texts.into_iter().enumerate() {
                    // the buffer of "cwd" and that of "analysis_type"
                    let buffers: &[(usize, usize)] =
                        if c == k { &[(0, 1), (1, 0), (0, 0), (1, 1)] } else { &[(0, 1), (1, 0)] };
                    for &(cwd_buffer, kind_buffer) in buffers {
                        for (paras, cwd, kind) in &mut lists {
                            sim.put(cwd_buffer, cwd_text);
                            sim.put(kind_buffer, kind_text);
                            paras.vals[*cwd] = sim.at[cwd_buffer];
                            paras.vals[*kind] = sim.at[kind_buffer];
                            if dev.call(paras, false)? != 0 {
                                return Err(format!("{what}: an evaluation returned a flag").into());
                            }
                            sim.spoil(cwd_buffer, cwd_text);
                            sim.spoil(kind_buffer, kind_text);
                            let at = dev.at("o");
                            lib.see(c, cwd_text, at, sim.heap.holds(at));
                            let at = dev.at("o_type");
                            lib.see(k, kind_text, at, sim.heap.holds(at));
                        }
                    }
                }
            }
        }
        let grown = allocated().saturating_sub(before);
        same(&format!("{what}: the strings"), &lib.tally, &Tally::default(), &mut wrong);
        same(&format!("{what}: the places of the texts"), &lib.places(), &8, &mut wrong);
        count += 2;
        if COUNTS_MEMORY {
            same(
                &format!("{what}: {grown} bytes are over 256"),
                &(grown > 256),
                &false,
                &mut wrong,
            );
            count += 1;
        }
    }
    report(&wrong, count);
    Ok(())
}

/// One name whose text alternates between two texts in every call, 10000 calls: in one
/// buffer of the simulator, which it writes for every call and writes over afterwards
/// (two texts of one length, and two of which one is the start of the other), and in two
/// buffers that keep their texts while the simulator gives the one and the other in turn.
///
/// By hand: the output variable of every evaluation is the text of that evaluation; the
/// two texts have two places in the library, the same two in all 10000 calls (the table
/// of texts has two entries for them), neither in the simulator's memory, and the texts
/// are still there when the simulator has written over its buffers; and after the first
/// two calls the evaluations take no memory (at most 256 bytes, glibc).
pub fn alternate() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }
    const CALLS: usize = 10000;
    // the two texts, and whether each has a buffer of its own
    let rows = [
        ("one buffer, one length", ["/proj/run-a", "/proj/run-b"], false),
        ("one buffer, one text the start of the other", ["/proj/a", "/proj/a/long"], false),
        ("two buffers", ["/proj/two/a", "/proj/two/b"], true),
    ];
    let (mut wrong, mut count) = (Vec::new(), 0);
    for (mode, (flag, ..)) in MODES.into_iter().enumerate() {
        let desc = find(load("simstr_plain", mode)?, "ss_each")?;
        for (row, texts, own) in rows {
            let what = format!("ss_each{flag}, {row}");
            let mut sim = Buffers::new(3, 64);
            sim.put(2, "/setup");
            let mut dev = Device::new(desc);
            dev.setup(sim.at[2])?;
            sim.put(2, "tran");
            let mut paras = Paras::new(&[(c"cwd", sim.at[0]), (c"analysis_type", sim.at[2])]);
            if own {
                sim.put(0, texts[0]);
                sim.put(1, texts[1]);
            }
            let mut lib = Library::new(2);
            let mut before = 0;
            for call in 0..CALLS {
                if call == 2 {
                    before = allocated();
                }
                let n = call % 2;
                if own {
                    paras.vals[0] = sim.at[n];
                } else {
                    sim.put(0, texts[n]);
                }
                if dev.call(&mut paras, false)? != 0 {
                    return Err(format!("{what}: an evaluation returned a flag").into());
                }
                if !own {
                    sim.spoil(0, texts[n]);
                }
                let at = dev.at("o");
                lib.see(n, texts[n], at, sim.heap.holds(at));
            }
            let grown = allocated().saturating_sub(before);
            sim.spoil(0, texts[0]);
            sim.spoil(1, texts[1]);
            same(&format!("{what}: the strings"), &lib.tally, &Tally::default(), &mut wrong);
            same(&format!("{what}: the places of the texts"), &lib.places(), &2, &mut wrong);
            let found = [text_at(lib.at[0]), text_at(lib.at[1])];
            same(&format!("{what}: the texts at the end"), &found, &texts, &mut wrong);
            count += 3;
            if COUNTS_MEMORY {
                same(
                    &format!("{what}: {grown} bytes are over 256"),
                    &(grown > 256),
                    &false,
                    &mut wrong,
                );
                count += 1;
            }
        }
    }
    report(&wrong, count);
    Ok(())
}

/// A text that changes in place. The simulator has one buffer for "cwd" and writes another
/// text into it between two calls: of the same length (it differs in the last character,
/// in the first, in the middle; a text of one character; a text of 1001 characters that
/// differs in the last) and of another length (the old text is the start of the new one,
/// the new one the start of the old; to the empty text and from it). Four calls: the old
/// text, the new one, the old one again, the new one again. Then the simulator writes over
/// the buffer.
///
/// By hand: the string of each call is the text of that call, and is it still when the
/// buffer holds another one; the old text and the new one have two places, to which the
/// third and the fourth call come back; none is in the simulator's memory.
pub fn in_place() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }
    let long = "p".repeat(1000);
    let rows: [(&str, String, String); 9] = [
        ("the last character", "/run/a".to_owned(), "/run/b".to_owned()),
        ("the first character", "a/run/".to_owned(), "b/run/".to_owned()),
        ("in the middle", "/run/a/x".to_owned(), "/run/b/x".to_owned()),
        ("a text of one character", "a".to_owned(), "b".to_owned()),
        ("the last of 1001 characters", format!("{long}a"), format!("{long}b")),
        ("longer, the old text is its start", "/run/ab".to_owned(), "/run/abc".to_owned()),
        ("shorter, the start of the old text", "/run/abc".to_owned(), "/run/ab".to_owned()),
        ("to the empty text", "x".to_owned(), String::new()),
        ("from the empty text", String::new(), "x".to_owned()),
    ];
    let (mut wrong, mut count) = (Vec::new(), 0);
    for (mode, (flag, ..)) in MODES.into_iter().enumerate() {
        let desc = find(load("simstr_plain", mode)?, "ss_each")?;
        for (row, old, new) in &rows {
            let what = format!("ss_each{flag}, {row}");
            let mut sim = Buffers::new(2, 1008);
            sim.put(0, "/setup");
            let mut dev = Device::new(desc);
            dev.setup(sim.at[0])?;
            sim.put(1, "tran");
            let mut paras = Paras::new(&[(c"cwd", sim.at[0]), (c"analysis_type", sim.at[1])]);
            let given = [old, new, old, new];
            let mut at = [0; 4];
            for (call, text) in given.into_iter().enumerate() {
                sim.put(0, text);
                if dev.call(&mut paras, false)? != 0 {
                    return Err(format!("{what}: an evaluation returned a flag").into());
                }
                at[call] = dev.at("o");
            }
            sim.spoil(0, new);
            for (call, text) in given.into_iter().enumerate() {
                let what = format!("{what}: the string of call {}", call + 1);
                same_text(
                    &what,
                    if at[call] == 0 { "" } else { text_at(at[call]) },
                    text,
                    &mut wrong,
                );
            }
            let found = (at[2] == at[0], at[3] == at[1], at[1] == at[0]);
            same(&format!("{what}: the places"), &found, &(true, true, false), &mut wrong);
            let inside = at.map(|at| sim.heap.holds(at));
            same(
                &format!("{what}: in the memory of the simulator"),
                &inside,
                &[false; 4],
                &mut wrong,
            );
            count += 6;
        }
    }
    report(&wrong, count);
    Ok(())
}

/// The threads again, on the remembered texts. Eight threads, each with an instance of
/// `ss_each`, evaluate at the same time. Their simulators share 1000 texts that stay where
/// they are. The library remembers every text: a text is entered by the thread that asks
/// for it first, and from then on the threads find texts that other threads entered, all
/// the time. Each thread also has a buffer of its own, into which
/// it writes one of the same texts for every second evaluation and which it writes over
/// afterwards. "analysis_type" is one of the first fifty of the texts, and the two names
/// change places in the list of the simulator.
///
/// By hand: both output variables of every evaluation are the texts of that evaluation; a
/// text has one place in the library, the same in all threads, whichever name, buffer or
/// thread it came from, so there are 1000 places; none lies in the memory of a simulator.
pub fn threads_shared() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }
    const THREADS: usize = 8;
    const TEXTS: usize = 1000;
    const EVALS: usize = 6000;
    let texts: Vec<String> = (0..TEXTS)
        .map(|n| format!("shared text {n} of a thousand{}", "+".repeat(n % 37)))
        .collect();
    for (mode, (flag, ..)) in MODES.into_iter().enumerate() {
        let shared = Shared(find(load("simstr_plain", mode)?, "ss_each")?);
        // the texts that stay: where they are, and the memory that they are in
        let mut pool = Heap::new(TEXTS * 96);
        let fixed: Vec<usize> = texts.iter().map(|text| pool.give(text, false) as usize).collect();
        let memory = pool.base as usize..pool.base as usize + pool.size;
        let found: Vec<Vec<usize>> = thread::scope(|scope| {
            let running: Vec<_> = (0..THREADS)
                .map(|id| {
                    let (shared, texts, fixed, memory) = (&shared, &texts, &fixed, &memory);
                    scope.spawn(move || {
                        let mut sim = Buffers::new(1, 96);
                        sim.put(0, "/setup");
                        let mut dev = Device::new(shared.desc());
                        assert!(dev.setup(sim.at[0]).is_ok(), "thread {id}: the set-up fails");
                        // the list of the simulator with "cwd" first, and with it last
                        let end = ptr::null_mut();
                        let mut lists = [
                            Paras::new(&[(c"cwd", end), (c"analysis_type", end)]),
                            Paras::new(&[(c"analysis_type", end), (c"cwd", end)]),
                        ];
                        let mut places = vec![0; TEXTS];
                        for step in 0..EVALS {
                            let n = (step * 7 + id * 131) % TEXTS;
                            let kind = (step * 3 + id) % 50;
                            let own = step % 2 == 1;
                            let turned = (step / 2) % 2;
                            if own {
                                sim.put(0, &texts[n]);
                            }
                            let paras = &mut lists[turned];
                            paras.vals[turned] =
                                if own { sim.at[0] } else { fixed[n] as *mut c_char };
                            paras.vals[1 - turned] = fixed[kind] as *mut c_char;
                            let ret = dev.call(paras, false).ok();
                            assert_eq!(ret, Some(0), "thread {id}, step {step}{flag}");
                            if own {
                                sim.spoil(0, &texts[n]);
                            }
                            for (name, n) in [("o", n), ("o_type", kind)] {
                                let at = dev.at(name);
                                let what = format!("thread {id}, step {step}, {name}{flag}");
                                assert!(at != 0, "{what}: no string");
                                assert_eq!(text_at(at), texts[n], "{what}");
                                let inside = sim.heap.holds(at) || memory.contains(&at);
                                assert!(!inside, "{what}: in the memory of the simulator");
                                if places[n] == 0 {
                                    places[n] = at;
                                }
                                assert_eq!(places[n], at, "{what}: text {n} moved");
                            }
                        }
                        places
                    })
                })
                .collect();
            running.into_iter().map(|running| running.join().unwrap()).collect()
        });
        for places in &found {
            assert_eq!(places, &found[0], "ss_each{flag}: one place for each text in all threads");
        }
        let places: BTreeSet<usize> = found[0].iter().copied().filter(|&at| at != 0).collect();
        assert_eq!(places.len(), TEXTS, "ss_each{flag}: the places of the texts");
        drop(pool);
    }
    Ok(())
}

// The first place by the name, and the index, of `simparam_str`. The tests below came with
// them.
//
// A library that selects the remembered text of a call by the address of the simulator's
// text pays the copy of the text in every call where two addresses select one place, and
// where one name has more texts than there are places (the name of the instance, which a
// simulator gives to each instance at an address of its own). So the remembered place of
// a call is selected by the position of the name in the simulator's list, and behind the
// places there is an index of every text that a call returned, found by the characters of
// the text and read without the lock of the table and without memory. These tests hold
// what that gives: once a text was returned, no call for it asks the allocator for
// anything, wherever the simulator has the text and however many texts a name has. What
// the tests above hold stays: the string of a call is the text of that call, a text has
// one place in the library, and that place is not the simulator's.

/// The calls of `malloc` that a library makes, counted, and the one of them that finds no
/// memory.
///
/// A library asks the allocator of the process for the block of each text and for its
/// tables. Where the system finds a function by its name alone (ELF), a `malloc` of the
/// program is the `malloc` of every library that the program loads. This one is the
/// allocator of glibc with a counter in front of it: it counts the calls of the thread
/// that is watched ([`watch`](counted::watch)), which calls nothing but a library
/// meanwhile, and gives the call that [`start`](counted::start) names a null pointer.
/// Every other call of the process is the allocator of glibc as it is.
#[cfg(all(target_os = "linux", target_env = "gnu"))]
mod counted {
    use std::ptr;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use libc::c_void;

    extern "C" {
        /// `malloc` of glibc under the name that no program takes
        fn __libc_malloc(size: usize) -> *mut c_void;
    }

    /// The thread that is watched (`pthread_self`), 0 while none is
    static WATCHED: AtomicUsize = AtomicUsize::new(0);
    /// The calls of the watched thread since [`start`]
    static CALLS: AtomicUsize = AtomicUsize::new(0);
    /// The number of the call that finds no memory, counted from 1; 0 for none
    static FAILS: AtomicUsize = AtomicUsize::new(0);

    /// `malloc` of the test process and of the libraries that it loads
    ///
    /// # Safety
    /// As `malloc`
    #[no_mangle]
    pub unsafe extern "C" fn malloc(size: usize) -> *mut c_void {
        if WATCHED.load(Ordering::Relaxed) == libc::pthread_self() as usize {
            let call = CALLS.fetch_add(1, Ordering::Relaxed) + 1;
            if call == FAILS.load(Ordering::Relaxed) {
                return ptr::null_mut();
            }
        }
        __libc_malloc(size)
    }

    /// Counts from 0 again. The call number `fails` of the watched thread finds no memory;
    /// with 0 every call finds it.
    pub fn start(fails: usize) {
        CALLS.store(0, Ordering::Relaxed);
        FAILS.store(fails, Ordering::Relaxed);
    }

    /// The calls of the watched thread since [`start`]
    pub fn calls() -> usize {
        CALLS.load(Ordering::Relaxed)
    }

    /// Runs `run` with this thread watched. `run` calls a library and nothing else: a call
    /// of the test itself would be counted, and one that finds no memory ends the process.
    pub fn watch<T>(run: impl FnOnce() -> T) -> T {
        // SAFETY: `pthread_self` has no conditions
        WATCHED.store(unsafe { libc::pthread_self() } as usize, Ordering::Relaxed);
        let done = run();
        WATCHED.store(0, Ordering::Relaxed);
        done
    }
}

/// Where the test cannot put a `malloc` of its own in front of the libraries, nothing is
/// counted and every call finds memory
#[cfg(not(all(target_os = "linux", target_env = "gnu")))]
mod counted {
    pub fn start(_fails: usize) {}

    pub fn calls() -> usize {
        0
    }

    pub fn watch<T>(run: impl FnOnce() -> T) -> T {
        run()
    }
}

/// Whether [`counted`] counts
const COUNTS_CALLS: bool = cfg!(all(target_os = "linux", target_env = "gnu"));

impl Device {
    /// `times` evaluations as [`repeat`](Self::repeat) makes them, with the thread watched
    /// by [`counted`] during the calls of the library and at no other time: the flags that
    /// they returned, all in one
    fn watched(&mut self, paras: &mut Paras, times: usize) -> Res<u32> {
        let sim = self.sim.as_mut().ok_or_else(|| anyhow!("the instance is not set up"))?;
        sim.clear();
        sim.set_voltage("a", 1.0);
        sim.set_voltage("b", 0.0);
        let flags = EvalFlags::ANALYSIS_TRAN
            | EvalFlags::CALC_OP
            | EvalFlags::CALC_RESIST_RESIDUAL
            | EvalFlags::CALC_RESIST_JACOBIAN;
        let mut info = OsdiSimInfo {
            paras: paras.raw(),
            abstime: self.time,
            prev_solve: sim.solve.as_ptr() as *mut f64,
            prev_state: sim.state_1.as_mut_ptr(),
            next_state: sim.state_2.as_mut_ptr(),
            flags: flags.bits(),
            dt: 1e-9,
        };
        let handle = HANDLE.as_ptr() as *mut c_void;
        let (desc, instance, model) = (self.desc, self.instance.data, self.model.data);
        Ok(counted::watch(|| {
            let mut ret = 0;
            for _ in 0..times {
                ret |= desc.eval(handle, instance, model, &mut info);
            }
            ret
        }))
    }
}

/// Where a library that selects a remembered place by the address of the simulator's text
/// has the text at `at`: one of 64 places, the highest six bits of the product of the
/// address and 2^64 divided by the golden ratio. `simparam_str` did so once.
fn place_by_address(at: *mut c_char) -> usize {
    ((at as usize as u64).wrapping_mul(11400714819323198485) >> 58) as usize
}

/// Two of the blocks `at` whose addresses have one place by [`place_by_address`]. Of 65
/// blocks two have one.
fn one_place(at: &[*mut c_char]) -> (usize, usize) {
    let mut seen = [None; 64];
    for (n, &block) in at.iter().enumerate() {
        let place = place_by_address(block);
        match seen[place] {
            Some(other) => return (other, n),
            None => seen[place] = Some(n),
        }
    }
    panic!("no two of {} blocks have one place", at.len())
}

/// The text at `at`, where a null pointer may be
fn read(at: usize) -> &'static str {
    if at == 0 {
        "(a null pointer)"
    } else {
        text_at(at)
    }
}

/// Two names whose texts lie at two addresses with one place by [`place_by_address`].
/// `ss_each` asks for "cwd" and for "analysis_type" in every evaluation, and the simulator
/// has the two texts where a library that goes by the address remembers them in one place,
/// each call in the place of the other. After a first evaluation: 1000 evaluations with
/// "cwd" first in the list of the simulator, 1000 with "analysis_type" first, and 1000 in
/// which the two lists take turns.
///
/// By hand: both output variables are the texts of the evaluation and are where they were
/// after the first evaluation, outside of the simulator's memory; and after the first
/// evaluation the library does not ask the allocator for anything: 0 calls of `malloc` in
/// the 3000 evaluations (counted where the test can, glibc; there the first evaluation is
/// seen to ask).
pub fn same_place() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }
    const EVALS: usize = 1000;
    let (mut wrong, mut count) = (Vec::new(), 0);
    for (mode, (flag, ..)) in MODES.into_iter().enumerate() {
        let desc = find(load("simstr_plain", mode)?, "ss_each")?;
        let what = format!("ss_each{flag}");
        let texts = ["/home/user/the texts of one place", "tran of one place"];
        let mut sim = Buffers::new(66, 40);
        sim.put(65, "/setup");
        let mut dev = Device::new(desc);
        dev.setup(sim.at[65])?;
        let (cwd, kind) = one_place(&sim.at[..65]);
        sim.put(cwd, texts[0]);
        sim.put(kind, texts[1]);
        let mut lists = [
            Paras::new(&[(c"cwd", sim.at[cwd]), (c"analysis_type", sim.at[kind])]),
            Paras::new(&[(c"analysis_type", sim.at[kind]), (c"cwd", sim.at[cwd])]),
        ];
        counted::start(0);
        let mut flags = dev.watched(&mut lists[0], 1)?;
        let seen = counted::calls();
        let first = [dev.at("o"), dev.at("o_type")];
        counted::start(0);
        flags |= dev.watched(&mut lists[0], EVALS)?;
        flags |= dev.watched(&mut lists[1], EVALS)?;
        for n in 0..EVALS {
            flags |= dev.watched(&mut lists[n % 2], 1)?;
        }
        let calls = counted::calls();
        let after = [dev.at("o"), dev.at("o_type")];
        sim.spoil(cwd, texts[0]);
        sim.spoil(kind, texts[1]);
        same(&format!("{what}: the flags of the evaluations"), &flags, &0, &mut wrong);
        same(&format!("{what}: the texts"), &after.map(read), &texts, &mut wrong);
        same(&format!("{what}: where the texts are"), &after, &first, &mut wrong);
        let inside = after.map(|at| sim.heap.holds(at));
        same(&format!("{what}: in the memory of the simulator"), &inside, &[false; 2], &mut wrong);
        count += 4;
        if COUNTS_CALLS {
            let what = format!("{what}: calls of malloc");
            same(&format!("{what}: the first evaluation asks"), &(seen > 0), &true, &mut wrong);
            same(&format!("{what} after the first evaluation"), &calls, &0, &mut wrong);
            count += 2;
        }
    }
    report(&wrong, count);
    Ok(())
}

/// One name with many texts in rotation, each at an address of its own, as the name of the
/// instance is that a simulator gives to each instance. `ss_each` asks for "cwd"; the
/// simulator has 2, 16, 65, 1000 and 20000 different texts for it, which stay where they
/// are, and gives them in turn, three rounds. The two texts of the first row lie at
/// addresses with one place by [`place_by_address`]; the others lie in a row.
///
/// By hand: the output variable of every evaluation is the text of that evaluation; a text
/// is where it was in the first round, each text in a place of its own, none in the
/// simulator's memory; in the second and in the third round the library does not ask the
/// allocator for anything (0 calls of `malloc`, counted where the test can: glibc); and
/// the texts are still there when the simulator has written over all of its own.
pub fn rotation() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }
    const ROUNDS: usize = 3;
    let (mut wrong, mut count) = (Vec::new(), 0);
    for (mode, (flag, ..)) in MODES.into_iter().enumerate() {
        let desc = find(load("simstr_plain", mode)?, "ss_each")?;
        for texts in [2, 16, 65, 1000, 20000] {
            let what = format!("ss_each{flag}, {texts} texts");
            // names of instances below the top
            let all: Vec<String> = (0..texts)
                .map(|n| format!("xtop.xrow{}.xcell{}.m{n}of{texts}", n / 100, n % 7))
                .collect();
            let mut sim = Buffers::new(texts.max(65) + 2, 40);
            let (setup, kind) = (sim.at.len() - 2, sim.at.len() - 1);
            sim.put(setup, "/setup");
            sim.put(kind, "tran");
            let mut dev = Device::new(desc);
            dev.setup(sim.at[setup])?;
            // the buffer of each text
            let buffers: Vec<usize> = if texts == 2 {
                let (one, other) = one_place(&sim.at[..65]);
                vec![one, other]
            } else {
                (0..texts).collect()
            };
            for (text, &buffer) in all.iter().zip(&buffers) {
                sim.put(buffer, text);
            }
            let mut paras = Paras::new(&[(c"cwd", sim.at[0]), (c"analysis_type", sim.at[kind])]);
            let mut lib = Library::new(texts);
            let mut flags = 0;
            for round in 0..ROUNDS {
                if round == 1 {
                    counted::start(0);
                }
                for (n, (text, &buffer)) in all.iter().zip(&buffers).enumerate() {
                    paras.vals[0] = sim.at[buffer];
                    flags |= dev.watched(&mut paras, 1)?;
                    let at = dev.at("o");
                    lib.see(n, text, at, sim.heap.holds(at));
                }
            }
            let calls = counted::calls();
            for (text, &buffer) in all.iter().zip(&buffers) {
                sim.spoil(buffer, text);
            }
            let gone = (0..texts).filter(|&n| read(lib.at[n]) != all[n]).count();
            same(&format!("{what}: the flags of the evaluations"), &flags, &0, &mut wrong);
            same(&format!("{what}: the strings"), &lib.tally, &Tally::default(), &mut wrong);
            same(&format!("{what}: the places of the texts"), &lib.places(), &texts, &mut wrong);
            same(&format!("{what}: texts that are gone at the end"), &gone, &0, &mut wrong);
            count += 4;
            if COUNTS_CALLS {
                let what = format!("{what}: calls of malloc in the second and the third round");
                same(&what, &calls, &0, &mut wrong);
                count += 1;
            }
        }
    }
    report(&wrong, count);
    Ok(())
}

/// The index grows while it is read. Sixteen threads, each with an instance of `ss_each`,
/// evaluate at the same time, and each asks for the same 20000 different texts twice, in
/// an order of its own: a text that one thread enters is looked up by the others, and the
/// index is replaced by a larger one again and again while they read it. Every second text
/// of a thread is in a buffer of its own, which the thread writes over afterwards; the
/// others stay where all the simulators have them.
///
/// By hand: the output variable of every evaluation is the text of that evaluation; a text
/// has one place in the library, the same in all threads and both times, so there are
/// 20000 places; none lies in the memory of a simulator.
pub fn threads_index() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }
    const THREADS: usize = 16;
    const TEXTS: usize = 20000;
    // the step of each thread through the texts: 20000 has no factor but 2 and 5
    const STEPS: [usize; THREADS] = [1, 3, 7, 9, 11, 13, 17, 19, 21, 23, 27, 29, 31, 33, 37, 39];
    let texts: Vec<String> =
        (0..TEXTS).map(|n| format!("xgrow{}.xi{}.r{n}", n % 13, n / 50)).collect();
    for (mode, (flag, ..)) in MODES.into_iter().enumerate() {
        let shared = Shared(find(load("simstr_plain", mode)?, "ss_each")?);
        // the texts that stay: where they are, and the memory that they are in
        let mut pool = Heap::new(TEXTS * 64);
        let fixed: Vec<usize> = texts.iter().map(|text| pool.give(text, false) as usize).collect();
        let memory = pool.base as usize..pool.base as usize + pool.size;
        let found: Vec<Vec<usize>> = thread::scope(|scope| {
            let running: Vec<_> = (0..THREADS)
                .map(|id| {
                    let (shared, texts, fixed, memory) = (&shared, &texts, &fixed, &memory);
                    scope.spawn(move || {
                        let mut sim = Buffers::new(2, 64);
                        sim.put(0, "/setup");
                        sim.put(1, "tran");
                        let mut dev = Device::new(shared.desc());
                        assert!(dev.setup(sim.at[0]).is_ok(), "thread {id}: the set-up fails");
                        let mut paras =
                            Paras::new(&[(c"cwd", sim.at[0]), (c"analysis_type", sim.at[1])]);
                        let mut places = vec![0; TEXTS];
                        for step in 0..2 * TEXTS {
                            let n = (step * STEPS[id] + id * 1237) % TEXTS;
                            // in its own buffer the one time, where it stays the other
                            let own = (step + step / TEXTS) % 2 == 1;
                            if own {
                                sim.put(0, &texts[n]);
                            }
                            paras.vals[0] = if own { sim.at[0] } else { fixed[n] as *mut c_char };
                            let ret = dev.call(&mut paras, false).ok();
                            assert_eq!(ret, Some(0), "thread {id}, step {step}{flag}");
                            if own {
                                sim.spoil(0, &texts[n]);
                            }
                            let at = dev.at("o");
                            assert_eq!(read(at), texts[n], "thread {id}, step {step}{flag}");
                            let inside = sim.heap.holds(at) || memory.contains(&at);
                            assert!(!inside, "thread {id}, step {step}{flag}: the simulator's");
                            if places[n] == 0 {
                                places[n] = at;
                            }
                            assert_eq!(places[n], at, "thread {id}{flag}: text {n} moved");
                        }
                        places
                    })
                })
                .collect();
            running.into_iter().map(|running| running.join().unwrap()).collect()
        });
        for places in &found {
            assert_eq!(places, &found[0], "ss_each{flag}: one place for each text in all threads");
        }
        let places: BTreeSet<usize> = found[0].iter().copied().collect();
        assert_eq!(places.len(), TEXTS, "ss_each{flag}: the places of the texts");
        drop(pool);
    }
    Ok(())
}

/// The modules of `simstr_plain` in the mode `mode` in a library that has made no text
/// yet: a copy of the library file under a name with `name` in it, which the system loads
/// as another library.
fn fresh(mode: usize, name: &str) -> Res<Libs> {
    load("simstr_plain", mode)?;
    let temp = Utf8PathBuf::try_from(std::env::temp_dir())?;
    let lib_file =
        crate::lib_file_of(&temp.join(format!("openvaf_simstr_plain_{mode}.va")), MODES[mode].1);
    let copy = temp.join(format!("openvaf_simstr_{}_{name}.osdi", std::process::id()));
    std::fs::copy(lib_file, &copy)?;
    let libs = unsafe { load_osdi_lib(&copy) };
    // the library stays loaded without its file
    let _ = std::fs::remove_file(&copy);
    libs
}

/// No memory at one call of `malloc`. A library that has made no text yet ([`fresh`]) is
/// given 200 different texts for "cwd", one in each evaluation, in the one buffer of the
/// simulator, which it writes over afterwards; and the call number n of `malloc` of that
/// round finds no memory, n = 1 to 40: for the block of a text, for the first places of
/// the table of texts, or for what else the library keeps. Then the 200 texts are given
/// again, twice, and every call finds memory.
///
/// By hand: no evaluation returns a flag. In the first round each of the two output
/// variables is the text of its evaluation or the empty string, never a null pointer, and
/// at most one string of the round is empty: one call found no memory. In the second
/// round every string is its text, and a text that the first round had is where it was.
/// In the third round every string is where it was in the second, and the library does
/// not ask the allocator for anything (counted where the test can, glibc; there the first
/// round is seen to ask at least 200 times). No string lies in the simulator's memory.
pub fn no_memory() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }
    const TEXTS: usize = 200;
    let (mut wrong, mut count) = (Vec::new(), 0);
    for (mode, (flag, ..)) in MODES.into_iter().enumerate() {
        for n in 1..=40 {
            let desc = find(fresh(mode, &format!("{mode}_{n}"))?, "ss_each")?;
            let what = format!("ss_each{flag}, no memory at call {n}");
            let texts: Vec<String> =
                (0..TEXTS).map(|k| format!("/run {k}, no memory at call {n}")).collect();
            let mut sim = Buffers::new(2, 64);
            sim.put(0, "/setup");
            sim.put(1, "tran");
            let mut dev = Device::new(desc);
            dev.setup(sim.at[0])?;
            let mut paras = Paras::new(&[(c"cwd", sim.at[0]), (c"analysis_type", sim.at[1])]);
            // where the two strings of each evaluation are, by round, and the calls of
            // malloc of each round
            let mut at = [[[0usize; 2]; TEXTS]; 3];
            let mut calls = [0; 3];
            let mut flags = 0;
            for round in 0..3 {
                counted::start(if round == 0 { n } else { 0 });
                for (k, text) in texts.iter().enumerate() {
                    sim.put(0, text);
                    flags |= dev.watched(&mut paras, 1)?;
                    sim.spoil(0, text);
                    at[round][k] = [dev.at("o"), dev.at("o_type")];
                }
                calls[round] = counted::calls();
            }
            let hand = |k: usize| [texts[k].as_str(), "tran"];
            // strings of the first round that are empty, and that are neither empty nor
            // the text
            let (mut empty, mut other) = (0, 0);
            // strings of the second round that are not the text, and that are elsewhere
            // than the text was in the first round
            let (mut lost, mut moved) = (0, 0);
            // strings of the third round that are elsewhere than in the second, and
            // strings of any round in the memory of the simulator
            let (mut again, mut inside) = (0, 0);
            for k in 0..TEXTS {
                for which in 0..2 {
                    let [first, second, third] = [0, 1, 2].map(|round| at[round][k][which]);
                    let text = hand(k)[which];
                    empty += usize::from(read(first).is_empty());
                    other += usize::from(!read(first).is_empty() && read(first) != text);
                    lost += usize::from(read(second) != text);
                    moved += usize::from(read(first) == text && second != first);
                    again += usize::from(third != second);
                    inside +=
                        [first, second, third].iter().filter(|&&at| sim.heap.holds(at)).count();
                }
            }
            same(&format!("{what}: the flags of the evaluations"), &flags, &0, &mut wrong);
            let found = (other, empty > 1);
            let what_first =
                format!("{what}: the first round, strings that are wrong, and more than one empty");
            same(&what_first, &found, &(0, false), &mut wrong);
            let what_second =
                format!("{what}: the second round, strings that are wrong, and that moved");
            same(&what_second, &(lost, moved), &(0, 0), &mut wrong);
            same(&format!("{what}: the third round, strings that moved"), &again, &0, &mut wrong);
            same(&format!("{what}: in the memory of the simulator"), &inside, &0, &mut wrong);
            count += 5;
            if COUNTS_CALLS {
                let what = format!("{what}: calls of malloc, 200 in the first round, in the third");
                same(&what, &(calls[0] >= TEXTS, calls[2]), &(true, 0), &mut wrong);
                count += 1;
            }
        }
    }
    report(&wrong, count);
    Ok(())
}

/// Texts of every length, in one buffer. The simulator gives "cwd" the empty text and
/// texts of 1, 7, 8, 9, 15, 16, 17, 60 and 100000 characters, each the start of the longer
/// ones; for each of them the texts that differ from it in the first, in the middle or in
/// the last character alone; and texts with bytes above 127 that differ in one byte. All
/// are given in turn in the one buffer of the simulator, three rounds, and the simulator
/// writes over the buffer after every evaluation.
///
/// By hand: the output variable of every evaluation is the text of that evaluation; a text
/// is where it was in the first round, each of the different texts in a place of its own,
/// none in the simulator's memory; and in the second and in the third round the library
/// does not ask the allocator for anything (0 calls of `malloc`, counted where the test
/// can: glibc).
pub fn lengths() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }
    const ROUNDS: usize = 3;
    // no part of it comes again
    let mut state = 54321u32;
    let long: String = (0..100000)
        .map(|_| {
            state = state.wrapping_mul(1103515245).wrapping_add(12345);
            char::from(b'a' + ((state >> 16) % 26) as u8)
        })
        .collect();
    let mut texts = vec![String::new()];
    for len in [1, 7, 8, 9, 15, 16, 17, 60, 100000] {
        texts.push(long[..len].to_owned());
        for at in [0, len / 2, len - 1] {
            // a character that the text does not have
            let other = format!("{}#{}", &long[..at], &long[at + 1..len]);
            if !texts.contains(&other) {
                texts.push(other);
            }
        }
    }
    // two, three and four bytes above 127 for a character
    let above = ["\u{e9}", "\u{e8}", "/caf\u{e9}/run", "/caf\u{e8}/run"];
    texts.extend(above.map(str::to_owned));
    let above =
        ["\u{65e5}\u{672c}\u{8a9e}", "\u{65e5}\u{672c}\u{8a9f}", "\u{10ffff}", "\u{10fffe}"];
    texts.extend(above.map(str::to_owned));
    let different: BTreeSet<&String> = texts.iter().collect();
    assert_eq!(different.len(), texts.len(), "the texts of the test are different");
    let (mut wrong, mut count) = (Vec::new(), 0);
    for (mode, (flag, ..)) in MODES.into_iter().enumerate() {
        let desc = find(load("simstr_plain", mode)?, "ss_each")?;
        let what = format!("ss_each{flag}");
        let mut sim = Buffers::new(2, 100000);
        sim.put(0, "/setup");
        sim.put(1, "tran");
        let mut dev = Device::new(desc);
        dev.setup(sim.at[0])?;
        let mut paras = Paras::new(&[(c"cwd", sim.at[0]), (c"analysis_type", sim.at[1])]);
        let mut lib = Library::new(texts.len());
        let mut flags = 0;
        for round in 0..ROUNDS {
            if round == 1 {
                counted::start(0);
            }
            for (n, text) in texts.iter().enumerate() {
                sim.put(0, text);
                flags |= dev.watched(&mut paras, 1)?;
                sim.spoil(0, text);
                let at = dev.at("o");
                lib.see(n, text, at, sim.heap.holds(at));
            }
        }
        let calls = counted::calls();
        same(&format!("{what}: the flags of the evaluations"), &flags, &0, &mut wrong);
        same(&format!("{what}: the strings"), &lib.tally, &Tally::default(), &mut wrong);
        same(&format!("{what}: the places of the texts"), &lib.places(), &texts.len(), &mut wrong);
        count += 3;
        if COUNTS_CALLS {
            let what = format!("{what}: calls of malloc in the second and the third round");
            same(&what, &calls, &0, &mut wrong);
            count += 1;
        }
    }
    report(&wrong, count);
    Ok(())
}

/// A null pointer in the place of a text is the empty string of the library. The
/// simulator has the name "cwd" and no text for it. `ss_each` asks in the evaluation;
/// `ss_keep` asks at the set-up of the instance, for the first value of a variable, and
/// compares the variable with its parameter `want` in the evaluation: the flow is 3 S
/// where the two are equal and 5 S where they are not.
///
/// By hand: the string of `ss_each` is no null pointer; it is the empty string, in both of
/// two evaluations, and not the simulator's; the text of the other name is "tran". The
/// flow of `ss_keep` is 3 S with `want` as it is by default, the empty string (so `==`
/// with "" is true), and 5 S with `want` "x"; its output variable is the empty string. A
/// library that passes the null pointer on is not asked to compare: `==` reads through
/// both of its strings, and that ends the process.
pub fn null_text() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }
    let (mut wrong, mut count) = (Vec::new(), 0);
    for (mode, (flag, ..)) in MODES.into_iter().enumerate() {
        let libs = load("simstr_plain", mode)?;
        let mut heap = Heap::new(1024);
        let setup = heap.give("/setup", false);
        let kind = heap.give("tran", false);
        let null = ptr::null_mut();

        let what = format!("ss_each{flag}: a null pointer as \"cwd\"");
        let mut dev = Device::new(find(libs, "ss_each")?);
        dev.setup(setup)?;
        let mut paras = Paras::new(&[(c"cwd", null), (c"analysis_type", kind)]);
        count += 2;
        let mut strings = Vec::new();
        for first in [true, false] {
            let ret = dev.call(&mut paras, first)?;
            let at = dev.at("o");
            strings.push((ret, read(at), heap.holds(at), dev.text("o_type")));
        }
        same(&what, &strings, &vec![(0, "", false, "tran"); 2], &mut wrong);
        if dev.at("o") == 0 {
            wrong.push(format!(
                "ss_keep{flag}: not evaluated. This library passes the null pointer on, and \
                 `==` of a null pointer ends the process"
            ));
            continue;
        }

        let what = format!("ss_keep{flag}: a null pointer as \"cwd\" of the set-up");
        let mut flows = Vec::new();
        for want in [None, Some("x")] {
            let mut dev = Device::new(find(libs, "ss_keep")?);
            if let Some(want) = want {
                dev.want(want);
            }
            dev.setup_model(&mut Paras::cwd(setup))?;
            dev.setup_instance(&mut Paras::cwd(null))?;
            let seen = dev.eval(&mut Paras::cwd(setup), true)?;
            flows.push((seen.flow, read(dev.at("o"))));
        }
        same(&what, &flows, &vec![(both(3.0), ""), (both(5.0), "")], &mut wrong);
    }
    report(&wrong, count);
    Ok(())
}
