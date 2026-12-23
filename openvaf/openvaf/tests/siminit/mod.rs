//! `$simparam` and `$simparam$str` where a module is initialised: in an `analog initial`
//! block and in the first value of a variable.
//!
//! "The analog initial block is executed once for each analysis" and "before a matrix
//! solution is available" (Verilog-AMS 2023, 5.2.1); `$simparam` and `$simparam$str` are
//! "Supported in analog context" (Table 9-12), and the block may hold them: it "shall not
//! contain" statements with access functions or analog operators, contribution statements
//! and event control statements, and nothing else.
//!
//! With full Verilog-A semantics (`-s`) the block runs once, where the instance is set up:
//! a call in it is answered by the simulation parameters that `setup_instance` is given,
//! whether the variable that it reaches is kept from one evaluation to the next or not, and
//! wherever the call stands. So is the call of a first value (`real x = $simparam(...);`),
//! with `-s` and without. A call of the analog block is answered by the parameters of the
//! evaluation, also where a call of the set-up has the same arguments: the two are never
//! one value. Without `-s` the block is a part of every evaluation, as it was.
//!
//! The mock simulator gives the set-up and the evaluations different parameters: "known" is
//! 3 at the set-up and 7 in an evaluation unless a test says otherwise, and 2 is the default
//! of every call. Each module has `I(a, b) <+ x * V(a, b);` or the line that is shown, so
//! the flow at 1 V and its derivative are the value. The values are written by hand.
//!
//! The sources of `openvaf/test_data/siminit` are those that ended the compiler with
//! "HiddenStateInit(..) depends on the operating point" ([`q1_sources`]). The lint is in
//! the UI test `simparam_initial.va`, where the calls land in `sim_back` (`init/tests.rs`).

use std::collections::BTreeMap;
use std::ffi::CString;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::Mutex;

use anyhow::{anyhow, bail};
use camino::Utf8PathBuf;
use mini_harness::Result;
use openvaf::{CompilationTermination, LLVMCodeGenOptLevel};
use stdx::openvaf_test_data;

use crate::file_tasks::{report, same};
use crate::load::{
    load_osdi_lib, osdi_str, record_log, take_log, EvalFlags, LogMessage, OsdiDescriptor,
    OsdiInstance, OsdiModel, SetupParas, JACOBIAN_ENTRY_RESIST_CONST,
    JACOBIAN_ENTRY_RESIST_WEAK_CONST, LOG_LVL_DISPLAY, LOG_LVL_FATAL,
};
use crate::mock_sim::MockSimulation;
use crate::{compile_opts, lib_file_of};

/// Without `-s`, with it, and both with `-O 0`: what it is called, `compact`, and whether
/// the code is not optimized
const MODES: [(&str, bool, bool); 4] = [
    ("", true, false),
    (" (-s)", false, false),
    (" (-O 0)", true, true),
    (" (-s -O 0)", false, true),
];
/// The modes of [`MODES`] without `-s`
const COMPACT: [usize; 2] = [0, 2];
/// The modes of [`MODES`] with `-s`
const FULL: [usize; 2] = [1, 3];
const ALL: [usize; 4] = [0, 1, 2, 3];

type Libs = &'static [OsdiDescriptor];

/// What a step of a test gives, or why it could not be made
type Res<T = ()> = anyhow::Result<T>;

/// The modules of `text`, compiled in the mode `mode` of [`MODES`] from the file of the
/// case `case` and loaded. A case is compiled once for each mode.
fn load(case: &str, text: &str, mode: usize) -> Res<Libs> {
    // the source of the case and where its library is
    static COMPILED: Mutex<BTreeMap<(String, usize), (String, Utf8PathBuf)>> =
        Mutex::new(BTreeMap::new());
    let key = (case.to_owned(), mode);
    let mut compiled = COMPILED.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some((known, lib_file)) = compiled.get(&key) {
        assert_eq!(known, text, "the case {case} has one source");
        return Ok(unsafe { load_osdi_lib(lib_file)? });
    }
    let (flag, compact, unoptimized) = MODES[mode];
    let file = source_file(case, mode)?;
    std::fs::write(&file, format!("`include \"disciplines.vams\"\n{text}"))?;
    let mut opts = compile_opts(&file, compact);
    if unoptimized {
        opts.opt_lvl = LLVMCodeGenOptLevel::LLVMCodeGenLevelNone;
    }
    let lib_file = match catch_unwind(AssertUnwindSafe(|| openvaf::compile(&opts))) {
        Ok(Ok(CompilationTermination::Compiled { lib_file })) => lib_file,
        Ok(Ok(CompilationTermination::FatalDiagnostic)) => bail!("the file is refused{flag}"),
        Ok(Err(err)) => bail!("the file is refused{flag}: {err:#}"),
        Err(_) => bail!("the compiler ends with a panic{flag}"),
    };
    let libs = unsafe { load_osdi_lib(&lib_file)? };
    compiled.insert(key, (text.to_owned(), lib_file));
    Ok(libs)
}

/// The file that the case `case` is compiled from in the mode `mode` of [`MODES`]
fn source_file(case: &str, mode: usize) -> Res<Utf8PathBuf> {
    let dir = Utf8PathBuf::try_from(std::env::temp_dir())?;
    Ok(dir.join(format!("openvaf_siminit_{case}_{mode}.va")))
}

/// The module `name` of `libs`
fn find(libs: Libs, name: &str) -> Res<&'static OsdiDescriptor> {
    libs.iter()
        .find(|desc| unsafe { osdi_str(desc.name) } == name)
        .ok_or_else(|| anyhow!("no module {name}"))
}

/// The module `name` with the ports `a` and `b` and the items `items`
fn module(name: &str, items: &str) -> String {
    format!("module {name}(a, b);\n    inout a, b;\n    electrical a, b;\n{items}endmodule\n")
}

/// `x` is "known" of the analog initial block, and a crossing assigns it 5
const KEPT: &str = "    real x;\n    analog initial x = $simparam(\"known\", 2.0);\n    analog \
                    begin\n        @(cross(V(a) - 10.0, 0)) x = 5.0;\n        I(a, b) <+ x * V(a, \
                    b);\n    end\n";

/// The same without the event: nothing keeps `x`
const NOT_KEPT: &str =
    "    real x;\n    analog initial x = $simparam(\"known\", 2.0);\n    analog \
                        I(a, b) <+ x * V(a, b);\n";

