//! After a set-up of instance data that the simulator gave zeroed, no string output
//! variable is a null pointer.
//!
//! A simulator reads the output variables of an instance through `access`, also before
//! the first evaluation and after an evaluation that ran `$fatal`, which stores nothing.
//! The data of an instance start as zeros: the text of an output variable that an
//! evaluation stores was a null pointer until the first evaluation that ended. Now the
//! set-up of the instance stores the empty string there where it finds a null pointer,
//! in front of the code of the set-up ("If an initial value is not specified in the
//! declaration, the variable is initialized to "", the empty string.", Verilog-AMS 2023,
//! 3.3). A later set-up finds the text of the last evaluation and leaves it, as it leaves
//! a real or an integer output variable.
//!
//! Not changed: an evaluation stores a null pointer for a text that the set-up computes
//! where it follows a set-up that ran `$fatal`, and with `-s` for a text that the
//! instance keeps where its first set-up did not ask for a new hidden state.
//!
//! Each module is compiled without `-s`, with it, and with `-O 0` in both ([`MODES`]).

use std::ffi::{c_char, CStr};
use std::panic::{catch_unwind, AssertUnwindSafe};

use camino::Utf8PathBuf;
use mini_harness::Result;
use openvaf::{CompilationTermination, LLVMCodeGenOptLevel};

use crate::compile_opts;
use crate::load::{
    load_osdi_lib, osdi_str, EvalFlags, EvalRetFlags, OsdiDescriptor, OsdiInstance, OsdiModel,
    ACCESS_FLAG_INSTANCE,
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

/// `so`: `t` reads a potential, `s` follows from a parameter alone (the set-up works it
/// out, the evaluation stores it), `k` is the variable `h`, which is assigned in some
/// evaluations only (with `-s` it is kept from one evaluation to the next; an output
/// variable itself never is), and `r` is a real beside them. An evaluation above 1 V runs
/// `$fatal`.
///
/// `so_fixed`: `c` is a constant and `q` the parameter `tag`. The evaluation stores `q`;
/// `access` itself gives the constant.
const SRC: &str = r#"`include "disciplines.vams"
module so(a, b);
    inout a, b;
    electrical a, b;
    parameter real p = 1.5;
    (* desc = "of the evaluation" *) string t;
    (* desc = "of the set-up" *) string s;
    (* desc = "of some evaluations" *) string k;
    (* desc = "a real beside them" *) real r;
    string h;
    analog begin
        r = 2.0 * V(a, b);
        $swrite(t, "v=%g", V(a, b));
        $swrite(s, "p=%g", p);
        if (V(a, b) > 0.5)
            h = "big";
        k = h;
        if (V(a, b) > 1.0)
            $fatal(0, "more than a volt");
        I(a, b) <+ V(a, b);
    end
endmodule

module so_fixed(a, b);
    inout a, b;
    electrical a, b;
    parameter string tag = "abc";
    (* desc = "a constant" *) string c;
    (* desc = "a parameter" *) string q;
    analog begin
        c = "set";
        q = tag;
        I(a, b) <+ V(a, b);
    end
endmodule
"#;

/// `so_event`: the statement of an event assigns `st` and counts in `n` (with `-s` both
/// are kept from one evaluation to the next).
const EVENT_SRC: &str = r#"`include "disciplines.vams"
module so_event(a, b);
    inout a, b;
    electrical a, b;
    (* desc = "of an event" *) string st;
    (* desc = "an integer beside it" *) integer n;
    analog begin
        @(cross(V(a, b) - 0.5, +1)) begin
            n = n + 1;
            st = "crossed";
        end
        I(a, b) <+ V(a, b);
    end
endmodule
"#;

/// `so_guard`: the set-up runs `$fatal` where `p` is more than 1, in front of the texts:
/// `t` reads a potential, `u` follows from the parameter alone.
const GUARD_SRC: &str = r#"`include "disciplines.vams"
module so_guard(a, b);
    inout a, b;
    electrical a, b;
    parameter real p = 0.5;
    (* desc = "of the evaluation" *) string t;
    (* desc = "of the set-up" *) string u;
    analog begin
        if (p > 1.0)
            $fatal(0, "p is more than 1");
        $swrite(t, "v=%g", V(a, b));
        $swrite(u, "p=%g", p);
        I(a, b) <+ V(a, b);
    end
endmodule
"#;

/// The modules of [`SRC`], compiled in the mode `mode` of [`MODES`] for the test `test`
/// (a library of its own for each test and mode) and loaded
fn load(test: &str, mode: usize) -> Result<&'static [OsdiDescriptor]> {
    load_source(test, mode, SRC)
}