/// The simulation parameters that a call is given
#[derive(Clone, Default)]
struct Given {
    reals: Vec<(&'static str, f64)>,
    strs: Vec<(&'static str, String)>,
}

/// No parameter at all
fn nothing() -> Given {
    Given::default()
}

/// The real parameter "known"
fn known(val: f64) -> Given {
    Given { reals: vec![("known", val)], strs: Vec::new() }
}

impl Given {
    /// With the string parameter "cwd" as well
    fn cwd(mut self, val: &str) -> Given {
        self.strs.push(("cwd", val.to_owned()));
        self
    }

    fn give(&self, paras: &mut SetupParas) {
        for &(name, val) in &self.reals {
            paras.set_real(name, val);
        }
        for (name, val) in &self.strs {
            paras.set_str(name, val);
        }
    }
}

/// A model and one instance of it, set up
struct Device {
    desc: &'static OsdiDescriptor,
    model: OsdiModel,
    instance: OsdiInstance,
    sim: MockSimulation,
    /// What the set-up of the model and of the instance logged
    setup_log: Vec<LogMessage>,
}

impl Device {
    /// Sets a model and an instance of `desc` up, both with the simulation parameters
    /// `setup`. Every evaluation is given `eval`.
    fn new(desc: &'static OsdiDescriptor, setup: &Given, eval: &Given) -> Res<Device> {
        Device::with(desc, setup, setup, eval)
    }

    /// As [`new`](Self::new), with `model_setup` for the set-up of the model and `setup`
    /// for that of the instance
    fn with(
        desc: &'static OsdiDescriptor,
        model_setup: &Given,
        setup: &Given,
        eval: &Given,
    ) -> Res<Device> {
        let mut model = desc.new_model();
        model_setup.give(&mut model.setup_paras);
        let mut instance = model.new_instance();
        setup.give(&mut instance.setup_paras);
        record_log();
        let done = model
            .process_params()
            .and_then(|()| instance.mock_simulation(&model, desc.num_terminals, 300.0));
        let setup_log = take_log();
        let mut sim = done?;
        for &(name, val) in &eval.reals {
            sim.simparams.push((CString::new(name).unwrap(), val));
        }
        for (name, val) in &eval.strs {
            let val = CString::new(val.as_str()).unwrap();
            sim.simparams_str.push((CString::new(*name).unwrap(), val));
        }
        Ok(Device { desc, model, instance, sim, setup_log })
    }

    /// One evaluation with `volts` from a to b: the flow from a to b for each volt, and its
    /// derivative by the potential of a. With `event` the simulator says that every event
    /// of the module occurs: it is one that schedules the events (`SCHEDULES_EVENTS`).
    fn eval(&mut self, volts: f64, event: bool) -> Res<(f64, f64)> {
        self.sim.clear();
        self.sim.set_voltage("a", volts);
        self.sim.set_voltage("b", 0.0);
        for i in 0..self.desc.events().len() {
            self.instance.set_event_trigger(i, i32::from(event));
        }
        let flags = EvalFlags::ANALYSIS_TRAN | EvalFlags::CALC_OP | EvalFlags::SCHEDULES_EVENTS;
        let ret = self.instance.eval(&self.model, &mut self.sim, flags);
        if !ret.is_empty() {
            bail!("the evaluation returned {ret:?}");
        }
        self.instance.load_dae(&self.model, &mut self.sim);
        Ok((self.sim.read_residual("a").0 / volts, self.sim.read_jacobian("a", "a").0))
    }

    /// As [`eval`](Self::eval) at 1 V, with what the evaluation logged
    fn eval_logged(&mut self) -> Res<((f64, f64), Vec<LogMessage>)> {
        record_log();
        let found = self.eval(1.0, false);
        let log = take_log();
        Ok((found?, log))
    }

    /// The simulator accepts the last evaluation
    fn accept(&mut self) {
        self.instance.accept(&self.model, self.sim.abstime, 1.0);
    }

    /// The instance is set up once more with the simulation parameters `setup`, with a new
    /// hidden state if `init_hidden_state` (see `OsdiInstance::setup_again`). Returns what
    /// that logged.
    fn setup_again(&mut self, setup: &Given, init_hidden_state: bool) -> Res<Vec<LogMessage>> {
        setup.give(&mut self.instance.setup_paras);
        record_log();
        let terminals = self.desc.num_terminals;
        let done = self.instance.setup_again(&self.model, terminals, 300.0, init_hidden_state);
        let log = take_log();
        done?;
        Ok(log)
    }
}

/// Both numbers of an evaluation are `val`
fn both(val: f64) -> (f64, f64) {
    (val, val)
}

/// A line that a display task of the set-up or of an evaluation logs (the handle of the
/// mock simulator is `foo` in both)
fn shown(text: &str) -> LogMessage {
    LogMessage { handle: "foo".to_owned(), lvl: LOG_LVL_DISPLAY, msg: text.to_owned() }
}

/// Runs `check` for each mode of `modes` with the modules of `text`: it is given the
/// modules, what the mode is called, and where to say what is not as written by hand. A
/// file that does not compile and a step that cannot be made are said there too.
fn each_mode(
    case: &str,
    text: &str,
    modes: &[usize],
    check: &mut dyn FnMut(Libs, &str, &mut Vec<String>) -> Res,
) {
    let mut wrong = Vec::new();
    for &mode in modes {
        let done = load(case, text, mode).and_then(|libs| check(libs, MODES[mode].0, &mut wrong));
        if let Err(err) = done {
            wrong.push(format!("{case}{}: {err:#}", MODES[mode].0));
        }
    }
    assert!(
        wrong.is_empty(),
        "{case}: {} are not as expected:\n{}",
        wrong.len(),
        wrong.iter().take(40).cloned().collect::<Vec<_>>().join("\n")
    );
}

/// `analog initial x = $simparam("known", 2.0);` with a kept `x`: the set-up has no "known",
/// so `x` is the default in the first evaluation and in the second, whatever the
/// evaluations are given
pub fn default() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }
    each_mode("kept", &module("kept", KEPT), &FULL, &mut |libs, flag, wrong| {
        let mut dev = Device::new(find(libs, "kept")?, &nothing(), &known(7.0))?;
        let first = dev.eval(1.0, false)?;
        dev.accept();
        let second = dev.eval(1.0, false)?;
        same(&format!("kept{flag}: two evaluations"), &[first, second], &[both(2.0); 2], wrong);
        same(&format!("kept{flag}: the log of the set-up"), &dev.setup_log, &Vec::new(), wrong);
        Ok(())
    });
    Ok(())
}

/// The same module: `x` is what the set-up is given, over orders of magnitude, with a
/// negative value and with zero
pub fn setup_value() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }
    each_mode("kept", &module("kept", KEPT), &FULL, &mut |libs, flag, wrong| {
        for val in [3.0, 1e-15, 1.0, 1e15, -4.0, 0.0] {
            let mut dev = Device::new(find(libs, "kept")?, &known(val), &known(7.0))?;
            let first = dev.eval(1.0, false)?;
            dev.accept();
            let second = dev.eval(1.0, false)?;
            let what = format!("kept{flag}, known={val:e} at the set-up");
            same(&what, &[first, second], &[both(val); 2], wrong);
        }
        Ok(())
    });
    Ok(())
}

/// The same module: the event assigns 5, and that is kept
pub fn event_kept() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }
    each_mode("kept", &module("kept", KEPT), &FULL, &mut |libs, flag, wrong| {
        let mut dev = Device::new(find(libs, "kept")?, &known(3.0), &known(7.0))?;
        let before = dev.eval(1.0, false)?;
        dev.accept();
        let at_event = dev.eval(10.0, true)?;
        dev.accept();
        let after = dev.eval(1.0, false)?;
        let hand = [both(3.0), both(5.0), both(5.0)];
        same(
            &format!("kept{flag}: before, at and after the event"),
            &[before, at_event, after],
            &hand,
            wrong,
        );
        Ok(())
    });
    Ok(())
}

/// The module `str_<len>`: `s` is "cwd" of the analog initial block, and the flow says
/// whether it is `text`
fn str_module(text: &str) -> String {
    let items = format!(
        "    string s;\n    analog initial s = $simparam$str(\"cwd\");\n    analog begin\n        \
         @(cross(V(a) - 10.0, 0)) s = \"x\";\n        I(a, b) <+ ((s == \"{text}\") ? 3.0 : 5.0) * \
         V(a, b);\n    end\n"
    );
    module(&format!("str_{}", text.len()), &items)
}

/// `analog initial s = $simparam$str("cwd");` with a kept `s`: the string of the set-up, of
/// 2, 0, 1 and 1000 characters, and not that of the evaluations
pub fn string() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }
    let texts = ["/w".to_owned(), String::new(), "w".to_owned(), "w".repeat(1000)];
    let text: String = texts.iter().map(|text| str_module(text)).collect();
    each_mode("str", &text, &FULL, &mut |libs, flag, wrong| {
        for text in &texts {
            let name = format!("str_{}", text.len());
            let desc = find(libs, &name)?;
            let mut dev = Device::new(desc, &nothing().cwd(text), &nothing().cwd("/other"))?;
            let first = dev.eval(1.0, false)?;
            dev.accept();
            let second = dev.eval(1.0, false)?;
            dev.accept();
            let at_event = dev.eval(10.0, true)?;
            dev.accept();
            let after = dev.eval(1.0, false)?;
            let hand = [both(3.0), both(3.0), both(5.0), both(5.0)];
            same(&format!("{name}{flag}"), &[first, second, at_event, after], &hand, wrong);
            // the other way round: the string of the evaluation is not read
            let mut dev = Device::new(desc, &nothing().cwd("/other"), &nothing().cwd(text))?;
            let found = dev.eval(1.0, false)?;
            same(
                &format!("{name}{flag}: the text in the evaluation only"),
                &found,
                &both(5.0),
                wrong,
            );
        }
        Ok(())
    });
    Ok(())
}

/// `analog initial $swrite(s, "%g", $simparam("known", 2.0));` and the same with
/// `$sformat`, with a kept `s`: the text of the value of the set-up
pub fn swrite() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }
    let items = |task: &str| {
        format!(
            "    string s;\n    analog initial {task}(s, \"%g\", $simparam(\"known\", 2.0));\n    \
             analog begin\n        @(cross(V(a) - 10.0, 0)) s = \"x\";\n        I(a, b) <+ ((s == \
             \"1.5\") ? 3.0 : 5.0) * V(a, b);\n    end\n"
        )
    };
    let text = module("sw", &items("$swrite")) + &module("sf", &items("$sformat"));
    each_mode("swrite", &text, &FULL, &mut |libs, flag, wrong| {
        for name in ["sw", "sf"] {
            let desc = find(libs, name)?;
            let mut dev = Device::new(desc, &known(1.5), &known(7.0))?;
            let first = dev.eval(1.0, false)?;
            dev.accept();
            let second = dev.eval(1.0, false)?;
            same(
                &format!("{name}{flag}: 1.5 at the set-up"),
                &[first, second],
                &[both(3.0); 2],
                wrong,
            );
            // the default at the set-up is the text "2", and 1.5 in the evaluation is not read
            let mut dev = Device::new(desc, &nothing(), &known(1.5))?;
            let found = dev.eval(1.0, false)?;
            same(&format!("{name}{flag}: 1.5 in the evaluation only"), &found, &both(5.0), wrong);
        }
        Ok(())
    });
    Ok(())
}

/// `real x = $simparam("known", 2.0);` with a kept `x` and no analog initial block
const FIRST_VALUE: &str = "    real x = $simparam(\"known\", 2.0);\n    analog begin\n        \
                           @(cross(V(a) - 10.0, 0)) x = 5.0;\n        I(a, b) <+ x * V(a, b);\n    \
                           end\n";

/// The first value of a kept variable: the default where the set-up has no "known", what
/// the set-up is given where it has one, and the event's value afterwards
pub fn first_value() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }
    each_mode("first", &module("first", FIRST_VALUE), &FULL, &mut |libs, flag, wrong| {
        let desc = find(libs, "first")?;
        let mut dev = Device::new(desc, &nothing(), &known(7.0))?;
        let first = dev.eval(1.0, false)?;
        dev.accept();
        let second = dev.eval(1.0, false)?;
        same(
            &format!("first{flag}: no \"known\" at the set-up"),
            &[first, second],
            &[both(2.0); 2],
            wrong,
        );
        let mut dev = Device::new(desc, &known(3.0), &known(7.0))?;
        let before = dev.eval(1.0, false)?;
        dev.accept();
        let at_event = dev.eval(10.0, true)?;
        dev.accept();
        let after = dev.eval(1.0, false)?;
        let hand = [both(3.0), both(5.0), both(5.0)];
        same(&format!("first{flag}: 3 at the set-up"), &[before, at_event, after], &hand, wrong);
        Ok(())
    });
    Ok(())
}

/// The flow of the modules that read "known" twice: ten times `x`, and the call of the
/// analog block
const TWICE: &str = "I(a, b) <+ (10.0 * x + $simparam(\"known\", 2.0)) * V(a, b);";

/// A call of the analog initial block and a call of the analog block with the same
/// arguments are two values: 10 * 3 + 7, where one value for both gives 33 or 77
pub fn not_merged() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }
    let items = format!(
        "    real x;\n    analog initial x = $simparam(\"known\", 2.0);\n    analog begin\n        \
         @(cross(V(a) - 10.0, 0)) x = 5.0;\n        {TWICE}\n    end\n"
    );
    each_mode("twice", &module("twice", &items), &FULL, &mut |libs, flag, wrong| {
        let mut dev = Device::new(find(libs, "twice")?, &known(3.0), &known(7.0))?;
        let first = dev.eval(1.0, false)?;
        dev.accept();
        let second = dev.eval(1.0, false)?;
        same(&format!("twice{flag}"), &[first, second], &[both(37.0); 2], wrong);
        Ok(())
    });
    Ok(())
}

/// The same for the first value of a variable, kept (`fvk`, with the event) and not kept
/// (`fvn`), with `-s` and without
pub fn first_value_not_merged() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }
    let kept = format!(
        "    real x = $simparam(\"known\", 2.0);\n    analog begin\n        @(cross(V(a) - 10.0, \
         0)) x = 5.0;\n        {TWICE}\n    end\n"
    );
    let not_kept = format!("    real x = $simparam(\"known\", 2.0);\n    analog {TWICE}\n");
    let text = module("fvk", &kept) + &module("fvn", &not_kept);
    each_mode("first_twice", &text, &ALL, &mut |libs, flag, wrong| {
        for name in ["fvk", "fvn"] {
            let mut dev = Device::new(find(libs, name)?, &known(3.0), &known(7.0))?;
            let first = dev.eval(1.0, false)?;
            dev.accept();
            let second = dev.eval(1.0, false)?;
            same(&format!("{name}{flag}"), &[first, second], &[both(37.0); 2], wrong);
        }
        Ok(())
    });
    Ok(())
}

/// The default value of a parameter and a call of the analog block with the same
/// arguments. `pt`: a parameter of the model, whose default the set-up of the model reads
/// (3). `pti`: a parameter of the instance, whose default the set-up of the instance reads
/// (4). The call of the analog block is that of the evaluation (7) in both.
pub fn param_twin() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }
    let flow = "analog I(a, b) <+ (10.0 * p + $simparam(\"known\", 2.0)) * V(a, b);";
    let of_model = format!("    parameter real p = $simparam(\"known\", 2.0);\n    {flow}\n");
    let of_instance = format!(
        "    (* type = \"instance\" *) parameter real p = $simparam(\"known\", 2.0);\n    {flow}\n"
    );
    let text = module("pt", &of_model) + &module("pti", &of_instance);
    each_mode("param_twin", &text, &ALL, &mut |libs, flag, wrong| {
        for (name, hand) in [("pt", 37.0), ("pti", 47.0)] {
            let desc = find(libs, name)?;
            let mut dev = Device::with(desc, &known(3.0), &known(4.0), &known(7.0))?;
            let first = dev.eval(1.0, false)?;
            let second = dev.eval(1.0, false)?;
            same(&format!("{name}{flag}"), &[first, second], &[both(hand); 2], wrong);
        }
        Ok(())
    });
    Ok(())
}

/// One rule for the whole block: with `-s` a variable of the analog initial block that
/// nothing keeps has the value of the set-up as well
pub fn not_kept() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }
    each_mode("nk", &module("nk", NOT_KEPT), &FULL, &mut |libs, flag, wrong| {
        let mut dev = Device::new(find(libs, "nk")?, &known(3.0), &known(7.0))?;
        let first = dev.eval(1.0, false)?;
        dev.accept();
        let second = dev.eval(1.0, false)?;
        same(&format!("nk{flag}"), &[first, second], &[both(3.0); 2], wrong);
        Ok(())
    });
    Ok(())
}