/// The same for the modules of `source`
fn load_source(test: &str, mode: usize, source: &str) -> Result<&'static [OsdiDescriptor]> {
    let (flag, compact, unoptimized) = MODES[mode];
    let file = Utf8PathBuf::try_from(std::env::temp_dir())?
        .join(format!("openvaf_string_outputs_{test}_{mode}.va"));
    std::fs::write(&file, source)?;
    let mut opts = compile_opts(&file, compact);
    if unoptimized {
        opts.opt_lvl = LLVMCodeGenOptLevel::LLVMCodeGenLevelNone;
    }
    let lib_file = match catch_unwind(AssertUnwindSafe(|| openvaf::compile(&opts))) {
        Ok(Ok(CompilationTermination::Compiled { lib_file })) => lib_file,
        Ok(Ok(CompilationTermination::FatalDiagnostic)) => {
            return Err(format!("{test}{flag}: the file is refused").into())
        }
        Ok(Err(err)) => return Err(format!("{test}{flag}: the file is refused: {err:#}").into()),
        Err(_) => return Err(format!("{test}{flag}: the compiler ends with a panic").into()),
    };
    Ok(unsafe { load_osdi_lib(&lib_file)? })
}

fn module(libs: &'static [OsdiDescriptor], name: &str) -> &'static OsdiDescriptor {
    libs.iter()
        .find(|desc| unsafe { osdi_str(desc.name) } == name)
        .unwrap_or_else(|| panic!("module {name} was compiled"))
}

/// What `access` gives for a string output variable
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Text {
    /// `access` has no place for the variable
    NoPlace,
    /// The place holds a null pointer
    Null,
    Is(&'static str),
}

/// The string output variable `name` of `instance`, read as a simulator reads it. A null
/// pointer is not followed.
fn text(desc: &OsdiDescriptor, model: &OsdiModel, instance: &OsdiInstance, name: &str) -> Text {
    let place = desc.access(instance.data, model.data, desc.opvar_id(name), ACCESS_FLAG_INSTANCE);
    if place.is_null() {
        return Text::NoPlace;
    }
    let text = unsafe { (place as *mut *mut c_char).read() };
    if text.is_null() {
        Text::Null
    } else {
        Text::Is(unsafe { osdi_str(text) })
    }
}

/// A model and one instance of it, set up
struct Device {
    desc: &'static OsdiDescriptor,
    model: OsdiModel,
    instance: OsdiInstance,
    sim: MockSimulation,
}

impl Device {
    /// Sets a model of `desc` up, after `params` has given it its parameters, and one
    /// instance of it
    fn new(desc: &'static OsdiDescriptor, params: &dyn Fn(&OsdiModel)) -> Result<Device> {
        let model = desc.new_model();
        params(&model);
        model.process_params()?;
        let mut instance = model.new_instance();
        let sim = instance.mock_simulation(&model, desc.num_terminals, 300.0)?;
        Ok(Device { desc, model, instance, sim })
    }

    /// An evaluation with `volts` from `a` to `b` that asks for the output variables
    fn eval(&mut self, volts: f64) -> EvalRetFlags {
        self.sim.clear();
        self.sim.set_voltage("a", volts);
        self.sim.set_voltage("b", 0.0);
        let flags = EvalFlags::ANALYSIS_TRAN | EvalFlags::CALC_OP;
        self.instance.eval(&self.model, &mut self.sim, flags)
    }

    /// An evaluation like [`eval`](Self::eval) in which the simulator has decided whether
    /// the one event of the module takes place (`fire`)
    fn eval_event(&mut self, volts: f64, fire: bool) -> EvalRetFlags {
        self.instance.set_event_trigger(0, i32::from(fire));
        self.sim.clear();
        self.sim.set_voltage("a", volts);
        self.sim.set_voltage("b", 0.0);
        let flags = EvalFlags::ANALYSIS_TRAN | EvalFlags::CALC_OP | EvalFlags::SCHEDULES_EVENTS;
        self.instance.eval(&self.model, &mut self.sim, flags)
    }

    /// The simulator accepts the last evaluation
    fn accept(&self) {
        self.instance.accept(&self.model, self.sim.abstime, self.sim.dt);
    }

    /// Sets the instance up once more (see `OsdiInstance::setup_again`)
    fn setup_again(&self, init_hidden_state: bool) -> Result<()> {
        let terminals = self.desc.num_terminals;
        Ok(self.instance.setup_again(&self.model, terminals, 300.0, init_hidden_state)?)
    }

    /// The string output variable `name`, see [`text`]
    fn text(&self, name: &str) -> Text {
        text(self.desc, &self.model, &self.instance, name)
    }

    /// The real output variable `name`
    fn real(&self, name: &str) -> f64 {
        self.instance.real_opvar(&self.model, self.desc.opvar_id(name))
    }

    /// The integer output variable `name`
    fn int(&self, name: &str) -> i32 {
        self.instance.int_opvar(&self.model, self.desc.opvar_id(name))
    }

    /// Notes in `wrong` each of the string output variables of `expected` that is not the
    /// text beside it
    fn check(&self, what: &str, expected: &[(&str, &'static str)], wrong: &mut Vec<String>) {
        for &(name, text) in expected {
            let found = self.text(name);
            if found != Text::Is(text) {
                wrong.push(format!("{what}: {name} is {found:?}, not {text:?}"));
            }
        }
    }
}

fn no_params(_: &OsdiModel) {}

const FATAL: EvalRetFlags = EvalRetFlags::EVAL_RET_FLAG_FATAL;

/// After the set-up, before any evaluation: the texts that an evaluation stores are empty
/// strings, and the real is 0
pub fn empty_after_setup() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }
    let mut wrong = Vec::new();
    for (mode, (flag, ..)) in MODES.iter().enumerate() {
        let libs = load("empty_after_setup", mode)?;
        let so = Device::new(module(libs, "so"), &no_params)?;
        so.check(
            &format!("after the set-up{flag}"),
            &[("t", ""), ("s", ""), ("k", "")],
            &mut wrong,
        );
        assert_eq!(so.real("r"), 0.0, "after the set-up{flag}");
        let fixed = Device::new(module(libs, "so_fixed"), &no_params)?;
        fixed.check(&format!("after the set-up{flag}"), &[("q", "")], &mut wrong);
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
    Ok(())
}

/// The first set-up of an instance does not ask for a new hidden state (the flag
/// `INIT_HIDDEN_STATE` is not set): the texts are empty strings all the same. The store
/// asks whether the place holds a null pointer, and not what the set-up is asked for.
pub fn empty_after_setup_without_new_hidden_state() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }
    let mut wrong = Vec::new();
    for (mode, (flag, ..)) in MODES.iter().enumerate() {
        let libs = load("empty_without_new_hidden_state", mode)?;
        for (name, texts) in [("so", &["t", "s", "k"][..]), ("so_fixed", &["q"][..])] {
            let desc = module(libs, name);
            let model = desc.new_model();
            model.process_params()?;
            let instance = model.new_instance();
            for &text_name in texts {
                let found = text(desc, &model, &instance, text_name);
                assert_eq!(found, Text::Null, "{name}.{text_name} before any set-up{flag}");
            }
            // the first set-up of the instance, without `INIT_HIDDEN_STATE`
            instance.setup_again(&model, desc.num_terminals, 300.0, false)?;
            for &text_name in texts {
                let found = text(desc, &model, &instance, text_name);
                if found != Text::Is("") {
                    wrong.push(format!(
                        "after the first set-up{flag}: {name}.{text_name} is {found:?}"
                    ));
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
    Ok(())
}

/// The first evaluation runs `$fatal`, and the one after it too: the texts are empty
/// strings
pub fn empty_after_fatal_in_first_evaluation() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }
    let mut wrong = Vec::new();
    for (mode, (flag, ..)) in MODES.iter().enumerate() {
        let libs = load("empty_after_fatal", mode)?;
        let mut so = Device::new(module(libs, "so"), &no_params)?;
        for evaluation in ["first", "second"] {
            let ret = so.eval(2.0);
            assert!(ret.contains(FATAL), "the {evaluation} evaluation{flag}: {ret:?}");
            let what = format!("after `$fatal` in the {evaluation} evaluation{flag}");
            so.check(&what, &[("t", ""), ("s", ""), ("k", "")], &mut wrong);
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
    Ok(())
}

/// The set-up runs `$fatal` in front of the texts: they are empty strings after it, as
/// after a set-up that ends
pub fn empty_after_fatal_in_the_setup() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }
    let mut wrong = Vec::new();
    for (mode, (flag, ..)) in MODES.iter().enumerate() {
        let libs = load_source("empty_after_fatal_in_the_setup", mode, GUARD_SRC)?;
        let desc = module(libs, "so_guard");
        for (p, fatal) in [(2.0, true), (0.5, false)] {
            let model = desc.new_model();
            model.set_real_param(desc.param_id("p"), p);
            model.process_params()?;
            let mut instance = model.new_instance();
            let setup = instance.process_params(&model, desc.num_terminals, 300.0);
            let ran_fatal = matches!(&setup, Err(err) if err.to_string().contains("$fatal"));
            assert_eq!(ran_fatal, fatal, "the set-up with p = {p}{flag}: {setup:?}");
            for name in ["t", "u"] {
                let found = text(desc, &model, &instance, name);
                if found != Text::Is("") {
                    wrong.push(format!("after the set-up with p = {p}{flag}: {name} is {found:?}"));
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
    Ok(())
}

/// A set-up after an evaluation, with the hidden state kept and with a new one: the texts
/// are still those of the last evaluation, as the real and the integer beside them are
/// its values: what an evaluation stores (`t`), what the set-up computes (`s`), what the
/// instance keeps with `-s` (`k`, and `st` of an event), and a parameter (`q`). The next
/// evaluation stores its own.
pub fn text_stays_after_a_later_setup() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }
    let mut wrong = Vec::new();
    for (mode, (flag, compact, _)) in MODES.iter().enumerate() {
        let libs = load("text_stays_after_a_later_setup", mode)?;
        let event_libs = load_source("text_stays_after_a_later_setup_event", mode, EVENT_SRC)?;
        for init_hidden_state in [false, true] {
            let state = if init_hidden_state { "a new hidden state" } else { "the state kept" };
            // what the instance has kept shows in the evaluation behind the set-up
            let kept = !*compact && !init_hidden_state;

            let mut so = Device::new(module(libs, "so"), &no_params)?;
            assert_eq!(so.eval(0.75), EvalRetFlags::empty(), "{flag}");
            let last = [("t", "v=0.75"), ("s", "p=1.5"), ("k", "big")];
            so.check(&format!("after an evaluation{flag}"), &last, &mut wrong);
            so.accept();
            so.setup_again(init_hidden_state)?;
            so.check(&format!("after a later set-up, {state}{flag}"), &last, &mut wrong);
            assert_eq!(so.real("r"), 1.5, "after a later set-up, {state}{flag}");

            assert_eq!(so.eval(0.25), EvalRetFlags::empty(), "{flag}");
            let last = [("t", "v=0.25"), ("s", "p=1.5"), ("k", if kept { "big" } else { "" })];
            let what = format!("after the evaluation behind it, {state}{flag}");
            so.check(&what, &last, &mut wrong);
            so.accept();
            so.setup_again(init_hidden_state)?;
            so.check(&format!("after a second later set-up, {state}{flag}"), &last, &mut wrong);
            assert_eq!(so.real("r"), 0.5, "after a second later set-up, {state}{flag}");

            let mut fixed = Device::new(module(libs, "so_fixed"), &no_params)?;
            assert_eq!(fixed.eval(0.5), EvalRetFlags::empty(), "{flag}");
            let last = [("c", "set"), ("q", "abc")];
            fixed.check(&format!("after an evaluation{flag}"), &last, &mut wrong);
            fixed.setup_again(init_hidden_state)?;
            fixed.check(&format!("after a later set-up, {state}{flag}"), &last, &mut wrong);

            let mut event = Device::new(module(event_libs, "so_event"), &no_params)?;
            event.check(&format!("after the set-up{flag}"), &[("st", "")], &mut wrong);
            assert_eq!(event.eval_event(0.25, false), EvalRetFlags::empty(), "{flag}");
            event.check(&format!("before the event{flag}"), &[("st", "")], &mut wrong);
            event.accept();
            assert_eq!(event.eval_event(0.75, true), EvalRetFlags::empty(), "{flag}");
            event.check(&format!("in the event{flag}"), &[("st", "crossed")], &mut wrong);
            assert_eq!(event.int("n"), 1, "in the event{flag}");
            event.accept();
            event.setup_again(init_hidden_state)?;
            let what = format!("after a set-up behind the event, {state}{flag}");
            event.check(&what, &[("st", "crossed")], &mut wrong);
            assert_eq!(event.int("n"), 1, "{what}");

            assert_eq!(event.eval_event(0.8, false), EvalRetFlags::empty(), "{flag}");
            let (st, n) = if kept { ("crossed", 1) } else { ("", 0) };
            let what = format!("after the evaluation behind it, {state}{flag}");
            event.check(&what, &[("st", st)], &mut wrong);
            assert_eq!(event.int("n"), n, "{what}");
            event.accept();
            event.setup_again(init_hidden_state)?;
            let what = format!("after a second later set-up, {state}{flag}");
            event.check(&what, &[("st", st)], &mut wrong);
            assert_eq!(event.int("n"), n, "{what}");
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
    Ok(())
}

/// After an evaluation that ends, the texts are those of that evaluation; after one that
/// runs `$fatal` they are still texts
pub fn text_of_an_evaluation() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }
    let mut wrong = Vec::new();
    for (mode, (flag, compact, _)) in MODES.iter().enumerate() {
        let libs = load("text_of_an_evaluation", mode)?;
        let desc = module(libs, "so");
        let given = |model: &OsdiModel| model.set_real_param(desc.param_id("p"), 2.5);
        let mut so = Device::new(desc, &given)?;
        // the voltage, and `k` without `-s` and with it
        for (step, (volts, k)) in
            [(0.25, ["", ""]), (0.75, ["big", "big"]), (0.25, ["", "big"]), (1.0, ["big", "big"])]
                .into_iter()
                .enumerate()
        {
            assert_eq!(so.eval(volts), EvalRetFlags::empty(), "step {step}{flag}");
            let t = format!("v={volts}");
            let k = k[usize::from(!*compact)];
            let what = format!("step {step}{flag}");
            so.check(&what, &[("s", "p=2.5"), ("k", k)], &mut wrong);
            if !matches!(so.text("t"), Text::Is(found) if found == t) {
                wrong.push(format!("{what}: t is {:?}, not {t:?}", so.text("t")));
            }
            assert_eq!(so.real("r"), 2.0 * volts, "step {step}{flag}");
            so.accept();
        }
        assert!(so.eval(2.0).contains(FATAL), "{flag}");
        for name in ["t", "s", "k"] {
            if !matches!(so.text(name), Text::Is(_)) {
                wrong.push(format!("after `$fatal`{flag}: {name} is {:?}", so.text(name)));
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
    Ok(())
}

/// A string output variable that is a constant is that constant at any time; one that is
/// a parameter is the parameter's text after an evaluation; and the parameter itself is
/// read as before
pub fn constant_and_parameter() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }
    const XYZ: &CStr = c"xyz";
    let mut wrong = Vec::new();
    for (mode, (flag, ..)) in MODES.iter().enumerate() {
        let libs = load("constant_and_parameter", mode)?;
        let desc = module(libs, "so_fixed");
        let given = |model: &OsdiModel| model.set_str_param(desc.param_id("tag"), XYZ);
        let tags: [(&str, &dyn Fn(&OsdiModel)); 2] = [("abc", &no_params), ("xyz", &given)];
        for (tag, params) in tags {
            let mut fixed = Device::new(desc, params)?;
            let parameter = |fixed: &Device| fixed.model.str_param(desc.param_id("tag"));
            let what = format!("after the set-up, tag = {tag}{flag}");
            fixed.check(&what, &[("c", "set")], &mut wrong);
            assert_eq!(parameter(&fixed), tag, "{what}");
            assert_eq!(fixed.eval(0.5), EvalRetFlags::empty(), "{flag}");
            let what = format!("after an evaluation, tag = {tag}{flag}");
            fixed.check(&what, &[("c", "set"), ("q", tag)], &mut wrong);
            assert_eq!(parameter(&fixed), tag, "{what}");
            fixed.setup_again(false)?;
            let what = format!("after a later set-up, tag = {tag}{flag}");
            fixed.check(&what, &[("c", "set")], &mut wrong);
            assert_eq!(parameter(&fixed), tag, "{what}");
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
    Ok(())
}