/// Without `-s` the analog initial block is a part of every evaluation, as it was: the
/// call is answered by the parameters of the evaluation
pub fn compact_same() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }
    for (name, items) in [("kept", KEPT), ("nk", NOT_KEPT)] {
        each_mode(name, &module(name, items), &COMPACT, &mut |libs, flag, wrong| {
            let desc = find(libs, name)?;
            let mut dev = Device::new(desc, &known(3.0), &known(7.0))?;
            let first = dev.eval(1.0, false)?;
            dev.accept();
            let second = dev.eval(1.0, false)?;
            same(
                &format!("{name}{flag}: 7 in the evaluations"),
                &[first, second],
                &[both(7.0); 2],
                wrong,
            );
            let mut dev = Device::new(desc, &known(3.0), &nothing())?;
            let found = dev.eval(1.0, false)?;
            same(
                &format!("{name}{flag}: no \"known\" in the evaluation"),
                &found,
                &both(2.0),
                wrong,
            );
            Ok(())
        });
    }
    Ok(())
}

/// `$simparam("nosuch")` without a default, in the analog initial block (`unk`) and as a
/// first value (`unkf`), with a kept `x`: where the set-up has no such parameter it ends
/// with the fatal flag and the message of the library, and the compiler does not end with
/// a panic. Where the set-up has it, that is the value, and the evaluation needs none.
/// With a default (`unkd`) the default is the value and nothing is logged.
pub fn unknown() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }
    let event =
        "    analog begin\n        @(cross(V(a) - 10.0, 0)) x = 5.0;\n        I(a, b) <+ x * \
                 V(a, b);\n    end\n";
    let block = |value: &str| format!("    real x;\n    analog initial x = {value};\n{event}");
    let text = module("unk", &block("$simparam(\"nosuch\")"))
        + &module("unkf", &format!("    real x = $simparam(\"nosuch\");\n{event}"))
        + &module("unkd", &block("$simparam(\"nosuch\", 4.0)"));
    each_mode("unknown", &text, &FULL, &mut |libs, flag, wrong| {
        for name in ["unk", "unkf"] {
            let desc = find(libs, name)?;
            // no such parameter at the set-up, one in the evaluation
            let model = desc.new_model();
            model.process_params()?;
            let mut instance = model.new_instance();
            record_log();
            let done = instance.mock_simulation(&model, desc.num_terminals, 300.0);
            let log = take_log();
            let said = done.err().map(|err| err.to_string());
            let what = format!("{name}{flag}: the set-up without \"nosuch\"");
            same(&what, &said, &Some("Verilog-A $fatal was called".to_owned()), wrong);
            let hand = vec![LogMessage {
                handle: "foo".to_owned(),
                lvl: LOG_LVL_FATAL,
                msg: "unknown $simparamnosuch".to_owned(),
            }];
            same(&format!("{what}: its log"), &log, &hand, wrong);

            let given = Given { reals: vec![("nosuch", 3.0)], strs: Vec::new() };
            let mut dev = Device::new(desc, &given, &nothing())?;
            let (found, log) = dev.eval_logged()?;
            same(
                &format!("{name}{flag}: \"nosuch\" at the set-up only"),
                &found,
                &both(3.0),
                wrong,
            );
            let logged = [dev.setup_log.clone(), log].concat();
            same(
                &format!("{name}{flag}: \"nosuch\" at the set-up only: the log"),
                &logged,
                &Vec::new(),
                wrong,
            );
        }
        let mut dev = Device::new(find(libs, "unkd")?, &nothing(), &nothing())?;
        let (found, log) = dev.eval_logged()?;
        same(&format!("unkd{flag}: the default"), &found, &both(4.0), wrong);
        let logged = [dev.setup_log.clone(), log].concat();
        same(&format!("unkd{flag}: the log"), &logged, &Vec::new(), wrong);
        Ok(())
    });
    Ok(())
}

/// Display tasks of an analog initial block with a call as their argument. With `-s` they
/// are tasks of the set-up: each call of `setup_instance` logs the three lines once, with
/// what that call is given, and an evaluation logs nothing. Without `-s` they run in every
/// evaluation, with what the evaluation is given, and the set-up logs nothing.
pub fn display() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }
    let items = "    analog initial begin\n        $display(\"g=%g\", $simparam(\"known\", \
                 2.0));\n        $strobe(\"s=%g\", 2.0 * $simparam(\"known\", 2.0));\n        \
                 $display(\"c=%s\", $simparam$str(\"cwd\"));\n    end\n    analog I(a, b) <+ V(a, \
                 b);\n";
    let lines = |g: &str, s: &str, c: &str| {
        vec![shown(&format!("g={g}\n")), shown(&format!("s={s}\n")), shown(&format!("c={c}\n"))]
    };
    let text = module("dsp", items);
    each_mode("display", &text, &FULL, &mut |libs, flag, wrong| {
        let desc = find(libs, "dsp")?;
        let mut dev = Device::new(desc, &known(3.0).cwd("/w"), &known(7.0).cwd("/other"))?;
        same(&format!("dsp{flag}: the set-up"), &dev.setup_log, &lines("3", "6", "/w"), wrong);
        for at in 1..=2 {
            let (found, log) = dev.eval_logged()?;
            same(
                &format!("dsp{flag}: evaluation {at}"),
                &(found, log),
                &(both(1.0), Vec::new()),
                wrong,
            );
            dev.accept();
        }
        for init_hidden_state in [false, true] {
            let log = dev.setup_again(&known(4.0).cwd("/v"), init_hidden_state)?;
            same(&format!("dsp{flag}: the set-up again"), &log, &lines("4", "8", "/v"), wrong);
        }
        let (_, log) = dev.eval_logged()?;
        same(&format!("dsp{flag}: an evaluation after that"), &log, &Vec::new(), wrong);
        Ok(())
    });
    each_mode("display", &text, &COMPACT, &mut |libs, flag, wrong| {
        let desc = find(libs, "dsp")?;
        let mut dev = Device::new(desc, &known(3.0).cwd("/w"), &known(7.0).cwd("/other"))?;
        same(&format!("dsp{flag}: the set-up"), &dev.setup_log, &Vec::new(), wrong);
        for at in 1..=2 {
            let (found, log) = dev.eval_logged()?;
            let hand = (both(1.0), lines("7", "14", "/other"));
            same(&format!("dsp{flag}: evaluation {at}"), &(found, log), &hand, wrong);
            dev.accept();
        }
        let log = dev.setup_again(&known(4.0).cwd("/v"), true)?;
        same(&format!("dsp{flag}: the set-up again"), &log, &Vec::new(), wrong);
        Ok(())
    });
    Ok(())
}

/// The set-up runs again, as for another temperature or before a new analysis, with
/// another value: a variable of the block that nothing keeps has the new value, and a kept
/// one has it where that set-up starts the hidden state afresh (`INIT_HIDDEN_STATE`).
/// Without that flag the kept variable stays what it was.
pub fn again() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }
    each_mode("kept", &module("kept", KEPT), &FULL, &mut |libs, flag, wrong| {
        let mut dev = Device::new(find(libs, "kept")?, &known(3.0), &known(7.0))?;
        let first = dev.eval(1.0, false)?;
        dev.accept();
        dev.setup_again(&known(4.0), false)?;
        let kept = dev.eval(1.0, false)?;
        dev.accept();
        dev.setup_again(&known(4.0), true)?;
        let afresh = dev.eval(1.0, false)?;
        dev.accept();
        let second = dev.eval(1.0, false)?;
        let hand = [both(3.0), both(3.0), both(4.0), both(4.0)];
        same(
            &format!("kept{flag}: set up again with 4"),
            &[first, kept, afresh, second],
            &hand,
            wrong,
        );
        Ok(())
    });
    each_mode("nk", &module("nk", NOT_KEPT), &FULL, &mut |libs, flag, wrong| {
        let mut dev = Device::new(find(libs, "nk")?, &known(3.0), &known(7.0))?;
        let first = dev.eval(1.0, false)?;
        dev.setup_again(&known(4.0), false)?;
        let second = dev.eval(1.0, false)?;
        dev.setup_again(&known(-6.0), true)?;
        let third = dev.eval(1.0, false)?;
        let hand = [both(3.0), both(4.0), both(-6.0)];
        same(
            &format!("nk{flag}: set up again with 4 and -6"),
            &[first, second, third],
            &hand,
            wrong,
        );
        Ok(())
    });
    Ok(())
}

/// Where the call stands in the analog initial block: a name, the declarations, the
/// statements that give `x` its value, and that value by hand for what the call is answered
/// with: "known", and whether "cwd" is "/w"
type Place = (&'static str, &'static str, &'static str, fn(f64, bool) -> f64);

const PLACES: [Place; 18] = [
    ("assign", "    real x;\n", "x = $simparam(\"known\", 2.0);", |k, _| k),
    ("no_default", "    real x;\n", "x = $simparam(\"known\");", |k, _| k),
    ("expr", "    real x;\n", "x = 2.0 * $simparam(\"known\", 2.0) + 1.0;", |k, _| 2.0 * k + 1.0),
    (
        "arg",
        "    real x;\n    analog function real f;\n        input v;\n        real v;\n        f = \
         2.0 * v;\n    endfunction\n",
        "x = f($simparam(\"known\", 2.0));",
        |k, _| 2.0 * k,
    ),
    (
        "inside",
        "    real x;\n    analog function real g;\n        input v;\n        real v;\n        g = \
         v * $simparam(\"known\", 2.0);\n    endfunction\n",
        "x = g(2.0);",
        |k, _| 2.0 * k,
    ),
    (
        "if",
        "    real x;\n",
        "if ($simparam(\"known\", 2.0) > 5.0) x = 30.0; else if ($simparam(\"known\", 2.0) > 2.5) \
         x = 40.0; else x = 50.0;",
        |k, _| {
            if k > 5.0 {
                30.0
            } else if k > 2.5 {
                40.0
            } else {
                50.0
            }
        },
    ),
    (
        "case",
        "    real x;\n",
        "case ($rtoi($simparam(\"known\", 2.0))) 3: x = 13.0; 7: x = 17.0; default: x = 12.0; \
         endcase",
        |k, _| {
            if k == 3.0 {
                13.0
            } else if k == 7.0 {
                17.0
            } else {
                12.0
            }
        },
    ),
    ("ternary", "    real x;\n", "x = ($simparam(\"known\", 2.0) > 5.0) ? 30.0 : 40.0;", |k, _| {
        if k > 5.0 {
            30.0
        } else {
            40.0
        }
    }),
    (
        "bound",
        "    real x;\n    integer i;\n",
        "x = 0.0; for (i = 0; i < $simparam(\"known\", 2.0); i = i + 1) x = x + 1.0;",
        |k, _| k,
    ),
    (
        "name",
        "    real x;\n    parameter string nm = \"known\";\n",
        "x = $simparam(nm, 2.0);",
        |k, _| k,
    ),
    (
        "name_var",
        "    real x;\n    string nm;\n",
        "nm = \"known\"; x = $simparam(nm, 2.0);",
        |k, _| k,
    ),
    ("output", "    (* desc = \"kept\" *) real x;\n", "x = $simparam(\"known\", 2.0);", |k, _| k),
    ("str", "    real x;\n", "x = ($simparam$str(\"cwd\") == \"/w\") ? 3.0 : 5.0;", |_, w| {
        if w {
            3.0
        } else {
            5.0
        }
    }),
    (
        "default_expr",
        "    real x;\n    parameter real p = 1.0;\n",
        "x = $simparam(\"known\", 2.0 * p);",
        |k, _| k,
    ),
    ("through", "    real x, y;\n", "y = $simparam(\"known\", 2.0); x = 2.0 * y;", |k, _| 2.0 * k),
    (
        "swrite",
        "    real x;\n    string t;\n",
        "$swrite(t, \"%g\", $simparam(\"known\", 2.0)); x = (t == \"3\") ? 13.0 : ((t == \"7\") ? \
         17.0 : 12.0);",
        |k, _| {
            if k == 3.0 {
                13.0
            } else if k == 7.0 {
                17.0
            } else {
                12.0
            }
        },
    ),
    (
        "sformat",
        "    real x;\n    string t;\n",
        "$sformat(t, \"k=%g\", $simparam(\"known\", 2.0)); x = (t == \"k=3\") ? 13.0 : ((t == \
         \"k=7\") ? 17.0 : 12.0);",
        |k, _| {
            if k == 3.0 {
                13.0
            } else if k == 7.0 {
                17.0
            } else {
                12.0
            }
        },
    ),
    (
        "str_text",
        "    real x;\n    string t;\n",
        "$swrite(t, \"%s!\", $simparam$str(\"cwd\")); x = (t == \"/w!\") ? 3.0 : 5.0;",
        |_, w| if w { 3.0 } else { 5.0 },
    ),
];

/// What makes `x` a variable that is kept, as a statement of the analog block: a name, the
/// statement, and what it adds to `x` in an evaluation in which no event occurs, with `-s`
/// and without (a statement of `@(initial_step)` runs in every evaluation without `-s`)
const KEEPERS: [(&str, &str, f64, f64); 7] = [
    ("none", "", 0.0, 0.0),
    ("cross", "@(cross(V(a) - 10.0, 0)) x = 5.0;", 0.0, 0.0),
    ("above", "@(above(V(a) - 10.0)) x = 5.0;", 0.0, 0.0),
    ("timer", "@(timer(1.0)) x = 5.0;", 0.0, 0.0),
    ("step", "@(initial_step) x = x + 100.0;", 0.0, 100.0),
    ("cond", "if (V(a, b) > 100.0) x = 0.0;", 0.0, 0.0),
    ("count", "x = x + 1.0;", 1.0, 1.0),
];

/// The call in each place of [`PLACES`], with `x` kept in each way of [`KEEPERS`]: every
/// module compiles without `-s`, with it and with `-O 0`. With `-s` the value is that of the
/// set-up ("known" is 3, "cwd" is "/w"), without `-s` that of the evaluation (7, "/other").
pub fn places() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }
    let mut text = String::new();
    for (place, decls, init, _) in PLACES {
        for (keeper, stmt, ..) in KEEPERS {
            let items = format!(
                "{decls}    analog initial begin\n        {init}\n    end\n    analog begin\n        \
                 {stmt}\n        I(a, b) <+ x * V(a, b);\n    end\n"
            );
            text.push_str(&module(&format!("pl_{place}_{keeper}"), &items));
        }
    }
    each_mode("places", &text, &ALL, &mut |libs, flag, wrong| {
        let full = flag.contains("-s");
        for (place, _, _, hand) in PLACES {
            for (keeper, _, added_full, added_compact) in KEEPERS {
                let name = format!("pl_{place}_{keeper}");
                let setup = known(3.0).cwd("/w");
                let mut dev = Device::new(find(libs, &name)?, &setup, &known(7.0).cwd("/other"))?;
                let found = dev.eval(1.0, false)?;
                let hand = if full {
                    hand(3.0, true) + added_full
                } else {
                    hand(7.0, false) + added_compact
                };
                same(&format!("{name}{flag}"), &found, &both(hand), wrong);
            }
        }
        Ok(())
    });
    Ok(())
}

/// `$table_model` in the analog initial block with the call as its input (the samples are
/// twice the input): the look-up of the set-up gives `x`, kept (`tbk`) and not kept
/// (`tbn`), with `-s`; without `-s` that of the evaluation. The evaluation of a module with
/// `-s` repeats what the look-up keeps for the instance, as it does for an input that is a
/// parameter, and nothing reads that.
///
/// Added after the other tests had run with the changed compiler: a probe of what could
/// still reach the error of the initial value found the call left in the evaluation, which
/// asked the simulator again there. Now the evaluation has what the set-up was given
/// ([`table_of_setup`]).
pub fn table() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }
    let block =
        "    real x;\n    analog initial x = $table_model($simparam(\"known\", 2.0), '{0.0, \
                 10.0}, '{0.0, 20.0}, \"1L\");\n";
    let kept = format!(
        "{block}    analog begin\n        @(cross(V(a) - 10.0, 0)) x = 5.0;\n        I(a, b) <+ x * \
         V(a, b);\n    end\n"
    );
    let not_kept = format!("{block}    analog I(a, b) <+ x * V(a, b);\n");
    let text = module("tbk", &kept) + &module("tbn", &not_kept);
    each_mode("table", &text, &ALL, &mut |libs, flag, wrong| {
        let hand = if flag.contains("-s") { 6.0 } else { 14.0 };
        for name in ["tbk", "tbn"] {
            let mut dev = Device::new(find(libs, name)?, &known(3.0), &known(7.0))?;
            let first = dev.eval(1.0, false)?;
            dev.accept();
            let second = dev.eval(1.0, false)?;
            same(&format!("{name}{flag}"), &[first, second], &[both(hand); 2], wrong);
        }
        Ok(())
    });
    Ok(())
}

/// `x` is 5 after a crossing: the analog block of the modules whose `x` an event keeps
const EVENT: &str =
    "    analog begin\n        @(cross(V(a) - 10.0, 0)) x = 5.0;\n        I(a, b) <+ x * \
                     V(a, b);\n    end\n";

/// The analog block of the modules whose `x` nothing keeps
const NO_EVENT: &str = "    analog I(a, b) <+ x * V(a, b);\n";

/// The real parameter "onlysi", which no evaluation is given
fn only(val: f64) -> Given {
    Given { reals: vec![("onlysi", val)], strs: Vec::new() }
}

/// `$table_model` in the analog initial block keeps its samples and its input for the
/// instance: the set-up stores them and looks the input up, and each evaluation stores them
/// again, as it does where they are parameters. With `-s` the evaluation stores what the
/// set-up was given and asks the simulator for nothing. A name that only the set-up is
/// given (`to`: the input, `ts`: a sample) leaves the evaluation without the fatal flag and
/// without a line in its log, and a value of the evaluation beyond the samples of a table
/// that refuses extrapolation (`te`, "1EE") is never looked up. `x` is the look-up of the
/// set-up (the samples are twice the input; in `ts` they are 20 at "onlysi"), kept (`k`)
/// or not (`n`). Without `-s` the block is a part of every evaluation, as it was.
pub fn table_of_setup() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }
    let table = |input: &str, high: &str, ctrl: &str| {
        format!(
            "    real x;\n    analog initial x = $table_model({input}, '{{0.0, {high}}}, '{{0.0, \
             20.0}}, \"{ctrl}\");\n"
        )
    };
    let tables = [
        ("to", table("$simparam(\"onlysi\")", "10.0", "1L")),
        ("te", table("$simparam(\"known\", 2.0)", "10.0", "1EE")),
        ("ts", table("1.0", "$simparam(\"onlysi\")", "1L")),
    ];
    let mut text = String::new();
    for (name, table) in &tables {
        text.push_str(&module(&format!("{name}k"), &format!("{table}{EVENT}")));
        text.push_str(&module(&format!("{name}n"), &format!("{table}{NO_EVENT}")));
    }
    // what the set-up and the evaluations are given, and `x` by hand
    let given = [
        ("to", only(3.0), nothing(), 6.0),
        ("te", known(3.0), known(70.0), 6.0),
        ("ts", only(4.0), nothing(), 5.0),
    ];
    each_mode("table_setup", &text, &FULL, &mut |libs, flag, wrong| {
        for (name, setup, eval, hand) in &given {
            for kept in ["k", "n"] {
                let module = format!("{name}{kept}");
                let mut dev = Device::new(find(libs, &module)?, setup, eval)?;
                let name = format!("{module}{flag}");
                same(&format!("{name}: the log of the set-up"), &dev.setup_log, &Vec::new(), wrong);
                for at in 1..=2 {
                    let found = dev.eval_logged()?;
                    let hand = (both(*hand), Vec::new());
                    same(&format!("{name}: evaluation {at}"), &found, &hand, wrong);
                    dev.accept();
                }
            }
        }
        // The set-up again with the input 4: a variable that nothing keeps has the new
        // look-up, and a kept one has it where the hidden state starts afresh
        for (kept, hand) in [("k", [6.0, 6.0, 8.0]), ("n", [6.0, 8.0, 8.0])] {
            let name = format!("to{kept}");
            let mut dev = Device::new(find(libs, &name)?, &only(3.0), &nothing())?;
            let mut found = vec![dev.eval_logged()?];
            for init_hidden_state in [false, true] {
                dev.accept();
                dev.setup_again(&only(4.0), init_hidden_state)?;
                found.push(dev.eval_logged()?);
            }
            let hand: Vec<_> = hand.iter().map(|&val| (both(val), Vec::new())).collect();
            same(&format!("{name}{flag}: set up again with 4"), &found, &hand, wrong);
        }
        Ok(())
    });
    let given = [("to", only(7.0), 14.0), ("te", known(4.0), 8.0), ("ts", only(8.0), 2.5)];
    each_mode("table_setup", &text, &COMPACT, &mut |libs, flag, wrong| {
        for (name, eval, hand) in &given {
            for kept in ["k", "n"] {
                let name = format!("{name}{kept}");
                let mut dev = Device::new(find(libs, &name)?, &nothing(), eval)?;
                let found = dev.eval_logged()?;
                same(&format!("{name}{flag}"), &found, &(both(*hand), Vec::new()), wrong);
            }
        }
        Ok(())
    });
    Ok(())
}

/// A text that the set-up asked for and that the evaluation reads in an expression of its
/// own: the analog function of the block compares "cwd" with a text that the analysis
/// chooses ("/v" in a transient analysis; `analysis()` in a function that the block calls
/// passes the validation). With `-s` the text is that of the set-up, kept with the
/// instance, and not that of the evaluation; without `-s` it is the evaluation's.
pub fn setup_text() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }
    let items = "    analog function real fs;\n        input v;\n        real v;\n        fs = \
                 ($simparam$str(\"cwd\") == (analysis(\"dc\") ? \"/w\" : \"/v\")) ? 3.0 * v : 5.0 * \
                 v;\n    endfunction\n    real x;\n    analog initial x = fs(1.0);\n";
    let text = module("stx", &format!("{items}{NO_EVENT}"));
    each_mode("setup_text", &text, &ALL, &mut |libs, flag, wrong| {
        let desc = find(libs, "stx")?;
        let full = flag.contains("-s");
        for (setup, eval, hand_full, hand_compact) in
            [("/v", "/other", 3.0, 5.0), ("/other", "/v", 5.0, 3.0)]
        {
            let mut dev = Device::new(desc, &nothing().cwd(setup), &nothing().cwd(eval))?;
            let first = dev.eval_logged()?;
            dev.accept();
            let second = dev.eval_logged()?;
            let hand = (both(if full { hand_full } else { hand_compact }), Vec::new());
            let what = format!("stx{flag}: {setup} at the set-up, {eval} in the evaluations");
            same(&what, &[first, second], &[hand.clone(), hand], wrong);
        }
        Ok(())
    });
    Ok(())
}

/// An analog function that reads the analysis, and one that reads the time. They pass the
/// validation where an analog initial block calls them, and the second one also where a
/// first value calls it (the first one is refused there: "not allowed in constants").
const BY_ANALYSIS: &str =
    "    analog function real fa;\n        input v;\n        real v;\n        \
                           fa = analysis(\"dc\") ? v : 2.0 * v;\n    endfunction\n";
const BY_TIME: &str =
    "    analog function real ft;\n        input v;\n        real v;\n        ft = \
                       v + $abstime;\n    endfunction\n";

/// A kept variable whose initial value the set-up of the instance cannot know: the time as
/// its first value ("real_identifier = constant_expression" is the syntax of a first value,
/// Verilog-AMS 2023, Syntax 3-1, and the time is no constant expression), `analysis()` or
/// `$abstime` in an analog function that the analog initial block calls, and `$abstime` in
/// one that the first value calls. With `-s` the compiler refuses the file with an error
/// that names the variable (its text is in `cli::no_initial_value`), without a panic and
/// without a library. Without `-s` every evaluation works the initial value out, as
/// before: `x` in a transient analysis at 0.25 s.
pub fn no_initial_value() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }
    let cases = [
        ("time", "    real x = $abstime;\n".to_owned(), 0.25),
        (
            "block_analysis",
            format!("{BY_ANALYSIS}    real x;\n    analog initial x = fa(1.0);\n"),
            2.0,
        ),
        ("block_time", format!("{BY_TIME}    real x;\n    analog initial x = ft(1.0);\n"), 1.25),
        ("first_time", format!("{BY_TIME}    real x = ft(1.0);\n"), 1.25),
    ];
    let mut wrong = Vec::new();
    for (name, items, hand) in &cases {
        let case = format!("noinit_{name}");
        let text = module("noinit", &format!("{items}{EVENT}"));
        for mode in ALL {
            let (flag, compact, _) = MODES[mode];
            let what = format!("{name}{flag}");
            let lib = lib_file_of(&source_file(&case, mode)?, compact);
            if !compact {
                let _ = std::fs::remove_file(&lib);
            }
            match load(&case, &text, mode) {
                Ok(libs) if compact => {
                    let mut dev = Device::new(find(libs, "noinit")?, &nothing(), &nothing())?;
                    dev.sim.abstime = 0.25;
                    same(&what, &dev.eval(1.0, false)?, &both(*hand), &mut wrong);
                }
                Ok(_) => wrong.push(format!("{what}: the file is compiled")),
                Err(err) => {
                    // an error of the compiler that it reports as a diagnostic
                    if compact || err.to_string() != format!("the file is refused{flag}") {
                        wrong.push(format!("{what}: {err:#}"));
                    }
                    if lib.exists() {
                        wrong.push(format!("{what}: the library {lib} is left"));
                    }
                }
            }
        }
    }
    report(&wrong, 4 * cases.len());
    Ok(())
}

/// What the rule of the analog initial block brings for the analog block of a module with
/// `-s`: a variable of the block that nothing assigns later is a value of the set-up
/// there, as a parameter is. `x` is "known" of the block in each module.
///
/// - `st`: `$strobe` of the analog block with `x` as its argument is a task of the set-up:
///   one line for each call of `setup_instance`, none in an evaluation.
/// - `stp`: the same under a condition on a potential stays in the evaluation, and prints
///   the value of the set-up where the condition holds.
/// - `ft`: `$fatal` under a condition on `x` ends the set-up, and no evaluation.
/// - `zc`: a potential of zero under a condition on `x` is a pair of nodes that the set-up
///   collapses where the condition holds (c and b: the flow from a is that of the 1 S to
///   c), and a flow of `x` S where it does not (with c at 0.25 V).
/// - The entries of the matrix of `st`, which are `x` alone, are constant.
///
/// Without `-s` each of these is decided in the evaluation, with its "known", as before:
/// the line is printed in each evaluation, `$fatal` ends an evaluation, no pair is
/// collapsed, and the entries are constant but for the simulation parameters
/// (`JACOBIAN_ENTRY_RESIST_WEAK_CONST` alone).
pub fn block_value() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }
    let analog = |stmt: &str| {
        format!(
            "    real x;\n    analog initial x = $simparam(\"known\", 2.0);\n    analog begin\n        \
             {stmt}\n        I(a, b) <+ x * V(a, b);\n    end\n"
        )
    };
    let switch = "module zc(a, b);\n    inout a, b;\n    electrical a, b, c;\n    real x;\n    analog \
                  initial x = $simparam(\"known\", 2.0);\n    analog begin\n        I(a, c) <+ V(a, \
                  c);\n        if (x > 2.5)\n            V(c, b) <+ 0.0;\n        else\n            \
                  I(c, b) <+ x * V(c, b);\n    end\nendmodule\n";
    let text = module("st", &analog("$strobe(\"x=%g\", x);"))
        + &module("stp", &analog("if (V(a, b) > 0.5) $strobe(\"x=%g\", x);"))
        + &module("ft", &analog("if (x > 5.0) $fatal(0, \"x is %g\", x);"))
        + switch;
    // an evaluation at `volts` with what it logged
    let logged = |dev: &mut Device, volts: f64| -> Res<((f64, f64), Vec<LogMessage>)> {
        record_log();
        let found = dev.eval(volts, false);
        let log = take_log();
        Ok((found?, log))
    };
    // whether every entry of the matrix is constant, and constant but for the analysis
    // and the simulation parameters
    let constness = |desc: &OsdiDescriptor| {
        let all = |flag: u32| desc.matrix_entries().iter().all(|entry| entry.flags & flag != 0);
        (all(JACOBIAN_ENTRY_RESIST_CONST), all(JACOBIAN_ENTRY_RESIST_WEAK_CONST))
    };
    // the switch with c at 0.25 V: the flow into a and its derivative, and those into c
    let open = |dev: &mut Device| -> Res<[(f64, f64); 2]> {
        if !dev.sim.nodes.contains("c") {
            bail!("c is no node of the simulation");
        }
        dev.sim.set_voltage("c", 0.25);
        let at_a = dev.eval(1.0, false)?;
        Ok([at_a, (dev.sim.read_residual("c").0, dev.sim.read_jacobian("c", "c").0)])
    };
    each_mode("block_value", &text, &FULL, &mut |libs, flag, wrong| {
        let desc = find(libs, "st")?;
        let mut dev = Device::new(desc, &known(3.0), &known(7.0))?;
        same(&format!("st{flag}: the set-up"), &dev.setup_log, &vec![shown("x=3\n")], wrong);
        for at in 1..=2 {
            let found = logged(&mut dev, 1.0)?;
            same(&format!("st{flag}: evaluation {at}"), &found, &(both(3.0), Vec::new()), wrong);
            dev.accept();
        }
        let log = dev.setup_again(&known(4.0), false)?;
        same(&format!("st{flag}: the set-up again"), &log, &vec![shown("x=4\n")], wrong);
        let found = logged(&mut dev, 1.0)?;
        same(
            &format!("st{flag}: an evaluation after that"),
            &found,
            &(both(4.0), Vec::new()),
            wrong,
        );
        same(
            &format!("st{flag}: the entries of the matrix"),
            &constness(desc),
            &(true, true),
            wrong,
        );

        let mut dev = Device::new(find(libs, "stp")?, &known(3.0), &known(7.0))?;
        same(&format!("stp{flag}: the set-up"), &dev.setup_log, &Vec::new(), wrong);
        for at in 1..=2 {
            let found = logged(&mut dev, 1.0)?;
            let hand = (both(3.0), vec![shown("x=3\n")]);
            same(&format!("stp{flag}: evaluation {at} at 1 V"), &found, &hand, wrong);
            dev.accept();
        }
        let found = logged(&mut dev, 0.25)?;
        same(&format!("stp{flag}: at 0.25 V"), &found, &(both(3.0), Vec::new()), wrong);

        let desc = find(libs, "ft")?;
        let said = Device::new(desc, &known(6.0), &known(3.0)).err().map(|err| err.to_string());
        let hand = Some("Verilog-A $fatal was called".to_owned());
        same(&format!("ft{flag}: 6 at the set-up"), &said, &hand, wrong);
        let mut dev = Device::new(desc, &known(3.0), &known(6.0))?;
        let found = dev.eval(1.0, false)?;
        same(&format!("ft{flag}: 6 in the evaluation only"), &found, &both(3.0), wrong);

        let desc = find(libs, "zc")?;
        let mut dev = Device::new(desc, &known(3.0), &known(1.0))?;
        let found = (dev.instance.collapsed().to_vec(), dev.sim.nodes.contains("c"));
        same(
            &format!("zc{flag}, 3 at the set-up: the pair, c"),
            &found,
            &(vec![true], false),
            wrong,
        );
        let found = dev.eval(1.0, false)?;
        same(&format!("zc{flag}, 3 at the set-up: the flow"), &found, &both(1.0), wrong);
        let mut dev = Device::new(desc, &known(2.0), &known(9.0))?;
        let found = dev.instance.collapsed().to_vec();
        same(&format!("zc{flag}, 2 at the set-up: the pair"), &found, &vec![false], wrong);
        let found = open(&mut dev)?;
        let hand = [(0.75, 1.0), (-0.25, 3.0)];
        same(&format!("zc{flag}, 2 at the set-up: the flows"), &found, &hand, wrong);
        Ok(())
    });
    each_mode("block_value", &text, &COMPACT, &mut |libs, flag, wrong| {
        let desc = find(libs, "st")?;
        let mut dev = Device::new(desc, &known(3.0), &known(7.0))?;
        same(&format!("st{flag}: the set-up"), &dev.setup_log, &Vec::new(), wrong);
        for at in 1..=2 {
            let found = logged(&mut dev, 1.0)?;
            let hand = (both(7.0), vec![shown("x=7\n")]);
            same(&format!("st{flag}: evaluation {at}"), &found, &hand, wrong);
            dev.accept();
        }
        same(
            &format!("st{flag}: the entries of the matrix"),
            &constness(desc),
            &(false, true),
            wrong,
        );

        let mut dev = Device::new(find(libs, "stp")?, &known(3.0), &known(7.0))?;
        let found = [logged(&mut dev, 1.0)?, logged(&mut dev, 0.25)?];
        let hand = [(both(7.0), vec![shown("x=7\n")]), (both(7.0), Vec::new())];
        same(&format!("stp{flag}: at 1 V and at 0.25 V"), &found, &hand, wrong);

        let desc = find(libs, "ft")?;
        let mut dev = Device::new(desc, &known(6.0), &known(3.0))?;
        let found = dev.eval(1.0, false)?;
        same(&format!("ft{flag}: 6 at the set-up only"), &found, &both(3.0), wrong);
        let mut dev = Device::new(desc, &known(3.0), &known(6.0))?;
        let said = dev.eval(1.0, false).err().map(|err| err.to_string().contains("FATAL"));
        same(&format!("ft{flag}: 6 in the evaluation"), &said, &Some(true), wrong);

        // the set-up's 3 does not close the switch: the flow of the evaluation's 2 S
        let mut dev = Device::new(find(libs, "zc")?, &known(3.0), &known(2.0))?;
        let found = open(&mut dev)?;
        let hand = [(0.75, 1.0), (-0.25, 3.0)];
        same(&format!("zc{flag}, 2 in the evaluation: the flows"), &found, &hand, wrong);
        Ok(())
    });
    Ok(())
}

/// The sources that ended the compiler with a panic where the instance set-up was built
/// ("HiddenStateInit(..) depends on the operating point"), with `-s` only: the 29 of the
/// study of the defect and the 7 of the review of `$swrite`. Each compiles with `-s` and
/// without.
pub fn q1_sources() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }
    let dir = openvaf_test_data("siminit");
    let mut files: Vec<Utf8PathBuf> = std::fs::read_dir(&dir)?
        .map(|entry| Utf8PathBuf::try_from(entry.unwrap().path()).unwrap())
        .filter(|path| path.extension() == Some("va"))
        .collect();
    files.sort();
    assert_eq!(files.len(), 36, "the sources of {}", dir.display());
    let mut wrong = Vec::new();
    for file in &files {
        let name = file.file_stem().unwrap();
        // the library goes to the folder of the temporary files, not beside the source
        let copy = Utf8PathBuf::try_from(std::env::temp_dir())?
            .join(format!("openvaf_siminit_q1_{name}.va"));
        std::fs::copy(file, &copy)?;
        for compact in [true, false] {
            let flag = if compact { "" } else { " (-s)" };
            let opts = compile_opts(&copy, compact);
            match catch_unwind(AssertUnwindSafe(|| openvaf::compile(&opts))) {
                Ok(Ok(CompilationTermination::Compiled { lib_file })) => {
                    let _ = std::fs::remove_file(lib_file);
                }
                Ok(Ok(CompilationTermination::FatalDiagnostic)) => {
                    wrong.push(format!("{name}{flag}: the file is refused"))
                }
                Ok(Err(err)) => wrong.push(format!("{name}{flag}: the file is refused: {err:#}")),
                Err(_) => wrong.push(format!("{name}{flag}: the compiler ends with a panic")),
            }
        }
        let _ = std::fs::remove_file(&copy);
    }
    report(&wrong, 2 * files.len());
    Ok(())
}

/// Two modules in one file, one with the call in its analog initial block and one without
/// (`with_it`, `plain`): two instances of the first have each the value of their own
/// set-up. And the module with the call below the top (`top` has two instances of `leaf`,
/// the second with ten times the flow, and a call of its own in the analog block): each
/// instance of the simulator has the value of its set-up in both of them.
pub fn two_modules() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }
    let plain =
        "    real x;\n    analog initial x = 4.0;\n    analog begin\n        @(cross(V(a) - \
                 10.0, 0)) x = 5.0;\n        I(a, b) <+ x * V(a, b);\n    end\n";
    let text = module("plain", plain) + &module("with_it", KEPT);
    each_mode("two", &text, &FULL, &mut |libs, flag, wrong| {
        let mut dev = Device::new(find(libs, "plain")?, &known(3.0), &known(7.0))?;
        same(&format!("plain{flag}"), &dev.eval(1.0, false)?, &both(4.0), wrong);
        let desc = find(libs, "with_it")?;
        let mut first = Device::new(desc, &known(3.0), &known(7.0))?;
        let mut second = Device::new(desc, &known(6.0), &known(7.0))?;
        let found = [first.eval(1.0, false)?, second.eval(1.0, false)?, first.eval(1.0, false)?];
        same(
            &format!("with_it{flag}: two instances"),
            &found,
            &[both(3.0), both(6.0), both(3.0)],
            wrong,
        );
        Ok(())
    });

    let text = "module leaf(p, n);\n    inout p, n;\n    electrical p, n;\n    parameter real w = \
                1.0;\n    real x;\n    analog initial x = $simparam(\"known\", 2.0);\n    analog \
                begin\n        @(cross(V(p) - 10.0, 0)) x = 5.0;\n        I(p, n) <+ w * x * V(p, \
                n);\n    end\nendmodule\nmodule top(a, b);\n    inout a, b;\n    electrical a, \
                b;\n    leaf u1(a, b);\n    leaf #(.w(10.0)) u2(a, b);\n    analog I(a, b) <+ \
                100.0 * $simparam(\"known\", 2.0) * V(a, b);\nendmodule\n";
    each_mode("below", text, &FULL, &mut |libs, flag, wrong| {
        let desc = find(libs, "top")?;
        let mut first = Device::new(desc, &known(3.0), &known(7.0))?;
        let mut second = Device::new(desc, &known(6.0), &known(7.0))?;
        // 3 + 10 * 3 + 100 * 7, and 6 + 10 * 6 + 100 * 7
        let found = [first.eval(1.0, false)?, second.eval(1.0, false)?, first.eval(1.0, false)?];
        same(
            &format!("top{flag}: two instances"),
            &found,
            &[both(733.0), both(766.0), both(733.0)],
            wrong,
        );
        // both events occur: 5 + 10 * 5 + 100 * 7, kept
        first.accept();
        let at_event = first.eval(10.0, true)?;
        first.accept();
        let after = first.eval(1.0, false)?;
        same(&format!("top{flag}: the events"), &[at_event, after], &[both(755.0); 2], wrong);
        Ok(())
    });
    Ok(())
}
